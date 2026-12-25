//! Codex usage: the OAuth token Codex CLI keeps in `$CODEX_HOME/auth.json`
//! (default `~/.codex/auth.json`), against the ChatGPT usage endpoint.

use std::path::PathBuf;
use std::time::SystemTime;

use serde_json::Value;

use crate::reset;
use crate::{LimitWindow, UsageError, http};

const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

pub(crate) fn read() -> Result<Vec<LimitWindow>, UsageError> {
    let auth = credentials().ok_or_else(|| {
        UsageError::NotSignedIn(
            "Codex isn't signed in on this device. Run `codex login` first.".into(),
        )
    })?;
    let authorization = format!("Bearer {}", auth.access_token);
    let mut headers = vec![
        ("Authorization", authorization.as_str()),
        ("Accept", "application/json"),
        ("User-Agent", "codex_cli_rs/0.0.0"),
    ];
    if let Some(account_id) = auth.account_id.as_deref() {
        headers.push(("ChatGPT-Account-Id", account_id));
    }
    let answer = http::get(USAGE_URL, &headers)?;
    match answer.status {
        200 => {
            let body = http::json(&answer)?;
            let windows = parse_usage(&body);
            if windows.is_empty() {
                Err(UsageError::Unavailable(
                    "Codex didn't report any usage limits for this account.".into(),
                ))
            } else {
                Ok(windows)
            }
        }
        401 | 403 => Err(UsageError::AuthExpired(
            "Codex sign-in expired. Run `codex login` again, then try again.".into(),
        )),
        429 => Err(UsageError::RateLimited(
            "Codex usage is rate limited. Try again in a few minutes.".into(),
        )),
        status => Err(UsageError::Unavailable(format!(
            "Codex usage is unavailable right now (HTTP {status})."
        ))),
    }
}

struct Credentials {
    access_token: String,
    account_id: Option<String>,
}

fn credentials() -> Option<Credentials> {
    let path = if let Some(dir) = host::user_env::var_os("CODEX_HOME") {
        PathBuf::from(dir).join("auth.json")
    } else {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        PathBuf::from(home).join(".codex").join("auth.json")
    };
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    credentials_from_auth(&value)
}

fn credentials_from_auth(auth: &Value) -> Option<Credentials> {
    let tokens = auth.get("tokens")?;
    let access_token = tokens
        .get("access_token")?
        .as_str()
        .map(str::trim)
        .filter(|token| !token.is_empty())?
        .to_owned();
    let account_id = tokens
        .get("account_id")
        .or_else(|| auth.get("account_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    Some(Credentials {
        access_token,
        account_id,
    })
}

/// Turns a `wham/usage` answer into limit windows: the primary and secondary
/// rate-limit windows, labelled from their length.
pub(crate) fn parse_usage(body: &Value) -> Vec<LimitWindow> {
    let mut windows = Vec::new();
    let Some(rate_limit) = body.get("rate_limit") else {
        return windows;
    };
    for key in ["primary_window", "secondary_window"] {
        let Some(window) = rate_limit.get(key).filter(|window| !window.is_null()) else {
            continue;
        };
        let Some(percent) = window
            .get("used_percent")
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 100.0) as f32)
        else {
            continue;
        };
        let seconds = window
            .get("limit_window_seconds")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let resets_at = window
            .get("reset_at")
            .and_then(Value::as_f64)
            .and_then(reset::from_epoch_number)
            .or_else(|| {
                let after = window.get("reset_after_seconds")?.as_f64()?;
                reset::from_epoch_number(now_unix()? + after)
            });
        windows.push(LimitWindow {
            label: window_label(seconds),
            used_percent: percent,
            resets_at,
        });
    }
    windows
}

fn now_unix() -> Option<f64> {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|elapsed| elapsed.as_secs_f64())
}

fn window_label(seconds: f64) -> String {
    let seconds = seconds.round() as i64;
    match seconds {
        0 => "Limit".to_owned(),
        18_000 => "5-hour".to_owned(),
        86_400 => "Daily".to_owned(),
        604_800 => "Weekly".to_owned(),
        2_592_000 => "Monthly".to_owned(),
        secs if secs > 0 && secs % 86_400 == 0 => format!("{} days", secs / 86_400),
        secs if secs > 0 && secs % 3600 == 0 => format!("{} hours", secs / 3600),
        secs if secs >= 60 => format!("{} min", secs / 60),
        _ => "Limit".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;

    use super::{credentials_from_auth, parse_usage, window_label};

    #[test]
    fn reads_tokens_from_codex_auth() {
        let auth = json!({
            "tokens": {
                "access_token": "access",
                "account_id": "account-1",
                "id_token": "unused"
            }
        });
        let credentials = credentials_from_auth(&auth).expect("credentials");
        assert_eq!(credentials.access_token, "access");
        assert_eq!(credentials.account_id.as_deref(), Some("account-1"));
    }

    #[test]
    fn reads_the_usage_windows() {
        let body = json!({
            "plan_type": "pro",
            "rate_limit": {
                "primary_window": {
                    "used_percent": 18,
                    "limit_window_seconds": 18000,
                    "reset_at": 1_797_871_185
                },
                "secondary_window": {
                    "used_percent": 86,
                    "limit_window_seconds": 604800,
                    "reset_at": 1_798_041_600
                }
            }
        });
        let windows = parse_usage(&body);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "5-hour");
        assert_eq!(windows[0].used_percent, 18.0);
        assert_eq!(
            windows[0].resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_797_871_185))
        );
        assert_eq!(windows[1].label, "Weekly");
        assert_eq!(windows[1].used_percent, 86.0);
    }

    #[test]
    fn labels_windows_by_their_length() {
        assert_eq!(window_label(18_000.0), "5-hour");
        assert_eq!(window_label(86_400.0), "Daily");
        assert_eq!(window_label(604_800.0), "Weekly");
        assert_eq!(window_label(2_592_000.0), "Monthly");
        assert_eq!(window_label(0.0), "Limit");
    }
}
