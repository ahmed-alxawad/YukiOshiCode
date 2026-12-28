//! The short hint for a missed oldString, so the next attempt can succeed without reading the whole file:
//! newString is already there, or these are the lines closest to oldString, numbered as Read numbers them.

use super::matching::folded_contains;
use super::text::{has_letter_or_digit, hint_key, trim_js, utf16_len};
use std::collections::HashMap;

const CRLF: &str = "\r\n";
const HINT_LINES: usize = 12;
/// Longer lines are cut to this many UTF-16 units, as JavaScript counts them.
const HINT_LINE_UNITS: usize = 200;
const ALREADY_APPLIED: &str =
    "newString is already in the file, so this edit may already be applied.";

/// The hint for a miss, or `None` when there is nothing useful to say.
pub fn miss_hint(source: &str, old: &str, new: &str) -> Option<String> {
    let view = source.replace(CRLF, "\n");
    let replacement = new.replace(CRLF, "\n");
    if utf16_len(trim_js(&replacement)) >= 20 && folded_contains(&view, &replacement) {
        return Some(ALREADY_APPLIED.to_owned());
    }
    let lines: Vec<&str> = view.split('\n').collect();
    let search: Vec<String> = old.replace(CRLF, "\n").split('\n').map(hint_key).collect();
    let (start, count, wanted) = vote(&lines, &search)?;
    if count == 0 || count * 2 < wanted {
        return None;
    }
    let matched = matched_lines(&lines, &search, start);
    let from = *matched.first()?;
    let to = (matched.last()? + 1).min(from + HINT_LINES);
    let mut out = vec!["The closest lines in the file:".to_owned()];
    for (index, line) in lines.iter().enumerate().take(to).skip(from) {
        out.push(format!("{}: {}", index + 1, clip(line)));
    }
    Some(out.join("\n"))
}

/// Each line of oldString that has a letter or digit votes for the line numbers it matches, as offsets from
/// where oldString would start. Returns the best offset, its votes, and how many lines voted.
fn vote(lines: &[&str], search: &[String]) -> Option<(isize, usize, usize)> {
    let mut positions: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let key = hint_key(line);
        if has_letter_or_digit(&key) {
            positions.entry(key).or_default().push(index);
        }
    }
    // Offsets in the order they first got a vote, so that ties go to the earlier one as they do in the
    // TypeScript map.
    let mut votes: Vec<(isize, usize)> = Vec::new();
    let mut slot: HashMap<isize, usize> = HashMap::new();
    let mut wanted = 0;
    for (offset, key) in search.iter().enumerate() {
        if !has_letter_or_digit(key) {
            continue;
        }
        wanted += 1;
        for &index in positions.get(key).into_iter().flatten() {
            let diagonal = isize::try_from(index).ok()? - isize::try_from(offset).ok()?;
            match slot.get(&diagonal) {
                Some(&at) => votes[at].1 += 1,
                None => {
                    slot.insert(diagonal, votes.len());
                    votes.push((diagonal, 1));
                }
            }
        }
    }
    let (start, count) =
        votes.iter().fold((0, 0), |best, &vote| if vote.1 > best.1 { vote } else { best });
    Some((start, count, wanted))
}

/// The line numbers (zero based) of oldString's lines that agree with the file when it starts at `start`.
fn matched_lines(lines: &[&str], search: &[String], start: isize) -> Vec<usize> {
    search
        .iter()
        .enumerate()
        .filter_map(|(offset, key)| {
            let index = usize::try_from(start + isize::try_from(offset).ok()?).ok()?;
            let agrees = !key.is_empty() && index < lines.len() && hint_key(lines[index]) == *key;
            agrees.then_some(index)
        })
        .collect()
}

/// A line cut to the hint length, with an ellipsis when it was cut. TypeScript keeps the lone half of a
/// character pair that a cut splits; a Rust string cannot hold it, so its replacement character stands for it.
fn clip(line: &str) -> String {
    if utf16_len(line) <= HINT_LINE_UNITS {
        return line.to_owned();
    }
    let mut units = 0;
    let mut end = 0;
    let mut split = false;
    for value in line.chars() {
        let width = value.len_utf16();
        if units + width > HINT_LINE_UNITS {
            split = units < HINT_LINE_UNITS;
            break;
        }
        units += width;
        end += value.len_utf8();
    }
    let mut cut = line[..end].to_owned();
    if split {
        cut.push('\u{FFFD}');
    }
    format!("{cut}…")
}
