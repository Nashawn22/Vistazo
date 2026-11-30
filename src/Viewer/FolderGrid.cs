using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace Vistazo;

// what is inside a folder, as a grid in the quick preview. Only the cells
// on screen exist; a click opens them in the same window.
internal sealed class FolderGrid
{
    private const double CellWidth = 116, CellHeight = 120, Icon = 60;
    private const int Limit = 5000;
    private static readonly StringComparer order = StringComparer.Create(CultureInfo.CurrentCulture, CompareOptions.IgnoreCase | CompareOptions.NumericOrdering);
    private readonly Action<FolderEntry> open;
    private readonly int pixels;
    private readonly Dictionary<Button, FolderEntry> shown = [];
    private readonly ScrollViewer scroll = new() { IsTabStop = false };
    private ItemsRepeater? repeater;
    private bool released;
    public IReadOnlyList<FolderEntry> Entries { get; }
    public string? Error { get; }
    public bool Truncated { get; }
    public double Offset => scroll.VerticalOffset;

    public static async Task<FolderGrid> Read(string path, int pixels, Action<FolderEntry> open)
    {
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(6));
        var listing = await FolderListing.ReadAsync(path, timeout.Token);
        var sorted = await Task.Run(() => listing.Entries.OrderByDescending(e => e.IsFolder).ThenBy(e => e.Name, order).Take(Limit).ToList());
        return new(sorted, listing.Error, listing.Entries.Count > Limit, pixels, open);
    }
    private FolderGrid(IReadOnlyList<FolderEntry> entries, string? error, bool truncated, int pixels, Action<FolderEntry> open)
    {
        Entries = entries; Error = error; Truncated = truncated;
        this.pixels = pixels; this.open = open;
    }

    // The icons the window will open with.
    public Task Warm(int count) => Task.WhenAll(Entries.Take(count).Select(e => IconService.LoadFlyout(e.Path, !e.IsFolder, pixels)));

    public FrameworkElement Build(double offset)
    {
        if (Entries.Count == 0)
            return new TextBlock { Text = Error != null ? "No se puede abrir esta carpeta" : "Carpeta vacía", Opacity = .6, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
        repeater = new ItemsRepeater
        {
            Margin = new Thickness(12, 2, 12, 12), VerticalCacheLength = 1,
            Layout = new UniformGridLayout { MinItemWidth = CellWidth, MinItemHeight = CellHeight, MinColumnSpacing = 4, MinRowSpacing = 4, ItemsStretch = UniformGridLayoutItemsStretch.Fill },
            ItemTemplate = (DataTemplate)Microsoft.UI.Xaml.Markup.XamlReader.Load("<DataTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'><Button CornerRadius='8' Padding='6,10,6,6' Background='Transparent' BorderThickness='0' IsTabStop='False' AllowFocusOnInteraction='False' HorizontalAlignment='Stretch' VerticalAlignment='Stretch' VerticalContentAlignment='Top'><StackPanel Spacing='7'>"
                + "<Image Width='60' Height='60' Stretch='Uniform'/><TextBlock FontSize='12.5' TextAlignment='Center' TextWrapping='Wrap' MaxLines='2' TextTrimming='CharacterEllipsis'/></StackPanel></Button></DataTemplate>"),
            ItemsSource = Entries
        };
        repeater.ElementPrepared += (_, e) => Fill((Button)e.Element, Entries[e.Index]);
        repeater.ElementClearing += (_, e) => { if (e.Element is Button cell) { shown.Remove(cell); Picture(cell).Source = null; } };
        scroll.Content = repeater;
        if (offset > 0) scroll.Loaded += (_, _) => scroll.ChangeView(null, offset, null, true);
        return scroll;
    }
    public void Release()
    {
        released = true;
        shown.Clear();
        if (repeater != null) repeater.ItemsSource = null;
        scroll.Content = null;
    }
    // The item under the pointer, if any.
    public FolderEntry? Under(Func<FrameworkElement, bool> isOver) =>
        released || !isOver(scroll) ? null : shown.FirstOrDefault(c => isOver(c.Key)).Value;

    private static Image Picture(Button cell) => (Image)((StackPanel)cell.Content).Children[0];
    private readonly HashSet<Button> wired = [];
    private void Fill(Button cell, FolderEntry entry)
    {
        shown[cell] = entry;
        ((TextBlock)((StackPanel)cell.Content).Children[1]).Text = entry.Name;
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(cell, entry.Name);
        SetIcon(cell, entry);
        if (!wired.Add(cell)) return; // cells are reused
        cell.Click += (_, _) => { if (!released && shown.TryGetValue(cell, out var target)) open(target); };
    }
    private async void SetIcon(Button cell, FolderEntry entry)
    {
        try
        {
            var image = Picture(cell);
            image.Source = IconService.TryGetFlyout(entry.Path, !entry.IsFolder, pixels);
            if (image.Source != null) return;
            var icon = await IconService.LoadFlyout(entry.Path, !entry.IsFolder, pixels);
            if (!released && shown.TryGetValue(cell, out var current) && ReferenceEquals(current, entry)) image.Source = icon;
        }
        catch (Exception ex) { Log.Write(ex); }
    }
}
