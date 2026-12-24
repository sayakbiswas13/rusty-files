param([Parameter(Mandatory)][string]$File)
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class SH3 {
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)] static extern int SHParseDisplayName(string name, IntPtr bc, out IntPtr pidl, uint sfgaoIn, out uint sfgaoOut);
  [DllImport("shell32.dll")] static extern int SHOpenFolderAndSelectItems(IntPtr folder, uint count, IntPtr items, uint flags);
  [DllImport("shell32.dll")] static extern void ILFree(IntPtr pidl);
  public static string Go(string file) {
    IntPtr item; uint o; int hr = SHParseDisplayName(file, IntPtr.Zero, out item, 0, out o);
    string s = "parse=0x" + hr.ToString("X8") + " pidl=" + (item != IntPtr.Zero);
    var t = System.Diagnostics.Stopwatch.StartNew();
    hr = SHOpenFolderAndSelectItems(item, 0, IntPtr.Zero, 0);
    s += " select=0x" + hr.ToString("X8") + " in " + t.ElapsedMilliseconds + " ms apartment=" + System.Threading.Thread.CurrentThread.GetApartmentState();
    ILFree(item); return s;
  }
}
'@
[SH3]::Go($File)
