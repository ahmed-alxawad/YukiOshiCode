//! Search over the records. A question is first matched to a task (see `task`) and an agent
//! (named in the question or given as a filter). The records of that agent and task are ranked
//! by word score. Without a task, the words alone are scored: BM25 over weighted fields,
//! synonyms and one-letter corrections. A question that matches nothing well is refused,
//! with the nearest tasks. It needs no model, no network and no index file.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::record::{AGENTS, Record, SYSTEMS};
use crate::task;
use crate::text::{stem, within_one_edit, words, words_raw};

const K1: f64 = 1.2;
const B: f64 = 0.75;
const SYNONYM_WEIGHT: f64 = 0.6;
const CORRECTION_WEIGHT: f64 = 0.8;
/// Extra score when a query word is exactly a flag or command name in the record.
const FLAG_BOOST: f64 = 2.0;
/// Weight of the beginner phrases of a record ("asks") in the word score.
const ASK_WEIGHT: f64 = 2.0;
const MAX_HITS: usize = 3;
const MAX_QUERY: usize = 200;
const MAX_ANSWER: usize = 1600;
const MIN_CORRECTABLE: usize = 3;
/// A record answers a question by words only when this share of its content words appears in it.
const MIN_COVERAGE: f64 = 0.6;
/// A record of a named task must share at least this share of the content words, and one word.
const MIN_TASK_COVERAGE: f64 = 0.3;
/// Words that name a task in general ("start", "job") and tell nothing about the record.
const GENERIC_WORDS: &[&str] =
    &["start", "job", "task", "run", "out", "one", "new", "work", "file"];
/// Topics offered when a question gets no entry.
const NEAREST_TOPICS: usize = 3;
/// Agent names that a one-letter typing error may be corrected to.
const AGENT_NAMES: [&str; 4] = ["claude", "codex", "antigravity", "opencode"];
const MIN_AGENT_TYPO: usize = 4;

const HELP: &str = "Ask with an agent and a task, for example 'codex resume' or 'claude stop'. \
Tasks: start, continue, stop, permissions, model, output, subagents, background, mcp, settings, \
instructions, usage, signin, sandbox, exit.";

const SYNONYMS: &[(&str, &[&str])] = &[
    ("resume", &["continue", "session"]),
    ("continue", &["resume"]),
    ("kill", &["stop"]),
    ("cancel", &["stop"]),
    ("halt", &["stop"]),
    ("end", &["stop"]),
    ("background", &["bg", "detached"]),
    ("bg", &["background"]),
    ("headless", &["print", "noninteractive", "oneshot", "script"]),
    ("print", &["headless", "-p"]),
    ("script", &["headless", "json"]),
    ("json", &["output-format"]),
    ("output", &["format"]),
    ("format", &["output"]),
    ("permission", &["permissions", "approval", "allow"]),
    ("permissions", &["permission"]),
    ("approval", &["permission"]),
    ("allow", &["permission", "allowedtools"]),
    ("deny", &["disallowed", "disallowedtools"]),
    ("subagent", &["subagents", "agent", "delegate"]),
    ("subagents", &["subagent"]),
    ("delegate", &["subagent"]),
    ("mcp", &["server", "servers"]),
    ("server", &["mcp"]),
    ("settings", &["config", "configuration"]),
    ("config", &["settings"]),
    ("instructions", &["claude", "agents", "rules", "gemini"]),
    ("model", &["models"]),
    ("slash", &["command", "commands"]),
    ("tools", &["tool"]),
    ("tool", &["tools"]),
    ("exit", &["code", "status"]),
    ("code", &["exit"]),
    ("sandbox", &["sandboxed"]),
    ("antigravity", &["agy"]),
    ("agy", &["antigravity"]),
    ("claude", &["claude-code"]),
    ("usage", &["quota", "limit"]),
    ("quota", &["usage"]),
    ("trap", &["mistake", "warning"]),
    ("mistake", &["trap"]),
    ("read", &["result", "output", "logs"]),
    ("result", &["read", "output"]),
    ("logs", &["read"]),
    ("start", &["run", "launch"]),
    ("run", &["start"]),
    ("launch", &["start"]),
    ("stream", &["stream-json"]),
    ("msg", &["message"]),
    ("message", &["msg"]),
    ("cmd", &["command"]),
    ("dir", &["directory", "folder"]),
    ("env", &["environment"]),
];

/// Input of the `handbook.search` call.
#[derive(Debug, Clone, Deserialize)]
pub struct SearchParams {
    pub query: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub system: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// The answer to a search: the ids of the records it shows and their text, at most 1600
/// characters. Refused and help answers have no ids.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Answer {
    pub ids: Vec<String>,
    pub text: String,
}

struct Doc {
    record: usize,
    terms: HashMap<String, f64>,
    /// Words of the id, the command and the keywords: the names a record is known by.
    keys: BTreeSet<String>,
    /// Words of the command that are flags or slash commands, such as `--output-format`.
    flags: BTreeSet<String>,
    length: f64,
}

pub struct Index {
    records: Vec<Record>,
    docs: Vec<Doc>,
    df: HashMap<String, usize>,
    vocab: BTreeSet<String>,
    average: f64,
}

impl Index {
    pub fn new(records: Vec<Record>) -> Self {
        let docs: Vec<Doc> = records
            .iter()
            .enumerate()
            .filter(|(_, record)| record.offer)
            .map(|(index, record)| Doc::new(index, record))
            .collect();
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut vocab = BTreeSet::new();
        for doc in &docs {
            for term in doc.terms.keys() {
                *df.entry(term.clone()).or_insert(0) += 1;
                vocab.insert(term.clone());
            }
        }
        let total: f64 = docs.iter().map(|doc| doc.length).sum();
        let average = if docs.is_empty() { 1.0 } else { total / docs.len() as f64 };
        Self { records, docs, df, vocab, average }
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn get(&self, id: &str) -> Option<&Record> {
        self.records.iter().find(|record| record.id == id)
    }

    pub fn search(&self, params: &SearchParams) -> Result<Answer, String> {
        let query = params.query.trim();
        if query.chars().count() > MAX_QUERY {
            return Err(format!("a search is limited to {MAX_QUERY} characters"));
        }
        let raw: Vec<String> = words_raw(query).collect();
        if raw.is_empty() || raw == ["help"] {
            return Ok(Answer { ids: Vec::new(), text: HELP.to_string() });
        }
        let agent = match params.agent.as_deref() {
            Some(name) => Some(agent_id(name)?),
            None => self.named_agent(&raw),
        };
        let system = params.system.as_deref().map(system_id).transpose()?;
        let limit = params.limit.unwrap_or(MAX_HITS).clamp(1, MAX_HITS);

        let question: Vec<String> = words(query).collect();
        let scores = task::scores(&question, &self.vocab);
        let found = task::best(&scores);
        let answer = match (agent, found) {
            (Some(agent), Some(found)) => self.task_answer(agent, found, query, system, limit),
            (None, Some(found)) => self.lines_per_agent(found, query, system),
            (agent, None) => self.word_answer(query, agent, system, limit),
        };
        Ok(answer.unwrap_or_else(|| self.refusal(agent, &scores)))
    }

    /// The records of one agent and task, best word score first. None when there are none.
    fn task_answer(
        &self,
        agent: &str,
        task: &str,
        query: &str,
        system: Option<&str>,
        limit: usize,
    ) -> Option<Answer> {
        let terms = self.query_terms(query);
        let content = self.content_words(query, Some(task));
        let naming = self.naming_words(query, task);
        let total = self.docs.len() as f64;
        let mut scored: Vec<(f64, usize)> = self
            .docs
            .iter()
            .filter(|doc| {
                let record = &self.records[doc.record];
                record.agent == agent
                    && fits_task(doc, record, task, &content, &naming)
                    && available(record, system)
            })
            .filter(|doc| covers(doc, &content, MIN_TASK_COVERAGE))
            .map(|doc| (self.score(doc, &terms, total), doc.record))
            .collect();
        self.sort_by_score(&mut scored);
        scored.truncate(limit);
        (!scored.is_empty()).then(|| self.answer(&scored, system))
    }

    /// Records found by words alone, for questions with no task.
    fn word_answer(
        &self,
        query: &str,
        agent: Option<&str>,
        system: Option<&str>,
        limit: usize,
    ) -> Option<Answer> {
        let terms = self.query_terms(query);
        let content = self.content_words(query, None);
        let total = self.docs.len() as f64;
        let mut scored: Vec<(f64, usize)> = Vec::new();
        for doc in &self.docs {
            let record = &self.records[doc.record];
            if agent.is_some_and(|wanted| wanted != record.agent.as_str()) {
                continue;
            }
            if !available(record, system) || !answers_alone(doc, &content) {
                continue;
            }
            let score = self.score(doc, &terms, total);
            if score > 0.0 {
                scored.push((score, doc.record));
            }
        }
        self.sort_by_score(&mut scored);
        scored.truncate(limit);
        (!scored.is_empty()).then(|| self.answer(&scored, system))
    }

    /// For a question with a task and no agent: the best command of each agent, one line each.
    fn lines_per_agent(&self, task: &str, query: &str, system: Option<&str>) -> Option<Answer> {
        let terms = self.query_terms(query);
        let content = self.content_words(query, Some(task));
        let naming = self.naming_words(query, task);
        let total = self.docs.len() as f64;
        let mut ids = Vec::new();
        let mut lines = Vec::new();
        for (agent, _) in AGENTS {
            let mut best: Option<(f64, usize)> = None;
            for doc in &self.docs {
                let record = &self.records[doc.record];
                if record.agent != agent
                    || !fits_task(doc, record, task, &content, &naming)
                    || !available(record, system)
                {
                    continue;
                }
                let score = self.score(doc, &terms, total);
                if best.is_none_or(|(top, _)| score > top) {
                    best = Some((score, doc.record));
                }
            }
            match best {
                Some((_, index)) => {
                    let record = &self.records[index];
                    lines.push(format!("{}: {}", record.id, record.command));
                    ids.push(record.id.clone());
                }
                None => lines.push(format!("{agent}: no entry for {task}")),
            }
        }
        (!ids.is_empty()).then(|| Answer { ids, text: lines.join("\n") })
    }

    /// The refusal of a weak match: no record, and the nearest tasks to choose from.
    fn refusal(&self, agent: Option<&str>, scores: &[u32]) -> Answer {
        let nearest = task::nearest(
            scores,
            |task| agent.is_none_or(|agent| self.has_task(agent, task)),
            NEAREST_TOPICS,
        );
        let who = agent.unwrap_or("this question");
        let text = format!(
            "No entry for {who}. Nearest topics: {}. Ask again with one of them.",
            nearest.join(", ")
        );
        Answer { ids: Vec::new(), text }
    }

    fn has_task(&self, agent: &str, task: &str) -> bool {
        self.docs.iter().any(|doc| {
            let record = &self.records[doc.record];
            record.agent == agent && record.task == task
        })
    }

    /// The agent the question names, found by name or by a one-letter typing error. None when
    /// the question names no agent or names two.
    fn named_agent(&self, raw: &[String]) -> Option<&'static str> {
        let mut named: BTreeSet<&'static str> = BTreeSet::new();
        for word in raw {
            if let Ok(id) = agent_id(word) {
                named.insert(id);
            } else if let Some(id) = self.correct_agent(word) {
                named.insert(id);
            }
        }
        match named.len() {
            1 => named.into_iter().next(),
            _ => None,
        }
    }

    /// True when the word names an agent, or is a typing error of an agent name.
    fn is_agent_word(&self, word: &str) -> bool {
        agent_id(word).is_ok() || self.correct_agent(word).is_some()
    }

    fn correct_agent(&self, word: &str) -> Option<&'static str> {
        if word.chars().count() < MIN_AGENT_TYPO || self.vocab.contains(&stem(word)) {
            return None;
        }
        AGENT_NAMES
            .iter()
            .find(|name| within_one_edit(word, name))
            .and_then(|name| agent_id(name).ok())
    }

    fn answer(&self, scored: &[(f64, usize)], system: Option<&str>) -> Answer {
        let mut ids = Vec::new();
        let mut text = String::new();
        for (_, index) in scored {
            let record = &self.records[*index];
            let block = render(record, system);
            if text.len() + block.len() > MAX_ANSWER {
                break;
            }
            text.push_str(&block);
            ids.push(record.id.clone());
        }
        Answer { ids, text }
    }

    fn sort_by_score(&self, scored: &mut [(f64, usize)]) {
        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0).then_with(|| self.records[a.1].id.cmp(&self.records[b.1].id))
        });
    }

    fn score(&self, doc: &Doc, terms: &[(String, f64)], total: f64) -> f64 {
        terms
            .iter()
            .map(|(term, weight)| {
                let frequency = doc.terms.get(term).copied().unwrap_or(0.0);
                if frequency == 0.0 {
                    return 0.0;
                }
                let documents = self.df.get(term).copied().unwrap_or(0) as f64;
                let idf = (1.0 + (total - documents + 0.5) / (documents + 0.5)).ln();
                let norm = K1 * (1.0 - B + B * doc.length / self.average);
                let part = frequency * (K1 + 1.0) / (frequency + norm);
                let boost = if doc.flags.contains(term) { FLAG_BOOST } else { 0.0 };
                *weight * idf * (part + boost)
            })
            .sum()
    }

    /// Words of the question with their weights: the word itself, its correction and its synonyms.
    fn query_terms(&self, query: &str) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = Vec::new();
        for word in words(query) {
            let (resolved, weight) = if self.vocab.contains(&word) {
                (word.clone(), 1.0)
            } else {
                match self.correct(&word) {
                    Some(fixed) => (fixed, CORRECTION_WEIGHT),
                    None => (word.clone(), 1.0),
                }
            };
            push_term(&mut out, resolved.clone(), weight);
            for synonym in synonyms(&resolved).chain(synonyms(&word)) {
                push_term(&mut out, synonym, SYNONYM_WEIGHT);
            }
        }
        out
    }

    /// The question's words that say what it is about: no stop words, agent names, generic
    /// task words or, when a task is known, the cue words of that task.
    fn content_words(&self, query: &str, task: Option<&str>) -> Vec<String> {
        words(query)
            .filter(|word| !self.is_agent_word(word) && !GENERIC_WORDS.contains(&word.as_str()))
            .filter(|word| task.is_none_or(|task| !task::is_cue_word(task, word, &self.vocab)))
            .map(|word| {
                if self.vocab.contains(&word) {
                    word.clone()
                } else {
                    self.correct(&word).unwrap_or(word)
                }
            })
            .collect()
    }

    /// The words of the question that name the task, such as "background" or "bg" for a background
    /// task, in their stemmed form.
    fn naming_words(&self, query: &str, task: &str) -> Vec<String> {
        words(query).filter(|word| task::is_cue_word(task, word, &self.vocab)).collect()
    }

    /// The indexed word that differs from this one by one letter, the most common one first.
    fn correct(&self, word: &str) -> Option<String> {
        if word.chars().count() < MIN_CORRECTABLE {
            return None;
        }
        self.vocab
            .iter()
            .filter(|candidate| within_one_edit(word, candidate.as_str()))
            .max_by_key(|candidate| self.df.get(*candidate).copied().unwrap_or(0))
            .cloned()
    }
}

impl Doc {
    fn new(record: usize, source: &Record) -> Self {
        let mut terms = HashMap::new();
        add_words(&mut terms, &source.id.replace('-', " "), 3.0);
        add_words(&mut terms, &source.command, 3.0);
        add_words(&mut terms, &source.purpose, 2.0);
        add_words(&mut terms, &source.task, 2.0);
        add_words(&mut terms, &source.agent.replace('-', " "), 2.0);
        add_words(&mut terms, source.binary().unwrap_or(""), 2.0);
        add_words(&mut terms, &source.keywords.join(" "), 2.0);
        add_words(&mut terms, &source.asks.join(" "), ASK_WEIGHT);
        add_words(&mut terms, &source.explain, 1.0);
        add_words(&mut terms, &source.trap, 1.0);
        for system in SYSTEMS {
            add_words(&mut terms, source.note(system), 0.5);
        }
        let flags = words_raw(&source.command)
            .filter(|word| word.starts_with('-') || word.starts_with('/'))
            .collect();
        let mut keys: BTreeSet<String> = words(&source.id.replace('-', " ")).collect();
        keys.extend(words(&source.command));
        keys.extend(words(&source.keywords.join(" ")));
        let length = terms.values().sum();
        Self { record, terms, keys, flags, length }
    }
}

/// True when the record answers this task. A record with no task is not hidden by its missing
/// task: it fits when most content words of the question are in it, as for a question with no
/// task, and when it also has a word that names the task. Without that, it would answer on the
/// leftover words alone, such as "check" in a note about another command. A question with no
/// content word fits none of them.
fn fits_task(
    doc: &Doc,
    record: &Record,
    task: &str,
    content: &[String],
    naming: &[String],
) -> bool {
    if record.task.is_empty() {
        !content.is_empty()
            && covers(doc, content, MIN_COVERAGE)
            && naming.iter().any(|word| doc.terms.contains_key(word.as_str()))
    } else {
        record.task == task
    }
}

/// True when the record may be offered for this system (the sandbox is not checked here).
fn available(record: &Record, system: Option<&str>) -> bool {
    record.offer && system.is_none_or(|wanted| !record.not_on.iter().any(|off| off == wanted))
}

/// A question of words only is answered by a record that has most of its content words. One
/// word alone must be a name of the record, so that "folder" does not find every folder.
fn answers_alone(doc: &Doc, content: &[String]) -> bool {
    match content {
        [only] => doc.keys.contains(only),
        _ => covers(doc, content, MIN_COVERAGE),
    }
}

/// True when the record has at least `share` of the question's content words, and one of them.
fn covers(doc: &Doc, content: &[String], share: f64) -> bool {
    if content.is_empty() {
        return true;
    }
    let found = content.iter().filter(|word| doc.terms.contains_key(word.as_str())).count();
    found > 0 && found as f64 >= share * content.len() as f64
}

fn add_words(terms: &mut HashMap<String, f64>, text: &str, weight: f64) {
    for word in words(text) {
        *terms.entry(word).or_insert(0.0) += weight;
    }
}

fn push_term(out: &mut Vec<(String, f64)>, term: String, weight: f64) {
    match out.iter_mut().find(|(known, _)| *known == term) {
        Some(entry) => entry.1 = entry.1.max(weight),
        None => out.push((term, weight)),
    }
}

fn synonyms(word: &str) -> impl Iterator<Item = String> + '_ {
    SYNONYMS
        .iter()
        .filter(move |(from, _)| stem(from) == word)
        .flat_map(|(_, to)| to.iter().map(|other| stem(other)))
}

fn agent_id(name: &str) -> Result<&'static str, String> {
    match name.trim().to_lowercase().as_str() {
        "claude" | "claude-code" | "claude code" | "claudecode" => Ok("claude-code"),
        "codex" => Ok("codex"),
        "agy" | "antigravity" | "gemini" => Ok("antigravity"),
        "opencode" | "open-code" | "open code" => Ok("opencode"),
        other => Err(format!("unknown agent '{other}': use claude, codex, agy or opencode")),
    }
}

fn system_id(name: &str) -> Result<&'static str, String> {
    match name.trim().to_lowercase().as_str() {
        "linux" => Ok("linux"),
        "macos" | "mac" | "osx" | "darwin" => Ok("macos"),
        "windows" | "win" => Ok("windows"),
        other => Err(format!("unknown system '{other}': use {}", SYSTEMS.join(", "))),
    }
}

fn render(record: &Record, system: Option<&str>) -> String {
    let checked = if record.confirmed { "" } else { ", not confirmed" };
    let mut out = format!("{} [{} {}{}]\n", record.id, record.agent, record.version, checked);
    out.push_str(&format!("  {}\n", record.command));
    out.push_str(&format!("  {}\n", record.purpose));
    out.push_str(&format!("  {}\n", record.explain));
    if let Some(system) = system {
        out.push_str(&format!("  {system}: {}\n", record.note(system)));
    }
    if !record.trap.is_empty() {
        out.push_str(&format!("  Trap: {}\n", record.trap));
    }
    if !record.warning.is_empty() {
        out.push_str(&format!("  Warning: {}\n", record.warning));
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::record::TASKS;

    #[test]
    fn a_warning_and_a_whole_trap_are_shown_with_the_record() {
        let record: crate::Record = serde_json::from_str(
            r#"{"id":"x-one","agent":"codex","task":"start","purpose":"p","command":"codex exec \"t\"",
            "explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s",
            "confirmed":true,"trap":"First part. Second part.","warning":"Careful. Really careful."}"#,
        )
        .expect("record");
        let text = super::render(&record, None);
        assert!(text.contains("Trap: First part. Second part.\n"), "{text}");
        assert!(text.contains("Warning: Careful. Really careful.\n"), "{text}");
    }

    #[test]
    fn the_help_text_lists_every_task() {
        for task in TASKS {
            assert!(super::HELP.contains(task), "{task}");
        }
        assert!(super::HELP.chars().count() < 600);
    }
}
