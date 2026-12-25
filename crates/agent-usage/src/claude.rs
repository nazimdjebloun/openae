//! Claude Code usage: the OAuth token Claude Code stores locally, against
//! Anthropic's OAuth usage endpoint (the same call `/usage` makes).

use std::path::PathBuf;
use std::time::SystemTime;

use serde_json::Value;

use crate::reset;
use crate::{LimitWindow, UsageError, http};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

pub(crate) fn read() -> Result<Vec<LimitWindow>, UsageError> {
    let token = access_token().ok_or_else(|| {
        UsageError::NotSignedIn(
            "Claude Code isn't signed in on this device. Sign in with `claude` first.".into(),
        )
    })?;
    let authorization = format!("Bearer {token}");
    let answer = http::get(
        USAGE_URL,
        &[
            ("Authorization", authorization.as_str()),
            ("anthropic-beta", "oauth-2025-04-20"),
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("User-Agent", "claude-code/2.1.0"),
        ],
    )?;
    match answer.status {
        200 => {
            let body = http::json(&answer)?;
            let windows = parse_limits(&body);
            if windows.is_empty() {
                Err(UsageError::Unavailable(
                    "Claude didn't report any usage limits for this account.".into(),
                ))
            } else {
                Ok(windows)
            }
        }
        401 | 403 => Err(UsageError::AuthExpired(
            "Claude Code sign-in expired. Run `claude` to refresh it, then try again.".into(),
        )),
        429 => Err(UsageError::RateLimited(
            "Claude usage is rate limited. Try again in a few minutes.".into(),
        )),
        status => Err(UsageError::Unavailable(format!(
            "Claude usage is unavailable right now (HTTP {status})."
        ))),
    }
}

/// The OAuth access token from the credentials file Claude Code writes.
fn access_token() -> Option<String> {
    if let Some(path) = host::user_env::var_os("CLAUDE_CREDENTIALS_PATH")
        && let Some(token) = token_from_file(PathBuf::from(path))
    {
        return Some(token);
    }
    if let Some(dir) = host::user_env::var_os("CLAUDE_CONFIG_DIR")
        && let Some(token) = token_from_file(PathBuf::from(dir).join(".credentials.json"))
    {
        return Some(token);
    }
    let home = dirs_home()?;
    token_from_file(home.join(".claude").join(".credentials.json"))
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|home| !home.as_os_str().is_empty())
}

fn token_from_file(path: PathBuf) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    token_from_credentials(&value)
}

fn token_from_credentials(value: &Value) -> Option<String> {
    value
        .get("claudeAiOauth")?
        .get("accessToken")?
        .as_str()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
}

/// Turns a usage answer into limit windows. Newer answers carry a curated
/// `limits` array (including per-model weekly limits); older ones only have
/// `five_hour` and `seven_day`.
pub(crate) fn parse_limits(body: &Value) -> Vec<LimitWindow> {
    let mut windows = Vec::new();
    if let Some(limits) = body.get("limits").and_then(Value::as_array) {
        for item in limits {
            let label = match item.get("kind").and_then(Value::as_str).unwrap_or_default() {
                "session" => "Session".to_owned(),
                "weekly_all" => "Weekly".to_owned(),
                "weekly_scoped" => {
                    let Some(model) = model_name(item) else {
                        continue;
                    };
                    format!("Weekly · {model}")
                }
                _ => continue,
            };
            let Some(percent) = percent_of(item) else {
                continue;
            };
            windows.push(LimitWindow {
                label,
                used_percent: percent,
                resets_at: reset_of(item),
            });
        }
        if !windows.is_empty() {
            return windows;
        }
    }
    for (key, label) in [("five_hour", "Session"), ("seven_day", "Weekly")] {
        let Some(window) = body.get(key).filter(|window| !window.is_null()) else {
            continue;
        };
        let Some(percent) = percent_of(window) else {
            continue;
        };
        windows.push(LimitWindow {
            label: label.to_owned(),
            used_percent: percent,
            resets_at: reset_of(window),
        });
    }
    windows
}

fn percent_of(item: &Value) -> Option<f32> {
    item.get("percent")
        .or_else(|| item.get("utilization"))
        .and_then(Value::as_f64)
        .map(|value| value.clamp(0.0, 100.0) as f32)
}

fn reset_of(item: &Value) -> Option<SystemTime> {
    item.get("resets_at")
        .and_then(Value::as_str)
        .and_then(reset::parse_iso8601)
}

fn model_name(item: &Value) -> Option<&str> {
    item.pointer("/scope/model/display_name")
        .or_else(|| item.pointer("/scope/model/id"))
        .or_else(|| item.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;

    use super::{parse_limits, token_from_credentials};

    #[test]
    fn reads_the_token_from_claude_credentials() {
        let credentials = json!({
            "claudeAiOauth": { "accessToken": "sk-ant-oat01-test" }
        });
        assert_eq!(
            token_from_credentials(&credentials).as_deref(),
            Some("sk-ant-oat01-test")
        );
        assert_eq!(token_from_credentials(&json!({})), None);
    }

    #[test]
    fn prefers_the_curated_limits_array() {
        let body = json!({
            "five_hour": { "utilization": 1.0, "resets_at": null },
            "seven_day": { "utilization": 2.0, "resets_at": null },
            "limits": [
                {
                    "kind": "session",
                    "percent": 0,
                    "resets_at": null
                },
                {
                    "kind": "weekly_all",
                    "percent": 100,
                    "resets_at": "2026-12-22T12:00:00+00:00"
                },
                {
                    "kind": "weekly_scoped",
                    "percent": 42,
                    "resets_at": "2026-12-22T12:00:00+00:00",
                    "scope": { "model": { "display_name": "Fable" } }
                }
            ]
        });
        let windows = parse_limits(&body);
        let labels: Vec<&str> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["Session", "Weekly", "Weekly · Fable"]);
        assert_eq!(windows[1].used_percent, 100.0);
        assert_eq!(windows[2].used_percent, 42.0);
        assert!(windows[1].resets_at.is_some());
    }

    #[test]
    fn falls_back_to_the_legacy_windows() {
        let body = json!({
            "five_hour": { "utilization": 54.0, "resets_at": "2026-01-14T07:00:00Z" },
            "seven_day": { "utilization": 31.0, "resets_at": null },
            "seven_day_opus": null
        });
        let windows = parse_limits(&body);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Session");
        assert_eq!(windows[0].used_percent, 54.0);
        assert_eq!(
            windows[0].resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_768_374_000))
        );
        assert_eq!(windows[1].label, "Weekly");
        assert_eq!(windows[1].used_percent, 31.0);
        assert_eq!(windows[1].resets_at, None);
    }
}
