// Markdown as blocks. Pictures are read only from the disk, next to the file; those
// on the web are shown by name, so opening a file never contacts anyone.
use crate::document::{tidy, Block, Document, Kind, Picture, Span};
use std::path::PathBuf;

type Chars = [char];

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}
fn heading(line: &str) -> Option<(usize, &str)> {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    let body = line.trim_start_matches(' ');
    let level = body.len() - body.trim_start_matches('#').len();
    let rest = &body[level..];
    if spaces > 3 || !(1..=6).contains(&level) || !(rest.trim().is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    // Closing signs.
    let text = rest.trim();
    let open = text.trim_end_matches('#');
    Some((level, if open.len() < text.len() && (open.is_empty() || open.ends_with(char::is_whitespace)) { open.trim() } else { text }))
}
// (indent, marker, text)
fn item(line: &str) -> Option<(&str, &str, &str)> {
    let (space, body) = line.split_at(indent(line));
    let length = if body.starts_with(['-', '*', '+']) {
        1
    } else {
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) || !body[digits..].starts_with(['.', ')']) {
            return None;
        }
        digits + 1
    };
    let rest = &body[length..];
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| (space, &body[..length], rest.trim_start()))
}
fn fence(line: &str) -> Option<(char, usize)> {
    let body = line.trim_start();
    let mark = body.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let length = body.chars().take_while(|c| *c == mark).count();
    (length >= 3 && !body[length..].contains('`')).then_some((mark, length))
}
fn is_fence(line: &str) -> bool {
    let body = line.trim_start();
    body.starts_with("```") || body.starts_with("~~~")
}
fn rule(line: &str) -> bool {
    let body = line.trim_start_matches(' ');
    line.len() - body.len() <= 3 && body.starts_with(['*', '-', '_']) && {
        let mark = body.chars().next().unwrap();
        body.chars().filter(|c| *c == mark).count() >= 3 && body.chars().all(|c| c == mark || c.is_whitespace())
    }
}
fn divider(line: &str) -> bool {
    let body = line.trim();
    let body = body.strip_prefix('|').unwrap_or(body);
    let body = body.strip_suffix('|').unwrap_or(body);
    body.split('|').all(|cell| {
        let cell = cell.trim();
        let dashes = cell.strip_prefix(':').unwrap_or(cell);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        !dashes.is_empty() && dashes.bytes().all(|b| b == b'-')
    })
}
// ![name](target)
fn image(text: &str) -> Option<&str> {
    let body = text.strip_prefix("![")?.strip_suffix(')')?;
    let (label, target) = body.split_once("](")?;
    if label.contains(']') {
        return None;
    }
    let target = target.trim_start();
    let target = target.strip_prefix('<').unwrap_or(target);
    let end = target.find(|c: char| c == ')' || c == '>' || c.is_whitespace()).unwrap_or(target.len());
    (end > 0 && !target[end..].contains(')')).then(|| &target[..end])
}

impl Document {
    pub(crate) fn read_markdown(&mut self, source: &str) {
        let source = source.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines: Vec<&str> = source.split('\n').collect();
        // Front matter: shown as it is.
        if lines.len() > 2 && lines[0].trim_end() == "---" {
            if let Some(close) = (1..lines.len()).find(|i| matches!(lines[*i].trim_end(), "---" | "...")).filter(|i| *i <= 60) {
                self.code(&lines[1..close].to_vec());
                lines.drain(..=close);
            }
        }
        self.markdown(&lines, 0);
    }
    fn code<S: AsRef<str>>(&mut self, lines: &[S]) {
        // Long listings in pieces, so only what is on screen is laid out.
        for i in (0..lines.len().max(1)).step_by(120) {
            let text = lines.iter().skip(i).take(120).map(|l| l.as_ref()).collect::<Vec<_>>().join("\n").replace('\t', "    ");
            self.add(Block { kind: Kind::Code, spans: vec![Span::plain(text)], ..Default::default() });
        }
    }
    fn markdown(&mut self, lines: &[&str], quote: usize) {
        let mut paragraph: Vec<&str> = vec![];
        let mut comment = false;
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            i += 1;
            if comment {
                comment = !line.contains("-->");
                continue;
            }
            if line.trim_start().starts_with("<!--") {
                self.end_paragraph(&mut paragraph, quote);
                comment = !line.contains("-->");
                continue;
            }
            if line.trim().is_empty() {
                self.end_paragraph(&mut paragraph, quote);
                continue;
            }
            if let Some((mark, length)) = fence(line) {
                self.end_paragraph(&mut paragraph, quote);
                let depth = indent(line);
                let mut end = i;
                while end < lines.len() && !(lines[end].trim().len() >= length && lines[end].trim().chars().all(|c| c == mark)) {
                    end += 1;
                }
                let body: Vec<&str> = lines[i..end].iter().map(|l| if l.get(..depth).is_some_and(|s| s.trim().is_empty()) { &l[depth..] } else { l.trim_start() }).collect();
                self.code(&body);
                i = end + 1;
                continue;
            }
            if let Some((level, text)) = heading(line) {
                self.end_paragraph(&mut paragraph, quote);
                self.text(text, Kind::Heading, level, "");
                continue;
            }
            // Underlined headings.
            let under = line.trim();
            if !paragraph.is_empty() && line.len() - line.trim_start_matches(' ').len() <= 3 && (under.bytes().all(|b| b == b'=') || under.len() >= 2 && under.bytes().all(|b| b == b'-')) {
                let title = paragraph.drain(..).map(str::trim).collect::<Vec<_>>().join(" ");
                self.text(&title, Kind::Heading, if under.starts_with('=') { 1 } else { 2 }, "");
                continue;
            }
            if rule(line) {
                self.end_paragraph(&mut paragraph, quote);
                self.add(Block { kind: Kind::Rule, ..Default::default() });
                continue;
            }
            if line.trim_start().starts_with('>') {
                self.end_paragraph(&mut paragraph, quote);
                let mut inside = vec![];
                i -= 1;
                while i < lines.len() && !lines[i].trim().is_empty() && (lines[i].trim_start().starts_with('>') || item(lines[i]).is_none() && heading(lines[i]).is_none() && !is_fence(lines[i])) {
                    let text = lines[i].trim_start();
                    inside.push(match text.strip_prefix('>') {
                        Some(rest) => rest.strip_prefix(' ').unwrap_or(rest),
                        None => text,
                    });
                    i += 1;
                }
                if quote < 8 {
                    self.markdown(&inside, quote + 1);
                } else {
                    for text in inside {
                        self.text(text, Kind::Quote, quote, "");
                    }
                }
                continue;
            }
            if line.contains('|') && lines.get(i).is_some_and(|n| n.contains('-') && n.contains('|') && divider(n)) {
                self.end_paragraph(&mut paragraph, quote);
                let mut rows = vec![row(line)];
                i += 1;
                while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                    rows.push(row(lines[i]));
                    i += 1;
                }
                self.add_table(rows, true);
                continue;
            }
            if let Some((space, marker, text)) = item(line).filter(|(_, m, t)| paragraph.is_empty() || !t.is_empty() && (!m.as_bytes()[0].is_ascii_digit() || *m == "1." || *m == "1)")) {
                self.end_paragraph(&mut paragraph, quote);
                let mut marker = if marker.as_bytes()[0].is_ascii_digit() { marker } else { "•" };
                let mut text = text.to_owned();
                if text.len() > 3 && text.starts_with('[') && text[2..].starts_with(']') && text[3..].starts_with(char::is_whitespace) && matches!(text.as_bytes()[1], b' ' | b'x' | b'X') {
                    marker = if text.as_bytes()[1] == b' ' { "☐" } else { "☑\u{FE0E}" };
                    text = text[3..].trim_start().to_owned();
                }
                // Lines that go on with the same item.
                while i < lines.len() && !lines[i].trim().is_empty() && item(lines[i]).is_none() && heading(lines[i]).is_none() && !is_fence(lines[i]) && !lines[i].trim_start().starts_with('>') && !rule(lines[i]) {
                    text.push(' ');
                    text.push_str(lines[i].trim());
                    i += 1;
                }
                let columns: usize = space.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
                self.text(&text, Kind::Item, (columns / 2).min(8), marker);
                continue;
            }
            if paragraph.is_empty() && (line.starts_with("    ") || line.starts_with('\t')) && self.blocks.last().is_none_or(|b| b.kind != Kind::Item) {
                let mut code: Vec<&str> = vec![];
                i -= 1;
                while i < lines.len() && (lines[i].starts_with("    ") || lines[i].starts_with('\t') || lines[i].trim().is_empty()) {
                    code.push(lines[i].strip_prefix('\t').or_else(|| lines[i].get(4..)).unwrap_or(""));
                    i += 1;
                }
                while code.last().is_some_and(|l| l.trim().is_empty()) {
                    code.pop();
                }
                self.code(&code);
                continue;
            }
            paragraph.push(line);
        }
        self.end_paragraph(&mut paragraph, quote);
    }
    fn end_paragraph(&mut self, paragraph: &mut Vec<&str>, quote: usize) {
        if paragraph.is_empty() {
            return;
        }
        let mut text = String::new();
        let count = paragraph.len();
        for (i, line) in paragraph.drain(..).enumerate() {
            let hard = line.ends_with("  ") || line.ends_with('\\') || ends_with_break(line);
            text.push_str(line.trim_end_matches('\\').trim());
            if i + 1 < count {
                text.push(if hard { '\n' } else { ' ' });
            }
        }
        self.text(&text, if quote > 0 { Kind::Quote } else { Kind::Paragraph }, quote, "");
    }
    fn text(&mut self, text: &str, kind: Kind, level: usize, marker: &str) {
        let text = text.trim();
        if let Some(path) = image(text).and_then(|t| self.local_picture(t)) {
            self.add(Block { kind: Kind::Picture, picture: Some(Picture::File(path)), ..Default::default() });
            return;
        }
        let spans = inline(text);
        if spans.iter().any(|s| !s.text.trim().is_empty()) {
            self.add(Block { kind, level, marker: marker.into(), spans, ..Default::default() });
        }
    }
    fn local_picture(&self, target: &str) -> Option<PathBuf> {
        // No addresses, no network folders: only files in this folder or below it.
        if target.contains(':') || target.starts_with("//") || target.starts_with("\\\\") {
            return None;
        }
        let target = unescape(target.split(['?', '#']).next()?);
        let folder = self.path.parent()?.canonicalize().ok()?;
        let full = folder.join(target.trim_start_matches('/').replace('/', "\\")).canonicalize().ok()?;
        let info = full.metadata().ok()?;
        (full.starts_with(&folder) && info.is_file() && info.len() < 30 << 20 && !crate::load::online_only(&full)).then_some(full)
    }
}
fn ends_with_break(line: &str) -> bool {
    let line = line.trim_end();
    line.rfind("<br").is_some_and(|i| matches!(line[i + 3..].trim(), ">" | "/>"))
}
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut result, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        match (bytes[i], text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(code)) => {
                result.push(code);
                i += 3;
            }
            (b, _) => {
                result.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&result).into_owned()
}
fn row(line: &str) -> Vec<Vec<Span>> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = if line.ends_with('|') && !line.ends_with("\\|") { &line[..line.len() - 1] } else { line };
    let mut cells = vec![String::new()];
    let mut previous = ' ';
    for c in line.chars() {
        if c == '|' && previous != '\\' {
            cells.push(String::new());
        } else {
            cells.last_mut().unwrap().push(c);
        }
        previous = c;
    }
    cells.iter().map(|c| inline(&c.trim().replace("\\|", "|"))).collect()
}

pub fn inline(text: &str) -> Vec<Span> {
    let mut result = vec![];
    let chars: Vec<char> = text.chars().collect();
    parse(&chars, &Span::default(), &mut result, 0);
    tidy(result)
}
fn find(text: &Chars, from: usize, wanted: char) -> Option<usize> {
    (from..text.len()).find(|i| text[*i] == wanted)
}
fn run(text: &Chars, at: usize) -> usize {
    text[at..].iter().take_while(|c| **c == text[at]).count()
}
fn mark(c: char) -> bool {
    c.is_ascii_punctuation() || !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control() && !c.is_ascii()
}
fn parse(text: &Chars, look: &Span, result: &mut Vec<Span>, depth: usize) {
    let mut plain = String::new();
    macro_rules! flush {
        () => {
            if !plain.is_empty() {
                result.push(Span { text: entities(&std::mem::take(&mut plain)), ..look.clone() });
            }
        };
    }
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if depth > 10 {
            plain.push(c);
            i += 1;
            continue;
        }
        if c == '\\' && text.get(i + 1).is_some_and(|n| mark(*n)) {
            plain.push(text[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            let length = run(text, i);
            let mut end = i + length;
            let mut close = None;
            while let Some(at) = find(text, end, '`') {
                let n = run(text, at);
                if n == length {
                    close = Some(at);
                    break;
                }
                end = at + n;
            }
            if let Some(close) = close {
                flush!();
                let mut code: String = text[i + length..close].iter().collect();
                if code.chars().count() > 2 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                    code = code[1..code.len() - 1].to_owned();
                }
                result.push(Span { text: code, code: true, ..look.clone() });
                i = close + length;
                continue;
            }
            plain.extend(std::iter::repeat_n('`', length));
            i += length;
            continue;
        }
        let picture = c == '!' && text.get(i + 1) == Some(&'[');
        if c == '[' || picture {
            let open = i + usize::from(picture);
            if let Some(close) = matching(text, open, '[', ']') {
                let end = match text.get(close + 1) {
                    Some('(') => matching(text, close + 1, '(', ')'),
                    Some('[') => find(text, close + 2, ']'),
                    _ => None,
                };
                if let Some(end) = end {
                    flush!();
                    let label = &text[open + 1..close];
                    if picture {
                        let name: String = label.iter().collect();
                        result.push(Span { text: if name.is_empty() { "[imagen]".into() } else { format!("[{name}]") }, italic: true, ..look.clone() });
                    } else {
                        parse(label, &Span { link: true, ..look.clone() }, result, depth + 1);
                    }
                    i = end + 1;
                    continue;
                }
            }
        }
        if c == '<' && text.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic() || *n == '/' || *n == '!') {
            if let Some(end) = find(text, i, '>') {
                let tag: String = text[i + 1..end].iter().collect();
                flush!();
                let mail = tag.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !a.contains(|c: char| c.is_whitespace() || c == '/') && !b.is_empty() && !b.contains(char::is_whitespace));
                if tag.starts_with("http://") || tag.starts_with("https://") || tag.starts_with("mailto:") || mail {
                    result.push(Span { text: tag, link: true, ..look.clone() });
                } else if matches!(tag.to_ascii_lowercase().trim_end_matches('/').trim_end(), "br") {
                    result.push(Span { text: "\n".into(), ..look.clone() });
                }
                i = end + 1;
                continue;
            }
        }
        if matches!(c, '*' | '_' | '~') {
            let length = run(text, i);
            let take = if c == '~' { if length == 2 { 2 } else { 0 } } else { length.min(3) };
            let word_before = i > 0 && text[i - 1].is_alphanumeric();
            let space_after = text.get(i + length).is_none_or(|n| n.is_whitespace());
            if take > 0 && !space_after && !(c == '_' && word_before) {
                if let Some(end) = closing(text, i + length, c, take) {
                    plain.extend(std::iter::repeat_n(c, length - take));
                    flush!();
                    let inner = if c == '~' { Span { strike: true, ..look.clone() } } else { Span { bold: look.bold || take >= 2, italic: look.italic || take != 2, ..look.clone() } };
                    parse(&text[i + length..end], &inner, result, depth + 1);
                    i = end + take;
                    continue;
                }
            }
            plain.extend(std::iter::repeat_n(c, length));
            i += length;
            continue;
        }
        let starts = |s: &str| text[i..].iter().take(s.len()).copied().eq(s.chars());
        if c == 'h' && (i == 0 || !text[i - 1].is_alphanumeric()) && (starts("http://") || starts("https://")) {
            let mut end = i;
            while end < text.len() && !text[end].is_whitespace() && !"<>)]\"".contains(text[end]) {
                end += 1;
            }
            while end > i && ".,;:*_".contains(text[end - 1]) {
                end -= 1;
            }
            flush!();
            result.push(Span { text: text[i..end].iter().collect(), link: true, ..look.clone() });
            i = end;
            continue;
        }
        plain.push(c);
        i += 1;
    }
    flush!();
}
fn matching(text: &Chars, open: usize, left: char, right: char) -> Option<usize> {
    let (mut level, mut i) = (0, open);
    while i < text.len() && i < open + 4000 {
        match text[i] {
            '\\' => i += 1,
            c if c == left => level += 1,
            c if c == right => {
                level -= 1;
                if level == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}
fn closing(text: &Chars, from: usize, mark: char, count: usize) -> Option<usize> {
    let mut i = from;
    while i < text.len() {
        match text[i] {
            '\\' => i += 1,
            '`' => {
                if let Some(end) = find(text, i + 1, '`') {
                    i = end;
                }
            }
            c if c == mark => {
                let n = run(text, i);
                let space_before = text[i - 1].is_whitespace();
                let word_after = text.get(i + n).is_some_and(|c| c.is_alphanumeric());
                if i > from && !space_before && !(mark == '_' && word_after) && (n == count || n > count && n != 2 && count != 1 || n == 3) {
                    return Some(i + n - count);
                }
                i += n - 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}
fn entities(text: &str) -> String {
    if !text.contains('&') {
        return text.into();
    }
    let mut result = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        result.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.char_indices().take(12).find(|(_, c)| *c == ';').map(|(i, _)| i);
        let found = end.and_then(|end| {
            let name = &rest[1..end];
            let code = match name.strip_prefix('#') {
                Some(n) => n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok()),
                None => [("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("nbsp", '\u{A0}'), ("copy", '©'), ("reg", '®'), ("trade", '™'), ("hellip", '…'), ("mdash", '—'), ("ndash", '–'), ("laquo", '«'), ("raquo", '»'), ("bull", '•'), ("middot", '·'), ("rarr", '→'), ("larr", '←'), ("times", '×'), ("deg", '°'), ("euro", '€'), ("aacute", 'á'), ("eacute", 'é'), ("iacute", 'í'), ("oacute", 'ó'), ("uacute", 'ú'), ("ntilde", 'ñ'), ("iquest", '¿'), ("iexcl", '¡')]
                    .into_iter().find(|(n, _)| *n == name).map(|(_, c)| c as u32),
            };
            code.and_then(char::from_u32).map(|c| (c, end))
        });
        match found {
            Some((c, end)) => {
                result.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                result.push('&');
                rest = &rest[1..];
            }
        }
    }
    result + rest
}
