// Vistazo: tiny background agent. Space over a file in Explorer or on the desktop
// opens the preview viewer (VistazoViewer.exe).
//
// The keyboard hook exists ONLY while Explorer, the desktop or the viewer is the
// active window; in any other program there is no hook at all. It looks at Space,
// Esc and the arrows. Other keys are never read beyond "a key was typed just now"
// (so Space still works while typing a name), and nothing is stored or sent.
using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

static class Vistazo
{
    const string HostClass = "VistazoHost", OpenProperty = "VistazoOpen";
    const uint Toggle = 0x8001, EscapeKey = 0x8002, Follow = 0x8003, CloseView = 0x8004, CopyText = 0x8005, Step = 0x8006, SelectText = 0x8007, Smaller = 0x8009, TrayMessage = 0x8010;
    const int IdleCloseMs = 15 * 60 * 1000;

    static IntPtr hook, window;
    static HookProc hookProc; static WinEventProc eventProc; static WndProc wndProc; // kept alive
    static bool spaceDown, paused;
    static int lastTyped, lastUse;
    static IntPtr lastForeground;
    static NotifyIconData tray;

    [STAThread]
    static void Main()
    {
        bool first;
        using (var mutex = new Mutex(true, "Local\\Vistazo.Agent", out first))
        {
            if (!first) return;
            SetProcessDPIAware();
            lastUse = Environment.TickCount;
            CreateTray();
            eventProc = OnForeground;
            SetWinEventHook(3, 3, IntPtr.Zero, eventProc, 0, 0, 0); // foreground changes
            SetWinEventHook(0x14, 0x17, IntPtr.Zero, eventProc, 0, 0, 0); // Alt+Tab and minimize/restore
            SetTimer(window, (IntPtr)1, 30000, IntPtr.Zero);
            Update(GetForegroundWindow());
            Message m;
            while (GetMessageW(out m, IntPtr.Zero, 0, 0) > 0) { TranslateMessage(ref m); DispatchMessageW(ref m); }
            SetHook(false);
            PostMessageW(Host(), 0x10, IntPtr.Zero, IntPtr.Zero);
            Shell_NotifyIconW(2, ref tray);
            GC.KeepAlive(mutex);
        }
    }

    // Alt+Tab reports its own switcher window and not always the final one, so the
    // real active window is read now and again shortly after.
    static void OnForeground(IntPtr h, uint e, IntPtr hwnd, int o, int c, uint t, uint time)
    {
        Update(GetForegroundWindow());
        SetTimer(window, (IntPtr)2, 200, IntPtr.Zero);
    }

    static void Update(IntPtr foreground)
    {
        bool files = IsFiles(foreground), viewer = IsViewer(foreground);
        // Nothing at all runs next to a full-screen or borderless program.
        if (!files && !viewer && CoversScreen(foreground)) { SetHook(false); PostMessageW(Host(), 0x10, IntPtr.Zero, IntPtr.Zero); return; }
        // Windows can drop a hook silently; renew it whenever Explorer becomes active.
        if (foreground != lastForeground) SetHook(false);
        lastForeground = foreground;
        SetHook(!paused && (files || viewer));
        if (files || viewer) lastUse = Environment.TickCount;
        else if (IsOpen()) PostMessageW(Host(), CloseView, IntPtr.Zero, IntPtr.Zero);
        // Have the viewer ready while an Explorer window is in use.
        if (!paused && files && ClassOf(foreground) == "CabinetWClass" && Host() == IntPtr.Zero) StartViewer(false);
    }

    static void SetHook(bool on)
    {
        if (on && hook == IntPtr.Zero) { hookProc = OnKey; hook = SetWindowsHookExW(13, hookProc, GetModuleHandleW(null), 0); }
        else if (!on && hook != IntPtr.Zero) { UnhookWindowsHookEx(hook); hook = IntPtr.Zero; spaceDown = false; }
    }

    static IntPtr OnKey(int code, IntPtr wParam, IntPtr lParam)
    {
        if (code == 0)
        {
            int key = Marshal.ReadInt32(lParam);
            bool down = wParam == (IntPtr)0x100 || wParam == (IntPtr)0x104;
            if (key == 0x20)
            {
                if (!down) { if (spaceDown) { spaceDown = false; return (IntPtr)1; } }
                else if (spaceDown) return (IntPtr)1; // held
                else if (!Modifiers() && (IsOpen() || (FocusOnFiles() && Environment.TickCount - lastTyped > 900)))
                {
                    spaceDown = true;
                    lastUse = Environment.TickCount;
                    var host = Host();
                    if (host != IntPtr.Zero) PostMessageW(host, Toggle, IntPtr.Zero, IntPtr.Zero);
                    else StartViewer(true);
                    return (IntPtr)1;
                }
            }
            else if (down)
            {
                // Ctrl+C copies the text selected in a PDF preview; otherwise it is Explorer's.
                if (key == 0x43 && GetAsyncKeyState(0x11) < 0 && GetAsyncKeyState(0x10) >= 0 && GetAsyncKeyState(0x12) >= 0 && IsOpen() && GetPropW(Host(), "VistazoCopy") != IntPtr.Zero)
                {
                    PostMessageW(Host(), CopyText, IntPtr.Zero, IntPtr.Zero);
                    return (IntPtr)1;
                }
                if (key == 0x41 && GetAsyncKeyState(0x11) < 0 && GetAsyncKeyState(0x10) >= 0 && GetAsyncKeyState(0x12) >= 0 && IsOpen() && GetPropW(Host(), "VistazoText") != IntPtr.Zero)
                {
                    PostMessageW(Host(), SelectText, IntPtr.Zero, IntPtr.Zero);
                    return (IntPtr)1;
                }
                if (key == 0x1B) { if (IsOpen()) { PostMessageW(Host(), EscapeKey, IntPtr.Zero, IntPtr.Zero); return (IntPtr)1; } }
                // Backspace makes an enlarged preview small again; in a full-screen video the arrows move through it.
                else if (key == 0x08 && IsOpen() && GetPropW(Host(), "VistazoSize") != IntPtr.Zero) { PostMessageW(Host(), Smaller, IntPtr.Zero, IntPtr.Zero); return (IntPtr)1; }
                else if (key >= 0x25 && key <= 0x28 && IsOpen() && GetPropW(Host(), "VistazoSize") == (IntPtr)2) { PostMessageW(Host(), Step, (IntPtr)key, IntPtr.Zero); return (IntPtr)1; }
                // A file opened from a folder preview: arrows go through that folder.
                else if (key >= 0x25 && key <= 0x28 && IsOpen() && GetPropW(Host(), "VistazoInside") != IntPtr.Zero) { PostMessageW(Host(), Step, (IntPtr)key, IntPtr.Zero); return (IntPtr)1; }
                else if (key >= 0x21 && key <= 0x28) { if (IsOpen()) PostMessageW(Host(), Follow, IntPtr.Zero, IntPtr.Zero); }
                else if ((key >= 0x30 && key <= 0x5A) || (key >= 0x60 && key <= 0x6F) || key >= 0xBA) lastTyped = Environment.TickCount;
            }
        }
        return CallNextHookEx(hook, code, wParam, lParam);
    }

    static bool Modifiers() { return GetAsyncKeyState(0x10) < 0 || GetAsyncKeyState(0x11) < 0 || GetAsyncKeyState(0x12) < 0 || GetAsyncKeyState(0x5B) < 0 || GetAsyncKeyState(0x5C) < 0; }

    // True only in the file list itself: not while renaming, searching or in the address bar.
    static bool FocusOnFiles()
    {
        var foreground = GetForegroundWindow();
        if (!IsFiles(foreground)) return false;
        var info = new GuiThreadInfo(); info.Size = Marshal.SizeOf(typeof(GuiThreadInfo));
        uint pid;
        if (!GetGUIThreadInfo(GetWindowThreadProcessId(foreground, out pid), ref info) ) return false;
        var name = ClassOf(info.Focus);
        // Typing: rename box, classic search and address boxes.
        if (name == "Edit" || name.StartsWith("RichEdit", StringComparison.OrdinalIgnoreCase) || info.Caret != IntPtr.Zero) return false;
        if (InFileView(info.Focus, foreground)) return true;
        // After Alt+Tab the focus can rest on Explorer's frame or toolbar instead of
        // the list. With the pointer over the files that is still meant for a file,
        // unless something was typed there moments ago.
        if (Environment.TickCount - lastTyped < 4000) return false;
        Point p; GetCursorPos(out p);
        var under = WindowFromPoint(p);
        return under != IntPtr.Zero && InFileView(under, foreground);
    }
    static bool InFileView(IntPtr start, IntPtr top)
    {
        for (var h = start; h != IntPtr.Zero && h != top; h = GetParent(h)) if (ClassOf(h) == "SHELLDLL_DefView") return true;
        return false;
    }
    static bool CoversScreen(IntPtr h)
    {
        var name = ClassOf(h);
        if (h == IntPtr.Zero || name == "Shell_TrayWnd" || name == "XamlExplorerHostIslandWindow" || name == "MultitaskingViewFrame" || name == "ForegroundStaging" || name == "Windows.UI.Core.CoreWindow" || name == "TaskSwitcherWnd") return false;
        Rect r; var m = new MonitorInfo(); m.Size = Marshal.SizeOf(typeof(MonitorInfo));
        if (!GetWindowRect(h, out r) || !GetMonitorInfoW(MonitorFromWindow(h, 2), ref m)) return false;
        return r.L <= m.Bounds.L && r.T <= m.Bounds.T && r.R >= m.Bounds.R && r.B >= m.Bounds.B;
    }
    static bool IsFiles(IntPtr h) { var name = ClassOf(h); return name == "CabinetWClass" || name == "Progman" || name == "WorkerW"; }
    static bool IsViewer(IntPtr h)
    {
        var host = Host();
        if (host == IntPtr.Zero || h == IntPtr.Zero) return false;
        uint a, b; GetWindowThreadProcessId(host, out a); GetWindowThreadProcessId(h, out b);
        return a == b;
    }
    static IntPtr Host() { return FindWindowW(HostClass, null); }
    static bool IsOpen() { var host = Host(); return host != IntPtr.Zero && GetPropW(host, OpenProperty) != IntPtr.Zero; }
    static string ClassOf(IntPtr h) { var b = new StringBuilder(64); GetClassNameW(h, b, 64); return b.ToString(); }

    static int viewerStarted;
    static void StartViewer(bool now)
    {
        if (viewerStarted != 0 && Environment.TickCount - viewerStarted < 4000) return;
        viewerStarted = Environment.TickCount;
        var exe = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "VistazoViewer.exe");
        // Not from inside the hook: starting a process can take longer than a hook may.
        ThreadPool.QueueUserWorkItem(_ =>
        {
            try { using (Process.Start(new ProcessStartInfo(exe, now ? "--now" : "") { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(exe) })) { } }
            catch { }
        });
    }

    static void CreateTray()
    {
        wndProc = OnMessage;
        var definition = new WindowClass { Procedure = Marshal.GetFunctionPointerForDelegate(wndProc), Name = "VistazoAgent" };
        RegisterClassW(ref definition);
        window = CreateWindowExW(0, "VistazoAgent", "", 0, 0, 0, 0, 0, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        IntPtr large, small;
        ExtractIconExW(Path.Combine(Environment.SystemDirectory, "imageres.dll"), 22, out large, out small, 1);
        tray = new NotifyIconData { Size = Marshal.SizeOf(typeof(NotifyIconData)), Window = window, Id = 1, Flags = 7, Callback = TrayMessage, Icon = small, Tip = "Vistazo: espacio sobre un archivo" };
        Shell_NotifyIconW(0, ref tray);
    }
    static IntPtr OnMessage(IntPtr h, uint message, IntPtr wParam, IntPtr lParam)
    {
        if (message == TrayMessage && ((int)lParam == 0x205 || (int)lParam == 0x202)) { ShowMenu(); return IntPtr.Zero; }
        if (message == 0x113 && wParam == (IntPtr)2) { KillTimer(window, (IntPtr)2); Update(GetForegroundWindow()); return IntPtr.Zero; }
        if (message == 0x113) // timer: let the viewer go when Explorer has not been used for a while
        {
            var foreground = GetForegroundWindow();
            if (Host() != IntPtr.Zero && !IsOpen() && !(ClassOf(foreground) == "CabinetWClass") && Environment.TickCount - lastUse > IdleCloseMs)
                PostMessageW(Host(), 0x10, IntPtr.Zero, IntPtr.Zero);
            return IntPtr.Zero;
        }
        if (message == 0x10 || message == 0x11) { PostQuitMessage(0); return IntPtr.Zero; }
        return DefWindowProcW(h, message, wParam, lParam);
    }
    static void ShowMenu()
    {
        var menu = CreatePopupMenu();
        AppendMenuW(menu, 0, (IntPtr)1, paused ? "Reanudar" : "Pausar");
        AppendMenuW(menu, 0, (IntPtr)2, "Salir");
        Point p; GetCursorPos(out p); SetForegroundWindow(window);
        int choice = TrackPopupMenu(menu, 0x100 | 2, p.X, p.Y, 0, window, IntPtr.Zero);
        DestroyMenu(menu);
        if (choice == 1)
        {
            paused = !paused;
            if (paused) { SetHook(false); PostMessageW(Host(), 0x10, IntPtr.Zero, IntPtr.Zero); } else Update(GetForegroundWindow());
        }
        else if (choice == 2) PostQuitMessage(0);
    }

    delegate IntPtr HookProc(int code, IntPtr wParam, IntPtr lParam);
    delegate void WinEventProc(IntPtr hook, uint e, IntPtr hwnd, int o, int c, uint thread, uint time);
    delegate IntPtr WndProc(IntPtr h, uint message, IntPtr wParam, IntPtr lParam);
    [StructLayout(LayoutKind.Sequential)] struct Point { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct MonitorInfo { public int Size; public Rect Bounds, Work; public uint Flags; }
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
    [DllImport("user32.dll")] static extern bool GetMonitorInfoW(IntPtr monitor, ref MonitorInfo info);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] static extern bool KillTimer(IntPtr window, IntPtr id);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [StructLayout(LayoutKind.Sequential)] struct Message { public IntPtr Window; public uint Id; public IntPtr W, L; public uint Time; public Point At; }
    [StructLayout(LayoutKind.Sequential)] struct GuiThreadInfo { public int Size, Flags; public IntPtr Active, Focus, Capture, MenuOwner, MoveSize, Caret; public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct WindowClass { public uint Style; public IntPtr Procedure; public int Extra, WindowExtra; public IntPtr Instance, Icon, Cursor, Background; public string Menu, Name; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct NotifyIconData
    {
        public int Size; public IntPtr Window; public uint Id, Flags, Callback; public IntPtr Icon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Tip;
        public uint State, StateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string Info;
        public uint Version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string InfoTitle;
        public uint InfoFlags; public Guid Item; public IntPtr BalloonIcon;
    }
    [DllImport("user32.dll")] static extern IntPtr SetWindowsHookExW(int id, HookProc proc, IntPtr module, uint thread);
    [DllImport("user32.dll")] static extern bool UnhookWindowsHookEx(IntPtr hook);
    [DllImport("user32.dll")] static extern IntPtr CallNextHookEx(IntPtr hook, int code, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint min, uint max, IntPtr module, WinEventProc proc, uint process, uint thread, uint flags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetModuleHandleW(string name);
    [DllImport("user32.dll")] static extern int GetMessageW(out Message message, IntPtr window, uint min, uint max);
    [DllImport("user32.dll")] static extern bool TranslateMessage(ref Message message);
    [DllImport("user32.dll")] static extern IntPtr DispatchMessageW(ref Message message);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern void PostQuitMessage(int code);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string name, string title);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetPropW(IntPtr window, string name);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int length);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GuiThreadInfo info);
    [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr window);
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] static extern bool GetCursorPos(out Point point);
    [DllImport("user32.dll")] static extern IntPtr SetTimer(IntPtr window, IntPtr id, uint ms, IntPtr proc);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern ushort RegisterClassW(ref WindowClass definition);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateWindowExW(int extended, string name, string title, uint style, int x, int y, int w, int h, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr data);
    [DllImport("user32.dll")] static extern IntPtr DefWindowProcW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern IntPtr CreatePopupMenu();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool AppendMenuW(IntPtr menu, uint flags, IntPtr id, string text);
    [DllImport("user32.dll")] static extern int TrackPopupMenu(IntPtr menu, uint flags, int x, int y, int reserved, IntPtr window, IntPtr rect);
    [DllImport("user32.dll")] static extern bool DestroyMenu(IntPtr menu);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern bool Shell_NotifyIconW(uint message, ref NotifyIconData data);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern uint ExtractIconExW(string file, int index, out IntPtr large, out IntPtr small, uint count);
}
