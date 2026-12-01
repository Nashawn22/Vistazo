// A sheet with letters, row numbers and tabs. Only what is on screen is drawn.
use crate::tables::{Book, Cell, Rows, Sheet};
use crate::ui::*;
use std::sync::Arc;
use windows::core::Result;

const ROW: f32 = 26.0;
const HEAD: f32 = 26.0;
const FIELD: f32 = 34.0;
const TABS: f32 = 42.0;
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    Cells,
    Columns,
    Rows,
}
pub struct TableView {
    book: Arc<Book>,
    sheet: Arc<Sheet>,
    waiting: Option<(usize, Arc<Sheet>)>,
    current: usize,
    edges: Vec<f32>,
    rows: usize,
    complete: bool,
    x: Scroller,
    y: Scroller,
    size: Size,
    selected: Option<((usize, usize), (usize, usize))>,
    drag: Drag,
    last: Point,
    tab_areas: Vec<(f32, f32)>,
    tab_offset: f32,
    hover_tab: Option<usize>,
    hover_arrow: i32,
    show_tab: bool, // bring the current tab into sight
    ticks: u32,
}
impl TableView {
    pub fn new(book: Arc<Book>, sheet: Arc<Sheet>) -> TableView {
        let mut view = TableView { book, sheet, waiting: None, current: 0, edges: vec![0.0], rows: 0, complete: false, x: Scroller::default(), y: Scroller::default(), size: (0.0, 0.0), selected: None, drag: Drag::None, last: (0.0, 0.0), tab_areas: vec![], tab_offset: 0.0, hover_tab: None, hover_arrow: 0, show_tab: true, ticks: 0 };
        view.measure();
        view
    }
    fn gutter(&self) -> f32 {
        (self.rows.to_string().len() as f32 * 8.0 + 20.0).max(40.0)
    }
    fn foot(&self) -> f32 {
        if self.book.names.len() > 1 { TABS } else { 0.0 }
    }
    // The grid, without letters and numbers.
    fn area(&self) -> (f32, f32, f32, f32) {
        (self.gutter(), FIELD + HEAD, self.size.0 - self.gutter(), self.size.1 - FIELD - HEAD - self.foot())
    }
    fn measure(&mut self) {
        let data = self.sheet.rows_now();
        self.rows = data.rows.len();
        self.complete = data.complete;
        let columns = data.columns.max(1);
        if self.edges.len() - 1 < columns {
            let mut longest = vec![0usize; columns];
            for row in data.rows.iter().take(200) {
                for (c, cell) in row.iter().enumerate() {
                    let line = first_line(&cell.text);
                    // Capitals are wider than other letters.
                    let units = line.chars().count() + line.chars().take(60).filter(|c| c.is_uppercase()).count() / 3;
                    longest[c] = longest[c].max(units.min(60) + usize::from(cell.bold));
                }
            }
            for c in self.edges.len() - 1..columns {
                let width = data.widths.get(&c).copied().unwrap_or_else(|| (longest[c] as f64 * 7.4 + 18.0).clamp(56.0, 340.0));
                let last = *self.edges.last().unwrap();
                self.edges.push(last + width.clamp(0.0, 600.0).round() as f32);
            }
        }
        drop(data);
        let (_, _, w, h) = self.area();
        self.x.total = self.edges.last().unwrap() + 14.0;
        self.y.total = self.rows as f32 * ROW + 14.0;
        (self.x.view, self.y.view) = (w.max(1.0), h.max(1.0));
        self.x.clamp();
        self.y.clamp();
    }
    fn column_at(&self, x: f32) -> usize {
        self.edges.partition_point(|e| *e <= x).saturating_sub(1).min(self.edges.len().saturating_sub(2))
    }
    fn cell_at(&self, p: Point, drag: Drag) -> (usize, usize) {
        let (left, top, ..) = self.area();
        let row = if drag == Drag::Columns { 0 } else { ((p.1 - top + self.y.at).max(0.0) / ROW) as usize };
        let column = if drag == Drag::Rows { 0 } else { self.column_at((p.0 - left + self.x.at).max(0.0)) };
        (row.min(self.rows.saturating_sub(1)), column)
    }
    fn extend(&mut self, p: Point) {
        let cell = self.cell_at(p, self.drag);
        let Some((start, _)) = self.selected else { return };
        let end = match self.drag {
            Drag::Columns => (self.rows.saturating_sub(1), cell.1),
            Drag::Rows => (cell.0, self.edges.len() - 2),
            _ => cell,
        };
        self.selected = Some((start, end));
    }
    fn span(&self) -> Option<(usize, usize, usize, usize)> {
        let (a, b) = self.selected?;
        Some((a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)))
    }
    fn cell(data: &Rows, row: usize, column: usize) -> Option<&Cell> {
        data.rows.get(row)?.get(column)
    }
    fn open(&mut self, index: usize) {
        if index != self.current {
            let sheet = self.book.load(index);
            let waiting = sheet.clone();
            self.waiting = Some((index, sheet));
            self.show_tab = true;
            // Shown as soon as its first rows are there.
            std::thread::spawn(move || {
                let _ = waiting.wait();
            });
        }
    }
    fn tab_widths(&self) -> Vec<f32> {
        self.book.names.iter().map(|n| (n.chars().count() as f32 * 7.4 + 22.0).clamp(44.0, 260.0)).collect()
    }
    fn tabs_total(&self) -> f32 {
        self.tab_widths().iter().map(|w| w + 4.0).sum::<f32>() + 12.0
    }
    // Two arrows, when the tabs do not fit.
    fn arrows(&self) -> f32 {
        if self.foot() > 0.0 && self.tabs_total() > self.size.0 { 72.0 } else { 0.0 }
    }
    fn slide(&mut self, d: f32) {
        let most = (self.tabs_total() - (self.size.0 - self.arrows())).max(0.0);
        self.tab_offset = (self.tab_offset + d).clamp(0.0, most);
    }
    fn arrow_at(&self, p: Point) -> i32 {
        let left = self.size.0 - self.arrows();
        if self.arrows() == 0.0 || p.1 < self.size.1 - TABS || p.0 < left { 0 } else if p.0 < left + 36.0 { -1 } else { 1 }
    }
    fn tab_at(&self, p: Point) -> Option<usize> {
        if self.foot() == 0.0 || p.1 < self.size.1 - TABS || p.0 > self.size.0 - self.arrows() {
            return None;
        }
        self.tab_areas.iter().position(|(x, w)| p.0 >= *x && p.0 < x + w)
    }
}
fn first_line(text: &str) -> &str {
    text.split(['\n', '\r']).next().unwrap_or("")
}
fn letters(column: usize) -> String {
    let (mut name, mut value) = (String::new(), column + 1);
    while value > 0 {
        name.insert(0, (b'A' + ((value - 1) % 26) as u8) as char);
        value = (value - 1) / 26;
    }
    name
}
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    digits.chars().enumerate().flat_map(|(i, c)| (i > 0 && (digits.len() - i) % 3 == 0).then_some('.').into_iter().chain([c])).collect()
}
impl Drop for TableView {
    fn drop(&mut self) {
        self.sheet.stop();
        if let Some((_, sheet)) = &self.waiting {
            sheet.stop();
        }
    }
}
impl Body for TableView {
    fn wish(&mut self, limit: Size, _env: &Env) -> Size {
        let width = self.gutter() + self.edges.last().unwrap() + 20.0;
        let height = FIELD + HEAD + self.rows as f32 * ROW + 14.0 + self.foot();
        (width.clamp(720f32.min(limit.0), limit.0), height.clamp(360f32.min(limit.1), 680f32.min(limit.1)))
    }
    fn resize(&mut self, size: Size, _env: &Env) {
        self.size = size;
        self.measure();
    }
    fn draw(&mut self, c: &Ctx) -> Result<()> {
        let (w, h) = c.size;
        let (b, f) = (c.brushes, &c.env.formats);
        let (left, top, gw, gh) = self.area();
        let data = self.sheet.rows_now();
        // The cell that is selected, in full.
        let (place, value, quiet) = match self.span() {
            None => (String::new(), if self.rows == 0 && self.complete { "Hoja vacía".to_owned() } else { "Haz clic en una celda o arrastra para seleccionar".to_owned() }, true),
            Some((t, l, bo, r)) if (t, l) == (bo, r) => (format!("{}{}", letters(l), t + 1), Self::cell(&data, t, l).map(|c| c.text.chars().take(600).collect::<String>().replace(['\r', '\n'], " ⏎ ").replace(" ⏎  ⏎ ", " ⏎ ")).unwrap_or_default(), false),
            Some((t, l, bo, r)) => (format!("{}{}:{}{}", letters(l), t + 1, letters(r), bo + 1), format!("{} celdas seleccionadas", thousands((bo - t + 1) * (r - l + 1))), true),
        };
        c.text(&place, &f.body, rect(14.0, 0.0, 110.0, FIELD), &b.faint);
        c.text(&value, &f.body, rect(if place.len() > 5 { 130.0 } else { 77.0 }, 0.0, w - 140.0, FIELD), if quiet { &b.faint } else { &b.text });
        c.fill(rect(0.0, FIELD - 1.0, w, 1.0), &b.line);
        let (columns, rows) = (self.edges.len() - 1, self.rows);
        let first_row = (self.y.at / ROW) as usize;
        let last_row = (((self.y.at + gh) / ROW) as usize + 1).min(rows);
        let first_column = self.column_at(self.x.at);
        let last_column = self.column_at(self.x.at + gw);
        c.clip(rect(left, top, gw, gh), || {
            let x_of = |i: usize| left + self.edges[i] - self.x.at;
            let y_of = |i: usize| top + i as f32 * ROW - self.y.at;
            let (right, bottom) = (x_of(columns).min(left + gw), y_of(rows).min(top + gh));
            for r in first_row..=last_row {
                c.fill(rect(left, c.snap(y_of(r)), right - left, 1.0), &b.line);
            }
            for col in first_column..=last_column + 1 {
                c.fill(rect(c.snap(x_of(col)), top, 1.0, bottom - top), &b.line);
            }
            for r in first_row..last_row {
                let Some(row) = data.rows.get(r) else { continue };
                // Long text that starts off screen still reaches into it.
                let from = (first_column.saturating_sub(12)..first_column.min(row.len())).rev().find(|i| !row[*i].text.is_empty()).unwrap_or(first_column);
                for col in from..(last_column + 1).min(row.len()) {
                    let cell = &row[col];
                    if cell.text.is_empty() || self.edges[col + 1] <= self.edges[col] {
                        continue;
                    }
                    let mut width = self.edges[col + 1] - self.edges[col];
                    // As in a spreadsheet: text runs over the empty cells that follow.
                    if !cell.right {
                        let mut next = col + 1;
                        while next < columns && width < 900.0 && row.get(next).is_none_or(|n| n.text.is_empty()) {
                            width += self.edges[next + 1] - self.edges[next];
                            next += 1;
                        }
                    }
                    let line: String = first_line(&cell.text).chars().take(200).collect();
                    let format = if cell.right { &f.number } else if cell.bold { &f.bold } else { &f.body };
                    c.text(&line, format, rect(x_of(col) + 7.0, y_of(r), width - 14.0, ROW), &b.text);
                }
            }
            if let Some((t, l, bo, r)) = self.span() {
                // Only the part on screen: a whole column can be very tall.
                let (y0, y1) = (y_of(t).max(top - 8.0), y_of(bo + 1).min(top + gh + 8.0));
                let (x0, x1) = (x_of(l).max(left - 8.0), x_of(r + 1).min(left + gw + 8.0));
                if y1 > y0 && x1 > x0 {
                    let area = rect(x0 + 0.5, y0 + 0.5, x1 - x0, y1 - y0);
                    c.fill(area, &b.hover);
                    c.outline(area, 2.0, &b.accent);
                }
            }
        });
        c.fill(rect(0.0, FIELD, w, HEAD), &b.shade);
        c.fill(rect(0.0, top, left, gh), &b.shade);
        c.clip(rect(left, FIELD, gw, HEAD), || {
            for col in first_column..=last_column {
                let width = self.edges[col + 1] - self.edges[col];
                if width > 0.0 {
                    c.text(&letters(col), &f.center, rect(left + self.edges[col] - self.x.at, FIELD, width, HEAD), &b.faint);
                }
            }
        });
        c.clip(rect(0.0, top, left, gh), || {
            for r in first_row..last_row {
                c.text(&(r + 1).to_string(), &f.center, rect(0.0, top + r as f32 * ROW - self.y.at, left - 2.0, ROW), &b.faint);
            }
        });
        c.fill(rect(0.0, top - 1.0, w, 1.0), &b.strong);
        c.fill(rect(left - 1.0, FIELD, 1.0, HEAD + gh), &b.strong);
        self.y.draw_vertical(c, w - 3.0, top, gh);
        self.x.draw_horizontal(c, left, top + gh - 3.0, gw - 10.0);
        if self.foot() > 0.0 {
            let y = h - TABS;
            c.fill(rect(0.0, y, w, 1.0), &b.line);
            let marked = self.waiting.as_ref().map_or(self.current, |w| w.0);
            let widths = self.tab_widths();
            let room = w - self.arrows();
            drop(data);
            if std::mem::take(&mut self.show_tab) {
                let start: f32 = 8.0 + widths[..marked].iter().map(|w| w + 4.0).sum::<f32>();
                if start - 8.0 < self.tab_offset {
                    self.tab_offset = start - 8.0;
                } else if start + widths[marked] + 8.0 > self.tab_offset + room {
                    self.tab_offset = start + widths[marked] + 8.0 - room;
                }
                self.slide(0.0);
            }
            let mut x = 8.0 - self.tab_offset;
            self.tab_areas.clear();
            c.clip(rect(0.0, y, room, TABS), || {
                for (i, name) in self.book.names.iter().enumerate() {
                    let width = widths[i];
                    self.tab_areas.push((x, width));
                    if i == marked || self.hover_tab == Some(i) {
                        c.round(rect(x, y + 6.0, width, TABS - 12.0), 4.0, if i == marked { &b.hover } else { &b.shade });
                    }
                    if i == marked {
                        c.round(rect(x + 10.0, y + TABS - 9.0, width - 20.0, 2.0), 1.0, &b.accent);
                    }
                    c.text(name, &f.center, rect(x + 4.0, y + 6.0, width - 8.0, TABS - 12.0), if i == marked { &b.text } else { &b.faint });
                    x += width + 4.0;
                }
            });
            if self.arrows() > 0.0 {
                c.fill(rect(room, y + 8.0, 1.0, TABS - 16.0), &b.line);
                for (side, glyph, x) in [(-1, "\u{E76B}", room + 4.0), (1, "\u{E76C}", room + 38.0)] {
                    if self.hover_arrow == side {
                        c.round(rect(x, y + 6.0, 30.0, TABS - 12.0), 4.0, &b.hover);
                    }
                    c.text(glyph, &f.glyph, rect(x, y + 6.0, 30.0, TABS - 12.0), &b.text);
                }
            }
        }
        Ok(())
    }
    fn mouse(&mut self, event: Mouse, p: Point, _env: &Env) -> Do {
        let (left, top, gw, gh) = self.area();
        match event {
            Mouse::Wheel { turn, sideways } => {
                if self.foot() > 0.0 && p.1 > self.size.1 - TABS {
                    self.slide(-turn * 90.0);
                    return Do::Redraw;
                }
                let moved = if sideways { self.x.by(-turn * 120.0) } else { self.y.by(-turn * ROW * 3.0) };
                if moved { Do::Redraw } else { Do::Nothing }
            }
            Mouse::Down { shift, .. } => {
                if let Some(tab) = self.tab_at(p) {
                    self.open(tab);
                    return Do::Redraw;
                }
                match self.arrow_at(p) {
                    0 => {}
                    side => {
                        self.slide(side as f32 * 180.0);
                        return Do::Redraw;
                    }
                }
                if p.1 >= top && p.1 < top + gh && p.0 > self.size.0 - 12.0 && self.y.down(p.1 - top, gh) {
                    return Do::Capture;
                }
                if p.1 > top + gh - 12.0 && p.1 < top + gh && p.0 > left && self.x.down(p.0 - left, gw - 10.0) {
                    return Do::Capture;
                }
                if self.rows == 0 || p.1 < FIELD || p.1 > top + gh {
                    return Do::Nothing;
                }
                if p.0 < left && p.1 < top {
                    self.select_all();
                    return Do::Redraw;
                }
                let drag = if p.1 < top { Drag::Columns } else if p.0 < left { Drag::Rows } else { Drag::Cells };
                let outside = p.0 - left + self.x.at > *self.edges.last().unwrap() && drag != Drag::Rows || p.1 - top + self.y.at > self.rows as f32 * ROW && drag != Drag::Columns;
                if outside {
                    self.selected = None;
                    return Do::Redraw;
                }
                let cell = self.cell_at(p, drag);
                let start = match (shift, self.selected, drag) {
                    (true, Some((start, _)), _) => start,
                    (_, _, Drag::Columns) => (0, cell.1),
                    (_, _, Drag::Rows) => (cell.0, 0),
                    _ => cell,
                };
                self.selected = Some((start, start));
                self.drag = drag;
                self.last = p;
                self.extend(p);
                Do::Capture
            }
            Mouse::Move => {
                if self.y.held() {
                    self.y.drag(p.1 - top, gh);
                    return Do::Redraw;
                }
                if self.x.held() {
                    self.x.drag(p.0 - left, gw - 10.0);
                    return Do::Redraw;
                }
                if self.drag != Drag::None {
                    self.last = p;
                    let before = self.selected;
                    self.extend(p);
                    return if before != self.selected { Do::Redraw } else { Do::Nothing };
                }
                let arrow = self.arrow_at(p);
                let tab = self.tab_at(p);
                if arrow != std::mem::replace(&mut self.hover_arrow, arrow) {
                    self.hover_tab = tab;
                    return Do::Redraw;
                }
                if tab != std::mem::replace(&mut self.hover_tab, tab) { Do::Redraw } else { Do::Nothing }
            }
            Mouse::Leave => {
                if self.hover_tab.take().is_some() | (std::mem::take(&mut self.hover_arrow) != 0) { Do::Redraw } else { Do::Nothing }
            }
            Mouse::Up => {
                let bars = self.x.release() | self.y.release();
                if bars || std::mem::replace(&mut self.drag, Drag::None) != Drag::None { Do::Redraw } else { Do::Nothing }
            }
        }
    }
    fn tick(&mut self, _env: &Env) -> bool {
        let mut redraw = false;
        if self.drag != Drag::None {
            let (left, top, gw, gh) = self.area();
            let (dx, dy) = (if self.drag == Drag::Rows { 0.0 } else { past(self.last.0 - left, gw) }, if self.drag == Drag::Columns { 0.0 } else { past(self.last.1 - top, gh) });
            if dx != 0.0 && self.x.by(dx) | false || dy != 0.0 && self.y.by(dy) {
                self.extend(self.last);
                redraw = true;
            }
        }
        if let Some((index, sheet)) = &self.waiting {
            let data = sheet.rows_now();
            if data.complete || data.rows.len() >= 400 {
                let (index, next) = (*index, sheet.clone());
                drop(data);
                self.sheet.stop();
                self.sheet = next;
                self.current = index;
                self.waiting = None;
                self.edges = vec![0.0];
                self.selected = None;
                (self.x.at, self.y.at) = (0.0, 0.0);
                self.measure();
                redraw = true;
            }
        }
        // Long sheets keep growing while they are read.
        self.ticks += 1;
        if !self.complete && self.ticks % 8 == 0 {
            self.measure();
            redraw = true;
        }
        redraw
    }
    fn detail(&self) -> String {
        let mut parts = vec![];
        if self.book.names.len() > 1 {
            parts.push(format!("{} hojas", self.book.names.len()));
        }
        let data = self.sheet.rows_now();
        if data.complete {
            parts.push(if data.rows.len() == 1 { "1 fila".into() } else { format!("{}{} filas", if data.truncated { "primeras " } else { "" }, thousands(data.rows.len())) });
            parts.push(if data.columns == 1 { "1 columna".into() } else { format!("{} columnas", data.columns) });
        }
        parts.join(" · ")
    }
    fn turn(&mut self, direction: i32) {
        let from = self.waiting.as_ref().map_or(self.current, |w| w.0) as i32;
        let next = (from + direction).clamp(0, self.book.names.len() as i32 - 1) as usize;
        if next as i32 != from {
            self.open(next);
        }
    }
    fn can_maximize(&self) -> bool {
        true
    }
    fn can_select(&self) -> bool {
        true
    }
    fn can_copy(&self) -> bool {
        match self.span() {
            Some((t, l, b, r)) if (t, l) == (b, r) => Self::cell(&self.sheet.rows_now(), t, l).is_some_and(|c| !c.text.is_empty()),
            other => other.is_some(),
        }
    }
    fn select_all(&mut self) {
        if self.rows > 0 {
            self.selected = Some(((0, 0), (self.rows - 1, self.edges.len() - 2)));
        }
    }
    fn copy(&self) -> Option<String> {
        let (t, l, b, r) = self.span()?;
        let data = self.sheet.rows_now();
        if (t, l) == (b, r) {
            return Self::cell(&data, t, l).map(|c| c.text.clone());
        }
        // Tabs between cells: pastes as cells in Excel and as columns anywhere else.
        let mut result = String::new();
        for row in t..=b {
            if row > t {
                result.push_str("\r\n");
            }
            for column in l..=r {
                if column > l {
                    result.push('\t');
                }
                let text = Self::cell(&data, row, column).map_or("", |c| &c.text);
                if text.contains(['\t', '\n', '\r', '"']) {
                    result.push_str(&format!("\"{}\"", text.replace('"', "\"\"")));
                } else {
                    result.push_str(text);
                }
            }
        }
        Some(result)
    }
    fn scroll(&self) -> f32 {
        self.y.at
    }
    fn set_scroll(&mut self, to: f32) {
        self.y.to(to);
    }
}
