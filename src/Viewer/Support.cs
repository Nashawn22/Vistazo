using System.Runtime.InteropServices;
using System.Text;

namespace Vistazo;

// Parts adapted from WinMac-Dock (https://github.com/Asteski/WinMac-Dock), GPL-3.0.
internal static class Log
{
    public static readonly string DirectoryPath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Vistazo");
    private static readonly object gate = new();
    public static void Write(Exception ex) => Write(ex.ToString());
    public static void Write(string message)
    {
        try
        {
            lock (gate)
            {
                Directory.CreateDirectory(DirectoryPath);
                var file = new FileInfo(Path.Combine(DirectoryPath, "Vistazo.log"));
                if (file.Exists && file.Length > 512 * 1024) file.Delete();
                File.AppendAllText(file.FullName, DateTimeOffset.Now + " " + message + Environment.NewLine);
            }
        }
        catch { }
    }
}

internal static class Loc { public static string Items(int count) => count == 1 ? "1 elemento" : $"{count} elementos"; }

internal static class IconRaster
{
    public const uint NativeIconFlags = 0x1 | 0x4; // BIGGERSIZEOK | ICONONLY, never SCALEUP.
    public static int Pixels(double logicalSize, double scale) => Math.Clamp((int)Math.Ceiling(logicalSize * (double.IsFinite(scale) && scale > 0 ? scale : 1)), 16, 512);
    public static int ShellPixels(int requested, bool thumbnail) => thumbnail ? requested : requested <= 256 ? 256 : 512;
}

internal sealed record FolderEntry(string Path, string Name, bool IsFolder, DateTime Modified, DateTime Created, string Type);
internal sealed record FolderResult(IReadOnlyList<FolderEntry> Entries, string? Error);
internal static class FolderListing
{
    public static Task<FolderResult> ReadAsync(string path, CancellationToken token) => Task.Run(() =>
    {
        try
        {
            var rows = new List<FolderEntry>();
            foreach (var entry in new DirectoryInfo(path).EnumerateFileSystemInfos())
            {
                token.ThrowIfCancellationRequested();
                try
                {
                    if ((entry.Attributes & (FileAttributes.Hidden | FileAttributes.System)) != 0) continue;
                    rows.Add(new(entry.FullName, entry.Name, (entry.Attributes & FileAttributes.Directory) != 0, entry.LastWriteTimeUtc, entry.CreationTimeUtc, entry.Extension));
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
            return new FolderResult(rows, null);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ArgumentException) { return new FolderResult([], ex.Message); }
    }, token);
}

internal readonly record struct PixelRect(int Left, int Top, int Right, int Bottom)
{
    public int Width => Right - Left;
    public int Height => Bottom - Top;
    public bool Contains(int x, int y) => x >= Left && x < Right && y >= Top && y < Bottom;
}
internal sealed record MonitorData(nint Handle, PixelRect Bounds, PixelRect Work, bool Primary);

internal static class Native
{
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; public readonly PixelRect Pixels => new(Left, Top, Right, Bottom); }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] private struct MONITORINFO { public int Size; public RECT Monitor, Work; public uint Flags; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct SHFILEINFO { public nint Icon; public int IconIndex; public uint Attributes; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string DisplayName; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 80)] public string TypeName; }
    private delegate bool MonitorProc(nint monitor, nint dc, ref RECT rect, nint data);
    [DllImport("user32.dll")] private static extern bool EnumDisplayMonitors(nint dc, nint clip, MonitorProc callback, nint data);
    [DllImport("user32.dll", EntryPoint = "GetMonitorInfoW")] private static extern bool GetMonitorInfo(nint monitor, ref MONITORINFO info);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(nint hwnd, StringBuilder text, int count);
    [DllImport("shell32.dll")] private static extern int SHGetKnownFolderPath(ref Guid id, uint flags, nint token, out nint path);
    [DllImport("user32.dll")] public static extern nint GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(nint hwnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(nint hwnd, out uint process);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT point);
    [DllImport("user32.dll")] public static extern nint GetWindowLongPtrW(nint hwnd, int index);
    [DllImport("user32.dll")] public static extern nint SetWindowLongPtrW(nint hwnd, int index, nint value);
    [DllImport("user32.dll")] public static extern bool DestroyIcon(nint icon);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern nint SHGetFileInfo(string path, uint attrs, ref SHFILEINFO info, uint size, uint flags);
    public static string Class(nint hwnd) { var b = new StringBuilder(256); GetClassName(hwnd, b, b.Capacity); return b.ToString(); }
    public static string Downloads()
    {
        var id = new Guid("374DE290-123F-4565-9164-39C4925E467B");
        if (SHGetKnownFolderPath(ref id, 0, 0, out var path) != 0) return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
        try { return Marshal.PtrToStringUni(path)!; } finally { Marshal.FreeCoTaskMem(path); }
    }
    public static List<MonitorData> Monitors()
    {
        var result = new List<MonitorData>();
        MonitorProc add = (nint handle, nint dc, ref RECT rect, nint data) =>
        {
            var info = new MONITORINFO { Size = Marshal.SizeOf<MONITORINFO>() };
            GetMonitorInfo(handle, ref info);
            result.Add(new(handle, info.Monitor.Pixels, info.Work.Pixels, (info.Flags & 1) != 0));
            return true;
        };
        EnumDisplayMonitors(0, 0, add, 0);
        return result;
    }
}
