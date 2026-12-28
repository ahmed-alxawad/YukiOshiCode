//! Thirty questions in plain words, some with typing errors and some with no agent name.
//! Part of set A, the questions the search was tuned on. An expected id is the record that
//! must be among the first three answers; "" means the handbook has no entry, so the answer
//! must list no record.

use yukioshi_agent_handbook::{SearchParams, search};

const QUESTIONS: [(&str, &str); 30] = [
    ("how do i start claude in the background", "claude-bg-start"),
    ("start a codx job and get json lines out", "codex-exec-json"),
    ("how to resume the last session in codex", "codex-resume"),
    ("stop a running antigravty task", "agy-stop-subagent"),
    ("list my opencode sessions", "opencode-session-list"),
    ("let claude edit files without asking me each time", "claude-permission-modes"),
    ("turn off the sandbox for codex runs", "codex-sandbox-modes"),
    ("which env var sets the default model in opencode", ""),
    ("how do i add an mcp server to claude", "claude-mcp-add-stdio"),
    ("read what a background job printed so far", "claude-bg-read"),
    ("continue an old claude conversation by its id", "claude-resume"),
    ("antigravity run without the interface, one prompt", "agy-start-print"),
    ("pass a long prompt from a text file", ""),
    ("codex never ask me for approval", "codex-approvals-exec"),
    ("what does exit code 3 mean for claude", "claude-exit-code"),
    ("set the folder where the job works", ""),
    ("show the slash commands in opencode", "opencode-slash-help"),
    ("make claude print only json as the answer", "claude-output-json"),
    ("which flag skips every permission check in claude", "claude-permission-modes"),
    ("run codex with a model I choose", "codex-model"),
    ("how to log out of claude on this computer", "claude-auth-logout"),
    ("how much does a claude token cost per million", ""),
    ("does codex connect to slack", ""),
    ("where is the windows service log file kept", ""),
    ("how do i change the colour theme of the opencode window", "opencode-themes"),
    ("how do i run a test with the tool in the background then check it later", "claude-bg-start"),
    ("which command shows the version of antigravity", ""),
    ("how to make a claude subagent use a small fast model", "claude-subagent-define"),
    ("how to stop a claude session that is running in the background", "claude-stop"),
    ("how to make opencode run one prompt and exit", "opencode-start-run"),
];

/// Lower limit of the hits in the first three, reached on this set when it was last tuned.
const MIN_HITS: usize = 29;

#[test]
fn thirty_plain_questions_find_their_record() {
    let mut misses = Vec::new();
    for (question, expected) in QUESTIONS {
        let answer = search(&SearchParams {
            query: question.to_string(),
            agent: None,
            system: None,
            limit: None,
        })
        .expect("the handbook loads");
        let hit = if expected.is_empty() {
            answer.ids.is_empty()
        } else {
            answer.ids.iter().any(|id| id == expected)
        };
        if !hit {
            misses.push(format!("{question} -> expected {expected:?}, got {:?}", answer.ids));
            eprintln!("miss: {question} -> expected {expected:?}, got {:?}", answer.ids);
        }
    }
    let hits = QUESTIONS.len() - misses.len();
    eprintln!("handbook fresh set A: {hits}/{} right", QUESTIONS.len());
    assert!(hits >= MIN_HITS, "{hits} right, at least {MIN_HITS} expected:\n{}", misses.join("\n"));
}
