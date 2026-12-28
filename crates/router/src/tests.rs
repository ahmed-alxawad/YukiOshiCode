//! Tests of the planner: a table of cases with the expected choice and reason, targeted checks,
//! and seeded random inputs checked against a second reading of the rules.

use std::path::PathBuf;

use yukioshi_agent_protocol::{
    Abilities, AgentChoice, AgentInfo, AgentKind, Millis, ModelInfo, ModelSize, Plan, PlanRequest,
    Planner, UsageReport, UsageWindow,
};

use crate::QuotaPlanner;

const NOW: Millis = 1_000_000_000_000;
const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;
const ALL: [AgentKind; 4] =
    [AgentKind::Claude, AgentKind::Codex, AgentKind::Antigravity, AgentKind::Opencode];

fn agent(kind: AgentKind) -> AgentInfo {
    AgentInfo {
        kind,
        program: Some(PathBuf::from("/usr/bin/agent")),
        version: Some("1.0".to_string()),
        models: Vec::new(),
        abilities: Abilities {
            output_schema: true,
            permission_requests: true,
            ..Abilities::default()
        },
        problem: None,
    }
}

fn model(id: &str, size: ModelSize) -> ModelInfo {
    ModelInfo { id: id.to_string(), name: None, size, efforts: Vec::new() }
}

fn window(
    name: &str,
    percent: f32,
    resets_at: Option<Millis>,
    minutes: Option<u32>,
) -> UsageWindow {
    UsageWindow { name: name.to_string(), percent_left: percent, resets_at, minutes, model: None }
}

fn model_window(model: &str, percent: f32, resets_at: Option<Millis>) -> UsageWindow {
    UsageWindow { model: Some(model.to_string()), ..window("week", percent, resets_at, None) }
}

fn report(kind: AgentKind, fetched: Millis, windows: Vec<UsageWindow>) -> UsageReport {
    UsageReport { agent: kind, windows, fetched, source: "test".to_string(), note: None }
}

/// One fresh 5-hour window, reset in `hours`.
fn five_hours(kind: AgentKind, percent: f32, hours: u64) -> UsageReport {
    report(kind, NOW, vec![window("5 hours", percent, Some(NOW + hours * HOUR), Some(300))])
}

fn request(agent: AgentChoice) -> PlanRequest {
    PlanRequest { agent, ..PlanRequest::default() }
}

fn with_prompt(mut request: PlanRequest, prompt: &str) -> PlanRequest {
    request.prompt = Some(prompt.to_string());
    request
}

fn plan(
    request: &PlanRequest,
    agents: &[AgentInfo],
    usage: &[UsageReport],
) -> Result<Plan, String> {
    QuotaPlanner.plan(request, agents, usage, NOW)
}

enum Expect {
    /// Agent, model id, effort, and a fragment the reason must contain.
    Chose(AgentKind, Option<&'static str>, Option<&'static str>, &'static str),
    /// A fragment the refusal must contain.
    Refused(&'static str),
}

struct Case {
    name: &'static str,
    request: PlanRequest,
    agents: Vec<AgentInfo>,
    usage: Vec<UsageReport>,
    expect: Expect,
}

fn claude_models() -> Vec<ModelInfo> {
    vec![
        ModelInfo {
            efforts: vec!["low".into(), "medium".into()],
            ..model("haiku", ModelSize::Small)
        },
        ModelInfo {
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..model("sonnet", ModelSize::Medium)
        },
        ModelInfo {
            efforts: vec!["medium".into(), "high".into(), "max".into()],
            ..model("opus", ModelSize::Large)
        },
    ]
}

fn with_models(mut info: AgentInfo, models: Vec<ModelInfo>) -> AgentInfo {
    info.models = models;
    info
}

fn cases() -> Vec<Case> {
    let claude = || agent(AgentKind::Claude);
    let codex = || agent(AgentKind::Codex);
    vec![
        Case {
            name: "nothing installed",
            request: request(AgentChoice::Auto),
            agents: vec![],
            usage: vec![],
            expect: Expect::Refused("Claude is not installed on this computer."),
        },
        Case {
            name: "one agent with plenty of quota",
            request: request(AgentChoice::Auto),
            agents: vec![claude()],
            usage: vec![five_hours(AgentKind::Claude, 80.0, 2)],
            expect: Expect::Chose(AgentKind::Claude, None, None, "most quota"),
        },
        Case {
            name: "quota that expires soon beats the same quota with a far reset",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 80.0, 1),
                five_hours(AgentKind::Codex, 80.0, 4),
            ],
            expect: Expect::Chose(AgentKind::Claude, None, None, "resets in 1 h"),
        },
        Case {
            name: "a soon reset of little quota loses to a lot of quota that resets later",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 40.0, 1),
                five_hours(AgentKind::Codex, 90.0, 4),
            ],
            expect: Expect::Chose(AgentKind::Codex, None, None, "90% left"),
        },
        Case {
            name: "an agent with a problem is left out",
            request: request(AgentChoice::Auto),
            agents: vec![AgentInfo { problem: Some("Not signed in".into()), ..claude() }, codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 90.0, 2),
                five_hours(AgentKind::Codex, 20.0, 2),
            ],
            expect: Expect::Chose(AgentKind::Codex, None, None, "20% left"),
        },
        Case {
            name: "structured answers need the ability",
            request: PlanRequest { output_schema: true, ..request(AgentChoice::Auto) },
            agents: vec![AgentInfo { abilities: Abilities::default(), ..claude() }, codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 90.0, 2),
                five_hours(AgentKind::Codex, 30.0, 2),
            ],
            expect: Expect::Chose(AgentKind::Codex, None, None, "30% left"),
        },
        Case {
            name: "a named agent with a problem is refused with the reason",
            request: request(AgentChoice::Claude),
            agents: vec![AgentInfo { problem: Some("Not signed in".into()), ..claude() }],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Refused("Claude cannot be used now: Not signed in."),
        },
        Case {
            name: "a named agent below its reserve is still used, and the reason says so",
            request: request(AgentChoice::Codex),
            agents: vec![codex()],
            usage: vec![five_hours(AgentKind::Codex, 5.0, 1)],
            expect: Expect::Chose(AgentKind::Codex, None, None, "below its 10% reserve"),
        },
        Case {
            name: "a named agent with no quota left is refused with the reset time",
            request: request(AgentChoice::Codex),
            agents: vec![codex()],
            usage: vec![five_hours(AgentKind::Codex, 0.0, 3)],
            expect: Expect::Refused("Codex has no quota left, it resets in 3 h."),
        },
        Case {
            name: "a named model that the agent does not offer is refused",
            request: PlanRequest { model: Some("opus".into()), ..request(AgentChoice::Claude) },
            agents: vec![with_models(claude(), vec![model("sonnet", ModelSize::Medium)])],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Refused("Claude does not offer opus. It offers: sonnet."),
        },
        Case {
            name: "a named model is used under auto when a listing agent has it",
            request: PlanRequest { model: Some("sonnet".into()), ..request(AgentChoice::Auto) },
            agents: vec![with_models(claude(), claude_models()), codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 50.0, 2),
                five_hours(AgentKind::Codex, 90.0, 2),
            ],
            expect: Expect::Chose(
                AgentKind::Claude,
                Some("sonnet"),
                Some("medium"),
                "Model sonnet",
            ),
        },
        Case {
            name: "a named model that no agent offers is refused with each reason",
            request: PlanRequest { model: Some("zeta".into()), ..request(AgentChoice::Auto) },
            agents: vec![with_models(claude(), claude_models()), codex()],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Refused("Claude does not offer zeta."),
        },
        Case {
            name: "a model with its own window at zero is skipped for a smaller one",
            request: request(AgentChoice::Claude),
            agents: vec![with_models(claude(), claude_models())],
            usage: vec![report(
                AgentKind::Claude,
                NOW,
                vec![
                    window("5 hours", 90.0, Some(NOW + 2 * HOUR), Some(300)),
                    model_window("sonnet", 0.0, Some(NOW + 2 * HOUR)),
                ],
            )],
            expect: Expect::Chose(
                AgentKind::Claude,
                Some("haiku"),
                Some("medium"),
                "Model haiku (small)",
            ),
        },
        Case {
            name: "every agent below its reserve says when the first one is back",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 5.0, 3),
                five_hours(AgentKind::Codex, 0.0, 1),
            ],
            expect: Expect::Refused("The first one is back in 1 h (Codex)."),
        },
        Case {
            name: "an old zero stays zero until the reset, it does not become middling",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                report(
                    AgentKind::Claude,
                    NOW - 3 * HOUR,
                    vec![window("5 hours", 0.0, Some(NOW + 2 * HOUR), Some(300))],
                ),
                five_hours(AgentKind::Codex, 40.0, 2),
            ],
            expect: Expect::Chose(AgentKind::Codex, None, None, "40% left"),
        },
        Case {
            name: "a reset in the past makes the number unknown, not full",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                report(
                    AgentKind::Claude,
                    NOW - 2 * HOUR,
                    vec![window("5 hours", 0.0, Some(NOW - HOUR), Some(300))],
                ),
                five_hours(AgentKind::Codex, 20.0, 1),
            ],
            expect: Expect::Chose(
                AgentKind::Claude,
                None,
                None,
                "quota that is unknown, counted as 50% left",
            ),
        },
        Case {
            name: "equal quota keeps the fixed agent order",
            request: request(AgentChoice::Auto),
            agents: vec![codex(), claude()],
            usage: vec![
                five_hours(AgentKind::Claude, 60.0, 2),
                five_hours(AgentKind::Codex, 60.0, 2),
            ],
            expect: Expect::Chose(AgentKind::Claude, None, None, "most quota"),
        },
        Case {
            name: "a reserve of zero still refuses an empty agent",
            request: PlanRequest {
                reserve: [(AgentKind::Codex, 0.0)].into_iter().collect(),
                ..request(AgentChoice::Auto)
            },
            agents: vec![claude(), codex()],
            usage: vec![
                five_hours(AgentKind::Claude, 20.0, 2),
                five_hours(AgentKind::Codex, 0.0, 2),
            ],
            expect: Expect::Chose(AgentKind::Claude, None, None, "20% left"),
        },
        Case {
            name: "a negative percent counts as empty",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                five_hours(AgentKind::Claude, -20.0, 1),
                five_hours(AgentKind::Codex, 15.0, 1),
            ],
            expect: Expect::Chose(AgentKind::Codex, None, None, "15% left"),
        },
        Case {
            name: "a NaN percent counts as unknown, which is middling",
            request: request(AgentChoice::Auto),
            agents: vec![claude(), codex()],
            usage: vec![
                report(AgentKind::Claude, NOW, vec![window("5 hours", f32::NAN, None, Some(300))]),
                report(AgentKind::Codex, NOW, vec![window("5 hours", 30.0, None, Some(300))]),
            ],
            expect: Expect::Chose(AgentKind::Claude, None, None, "quota that is unknown"),
        },
        Case {
            name: "a reserve that is not a number falls back to the default",
            request: PlanRequest {
                reserve: [(AgentKind::Claude, f32::NAN)].into_iter().collect(),
                ..request(AgentChoice::Auto)
            },
            agents: vec![claude()],
            usage: vec![five_hours(AgentKind::Claude, 8.0, 1)],
            expect: Expect::Refused("No agent is above its reserve."),
        },
        Case {
            name: "a small prompt gets the small model and low effort",
            request: with_prompt(request(AgentChoice::Auto), "find where the config is read"),
            agents: vec![with_models(claude(), claude_models())],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Chose(
                AgentKind::Claude,
                Some("haiku"),
                Some("low"),
                "a lookup or small edit",
            ),
        },
        Case {
            name: "a debugging prompt gets the large model and high effort",
            request: with_prompt(request(AgentChoice::Auto), "debug the crash in the parser"),
            agents: vec![with_models(claude(), claude_models())],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Chose(
                AgentKind::Claude,
                Some("opus"),
                Some("high"),
                "design or debugging work",
            ),
        },
        Case {
            name: "a short quota steps the size down one",
            request: with_prompt(request(AgentChoice::Auto), "design the architecture"),
            agents: vec![with_models(claude(), claude_models())],
            usage: vec![five_hours(AgentKind::Claude, 20.0, 1)],
            expect: Expect::Chose(
                AgentKind::Claude,
                Some("sonnet"),
                Some("high"),
                "one size smaller",
            ),
        },
        Case {
            name: "an effort the model does not list is left out",
            request: request(AgentChoice::Auto),
            agents: vec![with_models(
                claude(),
                vec![ModelInfo {
                    efforts: vec!["minimal".into()],
                    ..model("m", ModelSize::Medium)
                }],
            )],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Chose(AgentKind::Claude, Some("m"), None, "Model m (medium)"),
        },
        Case {
            name: "a named model of an agent that lists no models is passed through",
            request: PlanRequest { model: Some("custom-1".into()), ..request(AgentChoice::Claude) },
            agents: vec![claude()],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Chose(AgentKind::Claude, Some("custom-1"), None, "You named Claude"),
        },
        Case {
            name: "a prompt with unicode and no keywords does not panic",
            request: with_prompt(request(AgentChoice::Auto), "naïve 日本語 find the 🙂 file"),
            agents: vec![with_models(claude(), claude_models())],
            usage: vec![five_hours(AgentKind::Claude, 90.0, 2)],
            expect: Expect::Chose(
                AgentKind::Claude,
                Some("haiku"),
                Some("low"),
                "a lookup or small edit",
            ),
        },
    ]
}

#[test]
fn table_of_cases() {
    for case in cases() {
        let result = plan(&case.request, &case.agents, &case.usage);
        match (case.expect, result) {
            (Expect::Chose(agent, model, effort, reason), Ok(plan)) => {
                assert_eq!(plan.agent, agent, "{}: agent", case.name);
                assert_eq!(plan.model.as_deref(), model, "{}: model", case.name);
                assert_eq!(plan.effort.as_deref(), effort, "{}: effort", case.name);
                assert!(
                    plan.reason.contains(reason),
                    "{}: reason was {:?}",
                    case.name,
                    plan.reason
                );
            }
            (Expect::Refused(reason), Err(message)) => {
                assert!(message.contains(reason), "{}: refusal was {message:?}", case.name);
            }
            (Expect::Chose(..), Err(message)) => panic!("{}: refused: {message}", case.name),
            (Expect::Refused(_), Ok(plan)) => panic!("{}: chose {plan:?}", case.name),
        }
    }
}

#[test]
fn an_alternative_with_unknown_quota_reads_as_a_sentence() {
    let agents = [agent(AgentKind::Claude), agent(AgentKind::Codex)];
    let usage = [
        report(
            AgentKind::Claude,
            NOW - 2 * HOUR,
            vec![window("5 hours", 0.0, Some(NOW - HOUR), Some(300))],
        ),
        five_hours(AgentKind::Codex, 80.0, 2),
    ];
    let plan = plan(&request(AgentChoice::Auto), &agents, &usage).expect("codex is usable");
    let claude = plan
        .others
        .iter()
        .find(|other| other.agent == AgentKind::Claude)
        .expect("claude is listed");
    assert!(
        claude.why_not.starts_with("Has quota that is unknown, counted as 50% left,"),
        "why not was {:?}",
        claude.why_not
    );
}

#[test]
fn alternatives_say_why_they_are_not_used() {
    let agents = [
        AgentInfo { problem: Some("Not signed in".into()), ..agent(AgentKind::Claude) },
        agent(AgentKind::Codex),
    ];
    let usage = [five_hours(AgentKind::Claude, 90.0, 2), five_hours(AgentKind::Codex, 20.0, 2)];
    let plan = plan(&request(AgentChoice::Auto), &agents, &usage).expect("codex is usable");
    let claude = plan
        .others
        .iter()
        .find(|other| other.agent == AgentKind::Claude)
        .expect("claude is listed");
    assert!(claude.why_not.contains("Not signed in"), "why_not was {:?}", claude.why_not);
    assert_eq!(claude.percent_left, None);
    let antigravity =
        plan.others.iter().find(|other| other.agent == AgentKind::Antigravity).expect("listed");
    assert!(antigravity.why_not.contains("not installed"), "why_not was {:?}", antigravity.why_not);
}

#[test]
fn a_named_agent_is_used_even_below_the_reserve_of_another() {
    let agents = [agent(AgentKind::Claude), agent(AgentKind::Codex)];
    let usage = [five_hours(AgentKind::Claude, 90.0, 2), five_hours(AgentKind::Codex, 3.0, 2)];
    let plan =
        plan(&request(AgentChoice::Codex), &agents, &usage).expect("the named agent is used");
    assert_eq!(plan.agent, AgentKind::Codex);
    let claude = plan.others.iter().find(|other| other.agent == AgentKind::Claude).expect("listed");
    assert_eq!(claude.why_not, "Not used: you named Codex.");
}

#[test]
fn a_report_dated_after_now_does_not_hide_the_newest_readable_one() {
    // After the clock is set back, a report can be dated in the future. It must not replace
    // the newest report that can still be read, or the agent counts as unknown.
    let agents = [agent(AgentKind::Claude), agent(AgentKind::Codex)];
    let claude_low = window("5 hours", 5.0, Some(NOW + 4 * HOUR), Some(300));
    let usage = [
        report(
            AgentKind::Claude,
            NOW + 10 * MINUTE,
            vec![window("5 hours", 90.0, Some(NOW + 4 * HOUR), Some(300))],
        ),
        report(AgentKind::Claude, NOW - MINUTE, vec![claude_low]),
        five_hours(AgentKind::Codex, 40.0, 4),
    ];
    let plan = plan(&request(AgentChoice::Auto), &agents, &usage).expect("a plan");
    assert_eq!(plan.agent, AgentKind::Codex, "Claude is below its reserve");
}

fn cannot_ask(kind: AgentKind) -> AgentInfo {
    AgentInfo {
        abilities: Abilities { permission_requests: false, ..Abilities::default() },
        ..agent(kind)
    }
}

#[test]
fn an_agent_that_cannot_ask_for_permission_is_not_chosen_automatically() {
    // Antigravity has more quota, but it refuses jobs that must ask, so Codex is chosen.
    let agents = [cannot_ask(AgentKind::Antigravity), agent(AgentKind::Codex)];
    let usage =
        [five_hours(AgentKind::Antigravity, 90.0, 2), five_hours(AgentKind::Codex, 30.0, 2)];
    let plan = plan(&request(AgentChoice::Auto), &agents, &usage).expect("a plan");
    assert_eq!(plan.agent, AgentKind::Codex);
    let antigravity = plan.others.iter().find(|other| other.agent == AgentKind::Antigravity);
    let why = &antigravity.expect("listed").why_not;
    assert!(why.contains("cannot ask for permission"), "{why}");
}

#[test]
fn with_no_agent_left_the_refusal_says_why_an_agent_cannot_ask() {
    let agents = [cannot_ask(AgentKind::Antigravity)];
    let usage = [five_hours(AgentKind::Antigravity, 90.0, 2)];
    let error = plan(&request(AgentChoice::Auto), &agents, &usage).expect_err("refused");
    assert!(error.contains("Antigravity cannot ask for permission"), "{error}");
}

#[test]
fn a_job_whose_policy_allows_everything_may_use_an_agent_that_cannot_ask() {
    let agents = [cannot_ask(AgentKind::Antigravity)];
    let usage = [five_hours(AgentKind::Antigravity, 90.0, 2)];
    let request = PlanRequest { allow_all: true, ..request(AgentChoice::Auto) };
    let plan = plan(&request, &agents, &usage).expect("a plan");
    assert_eq!(plan.agent, AgentKind::Antigravity);
}

#[test]
fn a_named_agent_that_cannot_ask_is_still_used_as_named() {
    let agents = [cannot_ask(AgentKind::Antigravity)];
    let usage = [five_hours(AgentKind::Antigravity, 90.0, 2)];
    let plan = plan(&request(AgentChoice::Antigravity), &agents, &usage).expect("a plan");
    assert_eq!(plan.agent, AgentKind::Antigravity);
}

#[test]
fn equal_report_times_give_the_same_answer_in_any_order() {
    // Two reports at the same time: the one with less quota left is the more careful one, and
    // it wins whichever comes first in the list.
    let agents = [agent(AgentKind::Claude), agent(AgentKind::Codex)];
    let high = five_hours(AgentKind::Claude, 90.0, 4);
    let low = five_hours(AgentKind::Claude, 15.0, 4);
    let codex = five_hours(AgentKind::Codex, 40.0, 4);
    let request = request(AgentChoice::Auto);
    let forward = plan(&request, &agents, &[high.clone(), low.clone(), codex.clone()]);
    let backward = plan(&request, &agents, &[codex, low, high]);
    assert_eq!(forward.as_ref().map(|plan| plan.agent), Ok(AgentKind::Codex));
    assert_eq!(format!("{forward:?}"), format!("{backward:?}"));
}

#[test]
fn a_pick_below_its_reserve_says_what_the_reserve_is() {
    let agents = [with_models(agent(AgentKind::Claude), claude_models())];
    let usage = [five_hours(AgentKind::Claude, 5.0, 2)];
    let request = PlanRequest { model: Some("opus".into()), ..request(AgentChoice::Auto) };
    let plan = plan(&request, &agents, &usage).expect("the named model is used below reserve");
    assert_eq!(plan.agent, AgentKind::Claude);
    assert!(plan.reason.contains("below its 10% reserve"), "{}", plan.reason);
}

#[test]
fn the_order_of_the_inputs_does_not_change_the_answer() {
    for case in cases() {
        let forward = plan(&case.request, &case.agents, &case.usage);
        let mut agents = case.agents.clone();
        let mut usage = case.usage.clone();
        agents.reverse();
        usage.reverse();
        let backward = plan(&case.request, &agents, &usage);
        assert_eq!(format!("{forward:?}"), format!("{backward:?}"), "{}", case.name);
    }
}

#[test]
fn a_zero_reserve_request_with_all_empty_refuses() {
    let request = PlanRequest {
        reserve: ALL.iter().map(|kind| (*kind, 0.0)).collect(),
        ..request(AgentChoice::Auto)
    };
    let agents: Vec<AgentInfo> = ALL.iter().map(|kind| agent(*kind)).collect();
    let usage: Vec<UsageReport> = ALL.iter().map(|kind| five_hours(*kind, 0.0, 1)).collect();
    let message = plan(&request, &agents, &usage).expect_err("nothing is usable");
    assert!(message.contains("The first one is back in 1 h"), "{message}");
}

/// Small deterministic generator, so that a failing seed can be replayed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn choose<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            items.swap(i, j);
        }
    }

    /// Mostly ordinary percents, with the values that break naive code mixed in.
    fn percent(&mut self) -> f32 {
        match self.below(12) {
            0 => f32::NAN,
            1 => f32::INFINITY,
            2 => f32::NEG_INFINITY,
            3 => -50.0,
            4 => 150.0,
            5 => 0.0,
            _ => (self.below(10_001) as f32) / 100.0,
        }
    }
}

/// A second reading of the rules, written apart from the crate. It checks the glue around the
/// rules: the status of each agent, the model matching, the reserves and the order of choices.
mod oracle {
    use super::*;
    use crate::rules;

    pub const DEFAULT_RESERVE: f32 = 10.0;

    pub fn reserve(request: &PlanRequest, kind: AgentKind) -> f32 {
        match request.reserve.get(&kind) {
            Some(value) if value.is_finite() && (0.0..=100.0).contains(value) => *value,
            _ => DEFAULT_RESERVE,
        }
    }

    pub fn usable(info: Option<&AgentInfo>, request: &PlanRequest) -> bool {
        info.is_some_and(|info| {
            info.program.is_some()
                && info.problem.is_none()
                && (!request.output_schema || info.abilities.output_schema)
        })
    }

    pub fn named_model(request: &PlanRequest) -> Option<&str> {
        request.model.as_deref().map(str::trim).filter(|model| !model.is_empty())
    }

    /// Models an agent could run. Without a named model every listed model, or one option
    /// with no model when the agent lists none.
    pub fn options(
        info: &AgentInfo,
        request: &PlanRequest,
        agent_named: bool,
    ) -> Vec<Option<ModelInfo>> {
        match named_model(request) {
            Some(wanted) if info.models.is_empty() && agent_named => {
                vec![Some(model(wanted, ModelSize::Medium))]
            }
            Some(wanted) => {
                info.models.iter().filter(|m| names(m, wanted)).cloned().map(Some).collect()
            }
            None if info.models.is_empty() => vec![None],
            None => info.models.iter().cloned().map(Some).collect(),
        }
    }

    fn names(model: &ModelInfo, text: &str) -> bool {
        model.id.eq_ignore_ascii_case(text)
            || model.name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(text))
    }

    fn applies(window: &UsageWindow, model: Option<&ModelInfo>) -> bool {
        match window.model.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
            None => true,
            Some(name) => model.is_some_and(|model| names(model, name)),
        }
    }

    /// The percent a window counts as now, None when it is unknown.
    fn value(window: &UsageWindow, fetched: Millis, now: Millis) -> Option<f32> {
        if !window.percent_left.is_finite() || fetched > now {
            return None;
        }
        let raw = window.percent_left.clamp(0.0, 100.0);
        let fresh = now - fetched <= HOUR;
        match window.resets_at {
            None => fresh.then_some(raw),
            Some(reset) if reset > now => Some(if fresh { raw } else { raw.min(50.0) }),
            Some(reset) => (fresh && fetched >= reset).then_some(raw),
        }
    }

    fn values(
        report: Option<&UsageReport>,
        model: Option<&ModelInfo>,
        now: Millis,
    ) -> Vec<Option<f32>> {
        report
            .map(|report| {
                report
                    .windows
                    .iter()
                    .filter(|w| applies(w, model))
                    .map(|w| value(w, report.fetched, now))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every applying window is at or below the reserve, or unknown and middling.
    pub fn blocked(
        report: Option<&UsageReport>,
        model: Option<&ModelInfo>,
        reserve: f32,
        now: Millis,
    ) -> bool {
        let values = values(report, model, now);
        if values.is_empty() {
            return 50.0 <= reserve;
        }
        values.iter().any(|v| v.unwrap_or(50.0) <= reserve)
    }

    /// Automatic choice of a large job gives no large model to an agent whose general quota is
    /// below `rules::SHORT_QUOTA` in a known window. Unknown windows do not count as short.
    pub fn large_model_near_limit(
        report: Option<&UsageReport>,
        model: Option<&ModelInfo>,
        now: Millis,
    ) -> bool {
        let general = values(report, None, now);
        let short = general.iter().any(|v| matches!(v, Some(v) if *v < rules::SHORT_QUOTA));
        short && model.is_some_and(|model| model.size == ModelSize::Large)
    }

    /// A window is known to be empty.
    pub fn spent(report: Option<&UsageReport>, model: Option<&ModelInfo>, now: Millis) -> bool {
        values(report, model, now).iter().any(|v| matches!(v, Some(v) if *v <= 0.0))
    }
}

fn random_request(rng: &mut Rng, models: &[&str]) -> PlanRequest {
    let agent = *rng.choose(&[
        AgentChoice::Auto,
        AgentChoice::Auto,
        AgentChoice::Claude,
        AgentChoice::Codex,
        AgentChoice::Antigravity,
        AgentChoice::Opencode,
    ]);
    let model = match rng.below(10) {
        0..=5 => None,
        6 => Some(String::new()),
        7 => Some("  ".to_string()),
        8 => Some("zzz".to_string()),
        _ => Some(rng.choose(models).to_string()),
    };
    let prompt = match rng.below(6) {
        0 => None,
        1 => Some("find the file".to_string()),
        2 => Some("design and debug the architecture 日本語 🙂".to_string()),
        3 => Some("design ".repeat(400)),
        _ => Some("rename a typo in the comment".to_string()),
    };
    PlanRequest { agent, model, prompt, output_schema: rng.chance(30), ..PlanRequest::default() }
}

fn random_agent(rng: &mut Rng, kind: AgentKind, ids: &[&str]) -> AgentInfo {
    let mut picked: Vec<&str> = ids.to_vec();
    rng.shuffle(&mut picked);
    let count = rng.below(4) as usize;
    let sizes = [ModelSize::Small, ModelSize::Medium, ModelSize::Large];
    let efforts = ["low", "medium", "high", "xhigh", "max", "odd"];
    let models = picked
        .into_iter()
        .take(count)
        .map(|id| ModelInfo {
            id: id.to_string(),
            name: rng.chance(30).then(|| format!("{id} display")),
            size: *rng.choose(&sizes),
            efforts: efforts.iter().filter(|_| rng.chance(40)).map(|e| e.to_string()).collect(),
        })
        .collect();
    AgentInfo {
        kind,
        program: rng.chance(85).then(|| PathBuf::from("/usr/bin/agent")),
        version: None,
        models,
        abilities: Abilities {
            output_schema: rng.chance(70),
            permission_requests: true,
            ..Abilities::default()
        },
        problem: rng.chance(10).then(|| "Not signed in".to_string()),
    }
}

fn random_window(rng: &mut Rng, models: &[&str], now: Millis) -> UsageWindow {
    let name = *rng.choose(&["5 hours", "week", ""]);
    let resets_at = if rng.chance(15) {
        None
    } else if rng.chance(30) {
        Some(now.saturating_sub(rng.below(2 * HOUR)))
    } else {
        Some(now + rng.below(8 * HOUR))
    };
    let minutes = rng.chance(70).then(|| rng.below(20_000) as u32);
    let model = rng
        .chance(30)
        .then(|| if rng.chance(20) { "zzz".to_string() } else { rng.choose(models).to_string() });
    UsageWindow { name: name.to_string(), percent_left: rng.percent(), resets_at, minutes, model }
}

fn random_usage(rng: &mut Rng, kind: AgentKind, models: &[&str], now: Millis) -> UsageReport {
    let fetched =
        if rng.chance(5) { now + rng.below(HOUR) } else { now.saturating_sub(rng.below(4 * HOUR)) };
    let windows = (0..rng.below(4)).map(|_| random_window(rng, models, now)).collect();
    report(kind, fetched, windows)
}

#[test]
fn random_inputs_never_choose_an_unusable_agent_and_never_crash() {
    const MODELS: [&str; 5] = ["haiku", "sonnet", "opus", "gpt-5", "mini"];
    for seed in 1..=40_u64 {
        let mut rng = Rng(seed);
        for iteration in 0..250 {
            let now = NOW + rng.below(10 * HOUR);
            let request = random_request(&mut rng, &MODELS);
            let mut agents = Vec::new();
            let mut usage = Vec::new();
            for kind in ALL {
                if rng.chance(80) {
                    agents.push(random_agent(&mut rng, kind, &MODELS));
                }
                if rng.chance(80) {
                    usage.push(random_usage(&mut rng, kind, &MODELS, now));
                }
            }
            let mut request_reserve = Vec::new();
            for kind in ALL {
                if rng.chance(40) {
                    request_reserve.push((kind, rng.percent()));
                }
            }
            let request = PlanRequest { reserve: request_reserve.into_iter().collect(), ..request };
            let context = format!(
                "seed {seed} iteration {iteration}: {request:?} {agents:?} {usage:?} now {now}"
            );
            let result = QuotaPlanner.plan(&request, &agents, &usage, now);
            check(&request, &agents, &usage, now, &result, &context);

            let mut shuffled_agents = agents.clone();
            let mut shuffled_usage = usage.clone();
            rng.shuffle(&mut shuffled_agents);
            rng.shuffle(&mut shuffled_usage);
            let again = QuotaPlanner.plan(&request, &shuffled_agents, &shuffled_usage, now);
            assert_eq!(
                format!("{result:?}"),
                format!("{again:?}"),
                "order changed the answer: {context}"
            );
        }
    }
}

fn check(
    request: &PlanRequest,
    agents: &[AgentInfo],
    usage: &[UsageReport],
    now: Millis,
    result: &Result<Plan, String>,
    context: &str,
) {
    let texts: Vec<String> = match result {
        Ok(plan) => std::iter::once(plan.reason.clone())
            .chain(plan.others.iter().map(|other| other.why_not.clone()))
            .collect(),
        Err(message) => vec![message.clone()],
    };
    for text in &texts {
        assert!(!text.contains("NaN") && !text.contains("inf"), "bad text {text:?}: {context}");
    }
    let named_model = oracle::named_model(request).is_some();
    match result {
        Ok(plan) => check_ok(request, agents, usage, now, plan, context),
        Err(message) => {
            assert!(!message.is_empty(), "empty refusal: {context}");
            if let Some(kind) = named(request.agent) {
                check_named_refusal(request, agents, usage, now, kind, context);
            } else if !named_model {
                check_auto_refusal(request, agents, usage, now, context);
            }
        }
    }
}

/// Whether the prompt asks for the large size, the same estimate the planner makes.
fn is_large_job(request: &PlanRequest) -> bool {
    crate::task::estimate(request.prompt.as_deref()).size == ModelSize::Large
}

fn named(choice: AgentChoice) -> Option<AgentKind> {
    match choice {
        AgentChoice::Auto => None,
        AgentChoice::Claude => Some(AgentKind::Claude),
        AgentChoice::Codex => Some(AgentKind::Codex),
        AgentChoice::Antigravity => Some(AgentKind::Antigravity),
        AgentChoice::Opencode => Some(AgentKind::Opencode),
    }
}

fn info_of(agents: &[AgentInfo], kind: AgentKind) -> Option<&AgentInfo> {
    agents.iter().find(|info| info.kind == kind)
}

fn report_of(usage: &[UsageReport], kind: AgentKind) -> Option<&UsageReport> {
    usage.iter().find(|report| report.agent == kind)
}

fn check_ok(
    request: &PlanRequest,
    agents: &[AgentInfo],
    usage: &[UsageReport],
    now: Millis,
    plan: &Plan,
    context: &str,
) {
    let info =
        info_of(agents, plan.agent).unwrap_or_else(|| panic!("chose a missing agent: {context}"));
    assert!(oracle::usable(Some(info), request), "chose an unusable agent: {context}");
    if let Some(kind) = named(request.agent) {
        assert_eq!(plan.agent, kind, "{context}");
    }
    let model = plan.model.as_ref().map(|id| {
        info.models
            .iter()
            .find(|m| m.id == *id)
            .cloned()
            .unwrap_or_else(|| model(id, ModelSize::Medium))
    });
    if !info.models.is_empty() {
        assert!(
            model.as_ref().is_some_and(|m| info.models.iter().any(|x| x.id == m.id)),
            "model not listed: {context}"
        );
    }
    let report = report_of(usage, plan.agent);
    let reserve = oracle::reserve(request, plan.agent);
    if named(request.agent).is_none() && oracle::named_model(request).is_none() {
        assert!(
            !oracle::blocked(report, model.as_ref(), reserve, now),
            "chose a model below its reserve: {context}"
        );
        assert!(
            !(is_large_job(request) && oracle::large_model_near_limit(report, model.as_ref(), now)),
            "chose a large model for a large job near the limit: {context}"
        );
    } else {
        assert!(!oracle::spent(report, model.as_ref(), now), "chose a spent model: {context}");
    }
}

fn check_auto_refusal(
    request: &PlanRequest,
    agents: &[AgentInfo],
    usage: &[UsageReport],
    now: Millis,
    context: &str,
) {
    for kind in ALL {
        let info = info_of(agents, kind);
        if !oracle::usable(info, request) {
            continue;
        }
        let info = info.unwrap_or_else(|| panic!("usable without info: {context}"));
        let reserve = oracle::reserve(request, kind);
        for option in oracle::options(info, request, false) {
            let report = report_of(usage, kind);
            let large_job = is_large_job(request);
            assert!(
                oracle::blocked(report, option.as_ref(), reserve, now)
                    || (large_job && oracle::large_model_near_limit(report, option.as_ref(), now)),
                "refused, but {kind:?} had quota above its reserve: {context}"
            );
        }
    }
}

fn check_named_refusal(
    request: &PlanRequest,
    agents: &[AgentInfo],
    usage: &[UsageReport],
    now: Millis,
    kind: AgentKind,
    context: &str,
) {
    let info = info_of(agents, kind);
    if !oracle::usable(info, request) {
        return;
    }
    let info = info.unwrap_or_else(|| panic!("usable without info: {context}"));
    let not_offered = oracle::named_model(request).is_some()
        && !info.models.is_empty()
        && oracle::options(info, request, true).is_empty();
    if not_offered {
        return;
    }
    let report = report_of(usage, kind);
    let all_spent = oracle::options(info, request, true)
        .iter()
        .all(|option| oracle::spent(report, option.as_ref(), now));
    assert!(all_spent, "refused a named agent that still had quota: {context}");
}

#[test]
fn an_agent_near_its_limit_gets_no_large_model_for_a_large_job() {
    // A large design task, and Claude at 20 percent of its 5 hours: the large model is not the one
    // it is given, the smaller one is.
    let claude = with_models(
        agent(AgentKind::Claude),
        vec![model("small", ModelSize::Small), model("big", ModelSize::Large)],
    );
    let usage = [five_hours(AgentKind::Claude, 20.0, 4)];
    let request = with_prompt(
        request(AgentChoice::Auto),
        "design the architecture of the whole migration and refactor every module",
    );
    let plan = plan(&request, &[claude], &usage).expect("a plan");
    assert_eq!(plan.model.as_deref(), Some("small"), "{}", plan.reason);
}

#[test]
fn usage_that_falls_over_a_series_of_jobs_changes_the_choice_at_the_right_moment() {
    // Codex has 40 percent with 4 hours of its 5-hour window left: its score is 48. Claude's score
    // is its percent times 1.2, and the first agent in the order wins within 5 points: Claude is
    // chosen while it has 36 percent or more, and Codex from 35 percent down.
    let agents = [agent(AgentKind::Claude), agent(AgentKind::Codex)];
    let request = request(AgentChoice::Auto);
    let codex = five_hours(AgentKind::Codex, 40.0, 4);
    let series = [
        (80.0, AgentKind::Claude),
        (50.0, AgentKind::Claude),
        (36.0, AgentKind::Claude),
        (35.0, AgentKind::Codex),
        (20.0, AgentKind::Codex),
    ];
    for (left, expected) in series {
        let usage = [five_hours(AgentKind::Claude, left, 4), codex.clone()];
        let plan = plan(&request, &agents, &usage).expect("a plan");
        assert_eq!(plan.agent, expected, "at {left} percent: {}", plan.reason);
        assert!(!plan.reason.is_empty());
    }
}

#[test]
fn a_large_job_is_refused_when_the_agent_near_its_limit_has_only_large_models() {
    // Claude at 20 percent of its 5 hours offers only large models, and the job is a design
    // task. Automatic choice gives it no large model while it is near its limit, so it is refused.
    let claude = with_models(agent(AgentKind::Claude), vec![model("big", ModelSize::Large)]);
    let usage = [five_hours(AgentKind::Claude, 20.0, 4)];
    let request = with_prompt(
        request(AgentChoice::Auto),
        "design the architecture of the whole migration and refactor every module",
    );
    let result = plan(&request, &[claude], &usage);
    assert!(result.is_err(), "a large model was chosen near the limit: {result:?}");
}
