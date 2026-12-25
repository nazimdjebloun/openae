use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde_json::{Value, json};

use super::catalog::ModeOffer;
use super::stream::{StreamMapper, permission_from_can_use_tool, question_from_ask_user_question};
use super::wire::{parse_line, text_of, truncate};
use crate::events::{
    AgentError, AgentEvent, ErrorCategory, HeldRequest, PermissionRequest, SessionLiveStatus,
    SessionRef, SessionUpdate,
};
use crate::harness::{HarnessError, SessionSetup};
use crate::tools::{self, Consent, Toolbox};

/// One session's process and everything openAE tracks about it. It outlives
/// the process, so a session whose process ended can be started again the
/// way it was.
pub(super) struct SessionShared {
    pub(super) id: String,
    pub(super) tx: crossbeam_channel::Sender<SessionUpdate>,
    pub(super) state: Mutex<SessionState>,
    /// Apart from `state`, so a write that waits for the process to read
    /// never blocks the thread reading what the process says.
    pub(super) writer: Mutex<Option<ChildStdin>>,
    pub(super) interrupt_requested: AtomicBool,
    /// openAE's own tools, offered to this session.
    pub(super) tools: Option<Arc<dyn Toolbox>>,
}

pub(super) struct SessionState {
    pub(super) child: Option<Child>,
    pub(super) alive: bool,
    /// The process finished its handshake; before that, its end is the
    /// start's own failure and nobody else is told.
    pub(super) ready: bool,
    /// The conversation was started by this process and may not be on disk
    /// yet, so there may be nothing to resume.
    pub(super) fresh: bool,
    /// The agent used a tool that does something later, by itself, for as
    /// long as the process runs.
    pub(super) planned: bool,
    pub(super) status: SessionLiveStatus,
    /// What the session waits on, oldest first.
    pub(super) held: Vec<Held>,
    pub(super) pending_outgoing: HashMap<String, crossbeam_channel::Sender<Result<Value, String>>>,
    pub(super) next_request: u64,
    /// What to start the process with when it has to start again.
    pub(super) setup: SessionSetup,
    pub(super) last_stderr: VecDeque<String>,
}

/// A request the turn waits on, with what its reply needs.
pub(super) struct Held {
    pub(super) request: HeldRequest,
    pub(super) reply: HeldReply,
}

pub(super) enum HeldReply {
    Permission {
        original_input: Value,
        suggestions: Vec<Value>,
    },
    Question {
        original_questions: Value,
    },
    /// Permission to use one of openAE's own tools.
    OwnTool {
        tool: String,
        input: Value,
    },
}

impl SessionShared {
    pub(super) fn emit(&self, event: AgentEvent) {
        let _ = self.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: self.id.clone(),
            },
            event,
        });
    }

    /// The last thing the process printed as an error, if anything.
    pub(super) fn last_stderr(&self) -> Option<String> {
        let state = self.state.lock();
        state
            .last_stderr
            .iter()
            .rev()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
            .map(|line| truncate(line, 200))
    }

    fn hold(&self, request: HeldRequest, reply: HeldReply) {
        let event = match &request {
            HeldRequest::Permission(permission) => AgentEvent::PermissionAsked(permission.clone()),
            HeldRequest::Question(question) => AgentEvent::QuestionAsked(question.clone()),
        };
        self.state.lock().held.push(Held { request, reply });
        self.emit(event);
    }

    /// Takes the held request `id`, so exactly one caller replies to it.
    pub(super) fn take_held(&self, id: &str) -> Option<Held> {
        let mut state = self.state.lock();
        let index = state.held.iter().position(|held| held.request.id() == id)?;
        Some(state.held.remove(index))
    }
}

pub(super) fn claude_command(
    directory: &Path,
    session_id: &str,
    resume: bool,
    setup: &SessionSetup,
    offer: &ModeOffer,
    own_tools: bool,
) -> Command {
    let mut command = host::process::command("claude");
    command
        .current_dir(directory)
        .arg("--output-format")
        .arg("stream-json")
        .arg("--verbose")
        .arg("--input-format")
        .arg("stream-json")
        .arg("--include-partial-messages")
        // Subagent text and tool frames arrive tagged with their parent
        // tool use, so the mapper can route them to the subagent's
        // activity instead of the main transcript.
        .arg("--forward-subagent-text")
        .arg("--permission-prompt-tool")
        .arg("stdio")
        .arg("--permission-mode")
        .arg(
            setup
                .mode
                .as_deref()
                .filter(|mode| offer.has(mode))
                .unwrap_or("default"),
        );
    if offer.needs_allow_all_flag() {
        command.arg("--allow-dangerously-skip-permissions");
    }
    // "default" is the picker's name for no choice, not a model.
    if let Some(model) = &setup.model
        && !model.model_id.is_empty()
        && model.model_id != "default"
    {
        command.arg("--model").arg(&model.model_id);
    }
    if let Some(effort) = setup.effort.as_deref().filter(|effort| !effort.is_empty()) {
        command.arg("--effort").arg(effort);
    }
    if own_tools {
        // "sdk" is a server that answers over this same pipe.
        let servers = json!({ "mcpServers": {
            tools::SERVER: { "type": "sdk", "name": tools::SERVER }
        }});
        command.arg("--mcp-config").arg(servers.to_string());
    }
    if resume {
        command.arg(format!("--resume={session_id}"));
    } else {
        command.arg(format!("--session-id={session_id}"));
    }
    command
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub(super) fn new_session_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let mixed = nanos ^ (nanos.rotate_left(37)) ^ ((count as u128) << 96) ^ (pid << 32);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&mixed.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

/// Ends the process of a session that has nothing running.
pub(super) fn stop_session(session: &SessionShared) {
    stop(session, |child| {
        let _ = child.kill();
        let _ = child.wait();
    });
}

/// Ends the process of a session and the commands it runs, which would go on
/// without it.
pub(super) fn end_session(session: &SessionShared) {
    stop(session, host::process::kill_tree);
}

fn stop(session: &SessionShared, end: impl FnOnce(&mut Child)) {
    let (child, waiters) = {
        let mut state = session.state.lock();
        state.alive = false;
        let waiters: Vec<_> = state.pending_outgoing.drain().collect();
        (state.child.take(), waiters)
    };
    // The process goes first: a write stuck on its full pipe fails then,
    // and only then is the writer free to be taken.
    if let Some(mut child) = child {
        end(&mut child);
    }
    session.writer.lock().take();
    for (_, waiter) in waiters {
        let _ = waiter.send(Err("Claude Code session stopped".to_string()));
    }
}

pub(super) fn write_session_json(
    session: &SessionShared,
    value: &Value,
) -> Result<(), HarnessError> {
    let mut line = serde_json::to_string(value)
        .map_err(|error| HarnessError::BadResponse(error.to_string()))?;
    line.push('\n');
    let mut writer = session.writer.lock();
    let Some(writer) = writer.as_mut() else {
        return Err(HarnessError::Unreachable(
            "Claude Code stdin is closed".to_string(),
        ));
    };
    writer
        .write_all(line.as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|error| HarnessError::Unreachable(format!("failed to write to claude: {error}")))
}

pub(super) fn control_request(
    session: &SessionShared,
    request: Value,
    timeout: Duration,
) -> Result<Value, HarnessError> {
    let (request_id, reply_rx) = {
        let mut state = session.state.lock();
        if !state.alive {
            return Err(HarnessError::Unreachable(
                "Claude Code session is not running".to_string(),
            ));
        }
        state.next_request += 1;
        let request_id = format!("req_{}_{}", short_id(&session.id), state.next_request);
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
        state.pending_outgoing.insert(request_id.clone(), reply_tx);
        (request_id, reply_rx)
    };
    let envelope = json!({
        "type": "control_request",
        "request_id": request_id,
        "request": request
    });
    if let Err(error) = write_session_json(session, &envelope) {
        session.state.lock().pending_outgoing.remove(&request_id);
        return Err(error);
    }
    match reply_rx.recv_timeout(timeout) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(HarnessError::BadResponse(format!(
            "Claude control request failed: {error}"
        ))),
        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
            session.state.lock().pending_outgoing.remove(&request_id);
            Err(HarnessError::Unreachable(
                "timed out waiting for Claude Code".to_string(),
            ))
        }
        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => Err(HarnessError::Unreachable(
            "Claude Code connection closed".to_string(),
        )),
    }
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

pub(super) fn send_control_success(
    session: &SessionShared,
    request_id: &str,
    response_data: Value,
) -> Result<(), HarnessError> {
    write_session_json(
        session,
        &json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response_data
            }
        }),
    )
}

fn send_control_error(session: &SessionShared, request_id: &str, error: &str) {
    let _ = write_session_json(
        session,
        &json!({
            "type": "control_response",
            "response": {
                "subtype": "error",
                "request_id": request_id,
                "error": error
            }
        }),
    );
}

/// Says a held request is over, and what the session does next: wait on the
/// next one, or carry on.
pub(super) fn settle(session: &SessionShared, request: &HeldRequest) {
    let id = request.id().to_string();
    session.emit(match request {
        HeldRequest::Permission(_) => AgentEvent::PermissionSettled { id },
        HeldRequest::Question(_) => AgentEvent::QuestionSettled { id },
    });
}

pub(super) fn run_stderr_reader(stderr: ChildStderr, session: Arc<SessionShared>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        let mut state = session.state.lock();
        state.last_stderr.push_back(line);
        while state.last_stderr.len() > 20 {
            state.last_stderr.pop_front();
        }
    }
}

pub(super) fn run_session_reader(stdout: ChildStdout, session: Arc<SessionShared>) {
    let reader = BufReader::new(stdout);
    let mut mapper = StreamMapper::new();
    for line in reader.lines() {
        if !session.state.lock().alive {
            return;
        }
        let Ok(line) = line else {
            break;
        };
        let Some(message) = parse_line(&line) else {
            continue;
        };
        handle_session_message(&message, &session, &mut mapper);
    }
    let (announce, child, waiters) = {
        let mut state = session.state.lock();
        let announce = state.alive && state.ready;
        state.alive = false;
        state.status = SessionLiveStatus::Idle;
        state.held.clear();
        let waiters: Vec<_> = state.pending_outgoing.drain().collect();
        (announce, state.child.take(), waiters)
    };
    for (_, waiter) in waiters {
        let _ = waiter.send(Err("Claude Code process closed".to_string()));
    }
    session.writer.lock().take();
    // Its output is closed, so nothing it could still do is of use.
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    if !announce {
        return;
    }
    let text = match session.last_stderr() {
        Some(line) => format!("Claude Code stopped: {line}"),
        None => "Claude Code stopped".to_string(),
    };
    host::log::warn("claude", &text);
    session.emit(AgentEvent::SessionLost(AgentError::new(
        ErrorCategory::Connection,
        text,
    )));
}

fn handle_session_message(
    message: &Value,
    session: &Arc<SessionShared>,
    mapper: &mut StreamMapper,
) {
    match text_of(message.get("type")) {
        Some("control_response") => handle_control_response(message, session),
        Some("control_request") => handle_cli_control_request(message, session),
        Some("control_cancel_request") => handle_control_cancel(message, session),
        kind => {
            if kind == Some("assistant") && plans_ahead(message) {
                session.state.lock().planned = true;
            }
            if kind == Some("result") && session.interrupt_requested.swap(false, Ordering::Relaxed)
            {
                mapper.mark_interrupted();
            }
            for event in mapper.map(message) {
                if update_session_state(session, &event) {
                    session.emit(event);
                }
            }
        }
    }
}

/// Whether the agent, in this message, uses a tool that acts again later: a
/// wake-up, a schedule, a watch. They live in the process and end with it.
fn plans_ahead(message: &Value) -> bool {
    const PLANNING: [&str; 3] = ["ScheduleWakeup", "CronCreate", "Monitor"];
    message
        .pointer("/message/content")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            blocks.iter().any(|block| {
                text_of(block.get("type")) == Some("tool_use")
                    && text_of(block.get("name")).is_some_and(|name| PLANNING.contains(&name))
            })
        })
}

/// Keeps the session's own state in step with `event`. False when the event
/// says nothing new and need not be passed on.
fn update_session_state(session: &SessionShared, event: &AgentEvent) -> bool {
    let mut state = session.state.lock();
    match event {
        AgentEvent::TurnStarted => state.status = SessionLiveStatus::Running,
        event
            if event.is_answer() && matches!(state.status, SessionLiveStatus::Retrying { .. }) =>
        {
            state.status = SessionLiveStatus::Running;
        }
        AgentEvent::StatusChanged(status) => state.status = status.clone(),
        AgentEvent::TurnCompleted(_) => {
            state.status = SessionLiveStatus::Idle;
            state.held.clear();
        }
        AgentEvent::ModeChanged { mode } => {
            if state.setup.mode.as_ref() == Some(mode) {
                return false;
            }
            state.setup.mode = Some(mode.clone());
        }
        _ => {}
    }
    true
}

fn handle_control_response(message: &Value, session: &SessionShared) {
    let response = message.get("response").unwrap_or(&Value::Null);
    let Some(request_id) = text_of(response.get("request_id")) else {
        return;
    };
    let sender = session.state.lock().pending_outgoing.remove(request_id);
    let Some(sender) = sender else {
        return;
    };
    if text_of(response.get("subtype")) == Some("error") {
        let error = text_of(response.get("error"))
            .unwrap_or("unknown error")
            .to_string();
        let _ = sender.send(Err(error));
    } else {
        let result = response
            .get("response")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let _ = sender.send(Ok(result));
    }
}

fn handle_cli_control_request(message: &Value, session: &Arc<SessionShared>) {
    let request_id = text_of(message.get("request_id"))
        .unwrap_or_default()
        .to_string();
    let request = message.get("request").unwrap_or(&Value::Null);
    match text_of(request.get("subtype")).unwrap_or_default() {
        "can_use_tool" => {
            let tool_name = text_of(request.get("tool_name"))
                .unwrap_or("tool")
                .to_string();
            let original_input = request.get("input").cloned().unwrap_or(Value::Null);
            if tool_name == "AskUserQuestion" {
                let question = question_from_ask_user_question(&request_id, request);
                let original_questions = original_input
                    .get("questions")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                session.hold(
                    HeldRequest::Question(question),
                    HeldReply::Question { original_questions },
                );
            } else if let Some(tools) = session.tools.clone()
                && let Some(tool) = tools::own_tool(&tool_name).map(str::to_string)
            {
                in_background(session, move |session| {
                    ask_for_own_tool(session, &*tools, request_id, tool, original_input);
                });
            } else {
                let permission = permission_from_can_use_tool(&request_id, request);
                let suggestions = request
                    .get("permission_suggestions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                session.hold(
                    HeldRequest::Permission(permission),
                    HeldReply::Permission {
                        original_input,
                        suggestions,
                    },
                );
            }
        }
        "mcp_message" if text_of(request.get("server_name")) == Some(tools::SERVER) => {
            let Some(tools) = session.tools.clone() else {
                send_control_error(session, &request_id, "openAE offers no tools here");
                return;
            };
            let message = request.get("message").cloned().unwrap_or(Value::Null);
            in_background(session, move |session| {
                let reply = tools::mcp_reply(&*tools, &session.id, &message);
                let _ =
                    send_control_success(session, &request_id, json!({ "mcp_response": reply }));
            });
        }
        "hook_callback" | "mcp_message" => {
            send_control_error(session, &request_id, "openAE does not handle this request");
        }
        other => {
            send_control_error(
                session,
                &request_id,
                &format!("unsupported control request: {other}"),
            );
        }
    }
}

/// Runs `work` away from the thread that reads what Claude says: a tool may
/// take minutes, and Claude goes on talking meanwhile.
fn in_background(session: &Arc<SessionShared>, work: impl FnOnce(&SessionShared) + Send + 'static) {
    let session = session.clone();
    let started = std::thread::Builder::new()
        .name("openae-agent-tool".to_string())
        .spawn(move || work(&session));
    if let Err(error) = started {
        host::log::error("tools", format_args!("couldn't start a thread: {error}"));
    }
}

/// Claude's permission mode wants a yes before one of openAE's own tools
/// runs: given at once for what touches nothing of the user's, and theirs to
/// give for the rest.
fn ask_for_own_tool(
    session: &SessionShared,
    toolbox: &dyn Toolbox,
    request_id: String,
    tool: String,
    input: Value,
) {
    let answer = match toolbox.consent(&session.id, &tool, &input) {
        Consent::Free => json!({ "behavior": "allow", "updatedInput": input }),
        Consent::Refused(why) => json!({ "behavior": "deny", "message": why }),
        Consent::Ask { title, detail } => {
            let permission = PermissionRequest {
                id: request_id,
                action: tools::full_name(&tool),
                title,
                resources: detail,
            };
            session.hold(
                HeldRequest::Permission(permission),
                HeldReply::OwnTool { tool, input },
            );
            return;
        }
    };
    let _ = send_control_success(session, &request_id, answer);
}

fn handle_control_cancel(message: &Value, session: &SessionShared) {
    let Some(request_id) = text_of(message.get("request_id")) else {
        return;
    };
    if let Some(held) = session.take_held(request_id) {
        settle(session, &held.request);
    }
}
