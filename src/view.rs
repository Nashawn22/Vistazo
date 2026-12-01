// The preview window, drawn with Direct2D without the graphics card. It never takes
// the keyboard.
use crate::docview::DocView;
use crate::document::Document;
use crate::load::{self, Content};
use crate::media::Media;
use crate::pdf::PdfView;
use crate::shell;
use crate::simple::{Card, Folder, Picture, Zip};
use crate::tableview::TableView;
use crate::ui::*;
use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, Ordering::Relaxed};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const TOGGLE: u32 = 0x8001;
pub const ESCAPE: u32 = 0x8002;
pub const FOLLOW: u32 = 0x8003;
pub const CLOSE: u32 = 0x8004;
pub const COPY: u32 = 0x8005;
pub const STEP: u32 = 0x8006;
pub const SELECT: u32 = 0x8007;
pub const SMALLER: u32 = 0x8009;
pub const TURN: u32 = 0x800B;
const LOADED: u32 = 0x8020;
const DELIVERED: u32 = 0x8021;
const FOUND: u32 = 0x8022;
const DESTROY: u32 = 0x8023;
pub const BAR: usize = 1;
pub const SPEED: usize = 2;
pub const SIGN: usize = 3;
pub const HEADER: f32 = 40.0;

static HOST: AtomicIsize = AtomicIsize::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
static INSIDE: AtomicBool = AtomicBool::new(false);
static CAN_COPY: AtomicBool = AtomicBool::new(false);
static CAN_SELECT: AtomicBool = AtomicBool::new(false);
static CAN_BACK: AtomicBool = AtomicBool::new(false);
static CAN_TURN: AtomicBool = AtomicBool::new(false);
static GROWN: AtomicU8 = AtomicU8::new(0);
static VERSION: AtomicU64 = AtomicU64::new(0);
static LOOK: AtomicU64 = AtomicU64::new(0);

// ---- what the keyboard asks
pub fn is_open() -> bool {
    OPEN.load(Relaxed)
}
pub fn is_inside() -> bool {
    INSIDE.load(Relaxed)
}
pub fn can_copy() -> bool {
    CAN_COPY.load(Relaxed)
}
pub fn can_select() -> bool {
    CAN_SELECT.load(Relaxed)
}
// Backspace: the previous folder, or a smaller window.
pub fn can_back() -> bool {
    CAN_BACK.load(Relaxed)
}
pub fn can_turn() -> bool {
    CAN_TURN.load(Relaxed)
}
// 1 maximized, 2 a video in full screen.
pub fn grown() -> u8 {
    GROWN.load(Relaxed)
}
fn host_window() -> HWND {
    HWND(HOST.load(Relaxed) as _)
}
pub fn post(message: u32, value: usize) {
    unsafe {
        let _ = PostMessageW(host_window(), message, WPARAM(value), LPARAM(0));
    }
}
// Moves a value to the drawing thread.
fn send<T>(message: u32, value: T) {
    unsafe {
        let pointer = Box::into_raw(Box::new(value));
        if PostMessageW(host_window(), message, WPARAM(0), LPARAM(pointer as isize)).is_err() {
            drop(Box::from_raw(pointer));
        }
    }
}
pub fn worker(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        work();
        CoUninitialize();
    });
}
pub fn is_current(version: u64) -> bool {
    VERSION.load(Relaxed) == version
}
struct Delivered {
    version: u64,
    data: Box<dyn Any + Send>,
}
pub fn deliver<T: Any + Send>(version: u64, data: T) {
    send(DELIVERED, Delivered { version, data: Box::new(data) });
}
pub fn destroy(window: isize) {
    if window != 0 {
        post(DESTROY, window as usize);
    }
}
// Where a video is shown. Clicks pass to the preview itself.
pub fn child(parent: HWND) -> HWND {
    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("VistazoVideo"), w!(""), WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS, 0, 0, 640, 360, parent, None, None, None).unwrap_or_default() }
}

// Small windows above the video: its controls in full screen, the speed, "2×".
thread_local!(static OVERLAYS: RefCell<HashMap<usize, HWND>> = RefCell::new(HashMap::new()));
pub fn overlay(kind: usize, area: Option<RECT>) {
    unsafe {
        let known = OVERLAYS.with(|o| o.borrow().get(&kind).copied());
        let Some(area) = area else {
            if let Some(window) = known {
                let _ = ShowWindow(window, SW_HIDE);
            }
            return;
        };
        let window = known.unwrap_or_else(|| {
            let through = if kind == SIGN { WS_EX_TRANSPARENT | WS_EX_LAYERED } else { WINDOW_EX_STYLE(0) };
            let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | through, w!("VistazoOverlay"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap_or_default();
            if kind == SIGN {
                let _ = SetLayeredWindowAttributes(window, COLORREF(0), 215, LWA_ALPHA);
            }
            SetWindowLongPtrW(window, GWLP_USERDATA, kind as isize);
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, 4);
            OVERLAYS.with(|o| o.borrow_mut().insert(kind, window));
            window
        });
        let _ = SetWindowPos(window, HWND_TOPMOST, area.left, area.top, area.right - area.left, area.bottom - area.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(window, None, false);
    }
}
pub fn overlay_redraw(kind: usize) {
    if let Some(window) = OVERLAYS.with(|o| o.borrow().get(&kind).copied()) {
        unsafe {
            let _ = InvalidateRect(window, None, false);
        }
    }
}

struct Loaded {
    version: u64,
    path: PathBuf,
    content: Content,
    scroll: f32,
}
struct Found {
    version: u64,
    target: Option<(PathBuf, isize)>,
    follow: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum Button {
    Back,
    Menu,
    Copy,
    Maximize,
    Fullscreen,
    Close,
}
struct Surface {
    target: ID2D1HwndRenderTarget,
    brushes: Brushes,
}
struct Pending {
    path: PathBuf,
    body: Box<dyn Body>,
    scroll: f32,
    keep: bool,
}
struct View {
    window: HWND,
    direct2d: ID2D1Factory,
    env: Env,
    surfaces: HashMap<usize, Surface>,
    root: Option<PathBuf>, // what the preview was opened for
    path: PathBuf,
    folder: bool,
    trail: Vec<(PathBuf, f32)>,
    siblings: Vec<PathBuf>,
    body: Option<Box<dyn Body>>,
    pending: Option<Pending>,
    inside_load: bool,
    mode: Mode,
    normal: RECT,
    size: Size,
    bytes: String,
    hover: Option<Button>,
    pressed: Option<Button>,
    captured: bool,
    explorer: isize,
    work: RECT,
    monitor: RECT,
    button_down: bool,
    shown_detail: String,
}
thread_local!(static VIEW: RefCell<Option<View>> = const { RefCell::new(None) });
fn with<R>(f: impl FnOnce(&mut View) -> R) -> Option<R> {
    VIEW.with(|v| v.try_borrow_mut().ok().and_then(|mut v| v.as_mut().map(f)))
}

pub unsafe fn create() -> Result<()> {
    let module = GetModuleHandleW(None)?;
    for (name, procedure, style) in [(w!("VistazoHost"), host as WNDPROCFN, WNDCLASS_STYLES(0)), (w!("VistazoPopup"), preview as WNDPROCFN, CS_DBLCLKS), (w!("VistazoOverlay"), over as WNDPROCFN, CS_DBLCLKS), (w!("VistazoVideo"), video as WNDPROCFN, WNDCLASS_STYLES(0))] {
        let class = WNDCLASSW { style, lpfnWndProc: Some(procedure), hInstance: module.into(), hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: name, hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default() };
        RegisterClassW(&class);
    }
    let messages = CreateWindowExW(WS_EX_TOOLWINDOW, w!("VistazoHost"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, module, None)?;
    let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, w!("VistazoPopup"), w!("Vistazo"), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 400, 300, None, None, module, None)?;
    let direct2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
    let format = |family: PCWSTR, bold: bool, size: f32, align: DWRITE_TEXT_ALIGNMENT, wrap: bool| -> Result<IDWriteTextFormat> {
        let f = write.CreateTextFormat(family, None, if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL }, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("es"))?;
        f.SetTextAlignment(align)?;
        if !wrap {
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let sign = write.CreateEllipsisTrimmingSign(&f)?;
        f.SetTrimming(&trimming, &sign)?;
        Ok(f)
    };
    let (ui, left, center, right) = (w!("Segoe UI"), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING);
    let formats = Formats {
        title: format(ui, true, 14.0, left, false)?,
        small: format(ui, false, 12.0, right, false)?,
        center: format(ui, false, 12.5, center, false)?,
        body: format(ui, false, 13.0, left, false)?,
        bold: format(ui, true, 13.0, left, false)?,
        number: format(ui, false, 13.0, right, false)?,
        cell: format(ui, false, 12.5, center, true)?,
        glyph: format(w!("Segoe Fluent Icons"), false, 12.0, center, false)?,
        big_glyph: format(w!("Segoe Fluent Icons"), false, 15.0, center, false)?,
    };
    let env = Env { write, formats, window, scale: 1.0, dark: true, version: 0 };
    VIEW.set(Some(View {
        window, direct2d, env, surfaces: HashMap::new(), root: None, path: PathBuf::new(), folder: false, trail: vec![], siblings: vec![], body: None, pending: None, inside_load: false, mode: Mode::Normal, normal: RECT::default(), size: (0.0, 0.0), bytes: String::new(),
        hover: None, pressed: None, captured: false, explorer: 0, work: RECT::default(), monitor: RECT::default(), button_down: false, shown_detail: String::new(),
    }));
    HOST.store(messages.0 as isize, Relaxed);
    Ok(())
}
type WNDPROCFN = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

unsafe extern "system" fn host(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        TOGGLE => {
            with(|v| v.toggle());
        }
        ESCAPE => {
            with(|v| v.close());
        }
        FOLLOW => {
            with(|v| v.follow());
        }
        CLOSE => {
            with(|v| v.close());
        }
        COPY => {
            with(|v| v.copy());
        }
        SELECT => {
            with(|v| v.select_all());
        }
        SMALLER => {
            with(|v| v.backspace());
        }
        TURN => {
            with(|v| v.turn(if w.0 == 0x21 { -1 } else { 1 }));
        }
        STEP => {
            with(|v| v.step(w.0 as u32));
        }
        LOADED => {
            let loaded = Box::from_raw(l.0 as *mut Loaded);
            with(|v| v.loaded(*loaded));
        }
        DELIVERED => {
            let delivered = Box::from_raw(l.0 as *mut Delivered);
            with(|v| v.delivered(*delivered));
        }
        FOUND => {
            let found = Box::from_raw(l.0 as *mut Found);
            with(|v| v.found(*found));
        }
        DESTROY => {
            let _ = DestroyWindow(HWND(w.0 as _));
        }
        WM_COPYDATA => {
            let copy = &*(l.0 as *const COPYDATASTRUCT);
            if copy.dwData == 0x5649 && (4..=65000).contains(&copy.cbData) {
                let text = std::slice::from_raw_parts(copy.lpData as *const u16, copy.cbData as usize / 2);
                let path = PathBuf::from(String::from_utf16_lossy(text).trim_end_matches('\0'));
                with(|v| v.show(path));
            }
            return LRESULT(1);
        }
        WM_TIMER => {
            with(|v| v.tick());
        }
        WM_CLOSE => PostQuitMessage(0),
        _ => return DefWindowProcW(h, message, w, l),
    }
    LRESULT(0)
}
unsafe extern "system" fn video(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, message, w, l)
}
fn point(l: LPARAM) -> Point {
    (l.0 as i16 as f32, (l.0 >> 16) as i16 as f32)
}
fn event_of(message: u32, w: WPARAM) -> Option<Mouse> {
    let shift = w.0 & 4 != 0;
    Some(match message {
        WM_LBUTTONDOWN => Mouse::Down { shift, double: false },
        WM_LBUTTONDBLCLK => Mouse::Down { shift, double: true },
        WM_LBUTTONUP => Mouse::Up,
        WM_MOUSEMOVE => Mouse::Move,
        0x2A3 => Mouse::Leave,
        WM_MOUSEWHEEL => Mouse::Wheel { turn: (w.0 >> 16) as i16 as f32 / 120.0, sideways: shift },
        WM_MOUSEHWHEEL => Mouse::Wheel { turn: -((w.0 >> 16) as i16 as f32) / 120.0, sideways: true },
        _ => return None,
    })
}
unsafe fn track(h: HWND) {
    let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
    let _ = TrackMouseEvent(&mut track);
}
unsafe extern "system" fn preview(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(h, &mut paint);
            with(|v| v.draw());
            let _ = EndPaint(h, &paint);
        }
        WM_XBUTTONUP => {
            with(|v| v.level_up());
        }
        WM_CAPTURECHANGED => {
            with(|v| v.captured = false);
        }
        _ => match event_of(message, w) {
            Some(event) => {
                let mut p = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
                if matches!(event, Mouse::Wheel { .. }) {
                    let _ = ScreenToClient(h, &mut p);
                }
                if event == Mouse::Move {
                    track(h);
                }
                // Capture outside the borrow: it sends messages at once.
                match with(|v| v.mouse(event, (p.x as f32, p.y as f32))) {
                    Some(true) => {
                        SetCapture(h);
                        with(|v| v.captured = true);
                    }
                    _ if event == Mouse::Up => {
                        let _ = ReleaseCapture();
                    }
                    _ => {}
                }
            }
            None => return DefWindowProcW(h, message, w, l),
        },
    }
    LRESULT(0)
}
unsafe extern "system" fn over(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let kind = GetWindowLongPtrW(h, GWLP_USERDATA) as usize;
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(h, &mut paint);
            with(|v| v.draw_overlay(kind, h));
            let _ = EndPaint(h, &paint);
        }
        _ => match event_of(message, w).filter(|e| !matches!(e, Mouse::Wheel { .. })) {
            Some(event) => {
                if event == Mouse::Move {
                    track(h);
                }
                match with(|v| v.overlay_mouse(kind, event, point(l))) {
                    Some(true) => {
                        SetCapture(h);
                    }
                    _ if event == Mouse::Up => {
                        let _ = ReleaseCapture();
                    }
                    _ => {}
                }
            }
            None => return DefWindowProcW(h, message, w, l),
        },
    }
    LRESULT(0)
}
fn dark_theme() -> bool {
    let (mut value, mut size) = (0u32, 4u32);
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut value as *mut _ as _), Some(&mut size));
    }
    value == 0
}

impl View {
    // ---- what to show
    fn show(&mut self, path: PathBuf) {
        self.trail.clear();
        self.siblings.clear();
        self.root = Some(path.clone());
        self.inside_load = false;
        self.load(path, 0.0);
    }
    fn load(&mut self, path: PathBuf, scroll: f32) {
        self.pending = None;
        unsafe {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.work = info.rcWork;
            self.monitor = info.rcMonitor;
            self.env.scale = dx as f32 / 96.0;
        }
        let dark = dark_theme();
        if dark != self.env.dark {
            self.env.dark = dark;
            self.surfaces.clear();
            if let Some(body) = &mut self.body {
                body.lost();
            }
        }
        let version = VERSION.fetch_add(1, Relaxed) + 1;
        self.env.version = version;
        let (limit, scale) = (self.limit(), self.env.scale);
        worker(move || {
            // A damaged file must not take the program with it.
            let content = std::panic::catch_unwind(|| load::load(&path, limit, scale)).unwrap_or_else(|_| Content::Card { icon: load::icon(&path, (112.0 * scale) as i32).ok(), lines: load::facts(&path) });
            send(LOADED, Loaded { version, path, content, scroll });
        });
    }
    // Largest content, without the header.
    fn limit(&self) -> Size {
        let (w, h) = ((self.work.right - self.work.left) as f32 / self.env.scale, (self.work.bottom - self.work.top) as f32 / self.env.scale);
        ((w - 50.0).clamp(200.0, 1100.0), (h - 50.0 - HEADER).clamp(160.0, 800.0))
    }
    fn loaded(&mut self, loaded: Loaded) {
        if !is_current(loaded.version) || self.root.is_none() {
            return;
        }
        let path = loaded.path;
        let body: Box<dyn Body> = match loaded.content {
            Content::Picture(pixels) => Box::new(Picture::new(pixels)),
            Content::Text(text) => Box::new(DocView::new(Document::from_text(&text))),
            Content::Document(file) => Box::new(DocView::new(file)),
            Content::Table(book, sheet) => Box::new(TableView::new(book, sheet)),
            Content::Zip(contents) => Box::new(Zip::new(contents)),
            Content::Pdf(pdf, first) => Box::new(PdfView::new(pdf, first)),
            Content::Media { video, icon } => Box::new(Media::new(&path, video, icon, &self.env)),
            Content::Folder(entries, error) => Box::new(Folder::new(entries, error)),
            Content::Card { icon, lines } => Box::new(Card::new(icon, lines)),
        };
        let keep = self.inside_load && self.mode == Mode::Maximized;
        self.pending = Some(Pending { path, body, scroll: loaded.scroll, keep });
        unsafe {
            // A video is watched from here until its first picture is ready.
            SetTimer(host_window(), 1, 25, None);
        }
        self.try_present();
    }
    fn try_present(&mut self) {
        let Some(pending) = &self.pending else { return };
        match pending.body.ready() {
            None => return,
            Some(false) => {
                let path = pending.path.clone();
                let lines = load::facts(&path);
                self.pending.as_mut().unwrap().body = Box::new(Card::new(load::icon(&path, (112.0 * self.env.scale) as i32).ok(), lines));
            }
            Some(true) => {}
        }
        let Pending { path, mut body, scroll, keep } = self.pending.take().unwrap();
        // The old one leaves only now that the new one has something to show.
        if let Some(old) = self.body.take() {
            drop(old);
        }
        self.folder = path.is_dir();
        self.path = path;
        self.bytes = if self.path.is_dir() { String::new() } else { std::fs::metadata(&self.path).map(|m| load::size(m.len())).unwrap_or_default() };
        self.hover = None;
        self.captured = false;
        let wish = body.wish(self.limit(), &self.env);
        let px = |v: f32| (v * self.env.scale).round() as i32;
        let (w, h) = (px(wish.0), px(wish.1 + HEADER));
        let (x, y) = ((self.work.left + self.work.right - w) / 2, (self.work.top + self.work.bottom - h) / 2);
        self.normal = RECT { left: x, top: y, right: x + w, bottom: y + h };
        self.mode = if keep && body.can_maximize() && !body.can_fullscreen() { Mode::Maximized } else { Mode::Normal };
        body.mode(self.mode);
        self.body = Some(body);
        self.arrange();
        if let Some(body) = &mut self.body {
            body.set_scroll(scroll);
        }
        unsafe { self.reveal() };
        self.publish();
    }
    fn arrange(&mut self) {
        let area = match self.mode {
            Mode::Normal => self.normal,
            Mode::Maximized => self.work,
            Mode::Fullscreen => self.monitor,
        };
        self.size = ((area.right - area.left) as f32 / self.env.scale, (area.bottom - area.top) as f32 / self.env.scale);
        unsafe {
            let corners = if self.mode == Mode::Normal { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
            let _ = DwmSetWindowAttribute(self.window, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, 4);
            let _ = SetWindowPos(self.window, HWND_TOPMOST, area.left, area.top, area.right - area.left, area.bottom - area.top, SWP_NOACTIVATE | SWP_NOCOPYBITS);
        }
        let size = self.content();
        if let Some(body) = &mut self.body {
            body.resize(size, &self.env);
        }
    }
    fn top(&self) -> f32 {
        if self.mode == Mode::Fullscreen { 0.0 } else { HEADER }
    }
    fn content(&self) -> Size {
        (self.size.0, self.size.1 - self.top())
    }
    unsafe fn reveal(&mut self) {
        // Drawn before it can be seen: no empty frame.
        let first = !OPEN.load(Relaxed);
        let window = self.window;
        let cloak = |on: bool| {
            let value = BOOL::from(on);
            let _ = DwmSetWindowAttribute(window, DWMWA_CLOAK, &value as *const _ as _, 4);
        };
        if first {
            cloak(true);
        }
        let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
        self.draw();
        if let Some(body) = &mut self.body {
            body.shown();
        }
        if first {
            let _ = DwmFlush();
            cloak(false);
            self.new_click(); // forget earlier clicks
        }
        OPEN.store(true, Relaxed);
    }
    fn close(&mut self) {
        VERSION.fetch_add(1, Relaxed);
        LOOK.fetch_add(1, Relaxed);
        self.root = None;
        self.trail.clear();
        self.siblings.clear();
        unsafe {
            let _ = KillTimer(host_window(), 1);
            let _ = ShowWindow(self.window, SW_HIDE);
        }
        self.body = None;
        self.pending = None;
        self.mode = Mode::Normal;
        OPEN.store(false, Relaxed);
        self.publish();
        // Nothing is kept while closed.
        self.surfaces.clear();
    }
    // For the keyboard.
    fn publish(&self) {
        let body = self.body.as_deref();
        CAN_COPY.store(body.is_some_and(|b| b.can_copy()), Relaxed);
        CAN_SELECT.store(body.is_some_and(|b| b.can_select()), Relaxed);
        INSIDE.store(!self.trail.is_empty() && body.is_some() && !self.path.is_dir(), Relaxed);
        let folder = body.is_some() && self.folder;
        CAN_BACK.store(self.mode != Mode::Normal || !self.trail.is_empty() || folder, Relaxed);
        CAN_TURN.store(body.is_some_and(|b| b.can_select()), Relaxed);
        GROWN.store(match self.mode { Mode::Normal => 0, Mode::Maximized => 1, Mode::Fullscreen => 2 }, Relaxed);
    }
    fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode || self.body.is_none() {
            return;
        }
        self.mode = mode;
        self.hover = None;
        if let Some(body) = &mut self.body {
            body.mode(mode);
        }
        self.arrange();
        self.draw();
        self.publish();
    }
    // One level back among folders; an enlarged file gets small again first.
    fn backspace(&mut self) {
        let folder = self.folder;
        if self.mode != Mode::Normal && !(folder && (!self.trail.is_empty() || self.above().is_some())) {
            self.set_mode(Mode::Normal);
        } else {
            self.level_up();
        }
    }
    // Back to where one came from; from the first folder, up to the one that holds it.
    fn level_up(&mut self) {
        if self.back() {
            return;
        }
        if let Some(parent) = self.above() {
            self.siblings.clear();
            self.root = Some(parent.clone());
            self.inside_load = true;
            self.load(parent, 0.0);
        }
    }
    fn above(&self) -> Option<PathBuf> {
        if self.folder { self.path.parent().map(PathBuf::from) } else { None }
    }
    fn turn(&mut self, direction: i32) {
        if let Some(body) = &mut self.body {
            body.turn(direction);
        }
        self.redraw();
    }
    fn toggle_menu(&mut self) {
        let limit = self.limit();
        let Some(body) = &mut self.body else { return };
        let Some(open) = body.menu() else { return };
        body.set_menu(!open);
        // The window grows to make room for the list, as far as it can.
        let width = body.wish(limit, &self.env).0;
        let w = (width * self.env.scale).round() as i32;
        let x = ((self.normal.left + self.normal.right - w) / 2).clamp(self.work.left, (self.work.right - w).max(self.work.left));
        self.normal.left = x;
        self.normal.right = x + w;
        self.arrange();
        self.draw();
    }
    fn copy(&self) {
        if let Some(text) = self.body.as_ref().and_then(|b| b.copy()).filter(|t| !t.is_empty()) {
            to_clipboard(&text);
        }
    }
    fn select_all(&mut self) {
        if let Some(body) = &mut self.body {
            body.select_all();
        }
        self.publish();
        self.redraw();
    }
    fn delivered(&mut self, delivered: Delivered) {
        if !is_current(delivered.version) {
            return;
        }
        if let Some(pending) = &mut self.pending {
            pending.body.receive(delivered.data, &self.env);
            return self.try_present();
        }
        if let Some(body) = &mut self.body {
            if body.receive(delivered.data, &self.env) {
                self.redraw();
            }
        }
    }

    // ---- keyboard
    fn toggle(&mut self) {
        if self.root.is_some() {
            if self.mode == Mode::Fullscreen {
                if let Some(body) = &mut self.body {
                    body.toggle_play();
                }
                return self.redraw();
            }
            let over = self.pointer_over();
            let cursor = self.cursor();
            if let Some(target) = self.body.as_ref().filter(|_| over).and_then(|b| b.target(cursor)) {
                return self.open_inside(target);
            }
            if !self.trail.is_empty() && (over || is_inside() || self.mode != Mode::Normal) {
                self.back();
                return;
            }
            if over || self.mode != Mode::Normal {
                return self.close();
            }
        }
        self.look(false);
    }
    fn follow(&mut self) {
        if self.root.is_some() && self.trail.is_empty() {
            self.look(true);
        }
    }
    fn look(&mut self, follow: bool) {
        let (version, explorer) = (LOOK.fetch_add(1, Relaxed) + 1, self.explorer);
        worker(move || {
            let target = if follow {
                std::thread::sleep(std::time::Duration::from_millis(60)); // Explorer moves its selection first
                shell::selected(HWND(explorer as _)).map(|p| (p, explorer))
            } else {
                shell::under_pointer_or_selected()
            };
            send(FOUND, Found { version, target, follow });
        });
    }
    fn found(&mut self, found: Found) {
        if found.version != LOOK.load(Relaxed) {
            return;
        }
        match found.target {
            Some((path, explorer)) if self.root.as_ref() != Some(&path) => {
                self.explorer = explorer;
                self.show(path);
            }
            _ if !found.follow => self.close(),
            _ => {}
        }
    }
    fn open_inside(&mut self, target: PathBuf) {
        if let Some(files) = self.body.as_ref().and_then(|b| b.files()) {
            self.siblings = files;
        }
        let scroll = self.body.as_ref().map_or(0.0, |b| b.scroll());
        self.trail.push((self.path.clone(), scroll));
        self.inside_load = true;
        self.load(target, 0.0);
    }
    fn back(&mut self) -> bool {
        match self.trail.pop() {
            Some((path, scroll)) => {
                self.inside_load = true;
                self.load(path, scroll);
                true
            }
            None => false,
        }
    }
    fn step(&mut self, key: u32) {
        if self.mode == Mode::Fullscreen {
            if let Some(body) = &mut self.body {
                match key {
                    0x25 => body.skip(-5.0),
                    0x27 => body.skip(5.0),
                    _ => {}
                }
            }
            return;
        }
        if !is_inside() {
            return;
        }
        let direction = if matches!(key, 0x25 | 0x26) { -1 } else { 1 };
        if let Some(at) = self.siblings.iter().position(|p| *p == self.path) {
            if let Some(next) = at.checked_add_signed(direction).and_then(|i| self.siblings.get(i)).cloned() {
                self.inside_load = true;
                self.load(next, 0.0);
            }
        }
    }

    // ---- mouse
    fn local(&self, p: Point) -> Point {
        (p.0 / self.env.scale, p.1 / self.env.scale)
    }
    // Pointer in the content.
    fn cursor(&self) -> Point {
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(self.window, &mut p);
            let (x, y) = self.local((p.x as f32, p.y as f32));
            (x, y - self.top())
        }
    }
    fn pointer_over(&self) -> bool {
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let mut process = 0;
            GetWindowThreadProcessId(WindowFromPoint(p), Some(&mut process));
            process == std::process::id()
        }
    }
    fn buttons(&self) -> Vec<(Button, &'static str, D2D_RECT_F)> {
        let mut list = vec![];
        let Some(body) = &self.body else { return list };
        let mut x = self.size.0 - 40.0;
        let mut add = |button, glyph| {
            list.push((button, glyph, rect(x, 5.0, 34.0, 30.0)));
            x -= 34.0;
        };
        add(Button::Close, "\u{E8BB}");
        if body.can_fullscreen() {
            add(Button::Fullscreen, "\u{E740}");
        }
        if body.can_maximize() {
            add(Button::Maximize, if self.mode == Mode::Maximized { "\u{E923}" } else { "\u{E922}" });
        }
        if body.can_copy() {
            add(Button::Copy, "\u{E8C8}");
        }
        let mut left = 6.0;
        if !self.trail.is_empty() || self.above().is_some() {
            list.push((Button::Back, "\u{E72B}", rect(left, 5.0, 34.0, 30.0)));
            left += 36.0;
        }
        if body.menu().is_some() {
            list.push((Button::Menu, "\u{E700}", rect(left, 5.0, 34.0, 30.0)));
        }
        list
    }
    // True to capture the mouse.
    fn mouse(&mut self, event: Mouse, p: Point) -> bool {
        let p = self.local(p);
        let header = self.mode != Mode::Fullscreen && p.1 < HEADER && !self.captured;
        let button = if header && event != Mouse::Leave { self.buttons().iter().find(|b| inside(&b.2, p)).map(|b| b.0) } else { None };
        if button != self.hover {
            self.hover = button;
            self.redraw();
        }
        match event {
            Mouse::Down { .. } if header => {
                self.pressed = button;
                return false;
            }
            Mouse::Up if header => {
                if button.is_some() && button == self.pressed.take() {
                    match button.unwrap() {
                        Button::Close => self.close(),
                        Button::Back => {
                            self.level_up();
                        }
                        Button::Menu => self.toggle_menu(),
                        Button::Copy => self.copy(),
                        Button::Maximize => self.set_mode(if self.mode == Mode::Maximized { Mode::Normal } else { Mode::Maximized }),
                        Button::Fullscreen => self.set_mode(Mode::Fullscreen),
                    }
                }
                return false;
            }
            Mouse::Up => self.pressed = None,
            _ => {}
        }
        let top = self.top();
        let Some(body) = &mut self.body else { return false };
        let inner = if header && event == Mouse::Move { Mouse::Leave } else { event };
        let action = body.mouse(inner, (p.0, p.1 - top), &self.env);
        self.act(action)
    }
    fn overlay_mouse(&mut self, kind: usize, event: Mouse, p: Point) -> bool {
        let p = self.local(p);
        let Some(body) = &mut self.body else { return false };
        let action = body.overlay_mouse(kind, event, p, &self.env);
        overlay_redraw(kind);
        self.act(action)
    }
    fn act(&mut self, action: Do) -> bool {
        match action {
            Do::Nothing => return false,
            Do::Redraw => {}
            Do::Capture => {
                self.publish();
                self.redraw();
                return true;
            }
            Do::Open(path) => {
                self.open_inside(path);
                return false;
            }
            Do::Mode(mode) => self.set_mode(mode),
        }
        self.publish();
        self.redraw();
        false
    }
    fn new_click(&mut self) -> bool {
        let (mut down, mut since) = (false, false);
        for button in [1, 2, 4] {
            let state = unsafe { GetAsyncKeyState(button) };
            down |= state < 0;
            since |= state & 1 != 0;
        }
        let fresh = !self.button_down && (down || since);
        self.button_down = down;
        fresh
    }
    // While something is open: clicks elsewhere, and whatever moves by itself.
    fn tick(&mut self) {
        if self.pending.is_some() {
            self.try_present();
        }
        if !is_open() {
            return;
        }
        if self.new_click() && !self.pointer_over() {
            return self.close();
        }
        let Some(body) = &mut self.body else { return };
        if body.tick(&self.env) {
            self.redraw();
        }
        if self.body.as_ref().is_some_and(|b| b.detail() != self.shown_detail) {
            self.redraw();
        }
    }

    // ---- drawing
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(self.window, None, false);
        }
    }
    unsafe fn surface(&mut self, kind: usize, window: HWND, pixels: D2D_SIZE_U) -> Result<()> {
        if !self.surfaces.contains_key(&kind) {
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE };
            let properties = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: format, ..Default::default() };
            let target = self.direct2d.CreateHwndRenderTarget(&properties, &D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: window, pixelSize: pixels, presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY })?;
            let brushes = Brushes::new(&target, self.env.dark || kind == SIGN)?;
            self.surfaces.insert(kind, Surface { target, brushes });
        }
        let target = &self.surfaces[&kind].target;
        if target.GetPixelSize() != pixels {
            target.Resize(&pixels)?;
        }
        let dpi = 96.0 * self.env.scale;
        target.SetDpi(dpi, dpi);
        Ok(())
    }
    fn draw(&mut self) {
        unsafe {
            if self.body.is_some() && self.paint().is_err() {
                // The drawing target went away: start again on the next paint.
                self.surfaces.clear();
                if let Some(body) = &mut self.body {
                    body.lost();
                }
                self.redraw();
            }
        }
    }
    unsafe fn paint(&mut self) -> Result<()> {
        let pixels = D2D_SIZE_U { width: ((self.size.0 * self.env.scale).round() as u32).max(1), height: ((self.size.1 * self.env.scale).round() as u32).max(1) };
        self.surface(0, self.window, pixels)?;
        let buttons = self.buttons();
        let (top, content) = (self.top(), self.content());
        let body_detail = self.body.as_ref().map(|b| b.detail()).unwrap_or_default();
        let detail = [body_detail.as_str(), &self.bytes].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        self.shown_detail = body_detail;
        let Surface { target, brushes } = &self.surfaces[&0];
        target.BeginDraw();
        let back = if self.mode == Mode::Fullscreen { 0 } else if self.env.dark { 0x24 } else { 0xF7 };
        target.Clear(Some(&color(back, back, back, 1.0)));
        let w = self.size.0;
        if top > 0.0 {
            let c = Ctx { target, brushes, env: &self.env, size: (w, HEADER) };
            let (mut edge, mut left) = (w, 14f32);
            for (button, glyph, area) in &buttons {
                if self.hover == Some(*button) {
                    c.round(*area, 4.0, &brushes.hover);
                }
                c.text(glyph, &self.env.formats.glyph, *area, &brushes.text);
                if matches!(button, Button::Back | Button::Menu) {
                    left = left.max(area.right + 6.0);
                } else {
                    edge = edge.min(area.left);
                }
            }
            let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.to_string_lossy().into_owned());
            let space = (detail.chars().count() as f32 * 6.6 + 12.0).min(w * 0.45);
            c.text(&name, &self.env.formats.title, rect(left, 0.0, (edge - left - space - 14.0).max(20.0), HEADER), &brushes.text);
            c.text(&detail, &self.env.formats.small, rect(edge - 10.0 - space, 0.0, space, HEADER), &brushes.faint);
        }
        let shift = windows::Foundation::Numerics::Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: top };
        target.SetTransform(&shift);
        let c = Ctx { target, brushes, env: &self.env, size: content };
        let body = self.body.as_mut().unwrap();
        let result = c.clip(rect(0.0, 0.0, content.0, content.1), || body.draw(&c));
        target.SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
        target.EndDraw(None, None)?;
        result
    }
    fn draw_overlay(&mut self, kind: usize, window: HWND) {
        unsafe {
            if self.body.is_none() {
                return;
            }
            let mut area = RECT::default();
            let _ = GetClientRect(window, &mut area);
            if area.right <= 0 || self.surface(kind, window, D2D_SIZE_U { width: area.right as u32, height: area.bottom as u32 }).is_err() {
                self.surfaces.remove(&kind);
                return;
            }
            let Surface { target, brushes } = &self.surfaces[&kind];
            target.BeginDraw();
            let shade = if self.env.dark || kind == SIGN { 0x2C } else { 0xFB };
            target.Clear(Some(&color(shade, shade, shade, 1.0)));
            let c = Ctx { target, brushes, env: &self.env, size: (area.right as f32 / self.env.scale, area.bottom as f32 / self.env.scale) };
            let _ = self.body.as_mut().unwrap().overlay_draw(kind, &c);
            if target.EndDraw(None, None).is_err() {
                self.surfaces.remove(&kind);
            }
        }
    }
}
