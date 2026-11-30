using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;

namespace Vistazo;

// Text inside PDF pages. Positions are fractions of the page (0..1), so they do not
// depend on the size the page is shown at.
internal sealed unsafe partial class PdfFile
{
    internal readonly record struct Box(double Left, double Top, double Right, double Bottom);
    private readonly Dictionary<int, (nint Page, nint Text)> textPages = [];
    private const int Grid = 20000;

    private (nint Page, nint Text) TextPage(int index)
    {
        if (textPages.TryGetValue(index, out var known)) return known;
        if (textPages.Count >= 24) CloseTextPages();
        nint page = FPDF_LoadPage(document, index);
        return textPages[index] = (page, page == 0 ? 0 : FPDFText_LoadPage(page));
    }
    private void CloseTextPages()
    {
        foreach (var (page, text) in textPages.Values)
        {
            if (text != 0) FPDFText_ClosePage(text);
            if (page != 0) FPDF_ClosePage(page);
        }
        textPages.Clear();
    }
    private Task<T> Query<T>(T fallback, Func<T> question) => Task.Run(() => { lock (gate) return disposed ? fallback : question(); });

    // Character under (or, when dragging, nearest to) a point; -1 when there is none.
    public Task<int> CharAtAsync(int page, double x, double y, bool nearest) => Query(-1, () =>
    {
        var (handle, text) = TextPage(page);
        if (text == 0) return -1;
        double px, py;
        FPDF_DeviceToPage(handle, 0, 0, Grid, Grid, 0, (int)(x * Grid), (int)(y * Grid), &px, &py);
        foreach (var (tx, ty) in nearest ? new[] { (4.0, 4.0), (40.0, 8.0), (300.0, 12.0), (2000.0, 30.0) } : [(4.0, 4.0)])
        {
            int found = FPDFText_GetCharIndexAtPos(text, px, py, tx, ty);
            if (found >= 0) return found;
        }
        return -1;
    });
    public Task<int> CharCountAsync(int page) => Query(0, () => TextPage(page) is { Text: not 0 } p ? Math.Max(0, FPDFText_CountChars(p.Text)) : 0);
    public Task<Box[]> BoxesAsync(int page, int start, int count) => Query(Array.Empty<Box>(), () =>
    {
        var (handle, text) = TextPage(page);
        if (text == 0 || count <= 0) return [];
        int n = FPDFText_CountRects(text, start, count);
        var boxes = new List<Box>();
        for (int i = 0; i < Math.Min(n, 4000); i++)
        {
            double left, top, right, bottom;
            if (FPDFText_GetRect(text, i, &left, &top, &right, &bottom) == 0) continue;
            int x1, y1, x2, y2;
            FPDF_PageToDevice(handle, 0, 0, Grid, Grid, 0, left, top, &x1, &y1);
            FPDF_PageToDevice(handle, 0, 0, Grid, Grid, 0, right, bottom, &x2, &y2);
            boxes.Add(new(Math.Min(x1, x2) / (double)Grid, Math.Min(y1, y2) / (double)Grid, Math.Max(x1, x2) / (double)Grid, Math.Max(y1, y2) / (double)Grid));
        }
        return [.. boxes];
    });
    public Task<string> TextAsync(int page, int start, int count) => Query("", () => Text(page, start, count));
    private string Text(int page, int start, int count)
    {
        var (_, text) = TextPage(page);
        if (text == 0 || count <= 0) return "";
        var buffer = new char[count + 1];
        int written;
        fixed (char* data = buffer) written = FPDFText_GetText(text, start, count, data);
        return new string(buffer, 0, Math.Max(0, Math.Min(written - 1, count))).Replace("￾", "").Replace("\0", "");
    }
    // Whole word around a character, as an inclusive range.
    public Task<(int First, int Last)> WordAsync(int page, int at) => Query((at, at), () =>
    {
        var (_, text) = TextPage(page);
        if (text == 0) return (at, at);
        int total = FPDFText_CountChars(text), from = Math.Max(0, at - 100);
        bool Letter(int i) => i >= 0 && i < total && FPDFText_GetUnicode(text, i) is var c && (c > 0xFFFF || char.IsLetterOrDigit((char)c) || c is '_' or '\'' or '-');
        if (!Letter(at)) return (at, at);
        int first = at, last = at;
        while (first > from && Letter(first - 1)) first--;
        while (last < at + 100 && Letter(last + 1)) last++;
        return (first, last);
    });

    [DllImport(Library)] private static extern nint FPDFText_LoadPage(nint page);
    [DllImport(Library)] private static extern void FPDFText_ClosePage(nint text);
    [DllImport(Library)] private static extern int FPDFText_CountChars(nint text);
    [DllImport(Library)] private static extern uint FPDFText_GetUnicode(nint text, int index);
    [DllImport(Library)] private static extern int FPDFText_GetCharIndexAtPos(nint text, double x, double y, double toleranceX, double toleranceY);
    [DllImport(Library)] private static extern int FPDFText_CountRects(nint text, int start, int count);
    [DllImport(Library)] private static extern int FPDFText_GetRect(nint text, int index, double* left, double* top, double* right, double* bottom);
    [DllImport(Library)] private static extern int FPDFText_GetText(nint text, int start, int count, char* buffer);
    [DllImport(Library)] private static extern int FPDF_DeviceToPage(nint page, int x, int y, int width, int height, int rotate, int deviceX, int deviceY, double* pageX, double* pageY);
    [DllImport(Library)] private static extern int FPDF_PageToDevice(nint page, int x, int y, int width, int height, int rotate, double pageX, double pageY, int* deviceX, int* deviceY);
}

// Selecting text with the mouse across the pages on screen.
internal sealed class PdfSelection : ICopySource
{
    private readonly PdfFile document;
    private readonly ItemsRepeater pages;
    private readonly Dictionary<int, Border> visible = [];
    private readonly Action changed;
    private (int Page, int Char)? anchor, end;
    private bool dragging, asking;
    private Point? pending;
    private int revision;
    public bool HasSelection => anchor != null && end != null;

    public PdfSelection(PdfFile document, ItemsRepeater pages, Action changed)
    {
        this.document = document; this.pages = pages; this.changed = changed;
        pages.PointerPressed += Pressed;
        pages.PointerMoved += (_, e) => { if (dragging) { pending = e.GetCurrentPoint(pages).Position; Follow(); } };
        pages.PointerReleased += (_, e) => { if (dragging) { dragging = false; pages.ReleasePointerCapture(e.Pointer); } };
        pages.PointerCaptureLost += (_, _) => dragging = false;
        pages.DoubleTapped += DoubleTapped;
    }
    public void PageShown(int index, Border holder) { visible[index] = holder; _ = Paint(index, holder); }
    public void PageHidden(int index, Border holder) { if (visible.TryGetValue(index, out var current) && ReferenceEquals(current, holder)) visible.Remove(index); Layer(holder)?.Children.Clear(); }

    private static Canvas? Layer(Border holder) => holder.Child is Microsoft.UI.Xaml.Controls.Grid grid ? grid.Children[1] as Canvas : null;

    // Page under a point, or the nearest one, with the position inside it.
    private (int Page, double X, double Y)? Locate(Point point)
    {
        (int Page, double X, double Y)? best = null;
        double distance = double.MaxValue;
        foreach (var (index, holder) in visible)
        {
            if (!holder.IsLoaded || holder.ActualHeight <= 0) continue;
            var origin = holder.TransformToVisual(pages).TransformPoint(new Point());
            double y = point.Y - origin.Y, away = y < 0 ? -y : y > holder.ActualHeight ? y - holder.ActualHeight : 0;
            if (away >= distance) continue;
            distance = away;
            best = (index, Math.Clamp((point.X - origin.X) / holder.ActualWidth, 0, 1), Math.Clamp(y / holder.ActualHeight, 0, 1));
        }
        return best;
    }

    private async void Pressed(object sender, PointerRoutedEventArgs e)
    {
        try
        {
            var current = e.GetCurrentPoint(pages);
            if (!current.Properties.IsLeftButtonPressed) return;
            int request = ++revision;
            var at = Locate(current.Position);
            Set(null, null);
            if (at is not { } place) return;
            dragging = true;
            pages.CapturePointer(e.Pointer);
            // From a margin, the selection starts at the nearest text.
            int index = await document.CharAtAsync(place.Page, place.X, place.Y, nearest: true);
            if (request != revision || index < 0) return;
            anchor = (place.Page, index);
            if (dragging) Follow();
        }
        catch (Exception ex) { Log.Write(ex); }
    }

    // One question at a time, always for the newest position.
    private async void Follow()
    {
        if (asking) return;
        asking = true;
        try
        {
            while (pending is { } point && anchor != null)
            {
                pending = null;
                int request = revision;
                if (Locate(point) is not { } place) break;
                int index = await document.CharAtAsync(place.Page, place.X, place.Y, nearest: true);
                if (request != revision) break;
                if (index >= 0 && anchor is { } from && (place.Page, index) != end && (end != null || (place.Page, index) != from)) Set(from, (place.Page, index));
            }
        }
        catch (Exception ex) { Log.Write(ex); }
        finally { asking = false; }
    }

    private async void DoubleTapped(object sender, DoubleTappedRoutedEventArgs e)
    {
        try
        {
            if (Locate(e.GetPosition(pages)) is not { } place) return;
            int request = ++revision;
            int index = await document.CharAtAsync(place.Page, place.X, place.Y, nearest: false);
            if (index < 0 || request != revision) return;
            var (first, last) = await document.WordAsync(place.Page, index);
            if (request == revision) Set((place.Page, first), (place.Page, last));
        }
        catch (Exception ex) { Log.Write(ex); }
    }

    public async void SelectAll()
    {
        try
        {
            int request = ++revision, last = document.PageCount - 1;
            int count = await document.CharCountAsync(last);
            if (request == revision) Set((0, 0), (last, Math.Max(0, count - 1)));
        }
        catch (Exception ex) { Log.Write(ex); }
    }

    private void Set((int, int)? from, (int, int)? to)
    {
        bool had = HasSelection;
        anchor = from; end = to;
        foreach (var (index, holder) in visible) _ = Paint(index, holder);
        if (had != HasSelection) changed();
    }
    private ((int Page, int Char) First, (int Page, int Char) Last)? Range()
    {
        if (anchor is not { } a || end is not { } b) return null;
        return a.Page < b.Page || (a.Page == b.Page && a.Char <= b.Char) ? (a, b) : (b, a);
    }
    private async Task<(int Start, int Count)?> OnPage(int index)
    {
        if (Range() is not { } range || index < range.First.Page || index > range.Last.Page) return null;
        int start = index == range.First.Page ? range.First.Char : 0;
        int stop = index == range.Last.Page ? range.Last.Char : await document.CharCountAsync(index) - 1;
        return stop < start ? null : (start, stop - start + 1);
    }

    private static readonly SolidColorBrush marker = new(Windows.UI.Color.FromArgb(90, 0, 120, 215));
    private readonly Dictionary<int, int> painted = [];
    private async Task Paint(int index, Border holder)
    {
        try
        {
            int turn = painted[index] = painted.GetValueOrDefault(index) + 1;
            PdfFile.Box[] boxes = await OnPage(index) is { } part ? await document.BoxesAsync(index, part.Start, part.Count) : [];
            if (painted[index] != turn || !visible.TryGetValue(index, out var current) || !ReferenceEquals(current, holder) || Layer(holder) is not { } layer) return;
            layer.Children.Clear();
            foreach (var box in boxes)
            {
                var mark = new Border { Background = marker, IsHitTestVisible = false, Width = Math.Max(1, (box.Right - box.Left) * holder.Width), Height = Math.Max(1, (box.Bottom - box.Top) * holder.Height) };
                Canvas.SetLeft(mark, box.Left * holder.Width); Canvas.SetTop(mark, box.Top * holder.Height);
                layer.Children.Add(mark);
            }
        }
        catch (Exception ex) { Log.Write(ex); }
    }

    public async Task<string> TextAsync()
    {
        if (Range() is not { } range) return "";
        var parts = new List<string>();
        for (int page = range.First.Page; page <= range.Last.Page; page++)
            if (await OnPage(page) is { } part) parts.Add(await document.TextAsync(page, part.Start, part.Count));
        return string.Join("\r\n", parts);
    }

    // Win32 clipboard: works although the preview is never the active program.
    public static bool Copy(string text)
    {
        if (text.Length == 0) return false;
        for (int attempt = 0; attempt < 5; attempt++)
        {
            if (!OpenClipboard(0)) { Thread.Sleep(15); continue; }
            try
            {
                EmptyClipboard();
                nint memory = GlobalAlloc(2, (nuint)((text.Length + 1) * 2));
                if (memory == 0) return false;
                nint data = GlobalLock(memory);
                Marshal.Copy(text.ToCharArray(), 0, data, text.Length);
                Marshal.WriteInt16(data, text.Length * 2, 0);
                GlobalUnlock(memory);
                return SetClipboardData(13, memory) != 0;
            }
            finally { CloseClipboard(); }
        }
        return false;
    }
    [DllImport("user32.dll")] private static extern bool OpenClipboard(nint owner);
    [DllImport("user32.dll")] private static extern bool EmptyClipboard();
    [DllImport("user32.dll")] private static extern bool CloseClipboard();
    [DllImport("user32.dll")] private static extern nint SetClipboardData(uint format, nint memory);
    [DllImport("kernel32.dll")] private static extern nint GlobalAlloc(uint flags, nuint size);
    [DllImport("kernel32.dll")] private static extern nint GlobalLock(nint memory);
    [DllImport("kernel32.dll")] private static extern bool GlobalUnlock(nint memory);
}
