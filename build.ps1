# Builds openAE into build\openae.exe.
#
# The old exe stays until the new one is built, so a broken build never
# leaves you without a working app. openAE may be running meanwhile: Windows
# lets a running exe be renamed, so it is moved aside and picked up by the
# next start.
#
# After a build that worked, what older builds left in target\ is deleted, and
# more of it when the folder is over -MaxTargetGB (tools\trim-target.ps1).
param(
    [switch]$Release,
    [double]$MaxTargetGB = 40
)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$outDir = Join-Path $root "build"
$outExe = Join-Path $outDir "openae.exe"
$oldExe = Join-Path $outDir "openae.old.exe"
$profileName = if ($Release) { "release" } else { "debug" }

# What was built comes back as JSON; errors and warnings still show as usual.
$buildArgs = @("build", "--manifest-path", (Join-Path $root "Cargo.toml"),
    "--locked", "--message-format=json-render-diagnostics")
if ($Release) {
    $buildArgs += "--release"
}
Write-Host "Building openAE ($profileName)..."
$messages = @(& cargo @buildArgs)
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed; build\openae.exe is unchanged."
}

New-Item -ItemType Directory -Force -Path $outDir | Out-Null
if (Test-Path -LiteralPath $outExe) {
    # The exe a still running openAE was started from last time can't be deleted.
    Remove-Item -LiteralPath $oldExe -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $oldExe) {
        $oldExe = Join-Path $outDir ("openae.old.{0}.exe" -f (Get-Date -Format "yyyyMMddHHmmss"))
    }
    Move-Item -LiteralPath $outExe -Destination $oldExe
}
Copy-Item -LiteralPath (Join-Path $root "target\$profileName\openae.exe") -Destination $outExe
Get-ChildItem -LiteralPath $outDir -Filter "openae.old*.exe" |
    Remove-Item -Force -ErrorAction SilentlyContinue
Write-Host "Built: $outExe"

# The app is built; a cleanup that goes wrong is no reason to say otherwise.
try {
    & (Join-Path $root "tools\trim-target.ps1") -Target (Join-Path $root "target") `
        -ProfileName $profileName -Messages $messages `
        -LockFile (Join-Path $root "Cargo.lock") -MaxGB $MaxTargetGB
} catch {
    Write-Warning "Old build files were not cleaned up: $_"
}
