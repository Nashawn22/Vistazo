using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Vistazo;

// PDF pages through PDFium (Chrome's engine), loaded with the first PDF.
// PDFium is not thread-safe, so every call goes through one lock, off the UI thread.
internal sealed unsafe partial class PdfFile : IDisposable
{
    private const string Library = "pdfium.dll";
    public static bool Available => File.Exists(Path.Combine(AppContext.BaseDirectory, Library));
    private static readonly object gate = new();
    private static bool initialized;

    private readonly FileStream stream;
    private GCHandle self;
    private FileAccessInfo* access;
    private nint document;
    private bool disposed;
    public int PageCount { get; }
    // Height / width of the first pages; the rest are assumed like the first until drawn.
    public double[] Ratios { get; }
    public double Ratio(int index) => index < Ratios.Length ? Ratios[index] : Ratios[0];

    public static void Warm() { if (Available) _ = Task.Run(() => { lock (gate) if (!initialized) { FPDF_InitLibrary(); initialized = true; } }); }
    public static Task<PdfFile> OpenAsync(string path) => Task.Run(() => new PdfFile(path));

    private PdfFile(string path)
    {
        stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        try
        {
            if (stream.Length is 0 or > uint.MaxValue) throw new InvalidDataException("Unsupported PDF size.");
            lock (gate)
            {
                if (!initialized) { FPDF_InitLibrary(); initialized = true; }
                self = GCHandle.Alloc(this);
                access = (FileAccessInfo*)NativeMemory.AllocZeroed((nuint)sizeof(FileAccessInfo));
                access->Length = (uint)stream.Length; access->Read = &ReadBlock; access->Parameter = GCHandle.ToIntPtr(self);
                document = FPDF_LoadCustomDocument(access, null);
                if (document == 0) throw new InvalidDataException("The PDF could not be opened.");
                PageCount = FPDF_GetPageCount(document);
                if (PageCount < 1) throw new InvalidDataException("The PDF has no pages.");
                Ratios = new double[Math.Min(PageCount, 200)];
                for (int i = 0; i < Ratios.Length; i++)
                    Ratios[i] = FPDF_GetPageSizeByIndexF(document, i, out var size) != 0 && size.Width > 0 ? Math.Clamp(size.Height / size.Width, .05, 20) : i > 0 ? Ratios[0] : 1.414;
            }
        }
        catch { Dispose(); throw; }
    }

    // BGRA pixels, or null when the page is no longer wanted.
    public Task<(byte[] Pixels, int Width, int Height)?> RenderAsync(int index, int width, Func<bool> wanted) => Task.Run<(byte[], int, int)?>(() =>
    {
        lock (gate)
        {
            if (disposed || !wanted()) return null;
            double ratio = FPDF_GetPageSizeByIndexF(document, index, out var size) != 0 && size.Width > 0 ? Math.Clamp(size.Height / size.Width, .05, 20) : Ratios[0];
            int height = Math.Clamp((int)Math.Round(width * ratio), 1, 12000);
            var pixels = new byte[width * height * 4];
            fixed (byte* data = pixels)
            {
                nint bitmap = FPDFBitmap_CreateEx(width, height, 4, data, width * 4);
                if (bitmap == 0) return null;
                try
                {
                    FPDFBitmap_FillRect(bitmap, 0, 0, width, height, 0xFFFFFFFF);
                    nint page = FPDF_LoadPage(document, index);
                    if (page == 0) return (pixels, width, height);
                    // Annotations + LCD-optimized text.
                    FPDF_RenderPageBitmap(bitmap, page, 0, 0, width, height, 0, 0x01 | 0x02);
                    FPDF_ClosePage(page);
                }
                finally { FPDFBitmap_Destroy(bitmap); }
            }
            return (pixels, width, height);
        }
    });

    public void Dispose()
    {
        // A page may be drawing; never make the UI wait for it.
        Task.Run(() =>
        {
            lock (gate)
            {
                if (disposed) return;
                disposed = true;
                CloseTextPages();
                if (document != 0) FPDF_CloseDocument(document);
                document = 0;
                if (access != null) NativeMemory.Free(access);
                access = null;
                if (self.IsAllocated) self.Free();
                stream.Dispose();
            }
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReadBlock(nint parameter, uint position, byte* buffer, uint size)
    {
        try
        {
            if (GCHandle.FromIntPtr(parameter).Target is not PdfFile file) return 0;
            file.stream.Position = position;
            file.stream.ReadExactly(new Span<byte>(buffer, (int)size));
            return 1;
        }
        catch { return 0; }
    }

    [StructLayout(LayoutKind.Sequential)] private struct PageSize { public float Width, Height; }
    [StructLayout(LayoutKind.Sequential)] private struct FileAccessInfo { public uint Length; public delegate* unmanaged[Cdecl]<nint, uint, byte*, uint, int> Read; public nint Parameter; }
    [DllImport(Library)] private static extern void FPDF_InitLibrary();
    [DllImport(Library)] private static extern nint FPDF_LoadCustomDocument(FileAccessInfo* access, byte* password);
    [DllImport(Library)] private static extern void FPDF_CloseDocument(nint document);
    [DllImport(Library)] private static extern int FPDF_GetPageCount(nint document);
    [DllImport(Library)] private static extern int FPDF_GetPageSizeByIndexF(nint document, int index, out PageSize size);
    [DllImport(Library)] private static extern nint FPDF_LoadPage(nint document, int index);
    [DllImport(Library)] private static extern void FPDF_ClosePage(nint page);
    [DllImport(Library)] private static extern nint FPDFBitmap_CreateEx(int width, int height, int format, void* data, int stride);
    [DllImport(Library)] private static extern void FPDFBitmap_FillRect(nint bitmap, int left, int top, int width, int height, uint color);
    [DllImport(Library)] private static extern void FPDF_RenderPageBitmap(nint bitmap, nint page, int x, int y, int width, int height, int rotate, int flags);
    [DllImport(Library)] private static extern void FPDFBitmap_Destroy(nint bitmap);
}
