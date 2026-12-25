//! Reads the output of `agy usage`: one line per quota, tab separated.
//! Example: `Gemini Models<TAB>Weekly Limit Remaining<TAB>74%<TAB>2026-12-26T21:51:31Z`.
//! The percentage is what is left. The reset time is ISO 8601 UTC, and may be missing.

use yukioshi_agent_protocol::{Millis, ModelInfo, UsageWindow};

const WEEK_MINUTES: u32 = 7 * 24 * 60;
const FIVE_HOURS_MINUTES: u32 = 5 * 60;

/// Turns the output into windows. A group that stands for several models becomes one window per
/// known member, so the planner can match each model id. With no known member the window has no
/// model and counts for the whole agent.
pub fn windows_from_agy(text: &str, models: &[ModelInfo]) -> Vec<UsageWindow> {
    let mut windows = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Some(row) = parse_row(line) else {
            continue;
        };
        let members = group_members(&row.group, models);
        if members.is_empty() {
            windows.push(row.window(None));
        }
        for member in members {
            windows.push(row.window(Some(member)));
        }
    }
    windows
}

struct Row {
    group: String,
    label: String,
    percent_left: f32,
    resets_at: Option<Millis>,
}

impl Row {
    fn window(&self, model: Option<String>) -> UsageWindow {
        let (name, minutes) = if self.label.contains("Weekly") {
            ("week", Some(WEEK_MINUTES))
        } else if self.label.contains("Five Hour") {
            ("5 hours", Some(FIVE_HOURS_MINUTES))
        } else {
            (self.label.as_str(), None)
        };
        UsageWindow {
            name: name.to_string(),
            percent_left: self.percent_left,
            resets_at: self.resets_at,
            minutes,
            model,
        }
    }
}

fn parse_row(line: &str) -> Option<Row> {
    let mut fields: Vec<&str> = line.split('\t').map(str::trim).filter(|f| !f.is_empty()).collect();
    if fields.len() < 3 {
        fields = line.split("  ").map(str::trim).filter(|f| !f.is_empty()).collect();
    }
    let [group, label, percent, rest @ ..] = fields.as_slice() else {
        return None;
    };
    let percent_left: f32 = percent.strip_suffix('%')?.trim().parse().ok()?;
    if !(0.0..=100.0).contains(&percent_left) {
        return None;
    }
    let resets_at = rest.first().and_then(|iso| parse_iso_utc(iso));
    Some(Row { group: group.to_string(), label: label.to_string(), percent_left, resets_at })
}

/// The known models a group name stands for. `Gemini Models` is every model with "gemini" in its
/// id, `Claude and GPT models` is every "claude" or "gpt" model.
fn group_members(group: &str, models: &[ModelInfo]) -> Vec<String> {
    let group = group.to_lowercase();
    let families: Vec<&str> =
        ["gemini", "claude", "gpt"].into_iter().filter(|family| group.contains(family)).collect();
    models
        .iter()
        .filter(|model| {
            let id = model.id.to_lowercase();
            families.iter().any(|family| id.contains(family))
        })
        .map(|model| model.id.clone())
        .collect()
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fraction]Z` into milliseconds since 1970.
pub fn parse_iso_utc(text: &str) -> Option<Millis> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    let time = time.split('.').next()?;
    let mut time_parts = time.split(':');
    let hour: u64 = time_parts.next()?.parse().ok()?;
    let minute: u64 = time_parts.next()?.parse().ok()?;
    let second: u64 = time_parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds =
        days.checked_mul(86_400)?.checked_add((hour * 3600 + minute * 60 + second) as i64)?;
    u64::try_from(seconds).ok()?.checked_mul(1000)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 } as i64;
    let day_of_year = (153 * shifted_month + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> ModelInfo {
        ModelInfo { id: id.into(), name: None, size: Default::default(), efforts: vec![] }
    }

    fn sample() -> String {
        include_str!("../tests/fixtures/agy/usage.tsv").to_string()
    }

    #[test]
    fn parses_percent_left_and_the_window_length() {
        let windows = windows_from_agy(&sample(), &[]);
        assert_eq!(windows.len(), 4);
        assert_eq!(windows[0].name, "week");
        assert_eq!(windows[0].minutes, Some(10_080));
        assert_eq!(windows[0].percent_left, 74.0);
        assert_eq!(windows[1].name, "5 hours");
        assert_eq!(windows[1].minutes, Some(300));
        assert_eq!(windows[3].resets_at, None);
    }

    #[test]
    fn group_without_known_members_counts_for_the_whole_agent() {
        let windows = windows_from_agy(&sample(), &[]);
        assert!(windows.iter().all(|window| window.model.is_none()));
    }

    #[test]
    fn group_with_known_members_gives_one_window_per_member() {
        let models = [
            model("gemini-3-pro"),
            model("gemini-3-flash"),
            model("claude-sonnet-5"),
            model("gpt-oss-120b"),
            model("some-other"),
        ];
        let windows = windows_from_agy(&sample(), &models);
        let gemini: Vec<_> = windows
            .iter()
            .filter(|w| w.model.as_deref().is_some_and(|m| m.starts_with("gemini")))
            .collect();
        assert_eq!(gemini.len(), 4, "two gemini models, two gemini windows");
        assert!(gemini.iter().all(|w| w.percent_left == 74.0 || w.percent_left == 1.0));
        let claude_week: Vec<_> = windows
            .iter()
            .filter(|w| w.name == "week" && w.model.as_deref() == Some("claude-sonnet-5"))
            .collect();
        assert_eq!(claude_week.len(), 1);
        assert_eq!(claude_week[0].percent_left, 99.0);
        assert!(windows.iter().all(|w| w.model.as_deref() != Some("some-other")));
    }

    #[test]
    fn reads_iso_times() {
        assert_eq!(parse_iso_utc("2000-03-01T00:00:00Z"), Some(951_868_800_000));
        assert_eq!(parse_iso_utc("1970-01-01T00:00:01.250Z"), Some(1_000));
        assert_eq!(parse_iso_utc("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_iso_utc("2026-12-26 21:51:31"), None);
    }

    #[test]
    fn skips_lines_it_cannot_read() {
        let text = "garbage\nGemini Models\tWeekly Limit Remaining\tnot-a-number\n";
        assert!(windows_from_agy(text, &[]).is_empty());
    }
}
