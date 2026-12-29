//! The OpenCode adapter: drives the OpenCode server over its official
//! HTTP API.
//!
//! OpenCode runs one shared background server per user that every local
//! client connects to, so openAE joins it rather than spawning anything
//! (the [CLI docs](https://opencode.ai/docs/cli/) cover the service and
//! its `--server` escape hatch). Every route and event shape below comes
//! from the OpenAPI document OpenCode publishes at
//! <https://opencode.ai/docs/openapi.json>; re-check it when a request
//! comes back with a shape this code did not expect.
//!
//! Sessions live on the server: openAE closes a chat tab by simply
//! dropping its observer — the agent keeps running, and
//! [`OpenCodeHarness::attach`] (via the [`Harness`] trait) observes the
//! same session again later, replaying its history with `transcript`.
//!
//! The wire work is split by concern: [`events`] maps the event stream,
//! [`data`] reads the session and transcript payloads, [`own_tools`] offers
//! openAE's own tools, and [`wire`] holds the small JSON helpers they share.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use crate::aside::GiveUp;
use crate::events::{
    AgentEvent, AgentKindRef, Catalog, FormValue, HeldRequest, ModelRef, NoticeLevel,
    PermissionDecision, SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate,
    TranscriptEntry, TranscriptItem,
};
use crate::harness::{Capabilities, Harness, HarnessError, SessionSetup, works_there};
use crate::tools::Toolbox;

mod aside;
mod data;
mod events;
mod own_tools;
mod wire;

use self::data::{Ends, transcript_items as parse_transcript_items};
pub use self::data::{
    agent_catalog, effort_catalog, model_catalog, permission_catalog, session_summaries,
    transcript_entries, transcript_items,
};
use self::events::{EventStream, Lineage, permission_request, question};
pub use self::events::{
    job_activity, map_event, map_stream_event, map_update, parse_sse_line, shell_activity,
};
use self::own_tools::OwnTools;
use self::wire::{array_of, encode_query, parse_json, text_of};

/// How often, and how far apart, a session whose jobs were cancelled is told
/// to stop once more.
const WAKE_CHECKS: usize = 5;
const WAKE_PAUSE: Duration = Duration::from_millis(150);

/// A connection to the OpenCode server.
pub struct OpenCodeHarness {
    base: String,
    http: ureq::Agent,
    /// The Authorization header when the server runs with a password
    /// (the shared v2 service always does).
    auth: Option<String>,
    tx: crossbeam_channel::Sender<SessionUpdate>,
    rx: crossbeam_channel::Receiver<SessionUpdate>,
    /// The provider session ids this harness observes; the event stream
    /// carries every session's events, so only these pass the filter.
    subscribed: Arc<Mutex<BTreeSet<String>>>,
    /// The folder of each session here: what it waits for is asked by folder.
    directories: Mutex<HashMap<String, String>>,
    /// Which sessions are subagents of which, and who asked what.
    lineage: Arc<Mutex<Lineage>>,
    stop: Arc<AtomicBool>,
    /// openAE's own tools, when it offers any.
    tools: Option<Arc<OwnTools>>,
}

impl Drop for OpenCodeHarness {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(tools) = &self.tools {
            tools.close();
        }
    }
}

impl OpenCodeHarness {
    /// Connect to the OpenCode service the user's CLI runs, discovering
    /// its address and password instead of assuming a port: the shared
    /// background service picks an arbitrary local port, and the v2
    /// server requires HTTP Basic auth. `opencode service status` names
    /// the address (starting the service when it is not running yet)
    /// and `opencode service get password` gives the password.
    pub fn discover() -> Result<Self, HarnessError> {
        // The service address and password stay stable while the per-user
        // OpenCode service runs. Remember them for this process so a second
        // window or project reconnect skips the CLI discovery process spawns;
        // a changed or restarted service fails the ping and rediscovers.
        /// The service's address and password.
        type Service = (String, Option<String>);
        static DISCOVERED: std::sync::OnceLock<Mutex<Option<Service>>> = std::sync::OnceLock::new();
        let cache = DISCOVERED.get_or_init(|| Mutex::new(None));
        if let Some((base, password)) = cache.lock().clone()
            && let Ok(harness) = Self::connect_with_password(base.clone(), password.clone())
        {
            return Ok(harness);
        }
        *cache.lock() = None;
        let mut url = opencode_cli(&["service", "status"])
            .ok()
            .and_then(|output| service_url(&output));
        if url.is_none() {
            url = opencode_cli(&["service", "start"])
                .ok()
                .and_then(|output| service_url(&output));
        }
        if url.is_none() {
            url = opencode_cli(&["service", "status"])
                .ok()
                .and_then(|output| service_url(&output));
        }
        let base = url.ok_or_else(|| {
            HarnessError::Unreachable(
                "the OpenCode service reported no local address; is `opencode` installed?".into(),
            )
        })?;
        let password = opencode_cli(&["service", "get", "password"])
            .ok()
            .map(|output| output.trim().to_string())
            .filter(|password| !password.is_empty());
        let harness = Self::connect_with_password(base.clone(), password.clone())?;
        *cache.lock() = Some((base, password));
        Ok(harness)
    }

    /// Connect to a running OpenCode server, for example
    /// `http://127.0.0.1:4096` (the shared background service's
    /// address). `GET /api/info` confirms the server is there before
    /// the harness subscribes to its event stream.
    pub fn connect(base_url: impl Into<String>) -> Result<Self, HarnessError> {
        Self::connect_with_password(base_url, None)
    }

    /// Connect with the shared service's password: every request
    /// authorizes as HTTP Basic user `opencode`, which the v2 server
    /// requires.
    pub fn connect_with_password(
        base_url: impl Into<String>,
        password: Option<String>,
    ) -> Result<Self, HarnessError> {
        let harness = Self::new(base_url, password);
        let info = harness.get_json("/api/info")?;
        let version = text_of(info.get("version"))
            .unwrap_or("unknown")
            .to_string();
        let _ = harness.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: String::new(),
            },
            event: AgentEvent::Notice {
                text: format!("Connected to OpenCode {version}"),
                level: NoticeLevel::Info,
            },
        });
        harness.spawn_event_stream()?;
        Ok(harness)
    }

    fn new(base_url: impl Into<String>, password: Option<String>) -> Self {
        let base = base_url.into();
        let base = base.trim_end_matches('/').to_string();
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            base,
            http: agent(),
            auth: password.map(|password| authorization(&password)),
            tx,
            rx,
            subscribed: Arc::new(Mutex::new(BTreeSet::new())),
            directories: Mutex::default(),
            lineage: Arc::new(Mutex::new(Lineage::default())),
            stop: Arc::new(AtomicBool::new(false)),
            tools: None,
        }
    }

    /// Gives the agents `tools` in the chats openAE opens from now on.
    pub fn with_tools(mut self, tools: Arc<dyn Toolbox>) -> Self {
        self.tools = Some(Arc::new(OwnTools {
            toolbox: tools,
            base: self.base.clone(),
            auth: self.auth.clone(),
            tx: self.tx.clone(),
            subscribed: self.subscribed.clone(),
            lineage: self.lineage.clone(),
            stop: self.stop.clone(),
            state: Mutex::default(),
        }));
        self
    }

    fn spawn_event_stream(&self) -> Result<(), HarnessError> {
        let stream = EventStream {
            base: self.base.clone(),
            http: self.http.clone(),
            auth: self.auth.clone(),
            tx: self.tx.clone(),
            subscribed: self.subscribed.clone(),
            lineage: self.lineage.clone(),
            stop: self.stop.clone(),
        };
        // Not joined: it may be waiting on the server, and ends by itself
        // at the next event once `stop` is set.
        std::thread::Builder::new()
            .name("openae-agent-opencode-sse".into())
            .spawn(move || stream.run())
            .map_err(|error| {
                HarnessError::Unreachable(format!(
                    "failed to start the OpenCode event thread: {error}"
                ))
            })?;
        Ok(())
    }

    /// Waits until the server has read the folder `location` names. One it
    /// sees for the first time has no agents and no models for a moment, and
    /// it doesn't say so. Its plugins, of which it has many of its own, are
    /// what OpenCode's own commands go by too.
    fn wait_for_folder(&self, location: &str) {
        /// As long as OpenCode itself waits.
        const LONGEST: Duration = Duration::from_secs(5);
        const LOOK: Duration = Duration::from_millis(25);
        let until = Instant::now() + LONGEST;
        while let Ok(plugins) = self.get_json(&format!("/api/plugin{location}")) {
            let ready = array_of(&plugins, "data").is_some_and(|plugins| !plugins.is_empty());
            if ready || Instant::now() >= until {
                return;
            }
            std::thread::sleep(LOOK);
        }
    }

    fn get_json(&self, path: &str) -> Result<Value, HarnessError> {
        let url = format!("{}{}", self.base, path);
        let mut request = self.http.get(&url);
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        let text = self.status_checked(request.call())?;
        parse_json(&text)
    }

    /// `body` of `None` posts without one (routes that answer with only
    /// a status code).
    fn post_json(&self, path: &str, body: Option<Value>) -> Result<Value, HarnessError> {
        let url = format!("{}{}", self.base, path);
        let mut request = self.http.post(&url);
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        let text = match body {
            Some(body) => self.status_checked(request.send_json(body))?,
            None => self.status_checked(request.send_empty())?,
        };
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        parse_json(&text)
    }

    /// Changes what `body` names and leaves the rest; the answer is discarded.
    fn patch_json(&self, path: &str, body: Value) -> Result<(), HarnessError> {
        let url = format!("{}{}", self.base, path);
        let mut request = self.http.patch(&url);
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        self.status_checked(request.send_json(body))?;
        Ok(())
    }

    /// Sends a DELETE (used to stop a shell); the body is discarded.
    fn delete_json(&self, path: &str) -> Result<Value, HarnessError> {
        let url = format!("{}{}", self.base, path);
        let mut request = self.http.delete(&url);
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        let text = self.status_checked(request.call())?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        parse_json(&text)
    }

    /// Turns one request outcome into the body text, mapping HTTP error
    /// statuses to [`HarnessError::Status`] with the backend's own body.
    fn status_checked(
        &self,
        outcome: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<String, HarnessError> {
        let response = outcome.map_err(request_error)?;
        let status = response.status().as_u16();
        let text = body_text(response);
        if status >= 400 {
            return Err(HarnessError::Status { status, body: text });
        }
        Ok(text)
    }

    /// Fetches every page of the session's message list, oldest first.
    ///
    /// OpenCode's message endpoint is cursor-paginated and defaults to
    /// newest-first order when `order` is omitted; an unpaginated, unordered
    /// read truncates long sessions and reverses their history.
    fn fetch_transcript_items(
        &self,
        session_id: &str,
    ) -> Result<Vec<TranscriptItem>, HarnessError> {
        const PAGE_LIMIT: &str = "200";
        let base = format!("/api/session/{session_id}/message");
        let mut url = format!("{base}?order=asc&limit={PAGE_LIMIT}");
        let mut items = Vec::new();
        let mut ends = Ends::default();
        let mut seen_cursors = BTreeSet::new();
        loop {
            let response = self.get_json(&url)?;
            items.extend(parse_transcript_items(&response));
            ends.learn(&response);
            let next = response
                .get("cursor")
                .and_then(|cursor| cursor.get("next"))
                .and_then(Value::as_str)
                .filter(|cursor| !cursor.is_empty());
            let Some(next) = next else {
                break;
            };
            if !seen_cursors.insert(next.to_owned()) {
                break;
            }
            // Cursor pages must not repeat the first page's `order`.
            url = format!("{base}?limit={PAGE_LIMIT}&cursor={}", encode_query(next));
        }
        ends.tell(&mut items);
        Ok(items)
    }
}

impl Harness for OpenCodeHarness {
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
        // Without the folder the server leaves out the project's own
        // `opencode.json`, and an agent that has to ask looks like one that
        // may do anything.
        let directory = directory.map_or_else(host::no_project::folder, Path::to_path_buf);
        let location = located(&directory.to_string_lossy());
        self.wait_for_folder(&location);
        let agents = self.get_json(&format!("/api/agent{location}"))?;
        let models = self.get_json(&format!("/api/model{location}"))?;
        Ok(Catalog {
            agents: agent_catalog(&agents),
            default_agent: None,
            permissions: permission_catalog(),
            models: model_catalog(&models),
            efforts: effort_catalog(&models),
            windows: data::window_catalog(&models),
            // It takes an effort only together with a picked model.
            default_model: None,
        })
    }

    fn list_sessions(&self, directory: &Path) -> Result<Vec<SessionSummary>, HarnessError> {
        let path = format!(
            "/api/session?archived=false&order=desc&directory={}",
            encode_query(&directory.to_string_lossy())
        );
        let response = self.get_json(&path)?;
        Ok(session_summaries(&response))
    }

    fn create_session(
        &self,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError> {
        let directory = directory.to_string_lossy().to_string();
        let response = self.post_json(
            "/api/session",
            Some(json!({ "location": { "directory": directory } })),
        )?;
        if let Some(tools) = &self.tools {
            tools.offer(&directory);
        }
        let id = response
            .get("data")
            .and_then(|data| data.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::BadResponse("session create returned no id".into()))?
            .to_string();
        self.directories.lock().insert(id.clone(), directory);
        self.subscribed.lock().insert(id.clone());
        let session = SessionRef {
            provider_session_id: id,
        };
        if let Some(mode) = &setup.mode {
            self.choose_agent(&session, mode)?;
        }
        if let Some(model) = &setup.model {
            self.choose_model(
                &session,
                &model.provider_id,
                &model.model_id,
                setup.effort.as_deref(),
            )?;
        }
        Ok(session)
    }

    /// The server keeps a session's agent, model and folder itself, so there
    /// is nothing of the setup to repeat here.
    fn attach(
        &self,
        session: &SessionRef,
        directory: &Path,
        _setup: &SessionSetup,
    ) -> Result<(), HarnessError> {
        let id = &session.provider_session_id;
        let info = self
            .get_json(&format!("/api/session/{id}"))
            .unwrap_or_default();
        // As the server spells it.
        let folder = match text_of(info.pointer("/data/location/directory")) {
            Some(its) => {
                works_there("OpenCode", Path::new(its), directory)?;
                its.to_owned()
            }
            None => directory.to_string_lossy().into_owned(),
        };
        self.subscribed.lock().insert(id.clone());
        if let Some(tools) = &self.tools {
            tools.offer(&folder);
        }
        self.directories.lock().insert(id.clone(), folder);
        // Re-report the jobs this session already has, so a reattached
        // panel (or one reopened after an openAE restart) shows genuinely
        // running work instead of waiting for the next job event. A
        // failed list degrades to live events only.
        let path = format!(
            "/api/experimental/job?sessionID={}&descendants=true",
            encode_query(&session.provider_session_id)
        );
        if let Ok(response) = self.get_json(&path)
            && let Some(items) = array_of(&response, "data")
            && !items.is_empty()
        {
            // The jobs don't say which step started them, the history does.
            // Without it they are only shown by the time they began.
            if let Ok(history) = self.fetch_transcript_items(&session.provider_session_id) {
                self.lineage.lock().learn_history(&history);
            }
            for item in items {
                self.lineage
                    .lock()
                    .learn_job(item, &session.provider_session_id);
                if let Some(mut activity) = job_activity(item) {
                    self.lineage.lock().place(&mut activity);
                    let _ = self.tx.send(SessionUpdate {
                        session: SessionRef {
                            provider_session_id: session.provider_session_id.clone(),
                        },
                        event: AgentEvent::ActivityUpdated(activity),
                    });
                }
            }
        }
        Ok(())
    }

    fn live_status(&self, session: &SessionRef) -> Result<SessionLiveStatus, HarnessError> {
        // A held permission or question means the agent waits for us;
        // that outranks anything else the session could be doing.
        if let Some(held) = self.held_requests(session)?.first() {
            return Ok(held.status());
        }
        let active = self.get_json("/api/session/active")?;
        let running = active
            .get("data")
            .and_then(Value::as_object)
            .is_some_and(|sessions| sessions.contains_key(session.provider_session_id.as_str()));
        Ok(if running {
            SessionLiveStatus::Running
        } else {
            SessionLiveStatus::Idle
        })
    }

    fn held_requests(&self, session: &SessionRef) -> Result<Vec<HeldRequest>, HarnessError> {
        let id = session.provider_session_id.as_str();
        let known = self.directories.lock().get(id).cloned();
        let directory = match known {
            Some(directory) => directory,
            None => {
                let info = self.get_json(&format!("/api/session/{id}"))?;
                let its = text_of(info.pointer("/data/location/directory"));
                its.map_or_else(
                    || host::no_project::folder().to_string_lossy().into_owned(),
                    str::to_owned,
                )
            }
        };
        let permissions =
            self.get_json(&format!("/api/permission/request{}", located(&directory)))?;
        let mut held = Vec::new();
        {
            let mut lineage = self.lineage.lock();
            for item in array_of(&permissions, "data").into_iter().flatten() {
                let Some(asker) = text_of(item.get("sessionID")) else {
                    continue;
                };
                if lineage.root(asker) != id {
                    continue;
                }
                if let Some(request) = permission_request(Some(item)) {
                    lineage.askers.insert(request.id.clone(), asker.to_string());
                    held.push(HeldRequest::Permission(request));
                }
            }
        }
        let forms = self.get_json(&format!("/api/session/{id}/form"))?;
        held.extend(
            array_of(&forms, "data")
                .into_iter()
                .flatten()
                .filter(|form| text_of(form.pointer("/state/status")) == Some("pending"))
                .filter_map(|form| question(Some(form)))
                .map(HeldRequest::Question),
        );
        if let Some(tools) = &self.tools {
            held.extend(tools.held(id));
        }
        Ok(held)
    }

    fn transcript(&self, session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError> {
        Ok(self
            .fetch_transcript_items(&session.provider_session_id)?
            .into_iter()
            .map(|item| item.entry)
            .collect())
    }

    fn transcript_items(&self, session: &SessionRef) -> Result<Vec<TranscriptItem>, HarnessError> {
        self.fetch_transcript_items(&session.provider_session_id)
    }

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let path = format!("/api/session/{}/prompt", session.provider_session_id);
        self.post_json(&path, Some(json!({ "text": text })))?;
        Ok(())
    }

    fn steer(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let path = format!("/api/session/{}/prompt", session.provider_session_id);
        self.post_json(&path, Some(json!({ "text": text, "delivery": "steer" })))?;
        Ok(())
    }

    fn ask_aside(
        &self,
        session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
        prompt: &str,
        give_up: &GiveUp,
    ) -> Result<String, HarnessError> {
        aside::ask(self, session, prompt, give_up)
    }

    fn interrupt(&self, session: &SessionRef) -> Result<(), HarnessError> {
        let path = format!("/api/session/{}/interrupt", session.provider_session_id);
        self.post_json(&path, None)?;
        Ok(())
    }

    fn decide(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError> {
        if let Some(tools) = &self.tools
            && tools.decide(request_id, decision)
        {
            return Ok(());
        }
        let decision = match decision {
            PermissionDecision::AllowOnce => "once",
            PermissionDecision::AllowAlways => "always",
            PermissionDecision::Deny => "reject",
        };
        let path = format!(
            "/api/session/{}/permission/{}/reply",
            self.asker(session, request_id),
            request_id
        );
        self.post_json(&path, Some(json!({ "decision": decision })))
            .map_err(gone_when_missing)?;
        Ok(())
    }

    fn answer(
        &self,
        session: &SessionRef,
        question_id: &str,
        answers: BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError> {
        let mut answer = Map::new();
        for (key, value) in answers {
            let value = match value {
                FormValue::Text(text) => json!(text),
                FormValue::Bool(value) => json!(value),
                FormValue::Number(number) => json!(number),
                FormValue::Choices(choices) => json!(choices),
            };
            answer.insert(key, value);
        }
        let path = format!(
            "/api/session/{}/form/{}/reply",
            self.asker(session, question_id),
            question_id
        );
        self.post_json(&path, Some(json!({ "answer": answer })))
            .map_err(gone_when_missing)?;
        Ok(())
    }

    fn set_model(&self, session: &SessionRef, model: &ModelRef) -> Result<(), HarnessError> {
        self.choose_model(session, &model.provider_id, &model.model_id, None)
    }

    fn set_agent(&self, session: &SessionRef, agent: &AgentKindRef) -> Result<(), HarnessError> {
        self.choose_agent(session, &agent.id)
    }

    /// OpenCode's auto-accept is a client choice: openAE answers the requests
    /// itself, so there is nothing to change on the shared server.
    fn set_permission(
        &self,
        _session: &SessionRef,
        permission: &AgentKindRef,
    ) -> Result<(), HarnessError> {
        match permission.id.as_str() {
            "prompt" | "autoaccept" => Ok(()),
            other => Err(HarnessError::BadResponse(format!(
                "OpenCode has no permission mode {other}"
            ))),
        }
    }

    /// OpenCode calls effort a variant of the model, so it is set together
    /// with the model the session already uses.
    fn set_effort(&self, session: &SessionRef, effort: Option<&str>) -> Result<(), HarnessError> {
        let current = self.get_json(&format!("/api/session/{}", session.provider_session_id))?;
        let model = current.pointer("/data/model");
        let (Some(id), Some(provider)) = (
            text_of(model.and_then(|model| model.get("id"))),
            text_of(model.and_then(|model| model.get("providerID"))),
        ) else {
            // Nothing was chosen, so there is no variant to clear either.
            return match effort {
                None => Ok(()),
                Some(_) => Err(HarnessError::BadResponse(
                    "choose a model before its reasoning effort".to_string(),
                )),
            };
        };
        self.choose_model(session, provider, id, effort)
    }

    fn set_title(&self, session: &SessionRef, title: &str) -> Result<(), HarnessError> {
        let path = format!("/api/session/{}", session.provider_session_id);
        self.patch_json(&path, json!({ "title": title }))?;
        Ok(())
    }

    /// Stops an activity through its real provider handle: a job cancel
    /// for subagent/shell jobs, a shell delete for standalone shells.
    fn end_work(&self, session: &SessionRef, background: &[String]) {
        // The turn first, or it could start more.
        let turn = self.interrupt(session);
        let jobs = background
            .iter()
            .map(|handle| self.stop_activity(session, "", Some(handle)));
        for error in std::iter::once(turn).chain(jobs).filter_map(Result::err) {
            host::log::warn("opencode", format_args!("couldn't end work: {error}"));
        }
        if background.is_empty() {
            return;
        }
        // The agent hears that its subagent was cancelled, and starts a turn
        // to say so.
        for _ in 0..WAKE_CHECKS {
            std::thread::sleep(WAKE_PAUSE);
            let _ = self.interrupt(session);
        }
    }

    fn stop_activity(
        &self,
        _session: &SessionRef,
        _activity_id: &str,
        stop_handle: Option<&str>,
    ) -> Result<(), HarnessError> {
        let handle = stop_handle.ok_or_else(|| {
            HarnessError::BadResponse("activity carries no stop handle".to_string())
        })?;
        if let Some(job_id) = handle.strip_prefix("job:") {
            let path = format!(
                "/api/experimental/job/{}/cancel?quiet=true",
                encode_query(job_id)
            );
            self.post_json(&path, None)?;
            return Ok(());
        }
        if let Some(shell_id) = handle.strip_prefix("shell:") {
            let path = format!("/api/shell/{}", encode_query(shell_id));
            self.delete_json(&path)?;
            return Ok(());
        }
        Err(HarnessError::BadResponse(format!(
            "unknown OpenCode stop handle {handle}"
        )))
    }
}

impl OpenCodeHarness {
    fn choose_agent(&self, session: &SessionRef, agent: &str) -> Result<(), HarnessError> {
        let path = format!("/api/session/{}/agent", session.provider_session_id);
        self.post_json(&path, Some(json!({ "agent": agent })))?;
        Ok(())
    }

    fn choose_model(
        &self,
        session: &SessionRef,
        provider_id: &str,
        model_id: &str,
        variant: Option<&str>,
    ) -> Result<(), HarnessError> {
        let mut model = json!({ "id": model_id, "providerID": provider_id });
        if let Some(variant) = variant {
            model["variant"] = json!(variant);
        }
        let path = format!("/api/session/{}/model", session.provider_session_id);
        self.post_json(&path, Some(json!({ "model": model })))?;
        Ok(())
    }

    /// The session that asked `request`: the conversation, or one of its
    /// subagents.
    fn asker(&self, session: &SessionRef, request: &str) -> String {
        self.lineage
            .lock()
            .askers
            .get(request)
            .unwrap_or(&session.provider_session_id)
            .clone()
    }
}

/// A reply to a request the server no longer knows came too late.
fn gone_when_missing(error: HarnessError) -> HarnessError {
    match error {
        HarnessError::Status { status: 404, .. } => HarnessError::RequestGone,
        error => error,
    }
}

fn body_text(response: ureq::http::Response<ureq::Body>) -> String {
    response.into_body().read_to_string().unwrap_or_default()
}

fn request_error(error: ureq::Error) -> HarnessError {
    match error {
        ureq::Error::StatusCode(status) => HarnessError::Status {
            status,
            body: String::new(),
        },
        error => HarnessError::Unreachable(error.to_string()),
    }
}

fn agent() -> ureq::Agent {
    // HTTP error statuses stay responses, so `status_checked` can read
    // the backend's own error body instead of dropping it.
    ureq::Agent::config_builder()
        .user_agent("openAE")
        .http_status_as_error(false)
        // The server is on this machine: one that takes longer than this
        // is stuck, and waiting on it forever would hang the chat.
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .new_agent()
}

/// The query that names the folder a request is about. A route that takes one
/// must get it: without, the server takes the user's home and reads all of it.
fn located(directory: &str) -> String {
    format!("?location[directory]={}", encode_query(directory))
}

/// The Authorization header the OpenCode server expects: HTTP Basic
/// with user `opencode` and the shared service's password.
fn authorization(password: &str) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"));
    format!("Basic {encoded}")
}

/// The local server URL named by `opencode service status` output; the
/// command prints just the URL while the service runs.
fn service_url(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("http://") || line.starts_with("https://"))
        .map(|line| line.trim_end_matches('/').to_string())
}

/// The background service OpenCode's programs share. It keeps running the
/// version it was started with after OpenCode is updated, and OpenCode's
/// desktop app may be the one that started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceState {
    /// The version it runs.
    pub version: String,
    /// How many sessions are working in it, whoever they belong to.
    pub active: usize,
}

/// The shared service as it is now; `None` when it isn't running.
pub fn service_state() -> Result<Option<ServiceState>, HarnessError> {
    let Some(base) = service_url(&opencode_cli(&["service", "status"])?) else {
        return Ok(None);
    };
    let password = opencode_cli(&["service", "get", "password"])
        .ok()
        .map(|output| output.trim().to_string())
        .filter(|password| !password.is_empty());
    let service = OpenCodeHarness::new(base, password);
    let info = service.get_json("/api/info")?;
    let active = service.get_json("/api/session/active")?;
    Ok(Some(ServiceState {
        version: text_of(info.get("version")).unwrap_or_default().to_string(),
        active: active
            .get("data")
            .and_then(Value::as_object)
            .map_or(0, |sessions| sessions.len()),
    }))
}

/// Starts the shared service again, on the version installed now. Ends
/// whatever is working in it.
pub fn restart_service() -> Result<(), HarnessError> {
    opencode_cli(&["service", "restart"]).map(|_| ())
}

/// Stops the shared service. Ends whatever is working in it.
pub fn stop_service() -> Result<(), HarnessError> {
    opencode_cli(&["service", "stop"]).map(|_| ())
}

/// Runs the user's `opencode` CLI and returns its standard output. The
/// CLI is the source of truth for the shared service's address and
/// password, so openAE asks it instead of guessing a port.
pub(crate) fn opencode_cli(args: &[&str]) -> Result<String, HarnessError> {
    let output = host::process::command("opencode")
        .args(args)
        .output()
        .map_err(|error| {
            HarnessError::Unreachable(format!(
                "could not run `opencode {}`: {error}",
                args.join(" ")
            ))
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(HarnessError::Unreachable(format!(
            "`opencode {}` failed: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{authorization, service_url};

    #[test]
    fn service_status_names_the_local_url() {
        assert_eq!(
            service_url("http://127.0.0.1:28894\n"),
            Some("http://127.0.0.1:28894".into())
        );
        assert_eq!(
            service_url("status: running\nhttp://127.0.0.1:4096/\n"),
            Some("http://127.0.0.1:4096".into())
        );
        assert_eq!(service_url("no server running"), None);
    }

    #[test]
    fn authorization_is_basic_with_the_opencode_user() {
        assert_eq!(authorization("secret"), "Basic b3BlbmNvZGU6c2VjcmV0");
        assert_eq!(authorization(""), "Basic b3BlbmNvZGU6");
    }
}
