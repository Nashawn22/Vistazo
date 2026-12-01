// Prints what the readers understand of a file (built with --features dump).
use crate::{document, numbers, tables};
fn spans(list: &[document::Span]) -> String {
    list.iter().map(|s| format!("{}{}{}{}{}{}{{{}}}", if s.bold { "B" } else { "" }, if s.italic { "I" } else { "" }, if s.underline { "U" } else { "" }, if s.strike { "S" } else { "" }, if s.code { "C" } else { "" }, if s.link { "L" } else { "" }, s.text.replace('\n', "\\n"))).collect()
}
pub fn run() {
    use std::fmt::Write as _;
    let mut out = String::new();
    for path in std::env::args().skip(2) {
        let path = std::path::PathBuf::from(path);
        let kind = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let _ = writeln!(out, "== {}", path.file_name().unwrap().to_string_lossy());
        if kind == "codes" {
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                let (number, code) = line.split_once('\t').unwrap();
                let _ = writeln!(out, "{line} => {}", numbers::show(number.parse().unwrap(), Some(code), false));
            }
        } else if matches!(kind.as_str(), "xlsx" | "csv" | "tsv" | "ods") {
            let Ok(book) = tables::Book::open(&path) else { let _ = writeln!(out, "  error"); continue };
            for (i, name) in book.names.iter().enumerate() {
                let sheet = book.load(i);
                let failed = sheet.wait().is_err();
                while !sheet.rows_now().complete {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                let data = sheet.rows_now();
                let _ = writeln!(out, "[{name}] rows {} cols {} cut {} failed {failed}", data.rows.len(), data.columns, data.truncated);
                for row in &data.rows {
                    let _ = writeln!(out, "  {}", row.iter().map(|c| format!("{}{}{}", if c.bold { "*" } else { "" }, if c.right { ">" } else { "" }, c.text.replace('\n', "\\n").replace('\r', "\\r"))).collect::<Vec<_>>().join(" | "));
                }
            }
        } else if kind == "zip" {
            let _ = writeln!(out, "  {}", crate::archive::read(&path).map_or(0, |c| c.nodes.len()));
        } else {
            match document::Document::open(&path) {
                Err(_) => {
                    let _ = writeln!(out, "  error");
                }
                Ok(file) => {
                    for b in &file.blocks {
                        let cells = b.cells.iter().map(|c| spans(c)).collect::<Vec<_>>().join(" | ");
                        let picture = b.picture.as_ref().map(|p| format!(" pic {:.0}x{:.0} bytes {}", b.size.0, b.size.1, document::Document::picture_bytes(&file.path, p).map_or(-1, |d| d.len() as i64))).unwrap_or_default();
                        let _ = writeln!(out, "  {:?}{} {:?} [{}] {}{}{}{}", b.kind, b.level, b.align, b.marker, spans(&b.spans), cells, picture, if b.header { " H" } else { "" });
                    }
                }
            }
        }
    }
    use std::io::Write;
    std::io::stdout().write_all(out.as_bytes()).unwrap();
}
