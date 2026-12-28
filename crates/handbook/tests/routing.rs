//! How a question is routed: agent and task first, words only as the tie-breaker, and
//! refusals that name the nearest tasks instead of a wrong record.

use yukioshi_agent_handbook::{SearchParams, search};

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
fn a_question_with_no_agent_gets_one_line_per_agent() {
    let answer = ask("how do i stop it", None);
    assert_eq!(answer.ids.len(), 4, "{:?}", answer.ids);
    let lines: Vec<&str> = answer.text.lines().collect();
    assert_eq!(lines.len(), 4, "{}", answer.text);
    for (line, id) in lines.iter().zip(&answer.ids) {
        assert!(line.starts_with(&format!("{id}: ")), "{line}");
    }
}

#[test]
fn an_agent_and_a_task_give_only_records_of_that_pair() {
    let answer = ask("stop", Some("codex"));
    assert!(!answer.ids.is_empty());
    assert!(answer.ids.iter().all(|id| id.starts_with("codex-")), "{:?}", answer.ids);
}

#[test]
fn a_weak_match_is_refused_with_the_nearest_tasks() {
    let answer = ask("which command shows the version of antigravity", None);
    assert!(answer.ids.is_empty(), "{:?}", answer.ids);
    assert!(answer.text.starts_with("No entry"), "{}", answer.text);
    assert!(answer.text.contains("Nearest topics:"), "{}", answer.text);
}

#[test]
fn an_agent_and_a_task_show_only_that_record() {
    let answer = ask("codex background", Some("codex"));
    assert_eq!(answer.ids, vec!["codex-ps".to_string()], "{:?}", answer.ids);
}

#[test]
fn an_agent_name_with_a_typing_error_is_corrected() {
    let answer = ask("codx resume", None);
    assert_eq!(answer.ids.first().map(String::as_str), Some("codex-resume"), "{:?}", answer.ids);
}

#[test]
fn a_short_question_still_finds_its_record() {
    let answer = ask("claude stop", None);
    assert_eq!(answer.ids.first().map(String::as_str), Some("claude-stop"), "{:?}", answer.ids);
}

#[test]
fn a_refused_question_never_shows_a_switched_off_record() {
    let answer = ask("skip every check dangerously with codex", None);
    assert!(answer.ids.iter().all(|id| !id.contains("bypass")), "{:?}", answer.ids);
}
