# Hides (or minimises) the window, asks for a file to be shown the way a browser does, then reports what is in front.
param([string]$File, [switch]$Minimize)
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
if ($Minimize) { & "$here\hide-main.ps1" -Minimize } else { & "$here\hide-main.ps1" }
& "$here\foreground.ps1"
& "$here\show-in-folder-chromium.ps1" -File $File
& "$here\foreground.ps1"
Add-Type -Namespace Diag -Name Vis -MemberDefinition '[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);'
Get-Process rusty-files | ForEach-Object { "pid=" + $_.Id + " mainwindow=" + $_.MainWindowHandle }
