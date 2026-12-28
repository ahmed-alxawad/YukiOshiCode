//! The change shown beside a permission question, in the form of jsdiff's `structuredPatch` and `formatPatch`.
//!
//! Origin: a port of the line diff and the patch writer of the `diff` package 8.0.4 (`libesm/diff/base.js`,
//! `libesm/diff/line.js` and `libesm/patch/create.js`), which the TypeScript tools use for the same purpose.
//! The package is BSD-3-Clause, Copyright (c) 2009-2015, Kevin Decker <kpdecker@gmail.com>. The algorithm, its
//! tie-breaking and its output are kept so that the patch text and the counts are the same.

use serde::Serialize;
use serde_json::{Value, json};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Added,
    Deleted,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileDiff {
    pub file: String,
    pub patch: String,
    pub status: Status,
    pub additions: usize,
    pub deletions: usize,
}

impl FileDiff {
    /// The shape the user interface receives in the `files` metadata of a question.
    pub fn to_value(&self) -> Value {
        json!({
            "file": self.file,
            "patch": self.patch,
            "status": self.status,
            "additions": self.additions,
            "deletions": self.deletions,
        })
    }
}

/// Lines of unchanged text kept before and after each change.
const CONTEXT: usize = 4;
const NO_NEWLINE: &str = "\\ No newline at end of file";
const UNDERLINE: &str = "===================================================================";

/// Larger than any list of lines, so that a sentinel bound never limits a diagonal.
const UNBOUNDED: isize = isize::MAX / 4;

/// The change from `before` to `after`. An empty side is shown as every line added or removed, which is the
/// patch the line diff would give, without running it.
pub fn file_diff(file: &str, before: &str, after: &str, status: Status) -> FileDiff {
    if before.is_empty() || after.is_empty() {
        return whole(file, before, after, status);
    }
    let (patch, additions, deletions) = patch_text(file, before, after);
    FileDiff { file: file.to_owned(), patch, status, additions, deletions }
}

fn header(file: &str) -> String {
    format!("Index: {file}\n{UNDERLINE}\n--- {file}\n+++ {file}\n")
}

fn whole(file: &str, before: &str, after: &str, status: Status) -> FileDiff {
    let added = before.is_empty();
    let text = if added { after } else { before };
    if text.is_empty() {
        return FileDiff {
            file: file.to_owned(),
            patch: header(file),
            status,
            additions: 0,
            deletions: 0,
        };
    }
    let sign = if added { "+" } else { "-" };
    let ended = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let count = 1 + body.matches('\n').count();
    let range =
        if added { format!("@@ -0,0 +1,{count} @@") } else { format!("@@ -1,{count} +0,0 @@") };
    let marker = if ended { "" } else { "\\ No newline at end of file\n" };
    let body = body.replace('\n', &format!("\n{sign}"));
    let patch = format!("{}{range}\n{sign}{body}\n{marker}", header(file));
    let (additions, deletions) = if added { (count, 0) } else { (0, count) };
    FileDiff { file: file.to_owned(), patch, status, additions, deletions }
}

/// jsdiff's `structuredPatch` followed by `formatPatch`, with the default context of four lines. Returns the
/// patch text and the number of added and removed lines in it.
fn patch_text(file: &str, before: &str, after: &str) -> (String, usize, usize) {
    let old_tokens = lines_of(before);
    let new_tokens = lines_of(after);
    let changes = diff_lines(&old_tokens, &new_tokens);
    let mut out = header(file);
    let (mut additions, mut deletions) = (0, 0);
    for mut hunk in hunks(&changes) {
        // The unified format writes the start of an empty range one lower than its position.
        if hunk.old_lines == 0 {
            hunk.old_start = hunk.old_start.saturating_sub(1);
        }
        if hunk.new_lines == 0 {
            hunk.new_start = hunk.new_start.saturating_sub(1);
        }
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
        ));
        for line in &hunk.lines {
            if line.starts_with('+') {
                additions += 1;
            } else if line.starts_with('-') {
                deletions += 1;
            }
            out.push_str(line);
            out.push('\n');
        }
    }
    (out, additions, deletions)
}

/// Lines with their own line ending kept, so `\r\n` and `\n` both end a line and a last line may lack one.
fn lines_of(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// One run of lines: unchanged, added or removed. The lines are borrowed from the texts being compared.
#[derive(Debug, Clone, Copy)]
struct Change<'a> {
    added: bool,
    removed: bool,
    lines: &'a [&'a str],
}

/// A run of equal kinds on a path through the edit graph, joined to the run before it. Runs are shared between
/// paths and freed when no path uses them.
#[derive(Debug)]
struct Run {
    count: usize,
    added: bool,
    removed: bool,
    previous: Option<Rc<Run>>,
}

impl Drop for Run {
    /// Frees a long chain one link at a time, so that a long diff cannot overflow the stack.
    fn drop(&mut self) {
        let mut next = self.previous.take();
        while let Some(link) = next {
            match Rc::try_unwrap(link) {
                Ok(mut run) => next = run.previous.take(),
                Err(_) => break,
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Path {
    old_pos: isize,
    last: Option<Rc<Run>>,
}

/// The best path on each diagonal. Diagonal `d` is stored at `d + offset`.
struct Diagonals {
    slots: Vec<Option<Path>>,
    offset: isize,
}

impl Diagonals {
    fn new(span: isize) -> Self {
        let size = usize::try_from(2 * span + 3).unwrap_or(0);
        Self { slots: vec![None; size], offset: span + 1 }
    }

    fn index(&self, diagonal: isize) -> usize {
        usize::try_from(diagonal + self.offset).unwrap_or(0)
    }

    fn get(&self, diagonal: isize) -> Option<&Path> {
        self.slots.get(self.index(diagonal)).and_then(Option::as_ref)
    }

    fn take(&mut self, diagonal: isize) -> Option<Path> {
        let index = self.index(diagonal);
        self.slots.get_mut(index).and_then(Option::take)
    }

    fn set(&mut self, diagonal: isize, path: Option<Path>) {
        let index = self.index(diagonal);
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = path;
        }
    }
}

fn len_of(lines: &[&str]) -> isize {
    isize::try_from(lines.len()).unwrap_or(UNBOUNDED)
}

/// The shortest edit script between two lists, as jsdiff's `diff` computes it with its default options.
fn diff_lines<'a>(old: &'a [&'a str], new: &'a [&'a str]) -> Vec<Change<'a>> {
    let old_len = len_of(old);
    let new_len = len_of(new);
    let max_edit = old_len + new_len;
    let mut diagonals = Diagonals::new(max_edit);
    let mut first = Path { old_pos: -1, last: None };
    let new_pos = extract_common(&mut first, old, new, 0);
    if first.old_pos + 1 >= old_len && new_pos + 1 >= new_len {
        return build(first.last.as_deref(), old, new);
    }
    diagonals.set(0, Some(first));
    let mut min_diagonal = -UNBOUNDED;
    let mut max_diagonal = UNBOUNDED;
    for edit_length in 1..=max_edit {
        let last_diagonal = max_diagonal.min(edit_length);
        let mut diagonal = min_diagonal.max(-edit_length);
        while diagonal <= last_diagonal {
            let remove = diagonals.take(diagonal - 1);
            let add = diagonals.get(diagonal + 1).cloned();
            let can_add = add.as_ref().is_some_and(|path| {
                let new_pos = path.old_pos - diagonal;
                0 <= new_pos && new_pos < new_len
            });
            let can_remove = remove.as_ref().is_some_and(|path| path.old_pos + 1 < old_len);
            let add = add.filter(|_| can_add);
            let remove = remove.filter(|_| can_remove);
            let Some(mut base) = choose_base(add, remove) else {
                diagonals.set(diagonal, None);
                diagonal += 2;
                continue;
            };
            let new_pos = extract_common(&mut base, old, new, diagonal);
            if base.old_pos + 1 >= old_len && new_pos + 1 >= new_len {
                return build(base.last.as_deref(), old, new);
            }
            if base.old_pos + 1 >= old_len {
                max_diagonal = max_diagonal.min(diagonal - 1);
            }
            if new_pos + 1 >= new_len {
                min_diagonal = min_diagonal.max(diagonal + 1);
            }
            diagonals.set(diagonal, Some(base));
            diagonal += 2;
        }
    }
    // The last edit length reaches the end of both lists, so the loop returns before it ends.
    Vec::new()
}

/// Picks the path to extend: an insertion when the removal path is further behind, otherwise a removal.
fn choose_base(add: Option<Path>, remove: Option<Path>) -> Option<Path> {
    match (add, remove) {
        (Some(add), Some(remove)) if remove.old_pos < add.old_pos => {
            Some(step(&add, true, false, 0))
        }
        (Some(_), Some(remove)) => Some(step(&remove, false, true, 1)),
        (Some(add), None) => Some(step(&add, true, false, 0)),
        (None, Some(remove)) => Some(step(&remove, false, true, 1)),
        (None, None) => None,
    }
}

/// Moves a path one edit further, extending the run it ends with when the kind matches.
fn step(path: &Path, added: bool, removed: bool, old_pos_increment: isize) -> Path {
    let old_pos = path.old_pos + old_pos_increment;
    match path.last.as_ref() {
        Some(last) if last.added == added && last.removed == removed => Path {
            old_pos,
            last: Some(Rc::new(Run {
                count: last.count + 1,
                added,
                removed,
                previous: last.previous.clone(),
            })),
        },
        _ => Path {
            old_pos,
            last: Some(Rc::new(Run { count: 1, added, removed, previous: path.last.clone() })),
        },
    }
}

/// Follows equal lines from the path along its diagonal, and returns the new-side position reached.
fn extract_common(path: &mut Path, old: &[&str], new: &[&str], diagonal: isize) -> isize {
    let old_len = len_of(old);
    let new_len = len_of(new);
    let mut old_pos = path.old_pos;
    let mut new_pos = old_pos - diagonal;
    let mut common = 0;
    while new_pos + 1 < new_len
        && old_pos + 1 < old_len
        && old[index(old_pos + 1)] == new[index(new_pos + 1)]
    {
        new_pos += 1;
        old_pos += 1;
        common += 1;
    }
    if common > 0 {
        path.last = Some(Rc::new(Run {
            count: common,
            added: false,
            removed: false,
            previous: path.last.take(),
        }));
    }
    path.old_pos = old_pos;
    new_pos
}

/// A position already checked to lie inside a list; anything else maps to the first line.
fn index(position: isize) -> usize {
    usize::try_from(position).unwrap_or(0)
}

/// Turns the chain of runs into changes, in order, each with the lines it holds.
fn build<'a>(last: Option<&Run>, old: &'a [&'a str], new: &'a [&'a str]) -> Vec<Change<'a>> {
    let mut runs: Vec<&Run> = Vec::new();
    let mut cursor = last;
    while let Some(run) = cursor {
        runs.push(run);
        cursor = run.previous.as_deref();
    }
    runs.reverse();
    let mut changes = Vec::with_capacity(runs.len());
    let (mut old_pos, mut new_pos) = (0, 0);
    for run in runs {
        if run.removed {
            changes.push(Change {
                added: false,
                removed: true,
                lines: &old[old_pos..old_pos + run.count],
            });
            old_pos += run.count;
        } else {
            changes.push(Change {
                added: run.added,
                removed: false,
                lines: &new[new_pos..new_pos + run.count],
            });
            new_pos += run.count;
            if !run.added {
                old_pos += run.count;
            }
        }
    }
    changes
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    old_start: usize,
    old_lines: usize,
    new_start: usize,
    new_lines: usize,
    lines: Vec<String>,
}

/// Groups changes into hunks with four lines of context, as jsdiff's `structuredPatch` does. A sentinel empty
/// run after the last change closes the final hunk.
fn hunks(changes: &[Change<'_>]) -> Vec<Hunk> {
    let mut diff = changes.to_vec();
    diff.push(Change { added: false, removed: false, lines: &[] });
    let mut out = Vec::new();
    let (mut old_range_start, mut new_range_start) = (0usize, 0usize);
    let (mut old_line, mut new_line) = (1usize, 1usize);
    let mut range: Vec<String> = Vec::new();
    for (position, current) in diff.iter().enumerate() {
        let lines = current.lines;
        if current.added || current.removed {
            if old_range_start == 0 {
                old_range_start = old_line;
                new_range_start = new_line;
                if position > 0 {
                    let previous = diff[position - 1].lines;
                    range = context_lines(&previous[previous.len().saturating_sub(CONTEXT)..]);
                    old_range_start -= range.len();
                    new_range_start -= range.len();
                }
            }
            let sign = if current.added { '+' } else { '-' };
            range.extend(lines.iter().map(|line| format!("{sign}{line}")));
            if current.added {
                new_line += lines.len();
            } else {
                old_line += lines.len();
            }
        } else {
            if old_range_start != 0 {
                if lines.len() <= CONTEXT * 2 && position + 2 < diff.len() {
                    range.extend(context_lines(lines));
                } else {
                    let context_size = lines.len().min(CONTEXT);
                    range.extend(context_lines(&lines[..context_size]));
                    out.push(Hunk {
                        old_start: old_range_start,
                        old_lines: old_line - old_range_start + context_size,
                        new_start: new_range_start,
                        new_lines: new_line - new_range_start + context_size,
                        lines: finish_lines(std::mem::take(&mut range)),
                    });
                    old_range_start = 0;
                    new_range_start = 0;
                }
            }
            old_line += lines.len();
            new_line += lines.len();
        }
    }
    out
}

fn context_lines(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| format!(" {line}")).collect()
}

/// Drops the line feed of each line. A line that has none is followed by the marker for a missing newline.
fn finish_lines(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    for line in raw {
        match line.strip_suffix('\n') {
            Some(body) => out.push(body.to_owned()),
            None => {
                out.push(line);
                out.push(NO_NEWLINE.to_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_side_lists_every_line() {
        let added = file_diff("a.txt", "", "x\ny\n", Status::Added);
        assert_eq!(added.patch, format!("{}@@ -0,0 +1,2 @@\n+x\n+y\n", header("a.txt")));
        assert_eq!((added.additions, added.deletions), (2, 0));
    }

    #[test]
    fn one_changed_line_has_one_hunk() {
        let diff = file_diff("f", "a\nb\nc\n", "a\nB\nc\n", Status::Modified);
        let body: Vec<&str> = diff.patch.lines().skip(4).collect();
        assert_eq!(body, vec!["@@ -1,3 +1,3 @@", " a", "-b", "+B", " c"]);
        assert_eq!((diff.additions, diff.deletions), (1, 1));
    }

    #[test]
    fn missing_final_newline_gets_marker() {
        let diff = file_diff("f", "a\nb", "a\nb\n", Status::Modified);
        assert!(diff.patch.contains("-b\n\\ No newline at end of file\n+b\n"));
    }

    #[test]
    fn long_run_chain_drops_without_recursion() {
        let mut last: Option<Rc<Run>> = None;
        for index in 0..200_000 {
            last = Some(Rc::new(Run {
                count: index,
                added: false,
                removed: false,
                previous: last.take(),
            }));
        }
        drop(last);
    }
}
