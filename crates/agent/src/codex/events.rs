//! Maps Codex's notifications and server requests onto the universal
//! agent events.

use std::collections::BTreeMap;

use host::steps::{COMPACTION, kept};
use serde_json::{Map, Value, json};

use super::wire::{compact_json, num_of, text_of, truncate};
use crate::activity::{
    ActivityConfidence, ActivityInfo, ActivityKind, ActivityStatus, infer_dev_server,
};
use crate::edits;
use crate::events::{
    AgentError, AgentEvent, ErrorCategory, FormValue, NoticeLevel, PermissionRequest, Question,
    QuestionField, SessionLiveStatus, SessionRef, SessionUpdate, TokenCounts, TurnOutcome, Usage,
    classify_error,
};

/// Maps one server notification onto the universal event model.
pub fn map_notification(notification: &Value) -> Option<SessionUpdate> {
    let method = text_of(notification.get("method"))?;
    let params = notification.get("params").unwrap_or(&Value::Null);
    let thread_id = text_of(params.get("threadId"))?;
    let event = notification_event(method, params)?;
    Some(SessionUpdate {
        session: SessionRef {
            provider_session_id: thread_id.to_string(),
        },
        event,
    })
}

/// Maps one server-initiated approval or question request.
pub fn map_server_request(message: &Value) -> Option<SessionUpdate> {
    let method = text_of(message.get("method"))?;
    let request_id = message.get("id")?;
    let key = request_id_key(request_id);
    let params = message.get("params").unwrap_or(&Value::Null);
    let thread_id = text_of(params.get("threadId"))?;
    let event = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            AgentEvent::PermissionAsked(permission_request_of(method, &key, params, &[])?)
        }
        "item/tool/requestUserInput" | "tool/requestUserInput" => {
            AgentEvent::QuestionAsked(question_of(&key, params)?)
        }
        _ => return None,
    };
    Some(SessionUpdate {
        session: SessionRef {
            provider_session_id: thread_id.to_string(),
        },
        event,
    })
}

/// The universal event for one notification method, if openAE uses it.
pub(super) fn notification_event(method: &str, params: &Value) -> Option<AgentEvent> {
    match method {
        "turn/started" => Some(AgentEvent::TurnStarted),
        "turn/completed" => params
            .get("turn")
            .map(|turn| AgentEvent::TurnCompleted(turn_outcome(turn))),
        "item/started" => params.get("item").and_then(item_started_event),
        "item/completed" => params.get("item").and_then(item_completed_event),
        "item/agentMessage/delta" | "item/plan/delta" => {
            text_of(params.get("delta")).map(|delta| AgentEvent::TextDelta {
                delta: delta.to_string(),
            })
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            text_of(params.get("delta")).map(|delta| AgentEvent::ThinkingDelta {
                delta: delta.to_string(),
            })
        }
        "item/commandExecution/outputDelta" => {
            let id = text_of(params.get("itemId"))?.to_string();
            let summary = kept(text_of(params.get("delta"))?.trim());
            (!summary.is_empty()).then_some(AgentEvent::ToolProgress { id, summary })
        }
        "item/mcpToolCall/progress" => {
            let id = text_of(params.get("itemId"))?.to_string();
            let summary = truncate(text_of(params.get("message"))?.trim(), 160);
            Some(AgentEvent::ToolProgress { id, summary })
        }
        "thread/tokenUsage/updated" => params
            .get("tokenUsage")
            .map(|usage| AgentEvent::UsageUpdated(usage_of_token_usage(usage))),
        "thread/status/changed" => params
            .get("status")
            .map(|status| AgentEvent::StatusChanged(thread_status_live(status))),
        "error" => Some(error_event(params, 1)),
        "warning" => text_of(params.get("message")).map(|message| AgentEvent::Notice {
            text: message.to_string(),
            level: NoticeLevel::Warning,
        }),
        "deprecationNotice" | "configWarning" => {
            let text = text_of(params.get("summary"))
                .or_else(|| text_of(params.get("message")))
                .or_else(|| text_of(params.get("details")));
            text.map(|text| AgentEvent::Notice {
                text: text.to_string(),
                level: NoticeLevel::Warning,
            })
        }
        _ => None,
    }
}

/// Maps `item/started` for one item.
fn item_started_event(item: &Value) -> Option<AgentEvent> {
    match text_of(item.get("type"))? {
        "userMessage" => None,
        "agentMessage" | "plan" => Some(AgentEvent::TextStarted),
        "reasoning" => Some(AgentEvent::ThinkingStarted),
        "contextCompaction" => Some(AgentEvent::ToolStarted {
            id: text_of(item.get("id"))?.to_string(),
            title: Some(COMPACTION.to_string()),
            summary: String::new(),
        }),
        "enteredReviewMode" => Some(AgentEvent::Notice {
            text: "Starting review".to_string(),
            level: NoticeLevel::Info,
        }),
        "exitedReviewMode" => None,
        "subAgentActivity" if subagent_end(item).is_some() => None,
        _ => tool_started_event(item),
    }
}

/// Maps `item/completed` for one item.
fn item_completed_event(item: &Value) -> Option<AgentEvent> {
    match text_of(item.get("type"))? {
        "userMessage" => None,
        "agentMessage" | "plan" => Some(AgentEvent::TextEnded),
        "reasoning" => Some(AgentEvent::ThinkingEnded),
        "contextCompaction" => Some(AgentEvent::ToolCompleted {
            id: text_of(item.get("id"))?.to_string(),
            ok: tool_ok(item),
            summary: String::new(),
        }),
        "enteredReviewMode" | "exitedReviewMode" => None,
        "subAgentActivity" if subagent_end(item).is_some() => None,
        _ => tool_completed_event(item),
    }
}

/// The stable universal id of a Codex subagent (its child thread id).
pub(super) fn subagent_activity_id(thread_id: &str) -> String {
    format!("codex:{thread_id}")
}

/// The stable universal id of a Codex command execution activity.
pub(super) fn command_activity_id(item_id: &str) -> String {
    format!("codex:cmd:{item_id}")
}

/// How the subagent of a `subAgentActivity` item ended, when the item is there
/// to say that. Such an item is no step of the conversation.
pub(super) fn subagent_end(item: &Value) -> Option<ActivityStatus> {
    match text_of(item.get("kind"))? {
        "completed" => Some(ActivityStatus::Completed),
        "interrupted" => Some(ActivityStatus::Cancelled),
        _ => None,
    }
}

/// The name of a subagent, from its path such as `/root/check_links`.
fn subagent_name(item: &Value) -> String {
    let path = text_of(item.get("agentPath")).unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    truncate(name.replace('_', " ").trim(), 80)
}

/// Maps a `subAgentActivity` item onto its subagent, under the step `step`.
pub fn subagent_activity(item: &Value, step: &str) -> Option<ActivityInfo> {
    let id = text_of(item.get("agentThreadId"))?;
    let mut activity = ActivityInfo::new(
        subagent_activity_id(id),
        "codex",
        ActivityKind::Subagent,
        subagent_name(item),
    );
    activity.native_id = Some(id.to_string());
    activity.parent_id = Some(step.to_string());
    if let Some(model) = text_of(item.get("model")).filter(|model| !model.is_empty()) {
        activity.model = Some(model.to_string());
        activity.model_reported = true;
    }
    let at = |key: &str| item.get(key).and_then(Value::as_i64);
    match subagent_end(item) {
        Some(end) => {
            activity.status = end;
            activity.completed_at_ms = at("completedAtMs").or_else(|| at("startedAtMs"));
        }
        None => {
            activity.status = ActivityStatus::Running;
            activity.started_at_ms = at("startedAtMs");
        }
    }
    Some(activity)
}

/// How a subagent's turn ended, as the subagent's own end.
pub(super) fn subagent_outcome(turn: &Value) -> (ActivityStatus, Option<String>) {
    match turn_outcome(turn) {
        TurnOutcome::Completed => (ActivityStatus::Completed, None),
        TurnOutcome::Interrupted => (ActivityStatus::Cancelled, None),
        TurnOutcome::Failed { error } => (ActivityStatus::Failed, Some(error.detail)),
    }
}

/// Maps a `collabAgentToolCall` item onto one subagent activity per
/// receiver thread, using the per-agent state Codex reports.
pub fn collab_activities(item: &Value) -> Vec<ActivityInfo> {
    let receivers = item
        .get("receiverThreadIds")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |ids| {
            ids.iter()
                .filter_map(|id| text_of(Some(id)).map(str::to_string))
                .collect::<Vec<_>>()
        });
    let prompt = text_of(item.get("prompt")).map(str::to_string);
    let model = text_of(item.get("model")).map(str::to_string);
    let item_status = text_of(item.get("status")).unwrap_or_default();
    let states = item.get("agentsStates").and_then(Value::as_object);
    receivers
        .into_iter()
        .map(|receiver| {
            let state_status = states
                .and_then(|states| states.get(&receiver))
                .and_then(|state| text_of(state.get("status")))
                .unwrap_or(item_status);
            let mut activity = ActivityInfo::new(
                subagent_activity_id(&receiver),
                "codex",
                ActivityKind::Subagent,
                prompt
                    .as_deref()
                    .and_then(|prompt| prompt.lines().next())
                    .map(|line| truncate(line.trim(), 80))
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(|| "Subagent".to_string()),
            );
            activity.native_id = Some(receiver.clone());
            activity.parent_id = text_of(item.get("senderThreadId")).map(str::to_string);
            activity.description = prompt.as_deref().map(|prompt| truncate(prompt, 400));
            activity.prompt = prompt.clone();
            if let Some(model) = &model {
                activity.model = Some(model.clone());
                activity.model_reported = true;
            }
            activity.status = ActivityStatus::from_provider(state_status, ActivityStatus::Running);
            if let Some(message) = states
                .and_then(|states| states.get(&receiver))
                .and_then(|state| text_of(state.get("message")))
                .filter(|message| !message.is_empty())
                && activity.status == ActivityStatus::Failed
            {
                activity.error = Some(message.to_string());
            }
            activity
        })
        .collect()
}

/// Maps one `commandExecution` item onto a process activity, classified
/// as a dev server (inferred) when its command or output says so.
pub fn command_activity(item: &Value) -> Option<ActivityInfo> {
    let id = text_of(item.get("id"))?;
    let command = text_of(item.get("command")).map(str::to_string);
    let mut activity = ActivityInfo::new(
        command_activity_id(id),
        "codex",
        ActivityKind::Process,
        command
            .as_deref()
            .map(|command| truncate(command, 80))
            .unwrap_or_else(|| "Command".to_string()),
    );
    activity.native_id = Some(id.to_string());
    activity.command = command;
    activity.cwd = text_of(item.get("cwd")).map(str::to_string);
    activity.pid = item.get("processId").and_then(Value::as_i64);
    activity.exit_code = item.get("exitCode").and_then(Value::as_i64);
    if let Some(output) = text_of(item.get("aggregatedOutput")) {
        activity.output = truncate(output, 16 * 1024);
    }
    activity.status = ActivityStatus::from_provider(
        text_of(item.get("status")).unwrap_or_default(),
        ActivityStatus::Running,
    );
    if activity.status == ActivityStatus::Failed
        && let Some(code) = activity.exit_code
        && code != 0
    {
        activity.error = Some(format!("exit code {code}"));
    }
    // The id Codex knows its process by, while there is one.
    if activity.status.is_active()
        && let Some(process) = text_of(item.get("processId"))
    {
        activity.can_stop = true;
        activity.stop_handle = Some(process.to_string());
    }
    infer_dev_server(&mut activity);
    Some(activity)
}

/// Maps a child `thread/started` thread object onto its subagent
/// activity. Only threads with a parent thread are subagents.
pub fn child_thread_activity(thread: &Value) -> Option<ActivityInfo> {
    let id = text_of(thread.get("id"))?;
    let parent = text_of(thread.get("parentThreadId"))?;
    let title = text_of(thread.get("agentNickname"))
        .or_else(|| text_of(thread.get("name")))
        .or_else(|| text_of(thread.get("preview")))
        .map(|text| truncate(text.trim(), 80))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "Subagent".to_string());
    let mut activity = ActivityInfo::new(
        subagent_activity_id(id),
        "codex",
        ActivityKind::Subagent,
        title,
    );
    activity.native_id = Some(id.to_string());
    activity.parent_id = Some(parent.to_string());
    activity.agent_type = text_of(thread.get("agentRole")).map(str::to_string);
    if let Some(model) = text_of(thread.get("model")).filter(|model| !model.is_empty()) {
        activity.model = Some(model.to_string());
        activity.model_reported = true;
    }
    activity.description = text_of(thread.get("preview"))
        .map(|preview| truncate(preview.trim(), 400))
        .filter(|preview| !preview.is_empty());
    activity.confidence = ActivityConfidence::Reported;
    Some(activity)
}

fn tool_started_event(item: &Value) -> Option<AgentEvent> {
    let (id, name, summary) = tool_identity(item)?;
    Some(AgentEvent::ToolStarted {
        id,
        title: Some(name),
        summary,
    })
}

fn tool_completed_event(item: &Value) -> Option<AgentEvent> {
    let (id, _, _) = tool_identity(item)?;
    Some(AgentEvent::ToolCompleted {
        id,
        ok: tool_ok(item),
        summary: tool_result_summary(item),
    })
}

/// A tool item's id, display name and input summary.
pub(super) fn tool_identity(item: &Value) -> Option<(String, String, String)> {
    let id = text_of(item.get("id"))?.to_string();
    let kind = text_of(item.get("type"))?;
    let name = match kind {
        "mcpToolCall" => {
            let server = text_of(item.get("server")).unwrap_or("mcp");
            let tool = text_of(item.get("tool")).unwrap_or("tool");
            format!("{server}.{tool}")
        }
        "dynamicToolCall" | "collabAgentToolCall" => {
            text_of(item.get("tool")).unwrap_or(kind).to_string()
        }
        "functionCallOutput" => text_of(item.get("name")).unwrap_or(kind).to_string(),
        "subAgentActivity" if text_of(item.get("kind")) == Some("started") => "agent".to_string(),
        "subAgentActivity" => "messageAgent".to_string(),
        _ => kind.to_string(),
    };
    Some((id, name, tool_start_summary(item, kind)))
}

fn tool_start_summary(item: &Value, kind: &str) -> String {
    if let Some(asked) = own_asked(item, kind) {
        return asked;
    }
    let raw = match kind {
        "commandExecution" => text_of(item.get("command")).map(str::to_string),
        "fileChange" => {
            let paths = file_change_paths(item);
            (!paths.is_empty()).then(|| paths.join(", "))
        }
        "mcpToolCall" | "dynamicToolCall" => item.get("arguments").map(compact_json),
        "webSearch" => text_of(item.get("query")).map(str::to_string),
        "imageView" => text_of(item.get("path")).map(str::to_string),
        "collabAgentToolCall" => text_of(item.get("prompt")).map(str::to_string),
        "functionCallOutput" => item.get("output").map(compact_json),
        "subAgentActivity" => Some(subagent_name(item)),
        _ => None,
    };
    truncate(raw.as_deref().unwrap_or_default(), summary_len(kind))
}

/// What a call of one of openAE's own tools is about. Codex calls them by
/// their short names.
fn own_asked(item: &Value, kind: &str) -> Option<String> {
    let tool = text_of(item.get("tool")).filter(|_| kind == "dynamicToolCall")?;
    let arguments = item.get("arguments").unwrap_or(&Value::Null);
    crate::asked::asked(&crate::tools::full_name(tool), arguments)
}

/// How much of a summary is kept: a picture's path whole, other text less.
fn summary_len(kind: &str) -> usize {
    match kind {
        "imageView" => crate::images::PATH_LEN,
        "commandExecution" => crate::asked::COMMAND_LEN,
        _ => 160,
    }
}

fn tool_ok(item: &Value) -> bool {
    !matches!(
        text_of(item.get("status")),
        Some("failed" | "declined" | "interrupted")
    )
}

pub(super) fn tool_result_summary(item: &Value) -> String {
    let kind = text_of(item.get("type")).unwrap_or_default();
    // Pictures come as base64 between the text; they are named after it.
    let pictures = match kind {
        "mcpToolCall" => item.pointer("/result/content"),
        "dynamicToolCall" => item.get("contentItems"),
        _ => None,
    }
    .map(crate::images::saved_from)
    .unwrap_or_default();
    let raw = match kind {
        "commandExecution" => {
            if let Some(output) =
                text_of(item.get("aggregatedOutput")).filter(|text| !text.trim().is_empty())
            {
                match item.get("exitCode").and_then(Value::as_i64) {
                    Some(code) if code != 0 => format!("{}\nexit {code}", kept(output)),
                    _ => kept(output),
                }
            } else if let Some(code) = item.get("exitCode").and_then(Value::as_i64) {
                format!("exit {code}")
            } else {
                text_of(item.get("status")).unwrap_or_default().to_string()
            }
        }
        "fileChange" => {
            let paths = file_change_paths(item);
            if let Some(change) = file_changes(item) {
                kept(&change)
            } else if paths.is_empty() {
                text_of(item.get("status")).unwrap_or_default().to_string()
            } else {
                paths.join(", ")
            }
        }
        "mcpToolCall" => {
            if !pictures.is_empty() {
                item.pointer("/result/content")
                    .and_then(Value::as_array)
                    .map(|content| texts_of(content))
                    .unwrap_or_default()
            } else if let Some(result) = item.get("result").filter(|result| !result.is_null()) {
                truncate(&compact_json(result), 160)
            } else if let Some(error) = item.get("error").filter(|error| !error.is_null()) {
                text_of(error.get("message"))
                    .map(str::to_string)
                    .unwrap_or_else(|| compact_json(error))
            } else {
                text_of(item.get("status")).unwrap_or_default().to_string()
            }
        }
        "dynamicToolCall" => {
            if let Some(items) = item.get("contentItems").and_then(Value::as_array) {
                items
                    .iter()
                    .filter_map(|content| {
                        text_of(content.get("text")).or_else(|| {
                            text_of(content.get("imageUrl")).filter(|url| !url.starts_with("data:"))
                        })
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                text_of(item.get("status")).unwrap_or_default().to_string()
            }
        }
        "webSearch" => text_of(item.get("query")).unwrap_or_default().to_string(),
        "imageView" => text_of(item.get("path")).unwrap_or_default().to_string(),
        "functionCallOutput" => item
            .get("output")
            .map(|output| truncate(&compact_json(output), 160))
            .unwrap_or_default(),
        "subAgentActivity" => subagent_name(item),
        _ => text_of(item.get("status"))
            .map(str::to_string)
            .unwrap_or_default(),
    };
    let words = if raw.is_empty() && !pictures.is_empty() {
        tool_start_summary(item, kind)
    } else {
        kept(&raw)
    };
    let result = crate::images::with_marks(&words, &pictures);
    match kind {
        // These say it all.
        "functionCallOutput" | "subAgentActivity" | "collabAgentToolCall" => result,
        _ => crate::images::merge_result(&tool_start_summary(item, kind), result),
    }
}

/// What a `fileChange` item changed, file by file.
fn file_changes(item: &Value) -> Option<String> {
    let changes = item.get("changes")?.as_array()?;
    let files = changes.iter().filter_map(|change| {
        let diff = text_of(change.get("diff"))?;
        let told = match text_of(change.pointer("/kind/type")) {
            // Here the diff is what the file says.
            Some("add") => edits::added(diff),
            Some("delete") => edits::removed(diff),
            _ => edits::of_patch(diff),
        };
        Some((text_of(change.get("path"))?.to_string(), told?))
    });
    edits::of_files(files.collect())
}

/// The text pieces of a tool's content, joined.
fn texts_of(content: &[Value]) -> String {
    content
        .iter()
        .filter_map(|item| text_of(item.get("text")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn file_change_paths(item: &Value) -> Vec<String> {
    item.get("changes")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |changes| {
            changes
                .iter()
                .filter_map(|change| text_of(change.get("path")).map(str::to_string))
                .collect()
        })
}

fn turn_outcome(turn: &Value) -> TurnOutcome {
    match text_of(turn.get("status")).unwrap_or_default() {
        "completed" => TurnOutcome::Completed,
        "interrupted" => TurnOutcome::Interrupted,
        "failed" => {
            let error = turn.get("error");
            let mut message = error
                .and_then(|error| text_of(error.get("message")))
                .filter(|message| !message.is_empty())
                .unwrap_or("the turn failed")
                .to_string();
            let reason = error
                .and_then(|error| error.get("codexErrorInfo"))
                .and_then(codex_error_reason);
            if let Some(reason) = reason.as_deref() {
                message.push_str(&format!(" · {}", codex_error_text(reason)));
            }
            let category = category_from_codex_reason(reason.as_deref(), &message);
            TurnOutcome::Failed {
                error: AgentError::new(category, message),
            }
        }
        status => TurnOutcome::Failed {
            error: AgentError::new(
                ErrorCategory::Unknown,
                format!("the turn ended with status {status}"),
            ),
        },
    }
}

/// Maps one `codexErrorInfo` category (or the fallback error text) onto the
/// friendly error category.
pub(super) fn category_from_codex_reason(reason: Option<&str>, text: &str) -> ErrorCategory {
    match reason {
        Some("contextWindowExceeded") => ErrorCategory::ContextWindow,
        Some("sessionBudgetExceeded") => ErrorCategory::RunLimit,
        Some("usageLimitExceeded") => ErrorCategory::UsageLimit,
        Some(
            "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded"
            | "gatewaySpendLimitExceeded",
        ) => ErrorCategory::Billing,
        Some("rateLimitExceeded") => ErrorCategory::RateLimit,
        Some(
            "flexUnavailable"
            | "serverOverloaded"
            | "policyCapacityUnavailable"
            | "internalServerError",
        ) => ErrorCategory::ProviderUnavailable,
        Some("modelNotFound") => ErrorCategory::ModelUnavailable,
        Some(
            "cyberPolicy"
            | "bioPolicy"
            | "misalignmentPolicyViolation"
            | "tooManyDenials"
            | "sandboxError"
            | "inferenceHookDenied",
        ) => ErrorCategory::PolicyRefusal,
        Some("unauthorized") => ErrorCategory::Authentication,
        Some("badRequest") => ErrorCategory::InvalidRequest,
        Some("httpConnectionFailed") => ErrorCategory::Connection,
        Some("threadRollbackFailed") => ErrorCategory::Unknown,
        _ => classify_error(text, None),
    }
}

pub(super) fn error_event(params: &Value, attempt: u64) -> AgentEvent {
    let error = params.get("error").unwrap_or(&Value::Null);
    let message = text_of(error.get("message"))
        .filter(|message| !message.is_empty())
        .unwrap_or("Codex reported an error");
    let reason = error.get("codexErrorInfo").and_then(codex_error_reason);
    let mut text = message.to_string();
    if let Some(explain) = reason.as_deref().map(codex_error_text)
        && !text.to_lowercase().contains(&explain.to_lowercase())
    {
        text.push_str(&format!(" · {explain}"));
    }
    let category = category_from_codex_reason(reason.as_deref(), &text);
    if params.get("willRetry").and_then(Value::as_bool) == Some(true) {
        AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
            attempt,
            message: text,
            reason,
            link: None,
            resets_at: None,
            category,
        })
    } else {
        AgentEvent::Error(AgentError::new(category, text))
    }
}

/// The human reading of one `codexErrorInfo` category.
fn codex_error_text(reason: &str) -> &'static str {
    match reason {
        "contextWindowExceeded" => "the context window is full",
        "sessionBudgetExceeded" => "the session budget is exhausted",
        "usageLimitExceeded" => "the usage limit was reached",
        "apiKeySpendLimitExceeded"
        | "projectSpendLimitExceeded"
        | "organizationSpendLimitExceeded"
        | "gatewaySpendLimitExceeded" => "a spend limit was reached",
        "rateLimitExceeded" => "the provider rate-limited the request",
        "flexUnavailable" => "flex service is unavailable",
        "serverOverloaded" => "the server is overloaded",
        "modelNotFound" => "the model was not found",
        "policyCapacityUnavailable" => "policy capacity is unavailable",
        "cyberPolicy" | "bioPolicy" | "misalignmentPolicyViolation" => {
            "the request was refused by the provider's policy"
        }
        "tooManyDenials" => "too many actions were denied",
        "internalServerError" => "the provider had an internal error",
        "unauthorized" => "not authorized - sign in with the Codex CLI",
        "badRequest" => "the provider rejected the request",
        "threadRollbackFailed" => "the thread could not be rolled back",
        "sandboxError" => "the sandbox blocked the action",
        "inferenceHookDenied" => "an inference hook denied the request",
        "httpConnectionFailed" => "could not reach the provider",
        _ => "the provider reported an error",
    }
}

fn codex_error_reason(info: &Value) -> Option<String> {
    match info {
        Value::String(reason) if !reason.is_empty() => Some(reason.clone()),
        Value::Object(map) => map.keys().next().cloned(),
        _ => None,
    }
}

pub(super) fn thread_status_live(status: &Value) -> SessionLiveStatus {
    match text_of(status.get("type")) {
        Some("active") => SessionLiveStatus::Running,
        _ => SessionLiveStatus::Idle,
    }
}

fn usage_of_token_usage(token_usage: &Value) -> Usage {
    let total = token_usage
        .get("total")
        .filter(|value| value.is_object())
        .unwrap_or(token_usage);
    Usage {
        cost_usd: None,
        tokens: TokenCounts {
            input: num_of(total.get("inputTokens")),
            output: num_of(total.get("outputTokens")),
            cache_read: num_of(total.get("cachedInputTokens")),
            cache_write: num_of(total.get("cacheWriteInputTokens")),
            reasoning: num_of(total.get("reasoningOutputTokens")),
        },
        tokens_of_turn: false,
    }
}

/// The request id key the UI sees: JSON-RPC ids may be integers or
/// strings, so both become their textual form.
pub(super) fn request_id_key(value: &Value) -> String {
    match value {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        other => compact_json(other),
    }
}

/// Builds a [`PermissionRequest`] from a command or file change approval
/// request's params.
pub(super) fn permission_request_of(
    method: &str,
    request_id: &str,
    params: &Value,
    changed_paths: &[String],
) -> Option<PermissionRequest> {
    let mut resources = Vec::new();
    let (action, title) = match method {
        "item/commandExecution/requestApproval" => {
            let command = text_of(params.get("command")).filter(|text| !text.is_empty());
            let reason = text_of(params.get("reason")).filter(|text| !text.is_empty());
            let title = reason.or(command).unwrap_or("commandExecution").to_string();
            if let Some(command) = command {
                resources.push(command.to_string());
            }
            if let Some(cwd) = text_of(params.get("cwd")).filter(|text| !text.is_empty())
                && !resources.iter().any(|item| item == cwd)
            {
                resources.push(cwd.to_string());
            }
            if let Some(host) = params
                .get("networkApprovalContext")
                .and_then(|context| text_of(context.get("host")))
                .filter(|host| !host.is_empty())
                && !resources.iter().any(|item| item == host)
            {
                resources.push(host.to_string());
            }
            ("commandExecution".to_string(), title)
        }
        "item/fileChange/requestApproval" => {
            let reason = text_of(params.get("reason")).filter(|text| !text.is_empty());
            let grant_root = text_of(params.get("grantRoot")).filter(|text| !text.is_empty());
            let title = reason.or(grant_root).unwrap_or("fileChange").to_string();
            for path in changed_paths {
                if !path.is_empty() && !resources.iter().any(|item| item == path) {
                    resources.push(path.clone());
                }
            }
            if let Some(root) = grant_root
                && !resources.iter().any(|item| item == root)
            {
                resources.push(root.to_string());
            }
            ("fileChange".to_string(), title)
        }
        "item/permissions/requestApproval" => {
            let title = text_of(params.get("reason"))
                .filter(|text| !text.is_empty())
                .unwrap_or("Codex wants more access")
                .to_string();
            resources = requested_access(params.get("permissions").unwrap_or(&Value::Null));
            ("permissions".to_string(), title)
        }
        _ => return None,
    };
    Some(PermissionRequest {
        id: request_id.to_string(),
        action,
        title,
        resources,
    })
}

/// What a permission grant would open up, one readable line each.
fn requested_access(permissions: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if permissions
        .pointer("/network/enabled")
        .and_then(Value::as_bool)
        == Some(true)
    {
        lines.push("Use the network".to_string());
    }
    for (key, verb) in [("read", "Read"), ("write", "Write to")] {
        let paths = permissions
            .pointer(&format!("/fileSystem/{key}"))
            .and_then(Value::as_array);
        for path in paths.into_iter().flatten().filter_map(Value::as_str) {
            lines.push(format!("{verb} {path}"));
        }
    }
    // A shape this doesn't know is shown as it came rather than hidden.
    if lines.is_empty() && !permissions.is_null() {
        lines.push(compact_json(permissions));
    }
    lines
}

/// Builds a [`Question`] from `item/tool/requestUserInput` params.
pub(super) fn question_of(request_id: &str, params: &Value) -> Option<Question> {
    let questions = params.get("questions")?.as_array()?;
    let mut fields = Vec::new();
    let mut card_title = None;
    for item in questions {
        let key = text_of(item.get("id"))?.to_string();
        let header = text_of(item.get("header")).unwrap_or_default();
        if card_title.is_none() && !header.is_empty() {
            card_title = Some(header.to_string());
        }
        let question_text = text_of(item.get("question")).unwrap_or(header);
        let title = if !question_text.is_empty() {
            question_text.to_string()
        } else if !header.is_empty() {
            header.to_string()
        } else {
            key.clone()
        };
        let description = if !header.is_empty() && header != title {
            Some(header.to_string())
        } else {
            None
        };
        let options: Vec<String> =
            item.get("options")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |options| {
                    options
                        .iter()
                        .filter_map(|option| {
                            text_of(option.get("label")).or_else(|| text_of(Some(option)))
                        })
                        .map(str::to_string)
                        .collect()
                });
        if options.is_empty() {
            fields.push(QuestionField::Text {
                key,
                title,
                description,
                required: true,
                number: false,
            });
        } else {
            fields.push(QuestionField::MultiChoice {
                key,
                title,
                description,
                options,
                required: true,
            });
        }
    }
    Some(Question {
        id: request_id.to_string(),
        title: card_title.unwrap_or_else(|| "Codex needs your input".to_string()),
        fields,
    })
}

/// Serializes universal form answers into the user-input response shape.
pub(super) fn answers_payload(answers: &BTreeMap<String, FormValue>) -> Value {
    let mut values = Map::new();
    for (key, value) in answers {
        let answers = match value {
            FormValue::Text(text) => vec![text.clone()],
            FormValue::Bool(value) => vec![value.to_string()],
            FormValue::Number(number) => vec![number.to_string()],
            FormValue::Choices(choices) => choices.clone(),
        };
        values.insert(key.clone(), json!({ "answers": answers }));
    }
    json!({ "answers": Value::Object(values) })
}
