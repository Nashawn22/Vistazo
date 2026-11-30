using System.Runtime.InteropServices;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.FileProperties;
using Windows.Storage.Streams;

namespace Vistazo;

// Icons and thumbnails of files. Adapted from WinMac-Dock
// (https://github.com/Asteski/WinMac-Dock), GPL-3.0.
internal static class IconService
{
    private static readonly Dictionary<string, (string Stamp, ImageSource Image)> flyoutCache = new(StringComparer.OrdinalIgnoreCase);
    private static readonly Dictionary<string, ImageSource> cache = new(StringComparer.OrdinalIgnoreCase);
    private static Microsoft.UI.Dispatching.DispatcherQueueTimer? idle;
    private static int generation, revision;
    private static bool darkTheme;
    // XAML can read the backing bitmap again when a cached source is attached to a
    // new Image; it must live as long as its source.
    private static readonly System.Runtime.CompilerServices.ConditionalWeakTable<ImageSource, SoftwareBitmap> backing = new();

    public static void SetTheme(bool dark)
    {
        if (darkTheme == dark) return;
        darkTheme = dark; revision++; cache.Clear(); flyoutCache.Clear();
    }
    private static void ResetIdle()
    {
        if (idle == null)
        {
            idle = Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread().CreateTimer();
            idle.Interval = TimeSpan.FromMinutes(2);
            idle.IsRepeating = false;
            idle.Tick += (_, _) => { generation++; flyoutCache.Clear(); };
        }
        idle.Stop();
        idle.Start();
    }
    private static string Stamp(string path) { var info = new FileInfo(path); return $"{revision}|{info.LastWriteTimeUtc.Ticks}|{(info.Exists ? info.Length : 0)}"; }

    // Already decoded: can be placed in the same frame as its cell.
    public static ImageSource? TryGetFlyout(string path, bool thumbnail, int pixels)
    {
        if (!thumbnail && FolderArt.For(path) is { } art) return cache.GetValueOrDefault(art + "|" + pixels);
        try { return flyoutCache.TryGetValue($"{path}|{thumbnail}|{pixels}", out var cached) && cached.Stamp == Stamp(path) ? cached.Image : null; }
        catch { return null; }
    }
    public static async Task<ImageSource?> LoadFlyout(string path, bool thumbnail, int pixels)
    {
        if (!thumbnail && FolderArt.For(path) is { } art) return await Load(art, imageFile: true, requestedPixels: pixels);
        ResetIdle();
        int started = generation, theme = revision;
        string stamp;
        try { stamp = Stamp(path); }
        catch { return await Read(path, thumbnail, pixels); }
        string key = $"{path}|{thumbnail}|{pixels}";
        if (flyoutCache.TryGetValue(key, out var cached) && cached.Stamp == stamp) return cached.Image;
        var image = await Read(path, thumbnail, pixels);
        if (image != null && started == generation && theme == revision)
        {
            if (flyoutCache.Count >= 2048) flyoutCache.Remove(flyoutCache.Keys.First());
            flyoutCache[key] = (stamp, image);
        }
        return image;
    }
    // Shared artwork: a picture file, or the icon of a folder.
    public static async Task<ImageSource?> Load(string path, bool imageFile = false, int requestedPixels = 64)
    {
        string key = path + "|" + requestedPixels;
        if (cache.TryGetValue(key, out var known)) return known;
        var image = await Read(path, imageFile, requestedPixels);
        if (image != null) Remember(key, image);
        return image;
    }
    // Asks only for the extension's icon, without opening any file.
    public static async Task<ImageSource?> LoadFileTypeIcon(string path, int pixels)
    {
        var extension = Path.GetExtension(path);
        var key = "filetype:" + extension + "|" + pixels;
        if (cache.TryGetValue(key, out var cached)) return cached;
        try
        {
            var bytes = await Task.Run(() => ReadFileIcon("file" + extension, true));
            var image = bytes == null ? null : await Decode(bytes, pixels);
            if (image != null) Remember(key, image);
            return image;
        }
        catch { return null; }
    }
    private static void Remember(string key, ImageSource image)
    {
        if (cache.Count >= 256) cache.Remove(cache.Keys.First());
        cache[key] = image;
    }

    private static readonly HashSet<string> pictures = new(StringComparer.OrdinalIgnoreCase) { ".png", ".jpg", ".jpeg", ".bmp", ".gif", ".webp" };
    private static async Task<ImageSource?> Read(string path, bool thumbnail, int pixels)
    {
        try
        {
            var type = Path.GetExtension(path).ToLowerInvariant();
            bool shellThumbnail = thumbnail && type is not (".lnk" or ".url" or ".exe" or ".ico");
            if (thumbnail && pictures.Contains(type))
            {
                try
                {
                    using var file = await Task.Run(() => new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete));
                    using var source = file.AsRandomAccessStream();
                    return await Decode(source, pixels);
                }
                catch { shellThumbnail = false; } // syncing or locked: its icon instead
            }
            if (shellThumbnail && await Task.Run(() => File.Exists(path)))
            {
                try
                {
                    var file = await StorageFile.GetFileFromPathAsync(path);
                    using var thumb = await file.GetThumbnailAsync(ThumbnailMode.SingleItem, (uint)pixels, ThumbnailOptions.None);
                    if (thumb is { Type: ThumbnailType.Image }) return await Decode(thumb, pixels);
                }
                catch { shellThumbnail = false; }
            }
            var bytes = await Task.Run(() => ReadShellImage(path, shellThumbnail, pixels));
            return bytes == null ? null : await Decode(bytes, pixels);
        }
        catch { return null; }
    }
    private static async Task<ImageSource> Decode(byte[] bytes, int pixels)
    {
        using var stream = new InMemoryRandomAccessStream();
        using (var writer = new DataWriter(stream.GetOutputStreamAt(0))) { writer.WriteBytes(bytes); await writer.StoreAsync(); await writer.FlushAsync(); }
        stream.Seek(0);
        return await Decode(stream, pixels);
    }
    private static async Task<ImageSource> Decode(IRandomAccessStream stream, int pixels)
    {
        var decoder = await BitmapDecoder.CreateAsync(stream);
        var frame = await decoder.GetFrameAsync(0);
        double ratio = Math.Min(1, pixels / (double)Math.Max(frame.PixelWidth, frame.PixelHeight));
        var transform = new BitmapTransform { ScaledWidth = Math.Max(1u, (uint)Math.Round(frame.PixelWidth * ratio)), ScaledHeight = Math.Max(1u, (uint)Math.Round(frame.PixelHeight * ratio)), InterpolationMode = BitmapInterpolationMode.Fant };
        var bitmap = await frame.GetSoftwareBitmapAsync(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied, transform, ExifOrientationMode.RespectExifOrientation, ColorManagementMode.ColorManageToSRgb);
        var image = new SoftwareBitmapSource();
        try { await image.SetBitmapAsync(bitmap); }
        catch { bitmap.Dispose(); throw; }
        backing.Add(image, bitmap);
        return image;
    }

    private static byte[]? ReadShellImage(string path, bool thumbnail, int pixels)
    {
        var iid = typeof(IImageFactory).GUID;
        if (SHCreateItemFromParsingName(path, 0, ref iid, out var factory) == 0)
        {
            try
            {
                int size = IconRaster.ShellPixels(pixels, thumbnail);
                if (factory.GetImage(new SIZE { Width = size, Height = size }, thumbnail ? 9u : IconRaster.NativeIconFlags, out var bitmap) == 0)
                {
                    try { return PreserveAlpha(bitmap); }
                    finally { DeleteObject(bitmap); }
                }
            }
            finally { Marshal.ReleaseComObject(factory); }
        }
        return thumbnail ? ReadShellImage(path, false, pixels) : ReadFileIcon(path);
    }
    private static byte[]? ReadFileIcon(string path, bool fileType = false)
    {
        var info = new Native.SHFILEINFO { DisplayName = "", TypeName = "" };
        if (Native.SHGetFileInfo(path, fileType ? 0x80u : 0u, ref info, (uint)Marshal.SizeOf<Native.SHFILEINFO>(), fileType ? 0x110u : 0x100u) == 0 || info.Icon == 0) return null;
        try { using var icon = System.Drawing.Icon.FromHandle(info.Icon); using var bitmap = icon.ToBitmap(); using var stream = new MemoryStream(); bitmap.Save(stream, System.Drawing.Imaging.ImageFormat.Png); return stream.ToArray(); }
        finally { Native.DestroyIcon(info.Icon); }
    }
    private static byte[]? PreserveAlpha(nint handle)
    {
        if (GetObject(handle, Marshal.SizeOf<BitmapObject>(), out var obj) == 0 || obj.Width <= 0 || obj.Height <= 0) return null;
        var info = new BitmapInfo { Size = 40, Width = obj.Width, Height = -obj.Height, Planes = 1, Bits = 32 };
        var bytes = new byte[obj.Width * obj.Height * 4];
        var dc = GetDC(0);
        try { if (GetDIBits(dc, handle, 0, (uint)obj.Height, bytes, ref info, 0) == 0) return null; }
        finally { ReleaseDC(0, dc); }
        if (!Enumerable.Range(0, obj.Width * obj.Height).Any(i => bytes[i * 4 + 3] != 0))
            for (var i = 3; i < bytes.Length; i += 4) bytes[i] = 255;
        using var bitmap = new System.Drawing.Bitmap(obj.Width, obj.Height, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        var data = bitmap.LockBits(new System.Drawing.Rectangle(0, 0, obj.Width, obj.Height), System.Drawing.Imaging.ImageLockMode.WriteOnly, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        try { for (var row = 0; row < obj.Height; row++) Marshal.Copy(bytes, row * obj.Width * 4, data.Scan0 + row * data.Stride, obj.Width * 4); }
        finally { bitmap.UnlockBits(data); }
        using var stream = new MemoryStream();
        bitmap.Save(stream, System.Drawing.Imaging.ImageFormat.Png);
        return stream.ToArray();
    }
    [StructLayout(LayoutKind.Sequential)] private struct SIZE { public int Width, Height; }
    [ComImport, Guid("BCC18B79-BA16-442F-80C4-8A59C30C463B"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IImageFactory { [PreserveSig] int GetImage(SIZE size, uint flags, out nint bitmap); }
    [StructLayout(LayoutKind.Sequential)] private struct BitmapInfo { public uint Size; public int Width, Height; public ushort Planes, Bits; public uint Compression, ImageSize; public int XPixels, YPixels; public uint Used, Important; }
    [StructLayout(LayoutKind.Sequential)] private struct BitmapObject { public int Type, Width, Height, WidthBytes; public ushort Planes, BitsPixel; public nint Bits; }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] private static extern int SHCreateItemFromParsingName(string path, nint context, ref Guid iid, [MarshalAs(UnmanagedType.Interface)] out IImageFactory item);
    [DllImport("gdi32.dll")] private static extern bool DeleteObject(nint obj);
    [DllImport("gdi32.dll", EntryPoint = "GetObjectW")] private static extern int GetObject(nint bitmap, int size, out BitmapObject info);
    [DllImport("gdi32.dll")] private static extern int GetDIBits(nint dc, nint bitmap, uint start, uint lines, byte[] bytes, ref BitmapInfo info, uint usage);
    [DllImport("user32.dll")] private static extern nint GetDC(nint window);
    [DllImport("user32.dll")] private static extern int ReleaseDC(nint window, nint dc);
}
