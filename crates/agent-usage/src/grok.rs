//! Grok Build usage: the plan window the Grok CLI reports through
//! `grok usage --json` using the sign-in it already stores.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::{LimitWindow, UsageError};

pub(crate) fn read() -> Result<Vec<LimitWindow>, UsageError> {
    let output = host::process::command("grok")
        .args(["--no-auto-update", "usage", "--json"])
        .output()
        .map_err(|error| UsageError::Unavailable(format!("Couldn't run `grok usage`: {error}")))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let text = text.trim();
        if text.to_ascii_lowercase().contains("not logged in")
            || text.to_ascii_lowercase().contains("login")
        {
            return Err(UsageError::NotSignedIn(
                "Grok isn't signed in on this device. Run `grok login` first.".into(),
            ));
        }
        return Err(UsageError::Unavailable(if text.is_empty() {
            "Grok usage is unavailable right now.".into()
        } else {
            format!("Grok usage is unavailable: {text}")
        }));
    }
    let body: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        UsageError::Unavailable(format!("Grok's usage answer wasn't clear: {error}"))
    })?;
    if body
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| status != "ok")
    {
        let message = body
            .get("error")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Grok reported no usage for this account.");
        return Err(UsageError::Unavailable(message.to_string()));
    }
    let windows = parse_usage(&body);
    if windows.is_empty() {
        return Err(UsageError::NotSignedIn(
            "Grok isn't signed in on this device. Run `grok login` first.".into(),
        ));
    }
    Ok(windows)
}

pub(crate) fn parse_usage(body: &Value) -> Vec<LimitWindow> {
    let Some(used) = body.get("usedPercent").and_then(Value::as_f64) else {
        return Vec::new();
    };
    let label = body
        .get("period")
        .and_then(Value::as_str)
        .map(period_label)
        .unwrap_or_else(|| "Plan".to_string());
    let resets_at = body
        .get("resetsAt")
        .and_then(Value::as_str)
        .and_then(parse_time);
    vec![LimitWindow {
        label,
        used_percent: used.clamp(0., 100.) as f32,
        resets_at,
    }]
}

fn period_label(period: &str) -> String {
    match period.to_ascii_lowercase().as_str() {
        "month" | "monthly" => "Monthly".to_string(),
        "week" | "weekly" => "Weekly".to_string(),
        "day" | "daily" => "Daily".to_string(),
        "5h" | "five_hour" | "5-hour" => "5-hour".to_string(),
        other if !other.is_empty() => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
        _ => "Plan".to_string(),
    }
}

/// Parses an RFC 3339 UTC timestamp such as `2027-01-06T20:16:27Z`.
fn parse_time(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    let (date, time) = text.split_once('T').or_else(|| text.split_once(' '))?;
    let time = time.trim_end_matches('Z');
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: f64 = time_parts.next()?.parse().ok()?;
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second.floor() as i64;
    if seconds < 0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs(seconds as u64))
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grok_usage_json() {
        let body: Value = serde_json::from_str(
            r#"{"status":"ok","plan":"Free","period":null,"usedPercent":12.5,"resetsAt":"2027-01-06T20:16:27Z","payAsYouGo":{"mode":"disabled"},"partialFailure":null}"#,
        )
        .unwrap();
        let windows = parse_usage(&body);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Plan");
        assert!((windows[0].used_percent - 12.5).abs() < 0.01);
        assert!(windows[0].resets_at.is_some());
    }
}
