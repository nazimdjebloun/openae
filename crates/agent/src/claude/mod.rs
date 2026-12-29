//! The Claude Code adapter: drives `claude` over its official streaming
//! JSON protocol.
//!
//! Claude Code's documented programmatic interface is `claude` in print
//! mode with `--input-format stream-json --output-format stream-json
//! --verbose` ([headless docs](https://code.claude.com/docs/en/headless),
//! [Agent SDK reference](https://code.claude.com/docs/en/agent-sdk/typescript)).
//! openAE keeps one long-lived process per session and speaks newline-delimited
//! JSON on its stdin/stdout: a `control_request` `initialize` handshake
//! first, then `user` messages for prompts, `stream_event` / `assistant` /
//! `user` / `result` frames for updates, and the bidirectional control
//! protocol (`can_use_tool`, `set_model`, `set_permission_mode`,
//! `interrupt`) for approvals, questions and session controls.
//!
//! Sessions are identified by Claude Code's session UUID. New sessions get
//! one from openAE via `--session-id`; reopening one starts a fresh process
//! with `--resume <id>`. Stored conversations live under
//! `<config>/projects/<sanitized-cwd>/<session-id>.jsonl`, which is where
//! [`ClaudeHarness::list_sessions`] reads rows and
//! [`ClaudeHarness::transcript`] replays history from — the same files the
//! official Agent SDK's `listSessions` / `getSessionMessages` read.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use host::process::ProgramStamp;
use parking_lot::Mutex;
use serde_json::json;

use crate::aside::GiveUp;
use crate::events::{
    AgentKindRef, Catalog, FormValue, HeldRequest, Missed, ModelRef, PermissionDecision,
    SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate, TranscriptEntry,
};
use crate::harness::{Capabilities, Harness, HarnessError, SessionSetup, works_there};
use crate::titles;
use crate::tools::Toolbox;

mod answers;
mod aside;
mod catalog;
mod missed;
mod session;
mod stream;
mod transcript;
mod wire;

pub use self::answers::{answers_updated_input, permission_response_data};
pub use self::catalog::{efforts_from_initialize, models_from_initialize};
pub use self::stream::{StreamMapper, map_control_request};
pub use self::transcript::{
    project_dir_name, sanitize_path_name, session_summaries_in, transcript_entries,
};
pub use self::wire::parse_line;

use self::catalog::{ModeOffer, catalog_from_initialize};
use self::session::{
    Held, HeldReply, SessionShared, SessionState, claude_command, control_request, end_session,
    new_session_id, run_session_reader, run_stderr_reader, send_control_success, settle,
    stop_session, write_session_json,
};
use self::transcript::{directory_from_transcript, projects_dir};
use self::wire::text_of;

/// How long one control request may wait for the CLI's answer.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a model list is trusted while the program stays the same: the
/// account's plan can change what it offers.
const CATALOG_AGE: Duration = Duration::from_secs(60 * 60);

/// What `claude` offered, and which `claude` said so.
#[derive(Default)]
struct KnownCatalog {
    catalog: Catalog,
    program: Option<ProgramStamp>,
    read: Option<Instant>,
}

impl KnownCatalog {
    fn new(catalog: Catalog, program: Option<ProgramStamp>) -> Self {
        Self {
            catalog,
            program,
            read: Some(Instant::now()),
        }
    }

    /// The catalog, unless `claude` was updated since or it is old.
    fn current(&self, program: Option<&ProgramStamp>) -> Option<Catalog> {
        let fresh = !self.catalog.models.is_empty()
            && self.program.as_ref() == program
            && self.read.is_some_and(|read| read.elapsed() < CATALOG_AGE);
        fresh.then(|| self.catalog.clone())
    }
}

/// Head/tail bytes read for lightweight session metadata.
const LITE_READ_BUF_SIZE: usize = 65_536;

/// Maximum path-component length before Claude Code hashes the name.
const MAX_SANITIZED_LENGTH: usize = 200;

/// A connection to the local Claude Code CLI.
///
/// Claude Code runs one process per session, so a harness owns a map of
/// sessions to processes rather than one shared connection.
pub struct ClaudeHarness {
    tx: crossbeam_channel::Sender<SessionUpdate>,
    rx: crossbeam_channel::Receiver<SessionUpdate>,
    sessions: Mutex<HashMap<String, Arc<SessionShared>>>,
    /// Held while a session's process starts, so two callers never start
    /// two processes on one conversation.
    starting: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// What the attached sessions without a process will start one with. A
    /// process takes some 200 MB, and most chats are opened only to be read.
    waiting: Mutex<HashMap<String, SessionSetup>>,
    catalog: Mutex<KnownCatalog>,
    /// The permission modes `claude` takes, and which `claude` said so.
    modes: Mutex<Option<(Option<ProgramStamp>, ModeOffer)>>,
    /// The folder each session works in.
    directories: Mutex<HashMap<String, PathBuf>>,
    tools: Option<Arc<dyn Toolbox>>,
}

impl Drop for ClaudeHarness {
    fn drop(&mut self) {
        let sessions: Vec<_> = {
            let mut map = self.sessions.lock();
            map.drain().map(|(_, session)| session).collect()
        };
        // At once: openAE waits for this when it closes.
        std::thread::scope(|scope| {
            for session in &sessions {
                scope.spawn(|| end_session(session));
            }
        });
        // The reader threads end with their pipes. They aren't waited for:
        // a program Claude left behind can hold one open for long.
    }
}

impl ClaudeHarness {
    /// Checks that `claude` is on `PATH` and creates a lazy harness.
    ///
    /// No session process starts until [`Harness::create_session`],
    /// [`Harness::warm`] or [`Harness::send`] is called, and startup never
    /// launches a CLI process just to check its version.
    pub fn start() -> Result<Self, HarnessError> {
        if host::process::find_program("claude").is_none() {
            return Err(HarnessError::Unreachable(
                "could not run `claude`: not found on PATH".to_string(),
            ));
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        Ok(Self {
            tx,
            rx,
            sessions: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashMap::new()),
            waiting: Mutex::new(HashMap::new()),
            catalog: Mutex::new(KnownCatalog::default()),
            modes: Mutex::new(None),
            directories: Mutex::new(HashMap::new()),
            tools: None,
        })
    }

    /// Offers openAE's own tools to every session started from now on.
    #[must_use]
    pub fn with_tools(mut self, tools: Arc<dyn Toolbox>) -> Self {
        self.tools = Some(tools);
        self
    }

    /// The permission modes of the `claude` installed now, asked for once
    /// for each version of it.
    fn mode_offer(&self, program: Option<&ProgramStamp>) -> ModeOffer {
        // Held while asking, so callers side by side ask once.
        let mut known = self.modes.lock();
        if let Some((from, offer)) = &*known
            && from.as_ref() == program
        {
            return offer.clone();
        }
        match ModeOffer::read() {
            Ok(offer) => {
                *known = Some((program.cloned(), offer.clone()));
                offer
            }
            Err(error) => {
                host::log::warn(
                    "agent",
                    format_args!("couldn't read Claude's permission modes: {error}"),
                );
                known
                    .as_ref()
                    .map(|(_, offer)| offer.clone())
                    .unwrap_or_default()
            }
        }
    }

    /// Starts the process of one session and waits for its handshake.
    fn spawn_session(
        &self,
        session_id: &str,
        directory: &Path,
        fresh: bool,
        setup: &SessionSetup,
    ) -> Result<Arc<SessionShared>, HarnessError> {
        // A conversation this process started can be resumed once its first
        // message is on disk; until then it starts over under the same id.
        let resume = !fresh || self.session_file(session_id).is_some();
        let program = host::process::program_stamp("claude");
        let offer = self.mode_offer(program.as_ref());
        let own_tools = self.tools.is_some();
        let mut child = claude_command(directory, session_id, resume, setup, &offer, own_tools)
            .spawn()
            .map_err(|error| {
                HarnessError::Unreachable(format!("failed to start claude: {error}"))
            })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(HarnessError::Unreachable(
                "claude opened no input or output".to_string(),
            ));
        };
        let stderr = child.stderr.take();
        let session = Arc::new(SessionShared {
            id: session_id.to_string(),
            tx: self.tx.clone(),
            state: Mutex::new(SessionState {
                child: Some(child),
                alive: true,
                ready: false,
                fresh,
                planned: false,
                status: SessionLiveStatus::Idle,
                held: Vec::new(),
                pending_outgoing: HashMap::new(),
                next_request: 0,
                setup: setup.clone(),
                last_stderr: VecDeque::new(),
            }),
            writer: Mutex::new(Some(stdin)),
            interrupt_requested: AtomicBool::new(false),
            tools: self.tools.clone(),
        });
        if let Some(stderr) = stderr {
            let session = session.clone();
            self.keep_reader("openae-agent-claude-stderr", move || {
                run_stderr_reader(stderr, session);
            });
        }
        let reader_session = session.clone();
        let started = self.keep_reader("openae-agent-claude-reader", move || {
            run_session_reader(stdout, reader_session);
        });
        if !started {
            stop_session(&session);
            return Err(HarnessError::Unreachable(
                "failed to start the Claude reader thread".to_string(),
            ));
        }
        let init = control_request(
            &session,
            json!({ "subtype": "initialize", "hooks": null }),
            CONTROL_TIMEOUT,
        );
        match init {
            Ok(response) => {
                let catalog = catalog_from_initialize(&response, offer.modes());
                if !catalog.models.is_empty() {
                    *self.catalog.lock() = KnownCatalog::new(catalog, program);
                }
                let mut state = session.state.lock();
                state.ready = true;
                if state.setup.mode.is_none() {
                    state.setup.mode =
                        text_of(response.get("current_permission_mode")).map(str::to_string);
                }
                drop(state);
                self.sessions
                    .lock()
                    .insert(session_id.to_string(), session.clone());
                Ok(session)
            }
            Err(error) => {
                stop_session(&session);
                Err(match session.last_stderr() {
                    Some(line) => HarnessError::Unreachable(format!("Claude Code: {line}")),
                    None => error,
                })
            }
        }
    }

    /// Runs `body`, which reads a pipe to its end, on a named thread.
    fn keep_reader(&self, name: &str, body: impl FnOnce() + Send + 'static) -> bool {
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(body)
            .is_ok()
    }

    /// Held while the process of session `id` starts.
    fn gate(&self, id: &str) -> Arc<Mutex<()>> {
        self.starting
            .lock()
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    /// The session with a running process, for a call that wants one: the
    /// one it has, or a new one started from its history, set up as it was
    /// attached or else as it last ran.
    fn session_shared(&self, session: &SessionRef) -> Result<Arc<SessionShared>, HarnessError> {
        let id = session.provider_session_id.as_str();
        let gate = self.gate(id);
        let _starting = gate.lock();
        let known = self.sessions.lock().get(id).cloned();
        let (fresh, last_setup) = match &known {
            Some(session) => {
                let state = session.state.lock();
                if state.alive {
                    drop(state);
                    return Ok(session.clone());
                }
                (state.fresh, Some(state.setup.clone()))
            }
            None => (false, None),
        };
        let attached = self.waiting.lock().get(id).cloned();
        let Some(setup) = attached.or(last_setup) else {
            return Err(HarnessError::BadResponse(format!(
                "Claude session {id} is not attached"
            )));
        };
        let Some(directory) = self.directories.lock().get(id).cloned() else {
            return Err(HarnessError::BadResponse(format!(
                "Claude session {id} has no folder to work in"
            )));
        };
        if !fresh {
            keeps_to(id, &directory)?;
        }
        let started = self.spawn_session(id, &directory, fresh, &setup)?;
        // From here on the process knows its setup best.
        self.waiting.lock().remove(id);
        Ok(started)
    }

    /// The session's process, to tell it of a change. One without a process
    /// gets the change in what it will start with instead, and `None` comes
    /// back.
    fn told_later(
        &self,
        session: &SessionRef,
        change: impl FnOnce(&mut SessionSetup),
    ) -> Result<Option<Arc<SessionShared>>, HarnessError> {
        let id = session.provider_session_id.as_str();
        let gate = self.gate(id);
        let _starting = gate.lock();
        if let Some(shared) = self.live_session(session) {
            return Ok(Some(shared));
        }
        if let Some(setup) = self.waiting.lock().get_mut(id) {
            change(setup);
            return Ok(None);
        }
        let ended = self.sessions.lock().get(id).cloned();
        match ended {
            Some(shared) => {
                change(&mut shared.state.lock().setup);
                Ok(None)
            }
            None => Err(HarnessError::BadResponse(format!(
                "Claude session {id} is not attached"
            ))),
        }
    }

    /// The session's process if it is running now. A question or an
    /// approval dies with its process, so replying to one never starts
    /// another.
    fn live_session(&self, session: &SessionRef) -> Option<Arc<SessionShared>> {
        let shared = self
            .sessions
            .lock()
            .get(&session.provider_session_id)
            .cloned()?;
        let alive = shared.state.lock().alive;
        alive.then_some(shared)
    }

    fn session_file(&self, session_id: &str) -> Option<PathBuf> {
        let file_name = format!("{session_id}.jsonl");
        let directory = self.directories.lock().get(session_id).cloned();
        if let Some(file) = directory.and_then(|directory| file_in(session_id, &directory)) {
            return Some(file);
        }
        let projects = projects_dir()?;
        let entries = fs::read_dir(&projects).ok()?;
        for entry in entries.flatten() {
            let candidate = entry.path().join(&file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }
}

/// The file of a session among those Claude keeps for `directory`.
fn file_in(session_id: &str, directory: &Path) -> Option<PathBuf> {
    let project = projects_dir()?.join(project_dir_name(directory));
    Some(project.join(format!("{session_id}.jsonl"))).filter(|file| file.is_file())
}

/// Claude only finds a session in the folder it was started in. Says so before
/// it is looked for in another one.
fn keeps_to(session_id: &str, directory: &Path) -> Result<(), HarnessError> {
    if file_in(session_id, directory).is_some() {
        return Ok(());
    }
    match directory_from_transcript(session_id) {
        Some(its) => works_there("Claude", &its, directory),
        None => Ok(()),
    }
}

/// One message of the user, as `claude` reads it.
fn user_message(text: &str) -> serde_json::Value {
    json!({
        "type": "user",
        "message": { "role": "user", "content": text },
        "parent_tool_use_id": null
    })
}

impl Harness for ClaudeHarness {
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
        let program = host::process::program_stamp("claude");
        if let Some(known) = self.catalog.lock().current(program.as_ref()) {
            return Ok(known);
        }
        let modes = self.mode_offer(program.as_ref()).modes();
        match catalog::fetch_catalog(directory, modes) {
            Ok(catalog) => {
                *self.catalog.lock() = KnownCatalog::new(catalog.clone(), program);
                Ok(catalog)
            }
            // An old list is better than none.
            Err(error) => {
                let known = self.catalog.lock().catalog.clone();
                if known.models.is_empty() {
                    return Err(error);
                }
                host::log::warn(
                    "agent",
                    format_args!("couldn't re-read Claude's models: {error}"),
                );
                Ok(known)
            }
        }
    }

    fn list_sessions(&self, directory: &Path) -> Result<Vec<SessionSummary>, HarnessError> {
        let Some(projects) = projects_dir() else {
            return Ok(Vec::new());
        };
        Ok(session_summaries_in(&projects, directory))
    }

    fn create_session(
        &self,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError> {
        let id = new_session_id();
        self.directories
            .lock()
            .insert(id.clone(), directory.to_path_buf());
        if let Err(error) = self.spawn_session(&id, directory, true, setup) {
            self.directories.lock().remove(&id);
            return Err(error);
        }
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
        let id = &session.provider_session_id;
        let gate = self.gate(id);
        let _starting = gate.lock();
        if self.live_session(session).is_none() {
            self.directories
                .lock()
                .insert(id.clone(), directory.to_path_buf());
            self.waiting.lock().insert(id.clone(), setup.clone());
        }
        Ok(())
    }

    fn warm(&self, session: &SessionRef) -> Result<(), HarnessError> {
        self.session_shared(session).map(|_| ())
    }

    fn rest(&self, session: &SessionRef) {
        let planned = self
            .live_session(session)
            .is_some_and(|shared| shared.state.lock().planned);
        if !planned {
            self.release(session);
        }
    }

    fn live_status(&self, session: &SessionRef) -> Result<SessionLiveStatus, HarnessError> {
        let Some(shared) = self.live_session(session) else {
            return Ok(SessionLiveStatus::Idle);
        };
        let state = shared.state.lock();
        Ok(match state.held.first() {
            Some(held) => held.request.status(),
            None => state.status.clone(),
        })
    }

    /// Every open conversation is a process of its own, so one that is done
    /// with is ended. How it was set up is kept for when it comes back.
    fn release(&self, session: &SessionRef) {
        let Some(shared) = self.live_session(session) else {
            return;
        };
        let idle = {
            let state = shared.state.lock();
            state.held.is_empty() && matches!(state.status, SessionLiveStatus::Idle)
        };
        if idle {
            stop_session(&shared);
        }
    }

    /// What it runs in the background, a dev server say, are programs of its
    /// own process, which would go on without it.
    fn end_all(&self, session: &SessionRef, _background: &[String]) {
        if let Some(shared) = self.live_session(session) {
            end_session(&shared);
        }
    }

    fn held_requests(&self, session: &SessionRef) -> Result<Vec<HeldRequest>, HarnessError> {
        let Some(shared) = self.live_session(session) else {
            return Ok(Vec::new());
        };
        let state = shared.state.lock();
        Ok(state.held.iter().map(|held| held.request.clone()).collect())
    }

    fn transcript(&self, session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError> {
        let Some(file) = self.session_file(&session.provider_session_id) else {
            return Ok(Vec::new());
        };
        let content = fs::read_to_string(&file).map_err(|error| {
            HarnessError::BadResponse(format!("cannot read Claude transcript: {error}"))
        })?;
        Ok(transcript_entries(&content))
    }

    fn missed(&self, session: &SessionRef, since_ms: i64) -> Result<Option<Missed>, HarnessError> {
        // One that runs here told everything itself.
        if self.live_session(session).is_some() {
            return Ok(None);
        }
        let id = &session.provider_session_id;
        Ok(self
            .session_file(id)
            .and_then(|file| missed::missed(&file, id, since_ms)))
    }

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let shared = self.session_shared(session)?;
        shared.interrupt_requested.store(false, Ordering::Relaxed);
        // Before the write: the turn may already be over once it returns.
        shared.state.lock().status = SessionLiveStatus::Running;
        if let Err(error) = write_session_json(&shared, &user_message(text)) {
            shared.state.lock().status = SessionLiveStatus::Idle;
            return Err(error);
        }
        Ok(())
    }

    /// Claude reads what arrives during a turn between two steps of it, and
    /// starts a turn by itself for what came too late.
    fn steer(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        let working = self.live_session(session).filter(|shared| {
            let state = shared.state.lock();
            !matches!(state.status, SessionLiveStatus::Idle)
        });
        match working {
            Some(shared) => write_session_json(&shared, &user_message(text)),
            None => self.send(session, text),
        }
    }

    fn ask_aside(
        &self,
        session: &SessionRef,
        directory: &Path,
        setup: &SessionSetup,
        prompt: &str,
        give_up: &GiveUp,
    ) -> Result<String, HarnessError> {
        let id = &session.provider_session_id;
        keeps_to(id, directory)?;
        aside::ask(directory, id, setup, prompt, give_up)
    }

    fn interrupt(&self, session: &SessionRef) -> Result<(), HarnessError> {
        let Some(shared) = self.live_session(session) else {
            return Ok(());
        };
        let idle = {
            let state = shared.state.lock();
            matches!(state.status, SessionLiveStatus::Idle) && state.held.is_empty()
        };
        if idle {
            return Ok(());
        }
        shared.interrupt_requested.store(true, Ordering::Relaxed);
        if let Err(error) =
            control_request(&shared, json!({ "subtype": "interrupt" }), CONTROL_TIMEOUT)
        {
            shared.interrupt_requested.store(false, Ordering::Relaxed);
            return Err(error);
        }
        Ok(())
    }

    /// Ends a task that runs in the background: a command or a subagent.
    fn stop_activity(
        &self,
        session: &SessionRef,
        _activity_id: &str,
        stop_handle: Option<&str>,
    ) -> Result<(), HarnessError> {
        let task = stop_handle.ok_or_else(|| {
            HarnessError::BadResponse("activity carries no stop handle".to_string())
        })?;
        let shared = self.live_session(session).ok_or_else(|| {
            HarnessError::BadResponse("this session isn't running anymore".to_string())
        })?;
        let stop = json!({ "subtype": "stop_task", "task_id": task });
        control_request(&shared, stop, CONTROL_TIMEOUT)?;
        Ok(())
    }

    fn decide(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError> {
        let shared = self
            .live_session(session)
            .ok_or(HarnessError::RequestGone)?;
        let held = shared
            .take_held(request_id)
            .ok_or(HarnessError::RequestGone)?;
        let Held { request, reply } = held;
        let response = match reply {
            HeldReply::Permission {
                original_input,
                suggestions,
            } => permission_response_data(decision, &original_input, &suggestions),
            HeldReply::OwnTool { tool, input } => {
                if decision == PermissionDecision::AllowAlways
                    && let Some(tools) = &shared.tools
                {
                    tools.remember(&shared.id, &tool, &input);
                }
                permission_response_data(decision, &input, &[])
            }
            HeldReply::Question { .. } => {
                return Err(HarnessError::BadResponse(format!(
                    "Claude request {request_id} is a question, not a permission"
                )));
            }
        };
        send_control_success(&shared, request_id, response)?;
        settle(&shared, &request);
        Ok(())
    }

    fn answer(
        &self,
        session: &SessionRef,
        question_id: &str,
        answers: BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError> {
        let shared = self
            .live_session(session)
            .ok_or(HarnessError::RequestGone)?;
        let held = shared
            .take_held(question_id)
            .ok_or(HarnessError::RequestGone)?;
        let Held {
            request,
            reply: HeldReply::Question { original_questions },
        } = held
        else {
            return Err(HarnessError::BadResponse(format!(
                "Claude request {question_id} is a permission, not a question"
            )));
        };
        let response = json!({
            "behavior": "allow",
            "updatedInput": answers_updated_input(original_questions, &answers)
        });
        send_control_success(&shared, question_id, response)?;
        settle(&shared, &request);
        Ok(())
    }

    fn set_model(&self, session: &SessionRef, model: &ModelRef) -> Result<(), HarnessError> {
        if model.model_id.is_empty() {
            return Err(HarnessError::BadResponse(
                "Claude model id is empty".to_string(),
            ));
        }
        let later = |setup: &mut SessionSetup| setup.model = Some(model.clone());
        let Some(shared) = self.told_later(session, later)? else {
            return Ok(());
        };
        control_request(
            &shared,
            json!({ "subtype": "set_model", "model": model.model_id }),
            CONTROL_TIMEOUT,
        )?;
        shared.state.lock().setup.model = Some(model.clone());
        Ok(())
    }

    fn set_agent(&self, session: &SessionRef, agent: &AgentKindRef) -> Result<(), HarnessError> {
        let later = |setup: &mut SessionSetup| setup.mode = Some(agent.id.clone());
        let Some(shared) = self.told_later(session, later)? else {
            return Ok(());
        };
        // Remembered first, so the CLI's own report of the change reads as
        // nothing new.
        let before = shared.state.lock().setup.mode.replace(agent.id.clone());
        if before.as_ref() == Some(&agent.id) {
            return Ok(());
        }
        let switched = control_request(
            &shared,
            json!({ "subtype": "set_permission_mode", "mode": agent.id }),
            CONTROL_TIMEOUT,
        );
        if let Err(error) = switched {
            shared.state.lock().setup.mode = before;
            return Err(error);
        }
        Ok(())
    }

    fn set_effort(&self, session: &SessionRef, effort: Option<&str>) -> Result<(), HarnessError> {
        let later = |setup: &mut SessionSetup| setup.effort = effort.map(str::to_string);
        let Some(shared) = self.told_later(session, later)? else {
            return Ok(());
        };
        control_request(
            &shared,
            json!({
                "subtype": "apply_flag_settings",
                "settings": { "effortLevel": effort }
            }),
            CONTROL_TIMEOUT,
        )?;
        shared.state.lock().setup.effort = effort.map(str::to_string);
        Ok(())
    }

    /// Claude Code names the sessions of its own apps, and those of others
    /// when asked. It keeps the title with the session too.
    fn write_title(
        &self,
        session: &SessionRef,
        _directory: &Path,
        message: &str,
        give_up: &GiveUp,
    ) -> Result<Option<String>, HarnessError> {
        let Some(shared) = self.live_session(session) else {
            return Ok(None);
        };
        let written = control_request(
            &shared,
            json!({
                "subtype": "generate_session_title",
                "description": titles::beginning(message),
                "persist": true
            }),
            give_up.left(),
        )?;
        Ok(text_of(written.get("title")).and_then(titles::cleaned))
    }

    /// Only its process can: nothing else may write in the session's file.
    fn set_title(&self, session: &SessionRef, title: &str) -> Result<(), HarnessError> {
        let shared = self.live_session(session).ok_or_else(|| {
            HarnessError::Unreachable("Claude Code session is not running".to_string())
        })?;
        control_request(
            &shared,
            json!({ "subtype": "rename_session", "title": title }),
            CONTROL_TIMEOUT,
        )?;
        Ok(())
    }
}
