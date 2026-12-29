//! The Codex adapter: drives `codex app-server` over its official
//! JSON-RPC 2.0 stdio protocol.
//!
//! Codex's documented embed surface is `codex app-server`
//! ([the app-server docs](https://developers.openai.com/codex/app-server)).
//! openAE starts one `codex app-server` process per harness and speaks
//! newline-delimited JSON-RPC over its stdin/stdout: `initialize` then
//! `initialized`; `thread/start` / `thread/resume` / `thread/list` /
//! `thread/items/list` for sessions and history; `turn/start` and
//! `turn/interrupt` to drive a turn; and the server's `turn/*`, `item/*`
//! and `thread/*` notifications for live updates. Approvals and user
//! input arrive as server-initiated JSON-RPC requests and are answered by
//! echoing the request id with a result.
//!
//! A thread is a session. Threads live on the Codex side: closing a chat
//! tab only stops observing; [`CodexHarness::attach`] resumes the thread
//! on this connection again, and [`CodexHarness::transcript`] replays its
//! stored items.
//!
//! The wire work is split by concern: [`reader`] runs the incoming
//! message loop, [`presets`] turns the picker's modes into approval and
//! sandbox settings, [`events`] maps notifications and requests, [`data`]
//! reads thread and model payloads, and [`wire`] holds the small JSON
//! helpers they share.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use crate::aside::GiveUp;
use crate::events::{
    AgentEvent, AgentKindRef, Catalog, FormValue, HeldRequest, ModelEfforts, ModelRef,
    PermissionDecision, SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate,
    TranscriptEntry,
};
use crate::harness::{Capabilities, Harness, HarnessError, SessionSetup};
use crate::tools::Toolbox;

mod aside;
mod data;
mod events;
mod own_tools;
mod presets;
mod reader;
mod wire;

pub use self::data::{
    default_model, effort_catalog, model_catalog, session_summaries, transcript_entries,
};
use self::events::{answers_payload, thread_status_live};
pub use self::events::{
    child_thread_activity, collab_activities, command_activity, map_notification,
    map_server_request,
};
use self::presets::ThreadMode;
pub use self::reader::parse_line;
use self::reader::{respond_json, run_reader, run_stderr, write_message};

/// How long one request may wait for the app-server's response.
const RPC_TIMEOUT: Duration = Duration::from_secs(120);

/// A connection to one `codex app-server` process.
pub struct CodexHarness {
    shared: Arc<Shared>,
    rx: crossbeam_channel::Receiver<SessionUpdate>,
    child: Mutex<Option<Child>>,
}

/// State shared between the harness methods and the reader thread.
struct Shared {
    writer: Mutex<Option<ChildStdin>>,
    in_flight: Mutex<HashMap<i64, crossbeam_channel::Sender<Result<Value, RpcError>>>>,
    next_id: AtomicI64,
    state: Mutex<CodexState>,
    models: Mutex<ModelCatalogCache>,
    tx: crossbeam_channel::Sender<SessionUpdate>,
    stop: AtomicBool,
    /// openAE's own tools, offered to every new thread.
    tools: OnceLock<Arc<dyn Toolbox>>,
}

/// The last `model/list` catalog and the account's default model.
#[derive(Clone, Default)]
struct ModelCatalogCache {
    models: Vec<ModelRef>,
    efforts: Vec<ModelEfforts>,
    default: Option<String>,
}

impl ModelCatalogCache {
    /// The level to use for a quick answer, when the model has it.
    fn quick_effort(&self, model_id: &str) -> Option<&'static str> {
        let efforts = self
            .efforts
            .iter()
            .find(|efforts| efforts.model_id == model_id)?;
        efforts
            .levels
            .iter()
            .any(|level| level == "low")
            .then_some("low")
    }

    /// The model for something small: a cheap one when there is one.
    fn small(&self) -> Option<&str> {
        /// How Codex calls those.
        const SMALL: [&str; 2] = ["luna", "mini"];
        self.models
            .iter()
            .map(|model| model.model_id.as_str())
            .find(|id| SMALL.iter().any(|small| id.ends_with(small)))
            .or(self.default.as_deref())
    }

    fn has(&self, model_id: &str) -> bool {
        self.models.iter().any(|model| model.model_id == model_id)
    }

    fn default_effort(&self, model_id: &str) -> Option<String> {
        self.efforts
            .iter()
            .find(|efforts| efforts.model_id == model_id)
            .and_then(|efforts| efforts.default.clone())
    }
}

/// One failed JSON-RPC exchange.
#[derive(Debug)]
enum RpcError {
    /// The server answered with a JSON-RPC error object.
    Response {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    /// The process or pipe went away.
    Transport(String),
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
                        format!(
                            "{message} ({})",
                            wire::truncate(&wire::compact_json(&data), 240)
                        )
                    }
                    _ => message,
                };
                HarnessError::BadResponse(format!("Codex error {code}: {detail}"))
            }
            Self::Transport(message) => HarnessError::Unreachable(message),
        }
    }
}

/// The per-connection state the reader thread and harness methods share.
#[derive(Default)]
struct CodexState {
    /// Threads this harness created or attached to, so events from other
    /// (subagent, unobserved) threads do not leak into the UI.
    subscribed: BTreeSet<String>,
    /// The running turn of each thread, used by `interrupt`.
    active_turns: HashMap<String, String>,
    /// The turn each thread finished last, so the reply to a start that
    /// comes in after its turn is over doesn't mark it running again.
    finished_turns: HashMap<String, String>,
    /// What each opened thread runs with.
    threads: HashMap<String, ThreadSetup>,
    /// Held server requests (approvals and questions), oldest first.
    pending: Vec<PendingRequest>,
    /// Changed paths of `fileChange` items by item id, so a following
    /// file-change approval request can name them.
    item_resources: HashMap<String, Vec<String>>,
    /// Child (subagent) thread id -> the thread that spawned it, so a
    /// child thread's items become that subagent's activity under the
    /// parent conversation instead of leaking into the main transcript.
    child_threads: HashMap<String, String>,
    /// Subagent thread id -> the step of the conversation that started it.
    agent_steps: HashMap<String, String>,
    /// Copies of threads that were asked something on the side, and where
    /// what happens in them goes.
    asides: HashMap<String, crossbeam_channel::Sender<aside::Heard>>,
    /// Retry attempts per turn, for the `Retrying` status.
    retry_attempts: HashMap<String, u64>,
    /// The last stderr lines, for diagnostics when the process stops.
    last_stderr: VecDeque<String>,
}

/// One thread's settings. Codex takes them with a turn and keeps them for
/// the turns after it, so a change waits here for the next turn.
#[derive(Default)]
struct ThreadSetup {
    /// The model chosen with `set_model`.
    model: Option<String>,
    /// The model the thread last reported, so one whose configured model
    /// is not in the account's catalog can fall back to the default.
    reported_model: Option<String>,
    mode: ThreadMode,
    applied_mode: Option<ThreadMode>,
    effort: Option<String>,
    applied_effort: Option<String>,
}

/// A server-initiated request waiting for the UI's answer.
struct PendingRequest {
    /// The JSON-RPC id to echo on the response.
    rpc_id: Value,
    /// The observed thread it is shown in: its own, or the conversation
    /// whose subagent asked.
    thread_id: String,
    request: HeldRequest,
    /// The access a permission grant asks for, echoed when it is granted.
    grant: Option<Value>,
    /// The call to one of openAE's own tools that waits for a yes.
    own_tool: Option<OwnToolCall>,
    answered: bool,
}

/// A call to one of openAE's own tools.
#[derive(Clone)]
struct OwnToolCall {
    /// The conversation it is made for.
    thread_id: String,
    tool: String,
    arguments: Value,
}

impl Drop for CodexHarness {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // Codex runs programs of its own, such as a `git fetch` for its
        // plugins, and a package manager's copy of it runs inside `node`.
        if let Some(mut child) = self.child.lock().take() {
            host::process::kill_tree(&mut child);
        }
        drop(self.shared.writer.lock().take());
        // The reader threads end with their pipes. They aren't waited for:
        // a program Codex left behind can hold one open for long.
    }
}

impl CodexHarness {
    /// Starts `codex app-server` over stdio and completes the
    /// `initialize` / `initialized` handshake.
    pub fn start() -> Result<Self, HarnessError> {
        let mut command = host::process::command("codex");
        command
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            HarnessError::Unreachable(format!("failed to start codex app-server: {error}"))
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            HarnessError::Unreachable("codex app-server opened no stdin".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            HarnessError::Unreachable("codex app-server opened no stdout".to_string())
        })?;
        let stderr = child.stderr.take();
        let (tx, rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(Shared {
            writer: Mutex::new(Some(stdin)),
            in_flight: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            state: Mutex::new(CodexState::default()),
            models: Mutex::new(ModelCatalogCache::default()),
            tx: tx.clone(),
            stop: AtomicBool::new(false),
            tools: OnceLock::new(),
        });
        let reader_shared = shared.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("openae-agent-codex-reader".to_string())
            .spawn(move || run_reader(stdout, reader_shared))
        {
            host::process::kill_tree(&mut child);
            return Err(HarnessError::Unreachable(format!(
                "failed to start the Codex reader thread: {error}"
            )));
        }
        if let Some(stderr) = stderr {
            let stderr_shared = shared.clone();
            let _ = std::thread::Builder::new()
                .name("openae-agent-codex-stderr".to_string())
                .spawn(move || run_stderr(stderr, stderr_shared));
        }
        let harness = Self {
            shared,
            rx,
            child: Mutex::new(Some(child)),
        };
        let init = harness.rpc(
            "initialize",
            Some(json!({
                "clientInfo": {
                    "name": "openae",
                    "title": "openAE",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "capabilities": {
                    "experimentalApi": true
                }
            })),
        );
        let init = init.map_err(|error| match harness.last_stderr() {
            Some(line) => HarnessError::Unreachable(format!("Codex: {line}")),
            None => error,
        })?;
        harness.notify("initialized", json!({}))?;
        let version = wire::text_of(init.get("userAgent")).unwrap_or("app-server");
        let _ = harness.shared.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: String::new(),
            },
            event: AgentEvent::Notice {
                text: format!("Connected to Codex {version}"),
                level: crate::events::NoticeLevel::Info,
            },
        });
        Ok(harness)
    }

    /// Offers openAE's own tools to every thread started from now on.
    /// Codex keeps a thread's tools with it, so a resumed one has those it
    /// started with.
    #[must_use]
    pub fn with_tools(self, tools: Arc<dyn Toolbox>) -> Self {
        let _ = self.shared.tools.set(tools);
        self
    }

    fn last_stderr(&self) -> Option<String> {
        reader::last_stderr(&self.shared.state.lock())
    }

    /// Marks the held request `id` of `session` answered and hands out what
    /// its reply needs. Only the first caller gets it.
    fn claim_pending(
        &self,
        session: &SessionRef,
        id: &str,
    ) -> Result<(Value, HeldRequest, Option<Value>), HarnessError> {
        let mut state = self.shared.state.lock();
        let pending = state
            .pending
            .iter_mut()
            .find(|pending| {
                pending.request.id() == id && pending.thread_id == session.provider_session_id
            })
            .filter(|pending| !pending.answered)
            .ok_or(HarnessError::RequestGone)?;
        pending.answered = true;
        Ok((
            pending.rpc_id.clone(),
            pending.request.clone(),
            pending.grant.clone(),
        ))
    }

    /// The parameters that open a thread the way `setup` says.
    fn open_params(mode: &ThreadMode) -> Map<String, Value> {
        let mut params = Map::new();
        mode.open_params(&mut params);
        params
    }

    /// Reads every page of Codex's permission-profile catalog. `None` when an
    /// older server does not support it.
    fn permission_profiles(&self, directory: Option<&Path>) -> Option<Vec<Value>> {
        let folder = directory.map(|directory| directory.to_string_lossy().to_string());
        let mut profiles = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        let mut first = true;
        loop {
            let mut params = Map::new();
            if let Some(folder) = &folder {
                params.insert("cwd".to_string(), json!(folder));
            }
            if let Some(cursor) = &cursor {
                params.insert("cursor".to_string(), json!(cursor));
            }
            let response = match self.rpc("permissionProfile/list", Some(Value::Object(params))) {
                Ok(response) => response,
                Err(_) if first => return None,
                Err(_) => break,
            };
            first = false;
            if let Some(data) = response.get("data").and_then(Value::as_array) {
                profiles.extend(data.iter().cloned());
            }
            match response.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }
        Some(profiles)
    }

    fn rpc(&self, method: &str, params: Option<Value>) -> Result<Value, HarnessError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let mut message = Map::new();
        message.insert("jsonrpc".to_string(), json!("2.0"));
        message.insert("method".to_string(), json!(method));
        message.insert("id".to_string(), json!(id));
        if let Some(params) = params {
            message.insert("params".to_string(), params);
        }
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
        self.shared.in_flight.lock().insert(id, reply_tx);
        if let Err(error) = write_message(&self.shared, &Value::Object(message)) {
            self.shared.in_flight.lock().remove(&id);
            return Err(error);
        }
        match reply_rx.recv_timeout(RPC_TIMEOUT) {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(error.into_harness()),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                self.shared.in_flight.lock().remove(&id);
                Err(HarnessError::Unreachable(
                    "timed out waiting for a Codex app-server response".to_string(),
                ))
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => Err(
                HarnessError::Unreachable("the Codex app-server connection closed".to_string()),
            ),
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), HarnessError> {
        write_message(
            &self.shared,
            &json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params
            }),
        )
    }

    /// Reads `model/list` across pages, remembering the account's models and
    /// default so new and resumed threads can avoid an unavailable model in
    /// the user's config.
    fn fetch_models(&self) -> Result<ModelCatalogCache, HarnessError> {
        let mut models = Vec::new();
        let mut efforts = Vec::new();
        let mut default = None;
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        loop {
            let mut params = Map::new();
            params.insert("limit".to_string(), json!(100));
            params.insert("includeHidden".to_string(), json!(false));
            if let Some(cursor) = &cursor {
                params.insert("cursor".to_string(), json!(cursor));
            }
            let response = self.rpc("model/list", Some(Value::Object(params)))?;
            if default.is_none() {
                default = default_model(&response);
            }
            models.extend(model_catalog(&response));
            efforts.extend(effort_catalog(&response));
            match response.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }
        if default.is_none() {
            default = models.first().map(|model| model.model_id.clone());
        }
        let cache = ModelCatalogCache {
            models,
            efforts,
            default,
        };
        *self.shared.models.lock() = cache.clone();
        Ok(cache)
    }

    /// The model to name when a thread would run on `model`, if that one
    /// won't do. A config.toml model may not be offered on this account's
    /// plan (for example a paid model on the free plan): when the catalog is
    /// available, a model it doesn't have gives way to its default.
    fn instead_of(&self, model: Option<&str>) -> Option<String> {
        let cache = self.ensure_models().ok()?;
        if model.is_some_and(|model| cache.has(model)) {
            return None;
        }
        cache.default
    }

    /// The cached catalog, fetching `model/list` once when it is still empty.
    fn ensure_models(&self) -> Result<ModelCatalogCache, HarnessError> {
        let cached = self.shared.models.lock().clone();
        if !cached.models.is_empty() {
            return Ok(cached);
        }
        self.fetch_models()
    }

    fn read_items(&self, thread_id: &str) -> Result<Value, HarnessError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        loop {
            let mut params = Map::new();
            params.insert("threadId".to_string(), json!(thread_id));
            params.insert("limit".to_string(), json!(200));
            params.insert("sortDirection".to_string(), json!("asc"));
            if let Some(cursor) = &cursor {
                params.insert("cursor".to_string(), json!(cursor));
            }
            let response = self.rpc("thread/items/list", Some(Value::Object(params)))?;
            if let Some(data) = response.get("data").and_then(Value::as_array) {
                all.extend(data.iter().cloned());
            }
            match response.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }
        Ok(json!({ "data": all }))
    }

    fn read_turns(&self, thread_id: &str) -> Result<Value, HarnessError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        loop {
            let mut params = Map::new();
            params.insert("threadId".to_string(), json!(thread_id));
            params.insert("limit".to_string(), json!(200));
            params.insert("sortDirection".to_string(), json!("asc"));
            params.insert("itemsView".to_string(), json!("full"));
            if let Some(cursor) = &cursor {
                params.insert("cursor".to_string(), json!(cursor));
            }
            let response = self.rpc("thread/turns/list", Some(Value::Object(params)))?;
            if let Some(data) = response.get("data").and_then(Value::as_array) {
                all.extend(data.iter().cloned());
            }
            match response.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }
        Ok(json!({ "data": all }))
    }
}

impl Harness for CodexHarness {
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
            title_rename: true,
        }
    }

    fn events(&self) -> crossbeam_channel::Receiver<SessionUpdate> {
        self.rx.clone()
    }

    fn catalog(&self, directory: Option<&Path>) -> Result<Catalog, HarnessError> {
        let cache = match self.fetch_models() {
            Ok(cache) => cache,
            Err(error) => {
                let cached = self.shared.models.lock().clone();
                if cached.models.is_empty() {
                    return Err(error);
                }
                cached
            }
        };
        let default_model = cache.default.and_then(|default| {
            cache
                .models
                .iter()
                .find(|model| model.model_id == default)
                .cloned()
        });
        let profiles = self.permission_profiles(directory);
        let requirements = self.rpc("configRequirements/read", None).ok();
        let agents = profiles
            .as_deref()
            .map(|profiles| presets::profile_modes(profiles, requirements.as_ref()))
            .filter(|modes| !modes.is_empty())
            // A Codex too old to report profiles offers the legacy presets.
            .unwrap_or_else(|| presets::modes(requirements.as_ref()));
        Ok(Catalog {
            agents,
            default_agent: None,
            permissions: Vec::new(),
            default_model,
            models: cache.models,
            efforts: cache.efforts,
            windows: Vec::new(),
        })
    }

    fn list_sessions(&self, directory: &Path) -> Result<Vec<SessionSummary>, HarnessError> {
        let directory = directory.to_string_lossy().to_string();
        let mut summaries = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        loop {
            let mut params = Map::new();
            params.insert("cwd".to_string(), json!(directory));
            params.insert("limit".to_string(), json!(100));
            params.insert("sortKey".to_string(), json!("updated_at"));
            params.insert("sortDirection".to_string(), json!("desc"));
            params.insert(
                "sourceKinds".to_string(),
                json!(["appServer", "cli", "vscode", "exec", "unknown"]),
            );
            if let Some(cursor) = &cursor {
                params.insert("cursor".to_string(), json!(cursor));
            }
            let response = self.rpc("thread/list", Some(Value::Object(params)))?;
            summaries.extend(session_summaries(&response));
            match response.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }
        Ok(summaries)
    }

    fn create_session(
        &self,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError> {
        let directory = directory.to_string_lossy().to_string();
        let model = match &setup.model {
            Some(model) if !model.model_id.is_empty() => Some(model.model_id.clone()),
            _ => self.ensure_models().ok().and_then(|cache| cache.default),
        };
        let mode = ThreadMode::from_id(setup.mode.as_deref());
        let mut params = Self::open_params(&mode);
        params.insert("cwd".to_string(), json!(directory));
        params.insert("serviceName".to_string(), json!("openae"));
        if let Some(model) = &model {
            params.insert("model".to_string(), json!(model));
        }
        if let Some(tools) = self.shared.tools.get() {
            params.insert("dynamicTools".to_string(), own_tools::offer(&**tools));
        }
        let response = self.rpc("thread/start", Some(Value::Object(params)))?;
        let id = wire::text_of(response.pointer("/thread/id"))
            .filter(|id| !id.is_empty())
            .ok_or_else(|| HarnessError::BadResponse("thread/start returned no thread id".into()))?
            .to_string();
        let reported_model = reported_model(&response).or(model);
        let mut state = self.shared.state.lock();
        state.subscribed.insert(id.clone());
        state.threads.insert(
            id.clone(),
            ThreadSetup {
                model: setup.model.as_ref().map(|model| model.model_id.clone()),
                reported_model,
                mode: mode.clone(),
                applied_mode: Some(mode),
                effort: setup.effort.clone(),
                applied_effort: None,
            },
        );
        Ok(SessionRef {
            provider_session_id: id,
        })
    }

    fn attach(
        &self,
        session: &SessionRef,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<(), HarnessError> {
        let id = session.provider_session_id.clone();
        // Taken before the call, so a second caller doesn't resume it too
        // and events that arrive with the reply aren't dropped.
        if !self.shared.state.lock().subscribed.insert(id.clone()) {
            return Ok(());
        }
        let mode = ThreadMode::from_id(setup.mode.as_deref());
        let mut params = Self::open_params(&mode);
        params.insert("threadId".to_string(), json!(id));
        params.insert("cwd".to_string(), json!(directory.to_string_lossy()));
        params.insert("excludeTurns".to_string(), json!(true));
        match self.rpc("thread/resume", Some(Value::Object(params))) {
            Ok(response) => {
                let mut state = self.shared.state.lock();
                state.threads.insert(
                    id,
                    ThreadSetup {
                        model: setup.model.as_ref().map(|model| model.model_id.clone()),
                        reported_model: reported_model(&response),
                        mode: mode.clone(),
                        applied_mode: Some(mode),
                        effort: setup.effort.clone(),
                        applied_effort: None,
                    },
                );
                Ok(())
            }
            Err(error) => {
                self.shared.state.lock().subscribed.remove(&id);
                Err(error)
            }
        }
    }

    fn live_status(&self, session: &SessionRef) -> Result<SessionLiveStatus, HarnessError> {
        if let Some(waiting) =
            reader::first_waiting(&self.shared.state.lock(), &session.provider_session_id)
        {
            return Ok(waiting);
        }
        let response = self.rpc(
            "thread/read",
            Some(json!({ "threadId": session.provider_session_id })),
        )?;
        Ok(response
            .pointer("/thread/status")
            .map(thread_status_live)
            .unwrap_or(SessionLiveStatus::Idle))
    }

    fn held_requests(&self, session: &SessionRef) -> Result<Vec<HeldRequest>, HarnessError> {
        let state = self.shared.state.lock();
        Ok(state
            .pending
            .iter()
            .filter(|pending| !pending.answered && pending.thread_id == session.provider_session_id)
            .map(|pending| pending.request.clone())
            .collect())
    }

    fn transcript(&self, session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError> {
        let thread_id = session.provider_session_id.as_str();
        if let Ok(response) = self.read_items(thread_id) {
            return Ok(transcript_entries(&response));
        }
        if let Ok(response) = self.read_turns(thread_id) {
            return Ok(transcript_entries(&response));
        }
        let response = self.rpc(
            "thread/read",
            Some(json!({ "threadId": thread_id, "includeTurns": true })),
        )?;
        Ok(transcript_entries(&response))
    }

    fn ask_aside(
        &self,
        session: &SessionRef,
        directory: &Path,
        setup: &SessionSetup,
        prompt: &str,
        give_up: &GiveUp,
    ) -> Result<String, HarnessError> {
        aside::ask(self, session, directory, setup, prompt, give_up)
    }

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let thread_id = session.provider_session_id.clone();
        let (override_model, thread_model, mode, effort) = {
            let mut state = self.shared.state.lock();
            let thread = state.threads.entry(thread_id.clone()).or_default();
            (
                thread.model.clone(),
                thread.reported_model.clone(),
                (thread.applied_mode.as_ref() != Some(&thread.mode)).then(|| thread.mode.clone()),
                (thread.applied_effort != thread.effort).then(|| thread.effort.clone()),
            )
        };
        let model = override_model.or_else(|| self.instead_of(thread_model.as_deref()));
        let mut params = Map::new();
        params.insert("threadId".to_string(), json!(thread_id));
        params.insert(
            "input".to_string(),
            json!([{ "type": "text", "text": text }]),
        );
        if let Some(model) = &model {
            params.insert("model".to_string(), json!(model));
        }
        if let Some(mode) = &mode {
            mode.turn_params(&mut params);
        }
        if let Some(effort) = &effort {
            // Turns keep the last effort given, so going back to the
            // default means naming it.
            let level = effort.clone().or_else(|| {
                let model = model.as_deref().or(thread_model.as_deref())?;
                self.shared.models.lock().default_effort(model)
            });
            if let Some(level) = level {
                params.insert("effort".to_string(), json!(level));
            }
        }
        let response = self.rpc("turn/start", Some(Value::Object(params)))?;
        let mut state = self.shared.state.lock();
        if let Some(turn_id) = wire::text_of(response.pointer("/turn/id"))
            && state.finished_turns.get(&thread_id).map(String::as_str) != Some(turn_id)
        {
            state
                .active_turns
                .insert(thread_id.clone(), turn_id.to_string());
        }
        let thread = state.threads.entry(thread_id).or_default();
        if model.is_some() {
            thread.reported_model = model;
        }
        if mode.is_some() {
            thread.applied_mode = mode;
        }
        if let Some(effort) = effort {
            thread.applied_effort = effort;
        }
        Ok(())
    }

    fn steer(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let thread_id = &session.provider_session_id;
        let running = || {
            self.shared
                .state
                .lock()
                .active_turns
                .get(thread_id)
                .cloned()
        };
        let Some(turn_id) = running() else {
            return self.send(session, text);
        };
        let steered = self.rpc(
            "turn/steer",
            Some(json!({
                "threadId": thread_id,
                "expectedTurnId": turn_id,
                "input": [{ "type": "text", "text": text }]
            })),
        );
        match steered {
            Ok(_) => Ok(()),
            // The turn ended while the message was on its way.
            Err(HarnessError::BadResponse(why))
                if why.contains("no active turn") || running().as_ref() != Some(&turn_id) =>
            {
                self.send(session, text)
            }
            Err(error) => Err(error),
        }
    }

    fn interrupt(&self, session: &SessionRef) -> Result<(), HarnessError> {
        let thread_id = session.provider_session_id.clone();
        let turn_id = self
            .shared
            .state
            .lock()
            .active_turns
            .get(&thread_id)
            .cloned();
        let Some(turn_id) = turn_id else {
            return Ok(());
        };
        self.rpc(
            "turn/interrupt",
            Some(json!({ "threadId": thread_id, "turnId": turn_id })),
        )?;
        Ok(())
    }

    /// All threads share one server, so only what this one runs is ended.
    fn end_all(&self, session: &SessionRef, background: &[String]) {
        let turn = self.interrupt(session);
        let commands = background
            .iter()
            .map(|process| self.stop_activity(session, "", Some(process)));
        for error in std::iter::once(turn)
            .chain(commands)
            .filter_map(Result::err)
        {
            host::log::warn("codex", format_args!("couldn't end work: {error}"));
        }
    }

    /// Ends a command that runs on in the background.
    fn stop_activity(
        &self,
        session: &SessionRef,
        _activity_id: &str,
        stop_handle: Option<&str>,
    ) -> Result<(), HarnessError> {
        let process = stop_handle.ok_or_else(|| {
            HarnessError::BadResponse("activity carries no stop handle".to_string())
        })?;
        let ended = self.rpc(
            "thread/backgroundTerminals/terminate",
            Some(json!({
                "threadId": session.provider_session_id,
                "processId": process,
            })),
        )?;
        if ended.get("terminated").and_then(Value::as_bool) == Some(false) {
            return Err(HarnessError::BadResponse(
                "Codex has no such command running".to_string(),
            ));
        }
        Ok(())
    }

    fn decide(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError> {
        let own_tool = {
            let state = self.shared.state.lock();
            let pending = state.pending.iter();
            pending
                .filter(|pending| pending.request.id() == request_id)
                .find_map(|pending| pending.own_tool.clone())
        };
        let (rpc_id, request, grant) = self.claim_pending(session, request_id)?;
        if !matches!(request, HeldRequest::Permission(_)) {
            return Err(HarnessError::BadResponse(format!(
                "Codex request {request_id} is a question, not a permission"
            )));
        }
        if let Some(call) = own_tool {
            own_tools::decided(&self.shared, session, &rpc_id, request_id, call, decision);
            return Ok(());
        }
        let response = match grant {
            Some(access) => match decision {
                PermissionDecision::AllowOnce => json!({ "permissions": access, "scope": "turn" }),
                PermissionDecision::AllowAlways => {
                    json!({ "permissions": access, "scope": "session" })
                }
                PermissionDecision::Deny => json!({ "permissions": {}, "scope": "turn" }),
            },
            None => json!({ "decision": match decision {
                PermissionDecision::AllowOnce => "accept",
                PermissionDecision::AllowAlways => "acceptForSession",
                PermissionDecision::Deny => "decline",
            } }),
        };
        respond_json(&self.shared, &rpc_id, &response)?;
        let _ = self.shared.tx.send(SessionUpdate {
            session: session.clone(),
            event: AgentEvent::PermissionSettled {
                id: request_id.to_string(),
            },
        });
        Ok(())
    }

    fn answer(
        &self,
        session: &SessionRef,
        question_id: &str,
        answers: BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError> {
        let (rpc_id, request, _) = self.claim_pending(session, question_id)?;
        if !matches!(request, HeldRequest::Question(_)) {
            return Err(HarnessError::BadResponse(format!(
                "Codex request {question_id} is a permission, not a question"
            )));
        }
        respond_json(&self.shared, &rpc_id, &answers_payload(&answers))?;
        let _ = self.shared.tx.send(SessionUpdate {
            session: session.clone(),
            event: AgentEvent::QuestionSettled {
                id: question_id.to_string(),
            },
        });
        Ok(())
    }

    fn set_model(&self, session: &SessionRef, model: &ModelRef) -> Result<(), HarnessError> {
        if model.model_id.is_empty() {
            return Err(HarnessError::BadResponse(
                "Codex model id is empty".to_string(),
            ));
        }
        self.edit_thread(session, |thread| {
            thread.model = Some(model.model_id.clone())
        });
        Ok(())
    }

    fn set_agent(&self, session: &SessionRef, agent: &AgentKindRef) -> Result<(), HarnessError> {
        if agent.id.trim().is_empty() {
            return Err(HarnessError::BadResponse(
                "Codex permission mode id is empty".to_string(),
            ));
        }
        let mode = ThreadMode::from_id(Some(&agent.id));
        self.edit_thread(session, |thread| thread.mode = mode);
        Ok(())
    }

    fn set_effort(&self, session: &SessionRef, effort: Option<&str>) -> Result<(), HarnessError> {
        self.edit_thread(session, |thread| thread.effort = effort.map(str::to_string));
        Ok(())
    }

    fn write_title(
        &self,
        _session: &SessionRef,
        directory: &Path,
        message: &str,
        give_up: &GiveUp,
    ) -> Result<Option<String>, HarnessError> {
        aside::write_title(self, directory, message, give_up)
    }

    fn set_title(&self, session: &SessionRef, title: &str) -> Result<(), HarnessError> {
        self.rpc(
            "thread/name/set",
            Some(json!({ "threadId": session.provider_session_id, "name": title })),
        )?;
        Ok(())
    }
}

impl CodexHarness {
    /// Changes what the thread runs with from its next turn on.
    fn edit_thread(&self, session: &SessionRef, edit: impl FnOnce(&mut ThreadSetup)) {
        let mut state = self.shared.state.lock();
        edit(
            state
                .threads
                .entry(session.provider_session_id.clone())
                .or_default(),
        );
    }
}

/// The model an opened thread says it runs.
fn reported_model(response: &Value) -> Option<String> {
    wire::text_of(response.get("model"))
        .or_else(|| wire::text_of(response.pointer("/thread/model")))
        .map(str::to_string)
}
