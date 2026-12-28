//! Sniffs a media type from leading magic bytes, as `detectMediaType` in `packages/ai/src/utils/media-type.ts` does.

/// The media type named by a file's first bytes, or `None` when no known signature matches.
pub fn detect(bytes: &[u8]) -> Option<&'static str> {
    if starts_with(bytes, &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("image/png");
    }
    if starts_with(bytes, &[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if starts_with(bytes, b"GIF8") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && ascii(bytes, 0, 4) == "RIFF" {
        match ascii(bytes, 8, 12).as_str() {
            "WEBP" => return Some("image/webp"),
            "WAVE" => return Some("audio/wav"),
            "AVI " => return Some("video/x-msvideo"),
            _ => {}
        }
    }
    if bytes.len() >= 12
        && ascii(bytes, 0, 4) == "FORM"
        && matches!(ascii(bytes, 8, 12).as_str(), "AIFF" | "AIFC")
    {
        return Some("audio/aiff");
    }
    if starts_with(bytes, b"%PDF") {
        return Some("application/pdf");
    }
    if bytes.len() >= 12 && ascii(bytes, 4, 8) == "ftyp" {
        return Some(detect_mp4_family(bytes));
    }
    // EBML header: its DocType element names Matroska or WebM within the first few dozen bytes.
    if starts_with(bytes, &[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some(if ascii(bytes, 4, 64).contains("B\u{82}\u{88}matroska") {
            "video/x-matroska"
        } else {
            "video/webm"
        });
    }
    // ID3v2 tag: "ID3" and a major version of 2 to 4.
    if starts_with(bytes, b"ID3") && bytes.get(3).is_some_and(|major| (2..=4).contains(major)) {
        return Some("audio/mpeg");
    }
    if let Some(kind) = detect_frame_sync(bytes) {
        return Some(kind);
    }
    // An Ogg page; a Theora identification header in the first packet marks video.
    if starts_with(bytes, &[0x4f, 0x67, 0x67, 0x53, 0x00]) {
        return Some(if ascii(bytes, 28, 35) == "\u{80}theora" {
            "video/ogg"
        } else {
            "audio/ogg"
        });
    }
    if starts_with(bytes, b"fLaC") {
        return Some("audio/flac");
    }
    None
}

// The MP4 container is shared by AVIF, HEIC, QuickTime and M4A; the major brand tells them apart, and generic HEIF
// brands list `avif` or `avis` among the compatible brands that follow the minor version.
fn detect_mp4_family(bytes: &[u8]) -> &'static str {
    let brand = ascii(bytes, 8, 12);
    let box_end =
        (u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize).min(bytes.len());
    let compatible_count = box_end.saturating_sub(16) / 4;
    let compatible: Vec<String> =
        (0..compatible_count).map(|index| ascii(bytes, 16 + index * 4, 20 + index * 4)).collect();
    let generic = brand == "mif1" || brand == "msf1";
    let has_avif = compatible.iter().any(|item| item == "avif" || item == "avis");
    if brand == "avif" || brand == "avis" || (generic && has_avif) {
        return "image/avif";
    }
    if generic || matches!(brand.as_str(), "heic" | "heix" | "hevc" | "hevx") {
        return "image/heic";
    }
    match brand.as_str() {
        "qt  " => "video/quicktime",
        "M4A " => "audio/mp4",
        _ => "video/mp4",
    }
}

// AAC ADTS has a 12-bit sync and layer bits 00. An MPEG audio Layer II or III frame has an 11-bit sync, a defined
// version and valid bitrate and sample-rate bits. Layer I is left out because its header matches a UTF-16LE byte
// order mark.
fn detect_frame_sync(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 3 || bytes[0] != 0xff {
        return None;
    }
    if bytes[1] & 0xf6 == 0xf0 {
        return Some("audio/aac");
    }
    let layer = (bytes[1] >> 1) & 0x03;
    let is_mpeg = bytes[1] & 0xe0 == 0xe0
        && (bytes[1] >> 3) & 0x03 != 1
        && (layer == 1 || layer == 2)
        && bytes[2] >> 4 != 0x0f
        && (bytes[2] >> 2) & 0x03 != 0x03;
    is_mpeg.then_some("audio/mpeg")
}

fn starts_with(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.starts_with(prefix)
}

// The bytes in [start, end) read as Latin-1 characters, clipped to the input, as the TypeScript helper reads them.
fn ascii(bytes: &[u8], start: usize, end: usize) -> String {
    let start = start.min(bytes.len());
    let end = end.min(bytes.len());
    bytes[start..end].iter().map(|&byte| char::from(byte)).collect()
}

#[cfg(test)]
mod tests {
    use super::detect;

    #[test]
    fn recognises_the_common_signatures() {
        assert_eq!(detect(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(detect(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(detect(b"%PDF-1.7"), Some("application/pdf"));
        assert_eq!(detect(b"fLaC\0\0"), Some("audio/flac"));
        assert_eq!(detect(b"unknown bytes"), None);
    }

    #[test]
    fn tells_mp4_brands_apart() {
        let mut mp4 = vec![0, 0, 0, 0x18];
        mp4.extend_from_slice(b"ftypisom");
        mp4.extend_from_slice(&[0; 8]);
        assert_eq!(detect(&mp4), Some("video/mp4"));
        let mut avif = vec![0, 0, 0, 0x18];
        avif.extend_from_slice(b"ftypavif");
        avif.extend_from_slice(&[0; 8]);
        assert_eq!(detect(&avif), Some("image/avif"));
    }

    #[test]
    fn short_input_never_panics() {
        for length in 0..40 {
            let bytes = vec![0xff_u8; length];
            let _ = detect(&bytes);
        }
    }
}
