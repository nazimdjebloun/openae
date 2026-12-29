//! Maps Antigravity's ACP server requests, session updates and notifications into
//! universal agent events and activities.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::events::{
    AgentError, AgentEvent, PermissionDecision, PermissionRequest, Question, QuestionField,
    TurnOutcome, classify_error,
};

use super::session::{PendingReply, PermissionOption, RpcError, Session, SessionState, StreamKind};
use super::wire::{
    compact, content_text, field, field_str, tool_id, tool_input_summary, tool_output_summary,
    tool_progress_summary, tool_title, truncate,
};

pub(super) fn finish_prompt(session: &Arc<Session>, result: Result<Value, RpcError>) {
    let outcome = match result {
        Ok(response) => {
            if let Some(usage) = usage_from_prompt(&response) {
                session.emit(AgentEvent::UsageUpdated(usage));
            }
            let stop = response
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or("end_turn");
            if stop == "cancelled" {
                TurnOutcome::Interrupted
            } else {
                TurnOutcome::Completed
            }
        }
        Err(error) => {
            let text = error.into_harness().to_string();
            TurnOutcome::Failed {
                error: AgentError::new(classify_error(&text, None), text),
            }
        }
    };
    {
        let mut state = session.state.lock();
        session.close_stream(&mut state);
        state.prompt_active = false;
        state.pending.clear();
    }
    session.emit(AgentEvent::TurnCompleted(outcome));
}

/// Token counts from the `_meta.antigravity.turnUsage` of a completed
/// Antigravity prompt response.
pub(super) fn usage_from_prompt(response: &Value) -> Option<crate::events::Usage> {
    let meta = response.get("_meta")?;
    let usage = meta
        .pointer("/antigravity/turnUsage")
        .or_else(|| meta.get("turnUsage"))
        .or_else(|| response.pointer("/turnUsage"))
        .or_else(|| meta.pointer("/antigravity/usage"))
        .unwrap_or(meta);
    let count = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| usage.get(*key).and_then(Value::as_u64))
            .unwrap_or(0)
    };
    let tokens = crate::events::TokenCounts {
        input: count(&[
            "inputTokens",
            "input_tokens",
            "promptTokens",
            "prompt_tokens",
        ]),
        output: count(&[
            "outputTokens",
            "output_tokens",
            "completionTokens",
            "completion_tokens",
        ]),
        cache_read: count(&[
            "cacheReadTokens",
            "cache_read_tokens",
            "cachedReadTokens",
            "cached_read_tokens",
        ]),
        cache_write: count(&[
            "cacheWriteTokens",
            "cache_write_tokens",
            "cacheCreationTokens",
            "cache_creation_tokens",
        ]),
        reasoning: count(&[
            "thinkingTokens",
            "thinking_tokens",
            "thinkingOutputTokens",
            "thinking_output_tokens",
            "reasoningTokens",
            "reasoning_tokens",
        ]),
    };
    let cost_usd = usage
        .get("costUsd")
        .or_else(|| usage.get("cost_usd"))
        .or_else(|| usage.get("cost"))
        .and_then(Value::as_f64);
    if tokens.input == 0
        && tokens.output == 0
        && tokens.reasoning == 0
        && tokens.cache_read == 0
        && tokens.cache_write == 0
        && cost_usd.is_none()
    {
        return None;
    }
    Some(crate::events::Usage {
        cost_usd,
        tokens,
        tokens_of_turn: true,
    })
}

pub(super) fn handle_server_request(
    rpc_id: &Value,
    method: &str,
    params: &Value,
    session: &Arc<Session>,
) {
    let method = method.strip_prefix('_').unwrap_or(method);
    let mut state = session.state.lock();
    match method {
        "session/request_permission" => {
            let tool = params.get("toolCall").cloned().unwrap_or(Value::Null);
            let title = tool
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| tool.get("kind").and_then(Value::as_str))
                .unwrap_or("Antigravity wants to run a tool")
                .to_string();
            let options: Vec<PermissionOption> = params
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(|option| {
                            Some(PermissionOption {
                                id: option
                                    .get("optionId")
                                    .or_else(|| option.get("option_id"))
                                    .and_then(Value::as_str)?
                                    .to_string(),
                                kind: option
                                    .get("kind")
                                    .and_then(Value::as_str)
                                    .unwrap_or("allow_once")
                                    .to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if state.mode.as_deref() == Some("full") {
                // Full access auto-selects Antigravity's allow option on tool
                // permission requests only; questions are never auto-answered.
                let chosen = options
                    .iter()
                    .find(|option| option.kind == "allow_once")
                    .or_else(|| options.iter().find(|option| option.kind == "allow_always"))
                    .or_else(|| options.iter().find(|option| option.kind.contains("allow")))
                    .map(|option| option.id.clone());
                drop(state);
                let result = match chosen {
                    Some(option_id) => json!({
                        "outcome": { "outcome": "selected", "optionId": option_id }
                    }),
                    None => json!({ "outcome": { "outcome": "cancelled" } }),
                };
                let _ = session.respond(rpc_id, result);
                return;
            }
            let mut resources = Vec::new();
            if let Some(input) = tool.get("rawInput") {
                let text = match input.as_str() {
                    Some(text) => text.to_string(),
                    None => compact(input),
                };
                if !text.is_empty() && text != "{}" && text != "null" {
                    resources.push(truncate(&text, 600));
                }
            }
            if let Some(content) = tool.get("content").and_then(Value::as_array) {
                for block in content {
                    if let Some(text) = block.pointer("/content/text").and_then(Value::as_str) {
                        resources.push(truncate(text, 600));
                    }
                }
            }
            let id = next_request_id(&mut state);
            let own_tool = title.strip_prefix("openae__").map(crate::tools::full_name);
            let request = PermissionRequest {
                id: id.clone(),
                action: own_tool.unwrap_or_else(|| {
                    tool.get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_string()
                }),
                title: format!("Allow {title}?"),
                resources,
            };
            let reply = PendingReply::Permission {
                rpc_id: rpc_id.clone(),
                request: request.clone(),
                options,
                plan: false,
            };
            let status = reply.held().status();
            state.pending.push((id, reply));
            drop(state);
            session.emit(AgentEvent::PermissionAsked(request));
            session.emit(AgentEvent::StatusChanged(status));
        }
        "elicitation/create" => {
            let mode = params.get("mode").and_then(Value::as_str).unwrap_or("form");
            let schema = params
                .get("requestedSchema")
                .or_else(|| params.get("requested_schema"));
            if mode != "form" || params.get("url").is_some() || schema.is_none() {
                // URL elicitation and anything openAE cannot render are
                // declined so Antigravity falls back to asking in chat.
                drop(state);
                let _ = session.respond(rpc_id, json!({ "action": "decline" }));
                return;
            }
            let schema = schema.cloned().unwrap_or(Value::Null);
            let properties = schema
                .get("properties")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let required: Vec<&str> = schema
                .get("required")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let mut fields = Vec::new();
            let mut keys = Vec::new();
            for (key, prop) in &properties {
                let text = prop
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or(key)
                    .to_string();
                let description = prop
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let is_required = required.contains(&key.as_str());
                keys.push((key.clone(), text.clone()));
                let kind = prop.get("type").and_then(Value::as_str).unwrap_or("string");
                let choices: Vec<String> = prop
                    .get("enum")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                fields.push(if !choices.is_empty() {
                    QuestionField::MultiChoice {
                        key: key.clone(),
                        title: text,
                        description,
                        options: choices,
                        required: is_required,
                    }
                } else if kind == "boolean" {
                    QuestionField::Boolean {
                        key: key.clone(),
                        title: text,
                        description,
                        default: prop.get("default").and_then(Value::as_bool),
                    }
                } else {
                    QuestionField::Text {
                        key: key.clone(),
                        title: text,
                        description,
                        required: is_required,
                        number: matches!(kind, "integer" | "number"),
                    }
                });
            }
            let id = next_request_id(&mut state);
            let title = params
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|message| !message.is_empty())
                .unwrap_or("Antigravity needs your input")
                .to_string();
            let question = Question {
                id: id.clone(),
                title,
                fields,
            };
            let reply = PendingReply::Question {
                rpc_id: rpc_id.clone(),
                question: question.clone(),
                keys,
                elicitation: Some(Value::Object(properties)),
            };
            let status = reply.held().status();
            state.pending.push((id, reply));
            drop(state);
            session.emit(AgentEvent::QuestionAsked(question));
            session.emit(AgentEvent::StatusChanged(status));
        }
        _ => {
            drop(state);
            session.respond_error(rpc_id, -32601, &format!("unsupported method: {method}"));
        }
    }
}
pub(super) fn next_request_id(state: &mut SessionState) -> String {
    let id = format!("antigravity:req:{}", state.next_request);
    state.next_request += 1;
    id
}

pub(super) fn choose_option(
    options: &[PermissionOption],
    decision: PermissionDecision,
) -> Option<String> {
    let prefer = match decision {
        PermissionDecision::AllowOnce => ["allow_once", "allow_always"],
        PermissionDecision::AllowAlways => ["allow_always", "allow_once"],
        PermissionDecision::Deny => ["reject_once", "reject_always"],
    };
    for wanted in prefer {
        if let Some(option) = options.iter().find(|option| option.kind == wanted) {
            return Some(option.id.clone());
        }
    }
    for wanted in prefer {
        if let Some(option) = options
            .iter()
            .find(|option| option.kind.contains(&wanted[..wanted.len().min(6)]))
        {
            return Some(option.id.clone());
        }
    }
    options.last().map(|option| option.id.clone())
}

pub(super) fn handle_session_update(params: &Value, session: &Arc<Session>) {
    let update = params.get("update").unwrap_or(params);
    let mut state = session.state.lock();
    if state.loading_replay {
        state.replay.push(update.clone());
        return;
    }
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("session_update"))
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            let text = content_text(update);
            if text.is_empty() {
                return;
            }
            if state.streaming != Some(StreamKind::Text) {
                session.close_stream(&mut state);
                session.emit(AgentEvent::TextStarted);
                state.streaming = Some(StreamKind::Text);
            }
            session.emit(AgentEvent::TextDelta { delta: text });
        }
        "agent_thought_chunk" => {
            let text = content_text(update);
            if text.is_empty() {
                return;
            }
            if state.streaming != Some(StreamKind::Thinking) {
                session.close_stream(&mut state);
                session.emit(AgentEvent::ThinkingStarted);
                state.streaming = Some(StreamKind::Thinking);
            }
            session.emit(AgentEvent::ThinkingDelta { delta: text });
        }
        "tool_call" => {
            session.close_stream(&mut state);
            let id = tool_id(update).unwrap_or_else(|| format!("tool:{}", state.next_request));
            let title = tool_title(update);
            let summary = tool_input_summary(update.get("rawInput"));
            session.emit(AgentEvent::ToolStarted {
                id,
                title: Some(title),
                summary,
            });
        }
        "tool_call_update" => {
            let Some(id) = tool_id(update) else {
                return;
            };
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("in_progress");
            match status {
                "completed" | "failed" => {
                    let ok = status == "completed";
                    let summary = tool_output_summary(update);
                    session.emit(AgentEvent::ToolCompleted { id, ok, summary });
                }
                _ => {
                    if let Some(summary) = tool_progress_summary(update) {
                        session.emit(AgentEvent::ToolProgress { id, summary });
                    }
                }
            }
        }
        "plan" => {
            let entries = update
                .get("entries")
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| entry.get("content").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            if !entries.is_empty() {
                session.emit(AgentEvent::Notice {
                    text: format!("Plan: {}", truncate(&entries, 300)),
                    level: crate::events::NoticeLevel::Info,
                });
            }
        }
        "current_mode_update" => {
            if let Some(mode) = update
                .get("currentModeId")
                .or_else(|| update.get("modeId"))
                .and_then(Value::as_str)
            {
                let full = state.mode.as_deref() == Some("full");
                let catalog_changed = session.apply_current_mode(&mut state, mode);
                if !full {
                    session.emit(AgentEvent::ModeChanged {
                        mode: mode.to_string(),
                    });
                }
                if catalog_changed {
                    session.emit(AgentEvent::CatalogChanged);
                }
            }
        }
        "session_info_update" | "sessionInfoUpdate" => {
            let info = update
                .get("sessionInfoUpdate")
                .or_else(|| update.get("session_info_update"))
                .unwrap_or(update);
            if let Some(title) = info
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                session.note_title(&mut state, title.to_string());
            }
        }
        "config_option_update" => {
            let changed = session.apply_config_options(&mut state, update)
                | session.apply_modes(&mut state, update, false);
            if changed {
                drop(state);
                session.emit(AgentEvent::CatalogChanged);
            }
        }
        _ => {}
    }
}

pub(super) fn handle_extension_update(params: &Value, session: &Arc<Session>) {
    let update = params.get("update").unwrap_or(params);
    let tag = update
        .get("type")
        .or_else(|| update.get("sessionUpdate"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if update_activity(tag, update, session) {
        return;
    }
    if matches!(
        tag,
        "session_summary_generated" | "SessionSummaryGenerated" | "sessionSummaryGenerated"
    ) {
        if let Some(title) = field_str(update, "sessionSummary", "session_summary")
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            let mut state = session.state.lock();
            session.note_title(&mut state, title.to_string());
        }
        return;
    }
    let text = match tag {
        "auto_compact_started" | "AutoCompactStarted" => {
            Some("Compacting the conversation…".to_string())
        }
        "auto_compact_completed" | "AutoCompactCompleted" => {
            Some("Conversation compacted".to_string())
        }
        "auto_compact_failed" | "AutoCompactFailed" => Some(
            update
                .get("error")
                .and_then(Value::as_str)
                .map_or_else(|| "Compaction failed".to_string(), str::to_owned),
        ),
        "retry_state" | "RetryState" => update
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    };
    if let Some(text) = text {
        session.emit(AgentEvent::Notice {
            text,
            level: crate::events::NoticeLevel::Info,
        });
    }
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

/// Background tasks and subagents Antigravity reports through
/// `antigravity/session_notification`, as universal activities. Returns whether the
/// update was an activity one.
pub(super) fn update_activity(tag: &str, update: &Value, session: &Arc<Session>) -> bool {
    use crate::activity::{ActivityInfo, ActivityKind, ActivityStatus};

    match tag {
        "subagent_spawned" | "SubagentSpawned" => {
            let Some(id) = field_str(update, "subagentId", "subagent_id") else {
                return true;
            };
            let description = field_str(update, "description", "description").unwrap_or("Subagent");
            let mut activity = ActivityInfo::new(
                format!("antigravity:sub:{id}"),
                "antigravity",
                ActivityKind::Subagent,
                truncate(description, 100),
            );
            activity.native_id = Some(id.to_string());
            activity.parent_id = field_str(update, "parentPromptId", "parent_prompt_id")
                .or_else(|| field_str(update, "parentSessionId", "parent_session_id"))
                .map(str::to_owned);
            activity.description = Some(truncate(description, 400));
            activity.agent_type =
                field_str(update, "subagentType", "subagent_type").map(str::to_owned);
            activity.model = field_str(update, "model", "model").map(str::to_owned);
            activity.model_reported = activity.model.is_some();
            activity.started_at_ms = Some(now_ms());
            activity.can_stop = false;
            session.emit(AgentEvent::ActivityUpdated(activity));
            true
        }
        "subagent_finished" | "SubagentFinished" => {
            let Some(id) = field_str(update, "subagentId", "subagent_id") else {
                return true;
            };
            let status = field_str(update, "status", "status").unwrap_or("completed");
            let mut activity = ActivityInfo::new(
                format!("antigravity:sub:{id}"),
                "antigravity",
                ActivityKind::Subagent,
                "Subagent",
            );
            activity.native_id = Some(id.to_string());
            activity.status = ActivityStatus::from_provider(status, ActivityStatus::Completed);
            activity.completed_at_ms = Some(now_ms());
            activity.error = field_str(update, "error", "error").map(str::to_owned);
            activity.output = field_str(update, "output", "output")
                .map(|text| truncate(text, 4000))
                .unwrap_or_default();
            activity.can_stop = false;
            session.emit(AgentEvent::ActivityUpdated(activity));
            true
        }
        "task_backgrounded" | "TaskBackgrounded" => {
            let Some(id) = field_str(update, "taskId", "task_id") else {
                return true;
            };
            let command = field_str(update, "command", "command").unwrap_or("command");
            let description = field_str(update, "description", "description")
                .or_else(|| field_str(update, "monitorDescription", "monitor_description"))
                .unwrap_or(command);
            let mut activity = ActivityInfo::new(
                format!("antigravity:task:{id}"),
                "antigravity",
                ActivityKind::BackgroundTask,
                truncate(description, 100),
            );
            activity.native_id = Some(id.to_string());
            activity.parent_id = field_str(update, "toolCallId", "tool_call_id").map(str::to_owned);
            activity.description = Some(truncate(description, 400));
            activity.command = Some(command.to_string());
            activity.cwd = field_str(update, "cwd", "cwd").map(str::to_owned);
            activity.started_at_ms = Some(now_ms());
            activity.can_stop = false;
            session.emit(AgentEvent::ActivityUpdated(activity));
            true
        }
        "task_completed" | "TaskCompleted" => {
            let snapshot = field(update, "taskSnapshot", "task_snapshot").unwrap_or(update);
            let Some(id) = field_str(snapshot, "taskId", "task_id") else {
                return true;
            };
            let exit_code = field(snapshot, "exitCode", "exit_code").and_then(Value::as_i64);
            let signal = field_str(snapshot, "signal", "signal");
            let mut activity = ActivityInfo::new(
                format!("antigravity:task:{id}"),
                "antigravity",
                ActivityKind::BackgroundTask,
                "Background task",
            );
            activity.native_id = Some(id.to_string());
            activity.status = match exit_code {
                Some(0) | None if signal.is_none() => ActivityStatus::Completed,
                _ => ActivityStatus::Failed,
            };
            activity.completed_at_ms = Some(now_ms());
            activity.exit_code = exit_code;
            activity.command = field_str(snapshot, "command", "command").map(str::to_owned);
            activity.cwd = field_str(snapshot, "cwd", "cwd").map(str::to_owned);
            activity.error = signal.map(|signal| format!("Stopped by {signal}"));
            activity.can_stop = false;
            session.emit(AgentEvent::ActivityUpdated(activity));
            true
        }
        "monitor_event" | "MonitorEvent" => {
            if let Some(id) = field_str(update, "taskId", "task_id") {
                let text = field_str(update, "eventText", "event_text").unwrap_or_default();
                session.emit(AgentEvent::ActivityOutput {
                    id: format!("antigravity:task:{id}"),
                    text: format!("{text}\n"),
                });
            }
            true
        }
        _ => false,
    }
}
