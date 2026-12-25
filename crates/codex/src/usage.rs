//! Reads the rate limit that Codex reports. The report counts what was used; the contract wants what is left.

use serde_json::Value;
use yukioshi_agent_protocol::{AgentKind, Millis, UsageReport, UsageWindow};

const SOURCE: &str = "codex app-server account/rateLimits";

/// Builds the report from a `rateLimits` object, as returned by `account/rateLimits/read` and sent in
/// `account/rateLimits/updated`. Returns `None` when there is no window to report.
pub fn report_from_rate_limits(rate_limits: Option<&Value>, now: Millis) -> Option<UsageReport> {
    let rate_limits = rate_limits?;
    let windows: Vec<UsageWindow> = ["primary", "secondary"]
        .iter()
        .filter_map(|key| rate_limits.get(*key))
        .filter_map(window)
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(UsageReport {
        agent: AgentKind::Codex,
        windows,
        fetched: now,
        source: SOURCE.into(),
        note: None,
    })
}

fn window(value: &Value) -> Option<UsageWindow> {
    let used = value.get("usedPercent").and_then(Value::as_f64)?;
    let minutes =
        value.get("windowDurationMins").and_then(Value::as_u64).and_then(|m| u32::try_from(m).ok());
    Some(UsageWindow {
        name: window_name(minutes),
        percent_left: (100.0 - used).clamp(0.0, 100.0) as f32,
        // Codex reports the reset in seconds; the contract uses milliseconds.
        resets_at: value
            .get("resetsAt")
            .and_then(Value::as_u64)
            .map(|seconds| seconds.saturating_mul(1000)),
        minutes,
        model: None,
    })
}

fn window_name(minutes: Option<u32>) -> String {
    match minutes {
        Some(m) if m % (24 * 60) == 0 => format!("{} days", m / (24 * 60)),
        Some(m) if m % 60 == 0 => format!("{} hours", m / 60),
        Some(m) => format!("{m} minutes"),
        None => "limit".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn used_percent_becomes_percent_left_and_seconds_become_millis() {
        let limits = json!({"primary": {"usedPercent": 1, "windowDurationMins": 300, "resetsAt": 1800548344}, "secondary": null});
        let report =
            report_from_rate_limits(Some(&limits), 42).unwrap_or_else(|| panic!("no report"));
        assert_eq!(report.windows.len(), 1);
        assert_eq!(report.windows[0].name, "5 hours");
        assert_eq!(report.windows[0].percent_left, 99.0);
        assert_eq!(report.windows[0].resets_at, Some(1_800_548_344_000));
        assert_eq!(report.fetched, 42);
    }

    #[test]
    fn missing_windows_give_no_report() {
        assert!(report_from_rate_limits(None, 0).is_none());
        assert!(report_from_rate_limits(Some(&json!({"primary": null})), 0).is_none());
    }

    #[test]
    fn weekly_and_monthly_windows_have_readable_names() {
        assert_eq!(window_name(Some(10080)), "7 days");
        assert_eq!(window_name(Some(43200)), "30 days");
        assert_eq!(window_name(Some(90)), "90 minutes");
    }
}
