//! Parses Grok's model, session-list and effort payloads.

use serde_json::Value;

use crate::events::{AgentKindRef, ModeAccess, ModelEfforts, ModelRef, SessionRef, SessionSummary};

/// Reads a model's advertised reasoning-effort levels from ACP config
/// options. A model that does not advertise one has no entry.
pub(super) fn parse_effort_option(options: &[Value], model_id: &str) -> Option<ModelEfforts> {
    let option = options.iter().find(|option| {
        option.get("id").and_then(Value::as_str) == Some("reasoning_effort")
            || option
                .get("category")
                .and_then(Value::as_str)
                .is_some_and(|category| matches!(category, "thought_level" | "thoughtLevel"))
    })?;
    let levels: Vec<String> = option
        .get("options")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|item| {
            item.get("value")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .collect();
    if levels.is_empty() {
        return None;
    }
    let current = option
        .get("currentValue")
        .and_then(Value::as_str)
        .filter(|value| levels.iter().any(|level| level == value))
        .map(str::to_owned);
    Some(ModelEfforts {
        provider_id: "xai".to_string(),
        model_id: model_id.to_string(),
        levels,
        default: current,
    })
}

/// The modes Grok's ACP server is documented to expose, used as a fallback
/// until ACP reports the official list.
pub(super) fn grok_modes() -> Vec<AgentKindRef> {
    vec![
        AgentKindRef {
            id: "default".to_string(),
            name: "Agent".to_string(),
            description: "Works on the task; the permission mode decides when it asks.".to_string(),
            access: None,
        },
        AgentKindRef {
            id: "plan".to_string(),
            name: "Plan".to_string(),
            description: "Reads and plans; only Markdown may change until you approve.".to_string(),
            access: Some(ModeAccess::ReadOnly),
        },
        AgentKindRef {
            id: "ask".to_string(),
            name: "Ask".to_string(),
            description: "Answers questions without editing files or running commands.".to_string(),
            access: Some(ModeAccess::ReadOnly),
        },
    ]
}

fn known_access(id: &str) -> Option<ModeAccess> {
    match id {
        "plan" | "ask" => Some(ModeAccess::ReadOnly),
        _ => None,
    }
}

/// Reads the official `modes` object from an ACP `session/new` or
/// `session/load` response: `availableModes` plus `currentModeId`. Returns the
/// modes and the reported default mode.
pub(super) fn parse_modes(modes: &Value) -> Option<(Vec<AgentKindRef>, String)> {
    let reported = modes.get("availableModes").and_then(Value::as_array)?;
    let mut parsed = Vec::new();
    for item in reported {
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if parsed.iter().any(|mode: &AgentKindRef| mode.id == id) {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let mut chars = id.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_else(|| id.to_string())
            });
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        parsed.push(AgentKindRef {
            id: id.to_string(),
            name,
            description,
            access: known_access(id),
        });
    }
    if parsed.is_empty() {
        return None;
    }
    let current = modes
        .get("currentModeId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or("default")
        .to_string();
    Some((parsed, current))
}

/// The permission modes Grok's ACP extension documents. This axis is not
/// standard ACP; `_meta.yoloMode` / `_meta.autoMode` and
/// `x.ai/yolo_mode_changed` only carry these three states.
pub(super) fn grok_permissions() -> Vec<AgentKindRef> {
    vec![
        AgentKindRef {
            id: "ask".to_string(),
            name: "Ask".to_string(),
            description: "Asks before tools that need your approval.".to_string(),
            access: Some(ModeAccess::Ask),
        },
        AgentKindRef {
            id: "auto".to_string(),
            name: "Auto".to_string(),
            description: "Approves safe tools itself and asks for the rest.".to_string(),
            access: Some(ModeAccess::Auto),
        },
        AgentKindRef {
            id: "always-approve".to_string(),
            name: "Always approve".to_string(),
            description: "Runs tools without asking; deny rules and hooks still apply.".to_string(),
            access: Some(ModeAccess::Full),
        },
    ]
}

pub(super) fn parse_models(text: &str) -> (Vec<ModelRef>, Option<String>) {
    let mut models = Vec::new();
    let mut default = None;
    for line in text.lines() {
        let line = line.trim();
        let item = line.strip_prefix("* ").or_else(|| line.strip_prefix("- "));
        if let Some(item) = item {
            let mut words = item.split_whitespace();
            let Some(id) = words.next() else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            if !models.iter().any(|model: &ModelRef| model.model_id == id) {
                models.push(ModelRef {
                    provider_id: "xai".to_string(),
                    model_id: id.to_string(),
                    name: pretty_model(id),
                });
            }
            if item.contains("(default)") {
                default = Some(id.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("Default model:") {
            let id = rest.trim().split_whitespace().next().unwrap_or("").trim();
            if !id.is_empty() {
                default = Some(id.to_string());
            }
        }
    }
    (models, default)
}

pub(super) fn pretty_model(id: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in id.chars() {
        if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
        if matches!(ch, '-' | '_' | '/' | ' ') {
            upper = true;
            if ch == '-' || ch == '_' {
                out.pop();
                out.push(' ');
            }
        }
    }
    out
}

pub(super) fn parse_session_list(response: &Value) -> Vec<SessionSummary> {
    let Some(sessions) = response.get("sessions").and_then(Value::as_array) else {
        return Vec::new();
    };
    sessions
        .iter()
        .filter_map(|item| {
            let id = item
                .get("sessionId")
                .or_else(|| item.get("session_id"))
                .and_then(Value::as_str)?
                .to_string();
            let named_title = item
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty());
            let named = named_title.is_some();
            let title = named_title.unwrap_or("Grok session").to_string();
            let updated_unix = item
                .get("updatedAt")
                .or_else(|| item.get("updated_at"))
                .and_then(|value| {
                    value
                        .as_f64()
                        .or_else(|| value.as_str().and_then(parse_time))
                });
            let updated_unix = updated_unix.map(|value| {
                if value > 100_000_000_000.0 {
                    value / 1000.0
                } else {
                    value
                }
            });
            let model = item
                .get("model")
                .or_else(|| item.get("modelId"))
                .and_then(Value::as_str)
                .map(|id| ModelRef {
                    provider_id: "xai".to_string(),
                    model_id: id.to_string(),
                    name: pretty_model(id),
                });
            Some(SessionSummary {
                session: SessionRef {
                    provider_session_id: id,
                },
                title,
                named,
                agent: item
                    .get("mode")
                    .or_else(|| item.get("modeId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                model,
                cost_usd: None,
                tokens: Default::default(),
                updated_unix,
            })
        })
        .collect()
}

pub(super) fn parse_time(text: &str) -> Option<f64> {
    if let Ok(number) = text.parse::<f64>() {
        return Some(number);
    }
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
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hour * 3600 + minute * 60) as f64 + second)
}
