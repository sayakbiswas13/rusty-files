# Measures the app: cold start to first frame, then a warm navigation to -Folder
# (time to first rows and to all rows). Usage:
#   scripts\measure-app.ps1 -Exe <path to bolt.exe> -Folder <folder> [-Runs 10]
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Folder, [int]$Runs = 10)
$out = Join-Path $env:TEMP "bolt-perf-$PID.txt"
$env:BOLT_PERF_OUT = $out
$env:BOLT_PERF_EXIT = "1"
$env:BOLT_PERF_NAV = $Folder
# Settings go to a temporary folder so a measurement never touches your own.
$config = Join-Path $env:TEMP "bolt-measure-config-$PID"
$env:RUSTY_FILES_CONFIG_DIR = $config
$texts = @()
for ($i = 0; $i -lt $Runs; $i++) {
    Remove-Item $out -ErrorAction SilentlyContinue
    $p = Start-Process $Exe -ArgumentList "`"$env:SystemRoot`"" -PassThru
    if (-not $p.WaitForExit(30000)) { Stop-Process -Id $p.Id; throw "run $i timed out" }
    $texts += (Get-Content $out -Raw)
}
Remove-Item $out -ErrorAction SilentlyContinue
Remove-Item Env:BOLT_PERF_OUT, Env:BOLT_PERF_EXIT, Env:BOLT_PERF_NAV, Env:RUSTY_FILES_CONFIG_DIR
if ($config.StartsWith($env:TEMP)) { Remove-Item -LiteralPath $config -Recurse -Force -ErrorAction SilentlyContinue }
function Stat($name, $pattern) {
    $s = $texts | ForEach-Object { $m = [regex]::Match($_, $pattern); if ($m.Success) { [double]$m.Groups[1].Value } } | Sort-Object
    if (-not $s) { "{0,-44} no data" -f $name; return }
    "{0,-44} min {1,7:N1}   median {2,7:N1}   max {3,7:N1}  ms  (n={4})" -f $name, @($s)[0], @($s)[[math]::Floor(@($s).Count / 2)], @($s)[-1], @($s).Count
}
"runs: $Runs   warm navigation to: $Folder"
Stat "process start -> first frame" 'first_frame_ms_since_process_start=([\d.]+)'
Stat "main() -> first frame" 'since_main=([\d.]+)'
foreach ($mark in 'application_created', 'run_callback', 'kit_init', 'window_created', 'workspace_built', 'first_render') {
    Stat "  mark: $mark (since main)" "$mark=([\d.]+)"
}
Stat "warm navigate -> first rows drawn" 'warm_first_rows_ms=([\d.]+)'
Stat "warm navigate -> all rows drawn" 'warm_all_rows_ms=([\d.]+)'
