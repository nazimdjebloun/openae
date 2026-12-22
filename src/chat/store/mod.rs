//! The chat store: one per project window.
//!
//! It owns the connected provider harnesses, keeps each openAE conversation's
//! [`LiveSession`] state from the harness event streams, and persists the
//! canonical conversation model in `crates/sessions`' SQLite store.
//!
//! Identity is deliberately split: an openAE conversation id is stable across
//! providers; each provider it runs on is a participation with its own
//! native session id; executions, canonical messages and handoffs hang off
//! the openAE conversation id and are never provider-native.
//!
//! Switching a conversation's provider prepares a compaction summary and
//! waits for the user's next message to deliver it, so choosing a provider
//! never starts a turn by itself.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use host::process::ProgramStamp;

use agent::events::{
    AgentError, AgentEvent, AgentKindRef, Catalog, ErrorCategory, FormValue, HeldRequest,
    ModeAccess, ModelRef, NoticeLevel, PermissionDecision, PermissionRequest, Question,
    SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate, TokenCounts, TranscriptEntry,
    TurnOutcome, Usage, classify_error, mode_for_new_chats,
};
use agent::{
    Capabilities, ClaudeHarness, CodexHarness, Harness, HarnessError, OpenCodeHarness,
    SessionSetup, Toolbox,
};
use gpui_kit::prelude::*;
use gpui_kit::{EventEmitter, SharedString, Task};
use host::log::LogErr as _;
use sessions::{
    CanonicalMessage, CompactionInput, ConversationRecord, DiscoveredSessionInput,
    DiscoveredSessionRecord, ExecutionRecord, ExecutionState, HandoffFinalize, HandoffRecord,
    HandoffState, ModelSpec, NewConversation, NewHandoff, NewMessage, ProviderParticipation,
    SessionFilter, SessionStore, build_handoff_package, compact_conversation, new_conversation_id,
    summary_budget_for_provider,
};
use settings::{ProviderModelPreference, ProviderPreferences};

use crate::when;

mod sync;

/// A provider openAE can drive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HarnessKind {
    /// OpenCode's local service (the default).
    #[default]
    OpenCode,
    /// Anthropic's Claude Code CLI.
    Claude,
    /// OpenAI's Codex app-server.
    Codex,
}

impl HarnessKind {
    /// Every provider openAE knows, in picker order.
    pub const ALL: [Self; 3] = [Self::Claude, Self::OpenCode, Self::Codex];

    /// The stable provider id persisted in the session database.
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    /// Its program, for updates.
    pub(crate) fn agent(self) -> agent_updates::Agent {
        match self {
            Self::OpenCode => agent_updates::Agent::OpenCode,
            Self::Claude => agent_updates::Agent::Claude,
            Self::Codex => agent_updates::Agent::Codex,
        }
    }

    /// Parses a persisted provider id.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "opencode" => Some(Self::OpenCode),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    /// The provider's display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
        }
    }

    /// Starts the harness. Blocking - call it on an `smol::unblock` thread.
    /// Its agents get `tools`, where the provider can take them.
    pub(crate) fn start(
        self,
        tools: Option<Arc<dyn Toolbox>>,
    ) -> Result<Arc<dyn Harness>, HarnessError> {
        Ok(match self {
            Self::OpenCode => {
                let harness = OpenCodeHarness::discover()?;
                Arc::new(match tools {
                    Some(tools) => harness.with_tools(tools),
                    None => harness,
                })
            }
            Self::Claude => {
                let harness = ClaudeHarness::start()?;
                Arc::new(match tools {
                    Some(tools) => harness.with_tools(tools),
                    None => harness,
                })
            }
            Self::Codex => {
                let harness = CodexHarness::start()?;
                Arc::new(match tools {
                    Some(tools) => harness.with_tools(tools),
                    None => harness,
                })
            }
        })
    }
}

/// A pending provider/model choice the user staged in the picker. It does not
/// change the active session until the next message is sent, so a misclick
/// can be reverted simply by picking the current provider/model again or by
/// pressing Undo on the staged banner.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PendingSwitch {
    /// The provider to switch to with the next message, when it differs from
    /// the conversation's active provider.
    pub provider: Option<HarnessKind>,
    /// The model to use with the next message, on the staged provider when
    /// one is staged and on the active provider otherwise.
    pub model: Option<ModelRef>,
    /// The permission mode picked for the staged provider. `None` lets it be
    /// worked out from what the conversation has (see `modes`).
    pub mode: Option<String>,
    /// The reasoning effort staged with the model; `None` for its default.
    pub effort: Option<String>,
}

impl PendingSwitch {
    pub fn is_empty(&self) -> bool {
        self.provider.is_none() && self.model.is_none()
    }
}

/// Whether two model references name the same model. Display names are not
/// part of a model's identity: a saved preference carries no name while a
/// picker selection does.
fn same_model(a: &ModelRef, b: &ModelRef) -> bool {
    a.provider_id == b.provider_id && a.model_id == b.model_id
}

/// What the chat store tells its subscribers.
pub enum ChatEvent {
    /// A conversation, execution, handoff, session list or filter changed.
    Changed,
    /// Transcript content of one conversation changed (streaming text, tool
    /// rows, notices). Views showing other conversations need not repaint.
    TranscriptUpdated {
        /// The openAE conversation whose transcript changed.
        conversation_id: String,
    },
    /// A chat tab to open or focus for an openAE conversation.
    Opened {
        /// The stable openAE conversation id.
        conversation_id: String,
        /// The conversation's title.
        title: String,
    },
    /// A message that was accepted could not go out after all; the panel
    /// puts the text back in the composer.
    SendFailed {
        /// The openAE conversation it was written in.
        conversation_id: String,
        /// The user text that was not sent.
        text: String,
    },
    /// A conversation's tab should show one of its activities:
    /// [`ChatStore::take_asked_activity`] says which.
    ShowActivity {
        /// The openAE conversation the activity belongs to.
        conversation_id: String,
    },
    /// A file listed by the agent should open beside the chat, on `line`
    /// when the mention named one.
    OpenFile {
        /// The openAE conversation whose chat listed the file.
        conversation_id: String,
        /// The resolved file path.
        path: PathBuf,
        /// 1-based line to reveal, when known.
        line: Option<u32>,
        /// The agent changed the file, so what changed is shown.
        edited: bool,
    },
    /// An agent opened a terminal, which needs a tab.
    TerminalOpened,
    /// An agent opened a browser page, which needs a tab.
    PageOpened,
    /// An agent wants an open tab somewhere else.
    TabMoved {
        /// The openAE conversation it works in.
        conversation_id: String,
        tab: crate::agent_tools::TabLink,
        place: crate::agent_tools::Place,
    },
}

/// How many canonical messages a conversation opens with. Older messages
/// are read as the reader scrolls toward the top.
pub const HISTORY_PAGE: usize = 60;

/// One openAE conversation's live state as the chat tab and the session list
/// show it.
#[derive(Clone)]
pub struct LiveSession {
    /// The stable openAE conversation id.
    pub conversation_id: String,
    /// The provider currently active for this conversation.
    pub harness: HarnessKind,
    /// The active provider's native session id, when one exists.
    pub native_session_id: Option<String>,
    /// The conversation's title.
    pub title: String,
    /// The active provider's live status (used by the transcript's working
    /// rows and permission/question panels).
    pub status: SessionLiveStatus,
    pub usage: Usage,
    /// The conversation so far: canonical history, then the live parts.
    pub entries: Vec<TranscriptEntry>,
    /// Parallel to `entries`: the canonical message row id for persisted
    /// entries, `None` for live-only entries such as reasoning or a tool
    /// still running.
    pub persisted: Vec<Option<i64>>,
    /// When each stored message of the user was sent, in Unix seconds, by
    /// its row id.
    pub said_at: HashMap<i64, i64>,
    /// The reply streaming now.
    pub streaming_text: String,
    /// The reasoning streaming now. Never persisted or handed off.
    pub streaming_thinking: String,
    /// Messages sent during the turn that have no place among the entries
    /// yet, oldest first.
    pub(super) steered: Vec<helpers::Steered>,
    /// What the agent waits on the user for, oldest first. Several can be
    /// open at once: parallel tool calls and subagents each ask for
    /// themselves.
    pub held: Vec<HeldRequest>,
    /// Status lines that are not conversation, newest last.
    pub notices: Vec<NoticeLine>,
    /// Errors shown in the transcript as expandable cards, newest last.
    pub errors: Vec<ErrorLine>,
    /// The agent mode the active provider runs, when known.
    pub agent: Option<String>,
    /// The model the active provider runs, when known.
    pub model: Option<ModelRef>,
    /// The reasoning effort picked for it; `None` for its default.
    pub effort: Option<String>,
    /// The newest execution of this conversation, active or terminal.
    pub execution: Option<ExecutionRecord>,
    /// The completed execution the user has already opened: its done
    /// check is acknowledged and no longer shown until a new execution
    /// completes.
    pub seen_execution_id: Option<i64>,
    /// The newest visible handoff (preparing, failed, or completed but not
    /// yet delivered with a user message).
    pub handoff: Option<HandoffRecord>,
    /// Long-running work reported outside the turn (subagents,
    /// background tasks, dev servers, processes), oldest first. Shared, so
    /// a view can hold them for a frame without copying what they printed.
    pub activities: Arc<Vec<agent::activity::ActivityInfo>>,
    /// Whether canonical history older than the loaded entries exists.
    pub has_older: bool,
    /// Sequence number of the oldest loaded canonical message, when any.
    pub oldest_seq: Option<i64>,
}

impl LiveSession {
    fn blank(conversation_id: String, harness: HarnessKind) -> Self {
        Self {
            conversation_id,
            harness,
            native_session_id: None,
            title: "New chat".to_owned(),
            status: SessionLiveStatus::Idle,
            usage: Usage::default(),
            entries: Vec::new(),
            persisted: Vec::new(),
            said_at: HashMap::new(),
            streaming_text: String::new(),
            streaming_thinking: String::new(),
            steered: Vec::new(),
            held: Vec::new(),
            notices: Vec::new(),
            errors: Vec::new(),
            agent: None,
            model: None,
            effort: None,
            execution: None,
            seen_execution_id: None,
            handoff: None,
            activities: Arc::default(),
            has_older: false,
            oldest_seq: None,
        }
    }

    /// Messages sent during the turn that the agent hasn't got to yet.
    pub fn waiting_messages(&self) -> impl Iterator<Item = &str> {
        self.steered.iter().map(|steered| steered.text.as_str())
    }

    /// When the user sent entry `index`, if it is a stored message of theirs.
    pub fn said_at_ms(&self, index: usize) -> Option<i64> {
        let id = (*self.persisted.get(index)?)?;
        self.said_at.get(&id).map(|seconds| seconds * 1000)
    }

    /// Whether a turn, background work or a handoff is under way.
    fn working(&self) -> bool {
        self.execution
            .as_ref()
            .is_some_and(|execution| execution.state.is_active())
            || self
                .activities
                .iter()
                .any(|activity| activity.status.is_active())
            || self
                .handoff
                .as_ref()
                .is_some_and(|handoff| handoff.state == HandoffState::Preparing)
    }

    /// The request to put in front of the user now, when it is a permission.
    pub fn pending_permission(&self) -> Option<&PermissionRequest> {
        match self.held.first()? {
            HeldRequest::Permission(request) => Some(request),
            HeldRequest::Question(_) => None,
        }
    }

    /// The request to put in front of the user now, when it is a question.
    pub fn pending_question(&self) -> Option<&Question> {
        match self.held.first()? {
            HeldRequest::Question(question) => Some(question),
            HeldRequest::Permission(_) => None,
        }
    }

    /// Adds a request to the end of the queue. One it already holds is only
    /// brought up to date.
    fn hold(&mut self, request: HeldRequest) {
        match self.held.iter_mut().find(|held| held.id() == request.id()) {
            Some(held) => *held = request,
            None => self.held.push(request),
        }
        self.show_first_held();
    }

    /// Takes the request `id` out of the queue. The turn carries on once the
    /// last one is gone.
    fn settle(&mut self, id: &str) -> Option<HeldRequest> {
        let index = self.held.iter().position(|held| held.id() == id)?;
        let request = self.held.remove(index);
        if self.held.is_empty() {
            self.status = SessionLiveStatus::Running;
        } else {
            self.show_first_held();
        }
        Some(request)
    }

    fn show_first_held(&mut self) {
        if let Some(first) = self.held.first() {
            self.status = first.status();
        }
    }

    /// Whether the provider's transcript can add to what is shown. Only
    /// OpenCode is a shared server other clients drive; the others fill an
    /// empty imported conversation and never rewrite one that has history.
    fn takes_transcript(&self) -> bool {
        self.harness == HarnessKind::OpenCode || self.entries.is_empty()
    }

    /// What the provider should run this conversation's session with.
    fn setup(&self) -> SessionSetup {
        SessionSetup {
            mode: self.agent.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        }
    }
}

/// One row of the session list: the openAE conversation plus its provider
/// participations, latest execution and latest handoff.
#[derive(Clone)]
pub struct ConversationRow {
    pub record: ConversationRecord,
    pub participations: Vec<ProviderParticipation>,
    pub execution: Option<ExecutionRecord>,
    pub handoff: Option<HandoffRecord>,
}

impl ConversationRow {
    /// Whether the conversation has an execution still in flight.
    pub fn working(&self) -> bool {
        self.execution
            .as_ref()
            .is_some_and(|execution| execution.state.is_active())
    }
}

/// One status line under the conversation, with the severity the provider
/// gave it.
#[derive(Clone, Debug, PartialEq)]
pub struct NoticeLine {
    pub text: String,
    pub level: NoticeLevel,
}

/// One failure shown as an expandable card in the transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorLine {
    /// Friendly category driving the card's headline and explanation.
    pub category: ErrorCategory,
    /// An operation-specific headline (for example "Couldn't send the
    /// message") shown instead of the category's default title.
    pub context: Option<String>,
    /// The provider's or backend's own error text, revealed when expanded.
    pub detail: String,
}

impl ErrorLine {
    /// Builds an error line from a category, optional headline and detail.
    pub fn new(category: ErrorCategory, context: Option<&str>, detail: impl Into<String>) -> Self {
        Self {
            category,
            context: context.map(str::to_owned),
            detail: detail.into(),
        }
    }
}

pub struct ChatStore {
    root: PathBuf,
    sessions_db: SessionStore,
    /// Providers being connected right now.
    connecting: HashSet<HarnessKind>,
    /// Last connection or discovery error per provider.
    errors: HashMap<HarnessKind, SharedString>,
    /// The provider new chats start on.
    harness_kind: HarnessKind,
    /// What new chats start on, from settings.
    default_chat: Option<settings::DefaultChat>,
    /// Whether messages reach an agent that is at work, from settings.
    steering: bool,
    /// How many did, which numbers them.
    steered: u64,
    /// Provider switches and default models from the shared settings.
    provider_prefs: ProviderPreferences,
    /// Every connected provider, kept so chats from one keep working while
    /// another is active.
    harnesses: HashMap<HarnessKind, Arc<dyn Harness>>,
    /// Providers being updated, and whether each is wanted: none of them
    /// starts until that is over.
    held: HashMap<HarnessKind, bool>,
    /// Which program each connected provider was started from.
    programs: HashMap<HarnessKind, ProgramStamp>,
    /// Providers to start again once nothing works in them, because their
    /// program was updated.
    outdated: HashSet<HarnessKind>,
    /// Who waits for a provider being connected.
    connect_waiters: HashMap<HarnessKind, Vec<ConnectWaiter>>,
    capabilities: HashMap<HarnessKind, Capabilities>,
    unsupported_discovery: HashSet<HarnessKind>,
    catalogs: HashMap<HarnessKind, Catalog>,
    /// Live conversation state, keyed by openAE conversation id.
    live: HashMap<String, LiveSession>,
    /// "provider_id:native_session_id" -> openAE conversation id, so provider
    /// events resolve without a database query.
    native_index: HashMap<String, String>,
    /// The active provider of every known conversation, by openAE id.
    kinds: HashMap<String, HarnessKind>,
    /// Conversations whose first-send provider session is being created.
    creating: HashSet<String>,
    /// Conversations with an older-history page read in flight.
    loading_older: HashSet<String>,
    /// Provider/model choices staged until the next message is sent.
    pending_switches: HashMap<String, PendingSwitch>,
    /// The choice each switch being prepared was started with, staged again
    /// when it doesn't work out.
    staged_before: HashMap<String, PendingSwitch>,
    /// Messages waiting for their provider: to connect, or to be ready for
    /// the conversation after a switch.
    queued_sends: HashMap<String, String>,
    /// Conversations whose staged model is being applied before a send.
    applying: HashSet<String>,
    /// Conversations restored from the database, for the session list.
    conversations: Vec<ConversationRow>,
    /// Unlinked provider sessions discovered for this project.
    external_sessions: Vec<DiscoveredSessionRecord>,
    filter: SessionFilter,
    attaching: HashSet<String>,
    /// Conversations loaded for a tab nobody has looked at yet: their
    /// provider session is left alone until then.
    dormant: HashSet<String>,
    /// When each loaded conversation was last at work or typed in.
    used: HashMap<String, Instant>,
    /// Conversations whose session was made ready for a message.
    warmed: HashSet<String>,
    /// Conversations whose session was let go of since they were last used.
    rested: HashSet<String>,
    /// The open tabs, by conversation: each holds the other end.
    watched: HashMap<String, Weak<Watched>>,
    /// The activity a conversation's tab was asked to show, until it does.
    asked_activity: Option<(String, Option<String>)>,
    /// Conversations whose provider transcript is being fetched.
    syncing: HashSet<String>,
    /// Conversations that asked for another sync while one was in flight.
    sync_again: HashSet<String>,
    /// Kept so dropping the store cancels the ticker instead of leaving a
    /// timer loop behind (important for short-lived test contexts).
    ticker_task: Option<Task<()>>,
    refresh_count: usize,
    /// Providers whose session list is being read.
    refreshing: HashSet<HarnessKind>,
    /// Providers whose session list should be read once more after that.
    refresh_again: HashSet<HarnessKind>,
}

/// Kept by a tab for as long as it shows a conversation.
pub struct Watched;

/// Where a finished connection attempt is reported.
type ConnectWaiter = smol::channel::Sender<Result<Arc<dyn Harness>, String>>;

impl EventEmitter<ChatEvent> for ChatStore {}

mod activity;
mod calls;
mod connect;
mod events;
mod handoff;
mod helpers;
mod lists;
mod manage;
mod modes;
mod open;
pub mod samples;
mod send;
mod staging;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use modes::{EffortChoice, ModeChoice};

impl Drop for ChatStore {
    fn drop(&mut self) {
        for (_, harness) in self.harnesses.drain() {
            connect::retire(harness);
        }
    }
}

impl ChatStore {
    /// An in-memory session store, used by tests and previews.
    pub fn new(root: PathBuf) -> Self {
        #[expect(
            clippy::expect_used,
            reason = "an empty in-memory database always opens"
        )]
        let sessions_db = SessionStore::open_in_memory().expect("open in-memory session store");
        Self::with_store(root, sessions_db)
    }

    /// A store backed by the shared on-disk session database.
    pub fn with_store(root: PathBuf, sessions_db: SessionStore) -> Self {
        let filter = sessions_db.session_filter().unwrap_or_default();
        let mut this = Self {
            root,
            sessions_db,
            connecting: HashSet::new(),
            errors: HashMap::new(),
            harness_kind: HarnessKind::default(),
            default_chat: None,
            steering: false,
            steered: 0,
            provider_prefs: ProviderPreferences::default(),
            harnesses: HashMap::new(),
            held: HashMap::new(),
            programs: HashMap::new(),
            outdated: HashSet::new(),
            connect_waiters: HashMap::new(),
            capabilities: HashMap::new(),
            unsupported_discovery: HashSet::new(),
            catalogs: HashMap::new(),
            live: HashMap::new(),
            native_index: HashMap::new(),
            kinds: HashMap::new(),
            creating: HashSet::new(),
            loading_older: HashSet::new(),
            pending_switches: HashMap::new(),
            staged_before: HashMap::new(),
            queued_sends: HashMap::new(),
            applying: HashSet::new(),
            conversations: Vec::new(),
            external_sessions: Vec::new(),
            filter,
            attaching: HashSet::new(),
            dormant: HashSet::new(),
            used: HashMap::new(),
            warmed: HashSet::new(),
            rested: HashSet::new(),
            watched: HashMap::new(),
            asked_activity: None,
            syncing: HashSet::new(),
            sync_again: HashSet::new(),
            ticker_task: None,
            refresh_count: 0,
            refreshing: HashSet::new(),
            refresh_again: HashSet::new(),
        };
        this.reload_lists();
        this
    }

    /// The shared session database handle.
    pub fn session_store(&self) -> SessionStore {
        self.sessions_db.clone()
    }

    /// Asks the workspace to open a file listed by the agent beside that
    /// conversation's chat pane: what changed in it when the agent `edited`
    /// it, or else the file.
    pub fn request_open_listed_file(
        &mut self,
        conversation_id: &str,
        path: PathBuf,
        line: Option<u32>,
        edited: bool,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ChatEvent::OpenFile {
            conversation_id: conversation_id.to_owned(),
            path,
            line,
            edited,
        });
    }

    /// The project folder this store serves.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether an agent is working, or a message is on its way to one.
    pub fn busy(&self) -> bool {
        !self.queued_sends.is_empty()
            || !self.creating.is_empty()
            || !self.applying.is_empty()
            || self.live.values().any(LiveSession::working)
    }

    /// The provider new chats start on.
    pub fn default_provider(&self) -> HarnessKind {
        self.harness_kind
    }

    /// The project folder's display name.
    pub fn project_name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.root.to_string_lossy().to_string())
    }

    fn project_root_string(&self) -> String {
        self.root.to_string_lossy().to_string()
    }

    /// Starts a background ticker that clears expired snoozes and keeps
    /// running-session elapsed times repainting. Safe to call more than once.
    pub fn start_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker_task.is_some() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        });
        self.ticker_task = Some(task);
    }

    /// One tick: expires timed snoozes and repaints while anything is
    /// running, preparing or snoozed until a time.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        self.restart_outdated(cx);
        self.rest_idle(cx);
        let now = when::unix_now();
        let mut changed = false;
        // Only touch SQLite when a timed snooze is actually due.
        let due = self.conversations.iter().any(|row| {
            row.record.deleted_at.is_none()
                && row
                    .record
                    .snoozed_until
                    .is_some_and(|until| until > 0 && until <= now)
        });
        if due {
            match self.sessions_db.expire_snoozes(now) {
                Ok(expired) if !expired.is_empty() => {
                    changed = true;
                    self.reload_lists();
                }
                _ => {}
            }
        }
        let running = self.live.values().any(LiveSession::working)
            || self
                .conversations
                .iter()
                .any(|row| row.record.deleted_at.is_none() && row.working());
        let timed_snooze = self.conversations.iter().any(|row| {
            row.record.deleted_at.is_none()
                && row.record.snoozed_until.is_some_and(|until| until > 0)
        });
        let preparing = self.conversations.iter().any(|row| {
            row.handoff
                .as_ref()
                .is_some_and(|handoff| handoff.state == HandoffState::Preparing)
        });
        // A timed snooze only shows minutes, so it repaints once a minute.
        let minute = timed_snooze && now % 60 == 0;
        if changed || running || minute || preparing {
            cx.notify();
            cx.emit(ChatEvent::Changed);
        }
    }
}
