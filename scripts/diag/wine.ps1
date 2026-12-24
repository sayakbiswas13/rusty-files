# Read-only check of how Windows resolves "open a new Explorer window" (what Win+E uses).
$clsid = '{52205fd8-5dfb-447d-801a-d0b52f2e83e1}'
foreach ($root in 'HKCU:\Software\Classes', 'HKLM:\Software\Classes') {
    $key = "$root\CLSID\$clsid\shell\opennewwindow\command"
    "--- $key"
    if (Test-Path -LiteralPath $key) { (Get-ItemProperty -LiteralPath $key | Select-Object '(default)', DelegateExecute | Format-List | Out-String).Trim() } else { 'missing' }
}
"--- Windows build: $([Environment]::OSVersion.Version)  UBR $((Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').UBR)"
$shell = New-Object -ComObject Shell.Application
function Count-Explorer { @($shell.Windows()).Count }
$before = Count-Explorer
$stamp = Get-Date
Start-Process explorer.exe "shell:::$clsid"
Start-Sleep 3
"--- explorer shell:::CLSID -> Explorer windows before/after: $before / $(Count-Explorer)"
"--- rusty-files processes started since: " + @(Get-Process rusty-files -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $stamp }).Count
"--- rusty-files running: " + @(Get-Process rusty-files -ErrorAction SilentlyContinue).Count
