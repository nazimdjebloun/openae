//! The Grok Build adapter: drives `grok agent stdio` over the Agent Client
//! Protocol (ACP), newline-delimited JSON-RPC on stdin/stdout.
//!
//! Each openAE session owns one isolated `grok --no-auto-update agent
//! --no-leader stdio` process. Grok keeps its sessions on disk, so closing or
//! restarting a process loses nothing; [`GrokHarness::attach`] loads the same
//! session again and its replayed updates reconstruct the transcript.
//!
//! Grok has two independent axes: the agent/session mode (`Agent`, `Plan`,
//! `Ask`) and the permission mode (`Ask`, `Auto`, `Always approve`). The
//! former uses `session/set_mode`; the latter is set with `_meta.yoloMode` /
//! `_meta.autoMode` on `session/new` and `session/load`, and changed live with
//! the `x.ai/yolo_mode_changed` extension notification. One process per chat
//! keeps that notification scoped to the chat being changed.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use crate::aside::GiveUp;
use crate::events::{
    AgentError, AgentEvent, AgentKindRef, Catalog, ErrorCategory, FormValue, HeldRequest,
    ModeAccess, ModelEfforts, ModelRef, PermissionDecision, PermissionRequest, Question,
    QuestionField, SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate, TranscriptEntry,
    TurnOutcome, classify_error,
};
use crate::harness::{Capabilities, Harness, HarnessError, SessionSetup};

mod own_tools;
use own_tools::OwnTools;
pub use own_tools::run_mcp_bridge;

/// How long a normal request waits for Grok's answer.
const RPC_TIMEOUT: Duration = Duration::from_secs(120);
/// How long one prompt turn may take.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
/// Program name of the installed Grok CLI.
const PROGRAM: &str = "grok";

/// One failed JSON-RPC exchange.
#[derive(Debug)]
enum RpcError {
    Response {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    Transport(String),
    Timeout,
}

impl RpcError {
    fn into_harness(self) -> HarnessError {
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
                HarnessError::BadResponse(format!("Grok error {code}: {detail}"))
            }
            Self::Transport(message) => HarnessError::Unreachable(message),
            Self::Timeout => {
                HarnessError::Unreachable("timed out waiting for Grok to answer".to_string())
            }
        }
    }
}

/// The kind of stream currently open for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamKind {
    Text,
    Thinking,
}

/// One server-initiated request waiting for the user.
#[derive(Debug)]
enum PendingReply {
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
    },
}

impl PendingReply {
    fn held(&self) -> HeldRequest {
        match self {
            Self::Permission { request, .. } => HeldRequest::Permission(request.clone()),
            Self::Question { question, .. } => HeldRequest::Question(question.clone()),
        }
    }
}

#[derive(Debug, Clone)]
struct PermissionOption {
    id: String,
    kind: String,
}

struct SessionState {
    alive: bool,
    directory: PathBuf,
    setup: SessionSetup,
    streaming: Option<StreamKind>,
    prompt_active: bool,
    pending: Vec<(String, PendingReply)>,
    next_request: u64,
    replay: Vec<Value>,
    loading_replay: bool,
    last_stderr: VecDeque<String>,
    model: Option<String>,
    mode: Option<String>,
    permission: Option<String>,
    /// Effort levels the session reported for `effort_model`, if any.
    effort_levels: Vec<String>,
    effort_model: Option<String>,
    /// A session created with config options the store has not seen yet.
    catalog_pending: bool,
    /// The last title reported, so duplicate provider notifications do not
    /// trigger another session-list read.
    reported_title: Option<String>,
}

impl SessionState {
    fn offers_effort(&self, effort: &str) -> bool {
        self.effort_model == self.model && self.effort_levels.iter().any(|level| level == effort)
    }
}

/// What the harness and its live sessions know about provider options.
#[derive(Default)]
struct CatalogState {
    catalog: Option<Catalog>,
    /// Effort levels reported by ACP session config options, by model id.
    learned_efforts: HashMap<String, ModelEfforts>,
}

/// One `grok agent stdio` process and the session it runs.
struct Session {
    id: Mutex<String>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    child: Mutex<Option<Child>>,
    pending: Mutex<HashMap<i64, Sender<Result<Value, RpcError>>>>,
    next_id: AtomicI64,
    state: Mutex<SessionState>,
    catalog: Arc<Mutex<CatalogState>>,
    tx: Sender<SessionUpdate>,
    stop: std::sync::atomic::AtomicBool,
}

impl Session {
    fn id(&self) -> String {
        self.id.lock().clone()
    }

    fn send_message(&self, message: &Value) -> Result<(), HarnessError> {
        let mut guard = self.writer.lock();
        let Some(writer) = guard.as_mut() else {
            return Err(HarnessError::Unreachable(
                "Grok's input is closed".to_string(),
            ));
        };
        let mut line = serde_json::to_string(message)
            .map_err(|error| HarnessError::BadResponse(error.to_string()))?;
        line.push('\n');
        writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|error| HarnessError::Unreachable(format!("failed to write to Grok: {error}")))
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), HarnessError> {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn notify_extension(&self, method: &str, params: Value) -> Result<(), HarnessError> {
        self.notify(&format!("_{method}"), params)
    }

    fn request_extension(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        self.request(&format!("_{method}"), params, timeout)
    }

    fn respond(&self, rpc_id: &Value, result: Value) -> Result<(), HarnessError> {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": result,
        }))
    }

    fn respond_error(&self, rpc_id: &Value, code: i64, message: &str) {
        let _ = self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": { "code": code, "message": message },
        }));
    }

    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, RpcError> {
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
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err(RpcError::Transport("Grok's connection closed".to_string()))
            }
        }
    }

    fn emit(&self, event: AgentEvent) {
        let _ = self.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: self.id(),
            },
            event,
        });
    }

    /// Closes the currently streamed reply or thought block, if any.
    fn close_stream(&self, state: &mut SessionState) {
        match state.streaming.take() {
            Some(StreamKind::Text) => self.emit(AgentEvent::TextEnded),
            Some(StreamKind::Thinking) => self.emit(AgentEvent::ThinkingEnded),
            None => {}
        }
    }

    fn stop(&self) {
        if self.stop.swap(true, Ordering::Relaxed) {
            return;
        }
        self.writer.lock().take();
        let child = self.child.lock().take();
        if let Some(mut child) = child {
            host::process::kill_tree(&mut child);
        }
    }

    fn note_title(&self, state: &mut SessionState, title: String) {
        if title.is_empty() || state.reported_title.as_deref() == Some(title.as_str()) {
            return;
        }
        state.reported_title = Some(title.clone());
        self.emit(AgentEvent::TitleChanged { title });
    }

    /// Reads the ACP `configOptions` a `session/new`, `session/load` or
    /// `config_option_update` carries. Only a provider-advertised
    /// `reasoning_effort` option enables effort selection; without one the
    /// session keeps Grok's default. Returns whether the catalog changed.
    fn apply_config_options(&self, state: &mut SessionState, config: &Value) -> bool {
        let Some(options) = config
            .get("configOptions")
            .or_else(|| config.get("config_options"))
            .and_then(Value::as_array)
        else {
            return false;
        };
        let model = config
            .pointer("/models/currentModelId")
            .and_then(Value::as_str)
            .map(str::to_owned)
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
                .retain(|efforts| !(efforts.provider_id == "xai" && efforts.model_id == model));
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
}

/// Reads a model's advertised reasoning-effort levels from ACP config
/// options. A model that does not advertise one has no entry.
fn parse_effort_option(options: &[Value], model_id: &str) -> Option<ModelEfforts> {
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

/// A connection to the local Grok CLI.
pub struct GrokHarness {
    tx: Sender<SessionUpdate>,
    rx: Receiver<SessionUpdate>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    directories: Mutex<HashMap<String, PathBuf>>,
    catalog: Arc<Mutex<CatalogState>>,
    tools: Option<Arc<OwnTools>>,
}

impl Drop for GrokHarness {
    fn drop(&mut self) {
        let sessions: Vec<_> = {
            let mut map = self.sessions.lock();
            map.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.stop();
        }
    }
}

impl GrokHarness {
    /// Checks that `grok` is on PATH and creates a lazy harness.
    pub fn start() -> Result<Self, HarnessError> {
        if host::process::find_program(PROGRAM).is_none() {
            return Err(HarnessError::Unreachable(
                "could not run `grok`: not found on PATH".to_string(),
            ));
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        Ok(Self {
            tx,
            rx,
            sessions: Mutex::new(HashMap::new()),
            directories: Mutex::new(HashMap::new()),
            catalog: Arc::new(Mutex::new(CatalogState::default())),
            tools: None,
        })
    }

    /// Offers openAE's own tools to sessions started from now on.
    #[must_use]
    pub fn with_tools(mut self, tools: Arc<dyn crate::tools::Toolbox>) -> Self {
        self.tools = OwnTools::new(tools);
        if self.tools.is_none() {
            host::log::warn(
                "grok",
                "couldn't start openAE's local tool bridge; Grok chats run without openAE tools",
            );
        }
        self
    }

    fn tool_servers(&self, session: &Arc<Session>) -> Value {
        self.tools
            .as_ref()
            .map(|tools| {
                let (_, server) = tools.offer(session);
                json!([server])
            })
            .unwrap_or_else(|| json!([]))
    }

    /// Opens one Grok ACP process in `directory` and authenticates it.
    fn connect_process(
        &self,
        directory: &Path,
        tx: Sender<SessionUpdate>,
    ) -> Result<Arc<Session>, HarnessError> {
        let mut command = host::process::command(PROGRAM);
        command
            .args(["--no-auto-update", "agent", "--no-leader", "stdio"])
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| HarnessError::Unreachable(format!("failed to start grok: {error}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            host::process::kill_tree(&mut child);
            return Err(HarnessError::Unreachable(
                "grok opened no input or output".to_string(),
            ));
        };
        let stderr = child.stderr.take();
        let session = Arc::new(Session {
            id: Mutex::new(String::new()),
            writer: Mutex::new(Some(Box::new(stdin))),
            child: Mutex::new(Some(child)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            state: Mutex::new(SessionState {
                alive: true,
                directory: directory.to_path_buf(),
                setup: SessionSetup::default(),
                streaming: None,
                prompt_active: false,
                pending: Vec::new(),
                next_request: 0,
                replay: Vec::new(),
                loading_replay: false,
                last_stderr: VecDeque::new(),
                model: None,
                mode: None,
                permission: None,
                effort_levels: Vec::new(),
                effort_model: None,
                catalog_pending: false,
                reported_title: None,
            }),
            catalog: Arc::clone(&self.catalog),
            tx,
            stop: std::sync::atomic::AtomicBool::new(false),
        });
        if let Some(stderr) = stderr {
            let stderr_session = session.clone();
            let _ = std::thread::Builder::new()
                .name("openae-agent-grok-stderr".to_string())
                .spawn(move || run_stderr(stderr, stderr_session));
        }
        let reader_session = session.clone();
        let started = std::thread::Builder::new()
            .name("openae-agent-grok-reader".to_string())
            .spawn(move || run_reader(stdout, reader_session));
        if started.is_err() {
            session.stop();
            return Err(HarnessError::Unreachable(
                "failed to start the Grok reader thread".to_string(),
            ));
        }
        let init = session
            .request(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false
                    }
                }),
                RPC_TIMEOUT,
            )
            .map_err(|error| {
                session.stop();
                error.into_harness()
            })?;
        if let Err(error) = authenticate(&session, &init) {
            session.stop();
            return Err(error);
        }
        Ok(session)
    }

    fn session_shared(&self, session: &SessionRef) -> Result<Arc<Session>, HarnessError> {
        if let Some(found) = self
            .sessions
            .lock()
            .get(&session.provider_session_id)
            .cloned()
        {
            if found.state.lock().alive {
                return Ok(found);
            }
        }
        Err(HarnessError::BadResponse(format!(
            "Grok session {} is not attached",
            session.provider_session_id
        )))
    }

    fn catalog_from_cli(&self) -> Result<Catalog, HarnessError> {
        let output = host::process::command(PROGRAM)
            .args(["--no-auto-update", "models"])
            .output()
            .map_err(|error| {
                HarnessError::Unreachable(format!("could not run `grok models`: {error}"))
            })?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stderr);
            return Err(HarnessError::Failed(format!(
                "`grok models` failed: {}",
                truncate(text.trim(), 240)
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let (models, default_id) = parse_models(&text);
        if models.is_empty() {
            return Err(HarnessError::BadResponse(
                "Grok reported no models".to_string(),
            ));
        }
        let default_model = default_id
            .and_then(|id| models.iter().find(|model| model.model_id == id).cloned())
            .or_else(|| models.first().cloned());
        let mut state = self.catalog.lock();
        let efforts = state
            .learned_efforts
            .values()
            .filter(|efforts| {
                efforts.provider_id == "xai"
                    && models
                        .iter()
                        .any(|model| model.model_id == efforts.model_id)
            })
            .cloned()
            .collect();
        let catalog = Catalog {
            agents: grok_modes(),
            permissions: grok_permissions(),
            models,
            efforts,
            windows: Vec::new(),
            default_model,
        };
        state.catalog = Some(catalog.clone());
        Ok(catalog)
    }

    fn mode_meta(setup: &SessionSetup, session_id: Option<&str>) -> Value {
        let mut meta = Map::new();
        if let Some(session_id) = session_id {
            meta.insert("sessionId".to_string(), json!(session_id));
        }
        match setup.permission.as_deref() {
            Some("always-approve") => {
                meta.insert("yoloMode".to_string(), json!(true));
                meta.insert("autoMode".to_string(), json!(false));
            }
            Some("auto") => {
                meta.insert("yoloMode".to_string(), json!(false));
                meta.insert("autoMode".to_string(), json!(true));
            }
            Some("ask") => {
                meta.insert("yoloMode".to_string(), json!(false));
                meta.insert("autoMode".to_string(), json!(false));
            }
            _ => {
                // Nothing picked: start safe, never inheriting an auto or
                // always-approve default from the user's Grok config.
                meta.insert("yoloMode".to_string(), json!(false));
                meta.insert("autoMode".to_string(), json!(false));
            }
        }
        Value::Object(meta)
    }

    /// Applies the session's chosen modes and model. Returns whether the ACP
    /// response changed the catalog's effort options.
    fn apply_setup(
        &self,
        session: &Session,
        session_id: &str,
        setup: &SessionSetup,
        apply_permission: bool,
    ) -> Result<bool, HarnessError> {
        let mut catalog_changed = false;
        if let Some(mode) = &setup.mode
            && mode != "default"
        {
            session
                .request(
                    "session/set_mode",
                    json!({ "sessionId": session_id, "modeId": mode }),
                    RPC_TIMEOUT,
                )
                .map_err(RpcError::into_harness)?;
            session.state.lock().mode = Some(mode.clone());
        }
        if apply_permission {
            if let Some(permission) = &setup.permission {
                set_permission_live(session, session_id, permission)?;
            }
        }
        if let Some(model) = &setup.model {
            let needs_switch = session.state.lock().model.as_deref() != Some(&model.model_id);
            if needs_switch {
                let response = session
                    .request(
                        "session/set_model",
                        json!({ "sessionId": session_id, "modelId": model.model_id }),
                        RPC_TIMEOUT,
                    )
                    .map_err(RpcError::into_harness)?;
                let mut state = session.state.lock();
                state.model = Some(model.model_id.clone());
                state.effort_levels.clear();
                state.effort_model = None;
                catalog_changed |= session.apply_config_options(&mut state, &response);
            }
        }
        if let Some(effort) = &setup.effort {
            let offered = session.state.lock().offers_effort(effort);
            if offered {
                let response = set_effort_live(session, session_id, effort)?;
                let mut state = session.state.lock();
                catalog_changed |= session.apply_config_options(&mut state, &response);
            } else {
                host::log::info(
                    "grok",
                    format_args!(
                        "Grok did not offer reasoning effort {effort} for this model; using its default"
                    ),
                );
            }
        }
        Ok(catalog_changed)
    }

    fn remember_session(
        &self,
        session: &Arc<Session>,
        id: &str,
        directory: &Path,
        setup: &SessionSetup,
    ) {
        *session.id.lock() = id.to_string();
        session.state.lock().setup = setup.clone();
        session.state.lock().directory = directory.to_path_buf();
        self.directories
            .lock()
            .insert(id.to_string(), directory.to_path_buf());
        self.sessions.lock().insert(id.to_string(), session.clone());
    }
}

impl Harness for GrokHarness {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            model_select: true,
            agent_select: true,
            effort_select: true,
            thinking_stream: true,
            questions: true,
            permission_always: true,
            interrupt: true,
            session_discovery: true,
        }
    }

    fn events(&self) -> Receiver<SessionUpdate> {
        self.rx.clone()
    }

    fn catalog(&self, _directory: Option<&Path>) -> Result<Catalog, HarnessError> {
        {
            let state = self.catalog.lock();
            if let Some(catalog) = &state.catalog
                && !catalog.models.is_empty()
            {
                return Ok(catalog.clone());
            }
        }
        self.catalog_from_cli()
    }

    fn list_sessions(&self, directory: &Path) -> Result<Vec<SessionSummary>, HarnessError> {
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);
        let session = self.connect_process(directory, tx)?;
        let mut summaries = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let mut params = json!({ "cwd": directory.to_string_lossy() });
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let result = match session.request("session/list", params, RPC_TIMEOUT) {
                Ok(result) => result,
                Err(error) => {
                    session.stop();
                    return Err(error.into_harness());
                }
            };
            summaries.extend(parse_session_list(&result));
            match result.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }
        session.stop();
        Ok(summaries)
    }

    fn create_session(
        &self,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError> {
        let session = self.connect_process(directory, self.tx.clone())?;
        // A client-chosen UUID lets the MCP bridge know which session it
        // belongs to while `session/new` is still being set up.
        let id = new_uuid();
        *session.id.lock() = id.clone();
        session.state.lock().directory = directory.to_path_buf();
        let mut params = json!({
            "cwd": directory.to_string_lossy(),
            "mcpServers": self.tool_servers(&session),
        });
        let meta = Self::mode_meta(setup, Some(&id));
        if meta.as_object().is_some_and(|meta| !meta.is_empty()) {
            params["_meta"] = meta;
        }
        let response = match session.request("session/new", params, RPC_TIMEOUT) {
            Ok(response) => response,
            Err(error) => {
                session.stop();
                return Err(error.into_harness());
            }
        };
        let id = response
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or(id);
        {
            let mut state = session.state.lock();
            state.mode = response
                .pointer("/modes/currentModeId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            state.model = response
                .pointer("/models/currentModelId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            state.permission = setup.permission.clone();
            session.apply_config_options(&mut state, &response);
            // The store learns the session's options when the first prompt
            // goes out, once the session is linked to its conversation.
            state.catalog_pending = true;
        }
        if let Err(error) = self.apply_setup(&session, &id, setup, false) {
            session.stop();
            return Err(error);
        }
        self.remember_session(&session, &id, directory, setup);
        Ok(SessionRef {
            provider_session_id: id,
        })
    }

    fn attach(
        &self,
        session_ref: &SessionRef,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<(), HarnessError> {
        let id = session_ref.provider_session_id.as_str();
        if let Some(existing) = self.sessions.lock().get(id).cloned()
            && existing.state.lock().alive
        {
            return Ok(());
        }
        let session = self.connect_process(directory, self.tx.clone())?;
        *session.id.lock() = id.to_string();
        session.state.lock().directory = directory.to_path_buf();
        let mut params = json!({
            "sessionId": id,
            "cwd": directory.to_string_lossy(),
            "mcpServers": self.tool_servers(&session),
        });
        let meta = Self::mode_meta(setup, None);
        if meta.as_object().is_some_and(|meta| !meta.is_empty()) {
            params["_meta"] = meta;
        }
        {
            let mut state = session.state.lock();
            state.loading_replay = true;
            state.replay.clear();
        }
        let response = match session.request("session/load", params, RPC_TIMEOUT) {
            Ok(response) => response,
            Err(error) => {
                session.stop();
                return Err(error.into_harness());
            }
        };
        let config_reported =
            response.get("configOptions").is_some() || response.get("config_options").is_some();
        let mut catalog_changed = {
            let mut state = session.state.lock();
            state.loading_replay = false;
            state.mode = response
                .pointer("/modes/currentModeId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            state.model = response
                .pointer("/models/currentModelId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            state.permission = setup.permission.clone();
            session.apply_config_options(&mut state, &response)
        };
        match self.apply_setup(&session, id, setup, false) {
            Ok(changed) => catalog_changed |= changed,
            Err(error) => {
                session.stop();
                return Err(error);
            }
        }
        self.remember_session(&session, id, directory, setup);
        if config_reported || catalog_changed {
            session.emit(AgentEvent::CatalogChanged);
        }
        Ok(())
    }

    fn live_status(&self, session: &SessionRef) -> Result<SessionLiveStatus, HarnessError> {
        let session = self.session_shared(session)?;
        let state = session.state.lock();
        if let Some((_, reply)) = state.pending.first() {
            return Ok(reply.held().status());
        }
        if state.prompt_active {
            Ok(SessionLiveStatus::Running)
        } else {
            Ok(SessionLiveStatus::Idle)
        }
    }

    fn rest(&self, session: &SessionRef) {
        self.release(session);
    }

    fn release(&self, session: &SessionRef) {
        let id = &session.provider_session_id;
        let removable = self
            .sessions
            .lock()
            .get(id)
            .cloned()
            .is_some_and(|session| {
                let state = session.state.lock();
                !state.prompt_active && state.pending.is_empty()
            });
        if removable && let Some(session) = self.sessions.lock().remove(id) {
            session.stop();
        }
    }

    fn warm(&self, _session: &SessionRef) -> Result<(), HarnessError> {
        Ok(())
    }

    fn held_requests(&self, session: &SessionRef) -> Result<Vec<HeldRequest>, HarnessError> {
        let session = self.session_shared(session)?;
        let state = session.state.lock();
        Ok(state
            .pending
            .iter()
            .map(|(_, reply)| reply.held())
            .collect())
    }

    fn transcript(&self, session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError> {
        let session = self.session_shared(session)?;
        let replay = session.state.lock().replay.clone();
        Ok(transcript_from_updates(&replay))
    }

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        let id = session.id();
        let catalog_pending = {
            let mut state = session.state.lock();
            state.prompt_active = true;
            std::mem::take(&mut state.catalog_pending)
        };
        if catalog_pending {
            session.emit(AgentEvent::CatalogChanged);
        }
        session.emit(AgentEvent::TurnStarted);
        let session_clone = session.clone();
        let text = text.to_string();
        std::thread::Builder::new()
            .name("openae-agent-grok-prompt".to_string())
            .spawn(move || {
                let result = session_clone.request(
                    "session/prompt",
                    json!({
                        "sessionId": id,
                        "prompt": [{ "type": "text", "text": text }],
                    }),
                    PROMPT_TIMEOUT,
                );
                finish_prompt(&session_clone, result);
            })
            .map_err(|error| {
                session.state.lock().prompt_active = false;
                HarnessError::Unreachable(format!("failed to start Grok prompt thread: {error}"))
            })?;
        Ok(())
    }

    fn steer(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let live = self.session_shared(session)?;
        let id = live.id();
        let active = live.state.lock().prompt_active;
        if !active {
            return self.send(session, text);
        }
        live.request_extension(
            "x.ai/interject",
            json!({ "sessionId": id, "text": text }),
            RPC_TIMEOUT,
        )
        .map(|_| ())
        .map_err(RpcError::into_harness)
    }

    fn ask_aside(
        &self,
        session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
        prompt: &str,
        give_up: &GiveUp,
    ) -> Result<String, HarnessError> {
        // Grok's `/btw` answers from what the session already knows without
        // touching its history or letting it use tools.
        let live = self.session_shared(session)?;
        let timeout = give_up.left().max(Duration::from_secs(1));
        let answer = live
            .request_extension(
                "x.ai/btw",
                json!({ "sessionId": live.id(), "question": prompt }),
                timeout,
            )
            .map_err(RpcError::into_harness)?;
        let text = answer
            .get("result")
            .and_then(|inner| inner.get("answer"))
            .or_else(|| answer.get("answer"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| HarnessError::Failed("Grok gave no answer on the side".to_string()))?;
        Ok(text.to_string())
    }

    fn interrupt(&self, session: &SessionRef) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        session.notify("session/cancel", json!({ "sessionId": session.id() }))
    }

    fn decide(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        let pending = {
            let mut state = session.state.lock();
            let index = state
                .pending
                .iter()
                .position(|(id, _)| id == request_id)
                .ok_or(HarnessError::RequestGone)?;
            state.pending.remove(index).1
        };
        match pending {
            PendingReply::Permission {
                rpc_id,
                options,
                plan,
                ..
            } => {
                let result = if plan {
                    let outcome = match decision {
                        PermissionDecision::Deny => "cancelled",
                        PermissionDecision::AllowOnce | PermissionDecision::AllowAlways => {
                            "approved"
                        }
                    };
                    json!({ "outcome": outcome })
                } else {
                    let option = choose_option(&options, decision);
                    match option {
                        Some(option_id) => json!({
                            "outcome": { "outcome": "selected", "optionId": option_id }
                        }),
                        None => json!({
                            "outcome": { "outcome": "cancelled" }
                        }),
                    }
                };
                session.respond(&rpc_id, result)?;
                if plan && decision != PermissionDecision::Deny {
                    session.emit(AgentEvent::ModeChanged {
                        mode: "default".to_string(),
                    });
                }
                session.emit(AgentEvent::PermissionSettled {
                    id: request_id.to_string(),
                });
                Ok(())
            }
            PendingReply::Question { .. } => Err(HarnessError::BadResponse(
                "this request is a question, not a permission".to_string(),
            )),
        }
    }

    fn answer(
        &self,
        session: &SessionRef,
        question_id: &str,
        answers: std::collections::BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        let pending = {
            let mut state = session.state.lock();
            let index = state
                .pending
                .iter()
                .position(|(id, _)| id == question_id)
                .ok_or(HarnessError::RequestGone)?;
            state.pending.remove(index).1
        };
        match pending {
            PendingReply::Question { rpc_id, keys, .. } => {
                let mut result_answers = Map::new();
                for (key, question_text) in keys {
                    let Some(value) = answers.get(&key) else {
                        continue;
                    };
                    let picked: Vec<String> = match value {
                        FormValue::Text(text) => vec![text.clone()],
                        FormValue::Bool(flag) => vec![if *flag { "Yes" } else { "No" }.to_string()],
                        FormValue::Number(number) => vec![number.to_string()],
                        FormValue::Choices(choices) => choices.clone(),
                    };
                    result_answers.insert(question_text, json!(picked));
                }
                session.respond(
                    &rpc_id,
                    json!({ "outcome": "accepted", "answers": result_answers }),
                )?;
                session.emit(AgentEvent::QuestionSettled {
                    id: question_id.to_string(),
                });
                Ok(())
            }
            PendingReply::Permission { .. } => Err(HarnessError::BadResponse(
                "this request is a permission, not a question".to_string(),
            )),
        }
    }

    fn set_model(&self, session: &SessionRef, model: &ModelRef) -> Result<(), HarnessError> {
        if model.model_id.trim().is_empty() {
            return Err(HarnessError::BadResponse(
                "Grok model id is empty".to_string(),
            ));
        }
        let session = self.session_shared(session)?;
        let response = session
            .request(
                "session/set_model",
                json!({
                    "sessionId": session.id(),
                    "modelId": model.model_id,
                }),
                RPC_TIMEOUT,
            )
            .map_err(RpcError::into_harness)?;
        let changed = {
            let mut state = session.state.lock();
            let previous = state.model.clone();
            state.model = Some(model.model_id.clone());
            if previous.as_deref() != Some(model.model_id.as_str()) {
                state.effort_levels.clear();
                state.effort_model = None;
            }
            session.apply_config_options(&mut state, &response)
        };
        if changed {
            session.emit(AgentEvent::CatalogChanged);
        }
        Ok(())
    }

    fn set_agent(&self, session: &SessionRef, agent: &AgentKindRef) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        session
            .request(
                "session/set_mode",
                json!({
                    "sessionId": session.id(),
                    "modeId": agent.id,
                }),
                RPC_TIMEOUT,
            )
            .map_err(RpcError::into_harness)?;
        session.state.lock().mode = Some(agent.id.clone());
        Ok(())
    }

    fn set_permission(
        &self,
        session: &SessionRef,
        permission: &AgentKindRef,
    ) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        set_permission_live(&session, &session.id(), &permission.id)?;
        session.state.lock().permission = Some(permission.id.clone());
        Ok(())
    }

    fn set_effort(&self, session: &SessionRef, effort: Option<&str>) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        let level = match effort {
            Some(level) => {
                if !session.state.lock().offers_effort(level) {
                    return Err(HarnessError::BadResponse(format!(
                        "Grok's current model does not offer reasoning effort {level}"
                    )));
                }
                level.to_string()
            }
            None => {
                let model = {
                    let state = session.state.lock();
                    if state.effort_levels.is_empty() {
                        return Ok(());
                    }
                    state.model.clone()
                };
                let Some(model) = model else {
                    return Ok(());
                };
                let default = self
                    .catalog
                    .lock()
                    .learned_efforts
                    .get(&model)
                    .and_then(|efforts| efforts.default.clone());
                let Some(default) = default else {
                    return Ok(());
                };
                if !session.state.lock().offers_effort(&default) {
                    return Ok(());
                }
                default
            }
        };
        let response = set_effort_live(&session, &session.id(), &level)?;
        let changed = {
            let mut state = session.state.lock();
            session.apply_config_options(&mut state, &response)
        };
        if changed {
            session.emit(AgentEvent::CatalogChanged);
        }
        Ok(())
    }

    fn write_title(
        &self,
        _session: &SessionRef,
        _directory: &Path,
        _message: &str,
        _give_up: &GiveUp,
    ) -> Result<Option<String>, HarnessError> {
        // Grok titles its own sessions automatically; openAE reads the title
        // from the provider's session list.
        Ok(None)
    }

    fn set_title(&self, session: &SessionRef, title: &str) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        session
            .request_extension(
                "x.ai/session/rename",
                json!({ "sessionId": session.id(), "title": title }),
                RPC_TIMEOUT,
            )
            .map(|_| ())
            .map_err(RpcError::into_harness)
    }

    fn stop_activity(
        &self,
        session: &SessionRef,
        _activity_id: &str,
        stop_handle: Option<&str>,
    ) -> Result<(), HarnessError> {
        let Some(handle) = stop_handle else {
            return Err(HarnessError::BadResponse(
                "Grok gave no handle for this activity".to_string(),
            ));
        };
        let session = self.session_shared(session)?;
        let (method, key) = if let Some(id) = handle.strip_prefix("subagent:") {
            ("x.ai/subagent/cancel", ("subagentId", id))
        } else {
            (
                "x.ai/task/kill",
                ("taskId", handle.strip_prefix("task:").unwrap_or(handle)),
            )
        };
        let mut params = Map::new();
        params.insert("sessionId".to_string(), json!(session.id()));
        params.insert(key.0.to_string(), json!(key.1));
        session
            .request_extension(method, Value::Object(params), RPC_TIMEOUT)
            .map(|_| ())
            .map_err(RpcError::into_harness)
    }

    fn end_work(&self, session: &SessionRef, _background: &[String]) {
        if let Ok(session) = self.session_shared(session) {
            let _ = session.notify("session/cancel", json!({ "sessionId": session.id() }));
        }
    }

    fn end_all(&self, session: &SessionRef, background: &[String]) {
        self.end_work(session, background);
        if let Some(session) = self.sessions.lock().remove(&session.provider_session_id) {
            session.stop();
        }
    }
}

fn authenticate(session: &Session, init: &Value) -> Result<(), HarnessError> {
    let methods = init
        .get("authMethods")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if methods.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = methods
        .iter()
        .filter_map(|method| method.get("id").and_then(Value::as_str))
        .collect();
    let has_key = host::user_env::var_os("XAI_API_KEY").is_some();
    let key_method = ids
        .iter()
        .copied()
        .find(|id| id.contains("api_key") || *id == "xai.api_key");
    let default_id = init
        .pointer("/_meta/defaultAuthMethodId")
        .and_then(Value::as_str);
    let method = if has_key && key_method.is_some() {
        key_method
    } else if let Some(default) = default_id
        && ids.contains(&default)
    {
        Some(default)
    } else if ids.contains(&"cached_token") {
        Some("cached_token")
    } else {
        key_method
    };
    let Some(method) = method else {
        return Err(HarnessError::Failed(
            "Grok isn't signed in. Run `grok login` first.".to_string(),
        ));
    };
    if method == "grok.com" {
        return Err(HarnessError::Failed(
            "Grok isn't signed in. Run `grok login` first.".to_string(),
        ));
    }
    session
        .request(
            "authenticate",
            json!({ "methodId": method, "_meta": { "headless": true } }),
            RPC_TIMEOUT,
        )
        .map_err(|error| {
            session.stop();
            HarnessError::Failed(format!(
                "Grok authentication failed. Run `grok login` and try again: {}",
                error.into_harness()
            ))
        })?;
    Ok(())
}

/// Generates a version-4-shaped UUID without another dependency: the system
/// clock, process id and a counter are plenty to name new Grok sessions.
fn new_uuid() -> String {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let count = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos() as u64);
    let mut state =
        nanos ^ (u64::from(std::process::id()) << 32) ^ count.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let a = next();
    let b = next();
    let bytes = [
        (a >> 56) as u8,
        (a >> 48) as u8,
        (a >> 40) as u8,
        (a >> 32) as u8,
        (a >> 24) as u8,
        (a >> 16) as u8,
        (a >> 8) as u8,
        a as u8,
        (b >> 56) as u8,
        (b >> 48) as u8,
        (b >> 40) as u8,
        (b >> 32) as u8,
        (b >> 24) as u8,
        (b >> 16) as u8,
        (b >> 8) as u8,
        b as u8,
    ];
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4{:01x}{:02x}-a{:01x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6] & 0x0f,
        bytes[7],
        bytes[8] & 0x0f,
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn grok_modes() -> Vec<AgentKindRef> {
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

fn grok_permissions() -> Vec<AgentKindRef> {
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

fn parse_models(text: &str) -> (Vec<ModelRef>, Option<String>) {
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

fn pretty_model(id: &str) -> String {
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

fn parse_session_list(response: &Value) -> Vec<SessionSummary> {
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

fn parse_time(text: &str) -> Option<f64> {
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

fn set_permission_live(
    session: &Session,
    session_id: &str,
    permission: &str,
) -> Result<(), HarnessError> {
    let (yolo, auto) = match permission {
        "always-approve" => (true, false),
        "auto" => (false, true),
        "ask" => (false, false),
        other => {
            return Err(HarnessError::BadResponse(format!(
                "Grok has no permission mode {other}"
            )));
        }
    };
    session.notify_extension(
        "x.ai/yolo_mode_changed",
        json!({
            "sessionId": session_id,
            "permission_mode": permission,
            "yolo_mode": yolo,
            "auto_mode": auto,
        }),
    )
}

fn set_effort_live(
    session: &Session,
    session_id: &str,
    effort: &str,
) -> Result<Value, HarnessError> {
    session
        .request(
            "session/set_config_option",
            json!({
                "sessionId": session_id,
                "configId": "reasoning_effort",
                "value": { "value": effort },
            }),
            RPC_TIMEOUT,
        )
        .map_err(RpcError::into_harness)
}

fn finish_prompt(session: &Arc<Session>, result: Result<Value, RpcError>) {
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
fn usage_from_prompt(response: &Value) -> Option<crate::events::Usage> {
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

fn run_stderr(stderr: std::process::ChildStderr, session: Arc<Session>) {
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

fn run_reader(stdout: std::process::ChildStdout, session: Arc<Session>) {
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
            "the Grok process closed its output".to_string(),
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
        || "Grok stopped".to_string(),
        |line| format!("Grok stopped: {line}"),
    );
    host::log::warn("grok", &text);
    session.emit(AgentEvent::SessionLost(AgentError::new(
        ErrorCategory::Connection,
        text,
    )));
}

fn parse_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    serde_json::from_str(line).ok()
}

fn handle_message(message: &Value, session: &Arc<Session>) {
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
            if let Some(inner) = method.strip_prefix('_')
                && inner.starts_with("x.ai/")
            {
                handle_extension_update(inner, params, session);
            }
        }
    }
}

fn handle_response(id: &Value, message: &Value, session: &Arc<Session>) {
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
            .unwrap_or("Grok reported an error")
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

fn handle_server_request(rpc_id: &Value, method: &str, params: &Value, session: &Arc<Session>) {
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

fn next_request_id(state: &mut SessionState) -> String {
    let id = format!("grok:req:{}", state.next_request);
    state.next_request += 1;
    id
}

fn choose_option(options: &[PermissionOption], decision: PermissionDecision) -> Option<String> {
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

fn handle_session_update(params: &Value, session: &Arc<Session>) {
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

fn handle_extension_update(method: &str, params: &Value, session: &Arc<Session>) {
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
    } else if method == "x.ai/session_notification" {
        let _ = tag;
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn field<'a>(value: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    value.get(camel).or_else(|| value.get(snake))
}

fn field_str<'a>(value: &'a Value, camel: &str, snake: &str) -> Option<&'a str> {
    field(value, camel, snake).and_then(Value::as_str)
}

/// Background tasks and subagents grok reports through
/// `x.ai/session_notification`, as universal activities. Returns whether the
/// update was an activity one.
fn update_activity(tag: &str, update: &Value, session: &Arc<Session>) -> bool {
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

fn content_text(update: &Value) -> String {
    update
        .pointer("/content/text")
        .or_else(|| update.pointer("/content/content/text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn tool_id(update: &Value) -> Option<String> {
    update
        .get("toolCallId")
        .or_else(|| update.get("tool_call_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn tool_title(update: &Value) -> String {
    update
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .or_else(|| update.get("kind").and_then(Value::as_str))
        .unwrap_or("tool")
        .to_string()
}

fn tool_input_summary(input: Option<&Value>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    if let Some(text) = input.as_str() {
        return truncate(text, 160);
    }
    if let Some(object) = input.as_object() {
        for key in [
            "command",
            "cmd",
            "path",
            "file_path",
            "filePath",
            "pattern",
            "query",
            "url",
            "description",
        ] {
            if let Some(value) = object.get(key) {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| compact(value));
                if !text.is_empty() {
                    return truncate(&text, 160);
                }
            }
        }
    }
    let compacted = compact(input);
    if compacted == "null" || compacted == "{}" {
        String::new()
    } else {
        truncate(&compacted, 160)
    }
}

fn tool_output_summary(update: &Value) -> String {
    if let Some(output) = update.get("rawOutput") {
        let text = match output.as_str() {
            Some(text) => text.to_string(),
            None => compact(output),
        };
        if !text.is_empty() && text != "null" && text != "{}" {
            return truncate(&text, 200);
        }
    }
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        for block in content {
            if let Some(text) = block.pointer("/content/text").and_then(Value::as_str) {
                return truncate(text, 200);
            }
            if let Some(text) = block.get("text").and_then(Value::as_str) {
                return truncate(text, 200);
            }
            if let Some(path) = block.pointer("/path").and_then(Value::as_str) {
                return truncate(path, 200);
            }
        }
    }
    String::new()
}

fn tool_progress_summary(update: &Value) -> Option<String> {
    update
        .get("rawOutput")
        .map(|output| match output.as_str() {
            Some(text) => truncate(text, 160),
            None => truncate(&compact(output), 160),
        })
        .filter(|text| !text.is_empty() && text != "null")
}

fn transcript_from_updates(updates: &[Value]) -> Vec<TranscriptEntry> {
    let mut entries: Vec<TranscriptEntry> = Vec::new();
    let mut text = String::new();
    let mut thinking = String::new();
    let mut text_open = false;
    let mut thinking_open = false;

    let flush_text = |entries: &mut Vec<TranscriptEntry>, text: &mut String, open: &mut bool| {
        if *open && !text.trim().is_empty() {
            entries.push(TranscriptEntry::AssistantText {
                text: std::mem::take(text),
            });
        } else {
            text.clear();
        }
        *open = false;
    };
    let flush_thinking =
        |entries: &mut Vec<TranscriptEntry>, thinking: &mut String, open: &mut bool| {
            if *open && !thinking.trim().is_empty() {
                entries.push(TranscriptEntry::Reasoning {
                    text: std::mem::take(thinking),
                });
            } else {
                thinking.clear();
            }
            *open = false;
        };

    for update in updates {
        let kind = update
            .get("sessionUpdate")
            .or_else(|| update.get("session_update"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "user_message_chunk" => {
                flush_text(&mut entries, &mut text, &mut text_open);
                flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
                let piece = content_text(update);
                if let Some(TranscriptEntry::User { text }) = entries.last_mut()
                    && !piece.is_empty()
                {
                    text.push_str(&piece);
                } else if !piece.is_empty() {
                    entries.push(TranscriptEntry::User { text: piece });
                }
            }
            "agent_message_chunk" => {
                flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
                text_open = true;
                text.push_str(&content_text(update));
            }
            "agent_thought_chunk" => {
                flush_text(&mut entries, &mut text, &mut text_open);
                thinking_open = true;
                thinking.push_str(&content_text(update));
            }
            "tool_call" => {
                flush_text(&mut entries, &mut text, &mut text_open);
                flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
                if let Some(id) = tool_id(update) {
                    entries.push(TranscriptEntry::Tool {
                        id,
                        name: tool_title(update),
                        ok: None,
                        summary: tool_input_summary(update.get("rawInput")),
                    });
                }
            }
            "tool_call_update" => {
                if let Some(id) = tool_id(update)
                    && let Some(TranscriptEntry::Tool { ok, summary, .. }) =
                        entries.iter_mut().rev().find(|entry| {
                            matches!(entry, TranscriptEntry::Tool { id: entry_id, .. } if *entry_id == id)
                        })
                {
                    if let Some(status) = update.get("status").and_then(Value::as_str) {
                        match status {
                            "completed" => *ok = Some(true),
                            "failed" => *ok = Some(false),
                            _ => {}
                        }
                    }
                    let output = tool_output_summary(update);
                    if !output.is_empty() {
                        *summary = output;
                    }
                }
            }
            _ => {}
        }
    }
    flush_text(&mut entries, &mut text, &mut text_open);
    flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
    entries
}

fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn truncate(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn test_session(id: &str) -> (Arc<Session>, Receiver<SessionUpdate>, Arc<Mutex<Vec<u8>>>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let output = Arc::new(Mutex::new(Vec::new()));
        let session = Arc::new(Session {
            id: Mutex::new(id.to_string()),
            writer: Mutex::new(Some(Box::new(SharedWriter(output.clone())))),
            child: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            state: Mutex::new(SessionState {
                alive: true,
                directory: PathBuf::from("."),
                setup: SessionSetup::default(),
                streaming: None,
                prompt_active: false,
                pending: Vec::new(),
                next_request: 0,
                replay: Vec::new(),
                loading_replay: false,
                last_stderr: VecDeque::new(),
                model: Some("grok-4.7".to_string()),
                mode: None,
                permission: None,
                effort_levels: Vec::new(),
                effort_model: None,
                catalog_pending: false,
                reported_title: None,
            }),
            catalog: Arc::new(Mutex::new(CatalogState::default())),
            tx,
            stop: std::sync::atomic::AtomicBool::new(false),
        });
        (session, rx, output)
    }

    fn test_harness(session: &Arc<Session>) -> GrokHarness {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut sessions = HashMap::new();
        sessions.insert(session.id(), session.clone());
        GrokHarness {
            tx,
            rx,
            sessions: Mutex::new(sessions),
            directories: Mutex::new(HashMap::new()),
            catalog: Arc::clone(&session.catalog),
            tools: None,
        }
    }

    fn written_messages(output: &Arc<Mutex<Vec<u8>>>) -> Vec<Value> {
        String::from_utf8_lossy(&output.lock())
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn session_ref(session: &Session) -> SessionRef {
        SessionRef {
            provider_session_id: session.id(),
        }
    }

    fn effort_options(levels: &[&str], current: &str) -> Value {
        let options: Vec<Value> = levels
            .iter()
            .map(|level| json!({ "value": level, "name": level }))
            .collect();
        json!([{
            "id": "reasoning_effort",
            "name": "Reasoning Effort",
            "category": "thought_level",
            "type": "select",
            "currentValue": current,
            "options": options,
        }])
    }

    fn events_of(rx: &Receiver<SessionUpdate>, session: &Session) -> Vec<AgentEvent> {
        let id = session.id();
        let mut events = Vec::new();
        while let Ok(update) = rx.try_recv() {
            if update.session.provider_session_id == id {
                events.push(update.event);
            }
        }
        events
    }

    #[test]
    fn parses_grok_models_output() {
        let text = "\nDefault model: grok-4.7\n\nAvailable models:\n  * grok-4.7 (default)\n  * grok-4.6-fast\n";
        let (models, default) = parse_models(text);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].model_id, "grok-4.7");
        assert_eq!(models[0].name, "Grok 4.7");
        assert_eq!(models[1].name, "Grok 4.6 Fast");
        assert_eq!(default.as_deref(), Some("grok-4.7"));
    }

    #[test]
    fn maps_tool_calls_and_text() {
        let updates = vec![
            json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Hi"}}),
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"think"}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello"}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"Read","kind":"read","rawInput":{"path":"a.rs"}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","rawOutput":{"lines":3}}),
        ];
        let entries = transcript_from_updates(&updates);
        assert_eq!(entries[0], TranscriptEntry::User { text: "Hi".into() });
        assert_eq!(
            entries[1],
            TranscriptEntry::Reasoning {
                text: "think".into()
            }
        );
        assert_eq!(
            entries[2],
            TranscriptEntry::AssistantText {
                text: "Hello".into()
            }
        );
        assert!(matches!(
            &entries[3],
            TranscriptEntry::Tool {
                id,
                name,
                ok: Some(true),
                ..
            } if id == "t1" && name == "Read"
        ));
    }

    #[test]
    fn session_list_and_prompt_usage_map_to_universal_shapes() {
        let list = json!({
            "sessions": [{
                "sessionId": "s1",
                "title": "Fix the login bug",
                "updatedAt": "2026-12-27T10:00:00Z",
                "modelId": "grok-4.7"
            }]
        });
        let summaries = parse_session_list(&list);
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].session.provider_session_id, "s1");
        assert_eq!(summaries[0].title, "Fix the login bug");
        assert!(summaries[0].named, "Grok names its sessions");
        assert_eq!(summaries[0].model.as_ref().unwrap().model_id, "grok-4.7");

        let unnamed = parse_session_list(&json!({
            "sessions": [{ "sessionId": "s2", "updatedAt": 1 }]
        }));
        assert_eq!(unnamed[0].title, "Grok session");
        assert!(!unnamed[0].named);

        let response = json!({
            "stopReason": "end_turn",
            "_meta": {
                "inputTokens": 100,
                "outputTokens": 20,
                "cachedReadTokens": 30,
                "reasoningTokens": 5,
                "usage": { "cacheCreationTokens": 4 }
            }
        });
        let usage = usage_from_prompt(&response).expect("usage");
        assert_eq!(usage.tokens.input, 100);
        assert_eq!(usage.tokens.output, 20);
        assert_eq!(usage.tokens.cache_read, 30);
        assert_eq!(usage.tokens.cache_write, 4);
        assert_eq!(usage.tokens.reasoning, 5);
        assert!(usage.tokens_of_turn);
    }

    #[test]
    fn new_session_ids_are_uuids() {
        let one = new_uuid();
        let two = new_uuid();
        assert_ne!(one, two);
        assert_eq!(one.len(), 36);
        assert_eq!(one.as_bytes()[8], b'-');
        assert_eq!(one.as_bytes()[13], b'-');
        assert_eq!(one.as_bytes()[14], b'4');
        assert_eq!(one.as_bytes()[18], b'-');
        assert_eq!(one.as_bytes()[23], b'-');
    }

    #[test]
    fn grok_offers_independent_agent_and_permission_axes() {
        let modes = grok_modes();
        let permissions = grok_permissions();
        assert_eq!(
            crate::events::mode_for_new_chats(&modes, None).map(|mode| mode.id.as_str()),
            Some("default")
        );
        assert_eq!(
            crate::events::permission_for_new_chats(&permissions, None)
                .map(|mode| mode.id.as_str()),
            Some("always-approve")
        );
        assert_eq!(permissions.len(), 3);
    }

    #[test]
    fn permission_choices_follow_the_decision() {
        let options = vec![
            PermissionOption {
                id: "a1".into(),
                kind: "allow_once".into(),
            },
            PermissionOption {
                id: "a2".into(),
                kind: "allow_always".into(),
            },
            PermissionOption {
                id: "r1".into(),
                kind: "reject_once".into(),
            },
        ];
        assert_eq!(
            choose_option(&options, PermissionDecision::AllowOnce).as_deref(),
            Some("a1")
        );
        assert_eq!(
            choose_option(&options, PermissionDecision::AllowAlways).as_deref(),
            Some("a2")
        );
        assert_eq!(
            choose_option(&options, PermissionDecision::Deny).as_deref(),
            Some("r1")
        );
    }

    #[test]
    fn title_notifications_are_reported_and_empty_unpins_are_ignored() {
        let (session, rx, _) = test_session("s1");
        handle_session_update(
            &json!({
                "sessionId": "s1",
                "update": { "sessionUpdate": "session_info_update", "title": "Greeting" }
            }),
            &session,
        );
        handle_extension_update(
            "x.ai/session_notification",
            &json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "session_summary_generated",
                    "sessionSummary": "Better greeting"
                }
            }),
            &session,
        );
        handle_session_update(
            &json!({
                "sessionId": "s1",
                "update": { "sessionUpdate": "session_info_update", "title": "" }
            }),
            &session,
        );
        let events = events_of(&rx, &session);
        assert_eq!(
            events,
            vec![
                AgentEvent::TitleChanged {
                    title: "Greeting".to_string()
                },
                AgentEvent::TitleChanged {
                    title: "Better greeting".to_string()
                },
            ]
        );
    }

    #[test]
    fn effort_comes_only_from_advertised_config_options() {
        let (session, _, _) = test_session("s1");
        let mut state = session.state.lock();

        let free = json!({
            "models": { "currentModelId": "grok-4.7" },
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "grok-4.7",
                "options": [{ "value": "grok-4.7", "name": "Grok 4.7" }]
            }]
        });
        assert!(!session.apply_config_options(&mut state, &free));
        assert!(state.effort_levels.is_empty());
        assert!(!state.offers_effort("high"));

        let advertised = json!({
            "models": { "currentModelId": "grok-4.7" },
            "configOptions": effort_options(&["low", "medium", "high"], "high")
        });
        assert!(session.apply_config_options(&mut state, &advertised));
        assert_eq!(state.effort_levels, ["low", "medium", "high"]);
        assert!(state.offers_effort("high"));
        let learned = session
            .catalog
            .lock()
            .learned_efforts
            .get("grok-4.7")
            .cloned()
            .expect("learned effort");
        assert_eq!(learned.levels, ["low", "medium", "high"]);
        assert_eq!(learned.default.as_deref(), Some("high"));

        // A later current value does not replace the model's remembered default.
        assert!(!session.apply_config_options(
            &mut state,
            &json!({ "configOptions": effort_options(&["low", "medium", "high"], "low") })
        ));
        let learned = session
            .catalog
            .lock()
            .learned_efforts
            .get("grok-4.7")
            .cloned()
            .expect("still learned");
        assert_eq!(learned.default.as_deref(), Some("high"));

        // A model without the option stops offering effort.
        assert!(session.apply_config_options(
            &mut state,
            &json!({ "configOptions": [{
                "id": "model", "category": "model", "type": "select",
                "currentValue": "grok-4.7",
                "options": [{ "value": "grok-4.7", "name": "Grok 4.7" }]
            }] })
        ));
        assert!(state.effort_levels.is_empty());
        assert!(
            session
                .catalog
                .lock()
                .learned_efforts
                .get("grok-4.7")
                .is_none()
        );
    }

    #[test]
    fn config_option_update_refreshes_the_catalog() {
        let (session, rx, _) = test_session("s1");
        let update = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": effort_options(&["low", "high"], "high")
            }
        });
        handle_session_update(&update, &session);
        assert_eq!(events_of(&rx, &session), vec![AgentEvent::CatalogChanged]);
        assert_eq!(
            session
                .catalog
                .lock()
                .learned_efforts
                .get("grok-4.7")
                .map(|efforts| efforts.levels.clone()),
            Some(vec!["low".to_string(), "high".to_string()])
        );
    }

    #[test]
    fn unsupported_effort_is_rejected_and_setup_uses_provider_default() {
        let (session, _, output) = test_session("s1");
        let harness = test_harness(&session);
        let error = harness
            .set_effort(&session_ref(&session), Some("high"))
            .expect_err("no effort option was advertised");
        assert!(
            error
                .to_string()
                .contains("does not offer reasoning effort")
        );
        assert!(written_messages(&output).is_empty());

        let unknown = SessionSetup {
            effort: Some("high".to_string()),
            ..SessionSetup::default()
        };
        assert!(
            !harness
                .apply_setup(&session, &session.id(), &unknown, false)
                .expect("setup")
        );
        assert!(written_messages(&output).is_empty());
    }

    #[test]
    fn advertised_effort_uses_the_documented_config_option_request() {
        let (session, _, output) = test_session("s1");
        session.state.lock().effort_levels = vec!["low".to_string(), "high".to_string()];
        session.state.lock().effort_model = Some("grok-4.7".to_string());
        let harness = test_harness(&session);
        let sref = session_ref(&session);
        let session_thread = session.clone();
        let handle = std::thread::spawn(move || Harness::set_effort(&harness, &sref, Some("high")));
        let request = loop {
            if let Some(message) = written_messages(&output).into_iter().last() {
                break message;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(request["method"], "session/set_config_option");
        assert_eq!(request["params"]["configId"], "reasoning_effort");
        assert_eq!(request["params"]["value"], json!({ "value": "high" }));
        let id = request["id"].as_i64().expect("request id");
        let sender = session_thread
            .pending
            .lock()
            .remove(&id)
            .expect("pending request");
        sender
            .send(Ok(json!({
                "configOptions": effort_options(&["low", "high"], "high")
            })))
            .expect("respond");
        handle.join().expect("thread").expect("set effort");
    }

    #[test]
    fn ask_user_question_round_trips_answers() {
        use std::collections::BTreeMap;
        let (session, rx, output) = test_session("s1");
        let harness = test_harness(&session);
        handle_server_request(
            &json!(7),
            "_x.ai/ask_user_question",
            &json!({
                "sessionId": "s1",
                "toolCallId": "tool-1",
                "mode": "default",
                "questions": [{
                    "question": "Which colour?",
                    "options": [{ "label": "Red" }, { "label": "Blue" }]
                }]
            }),
            &session,
        );
        let events = events_of(&rx, &session);
        let question = match &events[0] {
            AgentEvent::QuestionAsked(question) => question.clone(),
            other => panic!("expected question, got {other:?}"),
        };
        assert_eq!(question.title, "Grok needs your input");
        assert_eq!(question.fields.len(), 1);
        assert!(matches!(
            &question.fields[0],
            QuestionField::MultiChoice { key, title, options, .. }
                if key == "q0" && title == "Which colour?" && options == &["Red", "Blue"]
        ));
        let mut answers = BTreeMap::new();
        answers.insert(
            "q0".to_string(),
            FormValue::Choices(vec!["Blue".to_string()]),
        );
        harness
            .answer(&session_ref(&session), &question.id, answers)
            .expect("answer");
        let written = written_messages(&output);
        assert_eq!(written[0]["id"], 7);
        assert_eq!(written[0]["result"]["outcome"], "accepted");
        assert_eq!(
            written[0]["result"]["answers"]["Which colour?"],
            json!(["Blue"])
        );
        assert!(events_of(&rx, &session).iter().any(
            |event| matches!(event, AgentEvent::QuestionSettled { id } if id == &question.id)
        ));
    }

    #[test]
    fn exit_plan_mode_round_trips_approval_and_denial() {
        for (allow, expected) in [(true, "approved"), (false, "cancelled")] {
            let (session, rx, output) = test_session("s1");
            let harness = test_harness(&session);
            handle_server_request(
                &json!(9),
                "_x.ai/exit_plan_mode",
                &json!({ "sessionId": "s1", "planContent": "# Plan\nDo it" }),
                &session,
            );
            let events = events_of(&rx, &session);
            let request = match &events[0] {
                AgentEvent::PermissionAsked(request) => request.clone(),
                other => panic!("expected permission, got {other:?}"),
            };
            assert_eq!(request.action, "exit_plan_mode");
            assert_eq!(request.resources, vec!["# Plan\nDo it"]);
            harness
                .decide(
                    &session_ref(&session),
                    &request.id,
                    if allow {
                        PermissionDecision::AllowOnce
                    } else {
                        PermissionDecision::Deny
                    },
                )
                .expect("decide");
            let written = written_messages(&output);
            assert_eq!(written[0]["id"], 9);
            assert_eq!(written[0]["result"]["outcome"], expected);
            let later = events_of(&rx, &session);
            if allow {
                assert!(later.iter().any(|event| matches!(
                    event,
                    AgentEvent::ModeChanged { mode } if mode == "default"
                )));
            } else {
                assert!(
                    !later
                        .iter()
                        .any(|event| matches!(event, AgentEvent::ModeChanged { .. }))
                );
            }
        }
    }

    #[test]
    fn background_tasks_and_subagents_map_to_activities() {
        let (session, rx, _) = test_session("s1");
        handle_extension_update(
            "x.ai/session_notification",
            &json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "subagent_spawned",
                    "subagentId": "sub1",
                    "description": "Read the docs",
                    "subagentType": "explore",
                    "model": "grok-4.7"
                }
            }),
            &session,
        );
        handle_extension_update(
            "x.ai/session_notification",
            &json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "subagent_finished",
                    "subagentId": "sub1",
                    "status": "completed",
                    "output": "done"
                }
            }),
            &session,
        );
        handle_extension_update(
            "x.ai/session_notification",
            &json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "task_backgrounded",
                    "taskId": "t1",
                    "command": "sleep 30",
                    "description": "Wait a bit",
                    "cwd": "/tmp"
                }
            }),
            &session,
        );
        handle_extension_update(
            "x.ai/session_notification",
            &json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "task_completed",
                    "taskSnapshot": { "taskId": "t1", "exitCode": 0, "command": "sleep 30" }
                }
            }),
            &session,
        );
        handle_extension_update(
            "x.ai/session_notification",
            &json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "monitor_event",
                    "taskId": "t1",
                    "eventText": "still running"
                }
            }),
            &session,
        );
        let events = events_of(&rx, &session);
        assert!(matches!(
            &events[0],
            AgentEvent::ActivityUpdated(activity)
                if activity.id == "grok:sub:sub1"
                    && activity.kind == crate::activity::ActivityKind::Subagent
                    && activity.stop_handle.as_deref() == Some("subagent:sub1")
        ));
        assert!(matches!(
            &events[1],
            AgentEvent::ActivityUpdated(activity)
                if activity.id == "grok:sub:sub1"
                    && activity.status == crate::activity::ActivityStatus::Completed
        ));
        assert!(matches!(
            &events[2],
            AgentEvent::ActivityUpdated(activity)
                if activity.id == "grok:task:t1"
                    && activity.kind == crate::activity::ActivityKind::BackgroundTask
                    && activity.stop_handle.as_deref() == Some("task:t1")
                    && activity.command.as_deref() == Some("sleep 30")
        ));
        assert!(matches!(
            &events[3],
            AgentEvent::ActivityUpdated(activity)
                if activity.id == "grok:task:t1"
                    && activity.status == crate::activity::ActivityStatus::Completed
        ));
        assert!(matches!(
            &events[4],
            AgentEvent::ActivityOutput { id, text }
                if id == "grok:task:t1" && text == "still running\n"
        ));
    }
}
