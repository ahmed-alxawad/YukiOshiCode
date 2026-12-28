//! Set C: forty questions written after the first run of set B, for one single run.
//! Do not tune the search on these. Expectations are as in set B: a record id, "" for no
//! entry, or "four:<task>" for one line per agent.

use yukioshi_agent_handbook::{SearchParams, search};

const QUESTIONS: [(&str, &str); 40] = [
    ("codex stop a running job", "codex-stop"),
    ("how do i run claude with one message and get text back", "claude-start-print"),
    ("agy keep the conversation going with a new message", "agy-continue"),
    ("opencode let the run use tools without questions", "opencode-permission-rules"),
    ("switch the model for a claude run", "claude-model"),
    ("codex print the answer as json lines", "codex-exec-json"),
    ("list the subagents of opencode", "opencode-subagent"),
    ("claude bg list my jobs", "claude-bg-list"),
    ("adding an mcp tool server to agy", "agy-mcp-add"),
    ("where opencode stores its settings", "opencode-paths-config"),
    ("agy instructions file for the rules", "agy-instructions"),
    ("how many tokens are left for claude", "claude-usage"),
    ("is codex signed in right now", ""),
    ("turn the sandbox off for opencode", "opencode-sandbox"),
    ("exit code when opencode fails", "opencode-exit-code"),
    ("what does a claude sandbox do", "claude-sandbox"),
    ("where claude keeps subagent files", "claude-subagent-files"),
    ("codex approvals for mcp tools", "codex-mcp-approve"),
    ("show opencode background tasks", "opencode-background"),
    ("stop all codex terminals running in background", "codex-slash-stop"),
    ("give claude a list of allowed tools for one run", "claude-allow-tools"),
    ("set up instructions for an opencode project", "opencode-instructions"),
    ("logout from agy", "agy-logout"),
    ("is claude logged in right now", "claude-auth-status"),
    ("agy usage quota", "agy-usage"),
    ("how much of my codex limit is used", "codex-usage"),
    ("codex fork", "codex-fork"),
    ("agy", ""),
    ("help", ""),
    ("is there a time machine for my code", ""),
    ("claude stream output events", "claude-output-stream"),
    ("run opencode under a sandbox", "opencode-sandbox"),
    ("how can I stop claude from using the web fetch tool", "claude-deny-tools"),
    ("codex runs without approvals in exec", "codex-approvals-exec"),
    ("where to put my agents md for codex", "codex-instructions"),
    ("which claude model is cheapest", "claude-model"),
    ("limit the cost of a claude run to 2 dollars", "claude-budget"),
    ("claude cannot reach my remote tool server by web address", "claude-mcp-add-http"),
    ("how much does codex cost per token", ""),
    ("how do i continue a chat", "four:continue"),
];

/// Reached when this set was run once, on the code after round 1 and before round 2: 26/35 first three, 23/34 first place, 3 of 5 wrong. Re-running it no longer tests a fresh set.
const MIN_FIRST_THREE: f64 = 26.0 / 35.0;
const MIN_FIRST_PLACE: f64 = 23.0 / 34.0;
const MAX_WRONG_REFUSALS: usize = 3;

#[test]
#[ignore = "run once at the end of the work: cargo test --test set_c -- --ignored"]
fn set_c_is_run_once_at_the_end() {
    let mut answerable = 0;
    let mut first_three = 0;
    let mut first_place = 0;
    let mut single_answers = 0;
    let mut unanswerable = 0;
    let mut wrong_refusals = Vec::new();
    let mut misses = Vec::new();
    let mut largest = 0;
    for (question, expected) in QUESTIONS {
        let answer = search(&SearchParams {
            query: question.to_string(),
            agent: None,
            system: None,
            limit: None,
        })
        .expect("the handbook loads");
        largest = largest.max(answer.text.chars().count());
        if expected.is_empty() {
            unanswerable += 1;
            if !answer.ids.is_empty() {
                wrong_refusals.push(format!("{question} -> {:?}", answer.ids));
            }
            continue;
        }
        answerable += 1;
        let hit = if let Some(task) = expected.strip_prefix("four:") {
            answer.ids.len() == 4
                && answer.ids.iter().all(|id| {
                    yukioshi_agent_handbook::get(id)
                        .expect("the handbook loads")
                        .is_some_and(|record| record.task == task)
                })
        } else {
            single_answers += 1;
            let first = answer.ids.first().is_some_and(|id| id == expected);
            first_place += usize::from(first);
            answer.ids.iter().take(3).any(|id| id == expected)
        };
        first_three += usize::from(hit);
        if !hit {
            misses.push(format!("{question} -> expected {expected}, got {:?}", answer.ids));
        }
    }
    let first_three_rate = first_three as f64 / answerable as f64;
    let first_place_rate = first_place as f64 / single_answers as f64;
    eprintln!("set C first three: {first_three}/{answerable} = {:.1}%", 100.0 * first_three_rate);
    eprintln!(
        "set C first place: {first_place}/{single_answers} = {:.1}%",
        100.0 * first_place_rate
    );
    eprintln!("set C unanswerable: {} wrong of {unanswerable}", wrong_refusals.len());
    eprintln!("set C largest answer: {largest} characters");
    for line in misses.iter().chain(&wrong_refusals) {
        eprintln!("set C: {line}");
    }
    assert!(first_three_rate >= MIN_FIRST_THREE, "{}", misses.join("\n"));
    assert!(first_place_rate >= MIN_FIRST_PLACE);
    assert!(wrong_refusals.len() <= MAX_WRONG_REFUSALS, "{}", wrong_refusals.join("\n"));
}
