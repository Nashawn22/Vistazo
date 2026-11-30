using System.Collections.ObjectModel;
using System.IO.Compression;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace Vistazo;

// the contents of a .zip as a tree with icons. Reads names, sizes and dates
// only; nothing is extracted. Rows are created only while they are on screen.
internal sealed class ZipView
{
    private const int EntryLimit = 20000;
    internal sealed class Node
    {
        public string Name = "";
        public bool IsFolder, Expanded;
        public long Size;
        public DateTime? Modified;
        public int Depth;
        public readonly List<Node> Children = [];
        public readonly Dictionary<string, Node> Folders = new(StringComparer.OrdinalIgnoreCase);
    }
    internal sealed record Contents(Node Root, int Files, long Size, bool Truncated);

    public static Contents? Read(string path)
    {
        try
        {
            using var zip = ZipFile.OpenRead(path);
            var root = new Node { IsFolder = true, Expanded = true, Depth = -1 };
            int files = 0;
            long total = 0;
            foreach (var entry in zip.Entries.Take(EntryLimit))
            {
                var parts = entry.FullName.Replace('\\', '/').Split('/', StringSplitOptions.RemoveEmptyEntries);
                if (parts.Length == 0) continue;
                bool folder = entry.FullName.EndsWith('/') || entry.FullName.EndsWith('\\');
                var parent = root;
                int depth = folder ? parts.Length : parts.Length - 1;
                for (int i = 0; i < depth && i < 64; i++)
                {
                    if (!parent.Folders.TryGetValue(parts[i], out var next))
                    {
                        next = new Node { Name = parts[i], IsFolder = true, Depth = parent.Depth + 1 };
                        parent.Folders[parts[i]] = next;
                        parent.Children.Add(next);
                    }
                    if (!folder) next.Size += entry.Length;
                    parent = next;
                }
                if (folder) continue;
                DateTime? modified = null;
                try { modified = entry.LastWriteTime.LocalDateTime; } catch { }
                parent.Children.Add(new Node { Name = parts[^1], Size = entry.Length, Modified = modified is { Year: > 1980 } ? modified : null, Depth = parent.Depth + 1 });
                files++; total += entry.Length;
            }
            Sort(root);
            // A single main folder is open already; the ones inside it are not.
            if (root.Children.Count(c => c.IsFolder) == 1) root.Children.First(c => c.IsFolder).Expanded = true;
            return new(root, files, total, zip.Entries.Count > EntryLimit);
        }
        catch (Exception ex) when (ex is IOException or InvalidDataException or UnauthorizedAccessException or NotSupportedException) { return null; }
    }
    private static void Sort(Node node)
    {
        node.Children.Sort((a, b) => a.IsFolder != b.IsFolder ? (a.IsFolder ? -1 : 1) : StringComparer.CurrentCultureIgnoreCase.Compare(a.Name, b.Name));
        foreach (var child in node.Children) if (child.IsFolder) Sort(child);
    }

    private const double RowHeight = 32;
    private const string Template = "<DataTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'><Grid Height='32' Padding='8,0,12,0' ColumnSpacing='8' CornerRadius='6' Background='Transparent'>"
        + "<Grid.ColumnDefinitions><ColumnDefinition Width='Auto'/><ColumnDefinition Width='14'/><ColumnDefinition Width='22'/><ColumnDefinition Width='*'/><ColumnDefinition Width='120'/><ColumnDefinition Width='76'/></Grid.ColumnDefinitions>"
        + "<Border/><FontIcon Grid.Column='1' Glyph='&#xE76C;' FontSize='10' Opacity='.7'/><Image Grid.Column='2' Width='20' Height='20' Stretch='Uniform'/>"
        + "<TextBlock Grid.Column='3' VerticalAlignment='Center' TextTrimming='CharacterEllipsis'/><TextBlock Grid.Column='4' VerticalAlignment='Center' FontSize='12' Opacity='.6'/><TextBlock Grid.Column='5' VerticalAlignment='Center' TextAlignment='Right' FontSize='12' Opacity='.6'/></Grid></DataTemplate>";

    private readonly ObservableCollection<Node> rows = [];
    private readonly int pixels;
    private readonly Func<double, string> units;
    private readonly string? folderArt = FolderArt.For("");
    private bool released;

    public ZipView(Contents contents, double raster, Func<double, string> units)
    {
        pixels = IconRaster.Pixels(20, raster);
        this.units = units;
        AddVisible(contents.Root, rows.Count);
    }

    public int VisibleRows => rows.Count;
    public static double HeightFor(int visible) => 36 + visible * RowHeight + 14;
    public void Release() { released = true; rows.Clear(); }

    public FrameworkElement Build()
    {
        var repeater = new ItemsRepeater
        {
            Margin = new Thickness(6, 0, 6, 10), VerticalCacheLength = 1, Layout = new StackLayout(),
            ItemTemplate = (DataTemplate)Microsoft.UI.Xaml.Markup.XamlReader.Load(Template), ItemsSource = rows
        };
        repeater.ElementPrepared += (_, e) => Fill((Grid)e.Element, rows[e.Index]);
        repeater.ElementClearing += (_, e) => { if (e.Element is Grid row) { row.Tag = null; ((Image)row.Children[2]).Source = null; } };

        var titles = new Grid { Height = 32, Padding = new Thickness(14, 0, 18, 0), ColumnSpacing = 8 };
        foreach (var width in new[] { new GridLength(1, GridUnitType.Star), new GridLength(120), new GridLength(76) }) titles.ColumnDefinitions.Add(new() { Width = width });
        void Title(string text, int column, TextAlignment alignment)
        {
            var title = new TextBlock { Text = text, FontSize = 12, Opacity = .6, VerticalAlignment = VerticalAlignment.Center, TextAlignment = alignment };
            Grid.SetColumn(title, column); titles.Children.Add(title);
        }
        Title("Nombre", 0, TextAlignment.Left); Title("Modificado", 1, TextAlignment.Left); Title("Tamaño", 2, TextAlignment.Right);

        var layout = new Grid();
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.Children.Add(new Border { Child = titles, BorderThickness = new Thickness(0, 0, 0, 1), Margin = new Thickness(0, 0, 0, 4), BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(40, 128, 128, 128)) });
        var scroll = new ScrollViewer { Content = repeater, IsTabStop = false };
        Grid.SetRow(scroll, 1); layout.Children.Add(scroll);
        return layout;
    }

    private static readonly Windows.UI.Color hover = Windows.UI.Color.FromArgb(28, 128, 128, 128);
    private readonly HashSet<Grid> wired = [];
    private void Fill(Grid row, Node node)
    {
        row.Tag = node;
        ((Border)row.Children[0]).Width = Math.Min(node.Depth, 20) * 18;
        var chevron = (FontIcon)row.Children[1];
        chevron.Visibility = node.IsFolder && node.Children.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        chevron.Glyph = node.Expanded ? "" : "";
        ((TextBlock)row.Children[3]).Text = node.Name;
        ((TextBlock)row.Children[4]).Text = node.Modified?.ToString("dd/MM/yyyy HH:mm") ?? "";
        ((TextBlock)row.Children[5]).Text = units(node.Size);
        row.Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        SetIcon((Image)row.Children[2], row, node);
        if (!wired.Add(row)) return; // rows are reused
        row.PointerEntered += (_, _) => row.Background = new SolidColorBrush(hover);
        row.PointerExited += (_, _) => row.Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        row.Tapped += (_, _) => { if (row.Tag is Node { IsFolder: true } folder) Toggle(folder, chevron); };
    }
    private async void SetIcon(Image image, Grid row, Node node)
    {
        try
        {
            image.Source = null;
            // One icon per file type, shared by every row.
            var icon = node.IsFolder
                ? folderArt != null ? await IconService.Load(folderArt, imageFile: true, requestedPixels: pixels) : await IconService.Load(Environment.GetFolderPath(Environment.SpecialFolder.Windows), requestedPixels: pixels)
                : await IconService.LoadFileTypeIcon(node.Name, pixels);
            if (!released && ReferenceEquals(row.Tag, node)) image.Source = icon;
        }
        catch (Exception ex) { Log.Write(ex); }
    }

    private void Toggle(Node folder, FontIcon chevron)
    {
        int index = rows.IndexOf(folder);
        if (index < 0 || folder.Children.Count == 0) return;
        if (folder.Expanded)
        {
            folder.Expanded = false;
            while (index + 1 < rows.Count && rows[index + 1].Depth > folder.Depth) rows.RemoveAt(index + 1);
        }
        else
        {
            folder.Expanded = true;
            AddVisible(folder, index + 1);
        }
        chevron.Glyph = folder.Expanded ? "" : "";
    }
    private int AddVisible(Node parent, int at)
    {
        foreach (var child in parent.Children)
        {
            rows.Insert(at++, child);
            if (child is { IsFolder: true, Expanded: true }) at = AddVisible(child, at);
        }
        return at;
    }
}
