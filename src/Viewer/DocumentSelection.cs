using System.Text;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;

namespace Vistazo;

// Keeps scrolling while a selection is dragged past the edge.
internal sealed class DragScroll(ScrollViewer scroll, Action moved)
{
    private Microsoft.UI.Dispatching.DispatcherQueueTimer? timer;
    private Point last;
    public Point In(UIElement content) => scroll.TransformToVisual(content).TransformPoint(last);
    public void Update(PointerRoutedEventArgs e)
    {
        last = e.GetCurrentPoint(scroll).Position;
        if (Past(last.Y, scroll.ViewportHeight) == 0 && Past(last.X, scroll.ViewportWidth) == 0) { Stop(); return; }
        if (timer == null)
        {
            timer = scroll.DispatcherQueue.CreateTimer();
            timer.Interval = TimeSpan.FromMilliseconds(30);
            timer.Tick += (_, _) =>
            {
                scroll.ChangeView(scroll.HorizontalOffset + Past(last.X, scroll.ViewportWidth), scroll.VerticalOffset + Past(last.Y, scroll.ViewportHeight), null, true);
                moved();
            };
        }
        if (!timer.IsRunning) timer.Start();
    }
    public void Stop() => timer?.Stop();
    private static double Past(double at, double size) => at < 0 ? Math.Max(-70, at * .5 - 4) : at > size ? Math.Min(70, (at - size) * .5 + 4) : 0;
}

// Selecting text across the paragraphs and table cells of a document.
internal sealed class DocumentSelection : ICopySource
{
    private sealed record Shown(RichTextBlock Box, Canvas Layer, List<Run> Runs, int Length);
    private sealed class Surface : Grid { public Surface() => ProtectedCursor = InputSystemCursor.Create(InputSystemCursorShape.IBeam); }
    private readonly DocumentFile file;
    private readonly Action changed;
    // Every piece of text in reading order; a table row has one for each cell.
    private readonly List<(int Block, int Cell)> units = [];
    private readonly Dictionary<(int Block, int Cell), int> numbers = [];
    private readonly Dictionary<int, Shown> visible = [];
    private (int Unit, int Char)? anchor, end;
    private bool dragging;
    private DragScroll? edge;
    private static readonly SolidColorBrush marker = new(Windows.UI.Color.FromArgb(105, 0, 120, 215));

    public bool HasSelection => anchor != null && end != null && anchor != end;

    public DocumentSelection(DocumentFile file, Action changed)
    {
        this.file = file; this.changed = changed;
        for (int i = 0; i < file.Blocks.Count; i++)
        {
            int cells = file.Blocks[i].Kind switch { BlockKind.TableRow => file.Blocks[i].Cells.Count, BlockKind.Rule or BlockKind.Picture or BlockKind.Slide => 0, _ => 1 };
            for (int c = 0; c < cells; c++) { numbers[(i, c)] = units.Count; units.Add((i, c)); }
        }
    }
    private List<TextSpan> Spans(int unit) { var (block, cell) = units[unit]; return file.Blocks[block].Kind == BlockKind.TableRow ? file.Blocks[block].Cells[cell] : file.Blocks[block].Spans; }
    private int Length(int unit) => Spans(unit).Sum(s => s.Text.Length);

    // Holds the column of text and reads the mouse, margins included.
    public Grid Host(ScrollViewer scroll)
    {
        var host = new Surface { Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        edge = new DragScroll(scroll, () => { if (dragging) Extend(edge!.In(host)); });
        host.PointerPressed += (_, e) =>
        {
            var at = e.GetCurrentPoint(host);
            if (!at.Properties.IsLeftButtonPressed) return;
            var place = Locate(host, at.Position);
            if (place == null) return;
            if ((e.KeyModifiers & Windows.System.VirtualKeyModifiers.Shift) != 0 && anchor != null) Set(anchor, place);
            else Set(place, place);
            dragging = host.CapturePointer(e.Pointer);
        };
        host.PointerMoved += (_, e) => { if (!dragging) return; edge.Update(e); Extend(e.GetCurrentPoint(host).Position); };
        host.PointerReleased += (_, e) => { if (!dragging) return; Finish(); host.ReleasePointerCapture(e.Pointer); };
        host.PointerCaptureLost += (_, _) => Finish();
        host.DoubleTapped += (_, e) => { Finish(); Word(host, e.GetPosition(host)); };
        return host;

        void Extend(Point point) { if (anchor != null && Locate(host, point) is { } place && place != end) Set(anchor, place); }
        void Finish() { dragging = false; edge?.Stop(); }
    }
    public void Release() { dragging = false; edge?.Stop(); visible.Clear(); anchor = end = null; }

    // Wraps a text with the layer its selection is painted on.
    public FrameworkElement Selectable(RichTextBlock box, List<Run> runs, int block, int cell)
    {
        var layer = new Canvas { IsHitTestVisible = false };
        var holder = new Grid();
        holder.Children.Add(layer); holder.Children.Add(box);
        if (!numbers.TryGetValue((block, cell), out int unit)) return holder;
        var shown = new Shown(box, layer, runs, runs.Sum(r => r.Text.Length));
        visible[unit] = shown;
        box.SizeChanged += (_, _) => Paint(unit, shown);
        box.Unloaded += (_, _) => { if (visible.TryGetValue(unit, out var current) && ReferenceEquals(current, shown)) visible.Remove(unit); };
        return holder;
    }

    // Text under a point, or the nearest one.
    private (int Unit, int Char)? Locate(UIElement host, Point point)
    {
        (int Unit, Shown Shown, Point Local)? best = null;
        double bestDown = double.MaxValue, bestAcross = double.MaxValue;
        foreach (var (unit, shown) in visible)
        {
            if (!shown.Box.IsLoaded) continue;
            var local = host.TransformToVisual(shown.Box).TransformPoint(point);
            double down = Outside(local.Y, shown.Box.ActualHeight), across = Outside(local.X, shown.Box.ActualWidth);
            if (down > bestDown || down == bestDown && across >= bestAcross) continue;
            best = (unit, shown, local); bestDown = down; bestAcross = across;
        }
        if (best is not { } found) return null;
        var box = found.Shown.Box;
        if (found.Local.Y < -24) return (found.Unit, 0);
        if (found.Local.Y > box.ActualHeight + 24) return (found.Unit, found.Shown.Length);
        return (found.Unit, CharAt(found.Shown, new(Math.Clamp(found.Local.X, 0, Math.Max(0, box.ActualWidth)), Math.Clamp(found.Local.Y, 1, Math.Max(1, box.ActualHeight - 1)))));
    }
    private static double Outside(double at, double size) => at < 0 ? -at : at > size ? at - size : 0;
    private static int CharAt(Shown shown, Point point)
    {
        if (shown.Box.GetPositionFromPoint(point) is not { } position) return 0;
        int before = 0;
        foreach (var run in shown.Runs)
        {
            int start = run.ContentStart.Offset;
            if (position.Offset <= start) return before;
            if (position.Offset <= run.ContentEnd.Offset) return before + Math.Min(position.Offset - start, run.Text.Length);
            before += run.Text.Length;
        }
        return before;
    }
    private void Word(UIElement host, Point point)
    {
        if (Locate(host, point) is not { } at) return;
        string text = string.Concat(Spans(at.Unit).Select(s => s.Text));
        bool Letter(int i) => i >= 0 && i < text.Length && (char.IsLetterOrDigit(text[i]) || text[i] is '_' or '\'' or '-');
        int center = Letter(at.Char) ? at.Char : at.Char - 1;
        if (!Letter(center)) return;
        int first = center, last = center + 1;
        while (Letter(first - 1)) first--;
        while (Letter(last)) last++;
        Set((at.Unit, first), (at.Unit, last));
    }
    public void SelectAll() { if (units.Count > 0) Set((0, 0), (units.Count - 1, Length(units.Count - 1))); }

    private void Set((int, int)? from, (int, int)? to)
    {
        bool had = HasSelection;
        anchor = from; end = to;
        foreach (var (unit, shown) in visible) Paint(unit, shown);
        if (had != HasSelection) changed();
    }
    private ((int Unit, int Char) First, (int Unit, int Char) Last)? Range()
    {
        if (!HasSelection || anchor is not { } a || end is not { } b) return null;
        return a.CompareTo(b) <= 0 ? (a, b) : (b, a);
    }
    private static (int From, int To) Part(((int Unit, int Char) First, (int Unit, int Char) Last) range, int unit, int length) =>
        (unit == range.First.Unit ? Math.Min(length, range.First.Char) : 0, unit == range.Last.Unit ? Math.Min(length, range.Last.Char) : length);

    private void Paint(int unit, Shown shown)
    {
        try
        {
            if (Range() is not { } range || unit < range.First.Unit || unit > range.Last.Unit) { if (shown.Layer.Children.Count > 0) shown.Layer.Children.Clear(); return; }
            shown.Layer.Children.Clear();
            if (!visible.TryGetValue(unit, out var current) || !ReferenceEquals(current, shown) || shown.Box.ActualHeight <= 0) return;
            var (from, to) = Part(range, unit, shown.Length);
            while (from < to)
            {
                // One rectangle for each line of text.
                var first = Place(shown, from);
                int low = from, high = to - 1;
                while (low < high) { int middle = (low + high + 1) / 2; if (SameLine(first, Place(shown, middle))) low = middle; else high = middle - 1; }
                var last = Place(shown, low);
                var after = After(shown, low);
                double right = SameLine(first, after) ? Math.Max(last.Right, after.Right) : last.Right, top = Math.Min(first.Y, last.Y), bottom = Math.Max(first.Bottom, last.Bottom);
                var mark = new Border { Background = marker, Width = Math.Max(4, right - first.X), Height = Math.Max(4, bottom - top) };
                Canvas.SetLeft(mark, first.X); Canvas.SetTop(mark, top);
                shown.Layer.Children.Add(mark);
                from = low + 1;
            }
        }
        catch (Exception ex) { Log.Write(ex); }
    }
    private static bool SameLine(Rect a, Rect b) => Math.Abs(a.Y + a.Height / 2 - b.Y - b.Height / 2) < Math.Max(4, Math.Max(a.Height, b.Height) * .5);
    private static (Run Run, int At) Find(Shown shown, int index)
    {
        foreach (var run in shown.Runs)
        {
            if (index < run.Text.Length) return (run, index);
            index -= run.Text.Length;
        }
        return (shown.Runs[^1], Math.Max(0, shown.Runs[^1].Text.Length - 1));
    }
    private static Rect Place(Shown shown, int index)
    {
        var (run, at) = Find(shown, index);
        return (run.ContentStart.GetPositionAtOffset(at, LogicalDirection.Forward) ?? run.ContentStart).GetCharacterRect(LogicalDirection.Forward);
    }
    private static Rect After(Shown shown, int index)
    {
        var (run, at) = Find(shown, index);
        return (run.ContentStart.GetPositionAtOffset(at + 1, LogicalDirection.Backward) ?? run.ContentEnd).GetCharacterRect(LogicalDirection.Backward);
    }

    public Task<string> TextAsync()
    {
        if (Range() is not { } range) return Task.FromResult("");
        return Task.Run(() =>
        {
            var result = new StringBuilder();
            int block = -1;
            for (int unit = range.First.Unit; unit <= range.Last.Unit; unit++)
            {
                var (at, cell) = units[unit];
                var kind = file.Blocks[at].Kind;
                if (at == block) result.Append('\t');
                else if (block >= 0)
                {
                    result.Append("\r\n");
                    for (int between = block + 1; between < at; between++) if (file.Blocks[between].Kind == BlockKind.Slide) result.Append("\r\n").Append(file.Blocks[between].Marker).Append("\r\n");
                }
                block = at;
                string text = string.Concat(Spans(unit).Select(s => s.Text));
                var (from, to) = Part(range, unit, text.Length);
                if (kind == BlockKind.Item && from == 0 && (unit > range.First.Unit || to == text.Length) && range.First.Unit != range.Last.Unit) result.Append(new string(' ', file.Blocks[at].Level * 2)).Append(file.Blocks[at].Marker).Append(' ');
                if (to > from) result.Append(kind == BlockKind.TableRow ? text[from..to].Replace('\n', ' ') : text[from..to].Replace("\r", "").Replace("\n", "\r\n"));
            }
            return result.ToString();
        });
    }
}
