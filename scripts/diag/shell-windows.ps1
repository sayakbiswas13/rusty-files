$w = (New-Object -ComObject Shell.Application).Windows()
"shell windows: $($w.Count)"
for ($i = 0; $i -lt $w.Count; $i++) { $x = $w.Item($i); if ($null -eq $x) { "  [$i] null" } else { try { "  [$i] hwnd=$($x.HWND) url=$($x.LocationURL)" } catch { "  [$i] object without HWND ($($_.Exception.Message))" } } }
