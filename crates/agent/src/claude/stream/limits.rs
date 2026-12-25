//! System notices, retries, rate limits and how a turn ended.

use host::steps::COMPACTION;
use serde_json::Value;

use crate::claude::wire::{num_of, text_of};
use crate::events::{
    AgentError, AgentEvent, ErrorCategory, LimitWarning, NoticeLevel, SessionLiveStatus,
    TokenCounts, TurnOutcome, Usage, classify_error,
};

/// Follows Claude Code as it shortens its session, which it tells in more
/// than one way: a status while it does and how that went, and a boundary
/// where what came before is gone. Older versions only have the boundary.
#[derive(Default)]
pub(super) struct Compaction {
    /// The step that is shown for the one under way.
    under_way: Option<String>,
    /// One ended by its status, and its boundary is yet to come.
    boundary_due: bool,
}

impl Compaction {
    /// Reads a status message.
    fn told(&mut self, message: &Value) -> Vec<AgentEvent> {
        if text_of(message.get("status")) == Some("compacting") {
            // It may say so more than once.
            if self.under_way.is_some() {
                return Vec::new();
            }
            self.boundary_due = false;
            return vec![self.begin(message)];
        }
        let failed = match text_of(message.get("compact_result")) {
            Some("failed") => true,
            Some(_) => false,
            None => return Vec::new(),
        };
        let why = text_of(message.get("compact_error")).unwrap_or_default();
        let Some(id) = self.under_way.take() else {
            return Vec::new();
        };
        self.boundary_due = !failed;
        vec![ended(id, !failed, why)]
    }

    /// Reads a boundary.
    fn over(&mut self, message: &Value) -> Vec<AgentEvent> {
        if std::mem::take(&mut self.boundary_due) {
            return Vec::new();
        }
        let mut events = Vec::new();
        if self.under_way.is_none() {
            events.push(self.begin(message));
        }
        events.extend(self.under_way.take().map(|id| ended(id, true, "")));
        events
    }

    fn begin(&mut self, message: &Value) -> AgentEvent {
        let id = text_of(message.get("uuid")).unwrap_or(COMPACTION);
        self.under_way = Some(id.to_string());
        AgentEvent::ToolStarted {
            id: id.to_string(),
            title: Some(COMPACTION.to_string()),
            summary: String::new(),
        }
    }
}

fn ended(id: String, ok: bool, why: &str) -> AgentEvent {
    AgentEvent::ToolCompleted {
        id,
        ok,
        summary: why.to_string(),
    }
}

pub(super) fn map_system(message: &Value, compaction: &mut Compaction) -> Vec<AgentEvent> {
    match text_of(message.get("subtype")).unwrap_or_default() {
        // Says the mode too: a company's rules can turn down the one the
        // session was started with.
        "init" => std::iter::once(AgentEvent::TurnStarted)
            .chain(mode_reported(message))
            .collect(),
        // Approving a plan, for one, changes the mode without openAE asking.
        "status" => mode_reported(message)
            .into_iter()
            .chain(compaction.told(message))
            .collect(),
        "api_retry" => vec![retry_event(message)],
        "session_state_changed" => match text_of(message.get("state")) {
            Some("running") => vec![AgentEvent::StatusChanged(SessionLiveStatus::Running)],
            Some("idle") => vec![AgentEvent::StatusChanged(SessionLiveStatus::Idle)],
            _ => Vec::new(),
        },
        "compact_boundary" => compaction.over(message),
        "informational" => text_of(message.get("content"))
            .filter(|content| !content.is_empty())
            .map(|content| {
                vec![AgentEvent::Notice {
                    text: content.to_string(),
                    level: NoticeLevel::Info,
                }]
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn mode_reported(message: &Value) -> Option<AgentEvent> {
    text_of(message.get("permissionMode")).map(|mode| AgentEvent::ModeChanged {
        // The CLI's newer name for the same mode.
        mode: if mode == "manual" { "default" } else { mode }.to_string(),
    })
}

/// Maps one `system/api_retry` message: the attempt, the error category,
/// the HTTP status and - while a usage limit is the cause - the limit's
/// window and reset time (all documented fields).
pub(super) fn retry_event(message: &Value) -> AgentEvent {
    let attempt = num_of(message.get("attempt")).max(1);
    let max_retries = num_of(message.get("max_retries"));
    let error = text_of(message.get("error")).unwrap_or("unknown");
    let status = message
        .get("error_status")
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok());
    // Claude Code has no name for it, and no server answered.
    let unreached = error == "unknown" && status.is_none();
    let mut text = if unreached {
        "Claude's servers can't be reached".to_owned()
    } else {
        error_category_text(error)
    };
    if max_retries > 0 {
        text.push_str(&format!(" (attempt {attempt} of {max_retries})"));
    }
    if let Some(status) = status {
        text.push_str(&format!(" · HTTP {status}"));
    }
    if message.get("no_response").is_some() {
        text.push_str(" · no response from the API");
    }
    let usage_limit = message.get("usage_limit");
    let limit = usage_limit.and_then(|limit| text_of(limit.get("rate_limit_type")));
    if let Some(limit) = limit {
        text.push_str(&format!(" · {} limit", limit_name(limit)));
    }
    let resets_at = usage_limit
        .and_then(|limit| limit.get("resets_at"))
        .and_then(Value::as_f64);
    if let Some(reset) = resets_at {
        text.push_str(&format!(" · resets in {}", until_text(reset)));
    }
    let category = if unreached {
        ErrorCategory::Connection
    } else {
        claude_error_category(error, status, &text)
    };
    AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
        attempt,
        message: text,
        reason: Some(match limit {
            Some(limit) => format!("{error}:{limit}"),
            None => error.to_string(),
        }),
        link: None,
        resets_at,
        category,
    })
}

/// Maps a Claude error label and HTTP status onto the friendly category.
fn claude_error_category(error: &str, status: Option<u16>, text: &str) -> ErrorCategory {
    match error {
        "authentication_failed"
        | "oauth_org_not_allowed"
        | "account_on_hold"
        | "cloud_credential_error" => ErrorCategory::Authentication,
        "billing_error" => ErrorCategory::Billing,
        "rate_limit" => ErrorCategory::RateLimit,
        "overloaded" | "server_error" => ErrorCategory::ProviderUnavailable,
        "invalid_request" => ErrorCategory::InvalidRequest,
        "model_not_found" => ErrorCategory::ModelUnavailable,
        "max_output_tokens" => ErrorCategory::RunLimit,
        _ => classify_error(text, status),
    }
}

/// What people call the limit Claude Code names `kind`, before the word
/// "limit".
fn limit_name(kind: &str) -> String {
    match kind {
        "five_hour" => "5-hour".to_string(),
        "seven_day" => "weekly".to_string(),
        "overage" => "extra usage".to_string(),
        _ => match kind.strip_prefix("seven_day_") {
            // The week's limit for one model.
            Some(model) => {
                let mut letters = model.chars();
                let first = letters.next().map(|first| first.to_ascii_uppercase());
                let model: String = first.into_iter().chain(letters).collect();
                format!("weekly {}", model.replace('_', " "))
            }
            None => kind.replace('_', " "),
        },
    }
}

/// Maps one `rate_limit_event`: a rejected limit is an error, one that is
/// nearly used up a warning; both carry the window, utilization and reset
/// time when the CLI reports them.
pub(super) fn map_rate_limit(message: &Value) -> Vec<AgentEvent> {
    let info = message.get("rate_limit_info").unwrap_or(&Value::Null);
    let status = text_of(info.get("status")).unwrap_or_default();
    if status != "rejected" && status != "allowed_warning" {
        return Vec::new();
    }
    let limit = limit_name(text_of(info.get("rateLimitType")).unwrap_or("usage"));
    let used_percent = info
        .get("utilization")
        .and_then(Value::as_f64)
        .map(|used| if used <= 1.0 { used * 100.0 } else { used })
        .map(|percent| percent.round().clamp(0.0, 100.0) as u8);
    let resets_at = info.get("resetsAt").and_then(Value::as_f64);
    if status == "allowed_warning" {
        return vec![AgentEvent::LimitNear(LimitWarning {
            limit,
            used_percent,
            resets_at: resets_at.map(|at| at as i64),
        })];
    }
    let credits_required = text_of(info.get("errorCode")) == Some("credits_required");
    let mut text = if credits_required {
        "Claude usage credits are required to continue".to_string()
    } else {
        format!("Claude hit its {limit} limit")
    };
    if let Some(percent) = used_percent {
        text.push_str(&format!(" · {percent}% used"));
    }
    if let Some(reset) = resets_at {
        text.push_str(&format!(" · resets in {}", until_text(reset)));
    }
    let category = if credits_required {
        ErrorCategory::UsageLimit
    } else {
        ErrorCategory::RateLimit
    };
    vec![AgentEvent::Error(AgentError::new(category, text))]
}

/// A human reading of the `error` category an `api_retry` carries.
fn error_category_text(error: &str) -> String {
    match error {
        "authentication_failed" => {
            "Claude Code authentication failed - run `claude` and /login".into()
        }
        "oauth_org_not_allowed" => "This organization does not allow the login".into(),
        "account_on_hold" => "The account is on hold".into(),
        "billing_error" => "Billing rejected the request".into(),
        "rate_limit" => "Claude is rate-limited".into(),
        "overloaded" => "Claude's servers are overloaded".into(),
        "invalid_request" => "Claude rejected the request".into(),
        "model_not_found" => "The model was not found".into(),
        "server_error" => "Claude's server returned an error".into(),
        "max_output_tokens" => "The reply reached its output token limit".into(),
        "cloud_credential_error" => "Cloud credentials failed".into(),
        other => format!("Claude Code error ({other})"),
    }
}

/// A duration until a Unix timestamp in seconds: "2m 30s".
fn until_text(unix_secs: f64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    let seconds = (unix_secs - now).max(0.0) as u64;
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        3600..=86_399 => format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60),
        _ => format!("{}d {}h", seconds / 86_400, (seconds % 86_400) / 3600),
    }
}

pub(super) fn usage_from_result(message: &Value) -> Usage {
    let usage = message.get("usage").unwrap_or(&Value::Null);
    let cache_read = num_of(usage.get("cache_read_input_tokens"));
    let cache_write = num_of(usage.get("cache_creation_input_tokens"));
    let input = num_of(usage.get("input_tokens"))
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    let reasoning = num_of(usage.pointer("/output_tokens_details/thinking_tokens"));
    Usage {
        cost_usd: message.get("total_cost_usd").and_then(Value::as_f64),
        tokens: TokenCounts {
            input,
            output: num_of(usage.get("output_tokens")),
            cache_read,
            cache_write,
            reasoning,
        },
        tokens_of_turn: true,
    }
}

pub(super) fn outcome_from_result(message: &Value) -> TurnOutcome {
    let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
    let subtype = text_of(message.get("subtype")).unwrap_or_default();
    if !is_error && subtype == "success" {
        return TurnOutcome::Completed;
    }
    let errors = message
        .get("errors")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |errors| {
            errors
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
                .collect()
        });
    let error = if !errors.is_empty() {
        errors.join("; ")
    } else if let Some(result) = text_of(message.get("result"))
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        result.to_string()
    } else if let Some(text) = result_subtype_text(subtype) {
        text.to_string()
    } else if !subtype.is_empty() && subtype != "success" {
        subtype.to_string()
    } else {
        "Claude Code returned an error result".to_string()
    };
    let status = message.get("api_error_status").and_then(Value::as_i64);
    let error = match status {
        Some(status) => format!("{error} · HTTP {status}"),
        None => error,
    };
    let category = match subtype {
        "error_max_turns" | "error_max_budget_usd" | "error_max_structured_output_retries" => {
            ErrorCategory::RunLimit
        }
        _ => classify_error(&error, status.and_then(|status| u16::try_from(status).ok())),
    };
    TurnOutcome::Failed {
        error: AgentError::new(category, error),
    }
}

/// A human reading of the documented `result` error subtypes.
fn result_subtype_text(subtype: &str) -> Option<&'static str> {
    match subtype {
        "error_max_turns" => Some("Reached the maximum number of turns"),
        "error_during_execution" => Some("The run failed while executing"),
        "error_max_budget_usd" => Some("The run reached its budget limit"),
        "error_max_structured_output_retries" => Some("Structured output failed too many times"),
        _ => None,
    }
}
