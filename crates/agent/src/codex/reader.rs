//! The app-server's incoming message loop and the requests it holds.

use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::events::{
    child_thread_activity, collab_activities, command_activity, command_activity_id, error_event,
    file_change_paths, notification_event, permission_request_of, question_of, request_id_key,
    subagent_activity, subagent_activity_id, subagent_end, subagent_outcome,
};
use super::wire::{text_of, truncate};
use super::{CodexState, OwnToolCall, PendingRequest, RpcError, Shared, own_tools};
use crate::events::{
    AgentError, AgentEvent, ErrorCategory, HeldRequest, PermissionRequest, SessionLiveStatus,
    SessionRef, SessionUpdate,
};
use crate::harness::HarnessError;

/// Writes one JSONL message to the app-server's stdin.
pub(super) fn write_message(shared: &Shared, value: &Value) -> Result<(), HarnessError> {
    let mut guard = shared.writer.lock();
    let Some(writer) = guard.as_mut() else {
        return Err(HarnessError::Unreachable(
            "the Codex app-server stdin is closed".to_string(),
        ));
    };
    let mut line = serde_json::to_string(value)
        .map_err(|error| HarnessError::BadResponse(error.to_string()))?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|error| {
            HarnessError::Unreachable(format!("failed to write to codex app-server: {error}"))
        })
}

/// Sends a JSON-RPC result for a server-initiated request.
pub(super) fn respond_json(
    shared: &Shared,
    rpc_id: &Value,
    result: &Value,
) -> Result<(), HarnessError> {
    write_message(
        shared,
        &json!({ "jsonrpc": "2.0", "id": rpc_id, "result": result }),
    )
}

/// Sends a JSON-RPC error for an unsupported server-initiated request.
fn respond_error(shared: &Shared, rpc_id: &Value, code: i64, message: &str) {
    let _ = write_message(
        shared,
        &json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": { "code": code, "message": message }
        }),
    );
}

/// Reads JSONL messages from the app-server's stdout until it closes.
pub(super) fn run_reader(stdout: std::process::ChildStdout, shared: Arc<Shared>) {
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(line) = line else {
            break;
        };
        let Some(message) = parse_line(&line) else {
            continue;
        };
        handle_message(&message, &shared);
    }
    if shared.stop.swap(true, Ordering::Relaxed) {
        return;
    }
    // Closed for good: a call made from here on fails at once instead of
    // waiting for a reply that can't come.
    shared.writer.lock().take();
    let waiters: Vec<_> = shared
        .in_flight
        .lock()
        .drain()
        .map(|(_, sender)| sender)
        .collect();
    for waiter in waiters {
        let _ = waiter.send(Err(RpcError::Transport(
            "the Codex app-server closed its output".to_string(),
        )));
    }
    let text = {
        let mut state = shared.state.lock();
        state.pending.clear();
        state.active_turns.clear();
        match last_stderr(&state) {
            Some(line) => format!("Codex app-server stopped: {line}"),
            None => "Codex app-server stopped".to_string(),
        }
    };
    host::log::warn("codex", &text);
    let _ = shared.tx.send(SessionUpdate {
        session: SessionRef {
            provider_session_id: String::new(),
        },
        event: AgentEvent::SessionLost(AgentError::new(ErrorCategory::Connection, text)),
    });
}

/// The last thing the app-server printed as an error, if anything.
pub(super) fn last_stderr(state: &CodexState) -> Option<String> {
    state
        .last_stderr
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .map(|line| truncate(line, 200))
}

/// The status of a thread that waits on the user, from its oldest request.
pub(super) fn first_waiting(state: &CodexState, thread_id: &str) -> Option<SessionLiveStatus> {
    state
        .pending
        .iter()
        .find(|pending| !pending.answered && pending.thread_id == thread_id)
        .map(|pending| pending.request.status())
}

/// Drains stderr so a chatty app-server can never block on a full pipe.
pub(super) fn run_stderr(stderr: std::process::ChildStderr, shared: Arc<Shared>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        let mut state = shared.state.lock();
        state.last_stderr.push_back(line);
        while state.last_stderr.len() > 20 {
            state.last_stderr.pop_front();
        }
    }
}

/// Routes one parsed JSONL message: response, server request or notification.
fn handle_message(message: &Value, shared: &Arc<Shared>) {
    let method = message.get("method").and_then(Value::as_str);
    if let Some(id) = message.get("id") {
        match method {
            Some(method) => handle_server_request(
                id,
                method,
                message.get("params").unwrap_or(&Value::Null),
                shared,
            ),
            None => handle_response(id, message, shared),
        }
        return;
    }
    let Some(method) = method else {
        return;
    };
    handle_notification(
        method,
        message.get("params").unwrap_or(&Value::Null),
        shared,
    );
}

/// Completes one in-flight request from a response message.
fn handle_response(id: &Value, message: &Value, shared: &Arc<Shared>) {
    let Some(id) = id.as_i64() else {
        return;
    };
    let Some(sender) = shared.in_flight.lock().remove(&id) else {
        return;
    };
    let outcome = if let Some(error) = message.get("error") {
        Err(RpcError::Response {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_string(),
            data: error.get("data").cloned(),
        })
    } else {
        Ok(message.get("result").cloned().unwrap_or(Value::Null))
    };
    let _ = sender.send(outcome);
}

/// Handles one server notification, updating connection state and
/// forwarding the mapped event for subscribed threads.
fn handle_notification(method: &str, params: &Value, shared: &Arc<Shared>) {
    if method == "serverRequest/resolved" {
        handle_request_resolved(params, shared);
        return;
    }
    let thread_id = text_of(params.get("threadId")).map(str::to_string);
    if let Some(thread_id) = &thread_id {
        if super::aside::heard(shared, thread_id, method, params) {
            return;
        }
        let mut state = shared.state.lock();
        match method {
            "turn/started" => {
                if let Some(turn_id) = text_of(params.pointer("/turn/id")) {
                    state
                        .active_turns
                        .insert(thread_id.clone(), turn_id.to_string());
                    state.retry_attempts.remove(turn_id);
                }
            }
            "turn/completed" => {
                if let Some(turn_id) = text_of(params.pointer("/turn/id")) {
                    if state
                        .active_turns
                        .get(thread_id)
                        .is_some_and(|active| active == turn_id)
                    {
                        state.active_turns.remove(thread_id);
                    }
                    state.retry_attempts.remove(turn_id);
                    state
                        .finished_turns
                        .insert(thread_id.clone(), turn_id.to_string());
                }
            }
            "item/started" | "item/completed" => {
                record_file_change_item(method, params, &mut state);
            }
            _ => {}
        }
    }
    let Some(thread_id) = thread_id else {
        return;
    };
    // A child thread announcing itself registers its parent and becomes
    // a subagent activity under the parent conversation.
    if method == "thread/started"
        && let Some(mut activity) =
            child_thread_activity(params.get("thread").unwrap_or(&Value::Null))
    {
        let parent_root = record_child_thread(shared, &activity);
        // The step it belongs under is known when its parent told of it.
        let state = shared.state.lock();
        if let Some(step) = activity
            .native_id
            .as_ref()
            .and_then(|child| state.agent_steps.get(child))
        {
            activity.parent_id = Some(step.clone());
        }
        drop(state);
        emit_parent_activity(shared, parent_root.as_deref(), activity);
        return;
    }
    if method == "item/started"
        && let Some(item) = params.get("item")
        && text_of(item.get("type")) == Some("subAgentActivity")
    {
        subagent_told(shared, &thread_id, item);
    }
    let subscribed = shared.state.lock().subscribed.contains(&thread_id);
    if !subscribed {
        // An unsubscribed thread we know as a child feeds its parent's
        // subagent activity instead of being dropped or leaked.
        if let Some(parent_root) = root_parent_of(shared, &thread_id) {
            forward_child_notification(shared, method, params, &thread_id, &parent_root);
        }
        return;
    }
    // Collab (subagent spawn/wait/close) items and command executions
    // also become activities under this thread.
    if method == "item/started" || method == "item/completed" {
        let item = params.get("item").cloned().unwrap_or(Value::Null);
        match text_of(item.get("type")) {
            Some("collabAgentToolCall") => {
                for activity in collab_activities(&item) {
                    if let Some(parent) = activity.parent_id.clone() {
                        shared
                            .state
                            .lock()
                            .child_threads
                            .insert(activity.native_id.clone().unwrap_or_default(), parent);
                    }
                    let _ = shared.tx.send(SessionUpdate {
                        session: SessionRef {
                            provider_session_id: thread_id.clone(),
                        },
                        event: AgentEvent::ActivityUpdated(activity),
                    });
                }
                // The collab call is the subagent's own row now; keep it
                // out of the main transcript.
                return;
            }
            Some("commandExecution") => {
                if let Some(activity) = command_activity(&item) {
                    let _ = shared.tx.send(SessionUpdate {
                        session: SessionRef {
                            provider_session_id: thread_id.clone(),
                        },
                        event: AgentEvent::ActivityUpdated(activity),
                    });
                }
            }
            _ => {}
        }
    }
    if method == "item/commandExecution/outputDelta"
        && let Some(item_id) = text_of(params.get("itemId"))
        && let Some(delta) = text_of(params.get("delta"))
        && !delta.is_empty()
    {
        let _ = shared.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: thread_id.clone(),
            },
            event: AgentEvent::ActivityOutput {
                id: command_activity_id(item_id),
                text: delta.to_string(),
            },
        });
    }
    if method == "error" {
        let will_retry = params.get("willRetry").and_then(Value::as_bool) == Some(true);
        let attempt = if will_retry {
            let turn_id = text_of(params.get("turnId"))
                .unwrap_or_default()
                .to_string();
            let mut state = shared.state.lock();
            let attempt = state.retry_attempts.entry(turn_id).or_insert(0);
            *attempt += 1;
            *attempt
        } else {
            1
        };
        let _ = shared.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: thread_id,
            },
            event: error_event(params, attempt),
        });
        return;
    }
    if let Some(event) = notification_event(method, params) {
        let _ = shared.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: thread_id,
            },
            event,
        });
    }
}

/// Remembers the paths of a `fileChange` item while it is pending, so its
/// approval request can list them.
fn record_file_change_item(method: &str, params: &Value, state: &mut CodexState) {
    let Some(item) = params.get("item") else {
        return;
    };
    if text_of(item.get("type")) != Some("fileChange") {
        return;
    }
    let Some(id) = text_of(item.get("id")) else {
        return;
    };
    if method == "item/started" {
        let paths = file_change_paths(item);
        if !paths.is_empty() {
            state.item_resources.insert(id.to_string(), paths);
        }
    } else {
        state.item_resources.remove(id);
    }
}

/// Handles a server-initiated JSON-RPC request (approval or question).
fn handle_server_request(rpc_id: &Value, method: &str, params: &Value, shared: &Arc<Shared>) {
    let key = request_id_key(rpc_id);
    let thread_id = text_of(params.get("threadId"))
        .unwrap_or_default()
        .to_string();
    match method {
        "item/commandExecution/requestApproval" => {
            let Some(request) = permission_request_of(method, &key, params, &[]) else {
                respond_error(shared, rpc_id, -32602, "invalid command approval params");
                return;
            };
            let request = HeldRequest::Permission(request);
            if !hold(shared, rpc_id, &thread_id, request, None) {
                let _ = respond_json(shared, rpc_id, &json!({ "decision": "decline" }));
            }
        }
        "item/fileChange/requestApproval" => {
            let item_id = text_of(params.get("itemId")).unwrap_or_default();
            let paths = shared
                .state
                .lock()
                .item_resources
                .get(item_id)
                .cloned()
                .unwrap_or_default();
            let Some(request) = permission_request_of(method, &key, params, &paths) else {
                respond_error(shared, rpc_id, -32602, "invalid file approval params");
                return;
            };
            let request = HeldRequest::Permission(request);
            if !hold(shared, rpc_id, &thread_id, request, None) {
                let _ = respond_json(shared, rpc_id, &json!({ "decision": "decline" }));
            }
        }
        "item/tool/requestUserInput" | "tool/requestUserInput" => {
            let Some(question) = question_of(&key, params) else {
                respond_error(shared, rpc_id, -32602, "invalid user input params");
                return;
            };
            if !hold(
                shared,
                rpc_id,
                &thread_id,
                HeldRequest::Question(question),
                None,
            ) {
                let _ = respond_json(shared, rpc_id, &json!({ "answers": {} }));
            }
        }
        "item/tool/call" => {
            // What a subagent calls counts for the conversation it works in.
            let conversation = root_parent_of(shared, &thread_id).unwrap_or(thread_id);
            own_tools::called(shared, rpc_id, key, conversation, params);
        }
        "mcpServer/elicitation/request" => {
            let _ = respond_json(
                shared,
                rpc_id,
                &json!({ "action": "decline", "content": null }),
            );
        }
        "item/permissions/requestApproval" => {
            let access = params.get("permissions").cloned();
            let request = permission_request_of(method, &key, params, &[]);
            let held = request.is_some_and(|request| {
                let request = HeldRequest::Permission(request);
                hold(
                    shared,
                    rpc_id,
                    &thread_id,
                    request,
                    Some(access.unwrap_or_else(|| json!({}))),
                )
            });
            if !held {
                let _ = respond_json(shared, rpc_id, &json!({ "permissions": {} }));
            }
        }
        _ => respond_error(
            shared,
            rpc_id,
            -32601,
            &format!("openAE does not handle {method}"),
        ),
    }
}

/// Keeps a request until the user answers it and shows it, returning false
/// when nobody watches its thread (the caller then turns it down). What a
/// subagent asks is shown in the conversation that started it.
fn hold(
    shared: &Arc<Shared>,
    rpc_id: &Value,
    thread_id: &str,
    request: HeldRequest,
    grant: Option<Value>,
) -> bool {
    keep(shared, rpc_id, thread_id, request, grant, None)
}

/// [`hold`] for a call to one of openAE's own tools.
pub(super) fn hold_own_tool(
    shared: &Arc<Shared>,
    rpc_id: &Value,
    request: PermissionRequest,
    call: OwnToolCall,
) -> bool {
    let thread_id = call.thread_id.clone();
    let request = HeldRequest::Permission(request);
    keep(shared, rpc_id, &thread_id, request, None, Some(call))
}

fn keep(
    shared: &Arc<Shared>,
    rpc_id: &Value,
    thread_id: &str,
    request: HeldRequest,
    grant: Option<Value>,
    own_tool: Option<OwnToolCall>,
) -> bool {
    let observer = {
        let mut state = shared.state.lock();
        let observer = if state.subscribed.contains(thread_id) {
            Some(thread_id.to_string())
        } else {
            root_parent_in(&state, thread_id)
        };
        let Some(observer) = observer else {
            return false;
        };
        state.pending.push(PendingRequest {
            rpc_id: rpc_id.clone(),
            thread_id: observer.clone(),
            request: request.clone(),
            grant,
            own_tool,
            answered: false,
        });
        observer
    };
    let event = match request {
        HeldRequest::Permission(request) => AgentEvent::PermissionAsked(request),
        HeldRequest::Question(question) => AgentEvent::QuestionAsked(question),
    };
    let _ = shared.tx.send(SessionUpdate {
        session: SessionRef {
            provider_session_id: observer,
        },
        event,
    });
    true
}

/// Handles `serverRequest/resolved`: settles the pending card and returns
/// the row to running or idle.
fn handle_request_resolved(params: &Value, shared: &Arc<Shared>) {
    let Some(request_id) = params.get("requestId").map(request_id_key) else {
        return;
    };
    let (removed, status) = {
        let mut state = shared.state.lock();
        let Some(index) = state
            .pending
            .iter()
            .position(|pending| pending.request.id() == request_id)
        else {
            return;
        };
        let removed = state.pending.remove(index);
        let status = first_waiting(&state, &removed.thread_id).unwrap_or(
            if state.active_turns.contains_key(&removed.thread_id) {
                SessionLiveStatus::Running
            } else {
                SessionLiveStatus::Idle
            },
        );
        (removed, status)
    };
    let send = |event: AgentEvent| {
        let _ = shared.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: removed.thread_id.clone(),
            },
            event,
        });
    };
    if !removed.answered {
        send(match removed.request {
            HeldRequest::Permission(_) => AgentEvent::PermissionSettled { id: request_id },
            HeldRequest::Question(_) => AgentEvent::QuestionSettled { id: request_id },
        });
    }
    send(AgentEvent::StatusChanged(status));
}

/// Records a child thread's parent and returns the root parent thread
/// (walking up through intermediate subagents).
fn record_child_thread(
    shared: &Arc<Shared>,
    activity: &crate::activity::ActivityInfo,
) -> Option<String> {
    let child = activity.native_id.clone()?;
    let parent = activity.parent_id.clone()?;
    let mut state = shared.state.lock();
    state.child_threads.insert(child.clone(), parent);
    root_parent_in(&state, &child)
}

/// Takes in what a thread says about a subagent it started: which step it
/// belongs under, that it works or that it ended.
fn subagent_told(shared: &Arc<Shared>, thread_id: &str, item: &Value) {
    let Some(agent) = text_of(item.get("agentThreadId")) else {
        return;
    };
    let (root, step) = {
        let mut state = shared.state.lock();
        // One that a subagent started goes under the step that started that
        // subagent: its own step isn't in the conversation.
        let step = state
            .agent_steps
            .get(agent)
            .or_else(|| state.agent_steps.get(thread_id))
            .cloned()
            .or_else(|| text_of(item.get("id")).map(str::to_string));
        let Some(step) = step else {
            return;
        };
        if subagent_end(item).is_none() {
            state
                .child_threads
                .insert(agent.to_string(), thread_id.to_string());
            state.agent_steps.insert(agent.to_string(), step.clone());
        }
        let root = if state.subscribed.contains(thread_id) {
            Some(thread_id.to_string())
        } else {
            root_parent_in(&state, thread_id)
        };
        (root, step)
    };
    if let Some(activity) = subagent_activity(item, &step) {
        emit_parent_activity(shared, root.as_deref(), activity);
    }
}

/// The root subscribed parent thread of `thread_id`, when it is a known
/// child thread.
fn root_parent_of(shared: &Arc<Shared>, thread_id: &str) -> Option<String> {
    let state = shared.state.lock();
    if !state.child_threads.contains_key(thread_id) {
        return None;
    }
    root_parent_in(&state, thread_id)
}

fn root_parent_in(state: &CodexState, thread_id: &str) -> Option<String> {
    let mut current = thread_id;
    for _ in 0..16 {
        match state.child_threads.get(current) {
            Some(parent) => current = parent,
            None => break,
        }
    }
    if current != thread_id && state.subscribed.contains(current) {
        Some(current.to_string())
    } else {
        None
    }
}

/// Sends one activity update to the parent conversation when it is
/// subscribed.
fn emit_parent_activity(
    shared: &Arc<Shared>,
    parent_root: Option<&str>,
    activity: crate::activity::ActivityInfo,
) {
    let Some(parent_root) = parent_root else {
        return;
    };
    let _ = shared.tx.send(SessionUpdate {
        session: SessionRef {
            provider_session_id: parent_root.to_string(),
        },
        event: AgentEvent::ActivityUpdated(activity),
    });
}

/// Converts one child-thread notification into subagent activity events
/// for the parent conversation. Reasoning deltas are dropped; text is
/// output and tool items become the subagent's tool calls.
fn forward_child_notification(
    shared: &Arc<Shared>,
    method: &str,
    params: &Value,
    child_id: &str,
    parent_root: &str,
) {
    let activity_id = subagent_activity_id(child_id);
    let send = |event: AgentEvent| {
        let _ = shared.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: parent_root.to_string(),
            },
            event,
        });
    };
    // Its parent tells by name what this one is, and its turns how it ended.
    let step = shared.state.lock().agent_steps.get(child_id).cloned();
    let snapshot = || {
        let title = if step.is_some() { "" } else { "Subagent" };
        let mut activity = crate::activity::ActivityInfo::new(
            activity_id.clone(),
            "codex",
            crate::activity::ActivityKind::Subagent,
            title,
        );
        activity.native_id = Some(child_id.to_string());
        activity
    };
    if method == "turn/completed"
        && step.is_some()
        && let Some(turn) = params.get("turn")
    {
        let mut activity = snapshot();
        (activity.status, activity.error) = subagent_outcome(turn);
        send(AgentEvent::ActivityUpdated(activity));
        return;
    }
    if method == "thread/status/changed" {
        let live = params.get("status").map(super::events::thread_status_live);
        if step.is_some() && matches!(live, Some(SessionLiveStatus::Idle)) {
            return;
        }
        let mut activity = snapshot();
        activity.status = match live {
            Some(SessionLiveStatus::Running) => crate::activity::ActivityStatus::Running,
            _ => crate::activity::ActivityStatus::Waiting,
        };
        send(AgentEvent::ActivityUpdated(activity));
        return;
    }
    let Some(event) = notification_event(method, params) else {
        return;
    };
    match event {
        AgentEvent::TextDelta { delta } if !delta.is_empty() => {
            send(AgentEvent::ActivityOutput {
                id: activity_id,
                text: delta,
            });
        }
        AgentEvent::ToolStarted { id, title, summary } => {
            send(AgentEvent::ActivityTool {
                activity_id,
                tool: crate::activity::ActivityToolCall {
                    id,
                    name: title.unwrap_or_else(|| "tool".to_string()),
                    summary,
                    status: crate::activity::ActivityStatus::Running,
                },
            });
        }
        AgentEvent::ToolProgress { id, summary } => {
            send(AgentEvent::ActivityTool {
                activity_id,
                tool: crate::activity::ActivityToolCall {
                    id,
                    name: String::new(),
                    summary,
                    status: crate::activity::ActivityStatus::Running,
                },
            });
        }
        AgentEvent::ToolCompleted { id, ok, summary } => {
            send(AgentEvent::ActivityTool {
                activity_id,
                tool: crate::activity::ActivityToolCall {
                    id,
                    name: String::new(),
                    summary: crate::images::words_only(summary),
                    status: if ok {
                        crate::activity::ActivityStatus::Completed
                    } else {
                        crate::activity::ActivityStatus::Failed
                    },
                },
            });
        }
        // Thinking, turn lifecycle and usage of a child thread stay out
        // of the parent conversation; the collab item's per-agent state
        // is authoritative for the subagent's status.
        _ => {}
    }
}

/// Parses one JSONL line from the app-server; blank lines and non-JSON
/// diagnostics parse to `None`.
pub fn parse_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    serde_json::from_str(line).ok()
}
