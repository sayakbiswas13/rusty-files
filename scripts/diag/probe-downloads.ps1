# Runs the reveal probe in each calling style against the first file in Downloads and prints the app's log for each.
param([string[]]$Modes = @('plain', 'ole1', 'mta', 'anon'), [string]$Probe = "$env:USERPROFILE\.bolt-target\release\examples\reveal_probe.exe")
$file = Get-ChildItem -File (Join-Path $env:USERPROFILE 'Downloads') | Where-Object Name -ne 'desktop.ini' | Select-Object -First 1
$log = Join-Path $env:APPDATA 'Rusty Files\events.log'
foreach ($mode in $Modes) {
  $before = (Get-Content $log).Count
  & $Probe $file.FullName $mode
  Start-Sleep -Milliseconds 800
  Get-Content $log | Select-Object -Skip $before | ForEach-Object { '   ' + ($_ -replace '^\d+ ', '' -replace 'folder=Some.*', '') }
}
