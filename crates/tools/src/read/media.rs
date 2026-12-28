//! Recognises images and PDFs by their first bytes, not by their name, and sends them as data URIs.

use base64::Engine;

/// The largest file sent as media; a bigger one is refused rather than read into memory.
pub const MAX_INGEST_BYTES: u64 = 20 * 1024 * 1024;

const MEDIA_TYPES: [&str; 5] =
    ["image/png", "image/jpeg", "image/gif", "image/webp", "application/pdf"];

/// A file the model receives as an attachment next to a short text line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub mime: &'static str,
    pub resource: String,
    pub bytes: Vec<u8>,
}

impl Media {
    pub fn new(mime: &'static str, resource: &str, bytes: Vec<u8>) -> Self {
        Self { mime, resource: resource.to_owned(), bytes }
    }

    /// The word the model reads before the file, such as "PDF read successfully".
    pub fn kind(&self) -> &'static str {
        if self.mime == "application/pdf" { "PDF" } else { "Image" }
    }

    pub fn data_uri(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.mime,
            base64::engine::general_purpose::STANDARD.encode(&self.bytes)
        )
    }
}

/// Whether a sniffed type is one the model accepts as an attachment.
pub fn is_media(mime: &str) -> bool {
    MEDIA_TYPES.contains(&mime)
}

/// The type the first bytes announce, for the types this port knows. `None` means text or an unknown
/// binary format.
pub fn detect(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bmp_header_fits(bytes) {
        return Some("image/bmp");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        return Some("image/webp");
    }
    pdf_after_text(bytes).then_some("application/pdf")
}

/// A Windows or OS/2 bitmap header whose pixel data starts after the header it names.
fn bmp_header_fits(bytes: &[u8]) -> bool {
    if bytes.len() < 18 || !bytes.starts_with(b"BM") {
        return false;
    }
    let pixels = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
    let dib = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    [12, 16, 40, 52, 56, 64, 108, 124].contains(&dib) && u64::from(pixels) >= 14 + u64::from(dib)
}

/// A PDF header that comes after some text in the first kilobyte, in a file that is otherwise binary.
fn pdf_after_text(bytes: &[u8]) -> bool {
    let window = &bytes[..bytes.len().min(1024)];
    match find_pdf_marker(window) {
        Some(index) => index > 0 && is_text(&bytes[..index]) && !is_text(bytes),
        None => false,
    }
}

/// The position of `%PDF-d.d`, then whitespace, then `%` and four bytes above 0x7f, as the pattern
/// `%PDF-\d\.\d\s*%[\x80-\xff]{4}` reads them.
fn find_pdf_marker(window: &[u8]) -> Option<usize> {
    (0..window.len()).find(|&index| pdf_marker_at(window, index))
}

fn pdf_marker_at(window: &[u8], index: usize) -> bool {
    let at = |offset: usize| window.get(index + offset).copied();
    if !window[index..].starts_with(b"%PDF-") {
        return false;
    }
    if !(at(5).is_some_and(|b| b.is_ascii_digit())
        && at(6) == Some(b'.')
        && at(7).is_some_and(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let mut position = index + 8;
    while window.get(position).is_some_and(|&byte| is_js_space(byte)) {
        position += 1;
    }
    window.get(position) == Some(&b'%')
        && window
            .get(position + 1..position + 5)
            .is_some_and(|run| run.iter().all(|&byte| byte >= 0x80))
}

/// The whitespace that JavaScript's `\s` matches among the single-byte characters.
fn is_js_space(byte: u8) -> bool {
    matches!(byte, 9..=13 | 32 | 0xa0)
}

/// Whether bytes read as text: no NUL, valid UTF-8 (an unfinished character at the end is allowed, since the
/// sample may cut it), and at most 30 percent control characters.
pub fn is_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.contains(&0) || !valid_utf8_prefix(bytes) {
        return false;
    }
    let controls = bytes.iter().filter(|&&byte| byte < 9 || (byte > 13 && byte < 32)).count();
    (controls as f64) / (bytes.len() as f64) <= 0.3
}

fn valid_utf8_prefix(bytes: &[u8]) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none(),
    }
}
