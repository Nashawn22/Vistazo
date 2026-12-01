// The text of a document as a list of blocks: Word, OpenDocument, RTF, PowerPoint
// and Markdown. Nothing is run, and nothing is fetched from the network.
use crate::package::{self, all_text, child, elements, named, value, Bad, Link, Links, Result};
use roxmltree::Node;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
}
impl Span {
    pub fn plain(text: impl Into<String>) -> Span {
        Span { text: text.into(), ..Default::default() }
    }
    fn same(&self, other: &Span) -> bool {
        (self.bold, self.italic, self.underline, self.strike, self.code, self.link) == (other.bold, other.italic, other.underline, other.strike, other.code, other.link)
    }
}
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Kind {
    #[default]
    Paragraph,
    Heading,
    Item,
    Code,
    Quote,
    Rule,
    TableRow,
    Picture,
    Slide,
    Plain,
}
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Clone)]
pub enum Picture {
    Part(String),
    File(PathBuf),
}
#[derive(Default)]
pub struct Block {
    pub kind: Kind,
    pub level: usize,
    pub marker: String,
    pub align: Align,
    pub header: bool,
    pub title: bool, // of the document, or of one of its tabs
    pub spans: Vec<Span>,
    pub cells: Vec<Vec<Span>>,
    pub weights: Vec<f64>,
    pub table: usize, // rows of one table share it
    pub picture: Option<Picture>,
    pub size: (f64, f64),
}
#[derive(Default)]
pub struct Document {
    pub path: PathBuf,
    pub blocks: Vec<Block>,
    pub slides: usize,
    tables: usize,
}
const LIMIT: usize = 30000;

// Joins neighbours that look the same and drops the empty ones.
pub fn tidy(spans: Vec<Span>) -> Vec<Span> {
    let mut result: Vec<Span> = vec![];
    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        match result.last_mut() {
            Some(last) if last.same(&span) => last.text.push_str(&span.text),
            _ => result.push(span),
        }
    }
    result
}
fn length(spans: &[Span]) -> usize {
    spans.iter().map(|s| s.text.encode_utf16().count()).sum()
}
fn visible(spans: &[Span]) -> bool {
    spans.iter().any(|s| !s.text.trim().is_empty())
}
fn size_of(node: Option<Node>) -> Option<(f64, f64)> {
    let node = node?;
    let get = |n| value(node, n).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0).map(|v| v / 9525.0);
    Some((get("cx")?, get("cy")?))
}

impl Document {
    pub fn open(path: &Path) -> Result<Document> {
        let mut file = Document { path: path.into(), ..Default::default() };
        let kind = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        match kind.as_str() {
            "md" | "markdown" | "mdown" | "mkd" | "mdx" => {
                let (text, _) = crate::decoding::read(path, 4 << 20).map_err(|_| Bad)?;
                file.read_markdown(&text);
            }
            "rtf" => file.read_rtf()?,
            "odt" | "ott" | "odp" => file.read_open_document()?,
            "pptx" | "pptm" | "ppsx" | "potx" => file.read_slides()?,
            _ => file.read_word()?,
        }
        Ok(file)
    }
    // Plain text in pieces, so only what is on screen is laid out.
    pub fn from_text(text: &str) -> Document {
        let mut file = Document::default();
        let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "    ");
        let lines: Vec<&str> = text.split('\n').collect();
        let mut i = 0;
        while i < lines.len() {
            let (from, mut size) = (i, 0);
            while i < lines.len() && i - from < 50 && (size == 0 || size + lines[i].len() < 6000) {
                size += lines[i].len() + 1;
                i += 1;
            }
            file.add(Block { kind: Kind::Plain, spans: vec![Span::plain(lines[from..i].join("\n"))], ..Default::default() });
        }
        file
    }
    pub(crate) fn add(&mut self, block: Block) {
        if self.blocks.len() < LIMIT {
            self.blocks.push(block);
        }
    }
    pub(crate) fn add_table(&mut self, rows: Vec<Vec<Vec<Span>>>, header: bool) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0).min(40);
        if columns == 0 {
            return;
        }
        let mut weights = vec![4f64; columns];
        for row in rows.iter().take(200) {
            for (i, cell) in row.iter().take(columns).enumerate() {
                weights[i] = weights[i].max((length(cell) as f64).clamp(4.0, 48.0));
            }
        }
        self.tables += 1;
        for (r, cells) in rows.into_iter().enumerate() {
            self.add(Block { kind: Kind::TableRow, cells, weights: weights.clone(), header: header && r == 0, table: self.tables, ..Default::default() });
        }
    }
    fn picture(links: &Links, id: Option<&str>) -> Option<Block> {
        let link: &Link = links.get(id?)?;
        link.kind.ends_with("/image").then(|| Block { kind: Kind::Picture, picture: Some(Picture::Part(link.part.clone())), ..Default::default() })
    }
    pub fn picture_bytes(path: &Path, picture: &Picture) -> Option<Vec<u8>> {
        match picture {
            Picture::File(file) => std::fs::read(file).ok(),
            Picture::Part(part) => package::bytes(&mut package::open(path).ok()?, part, 30 << 20),
        }
    }

    // ---- PowerPoint: the text and pictures of each slide, in order
    fn read_slides(&mut self) -> Result<()> {
        let mut zip = package::open(&self.path)?;
        let (part, links) = package::main_part(&mut zip)?;
        let source = package::text(&mut zip, &part).ok_or(Bad)?;
        let show = roxmltree::Document::parse(&source).map_err(|_| Bad)?;
        for entry in named(show.root_element(), "sldId") {
            let Some(id) = entry.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value()) else { continue };
            let Some(link) = links.get(id) else { continue };
            let Some(source) = package::text(&mut zip, &link.part) else { continue };
            let Ok(slide) = roxmltree::Document::parse(&source) else { continue };
            let own = package::links(&mut zip, &link.part);
            self.slides += 1;
            self.add(Block { kind: Kind::Slide, marker: format!("Diapositiva {}", self.slides), ..Default::default() });
            if let Some(shapes) = child(slide.root_element(), "cSld").and_then(|c| child(c, "spTree")) {
                self.slide_shapes(shapes, &own, 0);
            }
        }
        Ok(())
    }
    fn slide_shapes(&mut self, shapes: Node, links: &Links, depth: usize) {
        if depth > 12 {
            return;
        }
        for shape in elements(shapes) {
            match shape.tag_name().name() {
                "grpSp" => self.slide_shapes(shape, links, depth + 1),
                "AlternateContent" => {
                    if let Some(choice) = child(shape, "Choice") {
                        self.slide_shapes(choice, links, depth + 1);
                    }
                }
                "sp" => {
                    let holder = named(shape, "ph").next();
                    let kind = holder.and_then(|p| value(p, "type")).unwrap_or("");
                    if matches!(kind, "sldNum" | "dt" | "ftr") {
                        continue;
                    }
                    let Some(body) = child(shape, "txBody") else { continue };
                    for paragraph in elements(body).filter(|e| e.tag_name().name() == "p") {
                        let spans = slide_spans(paragraph);
                        if !visible(&spans) {
                            continue;
                        }
                        let properties = child(paragraph, "pPr");
                        let level = properties.and_then(|p| value(p, "lvl")).and_then(|v| v.parse().ok()).unwrap_or(0);
                        let title = kind == "title" || kind == "ctrTitle";
                        let item = kind == "body" || kind.is_empty() && holder.is_some() && properties.and_then(|p| child(p, "buNone")).is_none();
                        self.add(Block { kind: if title { Kind::Heading } else if item { Kind::Item } else { Kind::Paragraph }, level: if title { 2 } else if item { level } else { 0 }, marker: if item { "•".into() } else { String::new() }, spans, ..Default::default() });
                    }
                }
                "pic" => {
                    if let Some(mut picture) = Self::picture(links, named(shape, "blip").next().and_then(|b| value(b, "embed"))) {
                        picture.size = size_of(child(shape, "spPr").and_then(|p| child(p, "xfrm")).and_then(|x| child(x, "ext"))).unwrap_or_default();
                        self.add(picture);
                    }
                }
                "graphicFrame" => {
                    if let Some(table) = named(shape, "tbl").next() {
                        let rows = elements(table).filter(|e| e.tag_name().name() == "tr").map(|r| {
                            elements(r).filter(|e| e.tag_name().name() == "tc").map(|c| {
                                let mut spans = vec![];
                                for (i, p) in named(c, "p").enumerate() {
                                    if i > 0 {
                                        spans.push(Span::plain("\n"));
                                    }
                                    spans.extend(slide_spans(p));
                                }
                                tidy(spans)
                            }).collect()
                        }).collect();
                        self.add_table(rows, true);
                    }
                }
                _ => {}
            }
        }
    }

    // ---- OpenDocument text and presentations
    fn read_open_document(&mut self) -> Result<()> {
        let mut zip = package::open(&self.path)?;
        let source = package::text(&mut zip, "content.xml").ok_or(Bad)?;
        let xml = roxmltree::Document::parse(&source).map_err(|_| Bad)?;
        let root = xml.root_element();
        let mut styles = OpenStyles::new();
        for style in named(root, "style") {
            let look = child(style, "text-properties");
            let get = |n| look.and_then(|l| value(l, n));
            styles.insert(value(style, "name").unwrap_or("").into(), (get("font-weight") == Some("bold"), get("font-style") == Some("italic"), !matches!(get("text-underline-style"), None | Some("none")), value(style, "parent-style-name").map(str::to_owned)));
        }
        if let Some(body) = child(root, "body") {
            self.open_body(body, 0, "", 0, &styles);
        }
        Ok(())
    }
    fn open_body(&mut self, parent: Node, list: usize, marker: &str, depth: usize, styles: &OpenStyles) {
        if depth > 30 {
            return;
        }
        let mut marker = marker;
        for element in elements(parent) {
            match element.tag_name().name() {
                "h" => self.open_paragraph(element, Kind::Heading, value(element, "outline-level").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 6), "", styles),
                "p" => {
                    self.open_paragraph(element, if list > 0 { Kind::Item } else { Kind::Paragraph }, list.saturating_sub(1), marker, styles);
                    marker = "";
                }
                "list" => {
                    for item in elements(element).filter(|e| matches!(e.tag_name().name(), "list-item" | "list-header")) {
                        self.open_body(item, list + 1, "•", depth + 1, styles);
                    }
                }
                "table" => {
                    let rows = named(element, "table-row").filter(|r| r.ancestors().skip(1).find(|a| a.tag_name().name() == "table") == Some(element)).map(|row| {
                        elements(row).filter(|e| matches!(e.tag_name().name(), "table-cell" | "covered-table-cell")).map(|cell| {
                            let mut spans = vec![];
                            for line in cell.descendants().skip(1).filter(|e| matches!(e.tag_name().name(), "p" | "h")) {
                                if !spans.is_empty() {
                                    spans.push(Span::plain("\n"));
                                }
                                open_spans(line, &mut spans, &Span::default(), None, 0, styles);
                            }
                            tidy(spans)
                        }).collect()
                    }).collect();
                    self.add_table(rows, child(element, "table-header-rows").is_some());
                }
                "page" => {
                    self.slides += 1;
                    self.add(Block { kind: Kind::Slide, marker: format!("Diapositiva {}", self.slides), ..Default::default() });
                    self.open_body(element, 0, "", depth + 1, styles);
                }
                "frame" => match open_picture(element) {
                    Some(picture) => self.add(picture),
                    None => self.open_body(element, 0, "", depth + 1, styles),
                },
                "tracked-changes" | "notes" | "annotation" | "forms" | "sequence-decls" => {}
                _ => self.open_body(element, list, marker, depth + 1, styles),
            }
        }
    }
    fn open_paragraph(&mut self, paragraph: Node, kind: Kind, level: usize, marker: &str, styles: &OpenStyles) {
        let (mut pictures, mut spans) = (vec![], vec![]);
        let look = if kind == Kind::Heading { Span::default() } else { open_look(&Span::default(), value(paragraph, "style-name"), styles) };
        open_spans(paragraph, &mut spans, &look, Some(&mut pictures), 0, styles);
        let spans = tidy(spans);
        if visible(&spans) {
            self.add(Block { kind, level, marker: marker.into(), spans, ..Default::default() });
        }
        for picture in pictures {
            self.add(picture);
        }
    }

    // ---- RTF
    fn read_rtf(&mut self) -> Result<()> {
        use std::io::Read;
        let mut source = Vec::new();
        std::fs::File::open(&self.path).map_err(|_| Bad)?.take(24 << 20).read_to_end(&mut source).map_err(|_| Bad)?;
        if !source.starts_with(b"{\\rtf") {
            return Err(Bad);
        }
        let mut r = Rtf { encoding: encoding_rs::WINDOWS_1252, text: String::new(), spans: vec![], look: Span::default(), skip: false, cells: vec![], rows: vec![], align: Align::Left, high: None };
        let mut states: Vec<(Span, bool, usize)> = vec![];
        let (mut starred, mut in_table) = (false, false);
        let (mut unicode, mut pending) = (1usize, 0usize);
        let mut i = 0;
        while i < source.len() && self.blocks.len() < LIMIT {
            let c = source[i];
            i += 1;
            match c {
                b'{' => {
                    states.push((r.look.clone(), r.skip, unicode));
                    starred = false;
                    continue;
                }
                b'}' => {
                    let Some(state) = states.pop() else { break };
                    r.flush();
                    (r.look, r.skip, unicode) = state;
                    continue;
                }
                b'\r' | b'\n' => continue,
                b'\\' => {}
                _ => {
                    if pending > 0 {
                        pending -= 1;
                    } else if c < 128 {
                        r.put((c as char).encode_utf8(&mut [0; 4]));
                    } else {
                        let text = r.encoding.decode_without_bom_handling(&[c]).0.into_owned();
                        r.put(&text);
                    }
                    continue;
                }
            }
            let Some(&c) = source.get(i) else { break };
            if c == b'\'' {
                let code = source.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                i += 3;
                if pending > 0 {
                    pending -= 1;
                } else if let Some(code) = code {
                    // Double-byte alphabets use two in a row.
                    let mut bytes = vec![code];
                    if !r.encoding.is_single_byte() && code >= 0x80 && source.get(i..i + 2) == Some(b"\\'") {
                        if let Some(second) = source.get(i + 2..i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                            bytes.push(second);
                            i += 4;
                        }
                    }
                    let text = r.encoding.decode_without_bom_handling(&bytes).0.into_owned();
                    r.put(&text);
                }
                continue;
            }
            if !c.is_ascii_alphabetic() {
                i += 1;
                match c {
                    b'*' => starred = true,
                    b'~' => r.put("\u{A0}"),
                    b'_' => r.put("-"),
                    b'\\' | b'{' | b'}' => {
                        if pending > 0 {
                            pending -= 1;
                        } else {
                            r.put((c as char).encode_utf8(&mut [0; 4]));
                        }
                    }
                    b'\r' | b'\n' if !r.skip => self.rtf_paragraph(&mut r),
                    _ => {}
                }
                continue;
            }
            let from = i;
            while i < source.len() && source[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word = std::str::from_utf8(&source[from..i]).unwrap_or("");
            let digits = i;
            if source.get(i) == Some(&b'-') {
                i += 1;
            }
            while i < source.len() && source[i].is_ascii_digit() {
                i += 1;
            }
            let number = std::str::from_utf8(&source[digits..i]).ok().and_then(|v| v.parse::<i32>().ok());
            if source.get(i) == Some(&b' ') {
                i += 1;
            }
            if std::mem::take(&mut starred) && !matches!(word, "shppict" | "pntext") {
                r.skip = true;
                continue;
            }
            let on = number != Some(0);
            match word {
                "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "headerl" | "headerr" | "headerf" | "footerl" | "footerr" | "footerf" | "object" | "listtable" | "listoverridetable" | "fldinst" | "themedata" | "colorschememapping" | "datastore" | "latentstyles" | "nonshppict" | "xmlnstbl" | "rsidtbl" | "generator" => r.skip = true,
                "bin" => i += number.unwrap_or(0).max(0) as usize,
                "ansicpg" => {
                    if let Some(encoding) = number.and_then(|n| encoding(n)) {
                        r.encoding = encoding;
                    }
                }
                "uc" => unicode = number.unwrap_or(1).max(0) as usize,
                "u" => {
                    if let Some(n) = number {
                        r.unit(n as u16);
                        pending = unicode;
                    }
                }
                "b" => { r.flush(); r.look.bold = on; }
                "i" => { r.flush(); r.look.italic = on; }
                "ul" => { r.flush(); r.look.underline = on; }
                "ulnone" => { r.flush(); r.look.underline = false; }
                "strike" => { r.flush(); r.look.strike = on; }
                "v" => r.skip = on || r.skip && states.last().is_some_and(|s| s.1),
                "plain" => { r.flush(); r.look = Span::default(); }
                "pard" => { r.align = Align::Left; in_table = false; }
                "intbl" => in_table = true,
                "qc" => r.align = Align::Center,
                "qr" => r.align = Align::Right,
                "ql" | "qj" => r.align = Align::Left,
                "par" | "sect" if !r.skip => if in_table { r.put("\n") } else { self.rtf_paragraph(&mut r) },
                "page" if !r.skip => self.rtf_paragraph(&mut r),
                "line" => r.put("\n"),
                "tab" => r.put("    "),
                "cell" if !r.skip => { r.flush(); let cell = tidy(std::mem::take(&mut r.spans)); r.cells.push(cell); }
                "row" if !r.skip => { let cells = std::mem::take(&mut r.cells); if !cells.is_empty() { r.rows.push(cells); } }
                "emdash" => r.put("—"),
                "endash" => r.put("–"),
                "bullet" => r.put("•"),
                "lquote" => r.put("‘"),
                "rquote" => r.put("’"),
                "ldblquote" => r.put("“"),
                "rdblquote" => r.put("”"),
                _ => {}
            }
        }
        self.rtf_paragraph(&mut r);
        self.rtf_table(&mut r);
        Ok(())
    }
    fn rtf_table(&mut self, r: &mut Rtf) {
        let rows = std::mem::take(&mut r.rows);
        if !rows.is_empty() {
            self.add_table(rows, false);
        }
    }
    fn rtf_paragraph(&mut self, r: &mut Rtf) {
        r.flush();
        let spans = std::mem::take(&mut r.spans);
        if !visible(&spans) {
            return;
        }
        self.rtf_table(r);
        let mut spans = tidy(spans);
        let start = spans[0].text.trim_start();
        let item = start.chars().count() > 1 && start.starts_with(['•', '·', '\u{F0B7}']);
        if item {
            spans[0].text = start.chars().skip(1).collect::<String>().trim_start().to_owned();
        }
        self.add(Block { kind: if item { Kind::Item } else { Kind::Paragraph }, marker: if item { "•".into() } else { String::new() }, spans, align: r.align, ..Default::default() });
    }
}

struct Rtf {
    encoding: &'static encoding_rs::Encoding,
    text: String,
    spans: Vec<Span>,
    look: Span,
    skip: bool,
    cells: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
    align: Align,
    high: Option<u16>, // first half of a character outside the basic plane
}
impl Rtf {
    fn put(&mut self, text: &str) {
        if !self.skip {
            self.text.push_str(text);
        }
    }
    fn unit(&mut self, unit: u16) {
        if (0xD800..0xDC00).contains(&unit) {
            self.high = Some(unit);
            return;
        }
        let units: Vec<u16> = self.high.take().into_iter().chain([unit]).collect();
        let text = String::from_utf16_lossy(&units);
        self.put(&text);
    }
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.spans.push(Span { text: std::mem::take(&mut self.text), ..self.look.clone() });
        }
    }
}
fn encoding(page: i32) -> Option<&'static encoding_rs::Encoding> {
    use encoding_rs::*;
    Some(match page {
        874 => WINDOWS_874, 932 => SHIFT_JIS, 936 => GBK, 949 => EUC_KR, 950 => BIG5, 1250 => WINDOWS_1250, 1251 => WINDOWS_1251, 1252 => WINDOWS_1252, 1253 => WINDOWS_1253, 1254 => WINDOWS_1254, 1255 => WINDOWS_1255,
        1256 => WINDOWS_1256, 1257 => WINDOWS_1257, 1258 => WINDOWS_1258, 10000 => MACINTOSH, 65001 => UTF_8,
        _ => return None,
    })
}
fn slide_spans(paragraph: Node) -> Vec<Span> {
    let mut spans = vec![];
    for run in elements(paragraph) {
        match run.tag_name().name() {
            "br" => spans.push(Span::plain("\n")),
            "r" | "fld" => {
                let look = child(run, "rPr");
                let get = |n| look.and_then(|l| value(l, n));
                let on = |n| matches!(get(n), Some("1" | "true"));
                spans.push(Span { text: child(run, "t").map(all_text).unwrap_or_default(), bold: on("b"), italic: on("i"), underline: !matches!(get("u"), None | Some("none")), link: look.and_then(|l| child(l, "hlinkClick")).is_some(), ..Default::default() });
            }
            _ => {}
        }
    }
    tidy(spans)
}

type OpenStyles = HashMap<String, (bool, bool, bool, Option<String>)>;
fn open_look(look: &Span, name: Option<&str>, styles: &OpenStyles) -> Span {
    let mut look = look.clone();
    let mut name = name;
    for _ in 0..8 {
        let Some((bold, italic, underline, parent)) = name.and_then(|n| styles.get(n)) else { break };
        look.bold |= bold;
        look.italic |= italic;
        look.underline |= underline;
        name = parent.as_deref();
    }
    look
}
fn open_spans(parent: Node, spans: &mut Vec<Span>, look: &Span, mut pictures: Option<&mut Vec<Block>>, depth: usize, styles: &OpenStyles) {
    if depth > 20 {
        return;
    }
    let with = |text: String| Span { text, ..look.clone() };
    for node in parent.children() {
        if let Some(text) = node.text().filter(|_| node.is_text()) {
            // Runs of white space count as one.
            let mut clean = String::new();
            for c in text.chars() {
                if !c.is_whitespace() {
                    clean.push(c);
                } else if !clean.ends_with(' ') || clean.is_empty() {
                    clean.push(' ');
                }
            }
            spans.push(with(clean));
            continue;
        }
        if !node.is_element() {
            continue;
        }
        match node.tag_name().name() {
            "span" => open_spans(node, spans, &open_look(look, value(node, "style-name"), styles), pictures.as_deref_mut(), depth + 1, styles),
            "a" => open_spans(node, spans, &Span { link: true, ..look.clone() }, pictures.as_deref_mut(), depth + 1, styles),
            "s" => spans.push(with(" ".repeat(value(node, "c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 200)))),
            "tab" => spans.push(with("    ".into())),
            "line-break" => spans.push(with("\n".into())),
            "frame" => match open_picture(node) {
                Some(picture) => {
                    if let Some(list) = pictures.as_deref_mut() {
                        list.push(picture);
                    }
                }
                None => {
                    for line in named(node, "p") {
                        if !spans.is_empty() {
                            spans.push(Span::plain("\n"));
                        }
                        open_spans(line, spans, look, pictures.as_deref_mut(), depth + 1, styles);
                    }
                }
            },
            "note" | "annotation" | "annotation-end" | "bookmark" => {}
            _ => open_spans(node, spans, look, pictures.as_deref_mut(), depth + 1, styles),
        }
    }
}
fn open_picture(frame: Node) -> Option<Block> {
    let part = value(child(frame, "image")?, "href").filter(|p| !p.is_empty() && !p.contains(':'))?;
    if child(frame, "text-box").is_some() {
        return None;
    }
    let length = |name| {
        let text = value(frame, name).unwrap_or("");
        let at = text.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(text.len());
        let unit = match &text[at..] { "cm" => 37.8, "mm" => 3.78, "in" => 96.0, "pt" => 1.333, "px" => 1.0, _ => 0.0 };
        text[..at].parse::<f64>().unwrap_or(0.0) * unit
    };
    Some(Block { kind: Kind::Picture, picture: Some(Picture::Part(part.strip_prefix("./").unwrap_or(part).into())), size: (length("width"), length("height")), ..Default::default() })
}

// ---- Word
#[derive(Default, Clone)]
struct Style {
    parent: Option<String>,
    outline: Option<usize>,
    name: String,
    number: Option<String>,
    level: usize,
    bold: Option<bool>,
    italic: Option<bool>,
}
struct Level {
    kind: String,
    text: String,
    start: i32,
}
#[derive(Default)]
struct Word {
    styles: HashMap<String, Style>,
    lists: HashMap<(String, usize), Rc<Level>>,
    counters: HashMap<(String, usize), i32>,
    links: Links,
}
fn toggle(properties: Option<Node>, name: &str) -> Option<bool> {
    child(properties?, name).map(|n| !matches!(value(n, "val"), Some("0" | "false" | "off")))
}
fn val<'a>(node: Option<Node<'a, '_>>, name: &str) -> Option<&'a str> {
    value(child(node?, name)?, "val")
}
impl Word {
    fn inherited<T>(&self, id: Option<&str>, get: impl Fn(&Style) -> Option<T>) -> Option<T> {
        let mut id = id?;
        for _ in 0..12 {
            let style = self.styles.get(id)?;
            if let Some(found) = get(style) {
                return Some(found);
            }
            id = style.parent.as_deref()?;
        }
        None
    }
    fn marker(&mut self, list: &str, level: usize, shape: &Level) -> String {
        let key = (list.to_owned(), level);
        let value = self.counters.get(&key).map_or(shape.start, |n| n + 1);
        self.counters.insert(key, value);
        for deeper in level + 1..9 {
            self.counters.remove(&(list.to_owned(), deeper));
        }
        match shape.kind.as_str() {
            "bullet" => return "•".into(),
            "none" => return String::new(),
            _ => {}
        }
        let mut text = shape.text.clone();
        for l in 0..=level {
            let key = (list.to_owned(), l);
            let count = if l == level { value } else { self.counters.get(&key).copied().unwrap_or(1) };
            let kind = self.lists.get(&key).map_or("decimal", |s| s.kind.as_str());
            text = text.replace(&format!("%{}", l + 1), &count_text(count, kind));
        }
        text
    }
    fn runs(&self, parent: Node, out: &mut Runs, bold: bool, italic: bool, link: bool, depth: usize) {
        if depth > 20 {
            return;
        }
        for element in elements(parent) {
            match element.tag_name().name() {
                "r" => {
                    let properties = child(element, "rPr");
                    if toggle(properties, "vanish") == Some(true) {
                        continue;
                    }
                    let style = val(properties, "rStyle");
                    let look = Span {
                        bold: toggle(properties, "b").or_else(|| self.inherited(style, |s| s.bold)).unwrap_or(bold),
                        italic: toggle(properties, "i").or_else(|| self.inherited(style, |s| s.italic)).unwrap_or(italic),
                        underline: !matches!(val(properties, "u"), None | Some("none")) && !link,
                        strike: toggle(properties, "strike") == Some(true),
                        link,
                        ..Default::default()
                    };
                    self.run(element, &look, out, 0);
                }
                "hyperlink" => self.runs(element, out, bold, italic, true, depth + 1),
                "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" | "sdtContent" | "sdt" | "dir" | "bdo" => self.runs(element, out, bold, italic, link, depth + 1),
                "oMath" | "oMathPara" => out.spans.push(Span { text: named(element, "t").map(all_text).collect(), italic: true, ..Default::default() }),
                _ => {}
            }
        }
    }
    fn run(&self, run: Node, look: &Span, out: &mut Runs, depth: usize) {
        if depth > 12 {
            return;
        }
        fn add(out: &mut Runs, look: &Span, text: &str) {
            out.spans.push(Span { text: text.into(), ..look.clone() });
        }
        for piece in elements(run) {
            match piece.tag_name().name() {
                "t" => add(out, look, &all_text(piece)),
                "tab" | "ptab" => add(out, look, "    "),
                "br" | "cr" if !matches!(value(piece, "type"), Some("page" | "column")) => add(out, look, "\n"),
                "noBreakHyphen" => add(out, look, "-"),
                "AlternateContent" | "drawing" | "pict" | "object" => {
                    if piece.tag_name().name() == "AlternateContent" {
                        if let Some(choice) = child(piece, "Choice") {
                            self.run(choice, look, out, depth + 1);
                        }
                    } else {
                        self.drawing(piece, out);
                    }
                }
                _ => {}
            }
        }
    }
    fn drawing(&self, piece: Node, out: &mut Runs) {
        let outer = |n: &Node| !n.ancestors().skip(1).take_while(|a| *a != piece).any(|a| matches!(a.tag_name().name(), "txbxContent" | "Fallback"));
        out.boxes.extend(named(piece, "txbxContent").filter(outer).map(|n| n.id()));
        let size = size_of(named(piece, "extent").next());
        for image in piece.descendants().skip(1).filter(|e| matches!(e.tag_name().name(), "blip" | "imagedata")).filter(outer) {
            if let Some(mut picture) = Document::picture(&self.links, value(image, "embed").or_else(|| value(image, "id"))) {
                picture.size = size.unwrap_or_default();
                out.pictures.push(picture);
            }
        }
    }
}
#[derive(Default)]
struct Runs {
    spans: Vec<Span>,
    pictures: Vec<Block>,
    boxes: Vec<roxmltree::NodeId>,
}
fn count_text(value: i32, kind: &str) -> String {
    match kind {
        "lowerLetter" | "upperLetter" => {
            let (mut letters, mut v) = (String::new(), value.max(1));
            while v > 0 {
                letters.insert(0, (b'a' + ((v - 1) % 26) as u8) as char);
                v = (v - 1) / 26;
            }
            if kind.starts_with('u') { letters.to_uppercase() } else { letters }
        }
        "lowerRoman" | "upperRoman" => {
            let (mut roman, mut left) = (String::new(), value.clamp(1, 3999));
            for (amount, sign) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
                while left >= amount {
                    roman.push_str(sign);
                    left -= amount;
                }
            }
            if kind.starts_with('u') { roman.to_uppercase() } else { roman }
        }
        _ => value.to_string(),
    }
}
fn wrapped<'a, 'i>(parent: Node<'a, 'i>, name: &str) -> Vec<Node<'a, 'i>> {
    let mut result = vec![];
    for node in elements(parent) {
        match node.tag_name().name() {
            n if n == name => result.push(node),
            "sdt" | "sdtContent" | "ins" | "customXml" => result.extend(wrapped(node, name)),
            _ => {}
        }
    }
    result
}
impl Document {
    fn read_word(&mut self) -> Result<()> {
        let mut zip = package::open(&self.path)?;
        let (part, links) = package::main_part(&mut zip)?;
        let mut word = Word::default();
        let source = package::text(&mut zip, &part).ok_or(Bad)?;
        let xml = roxmltree::Document::parse(&source).map_err(|_| Bad)?;
        let find = |kind: &str| links.values().find(|l| l.kind.ends_with(kind)).map(|l| l.part.clone());
        if let Some(source) = find("/styles").and_then(|p| package::text(&mut zip, &p)) {
            if let Ok(styles) = roxmltree::Document::parse(&source) {
                for style in elements(styles.root_element()).filter(|e| e.tag_name().name() == "style") {
                    let (paragraph, run) = (child(style, "pPr"), child(style, "rPr"));
                    let number = paragraph.and_then(|p| child(p, "numPr"));
                    word.styles.insert(value(style, "styleId").unwrap_or("").into(), Style {
                        parent: val(Some(style), "basedOn").map(str::to_owned),
                        outline: val(paragraph, "outlineLvl").and_then(|v| v.parse().ok()),
                        name: val(Some(style), "name").unwrap_or("").into(),
                        number: val(number, "numId").map(str::to_owned),
                        level: val(number, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0),
                        bold: toggle(run, "b"),
                        italic: toggle(run, "i"),
                    });
                }
            }
        }
        if let Some(source) = find("/numbering").and_then(|p| package::text(&mut zip, &p)) {
            if let Ok(lists) = roxmltree::Document::parse(&source) {
                let root = lists.root_element();
                let shapes: HashMap<&str, Node> = elements(root).filter(|e| e.tag_name().name() == "abstractNum").map(|e| (value(e, "abstractNumId").unwrap_or(""), e)).collect();
                for list in elements(root).filter(|e| e.tag_name().name() == "num") {
                    let Some(shape) = val(Some(list), "abstractNumId").and_then(|id| shapes.get(id)) else { continue };
                    for level in elements(*shape).filter(|e| e.tag_name().name() == "lvl") {
                        let key = (value(list, "numId").unwrap_or("").to_owned(), value(level, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0));
                        word.lists.insert(key, Rc::new(Level { kind: val(Some(level), "numFmt").unwrap_or("bullet").into(), text: val(Some(level), "lvlText").unwrap_or("").into(), start: val(Some(level), "start").and_then(|v| v.parse().ok()).unwrap_or(1) }));
                    }
                }
            }
        }
        word.links = links;
        if let Some(body) = child(xml.root_element(), "body") {
            self.word_body(body, 0, &mut word);
        }
        Ok(())
    }
    fn word_body(&mut self, body: Node, depth: usize, word: &mut Word) {
        if depth > 20 {
            return;
        }
        for element in elements(body) {
            match element.tag_name().name() {
                "p" => self.word_paragraph(element, depth, word),
                "tbl" => self.word_table(element, word),
                "sdt" => {
                    if let Some(content) = child(element, "sdtContent") {
                        self.word_body(content, depth + 1, word);
                    }
                }
                "ins" | "moveTo" | "customXml" | "smartTag" => self.word_body(element, depth + 1, word),
                "AlternateContent" => {
                    if let Some(choice) = child(element, "Choice") {
                        self.word_body(choice, depth + 1, word);
                    }
                }
                _ => {}
            }
        }
    }
    fn word_paragraph(&mut self, paragraph: Node, depth: usize, word: &mut Word) {
        let properties = child(paragraph, "pPr");
        let style = val(properties, "pStyle");
        let title = style.and_then(|s| word.styles.get(s)).is_some_and(|s| s.name.eq_ignore_ascii_case("title"));
        let own = val(properties, "outlineLvl").and_then(|v| v.parse::<usize>().ok()).filter(|l| *l < 9);
        let heading = own.map(|l| l + 1).or_else(|| word.inherited(style, |s| s.outline).filter(|l| *l < 9).map(|l| l + 1)).unwrap_or(usize::from(title));
        let bold = heading == 0 && word.inherited(style, |s| s.bold).unwrap_or(false);
        let italic = word.inherited(style, |s| s.italic).unwrap_or(false);
        let mut block = Block { kind: if heading > 0 { Kind::Heading } else { Kind::Paragraph }, level: heading.min(6), title, ..Default::default() };
        block.align = match val(properties, "jc") { Some("center") => Align::Center, Some("right" | "end") => Align::Right, _ => Align::Left };
        let mut runs = Runs::default();
        word.runs(paragraph, &mut runs, bold, italic, false, 0);
        block.spans = tidy(runs.spans);

        let number = properties.and_then(|p| child(p, "numPr"));
        let styled = word.inherited(style, |s| s.number.clone());
        let list = val(number, "numId").map(str::to_owned).or_else(|| styled.clone());
        let level = val(number, "ilvl").and_then(|v| v.parse().ok()).unwrap_or_else(|| if styled.is_some() { style.and_then(|s| word.styles.get(s)).map_or(0, |s| s.level) } else { 0 });
        if let Some(list) = list.filter(|l| l != "0" && !block.spans.is_empty()) {
            if let Some(shape) = word.lists.get(&(list.clone(), level)).cloned() {
                let marker = word.marker(&list, level, &shape);
                if heading > 0 {
                    if shape.kind != "bullet" && !marker.is_empty() {
                        block.spans.insert(0, Span::plain(marker + " "));
                    }
                } else {
                    block.kind = Kind::Item;
                    block.level = level;
                    block.marker = marker;
                }
            }
        }
        let align = block.align;
        if visible(&block.spans) {
            self.add(block);
        } else if block.spans.is_empty() && properties.and_then(|p| child(p, "pBdr")).and_then(|b| child(b, "bottom")).is_some() {
            self.add(Block { kind: Kind::Rule, ..Default::default() });
        }
        for mut picture in runs.pictures {
            picture.align = align;
            self.add(picture);
        }
        for id in runs.boxes {
            if let Some(node) = paragraph.document().get_node(id) {
                self.word_body(node, depth + 1, word);
            }
        }
    }
    fn word_table(&mut self, table: Node, word: &mut Word) {
        let (mut rows, mut pictures) = (vec![], vec![]);
        for row in wrapped(table, "tr") {
            let mut cells = vec![];
            for cell in wrapped(row, "tc") {
                let mut runs = Runs::default();
                // Paragraphs of nested tables are listed in the same cell.
                for paragraph in named(cell, "p").filter(|p| !p.ancestors().skip(1).take_while(|a| *a != cell).any(|a| matches!(a.tag_name().name(), "txbxContent" | "Fallback"))) {
                    if !runs.spans.is_empty() {
                        runs.spans.push(Span::plain("\n"));
                    }
                    let style = val(child(paragraph, "pPr"), "pStyle");
                    word.runs(paragraph, &mut runs, word.inherited(style, |s| s.bold).unwrap_or(false), word.inherited(style, |s| s.italic).unwrap_or(false), false, 0);
                }
                let mut spans = runs.spans;
                while spans.last().is_some_and(|s| s.text.trim().is_empty()) {
                    spans.pop();
                }
                cells.push(tidy(spans));
                pictures.extend(runs.pictures);
                let wide = val(child(cell, "tcPr"), "gridSpan").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 40);
                cells.extend(std::iter::repeat_n(vec![], wide - 1));
            }
            rows.push(cells);
        }
        let header = rows.len() > 1 && named(table, "tblHeader").next().is_some();
        self.add_table(rows, header);
        for picture in pictures {
            self.add(picture);
        }
    }
}
