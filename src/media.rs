// Video and sound with their controls.
use crate::load::Pixels;
use crate::mpv::{News, Player};
use crate::ui::*;
use crate::view::{self, BAR, SIGN, SPEED};
use std::any::Any;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::*;

const CONTROLS: f32 = 48.0;
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Play,
    Seek,
    Mute,
    Speed,
    Exit,
    Close,
}
pub struct Media {
    player: Player,
    window: HWND,
    video: bool,
    natural: (f64, f64),
    icon: Option<Art>,
    state: Option<bool>, // None until the first picture is there
    mode: Mode,
    size: Size,
    playing: bool,
    muted: bool,
    at: f64,
    length: f64,
    speed: f64,
    // One seek at a time, always continuing with the newest target, so every step of a
    // drag shows a picture instead of being cancelled by the next.
    wanted: Option<f64>,
    issued: f64,
    seeking: Option<Instant>,
    held: Option<Instant>,
    scrubbing: bool,
    parts: Vec<(Part, D2D_RECT_F)>,
    hover: Option<Part>,
    speed_open: bool,
    speed_held: bool,
    bar_open: bool,
    bar: RECT,
    moved: Instant,
    pointer: POINT,
    boost: Option<Instant>,
    sign: bool,
    skip_up: bool,
    started: Instant,
    shown: bool,
}
impl Media {
    pub fn new(path: &Path, video: bool, icon: Option<Pixels>, env: &Env) -> Media {
        let window = if video { view::child(env.window) } else { HWND::default() };
        let now = Instant::now();
        Media {
            player: Player::start(path, window.0 as isize, env.version), window, video, natural: (16.0, 9.0), icon: icon.map(Art::new), state: None, mode: Mode::Normal, size: (0.0, 0.0), playing: true, muted: false, at: 0.0, length: 0.0, speed: 1.0, wanted: None, issued: -1.0,
            seeking: None, held: None, scrubbing: false, parts: vec![], hover: None, speed_open: false, speed_held: false, bar_open: false, bar: RECT::default(), moved: now, pointer: POINT::default(), boost: None, sign: false, skip_up: false, started: now, shown: false,
        }
    }
    fn fit(&self, limit: Size) -> Size {
        if !self.video {
            return (460f32.min(limit.0), 84.0);
        }
        let (w, h) = (self.natural.0 as f32, self.natural.1 as f32);
        let fit = (limit.0.min(860.0) / w).min((limit.1 - CONTROLS).min(640.0) / h);
        (limit.0.min((w * fit).max(440.0)), (h * fit).max(140.0))
    }
    fn picture(&self) -> Size {
        (self.size.0, if self.mode == Mode::Fullscreen { self.size.1 } else { (self.size.1 - CONTROLS).max(1.0) })
    }
    fn place(&self, env: &Env) {
        if !self.video {
            return;
        }
        let (w, h) = self.picture();
        let top = if self.mode == Mode::Fullscreen { 0.0 } else { view::HEADER };
        let px = |v: f32| (v * env.scale).round() as i32;
        unsafe {
            let _ = SetWindowPos(self.window, HWND_TOP, 0, px(top), px(w), px(top + h) - px(top), SWP_NOACTIVATE | if self.shown { SWP_SHOWWINDOW } else { SWP_NOREDRAW });
        }
    }
    fn set_playing(&mut self, on: bool) {
        self.playing = on;
        if on && self.length > 0.0 && self.at >= self.length - 0.2 {
            self.request_seek(0.0);
        }
        self.player.set("pause", if on { "no" } else { "yes" });
    }
    fn issue(&mut self) {
        if let Some(target) = self.wanted {
            self.seeking = Some(Instant::now());
            self.issued = target;
            self.player.seek(target, !self.scrubbing);
        }
    }
    fn seek_done(&mut self) {
        if self.seeking.is_none() {
            return;
        }
        // A click can report two nearly equal values; only a real move seeks again.
        if self.wanted.is_some_and(|w| (w - self.issued).abs() > 0.05) {
            return self.issue();
        }
        self.seeking = None;
        self.wanted = None;
    }
    fn request_seek(&mut self, seconds: f64) {
        self.wanted = Some(seconds);
        self.at = seconds;
        if self.seeking.is_none() {
            self.issue();
        }
    }
    fn set_speed(&mut self, value: f64) {
        self.speed = value;
        self.player.set("speed", &value.to_string());
    }
    fn end_boost(&mut self) -> bool {
        if self.sign {
            self.sign = false;
            view::overlay(SIGN, None);
        }
        let Some(started) = self.boost.take() else { return false };
        self.player.set("speed", &self.speed.to_string());
        // A short press is a click.
        started.elapsed() > Duration::from_millis(250)
    }
    fn to_screen(&self, p: Point, env: &Env) -> POINT {
        let mut q = POINT { x: (p.0 * env.scale) as i32, y: ((p.1 + if self.mode == Mode::Fullscreen { 0.0 } else { view::HEADER }) * env.scale) as i32 };
        unsafe {
            let _ = ClientToScreen(env.window, &mut q);
        }
        q
    }
    fn open_speed(&mut self, on: bool, env: &Env) {
        self.speed_open = on;
        self.speed_held = false;
        if !on {
            return view::overlay(SPEED, None);
        }
        let Some((_, area)) = self.parts.iter().find(|p| p.0 == Part::Speed) else { return };
        let px = |v: f32| (v * env.scale) as i32;
        let corner = if self.mode == Mode::Fullscreen { POINT { x: self.bar.left + px(area.right), y: self.bar.top + px(area.top) } } else { self.to_screen((area.right, area.top), env) };
        let (w, h) = (px(330.0), px(44.0));
        view::overlay(SPEED, Some(RECT { left: corner.x - w, top: corner.y - h - px(10.0), right: corner.x, bottom: corner.y - px(10.0) }));
    }
    fn show_bar(&mut self, on: bool, env: &Env) {
        if self.bar_open == on {
            return;
        }
        self.bar_open = on;
        if !on {
            view::overlay(BAR, None);
            if self.speed_open {
                self.open_speed(false, env);
            }
            return;
        }
        unsafe {
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(env.window, MONITOR_DEFAULTTONEAREST), &mut info);
            let m = info.rcMonitor;
            let px = |v: f32| (v * env.scale) as i32;
            let w = px(920.0).min(m.right - m.left - px(80.0));
            let x = (m.left + m.right - w) / 2;
            self.bar = RECT { left: x, top: m.bottom - px(CONTROLS + 28.0), right: x + w, bottom: m.bottom - px(26.0) };
        }
        view::overlay(BAR, Some(self.bar));
    }
    fn draw_bar(&mut self, c: &Ctx, area: D2D_RECT_F, full: bool) {
        let (f, b) = (&c.env.formats, c.brushes);
        let (y, h) = (area.top, area.bottom - area.top);
        let time = format!("{} / {}", clock(self.at), clock(self.length));
        let time_width = time.len() as f32 * 6.4 + 8.0;
        let mut right = area.right - 8.0;
        let mut parts = vec![];
        let mut take = |part: Part, w: f32| {
            right -= w;
            let r = rect(right, y + (h - 32.0) / 2.0, w, 32.0);
            parts.push((part, r));
            r
        };
        if full {
            c.text("\u{E8BB}", &f.glyph, take(Part::Close, 34.0), &b.text);
            c.text("\u{E73F}", &f.glyph, take(Part::Exit, 34.0), &b.text);
        }
        c.text(&speed_text(if self.boost.is_some() { 2.0 } else { self.speed }), &f.center, take(Part::Speed, 52.0), &b.text);
        c.text(if self.muted { "\u{E74F}" } else { "\u{E767}" }, &f.big_glyph, take(Part::Mute, 36.0), &b.text);
        right -= time_width;
        c.text(&time, &f.center, rect(right, y, time_width, h), &b.faint);
        let play = rect(area.left + 8.0, y + (h - 32.0) / 2.0, 34.0, 32.0);
        parts.push((Part::Play, play));
        c.text(if self.playing { "\u{E769}" } else { "\u{E768}" }, &f.big_glyph, play, &b.text);
        let seek = rect(play.right + 12.0, y, (right - 10.0 - play.right - 12.0).max(20.0), h);
        parts.push((Part::Seek, seek));
        let done = if self.length > 0.0 { (self.at / self.length).clamp(0.0, 1.0) as f32 } else { 0.0 };
        slider(c, seek, done);
        if let Some(r) = self.hover.and_then(|p| parts.iter().find(|x| x.0 == p && p != Part::Seek)) {
            c.round(r.1, 4.0, &b.hover);
        }
        self.parts = parts;
    }
    fn seek_to(&mut self, p: Point) {
        if let Some((_, area)) = self.parts.iter().find(|x| x.0 == Part::Seek) {
            let part = ((p.0 - area.left - 8.0) / (area.right - area.left - 16.0)).clamp(0.0, 1.0) as f64;
            if self.length > 0.0 {
                self.request_seek(part * self.length);
            }
        }
    }
    fn bar_mouse(&mut self, event: Mouse, p: Point, env: &Env) -> Do {
        let part = self.parts.iter().find(|x| inside(&x.1, p)).map(|x| x.0);
        match event {
            Mouse::Down { .. } if part == Some(Part::Seek) => {
                self.held = Some(Instant::now());
                self.seek_to(p);
                Do::Capture
            }
            Mouse::Down { .. } => Do::Redraw,
            Mouse::Move if self.held.is_some() => {
                // Dragging scrubs a paused picture; releasing resumes.
                if !self.scrubbing && self.playing && self.held.is_some_and(|h| h.elapsed() > Duration::from_millis(180)) {
                    self.scrubbing = true;
                    self.player.set("pause", "yes");
                }
                self.seek_to(p);
                Do::Redraw
            }
            Mouse::Up if self.held.take().is_some() => {
                if std::mem::take(&mut self.scrubbing) {
                    self.wanted = Some(self.at);
                    self.issue();
                    self.player.set("pause", "no");
                }
                Do::Redraw
            }
            Mouse::Up => {
                match part {
                    Some(Part::Play) => self.set_playing(!self.playing),
                    Some(Part::Mute) => {
                        self.muted = !self.muted;
                        self.player.set("mute", if self.muted { "yes" } else { "no" });
                    }
                    Some(Part::Speed) => self.open_speed(!self.speed_open, env),
                    Some(Part::Exit) => return Do::Mode(Mode::Normal),
                    Some(Part::Close) => view::post(view::CLOSE, 0),
                    _ => {}
                }
                Do::Redraw
            }
            Mouse::Move | Mouse::Leave => {
                let hover = if event == Mouse::Leave { None } else { part };
                if hover != std::mem::replace(&mut self.hover, hover) { Do::Redraw } else { Do::Nothing }
            }
            _ => Do::Nothing,
        }
    }
}
fn slider(c: &Ctx, area: D2D_RECT_F, done: f32) {
    let y = (area.top + area.bottom) / 2.0;
    let (x, w) = (area.left + 8.0, area.right - area.left - 16.0);
    c.round(rect(x, y - 2.0, w, 4.0), 2.0, &c.brushes.strong);
    c.round(rect(x, y - 2.0, w * done, 4.0), 2.0, &c.brushes.accent);
    c.round(rect(x + w * done - 7.0, y - 7.0, 14.0, 14.0), 7.0, &c.brushes.accent);
}
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}
fn speed_text(value: f64) -> String {
    let text = format!("{value:.2}");
    format!("{}×", text.trim_end_matches('0').trim_end_matches('.').replace('.', ","))
}
impl Drop for Media {
    fn drop(&mut self) {
        for kind in [BAR, SPEED, SIGN] {
            view::overlay(kind, None);
        }
        unsafe {
            if self.video {
                let _ = ShowWindow(self.window, SW_HIDE);
            }
        }
    }
}
impl Body for Media {
    fn wish(&mut self, limit: Size, _env: &Env) -> Size {
        let (w, h) = self.fit(limit);
        (w, h + CONTROLS)
    }
    fn resize(&mut self, size: Size, env: &Env) {
        self.size = size;
        self.place(env);
    }
    fn shown(&mut self) {
        self.shown = true;
        unsafe {
            if self.video {
                let _ = ShowWindow(self.window, SW_SHOWNA);
            }
        }
        self.started = Instant::now();
        self.player.set("pause", "no");
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        let (w, h) = c.size;
        if self.mode == Mode::Fullscreen {
            return Ok(());
        }
        if let Some(icon) = &mut self.icon {
            c.centered(icon, rect(0.0, 0.0, w, h - CONTROLS))?;
        }
        self.draw_bar(c, rect(0.0, h - CONTROLS, w, CONTROLS), false);
        Ok(())
    }
    fn mouse(&mut self, event: Mouse, p: Point, env: &Env) -> Do {
        let full = self.mode == Mode::Fullscreen;
        if !full && (p.1 >= self.size.1 - CONTROLS || self.held.is_some()) && self.boost.is_none() {
            return self.bar_mouse(event, p, env);
        }
        match event {
            Mouse::Down { double: true, .. } => {
                self.skip_up = true;
                if !self.video {
                    return Do::Nothing;
                }
                if !full {
                    self.set_playing(!self.playing); // undo the first click
                }
                Do::Mode(if full { Mode::Normal } else { Mode::Fullscreen })
            }
            Mouse::Down { .. } => {
                if self.video && self.playing {
                    // At once: the sign that says so comes a moment later, so a click does not flash it.
                    self.boost = Some(Instant::now());
                    self.player.set("speed", "2");
                }
                Do::Capture
            }
            Mouse::Up => {
                let boosted = self.end_boost();
                if std::mem::take(&mut self.skip_up) {
                    return Do::Redraw;
                }
                if self.speed_open {
                    self.open_speed(false, env);
                } else if !boosted && !full {
                    // In full screen a click does nothing: Space pauses.
                    self.set_playing(!self.playing);
                }
                Do::Redraw
            }
            Mouse::Move | Mouse::Leave if !full => {
                if self.hover.take().is_some() { Do::Redraw } else { Do::Nothing }
            }
            _ => Do::Nothing,
        }
    }
    fn overlay_draw(&mut self, kind: usize, c: &Ctx) -> Result<()> {
        let (w, h) = c.size;
        match kind {
            BAR => self.draw_bar(c, rect(0.0, 0.0, w, h), true),
            SPEED => {
                let f = &c.env.formats;
                c.text("0,25×", &f.center, rect(8.0, 0.0, 44.0, h), &c.brushes.faint);
                c.text("3×", &f.center, rect(w - 36.0, 0.0, 28.0, h), &c.brushes.faint);
                slider(c, rect(52.0, 0.0, w - 90.0, h), ((self.speed - 0.25) / 2.75) as f32);
            }
            _ => c.text("2×", &c.env.formats.center, rect(0.0, 0.0, w, h), &c.brushes.text),
        }
        Ok(())
    }
    fn overlay_mouse(&mut self, kind: usize, event: Mouse, p: Point, env: &Env) -> Do {
        match kind {
            BAR => self.bar_mouse(event, p, env),
            SPEED => {
                match event {
                    Mouse::Down { double: true, .. } => self.set_speed(1.0),
                    Mouse::Down { .. } => self.speed_held = true,
                    Mouse::Up => {
                        let held = std::mem::take(&mut self.speed_held);
                        if !held {
                            return Do::Redraw;
                        }
                    }
                    Mouse::Move if self.speed_held => {}
                    _ => return Do::Nothing,
                }
                if !matches!(event, Mouse::Down { double: true, .. }) {
                    let part = ((p.0 - 60.0) / (330.0 - 90.0 - 16.0)).clamp(0.0, 1.0) as f64;
                    let value = ((0.25 + part * 2.75) * 4.0).round() / 4.0;
                    if value != self.speed {
                        self.set_speed(value);
                    }
                }
                if matches!(event, Mouse::Down { .. }) { Do::Capture } else { Do::Redraw }
            }
            _ => Do::Nothing,
        }
    }
    fn receive(&mut self, data: Box<dyn Any>, _env: &Env) -> bool {
        let Ok(news) = data.downcast::<News>() else { return false };
        match *news {
            News::Size(w, h) => self.natural = (w, h),
            News::Ready => {
                if self.state.is_none() {
                    self.state = Some(true);
                }
            }
            News::Failed => {
                if self.state.is_none() {
                    self.state = Some(false);
                }
            }
            News::SeekDone => self.seek_done(),
            News::Status { at, length, paused } => {
                if self.seeking.is_some_and(|s| s.elapsed() > Duration::from_millis(1500)) {
                    self.seek_done();
                }
                if length > 0.0 {
                    self.length = length;
                }
                if self.seeking.is_none() && self.held.is_none() {
                    self.at = at;
                }
                // Reaching the end pauses the player by itself.
                if self.shown && self.started.elapsed() > Duration::from_millis(400) && !self.scrubbing && paused && length > 0.0 && at >= length - 0.3 {
                    self.playing = false;
                }
                if self.bar_open {
                    view::overlay_redraw(BAR);
                }
            }
        }
        true
    }
    fn tick(&mut self, env: &Env) -> bool {
        if !self.sign && self.boost.is_some_and(|b| b.elapsed() > Duration::from_millis(200)) {
            self.sign = true;
            let (w, _) = self.picture();
            let top = self.to_screen((w / 2.0, 18.0), env);
            let px = |v: f32| (v * env.scale) as i32;
            view::overlay(SIGN, Some(RECT { left: top.x - px(28.0), top: top.y, right: top.x + px(28.0), bottom: top.y + px(34.0) }));
            return true;
        }
        if self.mode == Mode::Fullscreen {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            if (p.x - self.pointer.x).abs() + (p.y - self.pointer.y).abs() > 3 {
                self.pointer = p;
                self.moved = Instant::now();
                self.show_bar(true, env);
            } else if self.bar_open && self.moved.elapsed() > Duration::from_millis(2500) && self.held.is_none() && !self.speed_open {
                let over = p.x >= self.bar.left && p.x < self.bar.right && p.y >= self.bar.top && p.y < self.bar.bottom;
                if !over {
                    self.show_bar(false, env);
                }
            }
        }
        false
    }
    fn can_maximize(&self) -> bool {
        self.video
    }
    fn can_fullscreen(&self) -> bool {
        self.video
    }
    fn ready(&self) -> Option<bool> {
        // A player that never answers counts as failed.
        self.state.or_else(|| (self.started.elapsed() > Duration::from_secs(6)).then_some(false))
    }
    fn mode(&mut self, mode: Mode) {
        self.end_boost();
        self.speed_open = false;
        view::overlay(SPEED, None);
        if self.bar_open {
            self.bar_open = false;
            view::overlay(BAR, None);
        }
        self.mode = mode;
        self.pointer = POINT { x: -1000, y: -1000 }; // shows the controls at first
    }
    fn toggle_play(&mut self) {
        self.set_playing(!self.playing);
        self.pointer = POINT { x: -1000, y: -1000 };
    }
    fn skip(&mut self, seconds: f32) {
        if self.length > 0.0 {
            let target = (self.wanted.unwrap_or(self.at) + seconds as f64).clamp(0.0, (self.length - 0.3).max(0.0));
            self.request_seek(target);
            self.pointer = POINT { x: -1000, y: -1000 };
        }
    }
    fn lost(&mut self) {
        if let Some(icon) = &mut self.icon {
            icon.lost();
        }
    }
}
