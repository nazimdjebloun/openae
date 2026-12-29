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
//!
//! The wire work is split by concern: [`session`] owns the ACP process and
//! session state, [`events`] maps server requests and notifications into
//! universal events, [`data`] parses catalog and session payloads,
//! [`transcript`] reconstructs replayed history, [`wire`] holds shared JSON
//! helpers, and [`own_tools`] bridges openAE's own tools.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use crate::aside::GiveUp;
use crate::events::{
    AgentEvent, AgentKindRef, Catalog, FormValue, HeldRequest, ModelRef, PermissionDecision,
    SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate, TranscriptEntry,
};
use crate::harness::{Capabilities, Harness, HarnessError, SessionSetup};

/// How long a normal request waits for Grok's answer.
const RPC_TIMEOUT: Duration = Duration::from_secs(120);
/// How long one prompt turn may take.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
/// Program name of the installed Grok CLI.
const PROGRAM: &str = "grok";

mod data;
mod events;
mod own_tools;
mod session;
#[cfg(test)]
mod tests;
mod transcript;
mod wire;

use own_tools::OwnTools;
pub use own_tools::run_mcp_bridge;

use self::data::{grok_modes, grok_permissions, parse_models, parse_session_list};
use self::events::{choose_option, finish_prompt};
use self::session::{
    CatalogState, PendingReply, RpcError, Session, SessionState, authenticate, new_uuid,
    run_reader, run_stderr, set_effort_live, set_permission_live,
};
use self::transcript::transcript_from_updates;
use self::wire::truncate;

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
            agents: state.modes.clone().unwrap_or_else(grok_modes),
            default_agent: state.default_agent.clone(),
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
            title_rename: true,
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
            session.apply_modes(&mut state, &response, true);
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
        let config_reported = response.get("configOptions").is_some()
            || response.get("config_options").is_some()
            || response.get("modes").is_some();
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
            let modes_changed = session.apply_modes(&mut state, &response, false);
            modes_changed | session.apply_config_options(&mut state, &response)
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
