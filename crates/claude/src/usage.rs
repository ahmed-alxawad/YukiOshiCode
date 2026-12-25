//! Reads the answer to `get_usage` (recorded in analysis/agent-protocols.md, section 2.13).

use serde_json::Value;
use yukioshi_agent_protocol::{AgentKind, Millis, UsageReport, UsageWindow};

/// The plan windows Claude Code reports, with their length in minutes and the model they count.
const WINDOWS: [(&str, &str, Option<u32>, Option<&str>); 4] = [
    ("five_hour", "5 hours", Some(300), None),
    ("seven_day", "week", Some(10080), None),
    ("seven_day_sonnet", "week (Sonnet)", Some(10080), Some("sonnet")),
    ("seven_day_opus", "week (Opus)", Some(10080), Some("opus")),
];

pub(crate) fn usage_report(response: &Value, now: Millis) -> UsageReport {
    let available = response.get("rate_limits_available").and_then(Value::as_bool);
    let note = match available {
        Some(true) => None,
        _ => Some("no plan limits for this login (API key or a cloud provider)".to_string()),
    };
    let limits = response.get("rate_limits").filter(|value| value.is_object());
    let windows = limits.map(windows).unwrap_or_default();
    UsageReport {
        agent: AgentKind::Claude,
        windows,
        fetched: now,
        source: "Claude Code, plan usage of the signed-in account".to_string(),
        note,
    }
}

/// The windows of a `rate_limit_event`, which report the use as a fraction and the reset in seconds.
pub(crate) fn unified_usage(info: &Value, fetched: Millis) -> Option<UsageReport> {
    let unified = info.get("unifiedWindows")?;
    if !unified.is_object() {
        return None;
    }
    let windows = WINDOWS
        .iter()
        .filter_map(|(key, name, minutes, model)| {
            let window = unified.get(*key)?;
            let used = window.get("utilization")?.as_f64()? * 100.0;
            Some(UsageWindow {
                name: name.to_string(),
                percent_left: (100.0 - used).clamp(0.0, 100.0) as f32,
                resets_at: window
                    .get("resetsAt")
                    .and_then(Value::as_u64)
                    .map(|seconds| seconds * 1000),
                minutes: *minutes,
                model: model.map(str::to_string),
            })
        })
        .collect();
    Some(UsageReport {
        agent: AgentKind::Claude,
        windows,
        fetched,
        source: "Claude Code, rate limit report during a turn".to_string(),
        note: None,
    })
}

fn windows(limits: &Value) -> Vec<UsageWindow> {
    WINDOWS
        .iter()
        .filter_map(|(key, name, minutes, model)| {
            let window = limits.get(*key)?;
            let used = window
                .get("utilization_precise")
                .and_then(Value::as_f64)
                .or_else(|| window.get("utilization").and_then(Value::as_f64))?;
            Some(UsageWindow {
                name: name.to_string(),
                percent_left: (100.0 - used).clamp(0.0, 100.0) as f32,
                resets_at: window
                    .get("resets_at")
                    .and_then(Value::as_str)
                    .and_then(parse_rfc3339_millis),
                minutes: *minutes,
                model: model.map(str::to_string),
            })
        })
        .collect()
}

/// Reads a time such as `2026-12-25T13:00:00.250+01:00`, in milliseconds since 1970.
pub(crate) fn parse_rfc3339_millis(text: &str) -> Option<Millis> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[13] != b':' {
        return None;
    }
    if (bytes[10] != b'T' && bytes[10] != b' ') || bytes[16] != b':' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    if second > 60 {
        return None;
    }
    let rest = &text[19..];
    let (millis, zone) = match rest.strip_prefix('.') {
        Some(after) => {
            let digits = after.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            let fraction = &after[..digits];
            let padded = format!("{fraction:0<3}");
            (padded[..3].parse::<i64>().ok()?, &after[digits..])
        }
        None => (0, rest),
    };
    let offset_minutes = match zone {
        "Z" | "z" => 0,
        _ => {
            let sign = match zone.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let zone_hours = zone.get(1..3)?.parse::<i64>().ok()?;
            let zone_minutes = zone.get(4..6)?.parse::<i64>().ok()?;
            sign * (zone_hours * 60 + zone_minutes)
        }
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_minutes * 60;
    u64::try_from(seconds * 1000 + millis).ok()
}

/// Days from 1970-01-01 to the given date (proleptic Gregorian calendar).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = (if year >= 0 { year } else { year - 399 }) / 400;
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_known_instants() {
        assert_eq!(parse_rfc3339_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_millis("2000-03-01T00:00:00Z"), Some(951_868_800_000));
        assert_eq!(parse_rfc3339_millis("2026-12-25T13:00:00+00:00"), Some(1_798_203_600_000));
        assert_eq!(parse_rfc3339_millis("2026-12-25T14:00:00.500+01:00"), Some(1_798_203_600_500));
    }

    #[test]
    fn refuses_text_that_is_not_a_time() {
        assert_eq!(parse_rfc3339_millis("tomorrow"), None);
        assert_eq!(parse_rfc3339_millis("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_millis("2026-12-25T13:00:00"), None);
        assert_eq!(parse_rfc3339_millis("2026-12-25T13:00:00.Z"), None);
        assert_eq!(parse_rfc3339_millis("2026-12-25T13:00:00*01:00"), None);
    }

    #[test]
    fn reports_the_percent_left_of_each_window() {
        let response = json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": {"utilization": 28, "utilization_precise": 27.5,
                              "resets_at": "2026-12-25T13:00:00+00:00"},
                "seven_day": {"utilization": null},
                "seven_day_opus": {"utilization": 150}
            }
        });
        let report = usage_report(&response, 42);
        assert_eq!(report.agent, AgentKind::Claude);
        assert_eq!(report.fetched, 42);
        assert!(report.note.is_none());
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].name, "5 hours");
        assert_eq!(report.windows[0].percent_left, 72.5);
        assert_eq!(report.windows[0].resets_at, Some(1_798_203_600_000));
        assert_eq!(report.windows[1].model.as_deref(), Some("opus"));
        assert_eq!(report.windows[1].percent_left, 0.0);
    }

    #[test]
    fn a_rate_limit_report_gives_fractions_and_seconds() {
        let info =
            json!({"unifiedWindows": {"five_hour": {"utilization": 0.27, "resetsAt": 1798203600}}});
        let report = unified_usage(&info, 7).expect("windows");
        assert_eq!(report.fetched, 7);
        assert_eq!(report.windows[0].percent_left, 73.0);
        assert_eq!(report.windows[0].resets_at, Some(1_798_203_600_000));
        assert!(unified_usage(&json!({"status": "allowed"}), 0).is_none());
    }

    #[test]
    fn explains_when_there_are_no_plan_limits() {
        let report = usage_report(&json!({"rate_limits_available": false, "rate_limits": null}), 0);
        assert!(report.windows.is_empty());
        assert!(report.note.is_some());
    }
}
