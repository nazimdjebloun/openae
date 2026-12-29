//! The Antigravity adapter: drives `agy acp --process-per-session` over the
//! Agent Client Protocol (ACP), newline-delimited JSON-RPC on stdin/stdout.
//!
//! Each openAE session owns one isolated `agy acp --process-per-session`
//! process. Antigravity keeps its sessions on disk, so closing or restarting a
//! process loses nothing; [`AntigravityHarness::attach`] loads the same
//! session again and its replayed updates reconstruct the transcript.
//!
//! Antigravity has one mode axis exposed through ACP (`default`,
//! `accept-edits`, `auto`, `plan`) plus model and `thought_level` config
//! options. The wire work is split by concern: [`session`] owns the ACP
//! process and session state, [`events`] maps server requests and
//! notifications into universal events, [`data`] parses catalog and session
//! payloads, [`transcript`] reconstructs replayed history, [`wire`] holds
//! shared JSON helpers, and [`own_tools`] bridges openAE's own tools.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicI64;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use crate::aside::GiveUp;
use crate::events::{
    AgentEvent, AgentKindRef, Catalog, FormValue, HeldRequest, ModelRef, PermissionDecision,
    SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate, TranscriptEntry,
};
use crate::harness::{Capabilities, Harness, HarnessError, HarnessOptions, SessionSetup};

/// How long a normal request waits for Antigravity's answer.
const RPC_TIMEOUT: Duration = Duration::from_secs(120);
/// How long one prompt turn may take.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
/// Program name of the installed Antigravity CLI.
const PROGRAM: &str = "agy";

mod data;
mod events;
mod own_tools;
mod session;
#[cfg(test)]
mod tests;
mod transcript;
mod wire;

use own_tools::OwnTools;

use self::data::{antigravity_modes, parse_models, parse_session_list};
use self::events::{choose_option, finish_prompt};
use self::session::{
    CatalogState, PendingReply, RpcError, Session, SessionState, run_reader, run_stderr,
    set_effort_live, set_mode_live,
};
use self::transcript::transcript_from_updates;
use self::wire::truncate;

/// Official modes/default learned from ACP `session/new`/`session/load`, shared
/// so Settings → Providers can show them before a chat session is opened. The
/// cache is tied to the `agy` program stamp so an upgrade in the same process
/// drops stale modes, and it can be cleared when the account changes.
#[derive(Clone)]
struct LearnedModes {
    modes: Vec<AgentKindRef>,
    default_agent: Option<String>,
    stamp: Option<host::process::ProgramStamp>,
}

fn learned_cell() -> &'static Mutex<Option<LearnedModes>> {
    static CELL: OnceLock<Mutex<Option<LearnedModes>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

/// Drops modes learned from ACP, for example after an account switch or
/// logout.
pub fn clear_learned_modes() {
    *learned_cell().lock() = None;
}

/// The known fallback modes (including Full access) before ACP reports the
/// official list.
pub fn fallback_modes() -> Vec<AgentKindRef> {
    antigravity_modes()
}

/// The latest official modes reported by ACP, plus the default learned from
/// `session/new` (if any session has reported it yet). A different installed
/// `agy` program makes the cached answer stale.
pub fn learned_modes() -> Option<(Vec<AgentKindRef>, Option<String>)> {
    let now = host::process::program_stamp(PROGRAM);
    let mut cell = learned_cell().lock();
    if cell.as_ref().is_some_and(|learned| learned.stamp != now) {
        *cell = None;
        return None;
    }
    cell.as_ref()
        .map(|learned| (learned.modes.clone(), learned.default_agent.clone()))
}

fn record_learned_modes(
    modes: Vec<AgentKindRef>,
    default_agent: Option<String>,
    update_default: bool,
) {
    let mut cell = learned_cell().lock();
    let existing_default = cell
        .as_ref()
        .and_then(|learned| learned.default_agent.clone());
    let default_agent = if update_default {
        default_agent
    } else {
        existing_default
    };
    *cell = Some(LearnedModes {
        modes,
        default_agent,
        stamp: host::process::program_stamp(PROGRAM),
    });
}

/// A connection to the local Antigravity CLI.
pub struct AntigravityHarness {
    tx: Sender<SessionUpdate>,
    rx: Receiver<SessionUpdate>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    directories: Mutex<HashMap<String, PathBuf>>,
    catalog: Arc<Mutex<CatalogState>>,
    tools: Option<Arc<OwnTools>>,
    disable_telemetry: std::sync::atomic::AtomicBool,
    skip_permissions: std::sync::atomic::AtomicBool,
}

impl Drop for AntigravityHarness {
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

impl AntigravityHarness {
    /// Checks that `agy` is on PATH and creates a lazy harness.
    pub fn start() -> Result<Self, HarnessError> {
        if host::process::find_program(PROGRAM).is_none() {
            return Err(HarnessError::Unreachable(
                "could not run `agy`: not found on PATH".to_string(),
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
            disable_telemetry: std::sync::atomic::AtomicBool::new(false),
            skip_permissions: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Applies provider-wide launch options from openAE's settings.
    #[must_use]
    pub fn with_options(self, options: HarnessOptions) -> Self {
        self.disable_telemetry.store(
            options.disable_telemetry,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.skip_permissions.store(
            options.skip_permissions,
            std::sync::atomic::Ordering::Relaxed,
        );
        self
    }

    /// The ACP launch arguments for one process. Skip-permissions applies only
    /// to interactive session processes, never metadata reads.
    fn acp_args(
        disable_telemetry: bool,
        skip_permissions: bool,
        interactive: bool,
    ) -> Vec<&'static str> {
        let mut args = vec!["acp", "--process-per-session"];
        if disable_telemetry {
            args.push("--disable-telemetry");
        }
        if interactive && skip_permissions {
            args.push("--dangerously-skip-permissions");
        }
        args
    }

    /// The `agy models` metadata arguments; launch-only flags never go here.
    fn models_args() -> [&'static str; 1] {
        ["models"]
    }

    /// Offers openAE's own tools to sessions started from now on.
    #[must_use]
    pub fn with_tools(mut self, tools: Arc<dyn crate::tools::Toolbox>) -> Self {
        self.tools = OwnTools::new(tools);
        if self.tools.is_none() {
            host::log::warn(
                "antigravity",
                "couldn't start openAE's local tool bridge; Antigravity chats run without openAE tools",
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

    /// Opens one Antigravity ACP process in `directory` and authenticates it.
    fn connect_process(
        &self,
        directory: &Path,
        tx: Sender<SessionUpdate>,
        interactive: bool,
    ) -> Result<Arc<Session>, HarnessError> {
        let mut command = host::process::command(PROGRAM);
        command.args(Self::acp_args(
            self.disable_telemetry
                .load(std::sync::atomic::Ordering::Relaxed),
            self.skip_permissions
                .load(std::sync::atomic::Ordering::Relaxed),
            interactive,
        ));
        command
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            HarnessError::Unreachable(format!("failed to start Antigravity: {error}"))
        })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            host::process::kill_tree(&mut child);
            return Err(HarnessError::Unreachable(
                "Antigravity opened no input or output".to_string(),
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
                .name("openae-agent-antigravity-stderr".to_string())
                .spawn(move || run_stderr(stderr, stderr_session));
        }
        let reader_session = session.clone();
        let started = std::thread::Builder::new()
            .name("openae-agent-antigravity-reader".to_string())
            .spawn(move || run_reader(stdout, reader_session));
        if started.is_err() {
            session.stop();
            return Err(HarnessError::Unreachable(
                "failed to start the Antigravity reader thread".to_string(),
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
        if let Some(version) = init.get("protocolVersion").and_then(Value::as_u64)
            && version != 1
        {
            session.stop();
            return Err(HarnessError::Failed(format!(
                "agy acp negotiated unsupported protocol version {version}"
            )));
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
            "Antigravity session {} is not attached",
            session.provider_session_id
        )))
    }

    fn catalog_from_cli(&self) -> Result<Catalog, HarnessError> {
        // `agy models` rejects --disable-telemetry (verified against 1.6.4);
        // the flag applies to `agy acp` sessions only.
        let output = host::process::command(PROGRAM)
            .args(Self::models_args())
            .output()
            .map_err(|error| {
                HarnessError::Unreachable(format!("could not run `agy models`: {error}"))
            })?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stderr);
            return Err(HarnessError::Failed(format!(
                "`agy models` failed: {}",
                truncate(text.trim(), 240)
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let (models, parsed_efforts, default_id) = parse_models(&text);
        if models.is_empty() {
            return Err(HarnessError::BadResponse(
                "Antigravity reported no models".to_string(),
            ));
        }
        let default_model = default_id
            .and_then(|id| models.iter().find(|model| model.model_id == id).cloned())
            .or_else(|| models.first().cloned());
        let mut state = self.catalog.lock();
        let mut efforts = parsed_efforts;
        for learned in state.learned_efforts.values() {
            if learned.provider_id == "google"
                && models
                    .iter()
                    .any(|model| model.model_id == learned.model_id)
            {
                efforts.retain(|effort| effort.model_id != learned.model_id);
                efforts.push(learned.clone());
            }
        }
        // `agy models` does not expose modes and the CLI has no mode-only ACP
        // call, so until a session reports the official list use the known
        // fallback modes (default is first, Full access is appended).
        let learned = learned_modes();
        let agents = state
            .modes
            .clone()
            .or_else(|| learned.as_ref().map(|(modes, _)| modes.clone()))
            .unwrap_or_else(antigravity_modes);
        let default_agent = state
            .default_agent
            .clone()
            .or_else(|| learned.and_then(|(_, default)| default))
            .or_else(|| Some("default".to_string()));
        let catalog = Catalog {
            agents,
            default_agent,
            permissions: Vec::new(),
            models,
            efforts,
            windows: Vec::new(),
            default_model,
        };
        state.catalog = Some(catalog.clone());
        Ok(catalog)
    }

    /// Applies the session's chosen mode, model and effort. Returns whether
    /// the ACP response changed the catalog's effort options.
    fn apply_setup(
        &self,
        session: &Session,
        session_id: &str,
        setup: &SessionSetup,
    ) -> Result<bool, HarnessError> {
        let mut catalog_changed = false;
        if let Some(mode) = &setup.mode {
            let current = session.state.lock().mode.clone();
            if current.as_deref() != Some(mode.as_str()) {
                set_mode_live(session, session_id, mode)?;
                session.state.lock().mode = Some(mode.clone());
            }
        }
        if let Some(model) = &setup.model {
            let needs_switch = session.state.lock().model.as_deref() != Some(&model.model_id);
            if needs_switch {
                let response = session
                    .request(
                        "session/set_config_option",
                        json!({
                            "sessionId": session_id,
                            "configId": "model",
                            "value": model.model_id,
                        }),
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
                    "antigravity",
                    format_args!(
                        "Antigravity did not offer reasoning effort {effort} for this model; using its default"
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

impl Harness for AntigravityHarness {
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
            title_rename: false,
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
        let session = self.connect_process(directory, tx, false)?;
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
        let session = self.connect_process(directory, self.tx.clone(), true)?;
        session.state.lock().directory = directory.to_path_buf();
        let params = json!({
            "cwd": directory.to_string_lossy(),
            "mcpServers": self.tool_servers(&session),
        });
        let response = match session.request("session/new", params, RPC_TIMEOUT) {
            Ok(response) => response,
            Err(error) => {
                session.stop();
                return Err(error.into_harness());
            }
        };
        let Some(id) = response
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            session.stop();
            return Err(HarnessError::BadResponse(
                "Antigravity opened a session without an id".to_string(),
            ));
        };
        {
            let mut state = session.state.lock();
            session.apply_modes(&mut state, &response, true);
            session.apply_config_options(&mut state, &response);
            // The store learns the session's options when the first prompt
            // goes out, once the session is linked to its conversation.
            state.catalog_pending = true;
        }
        let learned = {
            let state = session.catalog.lock();
            (state.modes.clone(), state.default_agent.clone())
        };
        if let Some(modes) = learned.0 {
            record_learned_modes(modes, learned.1, true);
        }
        *session.id.lock() = id.clone();
        if let Err(error) = self.apply_setup(&session, &id, setup) {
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
        let session = self.connect_process(directory, self.tx.clone(), true)?;
        *session.id.lock() = id.to_string();
        session.state.lock().directory = directory.to_path_buf();
        let params = json!({
            "sessionId": id,
            "cwd": directory.to_string_lossy(),
            "mcpServers": self.tool_servers(&session),
        });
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
        let config_reported = response.get("configOptions").is_some()
            || response.get("config_options").is_some()
            || response.get("modes").is_some();
        let mut catalog_changed = {
            let mut state = session.state.lock();
            state.loading_replay = false;
            if let Some(title) = state.replay.iter().rev().find_map(|update| {
                let info = update
                    .get("sessionInfoUpdate")
                    .or_else(|| update.get("session_info_update"))
                    .unwrap_or(update);
                info.get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
            }) {
                state.reported_title = Some(title.to_string());
            }
            session.apply_modes(&mut state, &response, false);
            session.apply_config_options(&mut state, &response)
        };
        let learned = {
            let state = session.catalog.lock();
            (state.modes.clone(), state.default_agent.clone())
        };
        if let Some(modes) = learned.0 {
            record_learned_modes(modes, learned.1, false);
        }
        match self.apply_setup(&session, id, setup) {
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
            .name("openae-agent-antigravity-prompt".to_string())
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
                HarnessError::Unreachable(format!(
                    "failed to start Antigravity prompt thread: {error}"
                ))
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
        // Antigravity accepts another prompt while a turn runs as steering.
        let session_clone = live.clone();
        let text = text.to_string();
        std::thread::Builder::new()
            .name("openae-agent-antigravity-steer".to_string())
            .spawn(move || {
                if let Err(error) = session_clone.request(
                    "session/prompt",
                    json!({
                        "sessionId": id,
                        "prompt": [{ "type": "text", "text": text }],
                    }),
                    PROMPT_TIMEOUT,
                ) {
                    session_clone.emit(AgentEvent::Notice {
                        text: error.into_harness().to_string(),
                        level: crate::events::NoticeLevel::Warning,
                    });
                }
            })
            .map_err(|error| {
                HarnessError::Unreachable(format!(
                    "failed to start Antigravity steer thread: {error}"
                ))
            })?;
        Ok(())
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
                rpc_id, options, ..
            } => {
                let result = match choose_option(&options, decision) {
                    Some(option_id) => json!({
                        "outcome": { "outcome": "selected", "optionId": option_id }
                    }),
                    None => json!({
                        "outcome": { "outcome": "cancelled" }
                    }),
                };
                session.respond(&rpc_id, result)?;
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
            if let PendingReply::Question {
                keys,
                elicitation: Some(properties),
                ..
            } = &state.pending[index].1
                && let Some(props) = properties.as_object()
            {
                for (key, _) in keys {
                    let Some(FormValue::Choices(picked)) = answers.get(key) else {
                        continue;
                    };
                    let schema = props.get(key);
                    let kind = schema
                        .and_then(|prop| prop.get("type"))
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    let has_enum = kind != "array"
                        && schema
                            .and_then(|prop| prop.get("enum"))
                            .and_then(Value::as_array)
                            .is_some_and(|items| !items.is_empty());
                    if has_enum && picked.len() > 1 {
                        return Err(HarnessError::BadResponse(
                            "single-choice question expects at most one answer".to_string(),
                        ));
                    }
                }
            }
            state.pending.remove(index).1
        };
        match pending {
            PendingReply::Question {
                rpc_id,
                keys,
                elicitation,
                ..
            } => {
                if let Some(properties) = elicitation {
                    let props = properties.as_object();
                    let mut content = Map::new();
                    for (key, _) in keys {
                        let Some(value) = answers.get(&key) else {
                            continue;
                        };
                        let schema = props.and_then(|props| props.get(&key));
                        let kind = schema
                            .and_then(|prop| prop.get("type"))
                            .and_then(Value::as_str)
                            .unwrap_or("string");
                        let enum_values = if kind == "array" {
                            schema.and_then(|prop| prop.pointer("/items/enum"))
                        } else {
                            schema.and_then(|prop| prop.get("enum"))
                        };
                        let choices = enum_values
                            .and_then(Value::as_array)
                            .map(|items| !items.is_empty())
                            .unwrap_or(false);
                        let encoded = match value {
                            FormValue::Bool(flag) if kind == "boolean" => json!(flag),
                            FormValue::Number(number) if matches!(kind, "integer" | "number") => {
                                json!(number)
                            }
                            FormValue::Choices(picked) if choices => {
                                if kind == "array" {
                                    json!(picked)
                                } else if let Some(picked) = picked.first() {
                                    json!(picked)
                                } else {
                                    // An optional choice left empty is omitted
                                    // from the accepted content.
                                    continue;
                                }
                            }
                            FormValue::Choices(picked) => {
                                json!(picked.first().cloned().unwrap_or_default())
                            }
                            FormValue::Text(text) if kind == "boolean" => {
                                json!(text.eq_ignore_ascii_case("true") || text == "Yes")
                            }
                            FormValue::Text(text) => json!(text),
                            FormValue::Bool(flag) => json!(if *flag { "Yes" } else { "No" }),
                            FormValue::Number(number) => json!(number.to_string()),
                        };
                        content.insert(key, encoded);
                    }
                    session.respond(&rpc_id, json!({ "action": "accept", "content": content }))?;
                } else {
                    let mut result_answers = Map::new();
                    for (key, question_text) in keys {
                        let Some(value) = answers.get(&key) else {
                            continue;
                        };
                        let picked: Vec<String> = match value {
                            FormValue::Text(text) => vec![text.clone()],
                            FormValue::Bool(flag) => {
                                vec![if *flag { "Yes" } else { "No" }.to_string()]
                            }
                            FormValue::Number(number) => vec![number.to_string()],
                            FormValue::Choices(choices) => choices.clone(),
                        };
                        result_answers.insert(question_text, json!(picked));
                    }
                    session.respond(
                        &rpc_id,
                        json!({ "outcome": "accepted", "answers": result_answers }),
                    )?;
                }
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
                "Antigravity model id is empty".to_string(),
            ));
        }
        let session = self.session_shared(session)?;
        let response = session
            .request(
                "session/set_config_option",
                json!({
                    "sessionId": session.id(),
                    "configId": "model",
                    "value": model.model_id,
                }),
                RPC_TIMEOUT,
            )
            .map_err(RpcError::into_harness)?;
        let changed = {
            let mut state = session.state.lock();
            if state.model.as_deref() != Some(model.model_id.as_str()) {
                state.effort_levels.clear();
                state.effort_model = None;
            }
            state.model = Some(model.model_id.clone());
            session.apply_config_options(&mut state, &response)
        };
        if changed {
            session.emit(AgentEvent::CatalogChanged);
        }
        Ok(())
    }
    fn set_options(&self, options: HarnessOptions) {
        self.disable_telemetry.store(
            options.disable_telemetry,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.skip_permissions.store(
            options.skip_permissions,
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    fn set_agent(&self, session: &SessionRef, agent: &AgentKindRef) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        set_mode_live(&session, &session.id(), &agent.id)?;
        session.state.lock().mode = Some(agent.id.clone());
        Ok(())
    }
    fn set_effort(&self, session: &SessionRef, effort: Option<&str>) -> Result<(), HarnessError> {
        let session = self.session_shared(session)?;
        let level = match effort {
            Some(level) => {
                if !session.state.lock().offers_effort(level) {
                    return Err(HarnessError::BadResponse(format!(
                        "Antigravity's current model does not offer reasoning effort {level}"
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
        // Antigravity titles its own sessions automatically; openAE reads the title
        // from the provider's session list.
        Ok(None)
    }

    fn set_title(&self, _session: &SessionRef, _title: &str) -> Result<(), HarnessError> {
        // Antigravity's ACP server has no method to rename a session.
        Err(HarnessError::BadResponse(
            "Antigravity cannot rename sessions through ACP".to_string(),
        ))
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
