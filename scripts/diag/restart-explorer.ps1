# Restarts the Windows shell (taskbar and desktop) so it re-reads its hotkey settings,
# then reports who holds Win+E before and after Rusty Files starts.
param([string]$Exe = (Join-Path $env:LOCALAPPDATA 'Programs\Rusty Files\rusty-files.exe'))
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class HK {
  [DllImport("user32.dll", SetLastError=true)] public static extern bool RegisterHotKey(IntPtr h, int id, uint mods, uint vk);
  [DllImport("user32.dll")] public static extern bool UnregisterHotKey(IntPtr h, int id);
  // True if nobody holds Win+E right now (it is released again straight away).
  public static bool Free() { bool ok = RegisterHotKey(IntPtr.Zero, 0x5246, 0x8 | 0x4000, 0x45); if (ok) UnregisterHotKey(IntPtr.Zero, 0x5246); return ok; }
}
'@
Get-Process rusty-files -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe } | Stop-Process -Force
"Win+E free before restart: $([HK]::Free())"
Stop-Process -Name explorer -Force
Start-Sleep 4
if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) { Start-Process explorer.exe; Start-Sleep 4 }
"Explorer running: $([bool](Get-Process explorer -ErrorAction SilentlyContinue))"
"Win+E free after restart (Explorer let go): $([HK]::Free())"
Start-Process -FilePath $Exe -ArgumentList "`"$env:USERPROFILE`""
Start-Sleep 6
"Rusty Files running: $([bool](Get-Process rusty-files -ErrorAction SilentlyContinue))"
"Win+E free once Rusty Files is up (False means it took the key): $([HK]::Free())"
