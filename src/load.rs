// Reading files, always off the thread that draws.
use crate::archive::{self, Contents};
use crate::document::Document;
use crate::pdf::{self, Pdf};
use crate::tables::{Book, Sheet};
use crate::wide;
use std::sync::Arc;
use std::path::{Path, PathBuf};
use windows::core::*;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>, // premultiplied BGRA
}
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
}
pub enum Content {
    Picture(Pixels),
    Text(String),
    Document(Document),
    Table(Arc<Book>, Arc<Sheet>),
    Zip(Contents),
    Pdf(Arc<Pdf>, Option<Pixels>),
    Media { video: bool, icon: Option<Pixels> },
    Folder(Vec<Entry>, bool),
    Card { icon: Option<Pixels>, lines: Vec<String> },
}
const PICTURES: &str = " jpg jpeg jfif png gif bmp webp tif tiff ico heic heif avif ";
const TEXTS: &str = " txt md log csv tsv json xml yml yaml ini cfg conf toml cs js ts tsx jsx py html htm css scss sql ps1 bat cmd sh c h cpp hpp java rs go php rb lua srt vtt reg gitignore env ";

const VIDEOS: &str = " mp4 m4v mov mkv webm avi wmv ";
const SOUNDS: &str = " mp3 m4a wav flac aac ogg wma ";
const TABLES: &str = " xlsx xlsm xltx xltm ods ots csv tsv tab ";
const DOCUMENTS: &str = " docx docm dotx dotm odt ott odp rtf pptx pptm ppsx potx md markdown mdown mkd mdx ";

fn listed(list: &str, path: &Path) -> bool {
    // Names such as .gitignore are all extension.
    let kind = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).or_else(|| path.file_name().and_then(|n| n.to_string_lossy().strip_prefix('.').map(str::to_ascii_lowercase)));
    kind.is_some_and(|k| list.contains(&format!(" {k} ")))
}pub fn online_only(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & 0x441000 != 0)
}
// `limit` is the largest content, in units of the screen's scale.
pub fn load(path: &Path, limit: (f32, f32), scale: f32) -> Content {
    if path.is_dir() {
        let (entries, error) = folder(path);
        return Content::Folder(entries, error);
    }
    let shell = |pixels: f32| icon(path, (pixels * scale) as i32).ok();
    if !online_only(path) {
        if listed(PICTURES, path) {
            if let Ok(picture) = unsafe { picture(path, ((limit.0 * scale) as u32, (limit.1 * scale) as u32)) } {
                return Content::Picture(picture);
            }
        }
        if (listed(VIDEOS, path) || listed(SOUNDS, path)) && crate::mpv::available() {
            let video = listed(VIDEOS, path);
            return Content::Media { video, icon: if video { None } else { shell(56.0) } };
        }
        if listed(" pdf ", path) {
            if let Some(pdf) = Pdf::open(path) {
                let width = (pdf::page_width(limit, pdf.ratios[0], scale) * scale).round() as u32;
                let first = pdf.render(0, width, || true);
                return Content::Pdf(pdf, first);
            }
        }
        if listed(" zip ", path) {
            if let Some(contents) = archive::read(path) {
                return Content::Zip(contents);
            }
        }
        if listed(TABLES, path) {
            if let Ok(book) = Book::open(path) {
                let sheet = book.load(0);
                if sheet.wait().is_ok() {
                    return Content::Table(book, sheet);
                }
            }
        }
        if listed(DOCUMENTS, path) {
            if let Ok(file) = Document::open(path) {
                if !file.blocks.is_empty() {
                    return Content::Document(file);
                }
            }
        }
        if listed(TEXTS, path) {
            if let Some(text) = text(path) {
                return Content::Text(text);
            }
        }
    }
    Content::Card { icon: shell(112.0), lines: facts(path) }
}
// What the card of a file says.
pub fn facts(path: &Path) -> Vec<String> {
    let mut lines = vec![path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()];
    if let Ok(changed) = std::fs::metadata(path).and_then(|m| m.modified()) {
        lines.push(format!("Modificado: {}", crate::numbers::local_time(changed)));
    }
    lines.retain(|l| !l.is_empty());
    lines
}pub fn size(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit < 4 {
        value /= 1024.0;
        unit += 1;
    }
    let text = if unit == 0 || value >= 100.0 { format!("{value:.0}") } else { format!("{value:.1}").replace('.', ",") };
    format!("{text} {}", ["B", "KB", "MB", "GB", "TB"][unit])
}
fn folder(path: &Path) -> (Vec<Entry>, bool) {
    use std::os::windows::fs::MetadataExt;
    let list = std::fs::read_dir(path);
    let error = list.is_err();
    let mut entries: Vec<Entry> = list.into_iter().flatten().flatten()
        .filter_map(|e| {
            let info = e.metadata().ok()?;
            (info.file_attributes() & 6 == 0).then(|| Entry { name: e.file_name().to_string_lossy().into_owned(), path: e.path(), folder: info.is_dir() })
        })
        .take(5000).collect();
    entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| {
        compare(&a.name, &b.name)
    }));
    (entries, error)
}
fn text(path: &Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: usize = 512 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(LIMIT as u64 + 1).read_to_end(&mut bytes).ok()?;
    let mut cut = bytes.len() > LIMIT;
    bytes.truncate(LIMIT);
    let utf16 = matches!(bytes.as_slice(), [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..]);
    if !utf16 && bytes.contains(&0) {
        return None; // binary
    }
    let mut text = crate::decoding::decode(&bytes);
    // One endless line has to be laid out whole.
    if text.len() > 65536 && text.split('\n').any(|l| l.len() > 20000) {
        let end = (0..=65536).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        text.truncate(end);
        cut = true;
    }
    if cut {
        text.push_str("\n…");
    }
    Some(text)
}unsafe fn wic() -> Result<IWICImagingFactory> {
    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
}
unsafe fn picture(path: &Path, limit: (u32, u32)) -> Result<Pixels> {
    let factory = wic()?;
    let name = wide(&path.to_string_lossy());
    let decoder = factory.CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
    decode(&factory, &decoder, limit)
}
// A picture held in memory.
pub fn picture_from(bytes: &[u8], limit: (u32, u32)) -> Result<Pixels> {
    unsafe {
        let factory = wic()?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        decode(&factory, &decoder, limit)
    }
}
unsafe fn decode(factory: &IWICImagingFactory, decoder: &IWICBitmapDecoder, limit: (u32, u32)) -> Result<Pixels> {
    let frame = decoder.GetFrame(0)?;
    let (mut width, mut height) = (0, 0);
    frame.GetSize(&mut width, &mut height)?;
    // Photos taken with the camera on its side.
    let turn = orientation(&frame);
    let sideways = matches!(turn, 6 | 8);
    let (natural_w, natural_h) = if sideways { (height, width) } else { (width, height) };
    let fit = (limit.0 as f64 / natural_w as f64).min(limit.1 as f64 / natural_h as f64).min(1.0);
    let (w, h) = (((width as f64 * fit).round() as u32).max(1), ((height as f64 * fit).round() as u32).max(1));
    let mut source: IWICBitmapSource = frame.cast()?;
    if fit < 1.0 {
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&source, w, h, WICBitmapInterpolationModeFant)?;
        source = scaler.cast()?;
    }
    let converter = factory.CreateFormatConverter()?;
    converter.Initialize(&source, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    source = converter.cast()?;
    let transform = match turn { 3 => WICBitmapTransformRotate180, 6 => WICBitmapTransformRotate90, 8 => WICBitmapTransformRotate270, _ => WICBitmapTransformRotate0 };
    if transform != WICBitmapTransformRotate0 {
        // The rotator asks for rows out of order: give it decoded memory.
        let memory = factory.CreateBitmapFromSource(&source, WICBitmapCacheOnLoad)?;
        let rotator = factory.CreateBitmapFlipRotator()?;
        rotator.Initialize(&memory, transform)?;
        source = rotator.cast()?;
    }
    let (mut width, mut height) = (0, 0);
    source.GetSize(&mut width, &mut height)?;
    let mut data = vec![0u8; (width * height * 4) as usize];
    source.CopyPixels(std::ptr::null(), width * 4, &mut data)?;
    Ok(Pixels { width, height, data })
}
unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    let Ok(reader) = frame.GetMetadataQueryReader() else { return 1 };
    for name in [w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")] {
        let mut value = PROPVARIANT::default();
        if reader.GetMetadataByName(name, &mut value).is_ok() {
            if let Ok(number) = u16::try_from(&value) {
                return number;
            }
        }
    }
    1
}
// The shell's icon or thumbnail of a file.
pub fn icon(path: &Path, pixels: i32) -> Result<Pixels> {
    unsafe {
        if path.is_dir() {
            if let Some(Ok(art)) = crate::art::folder(path).map(|a| picture(a, (pixels as u32, pixels as u32))) {
                return Ok(art);
            }
        }
        shell_icon(path, pixels)
    }
}
// The icon of a type (".txt", or "/" for folders), without opening any file.
pub fn type_icon(kind: &str, pixels: i32) -> Option<Pixels> {
    unsafe {
        if kind == "/" {
            return icon(Path::new(&std::env::var_os("SystemRoot")?), pixels).ok();
        }
        let name = wide(&format!("file{kind}"));
        let mut info = SHFILEINFOW::default();
        if SHGetFileInfoW(PCWSTR(name.as_ptr()), windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL, Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_USEFILEATTRIBUTES) == 0 {
            return None;
        }
        let result = from_icon(info.hIcon, pixels as u32);
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(info.hIcon);
        result.ok()
    }
}
unsafe fn from_icon(icon: windows::Win32::UI::WindowsAndMessaging::HICON, limit: u32) -> Result<Pixels> {
    let factory = wic()?;
    let bitmap = factory.CreateBitmapFromHICON(icon)?;
    let converter = factory.CreateFormatConverter()?;
    converter.Initialize(&bitmap, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    let scaler = factory.CreateBitmapScaler()?;
    scaler.Initialize(&converter, limit, limit, WICBitmapInterpolationModeFant)?;
    let mut data = vec![0u8; (limit * limit * 4) as usize];
    scaler.CopyPixels(std::ptr::null(), limit * 4, &mut data)?;
    Ok(Pixels { width: limit, height: limit, data })
}
unsafe fn shell_icon(path: &Path, pixels: i32) -> Result<Pixels> {
    let name = wide(&path.to_string_lossy());
    let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
    let bitmap = factory.GetImage(SIZE { cx: pixels, cy: pixels }, SIIGBF_BIGGERSIZEOK)?;
    let result = from_bitmap(bitmap, pixels as u32);
    let _ = DeleteObject(bitmap);
    result
}
unsafe fn from_bitmap(bitmap: HBITMAP, limit: u32) -> Result<Pixels> {
    let factory = wic()?;
    let mut info = BITMAP::default();
    GetObjectW(bitmap, std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as _));
    let (w, h) = (info.bmWidth.unsigned_abs(), info.bmHeight.unsigned_abs());
    let mut header = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
    let mut data = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    GetDIBits(dc, bitmap, 0, h, Some(data.as_mut_ptr() as _), &mut header, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if data.chunks_exact(4).all(|p| p[3] == 0) {
        data.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    // The shell gives premultiplied pixels already.
    let memory = factory.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, &data)?;
    let fit = (limit as f64 / w.max(h) as f64).min(1.0);
    if fit >= 1.0 {
        return Ok(Pixels { width: w, height: h, data });
    }
    let (nw, nh) = (((w as f64 * fit).round() as u32).max(1), ((h as f64 * fit).round() as u32).max(1));
    let scaler = factory.CreateBitmapScaler()?;
    scaler.Initialize(&memory, nw, nh, WICBitmapInterpolationModeFant)?;
    let mut data = vec![0u8; (nw * nh * 4) as usize];
    scaler.CopyPixels(std::ptr::null(), nw * 4, &mut data)?;
    Ok(Pixels { width: nw, height: nh, data })
}
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    let (x, y) = (wide(a), wide(b));
    unsafe { StrCmpLogicalW(PCWSTR(x.as_ptr()), PCWSTR(y.as_ptr())) }.cmp(&0)
}
