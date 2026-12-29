//! Parses Antigravity's model, session-list and effort payloads.

use serde_json::Value;

use crate::events::{AgentKindRef, ModeAccess, ModelEfforts, ModelRef, SessionRef, SessionSummary};

pub(super) const PROVIDER_ID: &str = "google";

/// Effort suffixes Antigravity appends to its model ids in `agy models` and
/// `models.availableModels`, in the order openAE offers them.
const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// Reads a model's advertised reasoning-effort levels from ACP config
/// options. Antigravity advertises them as the `thought_level` select.
pub(super) fn parse_effort_option(options: &[Value], model_id: &str) -> Option<ModelEfforts> {
    let option = options.iter().find(|option| {
        option.get("id").and_then(Value::as_str) == Some("thought_level")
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
        provider_id: PROVIDER_ID.to_string(),
        model_id: model_id.to_string(),
        levels,
        default: current,
    })
}

/// The base model id carried by the ACP `model` config option, when present.
pub(super) fn parse_model_option(options: &[Value]) -> Option<String> {
    let option = options.iter().find(|option| {
        option.get("id").and_then(Value::as_str) == Some("model")
            || option
                .get("category")
                .and_then(Value::as_str)
                .is_some_and(|category| category == "model")
    })?;
    option
        .get("currentValue")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| base_model_id(value).to_string())
}

/// openAE's explicit full-access choice for Antigravity. It is not an ACP
/// mode; while selected, openAE auto-selects the allow option on Antigravity's
/// tool permission requests (never on questions). Antigravity's own deny
/// rules and admin policies still apply.
pub(super) fn full_mode() -> AgentKindRef {
    AgentKindRef {
        id: "full".to_string(),
        name: "Full access".to_string(),
        description: "Runs tools without asking you. Antigravity's deny rules and admin policies \
            still apply. Use with care."
            .to_string(),
        access: Some(ModeAccess::Full),
    }
}

fn known_access(id: &str) -> Option<ModeAccess> {
    match id {
        "default" => Some(ModeAccess::Ask),
        "accept-edits" => Some(ModeAccess::Edits),
        "auto" => Some(ModeAccess::Auto),
        "plan" => Some(ModeAccess::ReadOnly),
        "full" => Some(ModeAccess::Full),
        _ => None,
    }
}

/// The modes Antigravity's ACP server is known to expose, used as a fallback
/// until ACP reports the official list. `default` is first so openAE's default
/// is the provider's normal default, never Full access.
pub(super) fn antigravity_modes() -> Vec<AgentKindRef> {
    let mut modes = vec![
        AgentKindRef {
            id: "default".to_string(),
            name: "Default".to_string(),
            description: "Asks before edits and commands, per your permission settings."
                .to_string(),
            access: Some(ModeAccess::Ask),
        },
        AgentKindRef {
            id: "accept-edits".to_string(),
            name: "Accept edits".to_string(),
            description: "Approves file edits in the workspace without asking.".to_string(),
            access: Some(ModeAccess::Edits),
        },
        AgentKindRef {
            id: "auto".to_string(),
            name: "Auto".to_string(),
            description: "Approves edits and safe commands; asks before irreversible actions."
                .to_string(),
            access: Some(ModeAccess::Auto),
        },
        AgentKindRef {
            id: "plan".to_string(),
            name: "Plan".to_string(),
            description: "Plans carefully before executing a task.".to_string(),
            access: Some(ModeAccess::ReadOnly),
        },
    ];
    modes.push(full_mode());
    modes
}

/// Reads the official `modes` object from an ACP `session/new` or
/// `session/load` response: `availableModes` plus `currentModeId`. Returns the
/// modes (with openAE's Full access appended) and the reported default mode.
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
        if id == "full" || parsed.iter().any(|mode: &AgentKindRef| mode.id == id) {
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
    parsed.push(full_mode());
    let current = modes
        .get("currentModeId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != "full")
        .unwrap_or("default")
        .to_string();
    Some((parsed, current))
}

/// Splits `gemini-helium-high` into `gemini-helium` and `high`.
pub(super) fn split_effort(id: &str) -> (&str, Option<&'static str>) {
    for level in EFFORT_LEVELS {
        let suffix = format!("-{level}");
        if let Some(base) = id.strip_suffix(&suffix)
            && !base.is_empty()
        {
            return (base, Some(level));
        }
    }
    (id, None)
}

/// Strips an effort suffix from a flat model id, when it has one.
pub(super) fn base_model_id(id: &str) -> &str {
    split_effort(id).0
}

/// Parses `agy models` output into base models with their effort levels:
/// `gemini-helium-high\tGemini Helium (High)`.
pub(super) fn parse_models(text: &str) -> (Vec<ModelRef>, Vec<ModelEfforts>, Option<String>) {
    let mut models: Vec<ModelRef> = Vec::new();
    let mut levels: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("Fetching")
            || line.to_ascii_lowercase().starts_with("no model")
        {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(flat_id) = parts.next().map(str::trim).filter(|id| !id.is_empty()) else {
            continue;
        };
        let display = parts.next().map(str::trim).unwrap_or(flat_id);
        let (base, effort) = split_effort(flat_id);
        if !models.iter().any(|model| model.model_id == base) {
            let name = display
                .split(" (")
                .next()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| pretty_model(base));
            models.push(ModelRef {
                provider_id: PROVIDER_ID.to_string(),
                model_id: base.to_string(),
                name,
            });
            levels.push((base.to_string(), Vec::new()));
        }
        if let Some(level) = effort
            && let Some((_, known)) = levels.iter_mut().find(|(id, _)| id == base)
            && !known.iter().any(|existing| existing == level)
        {
            known.push(level.to_string());
        }
    }
    let efforts = levels
        .into_iter()
        .filter_map(|(model_id, mut found)| {
            found.sort_by_key(|level| {
                EFFORT_LEVELS
                    .iter()
                    .position(|known| known == level)
                    .unwrap_or(usize::MAX)
            });
            (!found.is_empty()).then(|| ModelEfforts {
                provider_id: PROVIDER_ID.to_string(),
                model_id,
                levels: found,
                default: None,
            })
        })
        .collect();
    let default = models.first().map(|model| model.model_id.clone());
    (models, efforts, default)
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
            let title = named_title.unwrap_or("Antigravity session").to_string();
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
                    provider_id: PROVIDER_ID.to_string(),
                    model_id: base_model_id(id).to_string(),
                    name: pretty_model(base_model_id(id)),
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
    let time = time.split(['.', '+']).next()?;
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
