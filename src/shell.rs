// Which file is under the pointer (or selected) in Explorer or on the desktop.
// Read-only. Explorer's objects answer only from a single-threaded apartment.
use crate::agent::class_of;
use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TOP_LEVEL_BROWSER: GUID = GUID::from_u128(0x4c96be40_915c_11cf_99d3_00aa004ae837);

pub fn under_pointer_or_selected() -> Option<(PathBuf, isize)> {
    unsafe {
        let window = GetForegroundWindow();
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        at(window, point).or_else(|| selected(window)).map(|p| (p, window.0 as isize))
    }
}
unsafe fn at(window: HWND, point: POINT) -> Option<PathBuf> {
    let class = class_of(window);
    let desktop = class == "Progman" || class == "WorkerW";
    if !desktop && class != "CabinetWClass" {
        return None;
    }
    let (name, id) = hovered(point)?;
    if desktop {
        return on_desktop(&name);
    }
    let view = folder_view(window)?;
    // Explorer numbers its items in view order; the name confirms it.
    if let Some((shown, path)) = id.parse::<i32>().ok().filter(|i| *i >= 0).and_then(|i| item(&view, i)) {
        if shown == name {
            return Some(path);
        }
    }
    let count = view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0).min(3000);
    (0..count).filter_map(|i| item(&view, i)).find(|(shown, _)| *shown == name).map(|(_, path)| path)
}
pub fn selected(window: HWND) -> Option<PathBuf> {
    unsafe {
        if class_of(window) != "CabinetWClass" {
            return None;
        }
        let view = folder_view(window)?;
        if view.ItemCount(SVGIO_SELECTION).unwrap_or(0) < 1 {
            return None;
        }
        item(&view, view.GetFocusedItem().ok()?).map(|(_, path)| path)
    }
}
unsafe fn on_desktop(name: &str) -> Option<PathBuf> {
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return None;
    }
    for id in [FOLDERID_Desktop, FOLDERID_PublicDesktop] {
        let Ok(text) = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) else { continue };
        let root = PathBuf::from(text.to_string().unwrap_or_default());
        CoTaskMemFree(Some(text.0 as _));
        if root.join(name).exists() {
            return Some(root.join(name));
        }
        // Explorer may be hiding the extension.
        if let Some(found) = std::fs::read_dir(&root).ok()?.flatten().map(|e| e.path()).find(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(name))) {
            return Some(found);
        }
    }
    None
}
unsafe fn hovered(point: POINT) -> Option<(String, String)> {
    let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
    let walker = automation.ControlViewWalker().ok()?;
    let mut element = automation.ElementFromPoint(point).ok()?;
    for _ in 0..6 {
        if element.CurrentControlType().ok()? == UIA_ListItemControlTypeId {
            return Some((element.CurrentName().ok()?.to_string(), element.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default()));
        }
        element = walker.GetParentElement(&element).ok()?;
    }
    None
}
// The view of the window's active tab.
unsafe fn folder_view(window: HWND) -> Option<IFolderView2> {
    let tab = FindWindowExW(window, None, w!("ShellTabWindowClass"), None).unwrap_or_default();
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
    for i in 0..windows.Count().ok()? {
        let Ok(entry) = windows.Item(&VARIANT::from(i)) else { continue };
        let Ok(services) = entry.cast::<IServiceProvider>() else { continue };
        let Ok(browser) = services.QueryService::<IShellBrowser>(&TOP_LEVEL_BROWSER) else { continue };
        let Ok(owner) = browser.GetWindow() else { continue };
        if owner != window && GetAncestor(owner, GA_ROOT) != window || !tab.is_invalid() && owner != tab && owner != window {
            continue;
        }
        if let Some(view) = browser.QueryActiveShellView().ok().and_then(|v| v.cast().ok()) {
            return Some(view);
        }
    }
    None
}
unsafe fn item(view: &IFolderView2, index: i32) -> Option<(String, PathBuf)> {
    let item: IShellItem = view.GetItem(index).ok()?;
    Some((name(&item, SIGDN_NORMALDISPLAY)?, PathBuf::from(name(&item, SIGDN_FILESYSPATH)?)))
}
unsafe fn name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    let text = item.GetDisplayName(kind).ok()?;
    let result = text.to_string().ok();
    CoTaskMemFree(Some(text.0 as _));
    result
}
