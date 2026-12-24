# Keeps Cargo's target folder from growing without end. build.ps1 runs this
# after a build that worked.
#
# Cargo never deletes what it built, so every change of compiler, dependency
# or settings leaves another copy behind. This deletes the copies nothing
# uses anymore. If the folder is still over the limit, it also deletes what
# this build didn't need: the off-screen build, other profiles, tests and
# Clippy. All of that is built again when somebody asks for it.
#
# It does nothing while another build runs, and never deletes what the build
# that just ended is made of.
param(
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][string]$ProfileName,
    # What `cargo build --message-format=json` said about that build.
    [Parameter(Mandatory)][AllowEmptyString()][string[]]$Messages,
    [Parameter(Mandatory)][string]$LockFile,
    [double]$MaxGB = 40
)

$ErrorActionPreference = "Stop"
$profileDir = Join-Path $Target $ProfileName
$trash = Join-Path $Target ".trash"

function Test-Building {
    [bool](Get-Process cargo, rustc, rustdoc, clippy-driver -ErrorAction SilentlyContinue)
}

# Takes Cargo's own locks on a build folder, so a build that starts meanwhile
# waits. Gives nothing when somebody else has one of them.
function Lock-Builds([string]$dir) {
    $held = @()
    foreach ($name in ".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock") {
        $path = Join-Path $dir $name
        if (-not [IO.File]::Exists($path)) { continue }
        $file = $null
        try {
            $file = [IO.File]::Open($path, "Open", "ReadWrite", "ReadWrite, Delete")
            $file.Lock(0, [long]::MaxValue)
            $held += $file
        } catch {
            if ($file) { $file.Dispose() }
            $held | ForEach-Object { $_.Dispose() }
            return $null
        }
    }
    , $held
}

function Get-Size([string]$dir) {
    $sum = 0L
    foreach ($file in ([IO.DirectoryInfo]$dir).EnumerateFiles("*", "AllDirectories")) {
        $sum += $file.Length
    }
    $sum
}

# Moves the folder away first: Windows refuses that while a file in it is
# open, so it goes whole or stays whole. A program that runs from it doesn't
# count as open, so that is looked at apart.
function Remove-Whole([string]$dir) {
    $inside = $dir.TrimEnd("\") + "\"
    foreach ($path in $script:running) {
        if ($path.StartsWith($inside, "OrdinalIgnoreCase")) { return $false }
    }
    try {
        [void][IO.Directory]::CreateDirectory($trash)
        [IO.Directory]::Move($dir, (Join-Path $trash ([guid]::NewGuid().ToString("N"))))
        $true
    } catch {
        $false
    }
}

function Clear-Trash {
    if ([IO.Directory]::Exists($trash)) {
        Remove-Item -LiteralPath $trash -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Every piece Cargo built, by its folder: build\<package>\<id>.
function Read-Units {
    $units = @{}
    $root = Join-Path $profileDir "build"
    if (-not [IO.Directory]::Exists($root)) { return $units }
    foreach ($package in [IO.Directory]::GetDirectories($root)) {
        foreach ($dir in [IO.Directory]::GetDirectories($package)) {
            $prints = Join-Path $dir "fingerprint"
            if (-not [IO.Directory]::Exists($prints)) { continue }
            $json = @([IO.Directory]::GetFiles($prints, "*.json"))
            if ($json.Count -ne 1) { continue }
            $hashFile = $json[0].Substring(0, $json[0].Length - 5)
            if (-not [IO.File]::Exists($hashFile)) { continue }
            $text = [IO.File]::ReadAllText($json[0])
            $kind = [IO.Path]::GetFileName($hashFile)
            $name = [IO.Path]::GetFileName($package)
            $about = foreach ($field in "features", "target", "profile", "path", "compile_kind") {
                [regex]::Match($text, '"' + $field + '":("(?:[^"\\]|\\.)*"|\d+)').Groups[1].Value
            }
            $uses = foreach ($m in [regex]::Matches($text, '\[\d+,"[^"]*",(?:true|false),(\d+)\]')) {
                $bytes = [BitConverter]::GetBytes([uint64]$m.Groups[1].Value)
                -join ($bytes | ForEach-Object { $_.ToString("x2") })
            }
            $units["$name/$([IO.Path]::GetFileName($dir))"] = [pscustomobject]@{
                Dir     = $dir
                Package = $name
                Rustc   = [regex]::Match($text, '"rustc":(\d+)').Groups[1].Value
                # The same for two copies of one thing.
                Same    = "$name|$kind|" + ($about -join "|")
                Hash    = [IO.File]::ReadAllText($hashFile).Trim()
                Uses    = @($uses)
                Built   = [IO.File]::GetLastWriteTimeUtc($hashFile)
            }
        }
    }
    $units
}

# The pieces the build that just ended is made of, and the packages that are
# ours.
function Read-Build($units) {
    $used = New-Object 'Collections.Generic.HashSet[string]'
    $ours = New-Object 'Collections.Generic.HashSet[string]'
    $final = @()
    foreach ($line in $Messages) {
        if ($line -notmatch '^\{"reason":"(compiler-artifact|build-script-executed)"') { continue }
        $mine = $line -match '"package_id":"path\+file:'
        foreach ($m in [regex]::Matches($line, '[\\/]build[\\/]+([^\\/"]+)[\\/]+([0-9a-f]{16})[\\/]')) {
            [void]$used.Add($m.Groups[1].Value + "/" + $m.Groups[2].Value)
            if ($mine) { [void]$ours.Add($m.Groups[1].Value) }
        }
        # An exe is only named by where it ends up.
        if ($line -match '"executable":"((?:[^"\\]|\\.)+)"') {
            $final += [IO.FileInfo]($Matches[1] -replace '\\\\', '\')
        }
    }
    foreach ($exe in $final) {
        foreach ($id in $units.Keys) {
            $made = [IO.FileInfo](Join-Path $units[$id].Dir ("out\" + $exe.Name))
            if ($made.Exists -and $made.Length -eq $exe.Length -and
                $made.LastWriteTimeUtc -eq $exe.LastWriteTimeUtc) {
                [void]$used.Add($id)
                [void]$ours.Add($units[$id].Package)
            }
        }
    }
    # And what those were built from.
    $byHash = @{}
    foreach ($id in $units.Keys) { $byHash[$units[$id].Hash] += @($id) }
    $todo = New-Object 'Collections.Generic.Queue[string]' (, [string[]]@($used))
    while ($todo.Count) {
        $unit = $units[$todo.Dequeue()]
        if (-not $unit) { continue }
        foreach ($hash in $unit.Uses) {
            foreach ($id in $byHash[$hash]) {
                if ($used.Add($id)) { $todo.Enqueue($id) }
            }
        }
    }
    @{ Used = $used; Ours = $ours; HasExe = $final.Count -gt 0 }
}

# The copies nothing uses anymore.
function Find-Outdated($units, $build) {
    $lockChanged = [IO.File]::GetLastWriteTimeUtc($LockFile)
    $rustc = @($build.Used | Where-Object { $units[$_] } | ForEach-Object { $units[$_].Rustc } |
        Select-Object -Unique)
    $newest = @{}
    foreach ($unit in $units.Values) {
        if (-not $newest[$unit.Same] -or $newest[$unit.Same] -lt $unit.Built) {
            $newest[$unit.Same] = $unit.Built
        }
    }
    $gone = New-Object 'Collections.Generic.HashSet[string]'
    foreach ($id in $units.Keys) {
        if ($build.Used.Contains($id)) { continue }
        $unit = $units[$id]
        $otherCompiler = $rustc -notcontains $unit.Rustc
        # Ours, built again since the dependencies changed.
        $replaced = $build.Ours.Contains($unit.Package) -and
            $unit.Built -lt $lockChanged -and $unit.Built -lt $newest[$unit.Same]
        if ($otherCompiler -or $replaced) { [void]$gone.Add($id) }
    }
    # Dependencies nothing that stays was built from. New ones may belong to a
    # build that broke off and goes on later.
    $yesterday = [datetime]::UtcNow.AddDays(-1)
    do {
        $before = $gone.Count
        $needed = New-Object 'Collections.Generic.HashSet[string]'
        foreach ($id in $units.Keys) {
            if (-not $gone.Contains($id)) {
                foreach ($hash in $units[$id].Uses) { [void]$needed.Add($hash) }
            }
        }
        foreach ($id in $units.Keys) {
            $unit = $units[$id]
            if (-not $build.Used.Contains($id) -and -not $build.Ours.Contains($unit.Package) -and
                -not $needed.Contains($unit.Hash) -and
                ($unit.Built -lt $lockChanged -or $unit.Built -lt $yesterday)) {
                [void]$gone.Add($id)
            }
        }
    } while ($gone.Count -gt $before)
    $gone
}

# What the compiler remembers of our crates to be faster next time, all but
# the newest of each crate.
function Find-OldIncremental([datetime]$before) {
    $root = Join-Path $profileDir "incremental"
    if (-not [IO.Directory]::Exists($root)) { return }
    ([IO.DirectoryInfo]$root).GetDirectories() |
        Group-Object { $_.Name -replace '-[^-]+$', '' } |
        ForEach-Object {
            $_.Group | Sort-Object LastWriteTimeUtc -Descending | Select-Object -Skip 1
        } |
        Where-Object { $_.LastWriteTimeUtc -lt $before } |
        ForEach-Object { $_.FullName }
}

# Build folders beside this one, the longest unused first.
function Find-OtherBuilds {
    foreach ($dir in ([IO.DirectoryInfo]$Target).GetDirectories()) {
        if ($dir.FullName -eq $profileDir) { continue }
        $locks = @(Get-ChildItem -LiteralPath $dir.FullName -Filter ".cargo-lock" -Force -File) +
            @(Get-ChildItem -LiteralPath $dir.FullName -Directory -Force |
                Get-ChildItem -Filter ".cargo-lock" -Force -File)
        if (-not $locks) { continue }
        $last = $locks | ForEach-Object { $_.Directory.LastWriteTimeUtc } |
            Sort-Object -Descending | Select-Object -First 1
        [pscustomobject]@{ Dir = $dir.FullName; Last = $last; Locks = $locks }
    }
}

if (Test-Building) {
    Write-Host "Another build is running; old build files are cleaned up next time."
    return
}
$locks = Lock-Builds $profileDir
if ($null -eq $locks) {
    Write-Host "Another build is running; old build files are cleaned up next time."
    return
}
$script:running = @(Get-Process | ForEach-Object { $_.Path } | Where-Object { $_ })
try {
    Clear-Trash
    $size = Get-Size $Target
    $start = $size
    $units = Read-Units
    $build = Read-Build $units
    $known = @($build.Used | Where-Object { $units[$_] }).Count
    if (-not $build.HasExe -or $known -eq 0) {
        # Cargo keeps its files some other way than this knows.
        Write-Warning "Couldn't tell which build files are in use, so none were deleted."
        return
    }

    $old = @(Find-Outdated $units $build | ForEach-Object { $units[$_].Dir }) +
        @(Find-OldIncremental ([IO.File]::GetLastWriteTimeUtc($LockFile)))
    foreach ($dir in $old) {
        $bytes = Get-Size $dir
        if (Remove-Whole $dir) { $size -= $bytes }
    }

    $limit = $MaxGB * 1GB
    if ($size -gt $limit) {
        foreach ($other in @(Find-OtherBuilds | Sort-Object Last)) {
            if ($size -le $limit) { break }
            $free = $true
            foreach ($lock in $other.Locks) {
                $held = Lock-Builds $lock.DirectoryName
                if ($null -eq $held) { $free = $false } else { $held | ForEach-Object { $_.Dispose() } }
            }
            if (-not $free) { continue }
            $bytes = Get-Size $other.Dir
            if (Remove-Whole $other.Dir) { $size -= $bytes }
        }
    }
    if ($size -gt $limit) {
        $rest = @(([IO.DirectoryInfo](Join-Path $profileDir "build")).GetDirectories() |
            ForEach-Object { $_.GetDirectories() } |
            Where-Object { -not $build.Used.Contains($_.Parent.Name + "/" + $_.Name) } |
            ForEach-Object { $_.FullName }) + @(Find-OldIncremental ([datetime]::MaxValue))
        foreach ($dir in $rest) {
            if (-not [IO.Directory]::Exists($dir)) { continue }
            $bytes = Get-Size $dir
            if (Remove-Whole $dir) { $size -= $bytes }
        }
    }
    Clear-Trash

    if ($start - $size -gt 10MB) {
        Write-Host ("Deleted {0:N1} GB of old build files; target now has {1:N1} GB." -f
            (($start - $size) / 1GB), ($size / 1GB))
    }
    if ($size -gt $limit) {
        Write-Host ("target has {0:N1} GB, over the {1} GB limit; the rest is in use." -f
            ($size / 1GB), $MaxGB)
    }
} finally {
    $locks | ForEach-Object { $_.Dispose() }
}
