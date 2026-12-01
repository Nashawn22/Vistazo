// Parts inside Office and OpenDocument files, which are zip archives of XML.
// Names are compared without their namespace: the strict and the usual variants
// differ only there.
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use zip::ZipArchive;

pub type Archive = ZipArchive<BufReader<File>>;
pub type Links = HashMap<String, Link>;
#[derive(Clone)]
pub struct Link {
    pub kind: String,
    pub part: String,
}
#[derive(Debug)]
pub struct Bad;
pub type Result<T> = std::result::Result<T, Bad>;

pub fn open(path: &Path) -> Result<Archive> {
    ZipArchive::new(BufReader::new(File::open(path).map_err(|_| Bad)?)).map_err(|_| Bad)
}
pub fn bytes(zip: &mut Archive, part: &str, limit: u64) -> Option<Vec<u8>> {
    let entry = zip.by_name(part).ok()?;
    if entry.size() > limit {
        return None;
    }
    let mut data = Vec::with_capacity(entry.size() as usize);
    // The stated size can lie: never read more than the limit.
    entry.take(limit + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= limit).then_some(data)
}
pub fn text(zip: &mut Archive, part: &str) -> Option<String> {
    let data = bytes(zip, part, 80 << 20)?;
    Some(crate::decoding::decode(&data))
}
// Main part of an Office file, and what it links to.
pub fn main_part(zip: &mut Archive) -> Result<(String, Links)> {
    let part = links(zip, "").into_values().find(|l| l.kind.ends_with("/officeDocument")).ok_or(Bad)?.part;
    let list = links(zip, &part);
    Ok((part, list))
}
pub fn links(zip: &mut Archive, part: &str) -> Links {
    let (folder, name) = part.rfind('/').map_or(("", part), |i| part.split_at(i + 1));
    let mut result = Links::new();
    let Some(source) = text(zip, &format!("{folder}_rels/{name}.rels")) else { return result };
    let Ok(xml) = Document::parse(&source) else { return result };
    for item in xml.root_element().children().filter(Node::is_element) {
        if value(item, "TargetMode") == Some("External") {
            continue;
        }
        if let (Some(id), Some(target)) = (value(item, "Id"), value(item, "Target")) {
            result.insert(id.into(), Link { kind: value(item, "Type").unwrap_or("").into(), part: resolve(folder, target) });
        }
    }
    result
}
fn resolve(folder: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.into();
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for piece in target.split('/') {
        match piece {
            ".." => {
                parts.pop();
            }
            "" | "." => {}
            _ => parts.push(piece),
        }
    }
    parts.join("/")
}

pub fn value<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name() == name).map(|a| a.value())
}
pub fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| c.is_element() && c.tag_name().name() == name)
}
pub fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}
pub fn named<'a, 'i: 'a>(node: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    node.descendants().skip(1).filter(move |n| n.is_element() && n.tag_name().name() == name)
}
pub fn all_text(node: Node) -> String {
    node.descendants().filter(Node::is_text).filter_map(|n| n.text()).collect()
}
