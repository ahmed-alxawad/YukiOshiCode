//! The task layer: finds which fixed task a question is about. Each cue is a phrase with a
//! weight; a phrase counts when every one of its words is in the question. The task with the
//! highest total wins, and the first one in `TASKS` wins a tie.

use std::collections::BTreeSet;

use crate::record::TASKS;
use crate::text::{stem, within_one_edit};

/// A task is named only when its cues add up to this much; one weak word is not a task.
const MIN_TASK_SCORE: u32 = 2;
/// Words of a typing error are matched to a cue only when the typed word is not a word of
/// the handbook. Cues are at least this long for a typing error to count.
const MIN_CUE_FOR_TYPO: usize = 4;
const MIN_TYPO: usize = 3;

/// Cue phrases: (task, phrase, weight). Strong verbs weigh more than the nouns around them.
const CUES: &[(&str, &str, u32)] = &[
    ("start", "start", 1),
    ("start", "run", 1),
    ("start", "launch", 1),
    ("start", "begin", 1),
    ("start", "one prompt", 2),
    ("start", "one message", 2),
    ("start", "headless", 2),
    ("start", "screen", 2),
    ("start", "interface", 2),
    ("start", "first message", 2),
    ("start", "print", 1),
    ("start", "exec", 1),
    ("continue", "continue", 3),
    ("continue", "resume", 3),
    ("continue", "fork", 3),
    ("continue", "conversation", 2),
    ("continue", "chat", 2),
    ("continue", "session", 1),
    ("continue", "again", 1),
    ("continue", "last", 1),
    ("continue", "earlier", 1),
    ("continue", "old", 1),
    ("stop", "stop", 4),
    ("stop", "kill", 4),
    ("stop", "cancel", 4),
    ("stop", "halt", 4),
    ("stop", "interrupt", 4),
    ("stop", "abort", 4),
    ("stop", "terminate", 4),
    ("stop", "pause", 2),
    ("stop", "quit", 2),
    ("stop", "end", 2),
    ("permissions", "permission", 3),
    ("permissions", "approval", 3),
    ("permissions", "approve", 3),
    ("permissions", "bypass", 3),
    ("permissions", "dangerously", 3),
    ("permissions", "read only", 3),
    ("permissions", "allow", 2),
    ("permissions", "deny", 2),
    ("permissions", "forbid", 2),
    ("permissions", "ask", 2),
    ("permissions", "skip", 2),
    ("permissions", "mode", 2),
    ("permissions", "unattended", 2),
    ("permissions", "no prompt", 3),
    ("permissions", "edit", 1),
    ("permissions", "tool", 1),
    ("permissions", "question", 2),
    ("model", "model", 2),
    ("model", "effort", 2),
    ("model", "variant", 2),
    ("model", "haiku", 2),
    ("model", "sonnet", 2),
    ("model", "opus", 2),
    ("model", "cheap", 1),
    ("model", "cheaper", 1),
    ("model", "cheapest", 1),
    ("model", "provider", 1),
    ("output", "output", 3),
    ("output", "json", 2),
    ("output", "format", 3),
    ("output", "stream", 2),
    ("output", "answer", 2),
    ("output", "lines", 2),
    ("output", "event", 2),
    ("output", "save", 2),
    ("output", "final", 1),
    ("output", "result", 1),
    ("output", "machine", 1),
    ("subagents", "subagent", 3),
    ("subagents", "agent", 2),
    ("subagents", "delegate", 2),
    ("subagents", "nest", 2),
    ("subagents", "helper", 1),
    ("subagents", "child", 1),
    ("background", "background", 3),
    ("background", "bg", 2),
    ("background", "detached", 2),
    ("background", "job", 1),
    ("background", "later", 1),
    ("background", "wait", 1),
    ("mcp", "mcp", 3),
    ("mcp", "server", 2),
    ("mcp", "url", 1),
    ("mcp", "remote", 1),
    ("mcp", "connect", 1),
    ("settings", "setting", 3),
    ("settings", "config", 3),
    ("settings", "configuration", 2),
    ("settings", "path", 2),
    ("settings", "env", 2),
    ("settings", "theme", 2),
    ("settings", "doctor", 2),
    ("settings", "variable", 1),
    ("settings", "location", 1),
    ("instructions", "instruction", 3),
    ("instructions", "agents.md", 3),
    ("instructions", "claude.md", 3),
    ("instructions", "rule", 2),
    ("instructions", "remember", 2),
    ("instructions", "customization", 2),
    ("usage", "usage", 3),
    ("usage", "quota", 3),
    ("usage", "limit", 3),
    ("usage", "budget", 3),
    ("usage", "left", 2),
    ("usage", "cost", 2),
    ("usage", "spend", 2),
    ("usage", "money", 2),
    ("usage", "token", 2),
    ("usage", "price", 2),
    ("signin", "login", 3),
    ("signin", "logout", 3),
    ("signin", "log out", 3),
    ("signin", "auth", 3),
    ("signin", "sign", 2),
    ("signin", "signin", 2),
    ("signin", "account", 2),
    ("signin", "credential", 2),
    ("sandbox", "sandbox", 3),
    ("sandbox", "isolate", 2),
    ("sandbox", "restrict", 2),
    ("sandbox", "jail", 2),
    ("sandbox", "firewall", 2),
    ("sandbox", "contain", 1),
    ("exit", "exit code", 3),
    ("exit", "exit status", 3),
    ("exit", "return code", 3),
    ("exit", "error", 2),
    ("exit", "fail", 2),
    ("exit", "failure", 2),
    ("exit", "exit", 1),
    ("exit", "zero", 1),
];

/// Score of every task for a question, in the order of `TASKS`. `question` holds the stemmed
/// words of the question and `vocab` the stemmed words of the handbook.
pub fn scores(question: &[String], vocab: &BTreeSet<String>) -> Vec<u32> {
    let mut out = vec![0; TASKS.len()];
    for (task, phrase, weight) in CUES {
        let Some(index) = TASKS.iter().position(|known| known == task) else {
            continue;
        };
        if phrase.split(' ').all(|word| is_found(&stem(word), question, vocab)) {
            out[index] += weight;
        }
    }
    out
}

/// The task with the highest score, or none when no cue was found.
pub fn best(scores: &[u32]) -> Option<&'static str> {
    let mut winner: Option<(usize, u32)> = None;
    for (index, &score) in scores.iter().enumerate() {
        if score >= MIN_TASK_SCORE && winner.is_none_or(|(_, top)| score > top) {
            winner = Some((index, score));
        }
    }
    winner.map(|(index, _)| TASKS[index])
}

/// The tasks nearest to a question, highest score first, for a refusal to offer. Only tasks
/// that `allowed` accepts are offered.
pub fn nearest(scores: &[u32], allowed: impl Fn(&str) -> bool, count: usize) -> Vec<&'static str> {
    let mut order: Vec<usize> = (0..TASKS.len()).filter(|&i| allowed(TASKS[i])).collect();
    order.sort_by(|&a, &b| scores[b].cmp(&scores[a]));
    order.into_iter().take(count).map(|i| TASKS[i]).collect()
}

fn is_found(cue: &str, question: &[String], vocab: &BTreeSet<String>) -> bool {
    question.iter().any(|word| matches_cue(word, cue, vocab))
}

/// True when a (stemmed) word of a question is this cue word, or a typing error of it.
fn matches_cue(word: &str, cue: &str, vocab: &BTreeSet<String>) -> bool {
    word == cue
        || (cue.chars().count() >= MIN_CUE_FOR_TYPO
            && word.chars().count() >= MIN_TYPO
            && !vocab.contains(word)
            && within_one_edit(word, cue))
}

/// True when the (stemmed) word is one of the cue words of this task. Such a word says which
/// task a question is about, so it is no evidence for one record of that task.
pub fn is_cue_word(task: &str, word: &str, vocab: &BTreeSet<String>) -> bool {
    CUES.iter()
        .filter(|(known, _, _)| *known == task)
        .flat_map(|(_, phrase, _)| phrase.split(' '))
        .any(|cue| matches_cue(word, &stem(cue), vocab))
}
