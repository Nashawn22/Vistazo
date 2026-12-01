// Rows of a spreadsheet (.xlsx, .ods) or of a delimited text file.
// Only values are read: no formulas run, no links are followed, nothing is written.
use crate::numbers::{self, Moment};
use crate::package::{self, child, elements, named, value, Archive, Bad, Result};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use roxmltree::Document;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};

pub const MAX_ROWS: usize = 50000;
pub const MAX_COLUMNS: usize = 400;
const FIRST_ROWS: usize = 400;
const PART_LIMIT: u64 = 400 << 20;

#[derive(Clone, Default)]
pub struct Cell {
    pub text: String,
    pub right: bool,
    pub bold: bool,
}
#[derive(Default)]
pub struct Rows {
    pub rows: Vec<Vec<Cell>>,
    pub columns: usize,
    pub widths: HashMap<usize, f64>,
    pub truncated: bool,
    pub complete: bool,
    failed: bool,
}
#[derive(Default)]
pub struct Sheet {
    pub data: Mutex<Rows>,
    ready: Condvar,
    stop: AtomicBool,
}
impl Sheet {
    pub fn rows_now(&self) -> std::sync::MutexGuard<'_, Rows> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    // False once the sheet is full, or nobody wants it any more.
    fn add(&self, index: usize, row: Vec<Cell>) -> bool {
        let mut data = self.rows_now();
        if index >= MAX_ROWS {
            data.truncated = true;
            return false;
        }
        while data.rows.len() < index {
            data.rows.push(vec![]);
        }
        data.columns = data.columns.max(row.len());
        data.rows.push(row);
        if data.rows.len() == FIRST_ROWS {
            self.ready.notify_all();
        }
        !self.stop.load(Relaxed)
    }
    // Enough rows to fill the window, or the whole sheet when it is short.
    pub fn wait(&self) -> Result<()> {
        let mut data = self.rows_now();
        while !data.complete && data.rows.len() < FIRST_ROWS {
            data = self.ready.wait(data).unwrap_or_else(|e| e.into_inner());
        }
        if data.failed && data.rows.is_empty() { Err(Bad) } else { Ok(()) }
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Workbook,
    OpenDocument,
    Text,
}
pub struct Book {
    path: PathBuf,
    format: Format,
    pub names: Vec<String>,
    parts: Vec<String>,
    shared: Vec<String>,
    styles: Vec<(Option<String>, bool)>,
    from1904: bool,
}
impl Book {
    pub fn open(path: &Path) -> Result<Arc<Book>> {
        let kind = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let format = match kind.as_str() {
            "csv" | "tsv" | "tab" => Format::Text,
            "ods" | "ots" => Format::OpenDocument,
            _ => Format::Workbook,
        };
        let mut book = Book { path: path.into(), format, names: vec![], parts: vec![], shared: vec![], styles: vec![], from1904: false };
        match format {
            Format::Text => book.names.push(String::new()),
            Format::OpenDocument => book.open_document_names(&mut package::open(path)?)?,
            Format::Workbook => book.workbook(&mut package::open(path)?)?,
        }
        if book.names.is_empty() {
            return Err(Bad);
        }
        Ok(Arc::new(book))
    }
    pub fn load(self: &Arc<Self>, index: usize) -> Arc<Sheet> {
        let sheet = Arc::new(Sheet::default());
        let (book, data) = (self.clone(), sheet.clone());
        std::thread::spawn(move || {
            let read = std::panic::AssertUnwindSafe(|| match book.format {
                Format::Text => book.read_text(&data),
                Format::OpenDocument => book.read_open_document(index, &data),
                Format::Workbook => book.read_sheet(index, &data),
            });
            let result = std::panic::catch_unwind(read).unwrap_or(Err(Bad));
            let mut rows = data.rows_now();
            if result.is_err() {
                rows.failed = true;
                rows.truncated = true;
            }
            rows.complete = true;
            data.ready.notify_all();
        });
        sheet
    }

    // ---- .xlsx
    fn workbook(&mut self, zip: &mut Archive) -> Result<()> {
        let (part, links) = package::main_part(zip)?;
        let source = package::text(zip, &part).ok_or(Bad)?;
        let xml = Document::parse(&source).map_err(|_| Bad)?;
        let root = xml.root_element();
        self.from1904 = named(root, "workbookPr").next().and_then(|n| value(n, "date1904")).is_some_and(|v| v == "1" || v == "true");
        for sheet in named(root, "sheet") {
            if matches!(value(sheet, "state"), Some("hidden" | "veryHidden")) {
                continue;
            }
            if let Some(link) = value(sheet, "id").and_then(|id| links.get(id)) {
                if zip.by_name(&link.part).is_ok() {
                    self.names.push(value(sheet, "name").unwrap_or("").into());
                    self.parts.push(link.part.clone());
                }
            }
        }
        if let Some(link) = links.values().find(|l| l.kind.ends_with("/sharedStrings")) {
            self.shared = shared(zip, &link.part);
        }
        if let Some(source) = links.values().find(|l| l.kind.ends_with("/styles")).and_then(|l| package::text(zip, &l.part)) {
            if let Ok(xml) = Document::parse(&source) {
                let root = xml.root_element();
                let codes: HashMap<i32, String> = named(root, "numFmt").filter_map(|n| Some((value(n, "numFmtId")?.parse().ok()?, value(n, "formatCode").unwrap_or("").to_owned()))).collect();
                let bold: Vec<bool> = named(root, "fonts").next().map(|f| elements(f).map(|f| child(f, "b").is_some_and(|b| !matches!(value(b, "val"), Some("0" | "false")))).collect()).unwrap_or_default();
                if let Some(list) = named(root, "cellXfs").next() {
                    for cell in elements(list) {
                        let id = value(cell, "numFmtId").and_then(|v| v.parse().ok()).unwrap_or(0);
                        let font = value(cell, "fontId").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                        self.styles.push((codes.get(&id).cloned().or_else(|| numbers::built_in(id).map(str::to_owned)), bold.get(font).copied().unwrap_or(false)));
                    }
                }
            }
        }
        Ok(())
    }
    fn read_sheet(&self, index: usize, data: &Sheet) -> Result<()> {
        let mut zip = package::open(&self.path)?;
        let entry = zip.by_name(&self.parts[index]).map_err(|_| Bad)?;
        if entry.size() > PART_LIMIT {
            return Err(Bad);
        }
        let mut xml = Reader::from_reader(BufReader::with_capacity(1 << 16, entry));
        let (mut buffer, mut row, mut text) = (Vec::new(), Vec::<Cell>::new(), String::new());
        let (mut row_index, mut column, mut style) = (-1i64, -1i64, 0usize);
        let mut kind = String::new();
        let (mut in_value, mut in_cell, mut phonetic) = (false, false, false);
        loop {
            let event = xml.read_event_into(&mut buffer).map_err(|_| Bad)?;
            let empty = matches!(event, Event::Empty(_));
            match event {
                Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                    b"col" => {
                        let (from, to, width) = (get(&e, b"min").and_then(|v| v.parse::<usize>().ok()), get(&e, b"max").and_then(|v| v.parse::<usize>().ok()), get(&e, b"width").and_then(|v| v.parse::<f64>().ok()));
                        if let (Some(from), Some(to), Some(width)) = (from, to, width) {
                            let hidden = matches!(get(&e, b"hidden").as_deref(), Some("1" | "true"));
                            let mut rows = data.rows_now();
                            for i in from.max(1)..=to.min(MAX_COLUMNS) {
                                rows.widths.insert(i - 1, if hidden { 0.0 } else { width * 7.2 + 6.0 });
                            }
                        }
                    }
                    b"row" => {
                        row_index = get(&e, b"r").and_then(|v| v.parse::<i64>().ok()).filter(|n| *n > row_index).map_or(row_index + 1, |n| n - 1);
                        row.clear();
                        column = -1;
                    }
                    b"c" => {
                        column = get(&e, b"r").and_then(|r| column_of(&r)).unwrap_or(column + 1);
                        style = get(&e, b"s").and_then(|v| v.parse().ok()).unwrap_or(0);
                        kind = get(&e, b"t").unwrap_or_else(|| "n".into());
                        text.clear();
                        in_cell = !empty;
                    }
                    b"rPh" => phonetic = !empty,
                    b"v" | b"t" => in_value = in_cell && !empty && !phonetic,
                    _ => {}
                },
                Event::End(e) => match e.local_name().as_ref() {
                    b"v" | b"t" => in_value = false,
                    b"rPh" => phonetic = false,
                    b"c" => {
                        in_cell = false;
                        if !text.is_empty() {
                            if column >= MAX_COLUMNS as i64 {
                                data.rows_now().truncated = true;
                            } else {
                                while (row.len() as i64) < column {
                                    row.push(Cell::default());
                                }
                                if row.len() as i64 == column {
                                    row.push(self.cell(&text, &kind, style));
                                }
                            }
                        }
                    }
                    b"row" => {
                        if !row.is_empty() && !data.add(row_index as usize, std::mem::take(&mut row)) {
                            return Ok(());
                        }
                    }
                    _ => {}
                },
                Event::Text(t) if in_value => text.push_str(&t.unescape().map_err(|_| Bad)?),
                Event::CData(t) if in_value => text.push_str(&String::from_utf8_lossy(&t)),
                Event::DocType(_) => return Err(Bad),
                Event::Eof => return Ok(()),
                _ => {}
            }
            buffer.clear();
        }
    }
    fn cell(&self, raw: &str, kind: &str, style: usize) -> Cell {
        let (code, bold) = self.styles.get(style).map_or((None, false), |(c, b)| (c.as_deref(), *b));
        let left = |text: String| Cell { text, right: false, bold };
        match kind {
            "s" => left(raw.parse::<usize>().ok().and_then(|i| self.shared.get(i)).cloned().unwrap_or_default()),
            "b" => left(if raw == "1" { "VERDADERO" } else { "FALSO" }.into()),
            "inlineStr" | "str" | "e" => left(raw.into()),
            "d" => Cell { text: Moment::from_iso(raw).map_or_else(|| raw.to_owned(), |m| m.date()), right: true, bold },
            _ => match raw.trim().parse::<f64>() {
                Ok(number) if number.is_finite() => Cell { text: numbers::show(number, code, self.from1904), right: code != Some("@"), bold },
                _ => left(raw.into()),
            },
        }
    }

    // ---- .ods
    fn open_document_names(&mut self, zip: &mut Archive) -> Result<()> {
        let entry = zip.by_name("content.xml").map_err(|_| Bad)?;
        let mut xml = Reader::from_reader(BufReader::new(entry));
        let mut buffer = Vec::new();
        loop {
            match xml.read_event_into(&mut buffer).map_err(|_| Bad)? {
                Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"table:table" => self.names.push(get(&e, b"name").unwrap_or_default()),
                Event::Eof => return Ok(()),
                _ => {}
            }
            buffer.clear();
        }
    }
    fn read_open_document(&self, wanted: usize, data: &Sheet) -> Result<()> {
        let mut zip = package::open(&self.path)?;
        let entry = zip.by_name("content.xml").map_err(|_| Bad)?;
        if entry.size() > PART_LIMIT {
            return Err(Bad);
        }
        let mut xml = Reader::from_reader(BufReader::with_capacity(1 << 16, entry));
        let (mut buffer, mut row, mut text) = (Vec::new(), Vec::<Cell>::new(), String::new());
        let (mut table, mut row_index, mut row_repeat, mut cell_repeat, mut paragraphs, mut notes) = (-1i64, 0usize, 1usize, 1usize, 0, 0);
        let (mut in_cell, mut in_paragraph, mut right) = (false, false, false);
        let end_cell = |row: &mut Vec<Cell>, text: &str, right: bool, repeat: usize| {
            for _ in 0..repeat {
                if row.len() >= MAX_COLUMNS {
                    break;
                }
                row.push(if text.is_empty() { Cell::default() } else { Cell { text: text.into(), right, bold: false } });
            }
        };
        let end_row = |row: &mut Vec<Cell>, row_index: &mut usize, repeat: usize| {
            while row.last().is_some_and(|c| c.text.is_empty()) {
                row.pop();
            }
            if row.is_empty() {
                *row_index = row_index.saturating_add(repeat);
                return true;
            }
            for _ in 0..repeat {
                if !data.add(*row_index, row.clone()) {
                    return false;
                }
                *row_index += 1;
            }
            true
        };
        loop {
            let event = xml.read_event_into(&mut buffer).map_err(|_| Bad)?;
            let empty = matches!(event, Event::Empty(_));
            match event {
                Event::Start(e) | Event::Empty(e) => {
                    if e.name().as_ref() == b"table:table" {
                        table += 1;
                        if table > wanted as i64 {
                            return Ok(());
                        }
                    } else if table == wanted as i64 {
                        let count = |name: &[u8]| get(&e, name).and_then(|v| v.parse::<usize>().ok());
                        match e.local_name().as_ref() {
                            b"table-row" => {
                                row.clear();
                                row_repeat = count(b"number-rows-repeated").unwrap_or(1);
                                if empty {
                                    end_row(&mut row, &mut row_index, row_repeat);
                                }
                            }
                            b"table-cell" | b"covered-table-cell" => {
                                cell_repeat = count(b"number-columns-repeated").unwrap_or(1);
                                right = matches!(get(&e, b"value-type").as_deref(), Some("float" | "percentage" | "currency" | "date" | "time"));
                                text.clear();
                                paragraphs = 0;
                                in_cell = !empty;
                                if empty {
                                    end_cell(&mut row, "", right, cell_repeat);
                                }
                            }
                            b"annotation" if !empty => notes += 1,
                            b"p" if in_cell && notes == 0 => {
                                if paragraphs > 0 {
                                    text.push('\n');
                                }
                                paragraphs += 1;
                                in_paragraph = !empty;
                            }
                            b"s" if in_paragraph => text.extend(std::iter::repeat_n(' ', count(b"c").unwrap_or(1).clamp(1, 200))),
                            b"tab" if in_paragraph => text.push(' '),
                            b"line-break" if in_paragraph => text.push('\n'),
                            _ => {}
                        }
                    }
                }
                Event::End(e) if table == wanted as i64 => match e.local_name().as_ref() {
                    b"annotation" => notes -= 1,
                    b"p" => in_paragraph = false,
                    b"table-cell" | b"covered-table-cell" => {
                        in_cell = false;
                        end_cell(&mut row, &text, right, cell_repeat);
                    }
                    b"table-row" => {
                        if !end_row(&mut row, &mut row_index, row_repeat) {
                            return Ok(());
                        }
                    }
                    _ => {}
                },
                Event::Text(t) if in_paragraph => text.push_str(&t.unescape().map_err(|_| Bad)?),
                Event::DocType(_) => return Err(Bad),
                Event::Eof => return Ok(()),
                _ => {}
            }
            buffer.clear();
        }
    }

    // ---- .csv and .tsv
    fn read_text(&self, data: &Sheet) -> Result<()> {
        let (text, cut) = crate::decoding::read(&self.path, 48 << 20).map_err(|_| Bad)?;
        data.rows_now().truncated = cut;
        let mut body = text.as_str();
        let tabs = self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv") || e.eq_ignore_ascii_case("tab"));
        let mut separator = tabs.then_some('\t');
        if body.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("sep=")) && body.len() > 4 {
            separator = body[4..].chars().next();
            body = body.find('\n').map_or("", |i| &body[i + 1..]);
        }
        let separator = separator.unwrap_or_else(|| guess(body));
        let mut row: Vec<Cell> = vec![];
        let mut field = String::new();
        let (mut index, mut quoted, mut was_quoted) = (0, false, false);
        let end_field = |row: &mut Vec<Cell>, field: &mut String, was_quoted: &mut bool| {
            let text = if *was_quoted { std::mem::take(field) } else { let t = field.trim().to_owned(); field.clear(); t };
            *was_quoted = false;
            if row.len() < MAX_COLUMNS {
                row.push(Cell { right: numeric(&text), text, bold: false });
            } else {
                data.rows_now().truncated = true;
            }
        };
        let end_row = |row: &mut Vec<Cell>, index: &mut usize| {
            if *index == 0 && row.len() > 1 && row.iter().all(|c| !c.text.is_empty() && !c.right) {
                row.iter_mut().for_each(|c| c.bold = true);
            }
            let cells = std::mem::take(row);
            *index += 1;
            data.add(*index - 1, if cells.len() == 1 && cells[0].text.is_empty() { vec![] } else { cells })
        };
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            if quoted {
                if c != '"' {
                    field.push(c);
                } else if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else if c == '"' && !was_quoted && field.trim().is_empty() {
                field.clear();
                quoted = true;
                was_quoted = true;
            } else if c == separator {
                end_field(&mut row, &mut field, &mut was_quoted);
            } else if c == '\n' || c == '\r' {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                end_field(&mut row, &mut field, &mut was_quoted);
                if !end_row(&mut row, &mut index) {
                    return Ok(());
                }
            } else {
                field.push(c);
            }
        }
        if !field.is_empty() || !row.is_empty() || was_quoted {
            end_field(&mut row, &mut field, &mut was_quoted);
            end_row(&mut row, &mut index);
        }
        Ok(())
    }
}
fn get(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name).and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}
fn column_of(reference: &str) -> Option<i64> {
    let value = reference.bytes().take_while(u8::is_ascii_uppercase).take(4).fold(0i64, |v, b| v * 26 + (b - b'A' + 1) as i64);
    (value > 0).then_some(value - 1)
}
fn shared(zip: &mut Archive, part: &str) -> Vec<String> {
    let mut result = vec![];
    let Ok(entry) = zip.by_name(part) else { return result };
    if entry.size() > PART_LIMIT {
        return result;
    }
    let mut xml = Reader::from_reader(BufReader::with_capacity(1 << 16, entry));
    read_shared(&mut xml, &mut result);
    result
}
fn read_shared<R: BufRead>(xml: &mut Reader<R>, result: &mut Vec<String>) {
    let (mut buffer, mut text) = (Vec::new(), String::new());
    let (mut in_text, mut phonetic) = (false, false);
    while let Ok(event) = xml.read_event_into(&mut buffer) {
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"si" => {
                    text.clear();
                    if empty {
                        result.push(String::new());
                    }
                }
                b"rPh" => phonetic = !empty,
                b"t" => in_text = !empty && !phonetic,
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"si" => result.push(std::mem::take(&mut text)),
                b"rPh" => phonetic = false,
                b"t" => in_text = false,
                _ => {}
            },
            Event::Text(t) if in_text => text.push_str(&t.unescape().unwrap_or_default()),
            Event::CData(t) if in_text => text.push_str(&String::from_utf8_lossy(&t)),
            Event::Eof | Event::DocType(_) => return,
            _ => {}
        }
        buffer.clear();
    }
}
// The separator that splits the first lines most evenly.
fn guess(text: &str) -> char {
    let (mut best, mut score) = (',', 0.0);
    for candidate in [',', ';', '\t', '|'] {
        let (mut counts, mut count, mut quoted) = (vec![], 0usize, false);
        for c in text.chars().take(200000) {
            match c {
                '"' => quoted = !quoted,
                c if !quoted && c == candidate => count += 1,
                '\n' if !quoted => {
                    counts.push(std::mem::take(&mut count));
                    if counts.len() == 20 {
                        break;
                    }
                }
                _ => {}
            }
        }
        if counts.is_empty() {
            counts.push(count);
        }
        let n = counts.len() as f64;
        let average = counts.iter().sum::<usize>() as f64 / n;
        let same = counts.iter().filter(|c| **c == counts[0]).count() as f64 / n;
        let points = same * 100.0 + average.min(50.0) / 10.0;
        if counts[0] > 0 && points > score {
            (best, score) = (candidate, points);
        }
    }
    best
}
fn numeric(text: &str) -> bool {
    let length = text.encode_utf16().count();
    (1..=24).contains(&length) && text.bytes().any(|b| b.is_ascii_digit()) && text.chars().all(|c| c.is_ascii_digit() || ".,-+%$€ \u{A0}".contains(c))
}
