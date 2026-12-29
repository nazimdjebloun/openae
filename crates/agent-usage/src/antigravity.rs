//! Antigravity usage: the plan windows reported by `agy usage --json` using the
//! Google sign-in the CLI already stores.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::{LimitWindow, UsageError};

pub(crate) fn read() -> Result<Vec<LimitWindow>, UsageError> {
    let output = host::process::command("agy")
        .args(["usage", "--json"])
        .output()
        .map_err(|error| UsageError::Unavailable(format!("Couldn't run `agy usage`: {error}")))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let text = text.trim();
        let lower = text.to_ascii_lowercase();
        if lower.contains("not signed in")
            || lower.contains("not logged in")
            || lower.contains("authentication")
            || lower.contains("login")
        {
            return Err(UsageError::NotSignedIn(
                "Antigravity isn't signed in on this device. Run `agy` to sign in first.".into(),
            ));
        }
        return Err(UsageError::Unavailable(if text.is_empty() {
            "Antigravity usage is unavailable right now.".into()
        } else {
            format!("Antigravity usage is unavailable: {text}")
        }));
    }
    let body: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        UsageError::Unavailable(format!("Antigravity's usage answer wasn't clear: {error}"))
    })?;
    if body
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| !status.eq_ignore_ascii_case("success") && status != "ok")
    {
        let message = body
            .get("error")
            .or_else(|| body.get("message"))
            .or_else(|| body.get("response"))
            .and_then(Value::as_str)
            .unwrap_or("Antigravity reported no usage for this account.");
        return Err(UsageError::Unavailable(message.trim().to_string()));
    }
    let windows = parse_usage(&body);
    if windows.is_empty() {
        return Err(UsageError::Unavailable(
            "Antigravity reported no quota windows for this account.".into(),
        ));
    }
    Ok(windows)
}

pub(crate) fn parse_usage(body: &Value) -> Vec<LimitWindow> {
    let groups = body
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let multiple = groups.len() > 1;
    let mut windows = Vec::new();
    for group in &groups {
        let group_name = group
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let remaining = bucket
                .get("remaining_fraction")
                .or_else(|| bucket.get("remainingFraction"))
                .and_then(Value::as_f64);
            let Some(remaining) = remaining else {
                continue;
            };
            let used_percent = ((1.0 - remaining).clamp(0.0, 1.0) * 100.0) as f32;
            let window = bucket
                .get("window")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|window| !window.is_empty());
            let name = bucket
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            let base = match window {
                Some(window) => title(window),
                None => name.unwrap_or("Usage").to_string(),
            };
            let label = match (multiple, group_name) {
                (true, Some(group)) => format!("{group} · {base}"),
                _ => base,
            };
            let resets_at = bucket
                .get("reset_time")
                .or_else(|| bucket.get("resetTime"))
                .and_then(Value::as_str)
                .and_then(parse_time);
            windows.push(LimitWindow {
                label,
                used_percent,
                resets_at,
            });
        }
    }
    windows.sort_by(|a, b| {
        window_rank(&a.label)
            .cmp(&window_rank(&b.label))
            .then_with(|| a.label.cmp(&b.label))
    });
    windows
}

fn title(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn window_rank(label: &str) -> u8 {
    let lower = label.to_ascii_lowercase();
    if lower.contains("5-hour") || lower.contains("hour") {
        0
    } else if lower.contains("day") || lower.contains("daily") {
        1
    } else if lower.contains("week") {
        2
    } else if lower.contains("month") {
        3
    } else {
        4
    }
}

fn parse_time(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    let (date, rest) = text.split_once('T').or_else(|| text.split_once(' '))?;
    let (time, offset) = split_offset(rest)?;
    let time = time.split('.').next()?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: f64 = time_parts.next()?.parse().ok()?;
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 - offset + second.floor() as i64;
    if seconds < 0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs(seconds as u64))
}

fn split_offset(rest: &str) -> Option<(&str, i64)> {
    let rest = rest.trim();
    if let Some(time) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        return Some((time, 0));
    }
    let Some(index) = rest.rfind(['+', '-']) else {
        return Some((rest, 0));
    };
    let (time, zone) = rest.split_at(index);
    let mut parts = zone[1..].split(':');
    let hours: i64 = parts.next()?.parse().ok()?;
    let minutes: i64 = parts.next().unwrap_or("0").parse().ok()?;
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    Some((time, sign * (hours * 3600 + minutes * 60)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_antigravity_usage_json() {
        let body: Value = serde_json::from_str(
            r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.75,"reset_time":"2027-01-04T20:37:13Z"}]}]}}}"#,
        )
        .unwrap();
        let windows = parse_usage(&body);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Weekly");
        assert!((windows[0].used_percent - 25.0).abs() < 0.01);
        assert!(windows[0].resets_at.is_some());
    }

    #[test]
    fn parses_multiple_groups_and_buckets_in_order() {
        let body: Value = serde_json::json!({
            "command": { "data": { "groups": [
                { "name": "Gemini", "buckets": [
                    { "window": "daily", "remaining_fraction": 0.5 }
                ]},
                { "name": "Claude", "buckets": [
                    { "window": "weekly", "remaining_fraction": 1.0 }
                ]}
            ]}}
        });
        let windows = parse_usage(&body);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Gemini · Daily");
        assert_eq!(windows[1].label, "Claude · Weekly");
    }

    #[test]
    fn parses_timezone_offsets() {
        assert_eq!(
            parse_time("2027-01-04T20:37:13+02:00"),
            parse_time("2027-01-04T18:37:13Z")
        );
        assert_eq!(
            parse_time("2027-01-04T20:37:13-05:00"),
            parse_time("2027-01-05T01:37:13Z")
        );
    }
}
