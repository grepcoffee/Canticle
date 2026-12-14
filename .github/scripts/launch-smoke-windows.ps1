# Launch smoke test for a packaged Windows build: start it with a throwaway data folder,
# wait for the main window, screenshot the desktop, and check that it is still running and
# then quits cleanly (PROWORSHIP_SMOKE_QUIT_AFTER_SECS). Fails if the app exits early,
# never shows a window, or exits with an error.
#
# Usage: launch-smoke-windows.ps1 <path\to\Canticle.exe> <output dir> <screenshot name>
param(
  [Parameter(Mandatory)] [string] $Exe,
  [Parameter(Mandatory)] [string] $Out,
  [Parameter(Mandatory)] [string] $Name
)
$ErrorActionPreference = 'Stop'
$quitAfter = 45
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$Exe = (Resolve-Path $Exe).Path

$data = Join-Path ([System.IO.Path]::GetTempPath()) ("canticle-smoke-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force -Path (Join-Path $data 'Roaming'), (Join-Path $data 'Local') | Out-Null
$env:APPDATA = Join-Path $data 'Roaming'
$env:LOCALAPPDATA = Join-Path $data 'Local'
$env:PROWORSHIP_SMOKE_QUIT_AFTER_SECS = "$quitAfter"

function Collect {
  # The crash log folder is `Logs` inside the data folder (crates/canticle-app/src/crash_log.rs).
  $logs = Join-Path $env:APPDATA 'ProWorship\Logs'
  if (Test-Path $logs) { Copy-Item -Recurse -Force $logs (Join-Path $Out 'crash-logs') }
}
function Fail([string] $message) {
  Write-Host "::error::launch smoke test: $message"
  if ($script:app -and -not $script:app.HasExited) { $script:app.Kill() }
  Collect
  Write-Host '--- app stdout ---'; Get-Content -ErrorAction SilentlyContinue (Join-Path $Out 'app.out.log')
  Write-Host '--- app stderr ---'; Get-Content -ErrorAction SilentlyContinue (Join-Path $Out 'app.err.log')
  exit 1
}

$script:app = Start-Process -FilePath $Exe -WorkingDirectory (Split-Path $Exe) -NoNewWindow -PassThru `
  -RedirectStandardOutput (Join-Path $Out 'app.out.log') -RedirectStandardError (Join-Path $Out 'app.err.log')
$null = $app.Handle # keeps the exit code readable after the process ends
$clock = [System.Diagnostics.Stopwatch]::StartNew()

while ($clock.Elapsed.TotalSeconds -lt 60) {
  if ($app.HasExited) { Fail "the app exited (code $($app.ExitCode)) before its window appeared" }
  $app.Refresh()
  if ($app.MainWindowHandle -ne [IntPtr]::Zero) { break }
  Start-Sleep -Seconds 1
}
if ($app.MainWindowHandle -eq [IntPtr]::Zero) { Fail 'no Canticle window after 60 s' }
Write-Host "window '$($app.MainWindowTitle)' up after $([int]$clock.Elapsed.TotalSeconds) s"

# Let the first frames render (bundled songs load in the background).
Start-Sleep -Seconds 10
if ($app.HasExited) { Fail "the app exited (code $($app.ExitCode)) before the screenshot" }

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$png = Join-Path $Out "$Name.png"
$bitmap.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
$graphics.Dispose(); $bitmap.Dispose()
Write-Host "screenshot $png ($($bounds.Width)x$($bounds.Height))"
if ($app.HasExited) { Fail "the app exited (code $($app.ExitCode)) while taking the screenshot" }

# PROWORSHIP_SMOKE_QUIT_AFTER_SECS closes the window; wait for a clean exit.
if (-not $app.WaitForExit(($quitAfter + 60) * 1000)) { Fail "the app did not quit $quitAfter s after launch" }
$app.WaitForExit()
Collect
if ($app.ExitCode -ne 0) { Fail "the app exited with code $($app.ExitCode)" }
Write-Host "launch smoke test passed (quit cleanly after $([int]$clock.Elapsed.TotalSeconds) s)"
