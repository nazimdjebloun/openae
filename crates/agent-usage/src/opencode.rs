//! OpenCode usage: the running local OpenCode service's usage-limits route
//! (the OpenCode Go allowance of the signed-in Console workspace), falling
//! back to an OpenCode Go API key against the Go usage endpoint.

use std::path::PathBuf;
use std::time::SystemTime;

use serde_json::Value;

use crate::reset;
use crate::{LimitWindow, UsageError, http};

const GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const LOCAL_LIMITS_PATH: &str = "/api/experimental/usage/limits";

pub(crate) fn read() -> Result<Vec<LimitWindow>, UsageError> {
    // 1. The local service knows the Console workspace the user is signed
    //    in to, and reports its Go allowance.
    if let Some(base) = local_service_url() {
        let password = opencode_output(&["service", "get", "password"])
            .ok()
            .map(|output| output.trim().to_owned())
            .filter(|password| !password.is_empty());
        let authorization = password.map(|password| basic_authorization(&password));
        let mut headers = vec![("Accept", "application/json")];
        if let Some(auth) = authorization.as_deref() {
            headers.push(("Authorization", auth));
        }
        let url = format!("{base}{LOCAL_LIMITS_PATH}");
        // Without a folder the service reads all of the user's home.
        let folder = host::no_project::folder();
        let folder = folder.to_string_lossy();
        let query = [("location[directory]", folder.as_ref())];
        if let Ok(answer) = http::ask(&url, &query, &headers)
            && answer.status == 200
            && let Ok(body) = http::json(&answer)
        {
            let windows = parse_service(&body);
            if !windows.is_empty() {
                return Ok(windows);
            }
        }
    }

    // 2. An OpenCode Go API key works without a running service.
    if let Some(token) = go_api_key() {
        let authorization = format!("Bearer {token}");
        let answer = http::get(
            GO_USAGE_URL,
            &[
                ("Authorization", authorization.as_str()),
                ("Accept", "application/json"),
                ("User-Agent", "openAE"),
            ],
        )?;
        return match answer.status {
            200 => {
                let body = http::json(&answer)?;
                let windows = parse_go_usage(&body);
                if windows.is_empty() {
                    Err(UsageError::Unavailable(
                        "OpenCode Go reported no usage limits for this account.".into(),
                    ))
                } else {
                    Ok(windows)
                }
            }
            401 | 403 => Err(UsageError::NotSignedIn(
                "OpenCode Go isn't signed in on this device. Run `opencode auth login` first."
                    .into(),
            )),
            429 => Err(UsageError::RateLimited(
                "OpenCode usage is rate limited. Try again in a few minutes.".into(),
            )),
            status => Err(UsageError::Unavailable(format!(
                "OpenCode usage is unavailable right now (HTTP {status})."
            ))),
        };
    }

    Err(UsageError::NotSignedIn(
        "OpenCode usage isn't signed in on this device. Sign in to OpenCode Go or the OpenCode console."
            .into(),
    ))
}

/// The local OpenCode service URL when it is already running. This never
/// starts the service: reading usage shouldn't launch a background server.
fn local_service_url() -> Option<String> {
    let output = opencode_output(&["service", "status"]).ok()?;
    output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("http://") || line.starts_with("https://"))
        .map(|line| line.trim_end_matches('/').to_owned())
}

fn basic_authorization(password: &str) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"));
    format!("Basic {encoded}")
}

fn opencode_output(args: &[&str]) -> Result<String, ()> {
    let output = host::process::command("opencode")
        .args(args)
        .output()
        .map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Turns the local service's answer into limit windows. The route answers
/// `{ location, data: { workspace, go: { rolling, weekly, monthly } } }` (or
/// `data: null` when no Console workspace is signed in here).
pub(crate) fn parse_service(body: &Value) -> Vec<LimitWindow> {
    let payload = body
        .get("data")
        .filter(|data| !data.is_null())
        .unwrap_or(body);
    let Some(go) = payload.get("go").filter(|go| !go.is_null()) else {
        return Vec::new();
    };
    meters(go)
}

/// Turns the Go usage endpoint's answer into limit windows. The route answers
/// `{ usage: { rolling, weekly, monthly } }`.
pub(crate) fn parse_go_usage(body: &Value) -> Vec<LimitWindow> {
    let Some(usage) = body.get("usage") else {
        return Vec::new();
    };
    meters(usage)
}

fn meters(root: &Value) -> Vec<LimitWindow> {
    let mut windows = Vec::new();
    for (key, label) in [
        ("rolling", "5-hour"),
        ("weekly", "Weekly"),
        ("monthly", "Monthly"),
    ] {
        let Some(meter) = root.get(key).filter(|meter| !meter.is_null()) else {
            continue;
        };
        let Some(percent) = meter
            .get("percent")
            .or_else(|| meter.get("used_percent"))
            .and_then(Value::as_f64)
            .map(|value| value.clamp(0.0, 100.0) as f32)
        else {
            continue;
        };
        let resets_at = meter
            .get("resetsAt")
            .or_else(|| meter.get("resets_at"))
            .and_then(reset_of);
        windows.push(LimitWindow {
            label: label.to_owned(),
            used_percent: percent,
            resets_at,
        });
    }
    windows
}

fn reset_of(value: &Value) -> Option<SystemTime> {
    match value {
        Value::Number(number) => number.as_f64().and_then(reset::from_epoch_number),
        Value::String(text) => reset::parse_iso8601(text),
        _ => None,
    }
}

/// An OpenCode Go API key: `OPENCODE_API_KEY` (or `ZEN_API_KEY`), else the
/// key saved in OpenCode's `auth.json`.
fn go_api_key() -> Option<String> {
    for name in ["OPENCODE_API_KEY", "ZEN_API_KEY"] {
        if let Some(key) = host::user_env::var_os(name)
            .and_then(|key| key.into_string().ok())
            .map(|key| key.trim().to_owned())
            .filter(|key| !key.is_empty())
        {
            return Some(key);
        }
    }
    for path in auth_paths() {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(key) = key_from_auth(&value) {
            return Some(key);
        }
    }
    None
}

fn auth_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = host::user_env::var_os("OPENCODE_AUTH_JSON") {
        paths.push(PathBuf::from(path));
    }
    if let Some(data) = host::user_env::var_os("XDG_DATA_HOME") {
        paths.push(PathBuf::from(data).join("opencode").join("auth.json"));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        paths.push(
            home.join(".local")
                .join("share")
                .join("opencode")
                .join("auth.json"),
        );
        paths.push(home.join(".config").join("opencode").join("auth.json"));
    }
    paths
}

fn key_from_auth(auth: &Value) -> Option<String> {
    let entries = auth.as_object()?;
    let mut ordered: Vec<(&String, &Value)> = entries.iter().collect();
    ordered.sort_by_key(|(name, _)| {
        let name = name.to_ascii_lowercase();
        if name == "opencode-go" {
            0
        } else if name.contains("opencode-go") || name.contains("zen") {
            1
        } else if name == "opencode" {
            2
        } else {
            3
        }
    });
    for (name, entry) in ordered {
        let name = name.to_ascii_lowercase();
        if !(name == "opencode-go"
            || name == "opencode"
            || name.contains("opencode-go")
            || name.contains("zen"))
        {
            continue;
        }
        let key = entry
            .get("key")
            .or_else(|| entry.get("access"))
            .and_then(Value::as_str)
            .or_else(|| entry.as_str())
            .map(str::trim)
            .filter(|key| !key.is_empty());
        if let Some(key) = key {
            return Some(key.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;

    use super::{key_from_auth, parse_go_usage, parse_service};

    #[test]
    fn reads_the_local_service_go_allowance() {
        let body = json!({
            "location": { "directory": "/work" },
            "data": {
                "workspace": { "id": "org_1", "name": "me" },
                "go": {
                    "rolling": { "percent": 4, "limited": false, "resetsAt": 1_797_878_368_000i64 },
                    "weekly": { "percent": 7, "limited": false, "resetsAt": 1_798_416_000_000i64 },
                    "monthly": { "percent": 52, "limited": false, "resetsAt": 1_800_437_145_000i64 }
                },
                "budgets": []
            }
        });
        let windows = parse_service(&body);
        let labels: Vec<&str> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly", "Monthly"]);
        assert_eq!(windows[0].used_percent, 4.0);
        assert_eq!(windows[2].used_percent, 52.0);
        assert_eq!(
            windows[0].resets_at,
            Some(UNIX_EPOCH + Duration::from_secs(1_797_878_368))
        );
    }

    #[test]
    fn a_null_service_data_means_nothing_to_show() {
        assert!(parse_service(&json!({ "data": null })).is_empty());
        assert!(parse_service(&json!({ "data": { "workspace": {}, "go": null } })).is_empty());
    }

    #[test]
    fn reads_the_go_usage_endpoint() {
        let body = json!({
            "usage": {
                "rolling": { "status": "ok", "percent": 12.5, "resetsAt": "2026-08-19T01:00:00.000Z" },
                "weekly": { "status": "ok", "percent": 30, "resetsAt": "2026-08-24T00:00:00.000Z" },
                "monthly": { "status": "ok", "percent": 45, "resetsAt": "2026-09-18T00:00:00.000Z" }
            }
        });
        let windows = parse_go_usage(&body);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].used_percent, 12.5);
        assert!(windows[0].resets_at.is_some());
    }

    #[test]
    fn finds_the_go_key_in_auth_json() {
        let auth = json!({
            "anthropic": { "type": "api", "key": "other" },
            "opencode-go": { "type": "api", "key": "oc_sk_go" }
        });
        assert_eq!(key_from_auth(&auth).as_deref(), Some("oc_sk_go"));
        assert_eq!(key_from_auth(&json!({})), None);
    }
}
