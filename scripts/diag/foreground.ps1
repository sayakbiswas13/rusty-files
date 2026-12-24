# Prints which process owns the window that is in front. Read-only.
Add-Type -Namespace Diag -Name Fg -MemberDefinition @'
[DllImport("user32.dll")] public static extern System.IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
'@
Start-Sleep -Milliseconds 1500
$procId = 0
[void][Diag.Fg]::GetWindowThreadProcessId([Diag.Fg]::GetForegroundWindow(), [ref]$procId)
"foreground=" + (Get-Process -Id $procId).ProcessName
