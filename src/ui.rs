// What every kind of preview shares: drawing tools, scrolling, and the Body trait.
use crate::load::Pixels;
use std::any::Any;
use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;

pub type Point = (f32, f32);
pub type Size = (f32, f32);

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}
pub fn color(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
}
pub fn inside(area: &D2D_RECT_F, p: Point) -> bool {
    p.0 >= area.left && p.0 < area.right && p.1 >= area.top && p.1 < area.bottom
}

#[derive(Clone)]
pub struct Formats {
    pub title: IDWriteTextFormat,
    pub small: IDWriteTextFormat, // to the right
    pub center: IDWriteTextFormat,
    pub body: IDWriteTextFormat,
    pub bold: IDWriteTextFormat,
    pub number: IDWriteTextFormat,
    pub cell: IDWriteTextFormat,
    pub glyph: IDWriteTextFormat,
    pub big_glyph: IDWriteTextFormat,
}
#[derive(Clone)]
pub struct Env {
    pub write: IDWriteFactory,
    pub formats: Formats,
    pub window: HWND,
    pub scale: f32,
    pub dark: bool,
    pub version: u64,
}
pub struct Brushes {
    pub text: ID2D1SolidColorBrush,
    pub faint: ID2D1SolidColorBrush,
    pub hover: ID2D1SolidColorBrush,
    pub line: ID2D1SolidColorBrush,
    pub strong: ID2D1SolidColorBrush,
    pub shade: ID2D1SolidColorBrush,
    pub select: ID2D1SolidColorBrush,
    pub accent: ID2D1SolidColorBrush,
    pub link: ID2D1SolidColorBrush,
    pub white: ID2D1SolidColorBrush,
}
impl Brushes {
    pub unsafe fn new(target: &ID2D1HwndRenderTarget, dark: bool) -> Result<Brushes> {
        let make = |c: D2D1_COLOR_F| target.CreateSolidColorBrush(&c, None);
        let s: u8 = if dark { 255 } else { 0 };
        Ok(Brushes {
            text: make(color(s, s, s, if dark { 1.0 } else { 0.9 }))?,
            faint: make(color(s, s, s, 0.62))?,
            hover: make(color(128, 128, 128, 0.2))?,
            line: make(color(128, 128, 128, 0.18))?,
            strong: make(color(128, 128, 128, 0.34))?,
            shade: make(color(128, 128, 128, 0.1))?,
            select: make(color(0, 120, 215, 0.4))?,
            accent: make(if dark { color(0x4c, 0xc2, 0xff, 1.0) } else { color(0, 0x5f, 0xb8, 1.0) })?,
            link: make(if dark { color(0x6c, 0xb8, 0xff, 1.0) } else { color(0, 0x5f, 0xb8, 1.0) })?,
            white: make(color(255, 255, 255, 1.0))?,
        })
    }
}
pub struct Ctx<'a> {
    pub target: &'a ID2D1HwndRenderTarget,
    pub brushes: &'a Brushes,
    pub env: &'a Env,
    pub size: Size, // of the content
}
impl Ctx<'_> {
    pub fn text(&self, value: &str, format: &IDWriteTextFormat, area: D2D_RECT_F, brush: &ID2D1SolidColorBrush) {
        let value: Vec<u16> = value.encode_utf16().collect();
        unsafe { self.target.DrawText(&value, format, &area, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL) }
    }
    // Signs such as check boxes, never as colour emoji.
    pub fn sign(&self, value: &str, format: &IDWriteTextFormat, area: D2D_RECT_F, brush: &ID2D1SolidColorBrush) {
        let value: Vec<u16> = value.encode_utf16().filter(|c| *c != 0xFE0E).collect();
        unsafe { self.target.DrawText(&value, format, &area, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) }
    }
    pub fn layout(&self, layout: &IDWriteTextLayout, x: f32, y: f32, brush: &ID2D1SolidColorBrush) {
        unsafe { self.target.DrawTextLayout(D2D_POINT_2F { x: self.snap(x), y: self.snap(y) }, layout, brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) }
    }
    pub fn fill(&self, area: D2D_RECT_F, brush: &ID2D1SolidColorBrush) {
        unsafe { self.target.FillRectangle(&area, brush) }
    }
    pub fn round(&self, area: D2D_RECT_F, radius: f32, brush: &ID2D1SolidColorBrush) {
        unsafe { self.target.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: area, radiusX: radius, radiusY: radius }, brush) }
    }
    pub fn outline(&self, area: D2D_RECT_F, width: f32, brush: &ID2D1SolidColorBrush) {
        unsafe { self.target.DrawRectangle(&area, brush, width, None) }
    }
    pub fn clip<R>(&self, area: D2D_RECT_F, draw: impl FnOnce() -> R) -> R {
        unsafe {
            self.target.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
            let result = draw();
            self.target.PopAxisAlignedClip();
            result
        }
    }
    // Whole screen pixels: text and pictures stay sharp.
    pub fn snap(&self, v: f32) -> f32 {
        (v * self.env.scale).round() / self.env.scale
    }
    pub fn picture(&self, art: &mut Art, area: D2D_RECT_F) -> Result<()> {
        unsafe {
            let bitmap = art.bitmap(self.target)?;
            self.target.DrawBitmap(&bitmap, Some(&area), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
        Ok(())
    }
    // At its own size, centred in a box.
    pub fn centered(&self, art: &mut Art, area: D2D_RECT_F) -> Result<()> {
        let (w, h) = (art.pixels.width as f32 / self.env.scale, art.pixels.height as f32 / self.env.scale);
        let x = self.snap((area.left + area.right - w) / 2.0);
        let y = self.snap((area.top + area.bottom - h) / 2.0);
        self.picture(art, rect(x, y, w, h))
    }
}
pub struct Art {
    pub pixels: Pixels,
    uploaded: Option<ID2D1Bitmap>,
}
impl Art {
    pub fn new(pixels: Pixels) -> Art {
        Art { pixels, uploaded: None }
    }
    pub fn lost(&mut self) {
        self.uploaded = None;
    }
    unsafe fn bitmap(&mut self, target: &ID2D1HwndRenderTarget) -> Result<ID2D1Bitmap> {
        if self.uploaded.is_none() {
            let p = &self.pixels;
            let properties = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
            self.uploaded = Some(target.CreateBitmap(D2D_SIZE_U { width: p.width, height: p.height }, Some(p.data.as_ptr() as _), p.width * 4, &properties)?);
        }
        Ok(self.uploaded.clone().unwrap())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Normal,
    Maximized,
    Fullscreen,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Mouse {
    Down { shift: bool, double: bool },
    Move,
    Up,
    Leave,
    Wheel { turn: f32, sideways: bool },
}
pub enum Do {
    Nothing,
    Redraw,
    Capture, // and redraw
    Open(PathBuf),
    Mode(Mode),
}
pub trait Body {
    // The size it would like, without the header.
    fn wish(&mut self, limit: Size, env: &Env) -> Size;
    fn resize(&mut self, _size: Size, _env: &Env) {}
    fn draw(&mut self, c: &Ctx) -> Result<()>;
    fn mouse(&mut self, _event: Mouse, _p: Point, _env: &Env) -> Do {
        Do::Nothing
    }
    // Something a worker prepared; true to redraw.
    fn receive(&mut self, _data: Box<dyn Any>, _env: &Env) -> bool {
        false
    }
    fn tick(&mut self, _env: &Env) -> bool {
        false
    }
    fn detail(&self) -> String {
        String::new()
    }
    fn can_maximize(&self) -> bool {
        false
    }
    fn can_fullscreen(&self) -> bool {
        false
    }
    fn can_select(&self) -> bool {
        false
    }
    fn can_copy(&self) -> bool {
        false
    }
    fn select_all(&mut self) {}
    fn copy(&self) -> Option<String> {
        None
    }
    // A list of sections at the left: whether it is open, if there is one.
    fn menu(&self) -> Option<bool> {
        None
    }
    fn set_menu(&mut self, _open: bool) {}
    // The next or previous sheet or section.
    fn turn(&mut self, _direction: i32) {}
    fn scroll(&self) -> f32 {
        0.0
    }
    fn set_scroll(&mut self, _to: f32) {}
    // What Space would open, if the pointer is on it.
    fn target(&self, _p: Point) -> Option<PathBuf> {
        None
    }
    fn files(&self) -> Option<Vec<PathBuf>> {
        None
    }
    // Video and sound.
    fn ready(&self) -> Option<bool> {
        Some(true) // None while it is being prepared
    }
    fn shown(&mut self) {}
    fn mode(&mut self, _mode: Mode) {}
    fn toggle_play(&mut self) {}
    fn skip(&mut self, _seconds: f32) {}
    fn overlay_draw(&mut self, _kind: usize, _c: &Ctx) -> Result<()> {
        Ok(())
    }
    fn overlay_mouse(&mut self, _kind: usize, _event: Mouse, _p: Point, _env: &Env) -> Do {
        Do::Nothing
    }
    fn lost(&mut self) {}
}

// A scroll bar and the position it stands for.
#[derive(Default)]
pub struct Scroller {
    pub at: f32,
    pub total: f32,
    pub view: f32,
    grab: Option<f32>,
}
impl Scroller {
    pub fn max(&self) -> f32 {
        (self.total - self.view).max(0.0)
    }
    pub fn clamp(&mut self) {
        self.at = self.at.clamp(0.0, self.max()).round();
    }
    pub fn to(&mut self, at: f32) -> bool {
        let before = self.at;
        self.at = at;
        self.clamp();
        before != self.at
    }
    pub fn by(&mut self, d: f32) -> bool {
        self.to(self.at + d)
    }
    // Start and length of the thumb along a track.
    fn thumb(&self, track: f32) -> Option<(f32, f32)> {
        if self.total <= self.view + 1.0 || track < 20.0 {
            return None;
        }
        let length = (track * self.view / self.total).max(32.0).min(track);
        Some(((track - length) * self.at / self.max().max(1.0), length))
    }
    pub fn held(&self) -> bool {
        self.grab.is_some()
    }
    pub fn down(&mut self, p: f32, track: f32) -> bool {
        let Some((start, length)) = self.thumb(track) else { return false };
        if p < start || p > start + length {
            self.to((p - length / 2.0) / (track - length).max(1.0) * self.max());
        }
        let start = self.thumb(track).map_or(0.0, |t| t.0);
        self.grab = Some(p - start);
        true
    }
    pub fn drag(&mut self, p: f32, track: f32) -> bool {
        let (Some(grab), Some((_, length))) = (self.grab, self.thumb(track)) else { return false };
        self.to((p - grab) / (track - length).max(1.0) * self.max())
    }
    pub fn release(&mut self) -> bool {
        self.grab.take().is_some()
    }
    pub fn draw_vertical(&self, c: &Ctx, x: f32, y: f32, track: f32) {
        if let Some((start, length)) = self.thumb(track) {
            let wide = if self.held() { 5.0 } else { 3.0 };
            c.round(rect(x - wide, y + start + 2.0, wide, length - 4.0), wide / 2.0, &c.brushes.faint);
        }
    }
    pub fn draw_horizontal(&self, c: &Ctx, x: f32, y: f32, track: f32) {
        if let Some((start, length)) = self.thumb(track) {
            let wide = if self.held() { 5.0 } else { 3.0 };
            c.round(rect(x + start + 2.0, y - wide, length - 4.0, wide), wide / 2.0, &c.brushes.faint);
        }
    }
}
// How far to scroll while a selection is dragged past an edge.
pub fn past(at: f32, size: f32) -> f32 {
    if at < 0.0 {
        (at * 0.4 - 4.0).max(-60.0)
    } else if at > size {
        ((at - size) * 0.4 + 4.0).min(60.0)
    } else {
        0.0
    }
}

pub fn to_clipboard(text: &str) {
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        for _ in 0..5 {
            if OpenClipboard(None).is_err() {
                std::thread::sleep(std::time::Duration::from_millis(15));
                continue;
            }
            let _ = EmptyClipboard();
            if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
                let target = GlobalLock(memory) as *mut u16;
                if !target.is_null() {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
                    let _ = GlobalUnlock(memory);
                    let _ = SetClipboardData(13, HANDLE(memory.0));
                }
            }
            let _ = CloseClipboard();
            return;
        }
    }
}
