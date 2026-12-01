// Bytes to text: byte-order marks, UTF-8, otherwise Windows' Western alphabet.
use std::io::Read;
use std::path::Path;

pub fn read(path: &Path, limit: usize) -> std::io::Result<(String, bool)> {
    let mut data = Vec::new();
    std::fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut data)?;
    let cut = data.len() > limit;
    data.truncate(limit);
    Ok((decode(&data), cut))
}
pub fn decode(bytes: &[u8]) -> String {
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            // A cut can split the last character; anything earlier means it is not UTF-8.
            Err(e) if e.valid_up_to() + 4 > bytes.len() => String::from_utf8_lossy(bytes).into_owned(),
            Err(_) => western(bytes),
        },
    }
}
fn utf16(bytes: &[u8], join: fn([u8; 2]) -> u16) -> String {
    String::from_utf16_lossy(&bytes.chunks_exact(2).map(|c| join([c[0], c[1]])).collect::<Vec<_>>())
}
pub fn western(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned()
}
