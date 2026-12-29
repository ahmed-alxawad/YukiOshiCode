//! Attached files of a prompt: the chip labels such as `[Image 1]`, and the rules for
//! repeated images. Port of packages/tui/src/prompt/attachment.ts and content.ts.

use std::collections::HashSet;

use serde_json::Value;

fn field<'a>(file: &'a Value, key: &str) -> &'a str {
    file.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn mention_text(file: &Value) -> Option<&str> {
    file.pointer("/mention/text").and_then(Value::as_str).filter(|text| !text.is_empty())
}

fn metadata(file: &Value) -> (Option<&str>, Option<&str>) {
    (file.get("name").and_then(Value::as_str), file.get("description").and_then(Value::as_str))
}

fn kind_of(uri: &str) -> Option<&'static str> {
    if uri.starts_with("data:image/") {
        return Some("Image");
    }
    if uri.starts_with("data:application/pdf;") {
        return Some("PDF");
    }
    let lower = uri.to_ascii_lowercase();
    let local_video =
        uri.starts_with("file:") && [".mp4", ".mov", ".m4v"].iter().any(|end| lower.ends_with(end));
    (uri.starts_with("data:video/") || local_video).then_some("Video")
}

/// The label of a new chip for `file`, given the files already attached. The same image
/// keeps its label. `None` for a file that is not shown as a chip.
pub fn attachment_label(files: &[Value], file: &Value) -> Option<String> {
    let kind = kind_of(field(file, "uri"))?;
    if kind == "Image" {
        let existing = files.iter().find(|other| {
            field(other, "uri") == field(file, "uri")
                && metadata(other) == metadata(file)
                && mention_text(other).is_some()
        });
        if let Some(label) = existing.and_then(mention_text) {
            return Some(label.to_owned());
        }
    }
    let number = |other: &Value| {
        let label = mention_text(other)?;
        let inner = label.strip_prefix('[')?.strip_suffix(']')?.strip_prefix(kind)?;
        let digits = inner.strip_prefix(' ')?;
        digits.bytes().all(|byte| byte.is_ascii_digit()).then(|| digits.parse::<u64>().ok())?
    };
    let highest = files.iter().filter_map(number).max().unwrap_or(0);
    Some(format!("[{kind} {}]", highest.saturating_add(1)))
}

/// Keeps the first of the images that are the same bytes under the same chip.
pub fn deduplicate_images(files: &[Value]) -> Vec<Value> {
    let mut seen = HashSet::new();
    files
        .iter()
        .filter(|file| {
            let uri = field(file, "uri");
            match mention_text(file) {
                Some(label) if uri.starts_with("data:image/") => {
                    seen.insert((metadata(file), label, uri))
                }
                _ => true,
            }
        })
        .cloned()
        .collect()
}

/// The files to send after the text changed: the ones without a chip stay, the others are
/// replaced in order by the ones whose chips are still in the text.
pub fn keep_unmentioned(files: Option<&[Value]>, mentioned: Vec<Value>) -> Vec<Value> {
    let Some(files) = files else {
        return mentioned;
    };
    let mut tracked = mentioned.into_iter();
    files
        .iter()
        .filter_map(|file| match mention_text(file) {
            None => Some(file.clone()),
            Some(_) => tracked.next(),
        })
        .collect()
}

/// Drops the one line break at the end of a single line of pasted content.
pub fn normalize_prompt_content(content: &str) -> &str {
    let body = content.strip_suffix("\r\n").or_else(|| content.strip_suffix('\n'));
    match body {
        Some(body) if !body.contains(['\n', '\r']) => body,
        _ => content,
    }
}
