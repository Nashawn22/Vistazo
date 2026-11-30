using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Storage.Streams;

namespace Vistazo;

// a document as a column of text. Only the blocks on screen exist.
internal sealed class DocumentView(DocumentFile file, bool dark, Action changed)
{
    private readonly DocumentSelection selection = new(file, changed);
    public ICopySource Selection => selection;
    private const double ColumnWidth = 820;
    private bool released;
    private ItemsRepeater? list;
    private readonly Brush link = Solid(255, dark ? 0x6c : 0x00, dark ? 0xb8 : 0x5f, dark ? 0xff : 0xb8);
    private readonly Brush line = Solid(60, 128, 128, 128), shade = Solid(26, 128, 128, 128);
    private static SolidColorBrush Solid(int a, int r, int g, int b) => new(Windows.UI.Color.FromArgb((byte)a, (byte)r, (byte)g, (byte)b));
    private static readonly FontFamily mono = new("Consolas"), symbols = new("Segoe UI, Segoe UI Symbol");

    // Short notes get a small window.
    public double EstimatedHeight()
    {
        double total = 28;
        foreach (var block in file.Blocks)
        {
            total += block.Kind switch
            {
                BlockKind.Picture => Math.Min(500, block.Height > 0 ? block.Height : 220) + 14,
                BlockKind.Heading => 46,
                BlockKind.TableRow => 34,
                BlockKind.Slide => 44,
                BlockKind.Rule => 24,
                BlockKind.Plain => block.Spans[0].Text.Split('\n').Sum(l => 1 + l.Length / 115) * 18,
                BlockKind.Code => block.Spans.Sum(s => s.Text.Count(c => c == '\n') + 1) * 18 + 30,
                _ => Math.Ceiling(Math.Max(1, block.Length) / 100.0) * 22 + 8
            };
            if (total > 2000) break;
        }
        return total;
    }
    public FrameworkElement Build()
    {
        list = new ItemsRepeater
        {
            Margin = new Thickness(0, 4, 0, 24), Width = ColumnWidth, HorizontalAlignment = HorizontalAlignment.Center, VerticalCacheLength = 1, Layout = new StackLayout(),
            ItemTemplate = (DataTemplate)Microsoft.UI.Xaml.Markup.XamlReader.Load("<DataTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'><Border/></DataTemplate>"),
            ItemsSource = Enumerable.Range(0, file.Blocks.Count).ToList()
        };
        list.ElementPrepared += (_, e) => { if (e.Element is Border holder) try { holder.Child = Create(file.Blocks[e.Index], e.Index); } catch (Exception ex) { Log.Write(ex); } };
        list.ElementClearing += (_, e) => { if (e.Element is Border holder) holder.Child = null; };
        var scroll = new ScrollViewer { IsTabStop = false };
        var host = selection.Host(scroll);
        host.Children.Add(list);
        scroll.Content = host;
        // A width of its own: otherwise the column is as wide as its longest line.
        scroll.SizeChanged += (_, e) => { if (list != null) list.Width = Math.Max(120, Math.Min(ColumnWidth, e.NewSize.Width - 56)); };
        return scroll;
    }
    public void Release() { released = true; selection.Release(); if (list != null) list.ItemsSource = null; }

    private FrameworkElement Text(List<TextSpan> spans, int block, int cell = 0, double size = 14.5, BlockAlign align = BlockAlign.Left, bool mono = false, double opacity = 1)
    {
        var text = new RichTextBlock
        {
            IsTextSelectionEnabled = false, TextWrapping = TextWrapping.Wrap, FontSize = size, Opacity = opacity, IsTabStop = false,
            TextAlignment = align switch { BlockAlign.Center => TextAlignment.Center, BlockAlign.Right => TextAlignment.Right, _ => TextAlignment.Left }
        };
        if (mono) text.FontFamily = DocumentView.mono; else text.LineHeight = Math.Round(size * 1.5);
        var paragraph = new Paragraph();
        var runs = new List<Run>();
        foreach (var span in spans)
        {
            var run = new Run { Text = span.Text };
            if (span.Text.Length == 0) continue;
            if (span.Bold) run.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
            if (span.Italic) run.FontStyle = Windows.UI.Text.FontStyle.Italic;
            if (span.Code && !mono) { run.FontFamily = DocumentView.mono; run.FontSize = size - 1; }
            if (span.Link) run.Foreground = link;
            var decorations = (span.Underline ? Windows.UI.Text.TextDecorations.Underline : 0) | (span.Strike ? Windows.UI.Text.TextDecorations.Strikethrough : 0);
            if (decorations != 0) run.TextDecorations = decorations;
            paragraph.Inlines.Add(run);
            runs.Add(run);
        }
        text.Blocks.Add(paragraph);
        return selection.Selectable(text, runs, block, cell);
    }
    private UIElement Create(Block block, int index)
    {
        switch (block.Kind)
        {
            case BlockKind.Heading:
                var heading = Text(block.Spans.Select(s => s with { Bold = true }).ToList(), index, 0, block.Level switch { 1 => 27, 2 => 22, 3 => 18.5, 4 => 16.5, _ => 15 }, block.Align);
                heading.Margin = new Thickness(0, index == 0 ? 4 : 18, 0, 8);
                return heading;
            case BlockKind.Item:
                var row = new Grid { Margin = new Thickness(6 + block.Level * 24, 2, 0, 4), ColumnSpacing = 8 };
                row.ColumnDefinitions.Add(new() { Width = GridLength.Auto, MinWidth = 16 });
                row.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
                row.Children.Add(new TextBlock { Text = block.Marker, FontSize = 14.5, LineHeight = 22, Opacity = .8, FontFamily = symbols });
                var content = Text(block.Spans, index);
                Grid.SetColumn(content, 1); row.Children.Add(content);
                return row;
            case BlockKind.Code:
                return new Border { Child = Text(block.Spans, index, 0, 13, mono: true), Background = shade, CornerRadius = new CornerRadius(6), Padding = new Thickness(14, 10, 14, 10), Margin = new Thickness(0, 4, 0, 10) };
            case BlockKind.Plain: return Text(block.Spans, index, 0, 13, mono: true);
            case BlockKind.Quote:
                var quote = Text(block.Spans, index, opacity: .8);
                return new Border { Child = quote, BorderBrush = line, BorderThickness = new Thickness(3, 0, 0, 0), Padding = new Thickness(14, 2, 0, 2), Margin = new Thickness((block.Level - 1) * 18, 2, 0, 6) };
            case BlockKind.Rule: return new Border { Height = 1, Background = line, Margin = new Thickness(0, 12, 0, 12) };
            case BlockKind.Slide:
                var slide = new TextBlock { Text = block.Marker, FontSize = 12, Opacity = .65 };
                return new Border { Child = slide, BorderBrush = line, BorderThickness = new Thickness(0, index == 0 ? 0 : 1, 0, 0), Padding = new Thickness(0, 10, 0, 2), Margin = new Thickness(0, index == 0 ? 0 : 18, 0, 0) };
            case BlockKind.TableRow: return TableRow(block, index);
            case BlockKind.Picture: return Picture(block);
            default:
                var paragraph = Text(block.Spans, index, align: block.Align);
                paragraph.Margin = new Thickness(0, 2, 0, 8);
                return paragraph;
        }
    }

    private Grid TableRow(Block block, int index)
    {
        bool Same(int other) => other >= 0 && other < file.Blocks.Count && ReferenceEquals(file.Blocks[other].Weights, block.Weights);
        bool first = !Same(index - 1), last = !Same(index + 1);
        var row = new Grid { Margin = new Thickness(0, first ? 6 : 0, 0, last ? 12 : 0) };
        for (int i = 0; i < block.Weights.Length; i++)
        {
            row.ColumnDefinitions.Add(new() { Width = new GridLength(block.Weights[i], GridUnitType.Star) });
            var spans = i < block.Cells.Count ? block.Cells[i] : [];
            if (block.Header) spans = spans.Select(s => s with { Bold = true }).ToList();
            var cell = new Border
            {
                Child = Text(spans, index, i, 13.5), BorderBrush = line, BorderThickness = new Thickness(i == 0 ? 1 : 0, first ? 1 : 0, 1, 1), Padding = new Thickness(8, 5, 8, 5),
                Background = block.Header ? shade : null
            };
            Grid.SetColumn(cell, i); row.Children.Add(cell);
        }
        return row;
    }
    private Image Picture(Block block)
    {
        var image = new Image { Stretch = Stretch.Uniform, Margin = new Thickness(0, 6, 0, 12), MaxHeight = 900,
            HorizontalAlignment = block.Align switch { BlockAlign.Center => HorizontalAlignment.Center, BlockAlign.Right => HorizontalAlignment.Right, _ => HorizontalAlignment.Left } };
        // Its size is known beforehand in Office files: the text below does not jump.
        if (block.Width > 0 && block.Height > 0)
        {
            double fit = Math.Min(1, ColumnWidth / block.Width);
            image.MaxWidth = block.Width * fit;
            image.Height = block.Height * fit;
        }
        else image.MaxWidth = ColumnWidth;
        image.ImageFailed += (_, _) => image.Visibility = Visibility.Collapsed;
        Load(image, block);
        return image;
    }
    private async void Load(Image image, Block block)
    {
        try
        {
            var bytes = await Task.Run(block.Picture!);
            if (released) return;
            if (bytes == null) { image.Visibility = Visibility.Collapsed; return; }
            using var stream = new InMemoryRandomAccessStream();
            using (var writer = new DataWriter(stream.GetOutputStreamAt(0))) { writer.WriteBytes(bytes); await writer.StoreAsync(); await writer.FlushAsync(); }
            stream.Seek(0);
            if (bytes.AsSpan(0, Math.Min(256, bytes.Length)).IndexOf("<svg"u8) >= 0)
            {
                var drawing = new SvgImageSource();
                if (await drawing.SetSourceAsync(stream) == SvgImageSourceLoadStatus.Success && !released) image.Source = drawing;
                else image.Visibility = Visibility.Collapsed;
                return;
            }
            var bitmap = new BitmapImage();
            await bitmap.SetSourceAsync(stream);
            if (released) return;
            if (block.Width <= 0) image.MaxWidth = Math.Min(ColumnWidth, Math.Max(1, bitmap.PixelWidth));
            image.Source = bitmap;
        }
        catch { image.Visibility = Visibility.Collapsed; } // a format Windows cannot draw, such as EMF
    }
}
