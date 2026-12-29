//! One `Antigravity agent stdio` process: ACP transport, session state and the
//! process lifecycle helpers.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use crossbeam_channel::Sender;
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::events::{
    AgentError, AgentEvent, AgentKindRef, Catalog, ErrorCategory, HeldRequest, ModelEfforts,
    PermissionRequest, Question, SessionRef, SessionUpdate,
};
use crate::harness::{HarnessError, SessionSetup};

use super::data::{parse_effort_option, parse_model_option, parse_modes};
use super::events::{handle_extension_update, handle_server_request, handle_session_update};
use super::wire::{compact, parse_line, truncate};

const RPC_TIMEOUT: Duration = Duration::from_secs(120);

/// One failed JSON-RPC exchange.
#[derive(Debug)]
pub(super) enum RpcError {
    Response {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    Transport(String),
    Timeout,
}

impl RpcError {
    pub(super) fn into_harness(self) -> HarnessError {
        match self {
            Self::Response {
                code,
                message,
                data,
            } => {
                let detail = match data {
                    Some(data) if !data.is_null() => {
                        format!("{message} ({})", truncate(&compact(&data), 240))
                    }
                    _ => message,
                };
                let lower = detail.to_ascii_lowercase();
                if code == -32000
                    || lower.contains("authentication required")
                    || lower.contains("not signed in")
                {
                    return HarnessError::Failed(
                        "Antigravity isn't signed in. Run `agy` once to sign in, then try again."
                            .to_string(),
                    );
                }
                if code == -32002 || lower.contains("session not found") {
                    return HarnessError::Failed(format!(
                        "Antigravity no longer has this session: {detail}"
                    ));
                }
                HarnessError::BadResponse(format!("Antigravity error {code}: {detail}"))
            }
            Self::Transport(message) => HarnessError::Unreachable(message),
            Self::Timeout => {
                HarnessError::Unreachable("timed out waiting for Antigravity to answer".to_string())
            }
        }
    }
}

/// The kind of stream currently open for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamKind {
    Text,
    Thinking,
}

/// One server-initiated request waiting for the user.
#[derive(Debug)]
pub(super) enum PendingReply {
    Permission {
        rpc_id: Value,
        request: PermissionRequest,
        options: Vec<PermissionOption>,
        plan: bool,
    },
    Question {
        rpc_id: Value,
        question: Question,
        /// Field key -> original question text for the `answers` object.
        keys: Vec<(String, String)>,
        /// For ACP `elicitation/create`, the schema properties used to shape
        /// the accepted `content` object back to the right JSON types.
        elicitation: Option<Value>,
    },
}

impl PendingReply {
    pub(super) fn held(&self) -> HeldRequest {
        match self {
            Self::Permission { request, .. } => HeldRequest::Permission(request.clone()),
            Self::Question { question, .. } => HeldRequest::Question(question.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct PermissionOption {
    pub(super) id: String,
    pub(super) kind: String,
}

pub(super) struct SessionState {
    pub(super) alive: bool,
    pub(super) directory: PathBuf,
    pub(super) setup: SessionSetup,
    pub(super) streaming: Option<StreamKind>,
    pub(super) prompt_active: bool,
    pub(super) pending: Vec<(String, PendingReply)>,
    pub(super) next_request: u64,
    pub(super) replay: Vec<Value>,
    pub(super) loading_replay: bool,
    pub(super) last_stderr: VecDeque<String>,
    pub(super) model: Option<String>,
    pub(super) mode: Option<String>,
    /// Effort levels the session reported for `effort_model`, if any.
    pub(super) effort_levels: Vec<String>,
    pub(super) effort_model: Option<String>,
    /// A session created with config options the store has not seen yet.
    pub(super) catalog_pending: bool,
    /// The last title reported, so duplicate provider notifications do not
    /// trigger another session-list read.
    pub(super) reported_title: Option<String>,
}

impl SessionState {
    pub(super) fn offers_effort(&self, effort: &str) -> bool {
        self.effort_model == self.model && self.effort_levels.iter().any(|level| level == effort)
    }
}

/// What the harness and its live sessions know about provider options.
#[derive(Default)]
pub(super) struct CatalogState {
    pub(super) catalog: Option<Catalog>,
    /// Effort levels reported by ACP session config options, by model id.
    pub(super) learned_efforts: HashMap<String, ModelEfforts>,
    /// Official modes reported by ACP (`modes.availableModes`), plus Full access.
    pub(super) modes: Option<Vec<AgentKindRef>>,
    /// The official mode ACP reported as this provider\x27s default (`currentModeId`).
    pub(super) default_agent: Option<String>,
}

/// One `Antigravity agent stdio` process and the session it runs.
pub(super) struct Session {
    pub(super) id: Mutex<String>,
    pub(super) writer: Mutex<Option<Box<dyn Write + Send>>>,
    pub(super) child: Mutex<Option<Child>>,
    pub(super) pending: Mutex<HashMap<i64, Sender<Result<Value, RpcError>>>>,
    pub(super) next_id: AtomicI64,
    pub(super) state: Mutex<SessionState>,
    pub(super) catalog: Arc<Mutex<CatalogState>>,
    pub(super) tx: Sender<SessionUpdate>,
    pub(super) stop: std::sync::atomic::AtomicBool,
}

impl Session {
    pub(super) fn id(&self) -> String {
        self.id.lock().clone()
    }

    pub(super) fn send_message(&self, message: &Value) -> Result<(), HarnessError> {
        let mut guard = self.writer.lock();
        let Some(writer) = guard.as_mut() else {
            return Err(HarnessError::Unreachable(
                "Antigravity's input is closed".to_string(),
            ));
        };
        let mut line = serde_json::to_string(message)
            .map_err(|error| HarnessError::BadResponse(error.to_string()))?;
        line.push('\n');
        writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|error| {
                HarnessError::Unreachable(format!("failed to write to Antigravity: {error}"))
            })
    }

    pub(super) fn notify(&self, method: &str, params: Value) -> Result<(), HarnessError> {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    pub(super) fn respond(&self, rpc_id: &Value, result: Value) -> Result<(), HarnessError> {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": result,
        }))
    }

    pub(super) fn respond_error(&self, rpc_id: &Value, code: i64, message: &str) {
        let _ = self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": { "code": code, "message": message },
        }));
    }

    pub(super) fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = crossbeam_channel::bounded(1);
        self.pending.lock().insert(id, sender);
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(error) = self.send_message(&message) {
            self.pending.lock().remove(&id);
            return Err(RpcError::Transport(error.to_string()));
        }
        match receiver.recv_timeout(timeout) {
            Ok(result) => result,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                self.pending.lock().remove(&id);
                Err(RpcError::Timeout)
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => Err(RpcError::Transport(
                "Antigravity's connection closed".to_string(),
            )),
        }
    }

    pub(super) fn emit(&self, event: AgentEvent) {
        let _ = self.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: self.id(),
            },
            event,
        });
    }

    /// Closes the currently streamed reply or thought block, if any.
    pub(super) fn close_stream(&self, state: &mut SessionState) {
        match state.streaming.take() {
            Some(StreamKind::Text) => self.emit(AgentEvent::TextEnded),
            Some(StreamKind::Thinking) => self.emit(AgentEvent::ThinkingEnded),
            None => {}
        }
    }

    pub(super) fn stop(&self) {
        if self.stop.swap(true, Ordering::Relaxed) {
            return;
        }
        self.writer.lock().take();
        let child = self.child.lock().take();
        if let Some(mut child) = child {
            host::process::kill_tree(&mut child);
        }
    }

    pub(super) fn note_title(&self, state: &mut SessionState, title: String) {
        if title.is_empty() || state.reported_title.as_deref() == Some(title.as_str()) {
            return;
        }
        state.reported_title = Some(title.clone());
        self.emit(AgentEvent::TitleChanged { title });
    }

    /// Reads the ACP `configOptions` a `session/new`, `session/load` or
    /// `config_option_update` carries: the base model and its `thought_level`
    /// effort options. Returns whether the catalog changed.
    pub(super) fn apply_config_options(&self, state: &mut SessionState, config: &Value) -> bool {
        let Some(options) = config
            .get("configOptions")
            .or_else(|| config.get("config_options"))
            .and_then(Value::as_array)
        else {
            return false;
        };
        let model = parse_model_option(options)
            .or_else(|| {
                config
                    .pointer("/models/currentModelId")
                    .and_then(Value::as_str)
                    .map(|id| super::data::base_model_id(id).to_string())
            })
            .or_else(|| state.model.clone())
            .or_else(|| {
                self.catalog
                    .lock()
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.default_model.as_ref())
                    .map(|model| model.model_id.clone())
            });
        let Some(model) = model else {
            return false;
        };
        state.model = Some(model.clone());
        let mut catalog = self.catalog.lock();
        let previous = catalog.learned_efforts.get(&model).cloned();
        let mut learned = parse_effort_option(options, &model);
        if let (Some(previous), Some(new)) = (previous.as_ref(), learned.as_mut())
            && let Some(default) = previous
                .default
                .clone()
                .filter(|default| new.levels.iter().any(|level| level == default))
        {
            new.default = Some(default);
        }
        let current = match learned {
            Some(efforts) => {
                catalog
                    .learned_efforts
                    .insert(model.clone(), efforts.clone());
                Some(efforts)
            }
            None => {
                catalog.learned_efforts.remove(&model);
                None
            }
        };
        if let Some(found) = catalog.catalog.as_mut() {
            found
                .efforts
                .retain(|efforts| !(efforts.provider_id == "google" && efforts.model_id == model));
            if let Some(efforts) = current.clone() {
                found.efforts.push(efforts);
            }
        }
        state.effort_levels = current
            .as_ref()
            .map(|efforts| efforts.levels.clone())
            .unwrap_or_default();
        state.effort_model = Some(model);
        previous != current
    }

    /// Reads the official `modes` object from `session/new`, `session/load` or
    /// an update. Updates the catalog's selectable modes (and, on session
    /// open, the reported default mode). Returns whether the catalog changed.
    pub(super) fn apply_modes(
        &self,
        state: &mut SessionState,
        config: &Value,
        update_default: bool,
    ) -> bool {
        let Some(modes) = config.get("modes") else {
            return false;
        };
        let Some((parsed, current)) = parse_modes(modes) else {
            return false;
        };
        if state.mode.as_deref() != Some("full") {
            state.mode = Some(current.clone());
        }
        let mut catalog = self.catalog.lock();
        let previous_modes = catalog.modes.clone();
        let previous_default = catalog.default_agent.clone();
        catalog.modes = Some(parsed.clone());
        if update_default {
            catalog.default_agent = Some(current.clone());
        }
        if let Some(found) = catalog.catalog.as_mut() {
            found.agents = parsed;
            if update_default {
                found.default_agent = Some(current);
            }
        }
        previous_modes != catalog.modes || previous_default != catalog.default_agent
    }

    /// Applies a session's `current_mode_update`. This is per-session state,
    /// not the provider's default for new chats; while openAE's local Full
    /// access is active the server's underlying mode is not shown as full.
    pub(super) fn apply_current_mode(&self, state: &mut SessionState, mode: &str) -> bool {
        if mode.trim().is_empty() || mode == "full" {
            return false;
        }
        if state.mode.as_deref() != Some("full") {
            state.mode = Some(mode.to_string());
        }
        false
    }
}

pub(super) fn set_effort_live(
    session: &Session,
    session_id: &str,
    effort: &str,
) -> Result<Value, HarnessError> {
    session
        .request(
            "session/set_config_option",
            json!({
                "sessionId": session_id,
                "configId": "thought_level",
                "value": effort,
            }),
            RPC_TIMEOUT,
        )
        .map_err(RpcError::into_harness)
}

pub(super) fn set_mode_live(
    session: &Session,
    session_id: &str,
    mode: &str,
) -> Result<Value, HarnessError> {
    session
        .request(
            "session/set_mode",
            json!({ "sessionId": session_id, "modeId": mode }),
            RPC_TIMEOUT,
        )
        .map_err(RpcError::into_harness)
}

pub(super) fn run_stderr(stderr: std::process::ChildStderr, session: Arc<Session>) {
    for line in BufReader::new(stderr).lines() {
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

pub(super) fn run_reader(stdout: std::process::ChildStdout, session: Arc<Session>) {
    for line in BufReader::new(stdout).lines() {
        if session.stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(line) = line else {
            break;
        };
        let Some(message) = parse_line(&line) else {
            continue;
        };
        handle_message(&message, &session);
    }
    if session.stop.swap(true, Ordering::Relaxed) {
        return;
    }
    session.writer.lock().take();
    let waiters: Vec<_> = session
        .pending
        .lock()
        .drain()
        .map(|(_, sender)| sender)
        .collect();
    for waiter in waiters {
        let _ = waiter.send(Err(RpcError::Transport(
            "the Antigravity process closed its output".to_string(),
        )));
    }
    let last = {
        let mut state = session.state.lock();
        state.alive = false;
        state.prompt_active = false;
        state.pending.clear();
        state
            .last_stderr
            .iter()
            .rev()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
            .map(|line| truncate(line, 200))
    };
    let text = last.map_or_else(
        || "Antigravity stopped".to_string(),
        |line| format!("Antigravity stopped: {line}"),
    );
    host::log::warn("antigravity", &text);
    session.emit(AgentEvent::SessionLost(AgentError::new(
        ErrorCategory::Connection,
        text,
    )));
}

pub(super) fn handle_message(message: &Value, session: &Arc<Session>) {
    let method = message.get("method").and_then(Value::as_str);
    if let Some(id) = message.get("id") {
        match method {
            Some(method) => handle_server_request(
                id,
                method,
                message.get("params").unwrap_or(&Value::Null),
                session,
            ),
            None => handle_response(id, message, session),
        }
        return;
    }
    let Some(method) = method else {
        return;
    };
    let params = message.get("params").unwrap_or(&Value::Null);
    match method {
        "session/update" => handle_session_update(params, session),
        _ => {
            if method
                .strip_prefix('_')
                .is_some_and(|inner| inner.starts_with("antigravity/"))
            {
                handle_extension_update(params, session);
            }
        }
    }
}

pub(super) fn handle_response(id: &Value, message: &Value, session: &Arc<Session>) {
    let Some(id) = id.as_i64() else {
        return;
    };
    let Some(sender) = session.pending.lock().remove(&id) else {
        return;
    };
    if let Some(error) = message.get("error") {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Antigravity reported an error")
            .to_string();
        let data = error.get("data").cloned();
        let _ = sender.send(Err(RpcError::Response {
            code,
            message,
            data,
        }));
    } else {
        let _ = sender.send(Ok(message.get("result").cloned().unwrap_or(Value::Null)));
    }
}
