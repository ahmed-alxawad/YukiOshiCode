//! Checks of the record format: what the bundled files must hold and what must be refused.

use yukioshi_agent_handbook::{AGENTS, FILES, validate};

#[test]
fn bundled_records_pass_every_check() {
    let records = validate(&FILES).unwrap_or_else(|problems| panic!("{}", problems.join("\n")));
    assert!(records.len() >= 80, "only {} records", records.len());
}

#[test]
fn every_agent_has_records_and_every_record_names_a_known_agent() {
    let records = validate(&FILES).expect("valid");
    for (agent, _) in AGENTS {
        assert!(
            records.iter().filter(|r| r.agent == agent).count() >= 10,
            "{agent} has too few records"
        );
    }
    assert!(records.iter().all(|r| AGENTS.iter().any(|(id, _)| *id == r.agent)));
}

#[test]
fn duplicate_ids_are_refused() {
    let one = r#"[{"id":"x-one","agent":"codex","task":"start","purpose":"p","command":"codex exec \"t\"","explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true}]"#;
    let problems = validate(&[("codex", one), ("codex", one)]).expect_err("duplicate must fail");
    assert!(problems.iter().any(|p| p.contains("duplicate id")), "{problems:?}");
}

#[test]
fn a_missing_required_field_is_refused() {
    let no_explain = r#"[{"id":"x-one","agent":"codex","task":"start","purpose":"p","command":"codex exec \"t\"","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true}]"#;
    let problems = validate(&[("codex", no_explain)]).expect_err("missing field must fail");
    assert!(problems.iter().any(|p| p.contains("explain")), "{problems:?}");
}

#[test]
fn empty_and_too_long_fields_are_refused() {
    let long = "x".repeat(121);
    let text = format!(
        r#"[{{"id":"x-one","agent":"codex","task":"start","purpose":"{long}","command":"codex exec \"t\"","explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true}}]"#
    );
    let problems = validate(&[("codex", &text)]).expect_err("long purpose must fail");
    assert!(problems.iter().any(|p| p.contains("purpose")), "{problems:?}");
}

#[test]
fn a_command_must_start_with_its_agent_program() {
    let wrong = r#"[{"id":"x-one","agent":"codex","task":"start","purpose":"p","command":"claude -p \"t\"","explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true}]"#;
    let problems = validate(&[("codex", wrong)]).expect_err("wrong program must fail");
    assert!(problems.iter().any(|p| p.contains("must start with 'codex'")), "{problems:?}");
}

#[test]
fn an_unknown_agent_or_task_is_refused() {
    let unknown = r#"[{"id":"x-one","agent":"gemma","task":"dance","purpose":"p","command":"gemma run","explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true}]"#;
    let problems = validate(&[("gemma", unknown)]).expect_err("must fail");
    assert!(problems.iter().any(|p| p.contains("unknown agent")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("unknown task")), "{problems:?}");
}

#[test]
fn an_unsafe_record_needs_a_warning_and_a_safe_way() {
    let unsafe_one = r#"[{"id":"x-one","agent":"codex","task":"permissions","purpose":"p","command":"codex exec --dangerously-bypass-approvals-and-sandbox \"t\"","explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true,"offer":false}]"#;
    let problems = validate(&[("codex", unsafe_one)]).expect_err("must fail");
    assert!(problems.iter().any(|p| p.contains("warning")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("safe_way")), "{problems:?}");
}

#[test]
fn a_record_needs_four_to_eight_asks() {
    let few = r#"[{"id":"x-one","agent":"codex","task":"start","purpose":"p","command":"codex exec \"t\"","explain":"e","linux":"l","macos":"m","windows":"w","version":"0.1","source":"s","confirmed":true,"asks":["a","b","c"]}]"#;
    let problems = validate(&[("codex", few)]).expect_err("three asks must fail");
    assert!(problems.iter().any(|p| p.contains("needs 4 to 8 asks")), "{problems:?}");
}

#[test]
fn the_opencode_acp_record_says_which_tools_a_restricted_job_lacks() {
    let record = yukioshi_agent_handbook::get("opencode-acp")
        .expect("the handbook loads")
        .expect("the record exists");
    for tool in ["subagent", "execute", "websearch"] {
        assert!(record.explain.contains(tool), "{tool}: {}", record.explain);
    }
}
