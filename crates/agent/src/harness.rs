//! The provider-neutral interface the workspace drives.
//!
//! [`Harness`] methods are blocking calls that may run side by side, so a
//! slow one (a history read, a catalog probe) never holds up an answer or a
//! stop; updates flow on the channel
//! from [`Harness::events`], each tagged with the session it belongs
//! to. GPUI polls the receiver and dispatches on the GPUI executor; the
//! trait itself does no UI work, so harness logic tests headless.

use std::collections::BTreeMap;
use std::path::Path;

use crossbeam_channel::Receiver;

use crate::aside::GiveUp;
use crate::events::{
    AgentKindRef, Catalog, FormValue, HeldRequest, ModelRef, PermissionDecision, SessionRef,
    SessionSummary, SessionUpdate, TranscriptEntry,
};

/// Provider-wide options from openAE's settings that a harness applies when
/// it launches provider processes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HarnessOptions {
    /// Pass `--disable-telemetry` to new Antigravity sessions. Off by default
    /// so Antigravity's own account-level setting applies.
    pub disable_telemetry: bool,
    /// Pass `--dangerously-skip-permissions` to new Antigravity ACP sessions
    /// openAE launches. Off by default.
    pub skip_permissions: bool,
}

/// What a provider supports. The UI hides what the provider cannot do,
/// so one chat panel serves all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// [`Harness::set_model`] works, and [`Catalog::models`] is
    /// non-empty.
    pub model_select: bool,
    /// [`Harness::set_agent`] works, and [`Catalog::agents`] is
    /// non-empty.
    pub agent_select: bool,
    /// [`Harness::set_effort`] works for the models listed in
    /// [`Catalog::efforts`].
    pub effort_select: bool,
    /// The stream carries reasoning ("thinking") deltas.
    pub thinking_stream: bool,
    /// The provider asks structured questions
    /// ([`crate::AgentEvent::QuestionAsked`]) openAE can answer.
    pub questions: bool,
    /// [`PermissionDecision::AllowAlways`] is meaningful: the provider
    /// remembers the decision for the session.
    pub permission_always: bool,
    /// [`Harness::interrupt`] works.
    pub interrupt: bool,
    /// [`Harness::list_sessions`] can discover sessions that were not
    /// created through openAE.
    pub session_discovery: bool,
    /// [`Harness::set_title`] can rename a session in the provider's own
    /// session list.
    pub title_rename: bool,
}

/// What a session should run with, as openAE last showed it.
///
/// Some providers keep these themselves (OpenCode's server); others forget
/// them with their process (Claude, Codex), so every start and resume says
/// them again. An empty field means the provider's own default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSetup {
    /// The agent mode's id.
    pub mode: Option<String>,
    /// The independent permission mode's id, when the provider has one.
    pub permission: Option<String>,
    /// The model.
    pub model: Option<ModelRef>,
    /// The reasoning-effort level's id.
    pub effort: Option<String>,
}

/// Drives one agent provider.
///
/// Sessions live on the provider side: closing a chat tab drops nothing,
/// because the provider keeps running and [`Harness::attach`] observes
/// the same session again later.
///
/// A harness never logs in, installs or updates its CLI: it uses the
/// installation the user already has, with the login that CLI already
/// stores (OpenCode's local service password authorizes the transport
/// between local processes; it is not a login). A missing CLI surfaces
/// as [`HarnessError::Unreachable`] from the constructor.
pub trait Harness: Send + Sync {
    /// Applies provider-wide options from openAE's settings to sessions
    /// launched from now on.
    fn set_options(&self, _options: HarnessOptions) {}

    /// What this provider supports.
    fn capabilities(&self) -> Capabilities;

    /// The update stream: one receiver shared by every session of this
    /// harness. The sidebar and the open panels each filter by the
    /// sessions they show.
    fn events(&self) -> Receiver<SessionUpdate>;

    /// The agents and models the provider currently offers, in the project at
    /// `directory` when there is one: a project can bring its own rules for
    /// what an agent may do.
    fn catalog(&self, directory: Option<&Path>) -> Result<Catalog, HarnessError>;

    /// The sessions of the project at `directory`, newest first.
    fn list_sessions(&self, directory: &Path) -> Result<Vec<SessionSummary>, HarnessError>;

    /// Create a session whose agent works in `directory`, set up as `setup`
    /// says from its first turn.
    fn create_session(
        &self,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError>;

    /// Observe an existing session again (a tab reopened, a session
    /// started elsewhere). Observing never interrupts the agent, and a
    /// session this harness already observes is left as it is; one it has
    /// to start again gets `setup`, which may wait until it is needed.
    ///
    /// Its agent works in `directory`, and nowhere else: a session that can
    /// only go on in another folder is an error.
    fn attach(
        &self,
        session: &SessionRef,
        directory: &Path,
        setup: &SessionSetup,
    ) -> Result<(), HarnessError>;

    /// The session's live state right now, for a list row or a
    /// reattached panel before its first event arrives.
    fn live_status(
        &self,
        session: &SessionRef,
    ) -> Result<crate::events::SessionLiveStatus, HarnessError>;

    /// Nobody watches the session any more: free what it holds, if it is
    /// idle. [`Harness::attach`] and [`Harness::send`] bring it back.
    fn release(&self, _session: &SessionRef) {}

    /// The session hasn't been used for a while, though it may still be on
    /// show: like [`Harness::release`], unless it has something planned that
    /// would never happen then.
    fn rest(&self, _session: &SessionRef) {}

    /// openAE closes: ends the session's turn and its `background` work, named
    /// by their stop handles. Only for a provider that would carry on without
    /// openAE; the others end when the harness is dropped.
    fn end_work(&self, _session: &SessionRef, _background: &[String]) {}

    /// The folder the session works in is about to be deleted: ends its turn,
    /// its `background` work and every program it started, idle or not, so
    /// that nothing holds on to the folder. [`Harness::attach`] brings the
    /// session back. Blocking.
    fn end_all(&self, session: &SessionRef, background: &[String]) {
        self.end_work(session, background);
        self.release(session);
    }

    /// A message to the session is likely soon: get ready what
    /// [`Harness::send`] would have to wait for.
    fn warm(&self, _session: &SessionRef) -> Result<(), HarnessError> {
        Ok(())
    }

    /// Everything the session is waiting on right now, oldest first. A
    /// session can hold several requests at once (parallel tool calls,
    /// subagents).
    fn held_requests(&self, _session: &SessionRef) -> Result<Vec<HeldRequest>, HarnessError> {
        Ok(Vec::new())
    }

    /// The session's history so far, oldest first.
    fn transcript(&self, session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError>;

    /// The session's history with provider-stable entry keys where the
    /// provider has them, oldest first. Providers without stable per-entry
    /// identities fall back to unkeyed entries.
    fn transcript_items(
        &self,
        session: &SessionRef,
    ) -> Result<Vec<crate::events::TranscriptItem>, HarnessError> {
        Ok(self
            .transcript(session)?
            .into_iter()
            .map(|entry| crate::events::TranscriptItem {
                key: None,
                entry,
                complete: true,
                said_at_ms: None,
                work: None,
            })
            .collect())
    }

    /// What the session did since `since_ms` (Unix milliseconds) without
    /// openAE hearing of it, because it went on after openAE closed. `None`
    /// when there is nothing, or the provider ends with openAE.
    fn missed(
        &self,
        _session: &SessionRef,
        _since_ms: i64,
    ) -> Result<Option<crate::events::Missed>, HarnessError> {
        Ok(None)
    }

    /// Queue one user prompt. The turn runs on the provider side and
    /// reports itself through events; the call returns once queued, not
    /// once answered.
    fn send(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError>;

    /// Add a prompt to the turn that is running: the agent reads it once the
    /// step it is on is done, and carries on with both. When the turn is
    /// over by the time it arrives, it starts one like [`Harness::send`].
    fn steer(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        self.send(session, text)
    }

    /// Asks the session's agent `prompt` on the side and waits for the
    /// answer. The agent knows what it knows in the session, but the question
    /// and the answer don't become part of it, and it can't use tools or
    /// change anything. For a session that is idle and works in `directory`.
    fn ask_aside(
        &self,
        _session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
        _prompt: &str,
        _give_up: &GiveUp,
    ) -> Result<String, HarnessError> {
        Err(HarnessError::Failed(
            "this provider cannot be asked on the side".to_string(),
        ))
    }

    /// Stop the running turn, if any.
    fn interrupt(&self, session: &SessionRef) -> Result<(), HarnessError>;

    /// Answer a pending permission request.
    fn decide(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError>;

    /// Answer a pending question; keys are the [`crate::QuestionField`] keys.
    fn answer(
        &self,
        session: &SessionRef,
        question_id: &str,
        answers: BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError>;

    /// Switch the session's model from its next model call on.
    fn set_model(&self, session: &SessionRef, model: &ModelRef) -> Result<(), HarnessError>;

    /// Switch the session's agent mode from its next model call on.
    fn set_agent(&self, session: &SessionRef, agent: &AgentKindRef) -> Result<(), HarnessError>;

    /// Switch the session's independent permission mode from its next model
    /// call on. Only providers that offer [`Catalog::permissions`] support it.
    fn set_permission(
        &self,
        _session: &SessionRef,
        _permission: &AgentKindRef,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::BadResponse(
            "this provider has no separate permission mode to set".to_string(),
        ))
    }

    /// Switch the session's reasoning effort from its next model call on;
    /// `None` goes back to the model's default.
    fn set_effort(&self, _session: &SessionRef, _effort: Option<&str>) -> Result<(), HarnessError> {
        Err(HarnessError::BadResponse(
            "this provider has no reasoning effort to set".to_string(),
        ))
    }

    /// Has the provider write a title for a session that began with `message`,
    /// also while it works on it. `None` from one that names its sessions by
    /// itself. It costs the user a short request.
    fn write_title(
        &self,
        _session: &SessionRef,
        _directory: &Path,
        _message: &str,
        _give_up: &GiveUp,
    ) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Names the session in the provider's own list, in place of the title it
    /// gave it. It may only work while the session is attached.
    fn set_title(&self, _session: &SessionRef, _title: &str) -> Result<(), HarnessError> {
        Err(HarnessError::BadResponse(
            "this provider cannot rename sessions".to_string(),
        ))
    }

    /// Stops one long-running activity (a subagent job, a background
    /// shell, a dev server) through the provider's own protocol.
    ///
    /// `activity_id` is the universal id from
    /// [`crate::activity::ActivityInfo`]; `stop_handle` is the provider
    /// handle the activity carried for this purpose. The default is
    /// unsupported: harnesses override it only where the protocol offers
    /// a real per-activity stop, and the UI shows a Stop control only
    /// for activities whose `can_stop` the adapter set.
    fn stop_activity(
        &self,
        _session: &SessionRef,
        _activity_id: &str,
        _stop_handle: Option<&str>,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::BadResponse(
            "this provider cannot stop individual activities".to_string(),
        ))
    }
}

/// Whether two paths lead to the same folder.
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Refuses to go on with a session that belongs to the folder `its` in
/// `directory`, when that is another one.
pub(crate) fn works_there(agent: &str, its: &Path, directory: &Path) -> Result<(), HarnessError> {
    if same_folder(its, directory) {
        return Ok(());
    }
    Err(HarnessError::Failed(format!(
        "{agent} keeps this session for the folder {}, but the chat works in {}. Start a new chat \
         to go on there.",
        its.display(),
        directory.display()
    )))
}

/// Everything a [`Harness`] can fail at, one shape for every provider.
#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    /// The backend cannot be reached at all (not running, wrong port,
    /// network refused).
    #[error("the agent backend is not reachable: {0}")]
    Unreachable(String),
    /// The backend answered with an HTTP error; `body` carries its
    /// own error text.
    #[error("the agent backend rejected the request ({status}): {body}")]
    Status {
        /// The HTTP status.
        status: u16,
        /// The backend's own error text.
        body: String,
    },
    /// The permission or question was already answered, cancelled or lost
    /// with its turn; there is nothing left to answer.
    #[error("this request is no longer waiting for an answer")]
    RequestGone,
    /// The backend answered with something openAE cannot parse.
    #[error("the agent backend sent a response we could not read: {0}")]
    BadResponse(String),
    /// What was asked for did not work out, for this reason.
    #[error("{0}")]
    Failed(String),
}
