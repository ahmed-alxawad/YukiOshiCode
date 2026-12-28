//! Close names for a missing file: the same name in another case, the same stem with another extension,
//! a name that contains the requested one, and a typo in the stem. The best three are shown.

use super::recover::canonical;
use crate::collate;

const SHOWN: usize = 3;

/// Ranks a folder's entries against a missing name and keeps the best three, in order.
pub fn similar(names: &[String], requested: &str) -> Vec<String> {
    let name = requested.to_lowercase();
    let wanted = stem(&name);
    let typos = match utf16_len(wanted) {
        length if length < 3 => 0,
        length if length < 5 => 1,
        _ => 2,
    };
    let mut ranked: Vec<(u8, usize, &String)> = names
        .iter()
        .filter(|entry| entry.as_str() != requested)
        .filter_map(|entry| {
            let lower = entry.to_lowercase();
            let rank = tier(&lower, &name, wanted, typos)?;
            Some((rank, edit_distance(&lower, &name), entry))
        })
        .collect();
    ranked.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then(left.1.cmp(&right.1))
            .then_with(|| collate::compare(left.2, right.2))
    });
    ranked.into_iter().take(SHOWN).map(|item| item.2.clone()).collect()
}

/// The rank of a candidate, lower is better; `None` when it is not a suggestion at all.
fn tier(candidate: &str, name: &str, wanted: &str, typos: usize) -> Option<u8> {
    if candidate == name {
        return Some(1);
    }
    // Names that differ only by look-alike characters are what the recovery reads or deliberately skips.
    if canonical(candidate) == canonical(name) {
        return None;
    }
    let found = stem(candidate);
    if found == wanted {
        return Some(2);
    }
    let shorter = utf16_len(found).min(utf16_len(wanted));
    if shorter >= 3
        && (candidate.contains(name)
            || name.contains(candidate)
            || found.contains(wanted)
            || wanted.contains(found))
    {
        return Some(3);
    }
    // Long folders are scanned, so the cheap length test runs before the distance.
    let close = typos > 0
        && utf16_len(found).abs_diff(utf16_len(wanted)) <= typos
        && edit_distance(found, wanted) <= typos;
    close.then_some(4)
}

/// The name without its extension, the way `path.extname` splits it. A name that would be empty keeps itself.
fn stem(name: &str) -> &str {
    let extension = match name.rfind('.') {
        Some(index) if index > 0 && !name.chars().all(|character| character == '.') => {
            &name[index..]
        }
        _ => "",
    };
    let cut = &name[..name.len() - extension.len()];
    if cut.is_empty() { name } else { cut }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Levenshtein distance over UTF-16 code units, as the names are compared in the tool's own units.
fn edit_distance(left: &str, right: &str) -> usize {
    let a: Vec<u16> = left.encode_utf16().collect();
    let b: Vec<u16> = right.encode_utf16().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (row, &unit) in a.iter().enumerate() {
        let mut current = vec![row + 1; b.len() + 1];
        for (column, &other) in b.iter().enumerate() {
            let substitution = previous[column] + usize::from(unit != other);
            current[column + 1] =
                (previous[column + 1] + 1).min(current[column] + 1).min(substitution);
        }
        previous = current;
    }
    previous[b.len()]
}
