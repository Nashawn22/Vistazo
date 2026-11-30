using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Animation;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.Streams;

namespace Vistazo;

// Space shows a quick preview of a file.
// Nothing exists until Space is pressed and everything is released on close.
internal sealed class QuickPreview(IPreviewHost owner, FrameworkElement pane, Microsoft.UI.Xaml.Input.KeyEventHandler keyDown, Microsoft.UI.Xaml.Input.KeyEventHandler keyUp, Action restoreFocus) : IDisposable
{
    private const double HeaderHeight = 40;
    private const int TextLimit = 512 * 1024, LongLine = 20000;
    private static readonly HashSet<string> Images = Set(".jpg .jpeg .jfif .png .gif .bmp .webp .tif .tiff .ico .heic .heif .avif");
    private static readonly HashSet<string> Videos = Set(".mp4 .m4v .mov .mkv .webm .avi .wmv");
    private static readonly HashSet<string> Audio = Set(".mp3 .m4a .wav .flac .aac .ogg .wma");
    private static readonly HashSet<string> Texts = Set(".txt .md .log .csv .tsv .json .xml .yml .yaml .ini .cfg .conf .toml .cs .js .ts .tsx .jsx .py .html .htm .css .scss .sql .ps1 .bat .cmd .sh .c .h .cpp .hpp .java .rs .go .php .rb .lua .srt .vtt .reg .gitignore .env");

    private static readonly HashSet<string> Tables = Set(".xlsx .xlsm .xltx .xltm .ods .ots .csv .tsv .tab");
    private static readonly HashSet<string> Documents = Set(".docx .docm .dotx .dotm .odt .ott .odp .rtf .pptx .pptm .ppsx .potx .md .markdown .mdown .mkd .mdx");

    // Types that open with their own content need no icon first.
    public static bool NeedsArtwork(string path) => Path.GetExtension(path) is var type && !Videos.Contains(type) && !Texts.Contains(type) && !Tables.Contains(type) && !Documents.Contains(type) && !type.Equals(".pdf", StringComparison.OrdinalIgnoreCase) && !type.Equals(".zip", StringComparison.OrdinalIgnoreCase);

    private Popup? popup;
    private Action? release;
    private int version;
    public string? CurrentPath { get; private set; }

    private static HashSet<string> Set(string values) => values.Split(' ').ToHashSet(StringComparer.OrdinalIgnoreCase);

    private sealed record Body(UIElement View, double Width, double Height, Action? Release = null, Func<Task>? Start = null, string? Detail = null, Func<Task>? Ready = null, Action<Mode>? ModeChanged = null, ICopySource? Selection = null, bool CanFullscreen = true, MediaKeys? Media = null);

    // What the keyboard does to a video that fills the screen.
    private sealed record MediaKeys(Action TogglePlay, Action<double> Skip);
    private MediaKeys? media;
    public bool FullscreenVideo => mode == Mode.Fullscreen && media != null;
    public void SkipVideo(double seconds) { if (FullscreenVideo) media!.Skip(seconds); }

    private ICopySource? selection;
    private Action? selectionChanged;
    public bool CanCopy => selection?.HasSelection == true;
    public bool CanSelect => selection != null;
    public void SelectAll() => selection?.SelectAll();
    public event Action? SelectionChanged;
    public async Task Copy() { if (selection is { HasSelection: true } current) PdfSelection.Copy(await current.TextAsync()); }

    private enum Mode { Normal, Maximized, Fullscreen }
    private Mode mode;
    private Action<Mode>? applyMode;
    public bool Expanded => mode != Mode.Normal;
    // Esc: first back to the normal size.
    public bool LeaveExpanded() { if (!Expanded) return false; SetMode(Mode.Normal); return true; }
    // Esc leaves full screen by closing; elsewhere it goes back one step.
    public void EscapeKey() { if (mode == Mode.Fullscreen || (!LeaveExpanded() && !Back())) Close(); }
    private void SetMode(Mode value)
    {
        if (applyMode == null || mode == value) return;
        mode = value;
        owner.PreviewFullscreen = value == Mode.Fullscreen;
        applyMode(value);
        SelectionChanged?.Invoke();
    }
    private static Button GlyphButton(string glyph, string name, Action click)
    {
        var button = new Button
        {
            Content = new FontIcon { Glyph = glyph, FontSize = 12 }, Width = 34, Height = 30, Padding = new Thickness(0), IsTabStop = false,
            VerticalAlignment = VerticalAlignment.Center, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new Thickness(0)
        };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(button, name);
        ToolTipService.SetToolTip(button, name);
        button.Click += (_, _) => click();
        return button;
    }

    // Files and folders opened from inside a folder preview. CurrentPath stays at
    // the item the preview was opened for.
    private sealed record Place(FolderEntry Row, double Offset);
    private readonly Stack<Place> trail = new();
    private FolderEntry? shown;
    private FolderGrid? grid;
    private IReadOnlyList<FolderEntry> siblings = [];
    private Border? window;
    public bool InsideFile => trail.Count > 0 && shown is { IsFolder: false };

    public Task Show(FolderEntry row)
    {
        trail.Clear(); siblings = [];
        CurrentPath = row.Path;
        return ShowCore(row, 0);
    }
    private async void ShowInside(FolderEntry row)
    {
        try
        {
            if (shown is not { } from || CurrentPath == null) return;
            if (grid != null) siblings = grid.Entries;
            trail.Push(new(from, grid?.Offset ?? 0));
            await ShowCore(row, 0, inside: true);
        }
        catch (Exception ex) { Log.Write(ex); }
    }
    // False when this is the item the preview was opened for.
    public bool Back()
    {
        if (trail.Count == 0 || CurrentPath == null) return false;
        var place = trail.Pop();
        _ = ShowCore(place.Row, place.Offset, inside: true);
        return true;
    }
    // Space: opens what is under the pointer in the grid, or returns to the folder.
    // False when it means something outside the preview.
    public bool HandleSpace(bool pointerOnPreview)
    {
        if (CurrentPath == null) return false;
        if (FullscreenVideo) { media!.TogglePlay(); return true; }
        if (grid != null && grid.Under(owner.IsCursorOver) is { } target) { ShowInside(target); return true; }
        if (trail.Count > 0 && (pointerOnPreview || InsideFile || Expanded)) return Back();
        if (!pointerOnPreview && !Expanded) return false;
        Close();
        return true;
    }
    public bool PointerOver => window != null && owner.IsCursorOver(window);
    // Arrows: the next file of the same folder.
    public async Task Step(int direction)
    {
        if (!InsideFile || shown is not { } current) return;
        for (int i = siblings.ToList().FindIndex(e => e.Path == current.Path) + direction; i >= 0 && i < siblings.Count; i += direction)
            if (!siblings[i].IsFolder) { await ShowCore(siblings[i], 0, inside: true); return; }
    }

    private async Task ShowCore(FolderEntry row, double offset, bool inside = false)
    {
        int request = ++version;
        bool maximized = inside && mode == Mode.Maximized;
        shown = row;
        grid = null;
        FolderGrid? opened = null;
        var area = owner.PreviewArea(pane);
        var limit = new Size(Math.Clamp(area.Width - 2, 160, 1100), Math.Clamp(area.Height - HeaderHeight - 2, 120, 800));
        Body? body = null;
        try
        {
            if (row.IsFolder) { opened = await FolderGrid.Read(row.Path, IconRaster.Pixels(owner.PreviewIconSize, pane.XamlRoot?.RasterizationScale ?? Raster), ShowInside); body = await FolderBody(opened, limit, offset); }
            else body = await Build(row, limit);
        }
        catch (Exception ex) { Log.Write(ex); }
        if (request != version) { body?.Release?.Invoke(); return; }
        body ??= Card(row);
        grid = opened;
        try
        {
            await Present(row, body, area, maximized);
            if (body.Start == null || request != version) return;
            await body.Start();
        }
        catch (Exception ex)
        {
            Log.Write(ex);
            if (request == version) await Present(row, Card(row), area);
        }
    }

    public void Close()
    {
        version++;
        CurrentPath = null;
        trail.Clear(); shown = null; grid = null; siblings = []; window = null;
        mode = Mode.Normal; applyMode = null; owner.PreviewFullscreen = false;
        selection = null; selectionChanged = null; media = null; SelectionChanged?.Invoke();
        ReleaseBody();
        if (popup != null) { popup.IsOpen = false; popup.Child = null; popup = null; }
        Closed?.Invoke();
    }
    public event Action? Closed;
    // Media players and bitmaps hold native memory that Windows frees only when
    // their .NET wrappers are collected. Collect once, off the UI thread, shortly
    // after each file stops being shown, and hand free memory back to Windows.
    private static int trimVersion, mediaActive;
    [System.Runtime.InteropServices.DllImport("kernel32.dll")]
    private static extern bool HeapSetInformation(nint heap, int information, ref ulong value, nuint length);
    private static void ScheduleTrim()
    {
        int request = Interlocked.Increment(ref trimVersion);
        _ = Task.Run(async () =>
        {
            await Task.Delay(2000);
            while (Volatile.Read(ref mediaActive) > 0) await Task.Delay(1000);
            if (request != Volatile.Read(ref trimVersion)) return;
            // Non-blocking: a blocking pass could land on an animation.
            GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: false);
            GC.WaitForPendingFinalizers();
            GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: false);
            ulong optimize = 1; // { Version = 1, Flags = 0 }
            HeapSetInformation(0, 3, ref optimize, 8); // HeapOptimizeResources
        });
    }
    public void Dispose() => Close();

    private void ReleaseBody()
    {
        var previous = release;
        release = null;
        if (previous == null) return;
        try { previous(); } catch (Exception ex) { Log.Write(ex); }
        ScheduleTrim();
    }

    private async Task Present(FolderEntry row, Body body, Rect area, bool maximized = false)
    {
        // The previous file stays on screen until this one has something to show.
        var previousPopup = popup;
        var previousRelease = release;
        release = body.Release;
        mode = Mode.Normal; applyMode = null; owner.PreviewFullscreen = false;
        bool dark = pane.ActualTheme == ElementTheme.Dark;
        var header = new Grid { Height = HeaderHeight, Padding = new Thickness(14, 0, 14, 0), ColumnSpacing = 12 };
        header.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var title = new Grid { ColumnSpacing = 6 };
        title.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        title.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
        var name = new TextBlock { Text = row.Name, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, TextTrimming = TextTrimming.CharacterEllipsis, VerticalAlignment = VerticalAlignment.Center };
        Grid.SetColumn(name, 1); title.Children.Add(name);
        if (trail.Count > 0) { title.Margin = new Thickness(-8, 0, 0, 0); title.Children.Add(GlyphButton("\uE72B", "Volver a " + trail.Peek().Row.Name, () => Back())); }
        header.Children.Add(title);
        var detail = new TextBlock { Text = string.Join(" · ", new[] { body.Detail ?? "", row.IsFolder ? "" : SizeText(row.Path) }.Where(s => s.Length > 0)), FontSize = 12, Opacity = .65, VerticalAlignment = VerticalAlignment.Center };
        Grid.SetColumn(detail, 1); header.Children.Add(detail);
        header.Padding = new Thickness(14, 0, 6, 0);
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var buttons = new StackPanel { Orientation = Orientation.Horizontal };
        media = body.Media;
        selection = body.Selection;
        selectionChanged = null;
        if (body.Selection != null)
        {
            var copy = GlyphButton("\uE8C8", "Copiar (Ctrl+C)", async () => { try { await Copy(); } catch (Exception ex) { Log.Write(ex); } });
            copy.Visibility = Visibility.Collapsed;
            buttons.Children.Add(copy);
            selectionChanged = () => { copy.Visibility = CanCopy ? Visibility.Visible : Visibility.Collapsed; SelectionChanged?.Invoke(); };
        }
        SelectionChanged?.Invoke();
        Button? maximize = null;
        if (body.ModeChanged != null)
        {
            maximize = GlyphButton("\uE922", "Maximizar", () => SetMode(mode == Mode.Maximized ? Mode.Normal : Mode.Maximized));
            buttons.Children.Add(maximize);
            if (body.CanFullscreen) buttons.Children.Add(GlyphButton("\uE740", "Pantalla completa", () => SetMode(Mode.Fullscreen)));
        }
        buttons.Children.Add(GlyphButton("\uE8BB", "Cerrar", () => { Close(); restoreFocus(); }));
        Grid.SetColumn(buttons, 2); header.Children.Add(buttons);
        var layout = new Grid { Width = body.Width, Height = body.Height + HeaderHeight };
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.Children.Add(header);
        if (body.View is FrameworkElement view) Grid.SetRow(view, 1);
        layout.Children.Add(body.View);
        byte shade = dark ? (byte)0x24 : (byte)0xf7, line = dark ? (byte)0x45 : (byte)0xd0;
        var frame = new Border
        {
            RequestedTheme = pane.ActualTheme, CornerRadius = new CornerRadius(10), BorderThickness = new Thickness(1), Child = layout,
            Background = new SolidColorBrush(Windows.UI.Color.FromArgb(255, shade, shade, shade)),
            BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(255, line, line, line))
        };
        // Clicking or scrolling in the preview must not take the keyboard away
        // from Space, Esc and the arrows.
        frame.PreviewKeyDown += keyDown;
        frame.PreviewKeyUp += keyUp;
        // The mouse's own back button.
        frame.AddHandler(UIElement.PointerPressedEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, e) => { if (e.GetCurrentPoint(frame).Properties.IsXButton1Pressed && Back()) e.Handled = true; }), true);
        frame.AddHandler(UIElement.PointerReleasedEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, _) => restoreFocus()), true);
        var next = popup = new Popup { XamlRoot = owner.PreviewXamlRoot, ShouldConstrainToRootBounds = false };
        next.HorizontalOffset = Math.Round(area.X + Math.Max(0, (area.Width - body.Width - 2) / 2));
        next.VerticalOffset = Math.Round(area.Y + Math.Max(0, (area.Height - body.Height - HeaderHeight - 2) / 2));
        if (body.ModeChanged != null)
        {
            double normalX = next.HorizontalOffset, normalY = next.VerticalOffset;
            applyMode = value =>
            {
                bool full = value == Mode.Fullscreen, normal = value == Mode.Normal;
                header.Visibility = full ? Visibility.Collapsed : Visibility.Visible;
                frame.CornerRadius = new CornerRadius(normal ? 10 : 0);
                frame.Background = new SolidColorBrush(full ? Microsoft.UI.Colors.Black : Windows.UI.Color.FromArgb(255, shade, shade, shade));
                frame.BorderThickness = new Thickness(normal ? 1 : 0);
                var target = normal ? new Rect(normalX, normalY, body.Width, body.Height + HeaderHeight) : owner.ScreenArea(work: !full);
                layout.Width = target.Width; layout.Height = target.Height;
                next.HorizontalOffset = target.X; next.VerticalOffset = target.Y;
                if (maximize is { Content: FontIcon icon })
                {
                    icon.Glyph = normal ? "\uE922" : "\uE923";
                    ToolTipService.SetToolTip(maximize, normal ? "Maximizar" : "Restaurar");
                }
                body.ModeChanged(value);
            };
        }
        if (maximized && body.ModeChanged != null && !body.CanFullscreen) { mode = Mode.Maximized; applyMode!(mode); SelectionChanged?.Invoke(); }
        window = frame;
        bool fadeIn = previousPopup == null && owner.Motion && body.Ready == null;
        if (fadeIn || body.Ready != null) frame.Opacity = 0;
        void Reveal()
        {
            var fade = new DoubleAnimation { From = 0, To = 1, Duration = TimeSpan.FromMilliseconds(90) };
            Storyboard.SetTarget(fade, frame);
            Storyboard.SetTargetProperty(fade, "Opacity");
            var story = new Storyboard();
            story.Children.Add(fade);
            story.Begin();
        }
        if (fadeIn) frame.Loaded += (_, _) => Reveal();
        next.Child = frame;
        next.Opened += (_, _) => owner.PreviewWindowOpened();
        next.IsOpen = true;
        owner.PreviewWindowOpened();
        try
        {
            if (body.Ready != null)
            {
                // Video: the window stays invisible until its picture is really
                // there, then appears whole. No stand-in image, no empty frame.
                var ready = body.Ready();
                if (await Task.WhenAny(ready, Task.Delay(2500)) == ready) await ready;
                frame.Opacity = 1;
            }
        }
        finally
        {
            if (previousPopup != null) { previousPopup.IsOpen = false; previousPopup.Child = null; }
            if (previousRelease != null)
            {
                try { previousRelease(); } catch (Exception ex) { Log.Write(ex); }
                ScheduleTrim();
            }
        }    }

    private async Task<Body> Build(FolderEntry row, Size limit)
    {
        // Online-only cloud files: never trigger a download just to preview.
        const System.IO.FileAttributes recall = (System.IO.FileAttributes)(0x1000 | 0x40000 | 0x400000);
        if (row.IsFolder || (File.GetAttributes(row.Path) & recall) != 0) return Card(row);
        string type = Path.GetExtension(row.Path);
        if (Images.Contains(type)) return await ImageBody(row, limit);
        if (Videos.Contains(type)) return await MediaBody(row, limit, video: true);
        if (Audio.Contains(type)) return await MediaBody(row, limit, video: false);
        if (type.Equals(".pdf", StringComparison.OrdinalIgnoreCase)) return await PdfBody(row, limit);
        if (type.Equals(".zip", StringComparison.OrdinalIgnoreCase) && await Task.Run(() => ZipView.Read(row.Path)) is { } contents) return ZipBody(contents, limit);
        try
        {
            if (Tables.Contains(type)) return await TableBody(row, limit);
            if (Documents.Contains(type)) return await DocumentBody(row, limit);
        }
        catch (Exception ex) { Log.Write(ex); } // damaged or protected: as plain text when it is text
        if (Texts.Contains(type) && await Task.Run(() => ReadText(row.Path)) is { } text) return TextBody(text, limit);
        return Card(row);
    }

    private double Raster => owner.RasterScale;

    private async Task<Body> ImageBody(FolderEntry row, Size limit)
    {
        var stream = await OpenRead(row.Path);
        try
        {
            // Header only: gives the final size, so the window never resizes.
            var decoder = await BitmapDecoder.CreateAsync(stream);
            double width = decoder.OrientedPixelWidth / Raster, height = decoder.OrientedPixelHeight / Raster;
            double fit = Math.Min(1, Math.Min(limit.Width / width, limit.Height / height));
            width = Math.Max(1, width * fit); height = Math.Max(1, height * fit);
            // The icon already on screen fills the frame until the image decodes.
            var image = new Image { Width = width, Height = height, Stretch = Stretch.Uniform, Source = Placeholder(row) };
            bool released = false;
            return new(image, Math.Max(width, 220), Math.Max(height, 90),
                () => { released = true; image.Source = null; stream.Dispose(); },
                async () =>
                {
                    var bitmap = new BitmapImage();
                    if (fit < 1) bitmap.DecodePixelWidth = (int)Math.Ceiling(Math.Max(width, height) * Raster);
                    stream.Seek(0);
                    await bitmap.SetSourceAsync(stream);
                    if (!released) image.Source = bitmap;
                });
        }
        catch { stream.Dispose(); throw; }
    }

    private static async Task<IRandomAccessStream> OpenRead(string path) =>
        (await Task.Run(() => new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))).AsRandomAccessStream();

    private ImageSource? Placeholder(FolderEntry row) =>
        IconService.TryGetFlyout(row.Path, true, IconRaster.Pixels(owner.PreviewIconSize, pane.XamlRoot?.RasterizationScale ?? Raster));

    private async Task<Body> MediaBody(FolderEntry row, Size limit, bool video)
    {
        const double controlsHeight = 48;
        if (!MpvPlayer.Available) return Card(row);
        Size Fit(Size natural)
        {
            if (!video) return new(Math.Min(460, limit.Width), 84);
            double w = natural.Width > 0 ? natural.Width : 16, h = natural.Height > 0 ? natural.Height : 9;
            double fit = Math.Min(Math.Min(limit.Width, 860) / w, Math.Min(limit.Height - controlsHeight, 640) / h);
            return new(Math.Min(limit.Width, Math.Max(440, w * fit)), Math.Max(140, h * fit));
        }
        double raster = Raster;
        var player = new MpvPlayer(row.Path, video, pane.DispatcherQueue, natural => { var f = Fit(natural); return ((int)Math.Round(f.Width * raster), (int)Math.Round(f.Height * raster)); });
        Size shown;
        // Nothing is on screen yet: the window opens with the picture in it.
        try { shown = Fit(await player.Ready.WaitAsync(TimeSpan.FromSeconds(5))); }
        catch { player.Dispose(); throw; }
        double width = shown.Width, height = shown.Height;
        bool released = false;
        Interlocked.Increment(ref mediaActive);
        var poster = video ? null : new Image { Width = 56, Height = 56, Stretch = Stretch.Uniform, Source = Placeholder(row) };
        var surface = new Grid { Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        if (poster != null) surface.Children.Add(poster);

        static Button IconButton(FontIcon icon, string name)
        {
            var button = new Button { Content = icon, Width = 34, Height = 32, Padding = new Thickness(0), IsTabStop = false, VerticalAlignment = VerticalAlignment.Center,
                Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new Thickness(0) };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(button, name);
            return button;
        }
        static Slider Bar(string name, double minimum, double maximum, double step)
        {
            var slider = new Slider { Minimum = minimum, Maximum = maximum, StepFrequency = step, IsThumbToolTipEnabled = false, IsTabStop = false, VerticalAlignment = VerticalAlignment.Center };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(slider, name);
            return slider;
        }
        static string Clock(double seconds)
        {
            var time = TimeSpan.FromSeconds(Math.Max(0, seconds));
            return time.TotalHours >= 1 ? time.ToString(@"h\:mm\:ss") : time.ToString(@"m\:ss");
        }
        const string playGlyph = "", pauseGlyph = "", soundGlyph = "", muteGlyph = "";
        var playIcon = new FontIcon { Glyph = pauseGlyph, FontSize = 15 };
        var soundIcon = new FontIcon { Glyph = soundGlyph, FontSize = 15 };
        var play = IconButton(playIcon, "Reproducir o pausar");
        var mute = IconButton(soundIcon, "Silenciar");
        var seek = Bar("Avance", 0, 1, .05);
        var time = new TextBlock { FontSize = 12, Opacity = .8, VerticalAlignment = VerticalAlignment.Center };
        var speed = Bar("Velocidad", .25, 3, .25);
        speed.Value = 1; speed.Width = 220;
        // "1×" button in the bar; its slider opens just above it.
        var speedText = new TextBlock { Text = "1×", FontSize = 13 };
        var speedButton = new Button { Content = speedText, MinWidth = 52, Height = 32, Padding = new Thickness(6, 0, 6, 0), IsTabStop = false, VerticalAlignment = VerticalAlignment.Center,
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new Thickness(0) };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(speedButton, "Elegir velocidad");
        bool dark = pane.ActualTheme == ElementTheme.Dark;
        byte panelShade = dark ? (byte)0x2c : (byte)0xfb, panelLine = dark ? (byte)0x55 : (byte)0xd0;
        var speedRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
        speedRow.Children.Add(new TextBlock { Text = "0,25×", FontSize = 12, Opacity = .7, VerticalAlignment = VerticalAlignment.Center });
        speedRow.Children.Add(speed);
        speedRow.Children.Add(new TextBlock { Text = "3×", FontSize = 12, Opacity = .7, VerticalAlignment = VerticalAlignment.Center });
        var speedPanel = new Border
        {
            Child = speedRow, Height = 44, Padding = new Thickness(12, 4, 12, 4), CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), RequestedTheme = pane.ActualTheme,
            Background = new SolidColorBrush(Windows.UI.Color.FromArgb(245, panelShade, panelShade, panelShade)),
            BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(255, panelLine, panelLine, panelLine))
        };
        // Its own popup: the picture is a separate window above the preview.
        var speedPopup = new Popup { XamlRoot = owner.PreviewXamlRoot, ShouldConstrainToRootBounds = false, Child = speedPanel };
        speedPopup.Opened += (_, _) => owner.PreviewWindowOpened();
        speedPanel.PreviewKeyDown += keyDown;
        speedPanel.PreviewKeyUp += keyUp;
        speedPanel.AddHandler(UIElement.PointerReleasedEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, _) => restoreFocus()), true);
        speedButton.Click += (_, _) =>
        {
            if (speedPopup.IsOpen) { speedPopup.IsOpen = false; return; }
            var corner = owner.RootPoint(speedButton);
            speedPopup.HorizontalOffset = corner.X + speedButton.ActualWidth - 330;
            speedPopup.VerticalOffset = corner.Y - 44 - 12;
            speedPopup.IsOpen = true;
            owner.PreviewWindowOpened();
        };
        bool playing = true, showing = false;
        double total = 0, position = 0;
        void Paint()
        {
            showing = true;
            if (total > 0) { seek.Maximum = total; seek.Value = position; }
            showing = false;
            time.Text = $"{Clock(position)} / {Clock(total)}";
            playIcon.Glyph = playing ? pauseGlyph : playGlyph;
        }

        // One seek at a time, always continuing with the newest target, so every
        // step of a drag shows a picture instead of being cancelled by the next.
        bool held = false, scrubbing = false;
        double? wanted = null;
        double issued = -1;
        bool seeking = false;
        long seekStarted = 0;
        void IssueSeek()
        {
            if (wanted is not { } target) return;
            seeking = true; issued = target; seekStarted = Environment.TickCount64;
            player.Seek(target, exact: !scrubbing);
        }
        void SeekDone()
        {
            if (released || !seeking) return;
            // A click can report two nearly equal values; only a real move seeks again.
            if (wanted is { } next && Math.Abs(next - issued) > .05) { IssueSeek(); return; }
            seeking = false; wanted = null;
        }
        void RequestSeek(double seconds)
        {
            wanted = position = seconds;
            Paint();
            if (!seeking) IssueSeek();
        }
        void RequestRate(double value)
        {
            speedText.Text = $"{value:0.##}×";
            player.Set("speed", value.ToString(System.Globalization.CultureInfo.InvariantCulture));
        }
        void SetPlaying(bool on)
        {
            playing = on;
            if (on && total > 0 && position >= total - .2) RequestSeek(0);
            player.Set("pause", on ? "no" : "yes");
            Paint();
        }
        play.Click += (_, _) => SetPlaying(!playing);
        mute.Click += (_, _) => { bool silent = soundIcon.Glyph == soundGlyph; soundIcon.Glyph = silent ? muteGlyph : soundGlyph; player.Set("mute", silent ? "yes" : "no"); };
        // Dragging scrubs a paused picture; releasing resumes.
        long heldSince = 0;
        seek.AddHandler(UIElement.PointerPressedEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, _) => { held = true; heldSince = Environment.TickCount64; }), true);
        void Release() { if (!held) return; held = false; if (scrubbing) { scrubbing = false; wanted = seek.Value; IssueSeek(); player.Set("pause", "no"); } }
        seek.AddHandler(UIElement.PointerReleasedEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, _) => Release()), true);
        seek.AddHandler(UIElement.PointerCaptureLostEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, _) => Release()), true);
        seek.ValueChanged += (_, e) =>
        {
            if (showing || released) return;
            if (held && Environment.TickCount64 - heldSince > 180 && playing && !scrubbing) { scrubbing = true; player.Set("pause", "yes"); }
            RequestSeek(e.NewValue);
        };
        speed.ValueChanged += (_, e) => RequestRate(e.NewValue);
        speedButton.DoubleTapped += (_, _) => speed.Value = 1;
        // Holding the picture down plays at double speed until it is let go.
        Popup? boostPopup = null;
        bool boosted = false, wasBoosted = false;
        long boostStarted = 0;
        var boostDelay = pane.DispatcherQueue.CreateTimer();
        boostDelay.Interval = TimeSpan.FromMilliseconds(200);
        boostDelay.IsRepeating = false;
        boostDelay.Tick += (_, _) =>
        {
            if (released || !boosted) return;
            var sign = new Border
            {
                Width = 56, Height = 34, CornerRadius = new CornerRadius(17), IsHitTestVisible = false, RequestedTheme = ElementTheme.Dark, Background = new SolidColorBrush(Windows.UI.Color.FromArgb(200, 0x20, 0x20, 0x20)),
                Child = new TextBlock { Text = "2×", FontSize = 15, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center }
            };
            var corner = owner.RootPoint(surface);
            boostPopup = new Popup { XamlRoot = owner.PreviewXamlRoot, ShouldConstrainToRootBounds = false, Child = sign, HorizontalOffset = corner.X + surface.ActualWidth / 2 - 28, VerticalOffset = corner.Y + 18 };
            boostPopup.IsOpen = true;
            owner.PreviewWindowOpened();
        };
        void EndBoost()
        {
            boostDelay.Stop();
            if (boostPopup != null) { boostPopup.IsOpen = false; boostPopup.Child = null; boostPopup = null; }
            if (!boosted) return;
            boosted = false;
            // A short press is a click.
            wasBoosted = Environment.TickCount64 - boostStarted > 250;
            if (!released) RequestRate(speed.Value);
        }
        surface.PointerPressed += (_, e) =>
        {
            wasBoosted = false;
            if (!video || !e.GetCurrentPoint(surface).Properties.IsLeftButtonPressed) return;
            surface.CapturePointer(e.Pointer);
            if (!playing) return;
            // At once: the sign that says so comes a moment later, so a click does not flash it.
            boosted = true;
            boostStarted = Environment.TickCount64;
            player.Set("speed", "2");
            boostDelay.Start();
        };
        surface.PointerReleased += (_, e) => { EndBoost(); surface.ReleasePointerCapture(e.Pointer); };
        surface.PointerCaptureLost += (_, _) => EndBoost();
        surface.PointerCanceled += (_, _) => EndBoost();
        surface.Tapped += (_, _) =>
        {
            if (speedPopup.IsOpen) speedPopup.IsOpen = false;
            // In full screen a click does nothing: Space pauses.
            else if (!wasBoosted && mode != Mode.Fullscreen) SetPlaying(!playing);
        };
        surface.DoubleTapped += (_, _) =>
        {
            if (!video) return;
            if (mode != Mode.Fullscreen) SetPlaying(!playing); // undo the first tap
            SetMode(mode == Mode.Fullscreen ? Mode.Normal : Mode.Fullscreen);
        };
        player.SeekDone += SeekDone;
        bool started = false;
        player.Status += (at, length, paused) =>
        {
            if (released) return;
            if (seeking && Environment.TickCount64 - seekStarted > 1500) SeekDone();
            if (length > 0) total = length;
            if (!seeking && !held) position = at;
            // Reaching the end pauses the player by itself.
            if (started && !scrubbing && paused && length > 0 && at >= length - .3) playing = false;
            Paint();
        };
        var bar = new Grid { Height = controlsHeight, Padding = new Thickness(8, 0, 12, 0), ColumnSpacing = 8 };
        FrameworkElement[] parts = [play, seek, time, mute, speedButton];
        for (int i = 0; i < parts.Length; i++)
        {
            bar.ColumnDefinitions.Add(new() { Width = ReferenceEquals(parts[i], seek) ? new GridLength(1, GridUnitType.Star) : GridLength.Auto });
            Grid.SetColumn(parts[i], i);
            bar.Children.Add(parts[i]);
        }
        var layout = new Grid();
        layout.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        layout.RowDefinitions.Add(new() { Height = GridLength.Auto });
        layout.Children.Add(surface);
        Grid.SetRow(bar, 1); layout.Children.Add(bar);
        Paint();

        // Full screen: only the picture. The controls float in their own popup
        // and show while the pointer moves.
        Popup? barPopup = null;
        Grid? floating = null;
        var current = Mode.Normal;
        long pointerMoved = 0;
        var pointer = owner.CursorPosition;
        void PlacePicture()
        {
            if (released || !video) return;
            var (x, y, w, h) = current == Mode.Fullscreen ? owner.MonitorPixels : owner.ScreenRect(surface);
            player.Place(x, y, w, h);
        }
        void ShowBar(bool on)
        {
            if (barPopup == null || barPopup.IsOpen == on) return;
            barPopup.IsOpen = on;
            if (on) owner.PreviewWindowOpened();
            if (!on) speedPopup.IsOpen = false;
        }
        void Skip(double seconds)
        {
            if (released || total <= 0) return;
            RequestSeek(Math.Clamp((wanted ?? position) + seconds, 0, Math.Max(0, total - .3)));
            pointerMoved = Environment.TickCount64; ShowBar(true);
        }
        void ChangeMode(Mode value)
        {
            EndBoost();
            speedPopup.IsOpen = false;
            ShowBar(false);
            if (current == Mode.Fullscreen && floating != null)
            {
                floating.Children.Remove(bar);
                Grid.SetColumn(bar, 0); Grid.SetRow(bar, 1);
                layout.Children.Add(bar);
                barPopup!.Child = null; barPopup = null; floating = null;
            }
            current = value;
            if (value == Mode.Fullscreen)
            {
                layout.Children.Remove(bar);
                Grid.SetRow(bar, 0);
                var screen = owner.ScreenArea(work: false);
                floating = new Grid
                {
                    Width = Math.Min(920, screen.Width - 80), Height = controlsHeight + 2, RequestedTheme = pane.ActualTheme, CornerRadius = new CornerRadius(10), BorderThickness = new Thickness(1),
                    Background = new SolidColorBrush(Windows.UI.Color.FromArgb(240, panelShade, panelShade, panelShade)),
                    BorderBrush = new SolidColorBrush(Windows.UI.Color.FromArgb(255, panelLine, panelLine, panelLine))
                };
                foreach (var column in new[] { new GridLength(1, GridUnitType.Star), GridLength.Auto }) floating.ColumnDefinitions.Add(new() { Width = column });
                var exits = new StackPanel { Orientation = Orientation.Horizontal, Padding = new Thickness(0, 0, 8, 0) };
                exits.Children.Add(GlyphButton("\uE73F", "Salir de pantalla completa", () => SetMode(Mode.Normal)));
                exits.Children.Add(GlyphButton("\uE8BB", "Cerrar", () => { Close(); restoreFocus(); }));
                Grid.SetColumn(exits, 1);
                floating.Children.Add(bar); floating.Children.Add(exits);
                floating.PreviewKeyDown += keyDown;
                floating.PreviewKeyUp += keyUp;
                floating.AddHandler(UIElement.PointerReleasedEvent, new Microsoft.UI.Xaml.Input.PointerEventHandler((_, _) => restoreFocus()), true);
                barPopup = new Popup
                {
                    XamlRoot = owner.PreviewXamlRoot, ShouldConstrainToRootBounds = false, Child = floating,
                    HorizontalOffset = screen.X + (screen.Width - floating.Width) / 2, VerticalOffset = screen.Y + screen.Height - controlsHeight - 26
                };
            }
            layout.UpdateLayout();
            owner.PreviewWindowOpened();
            PlacePicture();
            // Again once the popup window itself has moved.
            AfterRenderedFrames(2, () =>
            {
                PlacePicture();
                player.KeepAboveFrame();
                if (current == Mode.Fullscreen && !released) { pointerMoved = Environment.TickCount64; ShowBar(true); }
            });
        }
        // Piggybacks on the player's status updates; no extra timer.
        player.Status += (_, _, _) =>
        {
            if (released) return;
            player.KeepAboveFrame();
            if (current != Mode.Fullscreen) return;
            var now = owner.CursorPosition;
            if (Math.Abs(now.X - pointer.X) + Math.Abs(now.Y - pointer.Y) > 3) { pointer = now; pointerMoved = Environment.TickCount64; ShowBar(true); }
            else if (Environment.TickCount64 - pointerMoved > 2500 && !held && !speedPopup.IsOpen && !(floating != null && owner.IsCursorOver(floating))) ShowBar(false);
        };
        return new(layout, Math.Min(width, limit.Width), Math.Min(height + controlsHeight, limit.Height), () =>
        {
            released = true;
            Interlocked.Decrement(ref mediaActive);
            speedPopup.IsOpen = false;
            EndBoost();
            if (barPopup != null) { barPopup.IsOpen = false; barPopup.Child = null; }
            if (poster != null) poster.Source = null;
            player.Dispose();
        }, Ready: Reveal, ModeChanged: video ? ChangeMode : null, Media: video ? new MediaKeys(() => { SetPlaying(!playing); pointerMoved = Environment.TickCount64; ShowBar(true); }, Skip) : null);

        // The finished layout gives the exact place for the picture; both appear
        // together and playback starts then.
        async Task Reveal()
        {
            var drawn = new TaskCompletionSource();
            AfterRenderedFrames(2, () => drawn.TrySetResult());
            // Drawing can be throttled when nothing else is on screen; never wait on it.
            await Task.WhenAny(drawn.Task, Task.Delay(60));
            if (released) return;
            layout.UpdateLayout();
            owner.PreviewWindowOpened(); // the frame first, then the picture above it
            PlacePicture();
            started = true;
            player.Set("pause", "no");
        }
    }
    private static void AfterRenderedFrames(int frames, Action action)
    {
        void Tick(object? sender, object args)
        {
            if (--frames > 0) return;
            CompositionTarget.Rendering -= Tick;
            action();
        }
        CompositionTarget.Rendering += Tick;
    }

    private async Task<Body> PdfBody(FolderEntry row, Size limit)
    {
        if (!PdfFile.Available) return Card(row);
        var document = await PdfFile.OpenAsync(row.Path);
        int count = document.PageCount;
        double ratio = document.Ratio(0);
        // Wide enough to read; taller pages scroll. Every size is a whole number of
        // screen pixels: any resampling of the page would blur its text.
        double Snap(double value) => Math.Floor(value * Raster) / Raster;
        double width = Snap(Math.Min(limit.Width, Math.Max(860, Math.Min(1080, limit.Height / ratio))));
        double pageWidth = Snap(width - 28), height = Snap(Math.Min(limit.Height, pageWidth * ratio + 16));
        int pixelWidth = (int)Math.Round(pageWidth * Raster);
        bool released = false;
        var shown = new System.Collections.Concurrent.ConcurrentDictionary<int, byte>();
        var placed = new TaskCompletionSource();
        // The first page is drawn before the window appears, unless it is a heavy one.
        var firstPage = document.RenderAsync(0, pixelWidth, () => !released);
        await Task.WhenAny(firstPage, Task.Delay(200));
        // Virtualized: only pages near the viewport exist, however long the file.
        var pages = new ItemsRepeater
        {
            Margin = new Thickness(Snap(14), 0, 0, Snap(14)), HorizontalAlignment = HorizontalAlignment.Left, VerticalCacheLength = 1, Layout = new StackLayout { Spacing = Snap(10) },
            ItemTemplate = (DataTemplate)Microsoft.UI.Xaml.Markup.XamlReader.Load("<DataTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'><Border Background='White' UseLayoutRounding='True'><Grid><Image Stretch='Fill' UseLayoutRounding='True'/><Canvas IsHitTestVisible='False'/></Grid></Border></DataTemplate>")
        };
        var selection = new PdfSelection(document, pages, () => selectionChanged?.Invoke());
        pages.ElementPrepared += async (_, e) =>
        {
            if (e.Element is not Border { Child: Grid sheet } holder || sheet.Children[0] is not Image image) return;
            int index = e.Index;
            holder.Tag = index; holder.Width = pageWidth;
            image.Source = null;
            try
            {
                selection.PageShown(index, holder);
                holder.Height = Math.Round(pixelWidth * document.Ratio(index)) / Raster;
                shown[index] = 0;
                bool Wanted() => !Volatile.Read(ref released) && shown.ContainsKey(index); // asked from the drawing thread
                var drawing = index == 0 ? firstPage : document.RenderAsync(index, pixelWidth, Wanted);
                if (await drawing is not { } page || released || !Equals(holder.Tag, index)) return;
                var bitmap = new WriteableBitmap(page.Width, page.Height);
                using (var pixels = System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeBufferExtensions.AsStream(bitmap.PixelBuffer)) pixels.Write(page.Pixels);
                bitmap.Invalidate();
                holder.Height = page.Height / Raster;
                image.Source = bitmap;
                if (index == 0) placed.TrySetResult();
            }
            catch (Exception ex) { Log.Write(ex); }
        };
        pages.ElementClearing += (_, e) => { if (e.Element is Border { Child: Grid sheet } holder) { if (holder.Tag is int gone) { shown.TryRemove(gone, out byte removed); selection.PageHidden(gone, holder); } holder.Tag = null; ((Image)sheet.Children[0]).Source = null; } };
        pages.ItemsSource = Enumerable.Range(0, count).ToList();
        var scroll = new ScrollViewer { Content = pages, IsTabStop = false };
        return new(scroll, width, height, () => { released = true; document.Dispose(); pages.ItemsSource = null; scroll.Content = null; }, null, count == 1 ? "1 página" : $"{count} páginas", Ready: async () =>
        {
            // Appears whole, with its first page in place; a heavy page is not waited for.
            await Task.WhenAny(placed.Task, Task.Delay(250));
            var drawn = new TaskCompletionSource();
            AfterRenderedFrames(1, () => drawn.TrySetResult());
            await Task.WhenAny(drawn.Task, Task.Delay(40));
        }, Selection: selection);
    }

    private async Task<Body> FolderBody(FolderGrid folder, Size limit, double offset)
    {
        // The same size for every folder, so going in and out does not move the window.
        double width = Math.Min(780, limit.Width), height = Math.Min(500, limit.Height);
        await Task.WhenAny(folder.Warm(30), Task.Delay(120));
        int folders = folder.Entries.Count(e => e.IsFolder), files = folder.Entries.Count - folders;
        var parts = new List<string>();
        if (folders > 0) parts.Add(folders == 1 ? "1 carpeta" : $"{folders} carpetas");
        if (files > 0) parts.Add(files == 1 ? "1 archivo" : $"{files}{(folder.Truncated ? "+" : "")} archivos");
        return new(folder.Build(offset), width, height, folder.Release, null, string.Join(" · ", parts), ModeChanged: _ => { }, CanFullscreen: false);
    }

    private async Task<Body> TableBody(FolderEntry row, Size limit)
    {
        var file = await Task.Run(() => TableFile.Open(row.Path));
        var view = new TableView(file, () => selectionChanged?.Invoke());
        try { await view.Open(0); }
        catch { view.Release(); throw; }
        double width = Math.Clamp(view.ContentWidth + 20, Math.Min(720, limit.Width), limit.Width), height = Math.Clamp(view.ContentHeight, Math.Min(360, limit.Height), Math.Min(680, limit.Height));
        var details = new List<string>();
        if (file.Names.Count > 1) details.Add($"{file.Names.Count} hojas");
        if (view.Sheet is { Complete: true } sheet)
        {
            details.Add(sheet.RowCount == 1 ? "1 fila" : $"{(sheet.Truncated ? "primeras " : "")}{sheet.RowCount:N0} filas");
            details.Add(sheet.ColumnCount == 1 ? "1 columna" : $"{sheet.ColumnCount} columnas");
        }
        return new(view.Build(), width, height, view.Release, null, string.Join(" · ", details), ModeChanged: _ => { }, Selection: view, CanFullscreen: false);
    }

    private async Task<Body> DocumentBody(FolderEntry row, Size limit)
    {
        var file = await Task.Run(() => DocumentFile.Open(row.Path));
        if (file.Blocks.Count == 0) return Card(row);
        var view = new DocumentView(file, pane.ActualTheme == ElementTheme.Dark, () => selectionChanged?.Invoke());
        double height = Math.Clamp(view.EstimatedHeight(), Math.Min(220, limit.Height), limit.Height);
        string detail = file.Slides switch { 0 => "", 1 => "1 diapositiva", var count => $"{count} diapositivas" };
        return new(view.Build(), Math.Min(880, limit.Width), height, view.Release, null, detail, ModeChanged: _ => { }, Selection: view.Selection, CanFullscreen: false);
    }

    private Body ZipBody(ZipView.Contents contents, Size limit)
    {
        var view = new ZipView(contents, Raster, Units);
        // Room for the folders that will be opened.
        double height = Math.Clamp(ZipView.HeightFor(view.VisibleRows), Math.Min(380, limit.Height), Math.Min(600, limit.Height));
        var files = contents.Files == 1 ? "1 archivo" : $"{contents.Files}{(contents.Truncated ? "+" : "")} archivos";
        return new(view.Build(), Math.Min(720, limit.Width), height, view.Release, null, $"{files} · {Units(contents.Size)} sin comprimir");
    }
    private static string? ReadText(string path)
    {
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        var bytes = new byte[(int)Math.Min(stream.Length, TextLimit)];
        int read = stream.ReadAtLeast(bytes, bytes.Length, throwOnEndOfStream: false);
        bool utf16 = read >= 2 && (bytes[0], bytes[1]) is (0xFF, 0xFE) or (0xFE, 0xFF);
        if (!utf16 && Array.IndexOf(bytes, (byte)0, 0, read) >= 0) return null; // binary
        using var reader = new StreamReader(new MemoryStream(bytes, 0, read), System.Text.Encoding.UTF8, detectEncodingFromByteOrderMarks: true);
        string text = reader.ReadToEnd();
        if (!utf16 && text.AsSpan(0, Math.Max(0, text.Length - 4)).Contains('�')) text = System.Text.Encoding.Latin1.GetString(bytes, 0, read);
        // One endless line has to be laid out whole.
        bool cut = stream.Length > read;
        if (text.Length > 65536 && text.Split('\n').Max(l => l.Length) > LongLine) { text = text[..65536]; cut = true; }
        return cut ? text + "\n…" : text;
    }

    private Body TextBody(string text, Size limit)
    {
        var view = new DocumentView(DocumentFile.FromText(text), pane.ActualTheme == ElementTheme.Dark, () => selectionChanged?.Invoke());
        return new(view.Build(), Math.Min(880, limit.Width), Math.Clamp(view.EstimatedHeight() + 10, Math.Min(140, limit.Height), Math.Min(680, limit.Height)), view.Release, ModeChanged: _ => { }, Selection: view.Selection, CanFullscreen: false);
    }
    private Body Card(FolderEntry row)
    {
        var image = new Image { Width = 112, Height = 112, Stretch = Stretch.Uniform, Source = Placeholder(row) };
        var text = new StackPanel { Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
        void Line(string value) => text.Children.Add(new TextBlock { Text = value, Opacity = .8, TextTrimming = TextTrimming.CharacterEllipsis });
        if (row.IsFolder) Line("Carpeta"); else Line(string.IsNullOrEmpty(row.Type) ? Path.GetExtension(row.Path) : row.Type);
        var count = row.IsFolder ? new TextBlock { Opacity = .8 } : null;
        if (count != null) text.Children.Add(count);
        Line("Modificado: " + row.Modified.ToLocalTime().ToString("g"));
        var layout = new Grid { Padding = new Thickness(18, 0, 18, 18), ColumnSpacing = 18 };
        layout.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        layout.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
        layout.Children.Add(image);
        Grid.SetColumn(text, 1); layout.Children.Add(text);
        bool released = false;
        return new(layout, 420, 150, () => { released = true; image.Source = null; }, async () =>
        {
            var icon = await IconService.LoadFlyout(row.Path, !row.IsFolder, IconRaster.Pixels(112, Raster));
            if (!released && icon != null) image.Source = icon;
            if (count == null) return;
            int items = await Task.Run(() => { try { return Directory.EnumerateFileSystemEntries(row.Path).Take(10000).Count(); } catch { return -1; } });
            if (!released && items >= 0) count.Text = Loc.Items(items);
        });
    }

    private static string SizeText(string path)
    {
        try
        {
            return Units(new FileInfo(path).Length);
        }
        catch { return ""; }
    }
    private static string Units(double size)
    {
        string[] units = ["B", "KB", "MB", "GB", "TB"];
        int unit = 0;
        while (size >= 1024 && unit < units.Length - 1) { size /= 1024; unit++; }
        return $"{size:0.#} {units[unit]}";
    }
}
