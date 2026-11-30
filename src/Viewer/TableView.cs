using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Hosting;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;

namespace Vistazo;

// Something in the preview that Ctrl+C can copy.
internal interface ICopySource
{
    bool HasSelection { get; }
    Task<string> TextAsync();
    void SelectAll();
}

// a sheet with letters, row numbers and tabs. Only the cells on screen exist,
// in both directions, so size does not matter. Clicking a cell shows all its text.
internal sealed class TableView : ICopySource
{
    private const double RowHeight = 26, HeaderHeight = 26, TextInset = 7;
    private readonly TableFile file;
    private readonly Action changed;
    private readonly Brush line = Solid(38, 128, 128, 128), strong = Solid(80, 128, 128, 128), shade = Solid(20, 128, 128, 128), mark = Solid(255, 0, 120, 215), picked = Solid(40, 128, 128, 128), clear = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
    private readonly Canvas cells = new(), letters = new() { VerticalAlignment = VerticalAlignment.Top, HorizontalAlignment = HorizontalAlignment.Left }, numbers = new() { VerticalAlignment = VerticalAlignment.Top, HorizontalAlignment = HorizontalAlignment.Left };
    private readonly Canvas lines = new() { IsHitTestVisible = false }, texts = new() { IsHitTestVisible = false };
    private readonly ScrollViewer scroll;
    private readonly ColumnDefinition gutter = new() { Width = new GridLength(48) };
    private readonly TextBlock place = new() { FontSize = 12, Opacity = .65, VerticalAlignment = VerticalAlignment.Center, MinWidth = 44 }, content = new() { FontSize = 13, VerticalAlignment = VerticalAlignment.Center, TextWrapping = TextWrapping.Wrap };
    private readonly Border bar, outline;
    private readonly StackPanel tabs = new() { Orientation = Orientation.Horizontal, Spacing = 4, Padding = new Thickness(8, 5, 8, 6) };
    private readonly Dictionary<(int Row, int Column), TextBlock> shown = [];
    private readonly Dictionary<int, TextBlock> shownLetters = [], shownNumbers = [];
    private readonly Stack<TextBlock> spare = new(), spareLabels = new();
    private readonly List<Border> rowLines = [], columnLines = [];
    private readonly List<double> edges = [0]; // left edge of each column, then the right edge of the last
    private SheetData? sheet;
    private CancellationTokenSource? loading;
    private (int Top, int Bottom, int Left, int Right) range = (0, -1, 0, -1);
    private int current = -1;
    // Where the selection starts, and the cell at its other end.
    private (int Row, int Column)? selected;
    private (int Row, int Column) other;
    private enum Drag { None, Cells, Columns, Rows }
    private Drag drag;
    private readonly DragScroll edge;
    private (int Top, int Left, int Bottom, int Right) Area => selected is { } a ? (Math.Min(a.Row, other.Row), Math.Min(a.Column, other.Column), Math.Max(a.Row, other.Row), Math.Max(a.Column, other.Column)) : default;
    private bool released;

    private static SolidColorBrush Solid(int a, int r, int g, int b) => new(Windows.UI.Color.FromArgb((byte)a, (byte)r, (byte)g, (byte)b));
    public SheetData? Sheet => sheet;
    public double ContentWidth => gutter.Width.Value + edges[^1];
    public double ContentHeight => HeaderHeight + (sheet?.RowCount ?? 0) * RowHeight + 14 + (file.Names.Count > 1 ? 42 : 0) + 34;
    public bool HasSelection => selected is { } at && (at != other || Cell(at.Row, at.Column).Text is { Length: > 0 });
    public Task<string> TextAsync()
    {
        if (selected is not { } at || sheet is not { } data) return Task.FromResult("");
        if (at == other) return Task.FromResult(Cell(at.Row, at.Column).Text ?? "");
        var (top, left, bottom, right) = Area;
        // Tabs between cells: pastes as cells in Excel and as columns anywhere else.
        return Task.Run(() =>
        {
            var result = new System.Text.StringBuilder();
            for (int r = top; r <= bottom; r++)
            {
                if (r > top) result.Append("\r\n");
                var values = data.Row(r);
                for (int c = left; c <= right; c++)
                {
                    if (c > left) result.Append('\t');
                    string text = c < values.Length ? values[c].Text ?? "" : "";
                    result.Append(text.IndexOfAny(['\t', '\n', '\r', '"']) >= 0 ? "\"" + text.Replace("\"", "\"\"") + "\"" : text);
                }
            }
            return result.ToString();
        });
    }
    public void SelectAll() { if (sheet is { RowCount: > 0 }) Select((0, 0), (sheet.RowCount - 1, edges.Count - 2)); }

    public TableView(TableFile file, Action changed)
    {
        this.file = file; this.changed = changed;
        cells.Background = clear;
        cells.Children.Add(lines); cells.Children.Add(texts);
        outline = new Border { BorderBrush = mark, BorderThickness = new Thickness(2), Background = Solid(46, 0, 120, 215), IsHitTestVisible = false, Visibility = Visibility.Collapsed };
        cells.Children.Add(outline);
        cells.HorizontalAlignment = HorizontalAlignment.Left; cells.VerticalAlignment = VerticalAlignment.Top;
        scroll = new ScrollViewer
        {
            Content = cells, IsTabStop = false, HorizontalScrollMode = ScrollMode.Enabled, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto, IsScrollInertiaEnabled = true
        };
        scroll.ViewChanged += (_, _) => Draw();
        scroll.SizeChanged += (_, _) => Draw();
        edge = new DragScroll(scroll, () => Extend(edge!.In(cells)));
        Watch(cells, Drag.Cells); Watch(letters, Drag.Columns); Watch(numbers, Drag.Rows);
        letters.Background = numbers.Background = clear; letters.Height = HeaderHeight;
        var field = new Grid { ColumnSpacing = 8 };
        field.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        field.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
        field.Children.Add(place);
        var full = new ScrollViewer { Content = content, MaxHeight = 96, IsTabStop = false };
        Grid.SetColumn(full, 1); field.Children.Add(full);
        bar = new Border { Child = field, MinHeight = 34, Padding = new Thickness(14, 4, 10, 4), BorderBrush = line, BorderThickness = new Thickness(0, 0, 0, 1) };
    }

    public async Task Open(int index)
    {
        loading?.Cancel();
        var source = loading = new CancellationTokenSource();
        var data = file.Load(index, source.Token);
        await data.FirstRowsReady;
        if (released || source.IsCancellationRequested) return;
        sheet = data;
        current = index;
        selected = null;
        Forget();
        edges.Clear(); edges.Add(0);
        scroll.ChangeView(0, 0, null, true);
        Measure();
        ShowSelection();
        foreach (var tab in tabs.Children.OfType<Button>()) tab.Background = Equals(tab.Tag, current) ? picked : clear;
        Draw();
        if (!data.Complete) _ = Follow(data);
    }
    // Long sheets keep growing while they are read.
    private async Task Follow(SheetData data)
    {
        try
        {
            bool last = false;
            while (!last && !released && ReferenceEquals(sheet, data))
            {
                await Task.Delay(250);
                last = data.Complete;
                if (released || !ReferenceEquals(sheet, data)) return;
                Measure();
                Draw();
            }
        }
        catch (Exception ex) { Log.Write(ex); }
    }
    public void Release()
    {
        released = true;
        edge.Stop();
        loading?.Cancel();
        Forget();
        sheet = null;
        scroll.Content = null;
    }

    public FrameworkElement Build()
    {
        for (int i = 0; i < file.Names.Count; i++)
        {
            int index = i;
            var tab = new Button { Content = file.Names[i], Tag = i, FontSize = 12.5, Padding = new Thickness(10, 4, 10, 4), BorderThickness = new Thickness(0), IsTabStop = false, Background = i == current ? picked : clear };
            tab.Click += async (_, _) => { try { if (index != current) await Open(index); } catch (Exception ex) { Log.Write(ex); } };
            tabs.Children.Add(tab);
        }
        var area = new Grid();
        area.ColumnDefinitions.Add(gutter);
        area.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
        area.RowDefinitions.Add(new() { Height = new GridLength(HeaderHeight) });
        area.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        var top = Clipped(letters); top.Background = shade; top.BorderBrush = strong; top.BorderThickness = new Thickness(0, 0, 0, 1);
        var side = Clipped(numbers); side.Background = shade; side.BorderBrush = strong; side.BorderThickness = new Thickness(0, 0, 1, 0);
        numbers.Width = 400;
        var corner = new Border { Background = shade, BorderBrush = strong, BorderThickness = new Thickness(0, 0, 1, 1) };
        corner.PointerPressed += (_, _) => SelectAll();
        Grid.SetColumn(top, 1); Grid.SetRow(side, 1); Grid.SetColumn(scroll, 1); Grid.SetRow(scroll, 1);
        area.Children.Add(scroll); area.Children.Add(top); area.Children.Add(side); area.Children.Add(corner);
        // Letters and numbers ride on the compositor: they never trail the cells.
        scroll.Loaded += (_, _) =>
        {
            try
            {
                var position = ElementCompositionPreview.GetScrollViewerManipulationPropertySet(scroll);
                Tie(letters, "X", position); Tie(numbers, "Y", position);
            }
            catch (Exception ex) { Log.Write(ex); }
            Draw();
        };
        var layout = new Grid();
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.Children.Add(bar);
        Grid.SetRow(area, 1); layout.Children.Add(area);
        if (file.Names.Count > 1)
        {
            var strip = new ScrollViewer { Content = tabs, HorizontalScrollMode = ScrollMode.Enabled, HorizontalScrollBarVisibility = ScrollBarVisibility.Hidden, VerticalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled, IsTabStop = false };
            var foot = new Border { Child = strip, BorderBrush = line, BorderThickness = new Thickness(0, 1, 0, 0) };
            Grid.SetRow(foot, 2); layout.Children.Add(foot);
        }
        return layout;
    }
    private static void Tie(UIElement element, string axis, Microsoft.UI.Composition.CompositionPropertySet position)
    {
        ElementCompositionPreview.SetIsTranslationEnabled(element, true);
        var visual = ElementCompositionPreview.GetElementVisual(element);
        var follow = visual.Compositor.CreateExpressionAnimation("scroller.Translation." + axis);
        follow.SetReferenceParameter("scroller", position);
        visual.StartAnimation("Translation." + axis, follow);
    }
    private static Border Clipped(Canvas inside)
    {
        var holder = new Grid();
        holder.Children.Add(inside);
        var frame = new Border { Child = holder };
        frame.SizeChanged += (_, e) => frame.Clip = new RectangleGeometry { Rect = new Rect(0, 0, e.NewSize.Width, e.NewSize.Height) };
        return frame;
    }

    private TableCell Cell(int row, int column) => sheet?.Row(row) is { } values && column >= 0 && column < values.Length ? values[column] : default;
    private void Measure()
    {
        if (sheet == null) return;
        int columns = Math.Max(1, sheet.ColumnCount), rows = sheet.RowCount;
        if (edges.Count - 1 < columns)
        {
            var longest = new int[columns];
            for (int r = 0; r < Math.Min(rows, 200); r++)
            {
                var values = sheet.Row(r);
                for (int c = 0; c < values.Length; c++) if (values[c].Text is { } text) longest[c] = Math.Max(longest[c], Math.Min(60, Units(FirstLine(text)) + (values[c].Bold ? 1 : 0)));
            }
            for (int c = edges.Count - 1; c < columns; c++)
            {
                double width;
                lock (sheet.Widths) if (!sheet.Widths.TryGetValue(c, out width)) width = Math.Clamp(longest[c] * 7.4 + 18, 56, 340);
                edges.Add(edges[^1] + Math.Round(Math.Clamp(width, 0, 600)));
            }
            range = (0, -1, 0, -1);
        }
        gutter.Width = new GridLength(Math.Max(40, rows.ToString().Length * 8 + 20));
        cells.Width = edges[^1] + 1;
        cells.Height = rows * RowHeight + 1;
        letters.Width = cells.Width; numbers.Height = cells.Height;
    }
    // Capitals are wider than other letters.
    private static int Units(string text) => text.Length + text.Take(60).Count(char.IsUpper) / 3;
    private static string FirstLine(string text) => text.IndexOfAny(['\n', '\r']) is >= 0 and var end ? text[..end] : text;
    private int ColumnAt(double x)
    {
        int found = edges.BinarySearch(x);
        if (found < 0) found = ~found - 1;
        return Math.Clamp(found, 0, Math.Max(0, edges.Count - 2));
    }
    private void Forget()
    {
        foreach (var text in shown.Values) Return(text);
        shown.Clear();
        foreach (var label in shownLetters.Values) ReturnLabel(label, letters);
        foreach (var label in shownNumbers.Values) ReturnLabel(label, numbers);
        shownLetters.Clear(); shownNumbers.Clear();
        range = (0, -1, 0, -1);
    }
    private void Return(TextBlock text) { text.Visibility = Visibility.Collapsed; spare.Push(text); }
    private void ReturnLabel(TextBlock label, Canvas from) { from.Children.Remove(label); spareLabels.Push(label); }

    private void Draw()
    {
        if (released || sheet == null || scroll.ViewportHeight <= 0 || scroll.ViewportWidth <= 0) return;
        int rows = sheet.RowCount, columns = edges.Count - 1;
        if (rows == 0 || columns == 0) return;
        // A band around the screen, so scrolling meets cells that are already there.
        double above = scroll.ViewportHeight * .6, beside = 240;
        int top = Math.Clamp((int)((scroll.VerticalOffset - above) / RowHeight), 0, rows - 1), bottom = Math.Clamp((int)((scroll.VerticalOffset + scroll.ViewportHeight + above) / RowHeight), 0, rows - 1);
        int left = ColumnAt(Math.Max(0, scroll.HorizontalOffset - beside)), right = ColumnAt(scroll.HorizontalOffset + scroll.ViewportWidth + beside);
        var next = (top, bottom, left, right);
        if (next == range) return;
        range = next;
        Outline();

        foreach (var key in shown.Keys.Where(k => k.Row < top || k.Row > bottom || k.Column < left - 1 || k.Column > right).ToList()) { Return(shown[key]); shown.Remove(key); }
        foreach (var key in shownLetters.Keys.Where(k => k < left || k > right).ToList()) { ReturnLabel(shownLetters[key], letters); shownLetters.Remove(key); }
        foreach (var key in shownNumbers.Keys.Where(k => k < top || k > bottom).ToList()) { ReturnLabel(shownNumbers[key], numbers); shownNumbers.Remove(key); }
        for (int c = left; c <= right; c++)
            if (!shownLetters.ContainsKey(c) && edges[c + 1] > edges[c]) shownLetters[c] = Label(letters, Letter(c), edges[c], 4, edges[c + 1] - edges[c]);
        for (int r = top; r <= bottom; r++)
        {
            if (!shownNumbers.ContainsKey(r)) shownNumbers[r] = Label(numbers, (r + 1).ToString(), 0, r * RowHeight + 5, gutter.Width.Value - 2);
            var values = sheet.Row(r);
            for (int c = left; c <= Math.Min(right, values.Length - 1); c++) if (values[c].Text is { Length: > 0 }) Place(r, c, values);
            // Long text that starts off screen still reaches into it.
            for (int c = Math.Min(left, values.Length) - 1; c >= 0 && left - c < 12; c--) if (values[c].Text is { Length: > 0 }) { Place(r, c, values); break; }
        }
        Lines(rowLines, bottom - top + 2, i => (0, (top + i) * RowHeight, edges[^1], 1));
        Lines(columnLines, right - left + 2, i => (edges[left + i], top * RowHeight, 1, (bottom - top + 1) * RowHeight));
    }
    private void Place(int row, int column, TableCell[] values)
    {
        if (edges[column + 1] <= edges[column] || shown.ContainsKey((row, column))) return;
        var cell = values[column];
        double width = edges[column + 1] - edges[column];
        // As in a spreadsheet: text runs over the empty cells that follow.
        if (!cell.Right) for (int c = column + 1; c < edges.Count - 1 && width < 900 && (c >= values.Length || string.IsNullOrEmpty(values[c].Text)); c++) width += edges[c + 1] - edges[c];
        TextBlock text;
        if (spare.Count > 0) { text = spare.Pop(); text.Visibility = Visibility.Visible; }
        else { text = new TextBlock { FontSize = 13, TextWrapping = TextWrapping.NoWrap, MaxLines = 1 }; texts.Children.Add(text); }
        string line = FirstLine(cell.Text);
        text.Text = line.Length > 200 ? line[..200] : line;
        text.TextTrimming = TextTrimming.CharacterEllipsis;
        text.FontWeight = cell.Bold ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal;
        text.TextAlignment = cell.Right ? TextAlignment.Right : TextAlignment.Left;
        text.Width = Math.Max(1, width - TextInset * 2);
        Canvas.SetLeft(text, edges[column] + TextInset); Canvas.SetTop(text, row * RowHeight + 4);
        shown[(row, column)] = text;
    }
    private TextBlock Label(Canvas target, string value, double x, double y, double width)
    {
        var label = spareLabels.Count > 0 ? spareLabels.Pop() : new TextBlock { FontSize = 11.5, Opacity = .65, TextAlignment = TextAlignment.Center };
        label.Text = value; label.Width = Math.Max(1, width);
        Canvas.SetLeft(label, x); Canvas.SetTop(label, y);
        target.Children.Add(label);
        return label;
    }
    private void Lines(List<Border> pool, int count, Func<int, (double X, double Y, double Width, double Height)> at)
    {
        while (pool.Count < count) { var added = new Border { Background = line }; pool.Add(added); lines.Children.Add(added); }
        for (int i = 0; i < pool.Count; i++)
        {
            pool[i].Visibility = i < count ? Visibility.Visible : Visibility.Collapsed;
            if (i >= count) continue;
            var (x, y, width, height) = at(i);
            pool[i].Width = width; pool[i].Height = height;
            Canvas.SetLeft(pool[i], x); Canvas.SetTop(pool[i], y);
        }
    }
    private static string Letter(int column)
    {
        string name = "";
        for (int value = column + 1; value > 0; value = (value - 1) / 26) name = (char)('A' + (value - 1) % 26) + name;
        return name;
    }

    // Dragging over cells, column letters or row numbers.
    private void Watch(Canvas target, Drag kind)
    {
        target.PointerPressed += (_, e) =>
        {
            var at = e.GetCurrentPoint(target);
            if (!at.Properties.IsLeftButtonPressed || sheet is not { RowCount: > 0 } data) return;
            var cell = At(at.Position, kind);
            int lastRow = data.RowCount - 1, lastColumn = edges.Count - 2;
            var start = (e.KeyModifiers & Windows.System.VirtualKeyModifiers.Shift) != 0 && selected is { } old ? old : kind switch { Drag.Columns => (0, cell.Column), Drag.Rows => (cell.Row, 0), _ => cell };
            Select(start, kind switch { Drag.Columns => (lastRow, cell.Column), Drag.Rows => (cell.Row, lastColumn), _ => cell });
            drag = target.CapturePointer(e.Pointer) ? kind : Drag.None;
        };
        target.PointerMoved += (_, e) =>
        {
            if (drag != kind) return;
            edge.Update(e);
            Extend(e.GetCurrentPoint(cells).Position);
        };
        target.PointerReleased += (_, e) => { if (drag != Drag.None) { drag = Drag.None; edge.Stop(); target.ReleasePointerCapture(e.Pointer); } };
        target.PointerCaptureLost += (_, _) => { drag = Drag.None; edge.Stop(); };
    }
    private (int Row, int Column) At(Point point, Drag kind) =>
        (kind == Drag.Columns ? 0 : Math.Clamp((int)Math.Floor(point.Y / RowHeight), 0, Math.Max(0, (sheet?.RowCount ?? 1) - 1)), kind == Drag.Rows ? 0 : ColumnAt(Math.Max(0, point.X)));
    private void Extend(Point point)
    {
        if (drag == Drag.None || released || sheet is not { RowCount: > 0 } data || selected is not { } start) return;
        var cell = At(point, drag);
        Select(start, drag switch { Drag.Columns => (data.RowCount - 1, cell.Column), Drag.Rows => (cell.Row, edges.Count - 2), _ => cell });
    }
    private void Select((int Row, int Column) from, (int Row, int Column) to)
    {
        if (selected == from && other == to) return;
        selected = from; other = to;
        ShowSelection();
    }
    private void Outline()
    {
        if (selected == null) { outline.Visibility = Visibility.Collapsed; return; }
        // Only the part near the screen is drawn: a whole column can be very tall.
        var (top, left, bottom, right) = Area;
        top = Math.Max(top, range.Top - 2); bottom = Math.Min(bottom, range.Bottom + 2); left = Math.Max(left, range.Left - 1); right = Math.Min(Math.Min(right, range.Right + 1), edges.Count - 2);
        if (top > bottom || left > right) { outline.Visibility = Visibility.Collapsed; return; }
        outline.Width = edges[right + 1] - edges[left] + 1; outline.Height = (bottom - top + 1) * RowHeight + 1;
        Canvas.SetLeft(outline, edges[left]); Canvas.SetTop(outline, top * RowHeight);
        outline.Visibility = Visibility.Visible;
    }
    private void ShowSelection()
    {
        if (selected is { } at)
        {
            var (top, left, bottom, right) = Area;
            bool one = at == other;
            place.Text = Letter(left) + (top + 1) + (one ? "" : ":" + Letter(right) + (bottom + 1));
            string value = one ? Cell(at.Row, at.Column).Text ?? "" : $"{(long)(bottom - top + 1) * (right - left + 1):N0} celdas seleccionadas";
            content.Text = value.Length > 8000 ? value[..8000] + "…" : value;
            content.Opacity = one ? 1 : .7;
        }
        else
        {
            place.Text = "";
            content.Text = sheet is { RowCount: 0 } ? "Hoja vacía" : "Haz clic en una celda o arrastra para seleccionar";
            content.Opacity = .5;
        }
        Outline();
        changed();
    }
}