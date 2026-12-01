// Optional folder artwork: PNG files (carpeta, descargas, imagenes, documentos,
// musica, videos, escritorio). Without them, Windows' own icons.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::core::GUID;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::*;

struct Art {
    known: HashMap<String, PathBuf>,
    generic: Option<PathBuf>,
}
fn clean(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('\\').to_lowercase()
}
fn art() -> &'static Art {
    static ART: OnceLock<Art> = OnceLock::new();
    ART.get_or_init(|| {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
        let root = local.join("Vistazo").join("iconos");
        let file = |name: &str| Some(root.join(format!("{name}.png"))).filter(|f| f.is_file());
        let places: [(GUID, &str); 6] = [(FOLDERID_Downloads, "descargas"), (FOLDERID_Pictures, "imagenes"), (FOLDERID_Documents, "documentos"), (FOLDERID_Music, "musica"), (FOLDERID_Videos, "videos"), (FOLDERID_Desktop, "escritorio")];
        let mut known = HashMap::new();
        for (id, name) in places {
            unsafe {
                if let (Some(file), Ok(text)) = (file(name), SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None)) {
                    known.insert(clean(Path::new(&text.to_string().unwrap_or_default())), file);
                    CoTaskMemFree(Some(text.0 as _));
                }
            }
        }
        Art { known, generic: file("carpeta") }
    })
}
pub fn folder(path: &Path) -> Option<&'static Path> {
    let art = art();
    art.known.get(&clean(path)).or(art.generic.as_ref()).map(PathBuf::as_path)
}
