# Runs a `--features perf` build of openAE on a folder, plays input steps into
# its window, and prints the `perf` lines it wrote (see src/perf.rs).
# Windows only. Input is posted straight to openAE's window, which sits
# offscreen, so the real mouse, keyboard and foreground window are left
# alone, and a release build needs no driver.
#
#   cargo build --release --features perf --target-dir target/perf
#   tools/perf/measure.ps1 -Exe target/perf/release/openae.exe -Folder <dir> -Steps @(
#     'click 60 90', 'sleep 1500', 'wheel 700 400 -3 120 16', 'shot after')
#
# Steps (x, y are in the window's own pixels, as in a `shot`):
#   click x y                      left click
#   wheel x y notches count ms     `count` wheel turns of `notches` (minus is
#                                  down), `ms` apart
#   sleep ms
#   touch path [count]             append a line to a file (or write `count`
#                                  new files into a folder) to start a
#                                  watcher batch
#   type text                      the rest of the step as typed characters
#                                  (WM_CHAR), into whatever has focus
#   shot name                      PNG of the window into -OutDir
#   ps <powershell>                anything else
# The state file goes to a fresh folder unless -StateDir is given, so nothing
# is restored by accident.
param(
  [Parameter(Mandatory)][string]$Exe,
  [Parameter(Mandatory)][string]$Folder,
  [string[]]$Steps = @(),
  [string]$OutDir = (Get-Location).Path,
  [string]$StateDir = ""
)
$freshState = -not $StateDir
if ($freshState) { $StateDir = Join-Path ([IO.Path]::GetTempPath()) ("openae-perf-" + [guid]::NewGuid()) }
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class PerfWin {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hh, uint f);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
}
"@
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $OutDir | Out-Null
$log = Join-Path $OutDir "perf-stderr.txt"
$env:OPENAE_STATE_DIR = $StateDir
$previous = [PerfWin]::GetForegroundWindow()
$p = Start-Process -FilePath $Exe -ArgumentList "`"$Folder`"" -PassThru -RedirectStandardError $log
$h = [IntPtr]::Zero
for ($i = 0; $i -lt 100 -and $h -eq [IntPtr]::Zero; $i++) {
  Start-Sleep -Milliseconds 100; $p.Refresh(); $h = $p.MainWindowHandle
}
if ($h -eq [IntPtr]::Zero) { throw "openAE's window never appeared" }
# Offscreen, without activating it (SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE).
$X0 = -4000; $Y0 = 100
[PerfWin]::SetWindowPos($h, [IntPtr]::Zero, $X0, $Y0, 0, 0, 0x15) | Out-Null
[PerfWin]::SetForegroundWindow($previous) | Out-Null
Start-Sleep -Milliseconds 2000

# Window pixels (as in a shot) to client pixels: the window has an 8px
# invisible frame left, right and below; its title bar is client area.
$FrameX = 8; $FrameY = 0
function Pack([int]$lo, [int]$hi) { [IntPtr](($hi -shl 16) -bor ($lo -band 0xffff)) }
function Post([uint32]$msg, [IntPtr]$w, [IntPtr]$l) { [PerfWin]::PostMessage($h, $msg, $w, $l) | Out-Null }
function Click([int]$x, [int]$y) {
  $at = Pack ($x - $FrameX) ($y - $FrameY)
  Post 0x0200 ([IntPtr]0) $at   # WM_MOUSEMOVE
  Post 0x0201 ([IntPtr]1) $at   # WM_LBUTTONDOWN, MK_LBUTTON
  Post 0x0202 ([IntPtr]0) $at   # WM_LBUTTONUP
}
function Wheel([int]$x, [int]$y, [int]$notches, [int]$count, [int]$ms) {
  # WM_MOUSEWHEEL carries screen coordinates.
  $pt = New-Object PerfWin+POINT; $pt.X = $x - $FrameX; $pt.Y = $y - $FrameY
  [PerfWin]::ClientToScreen($h, [ref]$pt) | Out-Null
  $at = Pack $pt.X $pt.Y
  $move = Pack ($x - $FrameX) ($y - $FrameY)
  # The delta is the high word of wParam: a signed multiple of 120.
  $delta = [IntPtr]([int64](($notches * 120) -band 0xffff) -shl 16)
  for ($i = 0; $i -lt $count; $i++) {
    # The real cursor is elsewhere, so Windows answers each move with a
    # leave; move again before every turn to keep the pointer over openAE.
    Post 0x0200 ([IntPtr]0) $move
    Post 0x020A $delta $at
    Start-Sleep -Milliseconds $ms
  }
}
function Shot([string]$name) {
  $r = New-Object PerfWin+RECT; [PerfWin]::GetWindowRect($h, [ref]$r) | Out-Null
  $bmp = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
  $g = [Drawing.Graphics]::FromImage($bmp); $dc = $g.GetHdc()
  [PerfWin]::PrintWindow($h, $dc, 2) | Out-Null
  $g.ReleaseHdc($dc); $g.Dispose(); $bmp.Save((Join-Path $OutDir "$name.png")); $bmp.Dispose()
}
function Touch([string]$path, [int]$count) {
  if ($count -gt 0) {
    1..$count | ForEach-Object { Set-Content -NoNewline -Path (Join-Path $path "touch_$_.txt") -Value "x" }
  } else {
    Add-Content -Path $path -Value "// touched $(Get-Date -Format o)"
  }
}

foreach ($step in $Steps) {
  $a = $step -split ' '
  switch ($a[0]) {
    'click' { Click $a[1] $a[2] }
    'wheel' { Wheel $a[1] $a[2] $a[3] $a[4] $a[5] }
    'sleep' { Start-Sleep -Milliseconds $a[1] }
    'touch' { $n = 0; if ($a.Count -gt 2) { $n = [int]$a[2] }; Touch $a[1] $n }
    'shot' { Start-Sleep -Milliseconds 300; Shot $a[1] }
    'type' { foreach ($c in $step.Substring(5).ToCharArray()) { Post 0x0102 ([IntPtr][int]$c) ([IntPtr]1); Start-Sleep -Milliseconds 15 } }
    'ps' { Invoke-Expression $step.Substring(3) }
    default { throw "unknown step: $step" }
  }
  Write-Host "step: $step"
}

if ($p.HasExited) { Write-Warning ("openAE exited during the steps, code 0x{0:X}" -f $p.ExitCode) }
Post 0x0010 ([IntPtr]0) ([IntPtr]0)   # WM_CLOSE
if (-not $p.WaitForExit(5000)) { $p.Kill() }
Start-Sleep -Milliseconds 200
if ($freshState) { Remove-Item -Recurse -Force $StateDir -ErrorAction SilentlyContinue }
Get-Content $log | Where-Object { $_ -like 'perf *' }
