//! Maps Grok's ACP server requests, session updates and notifications into
//! universal agent events and activities.

use std::sync::Arc;

use serde_json::Value;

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

/// Token counts from the `_meta` of a completed Grok prompt response.
pub(super) fn usage_from_prompt(response: &Value) -> Option<crate::events::Usage> {
    let meta = response.get("_meta")?;
    let count = |key: &str| meta.get(key).and_then(Value::as_u64).unwrap_or(0);
    let tokens = crate::events::TokenCounts {
        input: count("inputTokens"),
        output: count("outputTokens"),
        cache_read: count("cachedReadTokens"),
        cache_write: count("cacheCreationTokens").max(
            meta.pointer("/usage/cacheCreationTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        ),
        reasoning: count("reasoningTokens"),
    };
    let cost_usd = meta
        .pointer("/usage/costUsdTicks")
        .or_else(|| meta.get("costUsdTicks"))
        .and_then(Value::as_f64)
        .map(|ticks| ticks / 10_000_000_000.0);
    if tokens.input == 0 && tokens.output == 0 && tokens.reasoning == 0 && cost_usd.is_none() {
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
                .unwrap_or("Grok wants to run a tool")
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
        "x.ai/ask_user_question" => {
            let mut fields = Vec::new();
            let mut keys = Vec::new();
            if let Some(questions) = params.get("questions").and_then(Value::as_array) {
                for (index, item) in questions.iter().enumerate() {
                    let text = item
                        .get("question")
                        .and_then(Value::as_str)
                        .unwrap_or("Question")
                        .to_string();
                    let key = format!("q{index}");
                    keys.push((key.clone(), text.clone()));
                    let options: Vec<String> = item
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|options| {
                            options
                                .iter()
                                .filter_map(|option| {
                                    option
                                        .get("label")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    fields.push(if options.is_empty() {
                        QuestionField::Text {
                            key,
                            title: text,
                            description: None,
                            required: true,
                            number: false,
                        }
                    } else {
                        QuestionField::MultiChoice {
                            key,
                            title: text,
                            description: None,
                            options,
                            required: true,
                        }
                    });
                }
            }
            let id = next_request_id(&mut state);
            let question = Question {
                id: id.clone(),
                title: "Grok needs your input".to_string(),
                fields,
            };
            let reply = PendingReply::Question {
                rpc_id: rpc_id.clone(),
                question: question.clone(),
                keys,
            };
            let status = reply.held().status();
            state.pending.push((id, reply));
            drop(state);
            session.emit(AgentEvent::QuestionAsked(question));
            session.emit(AgentEvent::StatusChanged(status));
        }
        "x.ai/exit_plan_mode" => {
            let plan = params
                .get("planContent")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let id = next_request_id(&mut state);
            let request = PermissionRequest {
                id: id.clone(),
                action: "exit_plan_mode".to_string(),
                title: "Grok finished planning. Start on this plan?".to_string(),
                resources: plan
                    .filter(|plan| !plan.trim().is_empty())
                    .map(|plan| vec![plan])
                    .unwrap_or_default(),
            };
            let reply = PendingReply::Permission {
                rpc_id: rpc_id.clone(),
                request: request.clone(),
                options: Vec::new(),
                plan: true,
            };
            let status = reply.held().status();
            state.pending.push((id, reply));
            drop(state);
            session.emit(AgentEvent::PermissionAsked(request));
            session.emit(AgentEvent::StatusChanged(status));
        }
        _ => {
            drop(state);
            session.respond_error(rpc_id, -32601, &format!("unsupported method: {method}"));
        }
    }
}

pub(super) fn next_request_id(state: &mut SessionState) -> String {
    let id = format!("grok:req:{}", state.next_request);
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
                state.mode = Some(mode.to_string());
                session.emit(AgentEvent::ModeChanged {
                    mode: mode.to_string(),
                });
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
            let changed = session.apply_config_options(&mut state, update);
            if changed {
                drop(state);
                session.emit(AgentEvent::CatalogChanged);
            }
        }
        _ => {}
    }
}

/// Applies an `x.ai/yolo_mode_changed` notification from Grok, keeping the
/// session's permission choice in step with the provider (including when it
/// clamps a request or another client changed it).
pub(super) fn handle_permission_mode_update(params: &Value, session: &Arc<Session>) {
    if let Some(id) = params.get("sessionId").and_then(Value::as_str)
        && id != session.id()
    {
        return;
    }
    let word = params.get("permission_mode").and_then(Value::as_str);
    let yolo = params.get("yolo_mode").and_then(Value::as_bool);
    let auto = params.get("auto_mode").and_then(Value::as_bool);
    let mut state = session.state.lock();
    let next = permission_from_update(word, yolo, auto, state.permission.as_deref());
    let Some(next) = next else {
        return;
    };
    if state.permission.as_deref() == Some(next) {
        return;
    }
    state.permission = Some(next.to_string());
    drop(state);
    session.emit(AgentEvent::PermissionChanged {
        permission: next.to_string(),
    });
}

fn permission_from_update(
    word: Option<&str>,
    yolo: Option<bool>,
    auto: Option<bool>,
    current: Option<&str>,
) -> Option<&'static str> {
    if let Some(word) = word {
        return match word {
            "always-approve" | "bypassPermissions" => Some("always-approve"),
            "auto" => Some("auto"),
            "ask" | "default" => Some("ask"),
            _ => None,
        };
    }
    match (yolo, auto) {
        (Some(true), _) => Some("always-approve"),
        (_, Some(true)) => Some("auto"),
        (Some(false), Some(false)) => Some("ask"),
        (Some(false), None) if current != Some("auto") => Some("ask"),
        (None, Some(false)) if current != Some("always-approve") => Some("ask"),
        _ => None,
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

/// Background tasks and subagents grok reports through
/// `x.ai/session_notification`, as universal activities. Returns whether the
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
                format!("grok:sub:{id}"),
                "grok",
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
            activity.can_stop = true;
            activity.stop_handle = Some(format!("subagent:{id}"));
            session.emit(AgentEvent::ActivityUpdated(activity));
            true
        }
        "subagent_finished" | "SubagentFinished" => {
            let Some(id) = field_str(update, "subagentId", "subagent_id") else {
                return true;
            };
            let status = field_str(update, "status", "status").unwrap_or("completed");
            let mut activity = ActivityInfo::new(
                format!("grok:sub:{id}"),
                "grok",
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
                format!("grok:task:{id}"),
                "grok",
                ActivityKind::BackgroundTask,
                truncate(description, 100),
            );
            activity.native_id = Some(id.to_string());
            activity.parent_id = field_str(update, "toolCallId", "tool_call_id").map(str::to_owned);
            activity.description = Some(truncate(description, 400));
            activity.command = Some(command.to_string());
            activity.cwd = field_str(update, "cwd", "cwd").map(str::to_owned);
            activity.started_at_ms = Some(now_ms());
            activity.can_stop = true;
            activity.stop_handle = Some(format!("task:{id}"));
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
                format!("grok:task:{id}"),
                "grok",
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
                    id: format!("grok:task:{id}"),
                    text: format!("{text}\n"),
                });
            }
            true
        }
        _ => false,
    }
}
