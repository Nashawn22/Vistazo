using System.Globalization;
using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Windows.Foundation;

namespace Vistazo;

// video/audio playback for quick previews through libmpv, loaded only
// when the first video is opened. Every player call runs on its own thread; the
// picture lives in a click-through window placed over the preview, so keyboard
// focus and clicks stay with the preview.
internal sealed unsafe class MpvPlayer : IDisposable
{
    private const string Library = "libmpv-2.dll";
    private static string LibraryPath => Path.Combine(AppContext.BaseDirectory, Library);
    public static bool Available => File.Exists(LibraryPath);

    // Loads the library ahead of the first video.
    public static void Warm()
    {
        if (!Available) return;
        _ = Task.Run(() =>
        {
            nint mpv = mpv_create();
            if (mpv == 0) return;
            foreach (var name in new[] { "config", "load-scripts", "terminal", "input-media-keys", "ytdl" }) mpv_set_option_string(mpv, name, "no");
            mpv_set_option_string(mpv, "vo", "null"); mpv_set_option_string(mpv, "ao", "null");
            mpv_initialize(mpv);
            mpv_terminate_destroy(mpv);
        });
    }

    private readonly DispatcherQueue queue;
    private readonly TaskCompletionSource<Size> ready = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly object gate = new();
    private nint window, handle;
    private bool closed;

    // First picture decoded (paused); the result is the video's display size.
    public Task<Size> Ready => ready.Task;
    public event Action<double, double, bool>? Status;
    public event Action? SeekDone;

    public MpvPlayer(string path, bool video, DispatcherQueue queue, Func<Size, (int Width, int Height)> fit)
    {
        this.queue = queue;
        if (video)
        {
            // Layered + transparent: clicks reach the preview underneath.
            window = CreateWindowExW(0x08000000 | 0x80 | 0x8 | 0x80000 | 0x20, "Static", null, 0x80000000 | 0x02000000, -32000, -32000, 640, 360, 0, 0, 0, 0);
            SetLayeredWindowAttributes(window, 0, 255, 2);
            // Shown separately: a window created visible takes activation, and
            // Explorer would lose the keyboard.
            SetWindowPos(window, -1, -32000, -32000, 640, 360, 0x40 | 0x10);
        }
        new Thread(() => Run(path, video, fit)) { IsBackground = true, Name = "Preview player" }.Start();
    }

    private void Run(string path, bool video, Func<Size, (int Width, int Height)> fit)
    {
        nint mpv = 0;
        try
        {
            mpv = mpv_create();
            if (mpv == 0) throw new IOException("mpv_create failed.");
            void Option(string name, string value) => mpv_set_option_string(mpv, name, value);
            if (video)
            {
                Option("wid", window.ToString(CultureInfo.InvariantCulture));
                Option("vo", "gpu"); Option("gpu-context", "d3d11"); Option("hwdec", "d3d11va"); Option("profile", "fast");
                Option("gpu-shader-cache-dir", Path.Combine(Log.DirectoryPath, "video-cache"));
            }
            else { Option("vid", "no"); Option("vo", "null"); }
            // Only plays the given file: no user config, scripts, downloads, or
            // files referenced from inside it.
            foreach (var name in new[] { "config", "load-scripts", "osc", "ytdl", "input-default-bindings", "input-vo-keyboard", "input-cursor", "input-media-keys", "terminal", "access-references", "save-position-on-quit", "audio-display", "cache" }) Option(name, "no");
            // Speed changes are heard (and, as the picture follows the sound, seen) only
            // after the sound already prepared has played: keep little of it.
            Option("audio-buffer", "0.03"); Option("af", "scaletempo2");
            Option("sub-auto", "no"); Option("audio-file-auto", "no"); Option("osd-level", "0"); Option("keep-open", "yes"); Option("pause", "yes");
            if (mpv_initialize(mpv) < 0) throw new IOException("mpv_initialize failed.");
            lock (gate) handle = mpv;
            Send("loadfile", path);
            Size size = default;
            long polled = 0;
            while (!Volatile.Read(ref closed))
            {
                int* e = mpv_wait_event(mpv, .1);
                if (*e == 1) break; // shutdown
                if (*e == 17 && video) // picture size known: fit before the first frame
                {
                    size = new(Number(mpv, "dwidth"), Number(mpv, "dheight"));
                    if (size.Width > 0 && size.Height > 0) { var (w, h) = fit(size); SetWindowPos(window, 0, 0, 0, w, h, 0x4000 | 0x10 | 0x4 | 0x2); }
                }
                else if (*e == 21) // playback restart: first frame, or a finished seek
                {
                    if (!ready.TrySetResult(size)) queue.TryEnqueue(() => { if (!closed) SeekDone?.Invoke(); });
                }
                else if (*e == 7) // end of file
                {
                    int* data = *(int**)((byte*)e + 16);
                    if (data != null && *data == 4) ready.TrySetException(new IOException("The file could not be played."));
                }
                if (Environment.TickCount64 - polled < 100) continue;
                polled = Environment.TickCount64;
                double at = Number(mpv, "time-pos"), length = Number(mpv, "duration");
                bool paused = mpv_get_property_flag(mpv, "pause", 3, out int flag) >= 0 && flag != 0;
                queue.TryEnqueue(() => { if (!closed) Status?.Invoke(at, length, paused); });
            }
        }
        catch (Exception ex) { Log.Write(ex); ready.TrySetException(ex); }
        finally
        {
            lock (gate) { handle = 0; closed = true; }
            ready.TrySetCanceled();
            if (mpv != 0) mpv_terminate_destroy(mpv);
            nint old = window;
            if (old != 0) queue.TryEnqueue(() => DestroyWindow(old));
        }
    }

    private static double Number(nint mpv, string name) => mpv_get_property_double(mpv, name, 5, out double value) >= 0 ? value : 0;

    // Queued inside the player; never waits.
    public void Send(params string[] arguments)
    {
        lock (gate)
        {
            if (handle == 0 || closed) return;
            var pointers = stackalloc nint[arguments.Length + 1];
            for (int i = 0; i < arguments.Length; i++) pointers[i] = Marshal.StringToCoTaskMemUTF8(arguments[i]);
            pointers[arguments.Length] = 0;
            mpv_command_async(handle, 0, pointers);
            for (int i = 0; i < arguments.Length; i++) Marshal.FreeCoTaskMem(pointers[i]);
        }
    }
    public void Set(string property, string value) => Send("set", property, value);
    public void Seek(double seconds, bool exact) => Send("seek", seconds.ToString("0.###", CultureInfo.InvariantCulture), exact ? "absolute+exact" : "absolute+keyframes");

    // Screen pixels. Topmost, without activating.
    public void Place(int x, int y, int width, int height) { if (window != 0 && !closed) SetWindowPos(window, -1, x, y, width, height, 0x10); }

    // The frame's own window can end up above the picture after it is resized.
    public void KeepAboveFrame()
    {
        if (window == 0 || closed || !GetWindowRect(window, out var mine)) return;
        for (nint above = GetWindow(window, 3); above != 0; above = GetWindow(above, 3))
        {
            GetWindowThreadProcessId(above, out int process);
            if (process != Environment.ProcessId || !IsWindowVisible(above) || !GetWindowRect(above, out var other)) continue;
            // Only the frame covers the whole picture; bars and menus are smaller.
            if (other.Left <= mine.Left + 2 && other.Top <= mine.Top + 2 && other.Right >= mine.Right - 2 && other.Bottom >= mine.Bottom - 2)
            {
                SetWindowPos(above, window, 0, 0, 0, 0, 0x13 | 0x200);
                return;
            }
        }
    }

    public void Dispose()
    {
        lock (gate)
        {
            if (closed) return;
            closed = true;
            if (handle != 0) mpv_wakeup(handle);
        }
        if (window != 0) SetWindowPos(window, 0, -32000, -32000, 0, 0, 0x10 | 0x4 | 0x1);
    }

    [DllImport(Library)] private static extern nint mpv_create();
    [DllImport(Library)] private static extern int mpv_initialize(nint handle);
    [DllImport(Library)] private static extern void mpv_terminate_destroy(nint handle);
    [DllImport(Library)] private static extern void mpv_wakeup(nint handle);
    [DllImport(Library)] private static extern int mpv_set_option_string(nint handle, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, [MarshalAs(UnmanagedType.LPUTF8Str)] string value);
    [DllImport(Library, EntryPoint = "mpv_get_property")] private static extern int mpv_get_property_double(nint handle, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, int format, out double value);
    [DllImport(Library, EntryPoint = "mpv_get_property")] private static extern int mpv_get_property_flag(nint handle, [MarshalAs(UnmanagedType.LPUTF8Str)] string name, int format, out int value);
    [DllImport(Library)] private static extern int mpv_command_async(nint handle, ulong id, nint* arguments);
    [DllImport(Library)] private static extern int* mpv_wait_event(nint handle, double timeout);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern nint CreateWindowExW(int extended, string name, string? title, uint style, int x, int y, int width, int height, nint parent, nint menu, nint instance, nint data);
    [DllImport("user32.dll")] private static extern bool SetLayeredWindowAttributes(nint window, uint key, byte alpha, uint flags);
    [DllImport("user32.dll")] private static extern bool SetWindowPos(nint window, nint after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] private static extern bool DestroyWindow(nint window);
    [StructLayout(LayoutKind.Sequential)] private struct Bounds { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] private static extern bool GetWindowRect(nint window, out Bounds bounds);
    [DllImport("user32.dll")] private static extern nint GetWindow(nint window, uint relation);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(nint window);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(nint window, out int process);
}
