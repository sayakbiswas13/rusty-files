param([Parameter(Mandatory)][string]$File)
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class SH4 {
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)] static extern int SHParseDisplayName(string name, IntPtr bc, out IntPtr pidl, uint sfgaoIn, out uint sfgaoOut);
  [DllImport("shell32.dll")] static extern int SHOpenFolderAndSelectItems(IntPtr folder, uint count, IntPtr items, uint flags);
  [DllImport("shell32.dll")] static extern void ILFree(IntPtr pidl);
  public static string Go(string file) {
    IntPtr item; uint o; int hr = SHParseDisplayName(file, IntPtr.Zero, out item, 0, out o);
    string s = "parse=0x" + hr.ToString("X8") + " pidl=" + (item != IntPtr.Zero);
    var t = System.Diagnostics.Stopwatch.StartNew();
    IntPtr folder; SHParseDisplayName(System.IO.Path.GetDirectoryName(file), IntPtr.Zero, out folder, 0, out o);
    IntPtr arr = Marshal.AllocHGlobal(IntPtr.Size); Marshal.WriteIntPtr(arr, item);
    // The way Chromium calls it: the folder, plus the file's whole item list.
    hr = SHOpenFolderAndSelectItems(folder, 1, arr, 0);
    s += " select=0x" + hr.ToString("X8") + " in " + t.ElapsedMilliseconds + " ms apartment=" + System.Threading.Thread.CurrentThread.GetApartmentState();
    ILFree(item); return s;
  }
}
'@
[SH4]::Go($File)
