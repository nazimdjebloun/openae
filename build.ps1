# Builds openAE into build\openae.exe.
#
# The old exe stays until the new one is built, so a broken build never
# leaves you without a working app. openAE may be running meanwhile: Windows
# lets a running exe be renamed, so it is moved aside and picked up by the
# next start.
param(
    [switch]$Release
)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$outDir = Join-Path $root "build"
$outExe = Join-Path $outDir "openae.exe"
$oldExe = Join-Path $outDir "openae.old.exe"
$profileName = if ($Release) { "release" } else { "debug" }

$buildArgs = @("build", "--manifest-path", (Join-Path $root "Cargo.toml"))
if ($Release) {
    $buildArgs += "--release"
}
Write-Host "Building openAE ($profileName)..."
& cargo @buildArgs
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
