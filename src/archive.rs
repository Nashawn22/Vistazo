// The contents of a .zip as a tree. Reads names, sizes and dates only; nothing is
// extracted.
use crate::package;
use std::collections::HashMap;
use std::path::Path;

const LIMIT: usize = 20000;
#[derive(Default)]
pub struct Node {
    pub name: String,
    pub folder: bool,
    pub expanded: bool,
    pub size: u64,
    pub modified: String,
    pub depth: usize,
    pub children: Vec<usize>,
}
pub struct Contents {
    pub nodes: Vec<Node>, // the first one is the root
    pub files: usize,
    pub size: u64,
    pub truncated: bool,
}
pub fn read(path: &Path) -> Option<Contents> {
    let mut zip = package::open(path).ok()?;
    let mut result = Contents { nodes: vec![Node { folder: true, expanded: true, ..Default::default() }], files: 0, size: 0, truncated: zip.len() > LIMIT };
    let mut folders: HashMap<(usize, String), usize> = HashMap::new();
    for i in 0..zip.len().min(LIMIT) {
        let Ok(entry) = zip.by_index_raw(i) else { continue };
        let full = entry.name().replace('\\', "/");
        let parts: Vec<&str> = full.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let folder = full.ends_with('/');
        let mut parent = 0;
        for (depth, part) in parts[..parts.len() - usize::from(!folder)].iter().take(64).enumerate() {
            let next = *folders.entry((parent, part.to_lowercase())).or_insert_with(|| {
                result.nodes.push(Node { name: (*part).into(), folder: true, depth, ..Default::default() });
                let new = result.nodes.len() - 1;
                result.nodes[parent].children.push(new);
                new
            });
            if !folder {
                result.nodes[next].size += entry.size();
            }
            parent = next;
        }
        if folder {
            continue;
        }
        let modified = entry.last_modified().filter(|d| d.year() > 1980).map(|d| format!("{:02}/{:02}/{} {:02}:{:02}", d.day(), d.month(), d.year(), d.hour(), d.minute())).unwrap_or_default();
        let depth = (parts.len() - 1).min(64);
        result.nodes.push(Node { name: parts[parts.len() - 1].into(), size: entry.size(), modified, depth, ..Default::default() });
        let new = result.nodes.len() - 1;
        result.nodes[parent].children.push(new);
        result.files += 1;
        result.size += entry.size();
    }
    for i in 0..result.nodes.len() {
        let mut children = std::mem::take(&mut result.nodes[i].children);
        children.sort_by(|a, b| {
            let (a, b) = (&result.nodes[*a], &result.nodes[*b]);
            b.folder.cmp(&a.folder).then_with(|| crate::load::compare(&a.name, &b.name))
        });
        result.nodes[i].children = children;
    }
    // A single main folder is open already; the ones inside it are not.
    let main: Vec<usize> = result.nodes[0].children.iter().copied().filter(|c| result.nodes[*c].folder).collect();
    if let [only] = main[..] {
        result.nodes[only].expanded = true;
    }
    Some(result)
}
