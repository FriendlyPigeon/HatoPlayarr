# Unpack the zip and start the program the way someone who just downloaded it does, and check
# that it's still running with a window a little later.
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory started | Out-Null
Expand-Archive (Get-Item hatoplayarr-*.zip) unpacked
$program = Get-Item unpacked/*/hatoplayarr.exe
$app = Start-Process $program -WorkingDirectory $program.DirectoryName -PassThru `
  -RedirectStandardOutput started/output.txt -RedirectStandardError started/errors.txt
# Without this, PowerShell forgets the exit code.
$null = $app.Handle

foreach ($second in 1..30) {
  Start-Sleep 1
  $app.Refresh()
  if ($app.HasExited -or $app.MainWindowHandle -ne 0) { break }
}
if (-not $app.HasExited) { Start-Sleep 5 }

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$picture = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
[System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
$picture.Save("$PWD/started/windows.png")

Get-Content started/output.txt, started/errors.txt
$app.Refresh()
# 0xC0000135 means that a DLL is missing.
if ($app.HasExited) { throw "It stopped, with exit code 0x{0:X8}." -f $app.ExitCode }
if ($app.MainWindowHandle -eq 0) { throw "It didn't open a window." }
"It runs: $($app.MainWindowTitle)"
$app | Stop-Process
