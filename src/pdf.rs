// PDF pages through PDFium (Chrome's engine), loaded with the first PDF. PDFium is
// not thread-safe: every call goes through one lock.
use crate::load::Pixels;
use crate::ui::*;
use crate::view;
use crate::wide;
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_int, c_ulong, c_void};
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use windows::core::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type Handle = *mut c_void;
#[repr(C)]
struct Access {
    length: c_ulong,
    read: unsafe extern "C" fn(*mut c_void, c_ulong, *mut u8, c_ulong) -> c_int,
    parameter: *mut c_void,
}
#[repr(C)]
#[derive(Default)]
struct PageSize {
    width: f32,
    height: f32,
}
macro_rules! api {
    ($($name:ident: $symbol:literal fn($($t:ty),*) $(-> $r:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)* }
        unsafe fn find() -> Option<Api> {
            let file = std::env::current_exe().ok()?.with_file_name("pdfium.dll");
            let name = wide(&file.to_string_lossy());
            let library = LoadLibraryW(PCWSTR(name.as_ptr())).ok()?;
            Some(Api { $($name: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($t),*) $(-> $r)?>(GetProcAddress(library, PCSTR(concat!($symbol, "\0").as_ptr()))?),)* })
        }
    };
}
api! {
    init: "FPDF_InitLibrary" fn();
    load: "FPDF_LoadCustomDocument" fn(*mut Access, *const u8) -> Handle;
    close: "FPDF_CloseDocument" fn(Handle);
    pages: "FPDF_GetPageCount" fn(Handle) -> c_int;
    size: "FPDF_GetPageSizeByIndexF" fn(Handle, c_int, *mut PageSize) -> c_int;
    page: "FPDF_LoadPage" fn(Handle, c_int) -> Handle;
    close_page: "FPDF_ClosePage" fn(Handle);
    bitmap: "FPDFBitmap_CreateEx" fn(c_int, c_int, c_int, *mut u8, c_int) -> Handle;
    fill: "FPDFBitmap_FillRect" fn(Handle, c_int, c_int, c_int, c_int, c_ulong);
    render: "FPDF_RenderPageBitmap" fn(Handle, Handle, c_int, c_int, c_int, c_int, c_int, c_int);
    destroy: "FPDFBitmap_Destroy" fn(Handle);
    text: "FPDFText_LoadPage" fn(Handle) -> Handle;
    close_text: "FPDFText_ClosePage" fn(Handle);
    count: "FPDFText_CountChars" fn(Handle) -> c_int;
    unicode: "FPDFText_GetUnicode" fn(Handle, c_int) -> u32;
    char_at: "FPDFText_GetCharIndexAtPos" fn(Handle, f64, f64, f64, f64) -> c_int;
    rects: "FPDFText_CountRects" fn(Handle, c_int, c_int) -> c_int;
    rect: "FPDFText_GetRect" fn(Handle, c_int, *mut f64, *mut f64, *mut f64, *mut f64) -> c_int;
    get_text: "FPDFText_GetText" fn(Handle, c_int, c_int, *mut u16) -> c_int;
    to_page: "FPDF_DeviceToPage" fn(Handle, c_int, c_int, c_int, c_int, c_int, c_int, c_int, *mut f64, *mut f64) -> c_int;
    to_device: "FPDF_PageToDevice" fn(Handle, c_int, c_int, c_int, c_int, c_int, f64, f64, *mut c_int, *mut c_int) -> c_int;
}
static GATE: Mutex<()> = Mutex::new(());
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let api = find()?;
        (api.init)();
        Some(api)
    })
    .as_ref()
}
fn gate() -> MutexGuard<'static, ()> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "C" fn read(parameter: *mut c_void, position: c_ulong, buffer: *mut u8, size: c_ulong) -> c_int {
    let file = &*(parameter as *const File);
    let target = std::slice::from_raw_parts_mut(buffer, size as usize);
    let mut done = 0;
    while done < target.len() {
        match file.seek_read(&mut target[done..], position as u64 + done as u64) {
            Ok(n) if n > 0 => done += n,
            _ => return 0,
        }
    }
    1
}
pub struct Pdf {
    api: &'static Api,
    document: Handle,
    file: *mut File,
    access: *mut Access,
    texts: Mutex<HashMap<usize, (Handle, Handle)>>,
    pub count: usize,
    pub ratios: Vec<f64>,
}
unsafe impl Send for Pdf {}
unsafe impl Sync for Pdf {}
const GRID: c_int = 20000;
impl Pdf {
    pub fn open(path: &Path) -> Option<Arc<Pdf>> {
        let api = api()?;
        let file = File::open(path).ok()?;
        let length = file.metadata().ok()?.len();
        if length == 0 || length > u32::MAX as u64 {
            return None;
        }
        unsafe {
            let _gate = gate();
            let file = Box::into_raw(Box::new(file));
            let access = Box::into_raw(Box::new(Access { length: length as c_ulong, read, parameter: file as _ }));
            let document = (api.load)(access, std::ptr::null());
            let count = if document.is_null() { 0 } else { (api.pages)(document) };
            if count < 1 {
                if !document.is_null() {
                    (api.close)(document);
                }
                drop(Box::from_raw(access));
                drop(Box::from_raw(file));
                return None;
            }
            let mut pdf = Pdf { api, document, file, access, texts: Mutex::new(HashMap::new()), count: count as usize, ratios: vec![] };
            let first = pdf.ratio_of(0).unwrap_or(1.414);
            pdf.ratios = (0..pdf.count).map(|i| if i < 200 { pdf.ratio_of(i).unwrap_or(first) } else { first }).collect();
            Some(Arc::new(pdf))
        }
    }
    unsafe fn ratio_of(&self, index: usize) -> Option<f64> {
        let mut size = PageSize::default();
        ((self.api.size)(self.document, index as c_int, &mut size) != 0 && size.width > 0.0).then(|| (size.height as f64 / size.width as f64).clamp(0.05, 20.0))
    }
    pub fn render(&self, index: usize, width: u32, wanted: impl Fn() -> bool) -> Option<Pixels> {
        let _gate = gate();
        if !wanted() {
            return None;
        }
        unsafe {
            let ratio = self.ratio_of(index).unwrap_or(self.ratios[0]);
            let height = ((width as f64 * ratio).round() as u32).clamp(1, 12000);
            let mut data = vec![0u8; (width * height * 4) as usize];
            let bitmap = (self.api.bitmap)(width as c_int, height as c_int, 4, data.as_mut_ptr(), width as c_int * 4);
            if bitmap.is_null() {
                return None;
            }
            (self.api.fill)(bitmap, 0, 0, width as c_int, height as c_int, 0xFFFFFFFF);
            let page = (self.api.page)(self.document, index as c_int);
            if !page.is_null() {
                // Annotations and text tuned for flat screens.
                (self.api.render)(bitmap, page, 0, 0, width as c_int, height as c_int, 0, 3);
                (self.api.close_page)(page);
            }
            (self.api.destroy)(bitmap);
            Some(Pixels { width, height, data })
        }
    }
    unsafe fn text_page(&self, index: usize) -> (Handle, Handle) {
        let mut texts = self.texts.lock().unwrap();
        if texts.len() > 24 && !texts.contains_key(&index) {
            for (_, (page, text)) in texts.drain() {
                (self.api.close_text)(text);
                (self.api.close_page)(page);
            }
        }
        *texts.entry(index).or_insert_with(|| {
            let page = (self.api.page)(self.document, index as c_int);
            (page, if page.is_null() { page } else { (self.api.text)(page) })
        })
    }
    // Character under (or, when dragging, nearest to) a point given as fractions.
    fn char_at(&self, page: usize, x: f64, y: f64, nearest: bool) -> Option<i32> {
        let _gate = gate();
        unsafe {
            let (handle, text) = self.text_page(page);
            if text.is_null() {
                return None;
            }
            let (mut px, mut py) = (0.0, 0.0);
            (self.api.to_page)(handle, 0, 0, GRID, GRID, 0, (x * GRID as f64) as c_int, (y * GRID as f64) as c_int, &mut px, &mut py);
            let reach: &[(f64, f64)] = if nearest { &[(4.0, 4.0), (40.0, 8.0), (300.0, 12.0), (2000.0, 30.0)] } else { &[(4.0, 4.0)] };
            reach.iter().map(|(tx, ty)| (self.api.char_at)(text, px, py, *tx, *ty)).find(|i| *i >= 0)
        }
    }
    fn chars(&self, page: usize) -> i32 {
        let _gate = gate();
        unsafe {
            let (_, text) = self.text_page(page);
            if text.is_null() { 0 } else { (self.api.count)(text).max(0) }
        }
    }
    fn boxes(&self, page: usize, start: i32, count: i32) -> Vec<(f32, f32, f32, f32)> {
        let _gate = gate();
        unsafe {
            let (handle, text) = self.text_page(page);
            if text.is_null() || count <= 0 {
                return vec![];
            }
            let n = (self.api.rects)(text, start, count).min(4000);
            (0..n).filter_map(|i| {
                let (mut l, mut t, mut r, mut b) = (0.0, 0.0, 0.0, 0.0);
                if (self.api.rect)(text, i, &mut l, &mut t, &mut r, &mut b) == 0 {
                    return None;
                }
                let (mut x1, mut y1, mut x2, mut y2) = (0, 0, 0, 0);
                (self.api.to_device)(handle, 0, 0, GRID, GRID, 0, l, t, &mut x1, &mut y1);
                (self.api.to_device)(handle, 0, 0, GRID, GRID, 0, r, b, &mut x2, &mut y2);
                let f = |v: c_int| v as f32 / GRID as f32;
                Some((f(x1.min(x2)), f(y1.min(y2)), f(x1.max(x2)), f(y1.max(y2))))
            }).collect()
        }
    }
    fn text(&self, page: usize, start: i32, count: i32) -> String {
        let _gate = gate();
        unsafe {
            let (_, text) = self.text_page(page);
            if text.is_null() || count <= 0 {
                return String::new();
            }
            let mut buffer = vec![0u16; count as usize + 1];
            let written = (self.api.get_text)(text, start, count, buffer.as_mut_ptr());
            String::from_utf16_lossy(&buffer[..(written - 1).clamp(0, count) as usize]).replace(['\u{FFFE}', '\0'], "")
        }
    }
    fn word(&self, page: usize, at: i32) -> (i32, i32) {
        let _gate = gate();
        unsafe {
            let (_, text) = self.text_page(page);
            if text.is_null() {
                return (at, at);
            }
            let total = (self.api.count)(text);
            let letter = |i: i32| i >= 0 && i < total && char::from_u32((self.api.unicode)(text, i)).is_some_and(|c| c.is_alphanumeric() || "_'-".contains(c));
            if !letter(at) {
                return (at, at);
            }
            let (mut first, mut last) = (at, at);
            while first > at - 100 && letter(first - 1) {
                first -= 1;
            }
            while last < at + 100 && letter(last + 1) {
                last += 1;
            }
            (first, last)
        }
    }
}
impl Drop for Pdf {
    fn drop(&mut self) {
        // A page may be drawing: never make the window wait for it.
        let api = self.api;
        let texts: Vec<(usize, usize)> = self.texts.lock().unwrap().drain().map(|(_, (p, t))| (p as usize, t as usize)).collect();
        let (document, file, access) = (self.document as usize, self.file as usize, self.access as usize);
        std::thread::spawn(move || unsafe {
            let _gate = gate();
            for (page, text) in texts {
                (api.close_text)(text as Handle);
                (api.close_page)(page as Handle);
            }
            (api.close)(document as Handle);
            drop(Box::from_raw(access as *mut Access));
            drop(Box::from_raw(file as *mut File));
        });
    }
}

const GAP: f32 = 10.0;
pub struct PdfView {
    pdf: Arc<Pdf>,
    pages: HashMap<usize, Art>,
    asked: HashSet<usize>,
    heights: Vec<f32>,
    page_width: f32,
    pixel_width: u32,
    first: Option<Pixels>,
    center: Arc<AtomicI64>, // the page being read: others are not worth drawing
    size: Size,
    scroll: Scroller,
    anchor: Option<(usize, i32)>,
    end: Option<(usize, i32)>,
    marks: HashMap<usize, Vec<(f32, f32, f32, f32)>>,
    dragging: bool,
    last: Point,
}
struct Drawn(usize, u32, Option<Pixels>);
// Wide enough to read; taller pages scroll. Whole screen pixels: any resampling of
// the page would blur its text.
pub fn page_width(limit: Size, ratio: f64, scale: f32) -> f32 {
    let snap = |v: f32| (v * scale).floor() / scale;
    let width = snap(limit.0.min(860f32.max(1080f32.min(limit.1 / ratio as f32))));
    snap(width - 28.0)
}
impl PdfView {
    pub fn new(pdf: Arc<Pdf>, first: Option<Pixels>) -> PdfView {
        PdfView { pdf, pages: HashMap::new(), asked: HashSet::new(), heights: vec![], page_width: 0.0, pixel_width: 0, first, center: Arc::new(AtomicI64::new(0)), size: (0.0, 0.0), scroll: Scroller::default(), anchor: None, end: None, marks: HashMap::new(), dragging: false, last: (0.0, 0.0) }
    }
    fn left(&self) -> f32 {
        ((self.size.0 - self.page_width) / 2.0).max(0.0)
    }
    fn set_width(&mut self, width: f32, scale: f32) {
        let pixels = (width * scale).round() as u32;
        if pixels == self.pixel_width {
            return;
        }
        self.page_width = width;
        self.pixel_width = pixels;
        self.heights = self.pdf.ratios.iter().map(|r| ((pixels as f64 * r).round() as f32 / scale).max(1.0)).collect();
        self.pages.clear();
        self.asked.clear();
        if let Some(first) = self.first.take().filter(|f| f.width == pixels) {
            self.heights[0] = first.height as f32 / scale;
            self.pages.insert(0, Art::new(first));
            self.asked.insert(0);
        }
        self.scroll.total = self.heights.iter().sum::<f32>() + GAP * self.heights.len() as f32 + 4.0;
    }
    fn visible(&self, extra: f32) -> Vec<(usize, f32)> {
        let (mut result, mut y) = (vec![], 0.0);
        for (i, h) in self.heights.iter().enumerate() {
            if y > self.scroll.at + self.size.1 + extra {
                break;
            }
            if y + h >= self.scroll.at - extra {
                result.push((i, y));
            }
            y += h + GAP;
        }
        result
    }
    fn locate(&self, p: Point, nearest: bool) -> Option<(usize, i32)> {
        let y = p.1 + self.scroll.at;
        let outside = |top: f32, h: f32| if y < top { top - y } else if y > top + h { y - top - h } else { 0.0 };
        let (page, top) = self.visible(0.0).into_iter().min_by(|a, b| outside(a.1, self.heights[a.0]).total_cmp(&outside(b.1, self.heights[b.0])))?;
        let fx = ((p.0 - self.left()) / self.page_width).clamp(0.0, 1.0) as f64;
        let fy = ((y - top) / self.heights[page]).clamp(0.0, 1.0) as f64;
        self.pdf.char_at(page, fx, fy, nearest).map(|c| (page, c))
    }
    fn range(&self) -> Option<((usize, i32), (usize, i32))> {
        let (a, b) = (self.anchor?, self.end?);
        Some(if a <= b { (a, b) } else { (b, a) })
    }
    fn part(&self, page: usize) -> Option<(i32, i32)> {
        let (first, last) = self.range()?;
        if page < first.0 || page > last.0 {
            return None;
        }
        let start = if page == first.0 { first.1 } else { 0 };
        let stop = if page == last.0 { last.1 } else { self.pdf.chars(page) - 1 };
        (stop >= start).then_some((start, stop - start + 1))
    }
    fn select(&mut self, anchor: Option<(usize, i32)>, end: Option<(usize, i32)>) {
        self.anchor = anchor;
        self.end = end;
        self.marks.clear();
    }
}
impl Body for PdfView {
    fn wish(&mut self, limit: Size, env: &Env) -> Size {
        let ratio = self.pdf.ratios[0];
        let width = page_width(limit, ratio, env.scale);
        self.set_width(width, env.scale);
        (width + 28.0, (width * ratio as f32 + 16.0).min(limit.1))
    }
    fn resize(&mut self, size: Size, env: &Env) {
        let part = self.scroll.at / self.scroll.total.max(1.0);
        self.size = size;
        // Maximized: a comfortable width, not the whole screen.
        let before = self.pixel_width;
        self.set_width(((size.0 - 28.0).min(1080.0) * env.scale).floor() / env.scale, env.scale);
        self.scroll.view = size.1;
        if before != self.pixel_width {
            self.scroll.at = part * self.scroll.total;
        }
        self.scroll.clamp();
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        let left = c.snap(self.left());
        let near = self.visible(self.size.1 * 0.8);
        if let Some((middle, _)) = self.visible(0.0).first() {
            self.center.store(*middle as i64, Relaxed);
        }
        for (i, top) in &near {
            let y = c.snap(top - self.scroll.at);
            let area = rect(left, y, self.page_width, self.heights[*i]);
            if let Some(art) = self.pages.get_mut(i) {
                c.picture(art, area)?;
            } else {
                c.fill(area, &c.brushes.white);
                if self.asked.insert(*i) {
                    let (pdf, i, width, version, center) = (self.pdf.clone(), *i, self.pixel_width, c.env.version, self.center.clone());
                    view::worker(move || {
                        let pixels = pdf.render(i, width, || view::is_current(version) && (center.load(Relaxed) - i as i64).abs() < 6);
                        view::deliver(version, Drawn(i, width, pixels));
                    });
                }
            }
            if let Some((start, count)) = self.part(*i) {
                let pdf = &self.pdf;
                let boxes = self.marks.entry(*i).or_insert_with(|| pdf.boxes(*i, start, count));
                for (l, t, r, b) in boxes.iter() {
                    c.fill(rect(area.left + l * self.page_width, area.top + t * self.heights[*i], ((r - l) * self.page_width).max(1.0), ((b - t) * self.heights[*i]).max(1.0)), &c.brushes.select);
                }
            }
        }
        let keep: HashSet<usize> = near.iter().map(|n| n.0).collect();
        if self.pages.len() > keep.len() + 4 {
            self.pages.retain(|k, _| keep.contains(k));
            self.asked.retain(|k| keep.contains(k));
        }
        self.scroll.draw_vertical(c, c.size.0 - 3.0, 0.0, c.size.1);
        Ok(())
    }
    fn mouse(&mut self, event: Mouse, p: Point, _env: &Env) -> Do {
        match event {
            Mouse::Wheel { turn, .. } => {
                if self.scroll.by(-turn * 110.0) { Do::Redraw } else { Do::Nothing }
            }
            Mouse::Down { .. } if p.0 > self.size.0 - 12.0 => {
                if self.scroll.down(p.1, self.size.1) { Do::Capture } else { Do::Nothing }
            }
            Mouse::Move if self.scroll.held() => {
                self.scroll.drag(p.1, self.size.1);
                Do::Redraw
            }
            Mouse::Down { double: true, .. } => {
                if let Some((page, at)) = self.locate(p, false) {
                    let (first, last) = self.pdf.word(page, at);
                    self.select(Some((page, first)), Some((page, last)));
                }
                Do::Redraw
            }
            Mouse::Down { shift, .. } => {
                let at = self.locate(p, true);
                if shift && self.anchor.is_some() {
                    self.select(self.anchor, at);
                } else {
                    self.select(at, None);
                }
                self.dragging = at.is_some();
                self.last = p;
                Do::Capture
            }
            Mouse::Move if self.dragging => {
                self.last = p;
                let at = self.locate(p, true);
                if at.is_some() && at != self.end && (self.end.is_some() || at != self.anchor) {
                    self.select(self.anchor, at);
                    return Do::Redraw;
                }
                Do::Nothing
            }
            Mouse::Up => {
                self.scroll.release();
                self.dragging = false;
                Do::Redraw
            }
            _ => Do::Nothing,
        }
    }
    fn tick(&mut self, _env: &Env) -> bool {
        if !self.dragging {
            return false;
        }
        let d = past(self.last.1, self.size.1);
        if d == 0.0 || !self.scroll.by(d) {
            return false;
        }
        if let Some(at) = self.locate(self.last, true) {
            self.select(self.anchor, Some(at));
        }
        true
    }
    fn receive(&mut self, data: Box<dyn Any>, _env: &Env) -> bool {
        let Ok(drawn) = data.downcast::<Drawn>() else { return false };
        let Drawn(i, width, pixels) = *drawn;
        if width != self.pixel_width {
            return false;
        }
        match pixels {
            Some(pixels) => {
                self.pages.insert(i, Art::new(pixels));
            }
            None => {
                self.asked.remove(&i);
            }
        }
        true
    }
    fn detail(&self) -> String {
        if self.pdf.count == 1 { "1 página".into() } else { format!("{} páginas", self.pdf.count) }
    }
    fn can_maximize(&self) -> bool {
        true
    }
    fn can_select(&self) -> bool {
        true
    }
    fn can_copy(&self) -> bool {
        self.range().is_some()
    }
    fn select_all(&mut self) {
        let last = self.pdf.count - 1;
        let end = (self.pdf.chars(last) - 1).max(0);
        self.select(Some((0, 0)), Some((last, end)));
    }
    fn copy(&self) -> Option<String> {
        let (first, last) = self.range()?;
        Some((first.0..=last.0).filter_map(|page| self.part(page).map(|(s, n)| self.pdf.text(page, s, n))).collect::<Vec<_>>().join("\r\n"))
    }
    fn scroll(&self) -> f32 {
        self.scroll.at
    }
    fn set_scroll(&mut self, to: f32) {
        self.scroll.to(to);
    }
    fn lost(&mut self) {
        self.pages.values_mut().for_each(Art::lost);
    }
}
