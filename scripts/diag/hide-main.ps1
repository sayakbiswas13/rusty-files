# Hides the Rusty Files window the way its close button does (to the tray), or minimises it with -Minimize.
param([switch]$Minimize)
Add-Type -Namespace Diag -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int cmd);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
'@
$p = Get-Process rusty-files -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $p) { "no visible Rusty Files window"; exit }
[void][Diag.Win]::ShowWindow($p.MainWindowHandle, $(if ($Minimize) { 6 } else { 0 }))
"hidden=" + (-not [Diag.Win]::IsWindowVisible($p.MainWindowHandle)) + " hwnd=" + $p.MainWindowHandle
