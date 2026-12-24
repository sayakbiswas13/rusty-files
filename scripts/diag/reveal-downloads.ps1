# Asks for the first file in Downloads to be shown, the way a browser does, then prints the app's event log tail.
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$file = Get-ChildItem -File (Join-Path $env:USERPROFILE 'Downloads') | Where-Object Name -ne 'desktop.ini' | Select-Object -First 1
if (-not $file) { "no file in Downloads"; exit }
& "$here\show-in-folder-chromium.ps1" -File $file.FullName
Start-Sleep 1
Get-Content (Join-Path $env:APPDATA 'Rusty Files\events.log') -Tail 5 | ForEach-Object { $_ -replace 'path=Some\(.*', 'path=(a file)' }
