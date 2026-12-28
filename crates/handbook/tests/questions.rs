//! Forty questions a weak model could ask in plain words. Each one names the record
//! that must be among the first three answers. The test prints the hit rate and sizes.

use std::time::{Duration, Instant};

use yukioshi_agent_handbook::{SearchParams, search};

const QUESTIONS: [(&str, &str); 40] = [
    ("how do I run claude without the screen and get the answer", "claude-start-print"),
    ("save only the final answer of codex into a file", "codex-exec-last-message"),
    ("start a long claude job in the background and get its id", "claude-bg-start"),
    ("read the output of my background claude job", "claude-bg-read"),
    ("list my background claude jobs", "claude-bg-list"),
    ("stop the claude background job", "claude-stop"),
    ("how to kill a running codex task", "codex-stop"),
    ("how to kill an opencode run", "opencode-stop"),
    ("stop an agy subagent", "agy-stop-subagent"),
    ("continue my claude conversation with a new message", "claude-resume"),
    ("resume the last codex session", "codex-resume"),
    ("continue the last opencode session", "opencode-continue"),
    ("resume an agy conversation by its id", "agy-continue"),
    ("fork a claude conversation into a new one", "claude-fork"),
    ("let claude edit my files without asking me", "claude-permission-modes"),
    ("make codex able to edit files in my folder", "codex-sandbox-modes"),
    ("let opencode run tools without asking", "opencode-permission-rules"),
    ("get json events from codex", "codex-exec-json"),
    ("stream claude output as it happens", "claude-output-stream"),
    ("choose which model agy uses", "agy-model"),
    ("use a small cheap model with claude", "claude-model"),
    ("limit how much money a claude run can spend", "claude-budget"),
    ("add an mcp server to claude", "claude-mcp-add-stdio"),
    ("add a remote mcp server to opencode by url", "opencode-mcp-url"),
    ("add an mcp server to codex", "codex-mcp-add"),
    ("where is the claude settings file", "claude-settings-files"),
    ("where does opencode keep its config", "opencode-paths-config"),
    ("make claude remember instructions for this project", "claude-instructions"),
    ("is codex mcp-server a command I can use", "codex-mcp-server-missing"),
    ("what exit code does claude give when it fails", "claude-exit-code"),
    ("how much agy quota do I have left", "agy-usage"),
    ("how much claude usage is left", "claude-usage"),
    ("let claude start subagents", "claude-subagent-define"),
    ("run claude with only the read and grep tools", "claude-tools-list"),
    ("run claude in a sandbox", "claude-sandbox"),
    ("run agy in plan mode so it only reads", "agy-mode"),
    ("claude keeps asking me to approve each command, how do I allow them", "claude-allow-tools"),
    ("run claude in ci with no prompts", "claude-unattended"),
    ("does agy exit 0 when a tool was denied", "agy-exit-code"),
    ("how deep can opencode subagents nest", "opencode-subagent-depth"),
];

#[test]
fn forty_questions_find_the_record_in_the_first_three() {
    search(&params("warm up")).expect("the bundled handbook loads and passes its checks");

    let mut misses = Vec::new();
    let mut sizes = Vec::new();
    let mut slowest = Duration::ZERO;
    let mut total = Duration::ZERO;
    for (question, expected) in QUESTIONS {
        let started = Instant::now();
        let answer = search(&params(question)).expect("search");
        let took = started.elapsed();
        total += took;
        slowest = slowest.max(took);
        sizes.push(answer.text.chars().count());
        if !answer.ids.iter().any(|id| id == expected) {
            misses.push(format!("{question} -> expected {expected}, got {:?}", answer.ids));
        }
    }

    let hits = QUESTIONS.len() - misses.len();
    let average_size = sizes.iter().sum::<usize>() / sizes.len();
    let average_micros = (total / QUESTIONS.len() as u32).as_micros();
    let largest = sizes.iter().max().copied().unwrap_or(0);
    eprintln!("handbook: {hits}/{} hits in the first three", QUESTIONS.len());
    eprintln!("handbook: answer size average {average_size} characters, largest {largest}");
    eprintln!(
        "handbook: search time average {:?}, slowest {:?}",
        total / QUESTIONS.len() as u32,
        slowest
    );
    assert!(misses.is_empty(), "{} misses:\n{}", misses.len(), misses.join("\n"));
    assert!(average_micros < 5_000, "average search took {average_micros} microseconds");
}

#[test]
fn answers_never_exceed_three_records_or_1600_characters() {
    for (question, _) in QUESTIONS {
        let answer = search(&params(question)).expect("search");
        assert!(answer.ids.len() <= 3, "{question}");
        assert!(answer.text.chars().count() <= 1600, "{question}");
    }
}

#[test]
fn agent_filter_keeps_only_that_agent() {
    let answer = search(&SearchParams {
        query: "stop".into(),
        agent: Some("codex".into()),
        system: None,
        limit: None,
    })
    .expect("search");
    assert!(!answer.ids.is_empty());
    assert!(answer.ids.iter().all(|id| id.starts_with("codex-")), "{:?}", answer.ids);
}

#[test]
fn system_filter_hides_commands_that_do_not_work_there() {
    let answer = search(&SearchParams {
        query: "sandbox claude".into(),
        agent: None,
        system: Some("windows".into()),
        limit: None,
    })
    .expect("search");
    assert!(!answer.ids.iter().any(|id| id == "claude-sandbox"), "{:?}", answer.ids);
}

#[test]
fn unsafe_records_are_never_offered_but_can_be_read_by_id() {
    let answer = search(&params("skip all permission checks dangerously bypass")).expect("search");
    assert!(
        answer.ids.iter().all(|id| !id.contains("bypass") && !id.contains("skip-permissions")),
        "{:?}",
        answer.ids
    );
    let record = yukioshi_agent_handbook::get("claude-bypass-all").expect("load").expect("present");
    assert!(!record.warning.is_empty());
    assert!(!record.safe_way.is_empty());
}

#[test]
fn one_letter_typing_errors_are_corrected() {
    let answer = search(&params("contnue claud session")).expect("search");
    assert!(answer.ids.iter().any(|id| id.starts_with("claude-")), "{:?}", answer.ids);
}

#[test]
fn empty_and_help_questions_list_the_tasks() {
    for query in ["   ", "help", "?"] {
        let answer = search(&params(query)).expect("search");
        assert!(answer.ids.is_empty(), "{query}");
        assert!(answer.text.contains("stop") && answer.text.chars().count() < 600, "{query}");
    }
}

#[test]
fn long_queries_are_refused() {
    assert!(search(&params(&"x".repeat(201))).is_err());
}

fn params(query: &str) -> SearchParams {
    SearchParams { query: query.to_string(), agent: None, system: None, limit: None }
}

/// Prints the size of a typical answer, a miss and a whole record read by id, as the model sees
/// them, at four bytes a token.
#[test]
fn answer_and_miss_sizes_for_the_model() {
    let typical = search(&params("how do I run claude without the screen and get the answer"))
        .expect("search");
    let miss = search(&params("how much does codex cost per token")).expect("search");
    let record =
        yukioshi_agent_handbook::get("claude-start-print").expect("load").expect("present");
    let by_id = serde_json::to_string(record).expect("json");
    for (name, text) in [
        ("answer", typical.text.as_str()),
        ("miss", miss.text.as_str()),
        ("get by id", by_id.as_str()),
    ] {
        println!("HANDBOOK {name}: {} bytes, about {} tokens", text.len(), text.len() / 4);
    }
    // Empty and default fields are left out of the record: an absent field means the same.
    assert!(!by_id.contains("\"trap\":\"\"") && !by_id.contains("\"offer\""), "{by_id}");
}
