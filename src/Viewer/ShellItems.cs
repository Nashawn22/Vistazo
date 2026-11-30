using System.Runtime.InteropServices;

namespace Vistazo;

// Which file is under the pointer (or selected) in Explorer or on the desktop.
// Read-only; runs on a background thread.
internal static unsafe class ShellItems
{
    // Explorer's window objects only answer calls from a single-threaded apartment.
    public static Task<string?> Ask(Func<string?> question)
    {
        var answer = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
        var thread = new Thread(() =>
        {
            try { answer.SetResult(question()); }
            catch (Exception ex) { Log.Write(ex); answer.TrySetResult(null); }
        }) { IsBackground = true };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        return answer.Task;
    }

    public static string? UnderPointerOrSelected(out nint explorer)
    {
        explorer = Native.GetForegroundWindow();
        if (!Native.GetCursorPos(out var cursor)) return null;
        return At(explorer, cursor.X, cursor.Y) ?? Selected(explorer);
    }

    // Why the last lookup found nothing. Never contains file names.
    public static string Reason { get; private set; } = "";
    public static string? At(nint window, int x, int y)
    {
        bool desktop = IsDesktop(window);
        if (!desktop && Native.Class(window) != "CabinetWClass") { Reason = "active window class " + Native.Class(window); return null; }
        if (HoveredItem(x, y) is not { } hovered) { Reason = "no item under the pointer, desktop=" + desktop; return null; }
        if (desktop)
        {
            var onDesktop = OnDesktop(hovered.Name);
            if (onDesktop == null) Reason = "desktop item not found";
            return onDesktop;
        }
        nint view = View(window);
        if (view == 0) { Reason = "no folder view"; return null; }
        try
        {
            // Explorer numbers its items in view order; the name confirms it.
            if (int.TryParse(hovered.Id, out int index) && index >= 0 && Item(view, index) is { } exact && exact.Name == hovered.Name) return exact.Path;
            int count = Math.Min(Count(view, 2), 3000);
            for (int i = 0; i < count; i++)
                if (Item(view, i) is { } item && item.Name == hovered.Name) return item.Path;
            Reason = $"item not in view: index {hovered.Id.Length > 0}, items {count}";
            return null;
        }
        finally { Marshal.Release(view); }
    }

    public static string? Selected(nint window)
    {
        if (Native.Class(window) != "CabinetWClass") return null;
        nint view = View(window);
        if (view == 0) return null;
        try
        {
            if (Count(view, 1) < 1) return null;
            int index = -1;
            return ((delegate* unmanaged[Stdcall]<nint, int*, int>)Slot(view, 10))(view, &index) >= 0 && index >= 0 ? Item(view, index)?.Path : null;
        }
        finally { Marshal.Release(view); }
    }

    private static bool IsDesktop(nint window) => Native.Class(window) is "Progman" or "WorkerW";

    private static string? OnDesktop(string name)
    {
        foreach (var folder in new[] { Environment.SpecialFolder.DesktopDirectory, Environment.SpecialFolder.CommonDesktopDirectory })
        {
            var root = Environment.GetFolderPath(folder);
            if (root.Length == 0 || name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) continue;
            var exact = Path.Combine(root, name);
            if (File.Exists(exact) || Directory.Exists(exact)) return exact;
            // Explorer may be hiding the extension.
            var match = Directory.EnumerateFiles(root).FirstOrDefault(f => string.Equals(Path.GetFileNameWithoutExtension(f), name, StringComparison.OrdinalIgnoreCase));
            if (match != null) return match;
        }
        return null;
    }

    // ---- UI Automation: the list item under a screen point
    private static (string Name, string Id)? HoveredItem(int x, int y)
    {
        var classId = new Guid("ff48dba4-60ef-4201-aa87-54103eef594e"); var interfaceId = new Guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee");
        if (CoCreateInstance(in classId, 0, 1, in interfaceId, out nint automation) < 0) return null;
        nint walker = 0, element = 0;
        try
        {
            long point = (uint)x | ((long)y << 32);
            if (((delegate* unmanaged[Stdcall]<nint, long, nint*, int>)Slot(automation, 7))(automation, point, &element) < 0 || element == 0) return null;
            ((delegate* unmanaged[Stdcall]<nint, nint*, int>)Slot(automation, 14))(automation, &walker);
            for (int depth = 0; depth < 6 && element != 0; depth++)
            {
                int type = 0;
                ((delegate* unmanaged[Stdcall]<nint, int*, int>)Slot(element, 21))(element, &type);
                if (type == 50007) return (Text(element, 23), Text(element, 29)); // list item
                if (walker == 0) return null;
                nint parent = 0;
                ((delegate* unmanaged[Stdcall]<nint, nint, nint*, int>)Slot(walker, 3))(walker, element, &parent);
                Marshal.Release(element);
                element = parent;
            }
            return null;
        }
        finally
        {
            if (element != 0) Marshal.Release(element);
            if (walker != 0) Marshal.Release(walker);
            Marshal.Release(automation);
        }
    }
    private static string Text(nint element, int slot)
    {
        nint text = 0;
        if (((delegate* unmanaged[Stdcall]<nint, nint*, int>)Slot(element, slot))(element, &text) < 0 || text == 0) return "";
        try { return Marshal.PtrToStringBSTR(text); } finally { Marshal.FreeBSTR(text); }
    }

    // ---- Shell view (IFolderView2) of the window's active tab
    private static nint View(nint window)
    {
        nint tab = FindWindowExW(window, 0, "ShellTabWindowClass", null);
        dynamic? shell = null;
        try
        {
            shell = Activator.CreateInstance(Type.GetTypeFromProgID("Shell.Application")!);
            dynamic windows = shell!.Windows();
            int count = windows.Count;
            for (int i = 0; i < count; i++)
            {
                dynamic? entry = windows.Item(i);
                if (entry == null) continue;
                long owner;
                try { owner = (long)entry.HWND; } catch { continue; }
                if (owner != window.ToInt64()) continue;
                nint unknown = Marshal.GetIUnknownForObject((object)entry);
                try { if (ActiveView(unknown, tab) is var view && view != 0) return view; }
                finally { Marshal.Release(unknown); }
            }
        }
        catch (Exception ex) { Log.Write(ex); }
        return 0;
    }
    private static nint ActiveView(nint unknown, nint tab)
    {
        var provider = new Guid("6d5140c1-7436-11ce-8034-00aa006009fa"); var service = new Guid("4c96be40-915c-11cf-99d3-00aa004ae837");
        var browser = new Guid("000214e2-0000-0000-c000-000000000046"); var folderView = new Guid("1af3a467-214f-4298-908e-06b03e0b39f9");
        if (Marshal.QueryInterface(unknown, in provider, out nint services) < 0) return 0;
        nint shellBrowser = 0, shellView = 0;
        try
        {
            if (((delegate* unmanaged[Stdcall]<nint, Guid*, Guid*, nint*, int>)Slot(services, 3))(services, &service, &browser, &shellBrowser) < 0 || shellBrowser == 0) return 0;
            nint owner = 0;
            ((delegate* unmanaged[Stdcall]<nint, nint*, int>)Slot(shellBrowser, 3))(shellBrowser, &owner);
            if (tab != 0 && owner != tab) return 0; // another tab of the same window
            if (((delegate* unmanaged[Stdcall]<nint, nint*, int>)Slot(shellBrowser, 15))(shellBrowser, &shellView) < 0 || shellView == 0) return 0;
            return Marshal.QueryInterface(shellView, in folderView, out nint view) >= 0 ? view : 0;
        }
        finally
        {
            if (shellView != 0) Marshal.Release(shellView);
            if (shellBrowser != 0) Marshal.Release(shellBrowser);
            Marshal.Release(services);
        }
    }
    private static int Count(nint view, uint which)
    {
        int count = 0;
        return ((delegate* unmanaged[Stdcall]<nint, uint, int*, int>)Slot(view, 7))(view, which, &count) >= 0 ? count : 0;
    }
    private static (string Name, string Path)? Item(nint view, int index)
    {
        var shellItem = new Guid("43826d1e-e718-42ee-bc55-a1e261c37bfe");
        nint item = 0;
        if (((delegate* unmanaged[Stdcall]<nint, int, Guid*, nint*, int>)Slot(view, 29))(view, index, &shellItem, &item) < 0 || item == 0) return null;
        try { return DisplayName(item, 0) is { } name && DisplayName(item, 0x80058000) is { } path ? (name, path) : null; }
        finally { Marshal.Release(item); }
    }
    private static string? DisplayName(nint item, uint kind)
    {
        nint text = 0;
        if (((delegate* unmanaged[Stdcall]<nint, uint, nint*, int>)Slot(item, 5))(item, kind, &text) < 0 || text == 0) return null;
        try { return Marshal.PtrToStringUni(text); } finally { Marshal.FreeCoTaskMem(text); }
    }

    private static nint Slot(nint instance, int index) => (*(nint**)instance)[index];
    [DllImport("ole32.dll")] private static extern int CoCreateInstance(in Guid classId, nint outer, uint context, in Guid interfaceId, out nint instance);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern nint FindWindowExW(nint parent, nint after, string name, string? title);
}
