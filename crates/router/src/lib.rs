//! Chooses the agent, model and effort of a job. Pure: the clock and the usage arrive as values.

mod budget;
#[cfg(test)]
mod budget_tests;
mod quota;
mod rules;
mod task;
#[cfg(test)]
mod tests;
mod text;

use std::cmp::Ordering;
use std::collections::BTreeMap;

use yukioshi_agent_protocol::{
    AgentChoice, AgentInfo, AgentKind, Millis, ModelInfo, ModelSize, Plan, PlanAlternative,
    PlanRequest, Planner, UsageReport,
};

pub use budget::{Admission, admit, check_every, warning, warning_due, warning_level};
use quota::Quota;
pub use rules::DEFAULT_RESERVE;

/// Every agent, in the fixed order that decides near ties.
const AGENT_ORDER: [AgentKind; 4] =
    [AgentKind::Claude, AgentKind::Codex, AgentKind::Antigravity, AgentKind::Opencode];

/// The planner the backend uses. It keeps no state.
#[derive(Debug, Default, Clone, Copy)]
pub struct QuotaPlanner;

impl Planner for QuotaPlanner {
    fn plan(
        &self,
        request: &PlanRequest,
        agents: &[AgentInfo],
        usage: &[UsageReport],
        now: Millis,
    ) -> Result<Plan, String> {
        let ctx = Ctx::new(request, agents, usage, now);
        match named_agent(request.agent) {
            Some(kind) => choose_named(&ctx, kind),
            None => choose_auto(&ctx),
        }
    }
}

/// The quota left of an agent for the model with this id, and when that window resets. None when
/// it is unknown. Only the id of the model decides which windows count.
pub fn quota_left(
    report: Option<&UsageReport>,
    model: Option<&str>,
    now: Millis,
) -> Option<(f32, Option<Millis>)> {
    let model = model.map(|id| ModelInfo {
        id: id.to_string(),
        name: None,
        size: ModelSize::Medium,
        efforts: Vec::new(),
    });
    let quota = quota::evaluate(report, model.as_ref(), 0.0, now);
    quota.scarcest.known.then_some((quota.scarcest.left, quota.scarcest.resets_at))
}

/// Which of two reports of one agent to trust: the newer one, then the one with less quota
/// left, then the source. The answer must not depend on the order of the list.
fn trusts_more(a: &UsageReport, b: &UsageReport) -> Ordering {
    a.fetched
        .cmp(&b.fetched)
        .then_with(|| lowest_percent(b).total_cmp(&lowest_percent(a)))
        .then_with(|| a.source.cmp(&b.source))
}

fn lowest_percent(report: &UsageReport) -> f32 {
    report.windows.iter().map(|window| window.percent_left).fold(f32::INFINITY, f32::min)
}

fn named_agent(choice: AgentChoice) -> Option<AgentKind> {
    match choice {
        AgentChoice::Auto => None,
        AgentChoice::Claude => Some(AgentKind::Claude),
        AgentChoice::Codex => Some(AgentKind::Codex),
        AgentChoice::Antigravity => Some(AgentKind::Antigravity),
        AgentChoice::Opencode => Some(AgentKind::Opencode),
    }
}

/// The request with its inputs sorted by agent, so that the order of the caller's lists
/// does not change the answer.
struct Ctx<'a> {
    request: &'a PlanRequest,
    infos: BTreeMap<AgentKind, &'a AgentInfo>,
    reports: BTreeMap<AgentKind, &'a UsageReport>,
    now: Millis,
    task: task::Estimate,
}

impl<'a> Ctx<'a> {
    fn new(
        request: &'a PlanRequest,
        agents: &'a [AgentInfo],
        usage: &'a [UsageReport],
        now: Millis,
    ) -> Self {
        let mut infos = BTreeMap::new();
        for info in agents {
            // A second listing of the same agent is ignored.
            infos.entry(info.kind).or_insert(info);
        }
        let mut reports: BTreeMap<AgentKind, &'a UsageReport> = BTreeMap::new();
        // A report dated after now (the clock was set back) is unusable, so it must not hide
        // an older report that can still be read.
        for report in usage.iter().filter(|report| report.fetched <= now) {
            if reports.get(&report.agent).is_none_or(|old| trusts_more(report, old).is_gt()) {
                reports.insert(report.agent, report);
            }
        }
        let task = task::estimate(request.prompt.as_deref());
        Self { request, infos, reports, now, task }
    }

    fn info(&self, kind: AgentKind) -> Option<&'a AgentInfo> {
        self.infos.get(&kind).copied()
    }

    fn report(&self, kind: AgentKind) -> Option<&'a UsageReport> {
        self.reports.get(&kind).copied()
    }

    /// The reserve from the request when it is a usable percent, else the default.
    fn reserve(&self, kind: AgentKind) -> f32 {
        self.request
            .reserve
            .get(&kind)
            .copied()
            .filter(|reserve| reserve.is_finite() && (0.0..=100.0).contains(reserve))
            .unwrap_or(rules::DEFAULT_RESERVE)
    }

    fn named_model(&self) -> Option<&'a str> {
        self.request.model.as_deref().map(str::trim).filter(|model| !model.is_empty())
    }

    /// The agent's general quota is short: its scarcest window is below `rules::SHORT_QUOTA`.
    fn near_limit(&self, kind: AgentKind) -> bool {
        let general = quota::evaluate(self.report(kind), None, self.reserve(kind), self.now);
        general.scarcest.left < rules::SHORT_QUOTA
    }

    /// The size the task asks for, one smaller when the agent's general quota is short.
    fn desired_size(&self, kind: AgentKind) -> ModelSize {
        if self.near_limit(kind) { task::smaller(self.task.size) } else { self.task.size }
    }

    /// The agent, when it is installed, has no problem and can do what the request needs.
    fn installed(&self, kind: AgentKind) -> Result<&'a AgentInfo, String> {
        let name = text::agent_name(kind);
        let info = self
            .info(kind)
            .filter(|info| info.program.is_some())
            .ok_or_else(|| format!("{name} is not installed on this computer."))?;
        if let Some(problem) = &info.problem {
            return Err(format!("{name} cannot be used now: {}", text::sentence(problem)));
        }
        if self.request.output_schema && !info.abilities.output_schema {
            return Err(format!(
                "{name} cannot return a structured answer, which this request needs."
            ));
        }
        Ok(info)
    }

    /// The models the agent may run, best fit first. A named model is the only one. An agent
    /// that lists no models gets one option with no model, or the named model as it was typed
    /// when the agent is named, because its models cannot be checked.
    fn model_options(
        &self,
        kind: AgentKind,
        info: &AgentInfo,
        agent_named: bool,
    ) -> Result<Vec<Option<ModelInfo>>, String> {
        let name = text::agent_name(kind);
        let desired = self.desired_size(kind);
        match self.named_model() {
            Some(wanted) if info.models.is_empty() && agent_named => Ok(vec![Some(ModelInfo {
                id: wanted.to_string(),
                name: None,
                size: desired,
                efforts: Vec::new(),
            })]),
            Some(wanted) if info.models.is_empty() => {
                Err(format!("{name} lists no models, so {wanted} cannot be checked on it."))
            }
            Some(wanted) => info
                .models
                .iter()
                .find(|model| quota::names(model, wanted))
                .map(|model| vec![Some(model.clone())])
                .ok_or_else(|| {
                    let offered: Vec<&str> = info.models.iter().map(|m| m.id.as_str()).collect();
                    format!("{name} does not offer {wanted}. It offers: {}.", offered.join(", "))
                }),
            None if info.models.is_empty() => Ok(vec![None]),
            None => Ok(sorted_by_fit(&info.models, desired).into_iter().map(Some).collect()),
        }
    }
}

/// The models nearest to the wanted size come first. Equal distances prefer the smaller model,
/// and then the id decides, so the list order of the agent does not matter.
fn sorted_by_fit(models: &[ModelInfo], desired: ModelSize) -> Vec<ModelInfo> {
    let mut sorted = models.to_vec();
    sorted.sort_by_key(|model| {
        let distance = (task::rank(model.size) - task::rank(desired)).abs();
        (distance, task::rank(model.size), model.id.clone())
    });
    sorted
}

/// The first option above its reserve, in order of fit. Without one, the option with the most
/// quota left, so that the reason can say how long the wait is.
fn pick(choices: Vec<Choice>) -> Option<Choice> {
    let mut best: Option<Choice> = None;
    for choice in choices {
        if !choice.quota.blocked {
            return Some(choice);
        }
        let keep = best
            .as_ref()
            .is_some_and(|kept| kept.quota.scarcest.left >= choice.quota.scarcest.left);
        if !keep {
            best = Some(choice);
        }
    }
    best
}

/// One model of one agent, with its quota.
struct Choice {
    model: Option<ModelInfo>,
    quota: Quota,
}

/// Whether an agent can be used, and if so, with which model.
enum Verdict {
    /// Cannot be used. The sentence says why.
    Out(String),
    /// Can be used. It may still be below its reserve, see `Quota::blocked`.
    Ready(Choice),
}

fn verdict(ctx: &Ctx, kind: AgentKind, agent_named: bool) -> Verdict {
    let info = match ctx.installed(kind) {
        Ok(info) => info,
        Err(reason) => return Verdict::Out(reason),
    };
    // Automatic choice leaves out an agent that cannot ask, unless the job may do anything.
    if !agent_named && !ctx.request.allow_all && !info.abilities.permission_requests {
        return Verdict::Out(format!(
            "{} cannot ask for permission, so it is not chosen automatically for this job.",
            text::agent_name(kind),
        ));
    }
    let mut options = match ctx.model_options(kind, info, agent_named) {
        Ok(options) => options,
        Err(reason) => return Verdict::Out(reason),
    };
    // Automatic choice gives a large job no large model while the agent is near its limit.
    if !agent_named && ctx.task.size == ModelSize::Large && ctx.near_limit(kind) {
        options.retain(|model| model.as_ref().is_none_or(|model| model.size != ModelSize::Large));
        if options.is_empty() {
            return Verdict::Out(format!(
                "{} is near its limit, so it gets no large model for this design or debugging job.",
                text::agent_name(kind),
            ));
        }
    }
    let reserve = ctx.reserve(kind);
    let choices: Vec<Choice> = options
        .into_iter()
        .map(|model| {
            let quota = quota::evaluate(ctx.report(kind), model.as_ref(), reserve, ctx.now);
            Choice { model, quota }
        })
        .collect();
    match pick(choices) {
        Some(choice) => Verdict::Ready(choice),
        None => Verdict::Out(format!("{} lists no model to run.", text::agent_name(kind))),
    }
}

fn choose_auto(ctx: &Ctx) -> Result<Plan, String> {
    let verdicts: Vec<(AgentKind, Verdict)> =
        AGENT_ORDER.iter().map(|&kind| (kind, verdict(ctx, kind, false))).collect();
    // A named model may still be used below the reserve when nothing else offers it.
    let fallback = ctx.named_model().is_some();
    match winner(&verdicts, fallback) {
        Some((kind, chosen)) => Ok(auto_plan(ctx, &verdicts, kind, chosen)),
        None => Err(explain(ctx, &verdicts)),
    }
}

/// The agent with the highest score. Agents within `rules::NEAR_TIE` of it are equal, and the
/// first of them in `AGENT_ORDER` wins.
fn winner(verdicts: &[(AgentKind, Verdict)], fallback: bool) -> Option<(AgentKind, &Choice)> {
    let mut usable = ready(verdicts, |choice| !choice.quota.blocked);
    if usable.is_empty() && fallback {
        usable = ready(verdicts, |choice| !choice.quota.is_spent());
    }
    let best =
        usable.iter().map(|(_, choice)| choice.quota.score()).fold(f32::NEG_INFINITY, f32::max);
    usable.into_iter().find(|(_, choice)| choice.quota.score() >= best - rules::NEAR_TIE)
}

fn ready(
    verdicts: &[(AgentKind, Verdict)],
    keep: impl Fn(&Choice) -> bool,
) -> Vec<(AgentKind, &Choice)> {
    verdicts
        .iter()
        .filter_map(|(kind, verdict)| match verdict {
            Verdict::Ready(choice) if keep(choice) => Some((*kind, choice)),
            _ => None,
        })
        .collect()
}

fn auto_plan(
    ctx: &Ctx,
    verdicts: &[(AgentKind, Verdict)],
    kind: AgentKind,
    chosen: &Choice,
) -> Plan {
    let model_note = model_note(ctx, kind, chosen);
    let reserve_note = if chosen.quota.blocked {
        format!(
            " It is below its {}% reserve, used only because no agent is above its reserve and the request names a model.",
            text::percent(ctx.reserve(kind)),
        )
    } else {
        String::new()
    };
    let reason = format!(
        "{} has the most quota that would otherwise go unused: {}.{reserve_note}{model_note}",
        text::agent_name(kind),
        text::quota_sentence(&chosen.quota, ctx.now),
    );
    let others = verdicts
        .iter()
        .filter(|(other, _)| *other != kind)
        .map(|(other, verdict)| alternative(ctx, *other, verdict, (kind, chosen)))
        .collect();
    plan_of(ctx, kind, chosen, reason, others)
}

fn choose_named(ctx: &Ctx, kind: AgentKind) -> Result<Plan, String> {
    let name = text::agent_name(kind);
    let chosen = match verdict(ctx, kind, true) {
        Verdict::Out(reason) => return Err(reason),
        Verdict::Ready(choice) => choice,
    };
    if chosen.quota.is_spent() {
        let when = match chosen.quota.scarcest.resets_at.filter(|at| *at > ctx.now) {
            Some(at) => format!(", it resets {}", text::until(ctx.now, at)),
            None => ", and the reset time is unknown".to_string(),
        };
        return Err(format!("{name} has no quota left{when}."));
    }
    let quota = text::quota_sentence(&chosen.quota, ctx.now);
    let reason = if chosen.quota.blocked {
        format!(
            "You named {name}, so it is used although it is below its {}% reserve: {quota}.",
            text::percent(ctx.reserve(kind)),
        )
    } else {
        format!("You named {name}; {quota}.")
    };
    let reason = format!("{reason}{}", model_note(ctx, kind, &chosen));
    let others = AGENT_ORDER
        .iter()
        .filter(|other| **other != kind)
        .map(|&other| match verdict(ctx, other, false) {
            Verdict::Ready(choice) => PlanAlternative {
                agent: other,
                percent_left: known_percent(&choice.quota),
                why_not: format!("Not used: you named {name}."),
            },
            Verdict::Out(reason) => {
                PlanAlternative { agent: other, percent_left: None, why_not: reason }
            }
        })
        .collect();
    Ok(plan_of(ctx, kind, &chosen, reason, others))
}

fn plan_of(
    ctx: &Ctx,
    kind: AgentKind,
    chosen: &Choice,
    reason: String,
    others: Vec<PlanAlternative>,
) -> Plan {
    Plan {
        agent: kind,
        model: chosen.model.as_ref().map(|model| model.id.clone()),
        effort: chosen.model.as_ref().and_then(|model| task::effort_for(model, ctx.task.size)),
        reason,
        others,
    }
}

/// Names the model and why it fits the task. Says so when the quota made it one size smaller.
fn model_note(ctx: &Ctx, kind: AgentKind, chosen: &Choice) -> String {
    let Some(model) = &chosen.model else {
        return String::new();
    };
    let shorter = if ctx.desired_size(kind) == ctx.task.size {
        ""
    } else {
        "; the quota is short, so one size smaller"
    };
    format!(
        " Model {} ({}) for {}{shorter}.",
        model.id,
        text::size_name(model.size),
        ctx.task.reason,
    )
}

fn alternative(
    ctx: &Ctx,
    kind: AgentKind,
    verdict: &Verdict,
    winner: (AgentKind, &Choice),
) -> PlanAlternative {
    match verdict {
        Verdict::Out(reason) => {
            PlanAlternative { agent: kind, percent_left: None, why_not: reason.clone() }
        }
        Verdict::Ready(choice) => PlanAlternative {
            agent: kind,
            percent_left: known_percent(&choice.quota),
            why_not: why_not_ready(ctx, kind, choice, winner),
        },
    }
}

fn why_not_ready(
    ctx: &Ctx,
    kind: AgentKind,
    choice: &Choice,
    (winner_kind, winner): (AgentKind, &Choice),
) -> String {
    let quota = text::quota_sentence(&choice.quota, ctx.now);
    if choice.quota.blocked {
        return format!("Below its {}% reserve: {quota}.", text::percent(ctx.reserve(kind)),);
    }
    let winner_name = text::agent_name(winner_kind);
    let winner_quota = text::quota_sentence(&winner.quota, ctx.now);
    if choice.quota.score() >= winner.quota.score() - rules::NEAR_TIE {
        format!(
            "Has {quota}, almost as much as {winner_name} with {winner_quota}; {winner_name} comes first in the fixed order."
        )
    } else {
        format!(
            "Has {quota}, less quota that would otherwise go unused than {winner_name} with {winner_quota}."
        )
    }
}

/// Why no agent is used. Says when the first agent above its reserve is back.
fn explain(ctx: &Ctx, verdicts: &[(AgentKind, Verdict)]) -> String {
    let below: Vec<(AgentKind, &Choice)> = ready(verdicts, |_| true);
    let mut parts = vec![if below.is_empty() {
        "No agent can run this request.".to_string()
    } else {
        "No agent is above its reserve.".to_string()
    }];
    for (kind, choice) in &below {
        parts.push(format!(
            "{}: {}. Below its {}% reserve.",
            text::agent_name(*kind),
            text::quota_sentence(&choice.quota, ctx.now),
            text::percent(ctx.reserve(*kind)),
        ));
    }
    let first_back =
        below.iter().filter_map(|(kind, choice)| choice.quota.back_at.map(|at| (at, *kind))).min();
    if !below.is_empty() {
        parts.push(match first_back {
            Some((at, kind)) => format!(
                "The first one is back {} ({}).",
                text::until(ctx.now, at),
                text::agent_name(kind),
            ),
            None => "The reset time of the first one is unknown.".to_string(),
        });
    }
    for (_, verdict) in verdicts {
        if let Verdict::Out(reason) = verdict {
            parts.push(reason.clone());
        }
    }
    parts.join(" ")
}

fn known_percent(quota: &Quota) -> Option<f32> {
    quota.scarcest.known.then(|| quota.scarcest.left.floor())
}
