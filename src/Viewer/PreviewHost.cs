using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.Foundation;

namespace Vistazo;

// What a quick preview needs from whoever shows it.
internal interface IPreviewHost
{
    XamlRoot PreviewXamlRoot { get; }
    Rect PreviewArea(FrameworkElement pane);
    Point RootPoint(FrameworkElement element);
    (int X, int Y, int Width, int Height) ScreenRect(FrameworkElement element);
    (int X, int Y, int Width, int Height) MonitorPixels { get; }
    Rect ScreenArea(bool work);
    (int X, int Y) CursorPosition { get; }
    bool IsCursorOver(FrameworkElement element);
    bool PreviewFullscreen { get; set; }
    bool Motion { get; }
    double RasterScale { get; }
    int PreviewIconSize { get; }
    // Called when a preview window opens, so it can be put above other programs.
    void PreviewWindowOpened();
}

// Stand-alone viewer for files in Explorer and on the desktop. It is started and
// driven by the small keyboard agent (Vistazo.exe) through window messages, never
// takes the keyboard, and exits when the agent no longer needs it.
internal sealed class PreviewHost : IPreviewHost
{
    internal const string WindowClass = "VistazoHost", OpenProperty = "VistazoOpen", CopyProperty = "VistazoCopy", InsideProperty = "VistazoInside", TextProperty = "VistazoText", SizeProperty = "VistazoSize";
    private const uint Toggle = 0x8001, Escape = 0x8002, Follow = 0x8003, CloseView = 0x8004, CopyText = 0x8005, Step = 0x8006, SelectText = 0x8007, Smaller = 0x8009;
    private static PreviewHost? instance;
    private readonly Window window = new() { Title = "Vistazo" };
    private readonly Grid root = new();
    private readonly string? initial;
    private readonly WindowProcedure procedure;
    private QuickPreview? preview;
    private MonitorData monitor;
    private nint messages, handle, explorer;
    private int request;

    public static void Start(string? argument) { instance = new PreviewHost(argument); instance.Open(); }

    private PreviewHost(string? argument)
    {
        initial = argument;
        procedure = Message;
        monitor = Native.Monitors().FirstOrDefault(m => m.Primary) ?? Native.Monitors()[0];
    }

    private void Open()
    {
        window.Content = root;
        handle = WinRT.Interop.WindowNative.GetWindowHandle(window);
        if (window.AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter)
        {
            presenter.SetBorderAndTitleBar(false, false);
            presenter.IsResizable = presenter.IsMaximizable = presenter.IsMinimizable = false;
            presenter.IsAlwaysOnTop = true;
        }
        window.AppWindow.IsShownInSwitchers = false;
        // Invisible anchor: previews are its popups. No activation, no clicks.
        Native.SetWindowLongPtrW(handle, -20, (nint)(Native.GetWindowLongPtrW(handle, -20).ToInt64() | 0x80 | 0x08000000 | 0x80000 | 0x20));
        SetLayeredWindowAttributes(handle, 0, 0, 2);
        root.Loaded += async (_, _) =>
        {
            IconService.SetTheme(root.ActualTheme == ElementTheme.Dark);
            CreateMessageWindow();
            // First uses are slow (COM, player library): do them now, in the background.
            _ = ShellItems.Ask(() => ShellItems.UnderPointerOrSelected(out _));
            MpvPlayer.Warm();
            PdfFile.Warm();
            if (initial == "--now") await ToggleAtPointer();
            else if (initial != null && (File.Exists(initial) || Directory.Exists(initial))) await Show(initial);
        };
        MoveToMonitor();
        window.AppWindow.Show(false);
        MoveToMonitor();
    }

    private void MoveToMonitor() => SetWindowPos(handle, -1, monitor.Bounds.Left, monitor.Bounds.Top, 1, 1, 0x10);

    private async Task ToggleAtPointer()
    {
        int current = ++request;
        bool open = preview?.CurrentPath != null;
        if (open && preview!.HandleSpace(PointerOnPreview())) return;
        var found = await ShellItems.Ask(() => ShellItems.UnderPointerOrSelected(out explorer));
        if (current != request) return;
        if (found == null) Log.Write("Vistazo: no file. " + ShellItems.Reason);
        if (found == null || (open && found == preview?.CurrentPath)) preview?.Close();
        else await Show(found);
    }

    private async Task FollowSelection()
    {
        int current = ++request;
        // Explorer moves its own selection first.
        await Task.Delay(60);
        var found = await ShellItems.Ask(() => ShellItems.Selected(explorer));
        if (current != request || preview?.CurrentPath is not { } shown || found == null || found == shown) return;
        await Show(found);
    }

    private async Task Show(string path)
    {
        Native.GetCursorPos(out var cursor);
        var target = Native.Monitors().FirstOrDefault(m => m.Bounds.Contains(cursor.X, cursor.Y)) ?? monitor;
        if (target.Handle != monitor.Handle || target.Bounds != monitor.Bounds || preview?.CurrentPath == null) { monitor = target; MoveToMonitor(); }
        bool folder = Directory.Exists(path);
        if (!folder && !File.Exists(path)) { Log.Write("Vistazo: not a file on disk, type " + Path.GetExtension(path)); return; }
        SetPropW(messages, OpenProperty, 1);
        WatchClicks();
        FileSystemInfo info = folder ? new DirectoryInfo(path) : new FileInfo(path);
        var row = new FolderEntry(path, info.Name, folder, info.LastWriteTime, info.CreationTime, "");
        // Small artwork first, so the frame never opens empty.
        if (!folder && QuickPreview.NeedsArtwork(path))
        {
            var artwork = IconService.LoadFlyout(path, !folder, IconRaster.Pixels(PreviewIconSize, root.XamlRoot.RasterizationScale));
            await Task.WhenAny(artwork, Task.Delay(120));
        }
        if (preview == null)
        {
            preview = new QuickPreview(this, root, (_, _) => { }, (_, _) => { }, ReturnFocus);
            preview.Closed += () => { SetPropW(messages, OpenProperty, 0); clicks?.Stop(); };
            preview.SelectionChanged += () => { SetPropW(messages, CopyProperty, preview.CanCopy ? 1 : 0); SetPropW(messages, InsideProperty, preview.InsideFile ? 1 : 0); SetPropW(messages, TextProperty, preview.CanSelect ? 1 : 0); SetPropW(messages, SizeProperty, preview.FullscreenVideo ? 2 : preview.Expanded ? 1 : 0); };
        }
        await preview.Show(row);
    }

    // Clicks inside the preview may activate it; the keyboard belongs to Explorer.
    private void ReturnFocus() => root.DispatcherQueue.TryEnqueue(() => { if (explorer != 0 && IsWindow(explorer)) Native.SetForegroundWindow(explorer); });

    // A click anywhere else closes the preview. Looks at the buttons only while
    // something is open; no mouse hook, so the mouse is never slowed down.
    private Microsoft.UI.Dispatching.DispatcherQueueTimer? clicks;
    private bool buttonDown;
    private void WatchClicks()
    {
        if (clicks == null)
        {
            clicks = root.DispatcherQueue.CreateTimer();
            clicks.Interval = TimeSpan.FromMilliseconds(25);
            clicks.Tick += (_, _) =>
            {
                bool clicked = NewClick();
                if (!clicked || preview?.CurrentPath == null || PointerOnPreview()) return;
                request++;
                preview.Close();
            };
        }
        if (clicks.IsRunning) return;
        NewClick(); // forget the clicks made before
        clicks.Start();
    }
    private bool NewClick()
    {
        bool down = false, since = false;
        foreach (int button in (ReadOnlySpan<int>)[1, 2, 4])
        {
            int state = GetAsyncKeyState(button);
            down |= (state & 0x8000) != 0;
            since |= (state & 1) != 0;
        }
        bool fresh = !buttonDown && (down || since);
        buttonDown = down;
        return fresh;
    }
    [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);

    private bool PointerOnPreview()
    {
        if (!Native.GetCursorPos(out var cursor)) return false;
        Native.GetWindowThreadProcessId(WindowFromPoint(cursor), out var pid);
        return pid == Environment.ProcessId;
    }

    private void CreateMessageWindow()
    {
        var name = Marshal.StringToHGlobalUni(WindowClass);
        var definition = new WindowDefinition { Procedure = Marshal.GetFunctionPointerForDelegate(procedure), Name = name };
        RegisterClassW(ref definition);
        messages = CreateWindowExW(0x80, WindowClass, "", 0x80000000, 0, 0, 0, 0, 0, 0, 0, 0);
    }
    private nint Message(nint hwnd, uint message, nint wParam, nint lParam)
    {
        switch (message)
        {
            case Toggle: Run(ToggleAtPointer); return 0;
            case Escape: preview?.EscapeKey(); return 0;
            case Smaller: preview?.LeaveExpanded(); return 0;
            case Follow: Run(FollowSelection); return 0;
            case 0x4A: // WM_COPYDATA: show this path
                var copy = Marshal.PtrToStructure<CopyData>(lParam);
                if (copy.Kind != 0x5649 || copy.Size is < 4 or > 65000) return 0;
                var path = Marshal.PtrToStringUni(copy.Data, copy.Size / 2).TrimEnd('\0');
                Run(() => Show(path));
                return 1;
            case CopyText: if (preview is { CanCopy: true } current) Run(current.Copy); return 0;
            case Step when preview is { FullscreenVideo: true } playing: if ((int)wParam is 0x25 or 0x27) playing.SkipVideo((int)wParam == 0x25 ? -5 : 5); return 0;
            case Step: if (preview is { InsideFile: true } inside) { int direction = (int)wParam is 0x25 or 0x26 ? -1 : 1; Run(() => inside.Step(direction)); } return 0;
            case SelectText: preview?.SelectAll(); return 0;
            case CloseView: request++; preview?.Close(); return 0;
            case 0x10: preview?.Close(); window.Close(); Application.Current.Exit(); return 0; // WM_CLOSE
        }
        return DefWindowProcW(hwnd, message, wParam, lParam);
    }
    private static async void Run(Func<Task> action) { try { await action(); } catch (Exception ex) { Log.Write(ex); } }

    // The always-on-top flag can be lost (the viewer is never the active program),
    // which would leave previews behind Explorer. Only windows without it are
    // raised, so the picture stays above its frame and menus above the picture.
    public void PreviewWindowOpened()
    {
        EnumThreadWindows(GetCurrentThreadId(), (window, _) =>
        {
            if (IsWindowVisible(window) && Native.Class(window).Contains("Popup", StringComparison.Ordinal)
                && (Native.GetWindowLongPtrW(window, -20).ToInt64() & 8) == 0)
                SetWindowPos(window, -1, 0, 0, 0, 0, 0x13);
            return true;
        }, 0);
    }

    private Point Origin { get { var p = new Native.POINT(); ClientToScreen(handle, ref p); return new(p.X, p.Y); } }
    private double Scale => root.XamlRoot.RasterizationScale;
    public XamlRoot PreviewXamlRoot => root.XamlRoot;
    public bool PreviewFullscreen { get; set; }
    public bool Motion { get; } = new Windows.UI.ViewManagement.UISettings().AnimationsEnabled;
    public double RasterScale => Scale;
    public int PreviewIconSize => 64;
    public (int X, int Y) CursorPosition => Native.GetCursorPos(out var cursor) ? (cursor.X, cursor.Y) : (0, 0);
    public (int X, int Y, int Width, int Height) MonitorPixels => (monitor.Bounds.Left, monitor.Bounds.Top, monitor.Bounds.Width, monitor.Bounds.Height);
    public Point RootPoint(FrameworkElement element) => element.TransformToVisual(root).TransformPoint(new Point());
    public (int X, int Y, int Width, int Height) ScreenRect(FrameworkElement element)
    {
        var point = RootPoint(element); var origin = Origin;
        return ((int)(origin.X + Math.Round(point.X * Scale)), (int)(origin.Y + Math.Round(point.Y * Scale)), (int)Math.Round(element.ActualWidth * Scale), (int)Math.Round(element.ActualHeight * Scale));
    }
    public Rect ScreenArea(bool work)
    {
        var area = work ? monitor.Work : monitor.Bounds; var origin = Origin;
        return new((area.Left - origin.X) / Scale, (area.Top - origin.Y) / Scale, area.Width / Scale, area.Height / Scale);
    }
    public Rect PreviewArea(FrameworkElement pane)
    {
        var area = ScreenArea(work: true);
        return new(area.X + 24, area.Y + 24, Math.Max(200, area.Width - 48), Math.Max(200, area.Height - 48));
    }
    public bool IsCursorOver(FrameworkElement element)
    {
        if (!element.IsLoaded) return false;
        var (x, y, w, h) = ScreenRect(element); var (cx, cy) = CursorPosition;
        return cx >= x && cx < x + w && cy >= y && cy < y + h;
    }

    [StructLayout(LayoutKind.Sequential)] private struct CopyData { public nint Kind; public int Size; public nint Data; }
    private delegate nint WindowProcedure(nint hwnd, uint message, nint wParam, nint lParam);
    [StructLayout(LayoutKind.Sequential)]
    private struct WindowDefinition { public uint Style; public nint Procedure; public int Extra, WindowExtra; public nint Instance, Icon, Cursor, Background, Menu, Name; }
    [DllImport("user32.dll")] private static extern ushort RegisterClassW(ref WindowDefinition definition);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern nint CreateWindowExW(int extended, string name, string title, uint style, int x, int y, int width, int height, nint parent, nint menu, nint instance, nint data);
    [DllImport("user32.dll")] private static extern nint DefWindowProcW(nint hwnd, uint message, nint wParam, nint lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern bool SetPropW(nint hwnd, string name, nint value);
    [DllImport("user32.dll")] private static extern bool SetLayeredWindowAttributes(nint window, uint key, byte alpha, uint flags);
    [DllImport("user32.dll")] private static extern bool SetWindowPos(nint window, nint after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] private static extern bool ClientToScreen(nint window, ref Native.POINT point);
    [DllImport("user32.dll")] private static extern nint WindowFromPoint(Native.POINT point);
    [DllImport("user32.dll")] private static extern bool IsWindow(nint window);
    private delegate bool WindowVisitor(nint window, nint data);
    [DllImport("user32.dll")] private static extern bool EnumThreadWindows(uint thread, WindowVisitor visitor, nint data);
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(nint window);
}
