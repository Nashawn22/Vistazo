// Pictures, the card of a file with no preview, folders and zips.
use crate::archive::Contents;
use crate::load::{self, Entry, Pixels};
use crate::ui::*;
use crate::view;
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use windows::core::Result;

pub struct Picture {
    art: Art,
}
impl Picture {
    pub fn new(pixels: Pixels) -> Picture {
        Picture { art: Art::new(pixels) }
    }
}
impl Body for Picture {
    fn wish(&mut self, _limit: Size, env: &Env) -> Size {
        ((self.art.pixels.width as f32 / env.scale).max(220.0), (self.art.pixels.height as f32 / env.scale).max(90.0))
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        c.centered(&mut self.art, rect(0.0, 0.0, c.size.0, c.size.1))
    }
    fn lost(&mut self) {
        self.art.lost();
    }
}

pub struct Card {
    icon: Option<Art>,
    lines: Vec<String>,
}
impl Card {
    pub fn new(icon: Option<Pixels>, lines: Vec<String>) -> Card {
        Card { icon: icon.map(Art::new), lines }
    }
}
impl Body for Card {
    fn wish(&mut self, limit: Size, _env: &Env) -> Size {
        (420f32.min(limit.0), 150.0)
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        if let Some(icon) = &mut self.icon {
            c.centered(icon, rect(18.0, 8.0, 112.0, 112.0))?;
        }
        let top = (130.0 - self.lines.len() as f32 * 26.0) / 2.0;
        for (i, line) in self.lines.iter().enumerate() {
            c.text(line, &c.env.formats.body, rect(150.0, top + i as f32 * 26.0, c.size.0 - 160.0, 26.0), &c.brushes.faint);
        }
        Ok(())
    }
    fn lost(&mut self) {
        if let Some(icon) = &mut self.icon {
            icon.lost();
        }
    }
}

// ---- folders
const CELL: (f32, f32) = (116.0, 124.0);
const ICON: f32 = 60.0;
pub struct Folder {
    entries: Vec<Entry>,
    error: bool,
    icons: HashMap<usize, Art>,
    hover: Option<usize>,
    scroll: Scroller,
    size: Size,
    started: bool,
}
struct Icon(usize, Pixels);
impl Folder {
    pub fn new(entries: Vec<Entry>, error: bool) -> Folder {
        Folder { entries, error, icons: HashMap::new(), hover: None, scroll: Scroller::default(), size: (0.0, 0.0), started: false }
    }
    fn columns(&self) -> usize {
        (((self.size.0 - 24.0) / (CELL.0 + 4.0)) as usize).max(1)
    }
    fn width(&self) -> f32 {
        (self.size.0 - 24.0) / self.columns() as f32
    }
    fn at(&self, p: Point) -> Option<usize> {
        let x = p.0 - 12.0;
        if x < 0.0 || p.1 < 0.0 || p.1 > self.size.1 || p.0 > self.size.0 - 12.0 {
            return None;
        }
        let index = ((p.1 + self.scroll.at) / CELL.1) as usize * self.columns() + (x / self.width()) as usize;
        (index < self.entries.len()).then_some(index)
    }
}
impl Body for Folder {
    // The same size for every folder, so going in and out does not move the window.
    fn wish(&mut self, limit: Size, _env: &Env) -> Size {
        (780f32.min(limit.0), 500f32.min(limit.1))
    }
    fn resize(&mut self, size: Size, env: &Env) {
        self.size = size;
        self.scroll.view = size.1;
        self.scroll.total = self.entries.len().div_ceil(self.columns()) as f32 * CELL.1 + 14.0;
        self.scroll.clamp();
        if !std::mem::replace(&mut self.started, true) {
            let paths: Vec<PathBuf> = self.entries.iter().take(1500).map(|e| e.path.clone()).collect();
            let (version, pixels) = (env.version, (ICON * env.scale) as i32);
            view::worker(move || {
                for (i, path) in paths.into_iter().enumerate() {
                    if !view::is_current(version) {
                        return;
                    }
                    if let Ok(pixels) = load::icon(&path, pixels) {
                        view::deliver(version, Icon(i, pixels));
                    }
                }
            });
        }
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        if self.entries.is_empty() {
            c.text(if self.error { "No se puede abrir esta carpeta" } else { "Carpeta vacía" }, &c.env.formats.center, rect(0.0, 0.0, c.size.0, c.size.1), &c.brushes.faint);
            return Ok(());
        }
        let (columns, width) = (self.columns(), self.width());
        let first = (self.scroll.at / CELL.1) as usize * columns;
        let count = ((self.size.1 / CELL.1) as usize + 2) * columns;
        for i in first..(first + count).min(self.entries.len()) {
            let (x, y) = (12.0 + (i % columns) as f32 * width, (i / columns) as f32 * CELL.1 - self.scroll.at);
            if self.hover == Some(i) {
                c.round(rect(x + 2.0, y, width - 4.0, CELL.1 - 4.0), 8.0, &c.brushes.hover);
            }
            if let Some(icon) = self.icons.get_mut(&i) {
                c.centered(icon, rect(x, y + 10.0, width, ICON))?;
            }
            c.text(&self.entries[i].name, &c.env.formats.cell, rect(x + 8.0, y + 77.0, width - 16.0, 36.0), &c.brushes.text);
        }
        self.scroll.draw_vertical(c, c.size.0 - 3.0, 0.0, c.size.1);
        Ok(())
    }
    fn mouse(&mut self, event: Mouse, p: Point, _env: &Env) -> Do {
        match event {
            Mouse::Wheel { turn, .. } => {
                let moved = self.scroll.by(-turn * 96.0);
                self.hover = self.at(p);
                if moved { Do::Redraw } else { Do::Nothing }
            }
            Mouse::Down { .. } if p.0 > self.size.0 - 12.0 => {
                if self.scroll.down(p.1, self.size.1) { Do::Capture } else { Do::Nothing }
            }
            Mouse::Move if self.scroll.held() => {
                self.scroll.drag(p.1, self.size.1);
                Do::Redraw
            }
            Mouse::Up => {
                if self.scroll.release() {
                    return Do::Redraw;
                }
                self.at(p).map_or(Do::Nothing, |i| Do::Open(self.entries[i].path.clone()))
            }
            Mouse::Move | Mouse::Leave => {
                let hover = if event == Mouse::Leave { None } else { self.at(p) };
                if hover != std::mem::replace(&mut self.hover, hover) { Do::Redraw } else { Do::Nothing }
            }
            _ => Do::Nothing,
        }
    }
    fn receive(&mut self, data: Box<dyn Any>, _env: &Env) -> bool {
        let Ok(icon) = data.downcast::<Icon>() else { return false };
        let Icon(index, pixels) = *icon;
        self.icons.insert(index, Art::new(pixels));
        let row = (index / self.columns()) as f32 * CELL.1;
        row + CELL.1 > self.scroll.at && row < self.scroll.at + self.size.1
    }
    fn detail(&self) -> String {
        let folders = self.entries.iter().filter(|e| e.folder).count();
        let files = self.entries.len() - folders;
        let part = |n: usize, one: &str, many: &str| (n > 0).then(|| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") });
        [part(folders, "carpeta", "carpetas"), part(files, "archivo", "archivos")].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
    fn can_maximize(&self) -> bool {
        true
    }
    fn scroll(&self) -> f32 {
        self.scroll.at
    }
    fn set_scroll(&mut self, to: f32) {
        self.scroll.to(to);
    }
    fn target(&self, p: Point) -> Option<PathBuf> {
        self.at(p).map(|i| self.entries[i].path.clone())
    }
    fn files(&self) -> Option<Vec<PathBuf>> {
        Some(self.entries.iter().filter(|e| !e.folder).map(|e| e.path.clone()).collect())
    }
    fn lost(&mut self) {
        self.icons.values_mut().for_each(Art::lost);
    }
}

// ---- zips
const ROW: f32 = 32.0;
const TITLES: f32 = 37.0;
pub struct Zip {
    contents: Contents,
    rows: Vec<usize>,
    icons: HashMap<String, Option<Art>>,
    asked: HashSet<String>,
    hover: Option<usize>,
    scroll: Scroller,
    size: Size,
}
struct TypeIcon(String, Option<Pixels>);
impl Zip {
    pub fn new(contents: Contents) -> Zip {
        let mut zip = Zip { contents, rows: vec![], icons: HashMap::new(), asked: HashSet::new(), hover: None, scroll: Scroller::default(), size: (0.0, 0.0) };
        zip.fill();
        zip
    }
    fn fill(&mut self) {
        fn add(zip: &Contents, parent: usize, rows: &mut Vec<usize>) {
            for child in &zip.nodes[parent].children {
                rows.push(*child);
                if zip.nodes[*child].expanded {
                    add(zip, *child, rows);
                }
            }
        }
        self.rows.clear();
        add(&self.contents, 0, &mut self.rows);
        self.scroll.total = self.rows.len() as f32 * ROW + 10.0;
        self.scroll.clamp();
    }
    fn at(&self, p: Point) -> Option<usize> {
        let row = ((p.1 - TITLES + self.scroll.at) / ROW) as usize;
        (p.1 > TITLES && p.1 < self.size.1 && row < self.rows.len() && p.0 > 6.0 && p.0 < self.size.0 - 12.0).then_some(row)
    }
}
impl Body for Zip {
    // Room for the folders that will be opened.
    fn wish(&mut self, limit: Size, _env: &Env) -> Size {
        (720f32.min(limit.0), (TITLES + self.rows.len() as f32 * ROW + 14.0).clamp(380f32.min(limit.1), 600f32.min(limit.1)))
    }
    fn resize(&mut self, size: Size, _env: &Env) {
        self.size = size;
        self.scroll.view = size.1 - TITLES;
        self.scroll.clamp();
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        let (w, h) = c.size;
        let f = &c.env.formats;
        c.text("Nombre", &f.body, rect(14.0, 0.0, 200.0, 32.0), &c.brushes.faint);
        c.text("Modificado", &f.body, rect(w - 222.0, 0.0, 120.0, 32.0), &c.brushes.faint);
        c.text("Tamaño", &f.small, rect(w - 94.0, 0.0, 76.0, 32.0), &c.brushes.faint);
        c.fill(rect(0.0, 32.0, w, 1.0), &c.brushes.strong);
        let first = (self.scroll.at / ROW) as usize;
        c.clip(rect(0.0, TITLES, w, h - TITLES), || -> Result<()> {
            for (i, index) in self.rows.iter().enumerate().skip(first).take((h / ROW) as usize + 2) {
                let node = &self.contents.nodes[*index];
                let y = TITLES + i as f32 * ROW - self.scroll.at;
                if self.hover == Some(i) {
                    c.round(rect(6.0, y, w - 18.0, ROW), 6.0, &c.brushes.hover);
                }
                let x = 14.0 + node.depth.min(20) as f32 * 18.0;
                if node.folder && !node.children.is_empty() {
                    c.text(if node.expanded { "\u{E70D}" } else { "\u{E76C}" }, &f.glyph, rect(x, y, 14.0, ROW), &c.brushes.faint);
                }
                let kind = if node.folder { "/".to_owned() } else { Path::new(&node.name).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default() };
                if self.asked.insert(kind.clone()) {
                    let (version, pixels, kind) = (c.env.version, (20.0 * c.env.scale) as i32, kind.clone());
                    view::worker(move || view::deliver(version, TypeIcon(kind.clone(), load::type_icon(&kind, pixels))));
                }
                if let Some(Some(icon)) = self.icons.get_mut(&kind) {
                    c.centered(icon, rect(x + 22.0, y, 22.0, ROW))?;
                }
                c.text(&node.name, &f.body, rect(x + 52.0, y, (w - 236.0 - x - 52.0).max(20.0), ROW), &c.brushes.text);
                c.text(&node.modified, &f.body, rect(w - 222.0, y, 124.0, ROW), &c.brushes.faint);
                c.text(&load::size(node.size), &f.small, rect(w - 94.0, y, 76.0, ROW), &c.brushes.faint);
            }
            Ok(())
        })?;
        self.scroll.draw_vertical(c, w - 3.0, TITLES, h - TITLES);
        Ok(())
    }
    fn mouse(&mut self, event: Mouse, p: Point, _env: &Env) -> Do {
        match event {
            Mouse::Wheel { turn, .. } => {
                let moved = self.scroll.by(-turn * 96.0);
                self.hover = self.at(p);
                if moved { Do::Redraw } else { Do::Nothing }
            }
            Mouse::Down { .. } if p.0 > self.size.0 - 12.0 => {
                if self.scroll.down(p.1 - TITLES, self.size.1 - TITLES) { Do::Capture } else { Do::Nothing }
            }
            Mouse::Move if self.scroll.held() => {
                self.scroll.drag(p.1 - TITLES, self.size.1 - TITLES);
                Do::Redraw
            }
            Mouse::Up => {
                if self.scroll.release() {
                    return Do::Redraw;
                }
                let Some(row) = self.at(p) else { return Do::Nothing };
                let node = &mut self.contents.nodes[self.rows[row]];
                if !node.folder {
                    return Do::Nothing;
                }
                node.expanded = !node.expanded;
                self.fill();
                Do::Redraw
            }
            Mouse::Move | Mouse::Leave => {
                let hover = if event == Mouse::Leave { None } else { self.at(p) };
                if hover != std::mem::replace(&mut self.hover, hover) { Do::Redraw } else { Do::Nothing }
            }
            _ => Do::Nothing,
        }
    }
    fn receive(&mut self, data: Box<dyn Any>, _env: &Env) -> bool {
        let Ok(icon) = data.downcast::<TypeIcon>() else { return false };
        let TypeIcon(kind, pixels) = *icon;
        self.icons.insert(kind, pixels.map(Art::new));
        true
    }
    fn detail(&self) -> String {
        let files = if self.contents.files == 1 { "1 archivo".into() } else { format!("{}{} archivos", self.contents.files, if self.contents.truncated { "+" } else { "" }) };
        format!("{files} · {} sin comprimir", load::size(self.contents.size))
    }
    fn lost(&mut self) {
        self.icons.values_mut().flatten().for_each(Art::lost);
    }
}
