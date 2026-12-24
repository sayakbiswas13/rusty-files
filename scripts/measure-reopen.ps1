# Measures hide -> reopen while Bolt is resident. The show request is posted to
# Bolt's resident window, the same code path the global hotkey takes after
# Windows delivers WM_HOTKEY. Usage:
#   scripts\measure-reopen.ps1 -Exe <path to bolt.exe> [-Folder <folder>] [-Runs 20]
#   -Tray starts hidden in the tray (as at sign-in), so the first show is also the window's first.
# Settings are kept in a temporary folder so a measurement never touches your own.
param([Parameter(Mandatory)][string]$Exe, [string]$Folder = $env:USERPROFILE, [int]$Runs = 20, [switch]$Tray)
Add-Type @"
using System; using System.Runtime.InteropServices;
public class BoltWin {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr p, IntPtr a, string c, string n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  // The resident window of one process: another copy of the app may be running.
  public static IntPtr Resident(uint pid) {
    IntPtr h = IntPtr.Zero;
    while ((h = FindWindowExW(IntPtr.Zero, h, "RustyFilesResidentWindow", null)) != IntPtr.Zero) {
      uint owner; GetWindowThreadProcessId(h, out owner);
      if (owner == pid) return h;
    }
    return IntPtr.Zero;
  }
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@
$out = Join-Path $env:TEMP "bolt-reopen-$PID.txt"
Remove-Item $out -ErrorAction SilentlyContinue
$config = Join-Path $env:TEMP "bolt-measure-config-$PID"
$env:BOLT_PERF_OUT = $out
$env:RUSTY_FILES_CONFIG_DIR = $config
$arguments = @("`"$Folder`""); if ($Tray) { $arguments += '--tray' }
$p = Start-Process $Exe -ArgumentList $arguments -PassThru
Remove-Item Env:BOLT_PERF_OUT, Env:RUSTY_FILES_CONFIG_DIR
Start-Sleep -Seconds 3
$resident = [BoltWin]::Resident([uint32]$p.Id)
if ($resident -eq [IntPtr]::Zero) { Stop-Process -Id $p.Id; throw "resident window not found" }
for ($i = 0; $i -lt $Runs; $i++) {
    [BoltWin]::PostMessageW($resident, 0x8003, [IntPtr]0, [IntPtr]0) | Out-Null   # hide
    Start-Sleep -Milliseconds 400
    [BoltWin]::PostMessageW($resident, 0x8002, [IntPtr]0, [IntPtr]0) | Out-Null   # show
    Start-Sleep -Milliseconds 400
}
Stop-Process -Id $p.Id
$text = Get-Content $out -Raw
Remove-Item $out -ErrorAction SilentlyContinue
if ($config.StartsWith($env:TEMP)) { Remove-Item -LiteralPath $config -Recurse -Force -ErrorAction SilentlyContinue }
function Stat($name, $pattern) {
    $s = [regex]::Matches($text, $pattern) | ForEach-Object { [double]$_.Groups[1].Value } | Sort-Object
    "{0,-46} min {1,7:N2}   median {2,7:N2}   max {3,7:N2}  ms   (n={4})" -f $name, $s[0], $s[[math]::Floor($s.Count / 2)], $s[-1], $s.Count
}
Stat "show request -> ShowWindow returned" 'reopen_show_call_ms=([\d.]+)'
Stat "show request -> next frame started" 'reopen_next_frame_ms=([\d.]+)'
