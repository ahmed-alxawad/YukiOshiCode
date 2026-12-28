//! Line endings for a replacement that spans lines. A line of the replacement that is also a line of the
//! replaced text keeps that line's ending, so untouched lines keep their bytes even in a file with mixed endings.

use super::text::{folded, trim_end_js};

const CRLF: &str = "\r\n";

/// The dominant ending of a text: `\r\n` or `\n` by count. `fallback` when they are equal or there is none.
pub fn line_ending(text: &str, fallback: &'static str) -> &'static str {
    if !text.contains(CRLF) {
        return if text.contains('\n') { "\n" } else { fallback };
    }
    let crlf = text.matches(CRLF).count();
    let lf = text.matches('\n').count() - crlf;
    match crlf.cmp(&lf) {
        std::cmp::Ordering::Equal => fallback,
        std::cmp::Ordering::Greater => CRLF,
        std::cmp::Ordering::Less => "\n",
    }
}

/// Whether some `\n` of the text is not preceded by `\r`.
fn has_bare_lf(text: &str) -> bool {
    text.bytes()
        .enumerate()
        .any(|(index, byte)| byte == b'\n' && (index == 0 || text.as_bytes()[index - 1] != b'\r'))
}

/// The replacement with its line breaks given endings from `region`, the text it replaces.
pub fn with_region_endings(region: &str, replacement: &str, fallback: &'static str) -> String {
    if !replacement.contains('\n') {
        return replacement.to_owned();
    }
    if !region.contains('\n') {
        return if fallback == "\n" {
            replacement.to_owned()
        } else {
            replacement.replace('\n', fallback)
        };
    }
    if fallback == "\n" && !region.contains(CRLF) {
        return replacement.to_owned();
    }
    if fallback == CRLF && !has_bare_lf(region) {
        return replacement.replace('\n', CRLF);
    }
    aligned_endings(region, replacement, fallback)
}

fn aligned_endings(region: &str, replacement: &str, fallback: &'static str) -> String {
    let before_lines = region_lines(region);
    let endings = region_endings(region);
    let after_lines: Vec<&str> = replacement.split('\n').collect();
    let before_keys: Vec<String> =
        before_lines.iter().map(|line| folded(trim_end_js(line))).collect();
    let after_keys: Vec<String> =
        after_lines.iter().map(|line| folded(trim_end_js(line))).collect();
    let source = align_lines(&before_keys, &after_keys);
    let mut out = String::with_capacity(replacement.len() + replacement.len() / 8);
    for (index, line) in after_lines.iter().enumerate() {
        out.push_str(line);
        if index + 1 < after_lines.len() {
            let ending = source[index].and_then(|position| endings.get(position).copied());
            out.push_str(ending.unwrap_or(fallback));
        }
    }
    out
}

/// The lines of a text without their endings, as `split(/\r?\n/)` gives them.
fn region_lines(region: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = region.split('\n').collect();
    let last = lines.len().saturating_sub(1);
    for line in lines.iter_mut().take(last) {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

/// The ending after each line break of the text, in order.
fn region_endings(region: &str) -> Vec<&'static str> {
    region
        .bytes()
        .enumerate()
        .filter(|&(_, byte)| byte == b'\n')
        .map(
            |(index, _)| {
                if index > 0 && region.as_bytes()[index - 1] == b'\r' { CRLF } else { "\n" }
            },
        )
        .collect()
}

/// For each line of `after`, the index of the `before` line it keeps (longest common subsequence), or the line
/// it takes the place of between kept lines. `None` for a line with no counterpart.
pub fn align_lines(before: &[String], after: &[String]) -> Vec<Option<usize>> {
    let width = after.len() + 1;
    let mut table = vec![0u32; (before.len() + 1) * width];
    for i in (0..before.len()).rev() {
        for j in (0..after.len()).rev() {
            table[i * width + j] = if before[i] == after[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut result = vec![None; after.len()];
    let mut gap_before: Vec<usize> = Vec::new();
    let mut gap_after: Vec<usize> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < before.len() && j < after.len() {
        if before[i] == after[j] {
            flush_gap(&mut result, &mut gap_before, &mut gap_after);
            result[j] = Some(i);
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            gap_before.push(i);
            i += 1;
        } else {
            gap_after.push(j);
            j += 1;
        }
    }
    gap_before.extend(i..before.len());
    gap_after.extend(j..after.len());
    flush_gap(&mut result, &mut gap_before, &mut gap_after);
    result
}

/// Pairs the lines between two kept lines in order; lines past the end of the removed ones get `None`.
fn flush_gap(result: &mut [Option<usize>], before: &mut Vec<usize>, after: &mut Vec<usize>) {
    for (position, &line) in after.iter().enumerate() {
        result[line] = before.get(position).copied();
    }
    before.clear();
    after.clear();
}
