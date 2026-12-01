// A document as a column of text. Only the blocks near the screen are laid out.
use crate::document::{Align, Block, Document, Kind, Span};
use crate::load::{self, Pixels};
use crate::ui::*;
use crate::view;
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use windows::core::*;
use windows::Win32::Graphics::DirectWrite::*;

const COLUMN: f32 = 820.0;
const PANEL: f32 = 250.0;
const ENTRY: f32 = 30.0;
struct Section {
    block: usize,
    level: usize,
    name: String,
}
struct Unit {
    layout: IDWriteTextLayout,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    links: Vec<(u32, u32)>,
    opacity: bool,
}
struct Laid {
    height: f32,
    units: Vec<Unit>,
}
pub struct DocView {
    file: Rc<Document>,
    heights: Vec<f32>,
    known: Vec<bool>,
    laid: HashMap<usize, Laid>,
    first_unit: Vec<usize>,  // by block
    units: Vec<(usize, usize)>, // (block, cell) in reading order
    pictures: HashMap<usize, Option<Art>>,
    asked: HashSet<usize>,
    width: f32,
    size: Size,
    scroll: Scroller,
    anchor: Option<(usize, u32)>,
    end: Option<(usize, u32)>,
    dragging: bool,
    last: Point,
    plain: bool,
    sections: Vec<Section>,
    menu: bool,
    menu_scroll: Scroller,
    menu_hover: Option<usize>,
    menu_pressed: bool,
    follow: bool, // keep the current section in sight
}
struct Decoded(usize, Option<Pixels>);

fn u16len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}
fn joined(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}
impl DocView {
    pub fn new(file: Document) -> DocView {
        let (mut units, mut first_unit) = (vec![], vec![]);
        for (i, block) in file.blocks.iter().enumerate() {
            first_unit.push(units.len());
            let cells = match block.kind {
                Kind::TableRow => block.cells.len().min(block.weights.len()),
                Kind::Rule | Kind::Picture | Kind::Slide => 0,
                _ => 1,
            };
            units.extend((0..cells).map(|c| (i, c)));
        }
        let heights: Vec<f32> = file.blocks.iter().map(estimate).collect();
        let plain = file.blocks.first().is_some_and(|b| b.kind == Kind::Plain);
        let sections = sections(&file);
        DocView { sections, menu: false, menu_scroll: Scroller::default(), menu_hover: None, menu_pressed: false, follow: true, known: vec![false; heights.len()], heights, laid: HashMap::new(), first_unit, units, pictures: HashMap::new(), asked: HashSet::new(), width: COLUMN, size: (0.0, 0.0), scroll: Scroller::default(), anchor: None, end: None, dragging: false, last: (0.0, 0.0), plain, file: Rc::new(file) }
    }
    fn spans(&self, unit: usize) -> &[Span] {
        let (block, cell) = self.units[unit];
        let block = &self.file.blocks[block];
        if block.kind == Kind::TableRow { &block.cells[cell] } else { &block.spans }
    }
    fn length(&self, unit: usize) -> u32 {
        self.spans(unit).iter().map(|s| u16len(&s.text)).sum()
    }
    fn left(&self) -> f32 {
        (self.panel() + (self.size.0 - self.panel() - self.width) / 2.0).round()
    }
    fn panel(&self) -> f32 {
        if self.menu { PANEL } else { 0.0 }
    }
    fn top_of(&self, block: usize) -> f32 {
        4.0 + self.heights[..block].iter().sum::<f32>()
    }
    // The section being read.
    fn section(&self) -> Option<usize> {
        let (mut y, mut next, mut found) = (4.0, 0, None);
        for (i, height) in self.heights.iter().enumerate() {
            while next < self.sections.len() && self.sections[next].block == i {
                if y > self.scroll.at + 24.0 {
                    return found.or(Some(0));
                }
                found = Some(next);
                next += 1;
            }
            y += height;
        }
        found
    }
    fn go(&mut self, section: usize) {
        if let Some(s) = self.sections.get(section) {
            let top = self.top_of(s.block);
            self.scroll.total = self.total();
            self.scroll.at = (top - 6.0).clamp(0.0, self.scroll.max()).round();
            self.follow = true;
        }
    }
    fn entry_at(&self, p: Point) -> Option<usize> {
        let i = ((p.1 - 8.0 + self.menu_scroll.at) / ENTRY).floor();
        (self.menu && p.0 < PANEL - 10.0 && p.1 > 0.0 && i >= 0.0 && (i as usize) < self.sections.len()).then_some(i as usize)
    }
    fn draw_menu(&mut self, c: &Ctx) {
        let (b, f) = (c.brushes, &c.env.formats);
        let current = self.section();
        if std::mem::take(&mut self.follow) {
            if let Some(at) = current {
                let y = 8.0 + at as f32 * ENTRY;
                if y < self.menu_scroll.at || y + ENTRY > self.menu_scroll.at + self.size.1 {
                    self.menu_scroll.to(y - self.size.1 / 3.0);
                }
            }
        }
        c.fill(rect(0.0, 0.0, PANEL, c.size.1), &b.shade);
        c.fill(rect(PANEL - 1.0, 0.0, 1.0, c.size.1), &b.line);
        let least = self.sections.iter().map(|s| s.level).min().unwrap_or(0);
        for (i, s) in self.sections.iter().enumerate() {
            let y = 8.0 + i as f32 * ENTRY - self.menu_scroll.at;
            if y < -ENTRY || y > c.size.1 {
                continue;
            }
            if current == Some(i) || self.menu_hover == Some(i) {
                c.round(rect(8.0, y + 1.0, PANEL - 20.0, ENTRY - 2.0), 5.0, if current == Some(i) { &b.hover } else { &b.shade });
            }
            if current == Some(i) {
                c.round(rect(8.0, y + 8.0, 3.0, ENTRY - 16.0), 1.5, &b.accent);
            }
            let x = 20.0 + (s.level - least).min(5) as f32 * 14.0;
            c.text(&s.name, if s.level == least { &f.bold } else { &f.body }, rect(x, y, PANEL - 18.0 - x, ENTRY), if current == Some(i) { &b.text } else { &b.faint });
        }
        self.menu_scroll.draw_vertical(c, PANEL - 3.0, 0.0, c.size.1);
    }
    fn total(&self) -> f32 {
        self.heights.iter().sum::<f32>() + 28.0
    }
    fn layout(&self, env: &Env, spans: &[Span], width: f32, size: f32, align: Align, mono: bool, bold: bool) -> Result<(IDWriteTextLayout, Vec<(u32, u32)>)> {
        unsafe {
            let family = if mono { w!("Consolas") } else { w!("Segoe UI") };
            let format = env.write.CreateTextFormat(family, None, if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL }, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("es"))?;
            if !mono {
                let line = (size * 1.5).round();
                format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line * 0.76)?;
            }
            format.SetTextAlignment(match align { Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER, Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING, Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING })?;
            let text: Vec<u16> = joined(spans).encode_utf16().collect();
            let layout = env.write.CreateTextLayout(&text, &format, width.max(8.0), 1e6)?;
            let (mut at, mut links) = (0, vec![]);
            for span in spans {
                let range = DWRITE_TEXT_RANGE { startPosition: at, length: u16len(&span.text) };
                at += range.length;
                if span.bold && !bold {
                    layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range)?;
                }
                if span.italic {
                    layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
                }
                if span.underline {
                    layout.SetUnderline(true, range)?;
                }
                if span.strike {
                    layout.SetStrikethrough(true, range)?;
                }
                if span.code && !mono {
                    layout.SetFontFamilyName(w!("Consolas"), range)?;
                    layout.SetFontSize(size - 1.0, range)?;
                }
                if span.link {
                    links.push((range.startPosition, range.length));
                }
            }
            Ok((layout, links))
        }
    }
    fn unit(&self, env: &Env, spans: &[Span], x: f32, y: f32, width: f32, size: f32, align: Align, mono: bool, bold: bool) -> Result<Unit> {
        let (layout, links) = self.layout(env, spans, width, size, align, mono, bold)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m)? };
        Ok(Unit { layout, x, y, width, height: m.height, links, opacity: false })
    }
    fn lay(&mut self, i: usize, env: &Env) -> Result<()> {
        if self.laid.contains_key(&i) {
            return Ok(());
        }
        let file = self.file.clone();
        let block = &file.blocks[i];
        let w = self.width;
        let laid = match block.kind {
            Kind::Heading => {
                let size = [27.0, 22.0, 18.5, 16.5, 15.0, 15.0][block.level.clamp(1, 6) - 1];
                let top = if i == 0 { 4.0 } else { 18.0 };
                let unit = self.unit(env, &block.spans, 0.0, top, w, size, block.align, false, true)?;
                Laid { height: top + unit.height + 8.0, units: vec![unit] }
            }
            Kind::Item => {
                let x = 6.0 + block.level as f32 * 24.0;
                let mark = block.marker.chars().filter(|c| *c != '\u{FE0E}').count() as f32 * 7.4;
                let x2 = x + mark.max(16.0) + 8.0;
                let unit = self.unit(env, &block.spans, x2, 2.0, w - x2, 14.5, Align::Left, false, false)?;
                Laid { height: unit.height + 6.0, units: vec![unit] }
            }
            Kind::Code => {
                let unit = self.unit(env, &block.spans, 14.0, 14.0, w - 28.0, 13.0, Align::Left, true, false)?;
                Laid { height: unit.height + 34.0, units: vec![unit] }
            }
            Kind::Plain => {
                let unit = self.unit(env, &block.spans, 0.0, 0.0, w, 13.0, Align::Left, true, false)?;
                Laid { height: unit.height, units: vec![unit] }
            }
            Kind::Quote => {
                let x = (block.level.max(1) - 1) as f32 * 18.0 + 17.0;
                let mut unit = self.unit(env, &block.spans, x, 4.0, w - x, 14.5, Align::Left, false, false)?;
                unit.opacity = true;
                Laid { height: unit.height + 12.0, units: vec![unit] }
            }
            Kind::Rule => Laid { height: 25.0, units: vec![] },
            Kind::Slide => Laid { height: if i == 0 { 30.0 } else { 48.0 }, units: vec![] },
            Kind::TableRow => {
                let first = i == 0 || file.blocks[i - 1].table != block.table;
                let last = file.blocks.get(i + 1).is_none_or(|b| b.table != block.table);
                let sum: f64 = block.weights.iter().sum();
                let top = if first { 6.0 } else { 0.0 };
                let (mut x, mut tall, mut units) = (0.0, 20.0f32, vec![]);
                for (c, weight) in block.weights.iter().enumerate() {
                    let wide = (w as f64 * weight / sum) as f32;
                    if let Some(spans) = block.cells.get(c) {
                        let unit = self.unit(env, spans, x + 8.0, top + 5.0, wide - 16.0, 13.5, Align::Left, false, block.header)?;
                        tall = tall.max(unit.height);
                        units.push(unit);
                    }
                    x += wide;
                }
                Laid { height: top + tall + 11.0 + if last { 12.0 } else { 0.0 }, units }
            }
            Kind::Picture => {
                self.ask_picture(i, env);
                let height = match self.pictures.get(&i) {
                    Some(None) => 0.0,
                    _ => self.picture_size(i, env).1 + 18.0,
                };
                Laid { height, units: vec![] }
            }
            Kind::Paragraph => {
                let unit = self.unit(env, &block.spans, 0.0, 2.0, w, 14.5, block.align, false, false)?;
                Laid { height: unit.height + 10.0, units: vec![unit] }
            }
        };
        self.heights[i] = laid.height;
        self.known[i] = true;
        self.laid.insert(i, laid);
        Ok(())
    }
    fn picture_size(&self, i: usize, env: &Env) -> Size {
        let stated = self.file.blocks[i].size;
        let natural = if stated.0 > 0.0 && stated.1 > 0.0 {
            (stated.0 as f32, stated.1 as f32)
        } else if let Some(Some(art)) = self.pictures.get(&i) {
            (art.pixels.width as f32 / env.scale, art.pixels.height as f32 / env.scale)
        } else {
            return (self.width, 200.0);
        };
        let fit = (self.width / natural.0).min(900.0 / natural.1).min(1.0);
        (natural.0 * fit, natural.1 * fit)
    }
    fn ask_picture(&mut self, i: usize, env: &Env) {
        if !self.asked.insert(i) {
            return;
        }
        let Some(picture) = self.file.blocks[i].picture.clone() else { return };
        let (path, version) = (self.file.path.clone(), env.version);
        let stated = self.file.blocks[i].size;
        let limit = if stated.0 > 0.0 { ((stated.0 as f32).min(self.width), (stated.1 as f32).min(900.0)) } else { (self.width, 900.0) };
        let limit = ((limit.0 * env.scale) as u32 + 1, (limit.1 * env.scale) as u32 + 1);
        view::worker(move || {
            let pixels = Document::picture_bytes(&path, &picture).and_then(|bytes| load::picture_from(&bytes, limit).ok());
            view::deliver(version, Decoded(i, pixels));
        });
    }
    // Blocks on screen with their tops, laid out. Measuring one that begins above
    // the screen keeps what is being read in its place.
    fn visible(&mut self, env: &Env, extra: f32) -> Result<Vec<(usize, f32)>> {
        let mut result = vec![];
        let mut y = 4.0;
        let mut i = 0;
        while i < self.heights.len() && y < self.scroll.at + self.size.1 + extra {
            if y + self.heights[i] >= self.scroll.at - extra {
                let before = self.heights[i];
                let was = self.known[i];
                self.lay(i, env)?;
                if !was && y < self.scroll.at && before != self.heights[i] {
                    let end = y + before <= self.scroll.at;
                    if end {
                        self.scroll.at += self.heights[i] - before;
                    }
                }
                result.push((i, y));
            }
            y += self.heights[i];
            i += 1;
        }
        self.scroll.total = self.total();
        self.scroll.at = self.scroll.at.clamp(0.0, self.scroll.max());
        if self.laid.len() > 400 {
            let keep: HashSet<usize> = result.iter().map(|r| r.0).collect();
            self.laid.retain(|k, _| keep.contains(k));
        }
        Ok(result)
    }
    // Text under a point of the content, or the nearest one.
    fn locate(&mut self, p: Point, env: &Env) -> Option<(usize, u32)> {
        let rows = self.visible(env, 0.0).ok()?;
        let (x, y) = (p.0 - self.left(), p.1 + self.scroll.at);
        let outside = |at: f32, size: f32| if at < 0.0 { -at } else if at > size { at - size } else { 0.0 };
        let mut best: Option<(f32, f32, usize, usize, f32)> = None;
        for (block, top) in rows {
            for (u, unit) in self.laid.get(&block)?.units.iter().enumerate() {
                let (down, across) = (outside(y - top - unit.y, unit.height), outside(x - unit.x, unit.width));
                if best.is_none_or(|b| down < b.0 || down == b.0 && across < b.1) {
                    best = Some((down, across, block, u, top));
                }
            }
        }
        let (_, _, block, u, top) = best?;
        let number = self.first_unit[block] + u;
        let unit = &self.laid[&block].units[u];
        let local = (x - unit.x, y - top - unit.y);
        if local.1 < -24.0 {
            return Some((number, 0));
        }
        if local.1 > unit.height + 24.0 {
            return Some((number, self.length(number)));
        }
        let (mut trailing, mut within, mut m) = (Default::default(), Default::default(), DWRITE_HIT_TEST_METRICS::default());
        unsafe { unit.layout.HitTestPoint(local.0, local.1.clamp(1.0, (unit.height - 1.0).max(1.0)), &mut trailing, &mut within, &mut m).ok()? };
        Some((number, (m.textPosition + if windows::Win32::Foundation::BOOL::as_bool(trailing) { m.length } else { 0 }).min(self.length(number))))
    }
    fn range(&self) -> Option<((usize, u32), (usize, u32))> {
        let (a, b) = (self.anchor?, self.end?);
        if a == b { None } else { Some(if a < b { (a, b) } else { (b, a) }) }
    }
    fn part(&self, unit: usize) -> Option<(u32, u32)> {
        let (first, last) = self.range()?;
        if unit < first.0 || unit > last.0 {
            return None;
        }
        let length = self.length(unit);
        Some((if unit == first.0 { first.1.min(length) } else { 0 }, if unit == last.0 { last.1.min(length) } else { length }))
    }
    fn word(&mut self, at: (usize, u32)) {
        let text: Vec<u16> = joined(self.spans(at.0)).encode_utf16().collect();
        let letter = |i: i64| i >= 0 && text.get(i as usize).is_some_and(|c| char::from_u32(*c as u32).is_none_or(|c| c.is_alphanumeric() || "_'-".contains(c)));
        let mut center = at.1 as i64;
        if !letter(center) {
            center -= 1;
        }
        if !letter(center) {
            return;
        }
        let (mut first, mut last) = (center, center + 1);
        while letter(first - 1) {
            first -= 1;
        }
        while letter(last) {
            last += 1;
        }
        self.anchor = Some((at.0, first as u32));
        self.end = Some((at.0, last as u32));
    }
}
// Titles and headings, or slides.
fn sections(file: &Document) -> Vec<Section> {
    let mut list = vec![];
    for (i, block) in file.blocks.iter().enumerate() {
        match block.kind {
            Kind::Slide => {
                // With its own title, when it has one.
                let title = file.blocks[i + 1..].iter().take_while(|b| b.kind != Kind::Slide).find(|b| b.kind == Kind::Heading).map(|b| joined(&b.spans));
                let name = title.map_or_else(|| block.marker.clone(), |t| format!("{}. {}", block.marker.trim_start_matches("Diapositiva "), t));
                list.push(Section { block: i, level: 1, name });
            }
            Kind::Heading if file.slides == 0 => list.push(Section { block: i, level: if block.title { 0 } else { block.level }, name: joined(&block.spans) }),
            _ => {}
        }
    }
    // Deep headings only when there is little else.
    if list.len() > 400 {
        list.retain(|s| s.level <= 3);
    }
    for s in &mut list {
        s.name = s.name.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    list
}
fn estimate(block: &Block) -> f32 {
    let length: usize = block.spans.iter().map(|s| s.text.len()).sum();
    match block.kind {
        Kind::Picture => (block.size.1 as f32).clamp(if block.size.1 > 0.0 { 1.0 } else { 220.0 }, 500.0) + 18.0,
        Kind::Heading => 46.0,
        Kind::TableRow => 32.0,
        Kind::Slide => 48.0,
        Kind::Rule => 25.0,
        Kind::Plain => block.spans.first().map_or(1.0, |s| s.text.split('\n').map(|l| 1.0 + (l.len() / 115) as f32).sum::<f32>()) * 15.3,
        Kind::Code => block.spans.first().map_or(1, |s| s.text.matches('\n').count() + 1) as f32 * 15.3 + 34.0,
        _ => (length.max(1) as f32 / 110.0).ceil() * 22.0 + 10.0,
    }
}
impl Body for DocView {
    fn wish(&mut self, limit: Size, env: &Env) -> Size {
        let width = (880.0 + self.panel()).min(limit.0);
        let column = COLUMN.min(width - self.panel() - 56.0);
        if column != self.width {
            self.width = column;
            self.laid.clear();
        }
        // Short documents are measured: their window fits them.
        let mut total = 28.0;
        for i in 0..self.heights.len() {
            if i < 60 {
                let _ = self.lay(i, env);
            }
            total += self.heights[i];
            if total > 2000.0 {
                break;
            }
        }
        let most = if self.plain { 680f32.min(limit.1) } else { limit.1 };
        (width, total.clamp(160f32.min(limit.1), most))
    }
    fn resize(&mut self, size: Size, _env: &Env) {
        let width = COLUMN.min(size.0 - self.panel() - 56.0).max(120.0);
        self.menu_scroll.view = size.1;
        self.menu_scroll.total = self.sections.len() as f32 * ENTRY + 16.0;
        self.menu_scroll.clamp();
        if width != self.width {
            self.width = width;
            self.laid.clear();
            self.known.fill(false);
        }
        self.size = size;
        self.scroll.view = size.1;
        self.scroll.total = self.total();
        self.scroll.clamp();
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        let rows = self.visible(c.env, 60.0)?;
        let left = self.left();
        let (b, f) = (c.brushes, &c.env.formats);
        let file = self.file.clone();
        for (i, top) in rows {
            let y = top - self.scroll.at;
            let block = &file.blocks[i];
            let height = self.heights[i];
            let w = self.width;
            match block.kind {
                Kind::Code => c.round(rect(left, y + 4.0, w, height - 14.0), 6.0, &b.shade),
                Kind::Quote => c.fill(rect(left + (block.level.max(1) - 1) as f32 * 18.0, y + 2.0, 3.0, height - 8.0), &b.strong),
                Kind::Rule => c.fill(rect(left, c.snap(y + 12.0), w, 1.0), &b.strong),
                Kind::Slide => {
                    if i > 0 {
                        c.fill(rect(left, c.snap(y + 18.0), w, 1.0), &b.strong);
                    }
                    c.text(&block.marker, &f.body, rect(left, y + height - 28.0, w, 26.0), &b.faint);
                }
                Kind::Item => {
                    let x = left + 6.0 + block.level as f32 * 24.0;
                    c.sign(&block.marker, &f.body, rect(x, y + 2.0, 120.0, 22.0), &b.faint);
                }
                Kind::TableRow => {
                    let first = i == 0 || file.blocks[i - 1].table != block.table;
                    let last = file.blocks.get(i + 1).is_none_or(|n| n.table != block.table);
                    let y0 = c.snap(y + if first { 6.0 } else { 0.0 });
                    let y1 = c.snap(y + height - if last { 12.0 } else { 0.0 });
                    if block.header {
                        c.fill(rect(left, y0, w, y1 - y0), &b.shade);
                    }
                    if first {
                        c.fill(rect(left, y0, w, 1.0), &b.strong);
                    }
                    c.fill(rect(left, y1 - 1.0, w, 1.0), &b.strong);
                    let sum: f64 = block.weights.iter().sum();
                    let mut x = 0f64;
                    c.fill(rect(left, y0, 1.0, y1 - y0), &b.strong);
                    for weight in &block.weights {
                        x += w as f64 * weight / sum;
                        c.fill(rect(c.snap(left + x as f32) - 1.0, y0, 1.0, y1 - y0), &b.strong);
                    }
                }
                Kind::Picture => {
                    let size = self.picture_size(i, c.env);
                    if let Some(Some(art)) = self.pictures.get_mut(&i) {
                        let x = match block.align { Align::Left => 0.0, Align::Center => (w - size.0) / 2.0, Align::Right => w - size.0 };
                        c.picture(art, rect(c.snap(left + x), c.snap(y + 6.0), size.0, size.1))?;
                    }
                }
                _ => {}
            }
            let Some(laid) = self.laid.get(&i) else { continue };
            for (u, unit) in laid.units.iter().enumerate() {
                let (x, y) = (c.snap(left + unit.x), c.snap(y + unit.y));
                if let Some((from, to)) = self.part(self.first_unit[i] + u).filter(|(a, b)| a < b) {
                    unsafe {
                        let mut count = 0;
                        let _ = unit.layout.HitTestTextRange(from, to - from, x, y, None, &mut count);
                        let mut boxes = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                        if count > 0 && unit.layout.HitTestTextRange(from, to - from, x, y, Some(&mut boxes), &mut count).is_ok() {
                            for m in boxes {
                                c.fill(rect(m.left, m.top, m.width.max(3.0), m.height), &b.select);
                            }
                        }
                    }
                }
                for (start, length) in &unit.links {
                    unsafe { unit.layout.SetDrawingEffect(&b.link, DWRITE_TEXT_RANGE { startPosition: *start, length: *length })? };
                }
                c.layout(&unit.layout, x, y, if unit.opacity { &b.faint } else { &b.text });
            }
        }
        self.scroll.draw_vertical(c, c.size.0 - 3.0, 0.0, c.size.1);
        if self.menu {
            self.draw_menu(c);
        }
        Ok(())
    }
    fn mouse(&mut self, event: Mouse, p: Point, env: &Env) -> Do {
        if self.menu && !self.dragging && !self.scroll.held() && (p.0 < PANEL || self.menu_scroll.held() || self.menu_pressed || event == Mouse::Leave) {
            let entry = if event == Mouse::Leave { None } else { self.entry_at(p) };
            return match event {
                Mouse::Wheel { turn, .. } => {
                    self.menu_scroll.by(-turn * 90.0);
                    self.menu_hover = entry;
                    Do::Redraw
                }
                Mouse::Down { .. } => {
                    self.menu_pressed = !(p.0 > PANEL - 12.0 && self.menu_scroll.down(p.1, self.size.1));
                    Do::Capture
                }
                Mouse::Move if self.menu_scroll.held() => {
                    self.menu_scroll.drag(p.1, self.size.1);
                    Do::Redraw
                }
                Mouse::Up => {
                    let bar = self.menu_scroll.release();
                    if std::mem::take(&mut self.menu_pressed) && !bar {
                        if let Some(i) = entry {
                            self.go(i);
                        }
                    }
                    Do::Redraw
                }
                _ => {
                    if entry != std::mem::replace(&mut self.menu_hover, entry) { Do::Redraw } else { Do::Nothing }
                }
            };
        }
        if self.menu_hover.take().is_some() && event == Mouse::Move && !self.dragging && !self.scroll.held() {
            return Do::Redraw;
        }
        match event {
            Mouse::Wheel { turn, .. } => {
                self.scroll.at = (self.scroll.at - turn * 96.0).clamp(0.0, self.scroll.max());
                self.follow = true;
                Do::Redraw
            }
            Mouse::Down { .. } if p.0 > self.size.0 - 12.0 => {
                if self.scroll.down(p.1, self.size.1) { Do::Capture } else { Do::Nothing }
            }
            Mouse::Move if self.scroll.held() => {
                self.scroll.drag(p.1, self.size.1);
                Do::Redraw
            }
            Mouse::Down { shift, double } => {
                let Some(at) = self.locate(p, env) else { return Do::Nothing };
                if double {
                    self.word(at);
                    return Do::Redraw;
                }
                if !shift || self.anchor.is_none() {
                    self.anchor = Some(at);
                }
                self.end = Some(at);
                self.dragging = true;
                self.last = p;
                Do::Capture
            }
            Mouse::Move if self.dragging => {
                self.last = p;
                let at = self.locate(p, env);
                if at.is_some() && at != self.end {
                    self.end = at;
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
    fn tick(&mut self, env: &Env) -> bool {
        if !self.dragging {
            return false;
        }
        let d = past(self.last.1, self.size.1);
        if d == 0.0 || !self.scroll.by(d) {
            return false;
        }
        if let Some(at) = self.locate(self.last, env) {
            self.end = Some(at);
        }
        true
    }
    fn receive(&mut self, data: Box<dyn Any>, _env: &Env) -> bool {
        let Ok(decoded) = data.downcast::<Decoded>() else { return false };
        let Decoded(i, pixels) = *decoded;
        self.pictures.insert(i, pixels.map(Art::new));
        self.laid.remove(&i);
        self.known[i] = false;
        true
    }
    fn detail(&self) -> String {
        match self.file.slides {
            0 => String::new(),
            1 => "1 diapositiva".into(),
            n => format!("{n} diapositivas"),
        }
    }
    fn menu(&self) -> Option<bool> {
        (self.sections.len() > 1).then_some(self.menu)
    }
    fn set_menu(&mut self, open: bool) {
        self.menu = open;
        self.menu_hover = None;
        self.follow = true;
    }
    fn turn(&mut self, direction: i32) {
        if let Some(at) = self.section() {
            let here = (self.top_of(self.sections[at].block) - 6.0 - self.scroll.at).abs() < 8.0;
            let next = if direction < 0 && !here { at as i32 } else { at as i32 + direction };
            self.go(next.clamp(0, self.sections.len() as i32 - 1) as usize);
        }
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
        if let Some(last) = self.units.len().checked_sub(1) {
            self.anchor = Some((0, 0));
            self.end = Some((last, self.length(last)));
        }
    }
    fn copy(&self) -> Option<String> {
        let (first, last) = self.range()?;
        let mut result = String::new();
        let mut block: Option<usize> = None;
        for unit in first.0..=last.0 {
            let (at, _) = self.units[unit];
            let this = &self.file.blocks[at];
            match block {
                Some(b) if b == at => result.push('\t'),
                Some(b) => {
                    result.push_str("\r\n");
                    for between in &self.file.blocks[b + 1..at] {
                        if between.kind == Kind::Slide {
                            result.push_str(&format!("\r\n{}\r\n", between.marker));
                        }
                    }
                }
                None => {}
            }
            block = Some(at);
            let text: Vec<u16> = joined(self.spans(unit)).encode_utf16().collect();
            let (from, to) = self.part(unit)?;
            if this.kind == Kind::Item && from == 0 && first.0 != last.0 && (unit > first.0 || to as usize == text.len()) {
                result.push_str(&"  ".repeat(this.level));
                result.push_str(&this.marker);
                result.push(' ');
            }
            let part = String::from_utf16_lossy(&text[from as usize..to as usize]);
            result.push_str(&if this.kind == Kind::TableRow { part.replace('\n', " ") } else { part.replace('\r', "").replace('\n', "\r\n") });
        }
        Some(result)
    }
    fn scroll(&self) -> f32 {
        self.scroll.at
    }
    fn set_scroll(&mut self, to: f32) {
        self.scroll.to(to);
    }
    fn lost(&mut self) {
        self.pictures.values_mut().flatten().for_each(Art::lost);
        // The layouts hold brushes of the old target.
        self.laid.clear();
    }
}
