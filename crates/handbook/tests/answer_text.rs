//! What a search answer shows: the whole trap and the explanation of the top record, and
//! records without a task are not hidden when the question names one.

use yukioshi_agent_handbook::{SearchParams, get, search};

fn ask(query: &str, agent: Option<&str>) -> yukioshi_agent_handbook::Answer {
    search(&SearchParams {
        query: query.to_string(),
        agent: agent.map(str::to_string),
        system: None,
        limit: None,
    })
    .expect("search")
}

#[test]
fn the_whole_trap_is_shown_not_its_first_sentence() {
    let record = get("claude-start-print").expect("handbook").expect("record");
    assert!(record.trap.contains(". "), "the test needs a trap of two sentences");
    let answer = ask("how do I run claude without the screen and get the answer", Some("claude"));
    assert_eq!(answer.ids.first().map(String::as_str), Some("claude-start-print"));
    assert!(answer.text.contains(&record.trap), "{}", answer.text);
}

#[test]
fn the_top_record_shows_its_explanation() {
    let record = get("claude-start-print").expect("handbook").expect("record");
    let answer = ask("how do I run claude without the screen and get the answer", Some("claude"));
    assert!(answer.text.contains(&record.explain), "{}", answer.text);
}

#[test]
fn a_record_without_a_task_is_found_for_a_question_that_names_a_task() {
    let answer = ask("start opencode as a server for other programs", Some("opencode"));
    assert!(answer.ids.iter().any(|id| id == "opencode-serve"), "{:?}", answer.ids);
}

#[test]
fn a_one_off_claude_run_that_is_not_saved_is_found() {
    let answer = ask("run claude one prompt and do not save the session", Some("claude"));
    assert!(answer.ids.iter().any(|id| id == "claude-no-session-persistence"), "{:?}", answer.ids);
}

#[test]
fn a_record_without_a_task_is_not_an_answer_to_leftover_words_of_a_task_question() {
    // Each of these named a task, and the leftover word was in a note or a keyword of a record
    // that does not speak about that task. Such a record is not an answer.
    for (query, agent, not_it) in [
        ("codex run in background and check later", "codex", "codex-app-server"),
        ("opencode bg job list", "opencode", "opencode-slash-help"),
        ("where do i write agents.md for opencode", "opencode", "opencode-custom-command"),
    ] {
        let answer = ask(query, Some(agent));
        assert!(!answer.ids.iter().any(|id| id == not_it), "{query}: {:?}", answer.ids);
    }
}

#[test]
fn the_flags_confirmed_by_help_are_found() {
    // Each record was checked against the program's own --help output (temp HOME).
    for (query, agent, id) in [
        ("run codex without saving the session", "codex", "codex-exec-ephemeral"),
        ("codex ignore config.toml", "codex", "codex-exec-ignore-config"),
        ("load only project claude settings", "claude", "claude-setting-sources"),
        ("is agy signed in", "antigravity", "agy-login-status"),
        ("call the opencode server from the shell", "opencode", "opencode-api"),
    ] {
        let answer = ask(query, Some(agent));
        assert!(answer.ids.iter().any(|found| found == id), "{query}: {:?}", answer.ids);
    }
}
