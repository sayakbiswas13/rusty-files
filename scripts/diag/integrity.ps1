# Prints the integrity level and elevation of the browsers and of Rusty Files. Read-only.
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Tok {
  [DllImport("kernel32.dll", SetLastError=true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
  [DllImport("advapi32.dll", SetLastError=true)] static extern bool OpenProcessToken(IntPtr p, uint access, out IntPtr tok);
  [DllImport("advapi32.dll", SetLastError=true)] static extern bool GetTokenInformation(IntPtr tok, int cls, IntPtr buf, int len, out int ret);
  [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthority(IntPtr sid, uint n);
  [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  public static string Of(int pid) {
    IntPtr p = OpenProcess(0x1000, false, pid); if (p == IntPtr.Zero) return "cannot open (higher integrity?)";
    IntPtr t; if (!OpenProcessToken(p, 8, out t)) { CloseHandle(p); return "cannot open token"; }
    int n; IntPtr b = Marshal.AllocHGlobal(256);
    GetTokenInformation(t, 25, b, 256, out n); IntPtr sid = Marshal.ReadIntPtr(b);
    int rid = Marshal.ReadInt32(GetSidSubAuthority(sid, (uint)Marshal.ReadByte(GetSidSubAuthorityCount(sid)) - 1));
    GetTokenInformation(t, 20, b, 256, out n); int elevated = Marshal.ReadInt32(b);
    GetTokenInformation(t, 29, b, 256, out n); int appc = Marshal.ReadInt32(b);
    Marshal.FreeHGlobal(b); CloseHandle(t); CloseHandle(p);
    return "integrity=0x" + rid.ToString("X") + " elevated=" + elevated + " appcontainer=" + appc;
  }
}
'@
foreach ($name in 'chrome', 'msedge', 'rusty-files', 'explorer') {
  Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1 | ForEach-Object { $name + ' pid=' + $_.Id + ' ' + [Tok]::Of($_.Id) }
}
