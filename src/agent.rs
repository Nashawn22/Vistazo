// The keyboard. The hook exists only while Explorer, the desktop or the preview is
// active; other keys are never read beyond "a key was typed just now".
use crate::view::{self, CLOSE, COPY, ESCAPE, FOLLOW, SELECT, SMALLER, STEP, TOGGLE, TURN};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static HOOK: AtomicIsize = AtomicIsize::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static LAST: AtomicIsize = AtomicIsize::new(0);
static TYPED: AtomicU32 = AtomicU32::new(0);
static SPACE: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
const TRAY: u32 = WM_APP + 1;

fn window() -> HWND {
    HWND(WINDOW.load(Relaxed) as _)
}
pub fn class_of(h: HWND) -> String {
    let mut text = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut text) };
    String::from_utf16_lossy(&text[..n.max(0) as usize])
}
fn ticks() -> u32 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
}

pub fn run() {
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(procedure), lpszClassName: w!("VistazoAgent"), ..Default::default() };
        RegisterClassW(&class);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("VistazoAgent"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, None, None) else { return };
        WINDOW.store(hwnd.0 as isize, Relaxed);
        tray(NIM_ADD);
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(foreground), 0, 0, 0);
        SetWinEventHook(EVENT_SYSTEM_SWITCHSTART, EVENT_SYSTEM_MINIMIZEEND, None, Some(foreground), 0, 0, 0);
        update(GetForegroundWindow());
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        set_hook(false);
        tray(NIM_DELETE);
        view::post(WM_CLOSE, 0);
    }
}

unsafe fn tray(action: NOTIFY_ICON_MESSAGE) {
    let mut small = HICON::default();
    ExtractIconExW(w!("imageres.dll"), 22, None, Some(&mut small), 1);
    let mut data = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: window(), uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage: TRAY, hIcon: small, ..Default::default() };
    for (i, c) in "Vistazo: espacio sobre un archivo".encode_utf16().enumerate() {
        data.szTip[i] = c;
    }
    let _ = Shell_NotifyIconW(action, &data);
}

unsafe extern "system" fn procedure(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        TRAY if l.0 as u32 == WM_RBUTTONUP || l.0 as u32 == WM_LBUTTONUP => {
            if let Ok(menu) = CreatePopupMenu() {
                let _ = AppendMenuW(menu, MF_STRING, 1, if PAUSED.load(Relaxed) { w!("Reanudar") } else { w!("Pausar") });
                let _ = AppendMenuW(menu, MF_STRING, 2, w!("Salir"));
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = SetForegroundWindow(h);
                let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, h, None).0;
                let _ = DestroyMenu(menu);
                if choice == 1 {
                    let paused = !PAUSED.load(Relaxed);
                    PAUSED.store(paused, Relaxed);
                    if paused { set_hook(false); view::post(CLOSE, 0); } else { update(GetForegroundWindow()); }
                } else if choice == 2 {
                    PostQuitMessage(0);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = KillTimer(h, w.0);
            update(GetForegroundWindow());
            LRESULT(0)
        }
        _ => DefWindowProcW(h, message, w, l),
    }
}

// Alt+Tab reports its own switcher and not always the final window: read it now
// and again shortly after.
unsafe extern "system" fn foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    update(GetForegroundWindow());
    SetTimer(window(), 2, 200, None);
}
fn is_files(h: HWND) -> bool {
    matches!(class_of(h).as_str(), "CabinetWClass" | "Progman" | "WorkerW")
}
unsafe fn is_own(h: HWND) -> bool {
    let mut process = 0;
    GetWindowThreadProcessId(h, Some(&mut process));
    process == std::process::id()
}
unsafe fn covers_screen(h: HWND) -> bool {
    if h.is_invalid() || matches!(class_of(h).as_str(), "Shell_TrayWnd" | "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame" | "ForegroundStaging" | "Windows.UI.Core.CoreWindow" | "TaskSwitcherWnd") {
        return false;
    }
    let (mut r, mut m) = (RECT::default(), MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() });
    GetWindowRect(h, &mut r).is_ok() && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool()
        && r.left <= m.rcMonitor.left && r.top <= m.rcMonitor.top && r.right >= m.rcMonitor.right && r.bottom >= m.rcMonitor.bottom
}
unsafe fn update(active: HWND) {
    let (files, own) = (is_files(active), is_own(active));
    if !files && !own && covers_screen(active) {
        set_hook(false);
        view::post(CLOSE, 0);
        return;
    }
    // Windows can drop a hook silently; renew it whenever the active window changes.
    if LAST.swap(active.0 as isize, Relaxed) != active.0 as isize {
        set_hook(false);
    }
    set_hook(!PAUSED.load(Relaxed) && (files || own));
    if !files && !own && view::is_open() {
        view::post(CLOSE, 0);
    }
}
unsafe fn set_hook(on: bool) {
    let current = HOOK.load(Relaxed);
    if on && current == 0 {
        if let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key), GetModuleHandleW(None).unwrap_or_default(), 0) {
            HOOK.store(hook.0 as isize, Relaxed);
        }
    } else if !on && current != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(current as _));
        HOOK.store(0, Relaxed);
        SPACE.store(false, Relaxed);
    }
}
fn down(key: i32) -> bool {
    unsafe { GetAsyncKeyState(key) < 0 }
}
fn control() -> bool {
    down(0x11) && !down(0x10) && !down(0x12)
}
fn modifiers() -> bool {
    [0x10, 0x11, 0x12, 0x5B, 0x5C].into_iter().any(down)
}
unsafe extern "system" fn key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0 {
        let key = (*(l.0 as *const KBDLLHOOKSTRUCT)).vkCode;
        let pressed = w.0 as u32 == WM_KEYDOWN || w.0 as u32 == WM_SYSKEYDOWN;
        let open = view::is_open();
        if key == 0x20 {
            if !pressed {
                if SPACE.swap(false, Relaxed) {
                    return LRESULT(1);
                }
            } else if SPACE.load(Relaxed) {
                return LRESULT(1);
            } else if !modifiers() && (open || (focus_on_files() && ticks().wrapping_sub(TYPED.load(Relaxed)) > 900)) {
                SPACE.store(true, Relaxed);
                view::post(TOGGLE, 0);
                return LRESULT(1);
            }
        } else if pressed {
            match key {
                0x43 if open && control() && view::can_copy() => {
                    view::post(COPY, 0);
                    return LRESULT(1);
                }
                0x41 if open && control() && view::can_select() => {
                    view::post(SELECT, 0);
                    return LRESULT(1);
                }
                // Ctrl+PgUp and Ctrl+PgDn: sheets and sections.
                0x21 | 0x22 if open && control() && view::can_turn() => {
                    view::post(TURN, key as usize);
                    return LRESULT(1);
                }
                0x08 if open && view::can_back() => {
                    view::post(SMALLER, 0);
                    return LRESULT(1);
                }
                0x1B if open => {
                    view::post(ESCAPE, 0);
                    return LRESULT(1);
                }
                0x25..=0x28 if open && (view::is_inside() || view::grown() == 2) => {
                    view::post(STEP, key as usize);
                    return LRESULT(1);
                }
                0x21..=0x28 if open => view::post(FOLLOW, 0),
                0x30..=0x5A | 0x60..=0x6F | 0xBA.. => TYPED.store(ticks(), Relaxed),
                _ => {}
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}
// Only in the file list itself: not while renaming, searching or in the address bar.
unsafe fn focus_on_files() -> bool {
    let active = GetForegroundWindow();
    if !is_files(active) {
        return false;
    }
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    if GetGUIThreadInfo(GetWindowThreadProcessId(active, None), &mut info).is_err() {
        return false;
    }
    let name = class_of(info.hwndFocus);
    if name == "Edit" || name.to_ascii_lowercase().starts_with("richedit") || !info.hwndCaret.is_invalid() {
        return false;
    }
    if in_file_view(info.hwndFocus, active) {
        return true;
    }
    // After Alt+Tab the focus can rest on the frame instead of the list.
    if ticks().wrapping_sub(TYPED.load(Relaxed)) < 4000 {
        return false;
    }
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    in_file_view(WindowFromPoint(p), active)
}
unsafe fn in_file_view(mut h: HWND, top: HWND) -> bool {
    while !h.is_invalid() && h != top {
        if class_of(h) == "SHELLDLL_DefView" {
            return true;
        }
        h = GetParent(h).unwrap_or_default();
    }
    false
}
