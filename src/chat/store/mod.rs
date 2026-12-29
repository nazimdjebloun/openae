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
//! Switching a conversation's provider prepares what the next one has not
//! seen and waits for the user's next message to deliver it, so choosing a
//! provider never starts a turn by itself.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use host::process::ProgramStamp;

use agent::events::{
    AgentError, AgentEvent, AgentKindRef, Catalog, ErrorCategory, FormValue, HeldRequest,
    LimitWarning, ModeAccess, ModelRef, NoticeLevel, PermissionDecision, PermissionRequest,
    Question, SessionLiveStatus, SessionRef, SessionSummary, SessionUpdate, TokenCounts,
    TranscriptEntry, TurnOutcome, Usage, classify_error, mode_for_new_chats_with_default,
};
use agent::{
    AntigravityHarness, Capabilities, ClaudeHarness, CodexHarness, GrokHarness, Harness,
    HarnessError, HarnessOptions, OpenCodeHarness, SessionSetup, Toolbox,
};
use gpui_kit::prelude::*;
use gpui_kit::{AsyncApp, Entity, EventEmitter, SharedString, Task, WeakEntity};
use host::log::LogErr as _;
use projects::ProjectId;
use sessions::{
    CanonicalMessage, CompactionInput, ConversationRecord, DiscoveredSessionInput,
    DiscoveredSessionRecord, ExecutionRecord, ExecutionState, HandoffFinalize, HandoffRecord,
    HandoffState, ModelSpec, NewConversation, NewHandoff, NewMessage, ProviderParticipation,
    SessionStore, SessionUsage, Tokens, build_cut_off_package, build_handoff_package,
    compact_conversation, fits_whole, handoff_budget, new_conversation_id, summary_request,
    unseen_by,
};
use settings::{ProviderModelPreference, ProviderPreferences, SessionFilter};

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
    /// SpaceXSI's Grok Build CLI over ACP.
    Grok,
    /// Google's Antigravity CLI over ACP.
    Antigravity,
}

impl HarnessKind {
    /// Every provider openAE knows, in picker order.
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::OpenCode,
        Self::Codex,
        Self::Grok,
        Self::Antigravity,
    ];

    /// The stable provider id persisted in the session database.
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
        }
    }

    /// Its program, for updates.
    pub(crate) fn agent(self) -> agent_updates::Agent {
        match self {
            Self::OpenCode => agent_updates::Agent::OpenCode,
            Self::Claude => agent_updates::Agent::Claude,
            Self::Codex => agent_updates::Agent::Codex,
            Self::Grok => agent_updates::Agent::Grok,
            Self::Antigravity => agent_updates::Agent::Antigravity,
        }
    }

    /// Parses a persisted provider id.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "opencode" => Some(Self::OpenCode),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "grok" => Some(Self::Grok),
            "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }

    /// The provider's display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
            Self::Antigravity => "Antigravity",
        }
    }

    /// Starts the harness. Blocking - call it on an `smol::unblock` thread.
    /// Its agents get `tools`, where the provider can take them.
    pub(crate) fn start(
        self,
        tools: Option<Arc<dyn Toolbox>>,
        options: HarnessOptions,
    ) -> Result<Arc<dyn Harness>, HarnessError> {
        let _ = options;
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
            Self::Grok => {
                let harness = GrokHarness::start()?;
                Arc::new(match tools {
                    Some(tools) => harness.with_tools(tools),
                    None => harness,
                })
            }
            Self::Antigravity => {
                let harness = AntigravityHarness::start()?.with_options(options);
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
    /// The independent permission mode picked for the staged provider.
    pub permission: Option<String>,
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
    /// A conversation works in another folder of the project now.
    Moved {
        /// The openAE conversation.
        conversation_id: String,
    },
    /// A conversation left the list: its tab closes.
    PutAway {
        /// The openAE conversation.
        conversation_id: String,
        how: PutAway,
    },
    /// The user hid the warning of a usage limit, for the settings.
    LimitHidden(settings::HiddenLimit),
    /// The user picked which sessions the list shows, for the settings.
    FilterPicked(SessionFilter),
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
    /// A chat's turn is over and the worktree it worked in isn't there any
    /// more: the agent may have deleted it.
    FolderGone {
        /// The worktree.
        checkout: i64,
    },
    /// An agent opened a browser page, which needs a tab.
    PageOpened,
    /// An agent wants an open tab somewhere else.
    TabMoved {
        /// The openAE conversation it works in.
        conversation_id: String,
        tab: crate::agent_tools::TabLink,
        place: crate::agent_tools::Place,
    },
    /// An agent wants a tab opened, or to know which are open. A window
    /// that hears it has to answer.
    TabAsked(crate::agent_tools::TabAsk),
    /// An agent wants to know which repo the window shows.
    RepoAsked(crate::agent_tools::RepoAsk),
    /// A pull request, issue or CI run the chat links to should open beside
    /// it.
    OpenWeb {
        /// The openAE conversation whose chat links to it.
        conversation_id: String,
        link: forge::WebLink,
    },
    /// A chat linked in another one should open beside it.
    OpenLinked {
        /// The openAE conversation that links to it.
        from: String,
        conversation_id: String,
        title: String,
    },
    /// The same, for a chat of another project.
    OpenElsewhere {
        /// That project's folder.
        root: PathBuf,
        conversation_id: String,
    },
}

/// How many canonical messages a conversation opens with, and as many again
/// at most when that is what it takes to start with the message that began a
/// turn. Older messages are read as the reader scrolls toward the top.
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
    /// The folder its agents work in.
    pub folder: PathBuf,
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
    /// The usage limits that are nearly used up, each once.
    pub limits: Vec<LimitWarning>,
    /// Errors shown in the transcript as expandable cards, newest last.
    pub errors: Vec<ErrorLine>,
    /// The agent mode the active provider runs, when known.
    pub agent: Option<String>,
    /// The independent permission mode it runs, when the provider has one.
    pub permission: Option<String>,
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
    /// What each provider switch handed over, by the switch's id.
    pub handovers: HashMap<i64, Arc<HandoffRecord>>,
    /// The switch whose handover a message of the user brought, by the
    /// message's row id.
    pub brought: HashMap<i64, i64>,
    /// Long-running work reported outside the turn (subagents,
    /// background tasks, dev servers, processes), oldest first. Shared, so
    /// a view can hold them for a frame without copying what they printed.
    pub activities: Arc<Vec<agent::activity::ActivityInfo>>,
    /// Synthetic sub-agent activities for this chat's delegated children.
    /// Built from the real child conversations for display and status; never
    /// persisted as provider activities.
    pub delegated: Arc<Vec<agent::activity::ActivityInfo>>,
    /// Whether a wait tool is currently blocked on delegated children.
    pub delegation_waiting: bool,
    /// A delegated child needing the user: `Some(true)` for permission,
    /// `Some(false)` for a question.
    pub delegation_needs_input: Option<bool>,
    /// Whether all active delegated children are still waiting for a slot.
    pub delegation_queued: bool,
    /// The chats the user lets its agent see besides this one.
    pub linked: HashSet<String>,
    /// Whether canonical history older than the loaded entries exists.
    pub has_older: bool,
    /// Sequence number of the oldest loaded canonical message, when any.
    pub oldest_seq: Option<i64>,
    /// The user's message that began the turn the loaded entries start in the
    /// middle of, when it isn't loaded itself.
    pub began: Option<CanonicalMessage>,
    /// Indices in `entries` where a page of older history was joined to what
    /// was loaded before. A tool group never spans a seam, so loading an older
    /// page leaves the rows it already showed as they were.
    pub seams: Vec<usize>,
}

impl LiveSession {
    fn blank(conversation_id: String, harness: HarnessKind, folder: PathBuf) -> Self {
        Self {
            conversation_id,
            harness,
            native_session_id: None,
            folder,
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
            limits: Vec::new(),
            errors: Vec::new(),
            agent: None,
            permission: None,
            model: None,
            effort: None,
            execution: None,
            seen_execution_id: None,
            handoff: None,
            handovers: HashMap::new(),
            brought: HashMap::new(),
            activities: Arc::default(),
            delegated: Arc::default(),
            delegation_waiting: false,
            delegation_needs_input: None,
            delegation_queued: false,
            linked: HashSet::new(),
            has_older: false,
            oldest_seq: None,
            began: None,
            seams: Vec::new(),
        }
    }

    /// Whether a page of older history begins at `index`.
    pub fn starts_page(&self, index: usize) -> bool {
        self.seams.binary_search(&index).is_ok()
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

    /// Keeps what a finished switch handed over, to show it.
    fn keep_handover(&mut self, handoff: &HandoffRecord) {
        if handoff.state == HandoffState::Completed {
            self.handovers.insert(handoff.id, Arc::new(handoff.clone()));
        }
    }

    /// The switch whose handover went out with entry `index`.
    pub fn brought_by(&self, index: usize) -> Option<&Arc<HandoffRecord>> {
        let message = (*self.persisted.get(index)?)?;
        self.handovers.get(self.brought.get(&message)?)
    }

    /// Whether nothing was sent in it: no stored messages, no executions and
    /// no handoff.
    fn unused(&self) -> bool {
        self.persisted.iter().all(Option::is_none)
            && self.execution.is_none()
            && self.handoff.is_none()
    }

    /// Whether a turn, background work or a handoff is under way.
    fn working(&self) -> bool {
        self.execution
            .as_ref()
            .is_some_and(|execution| execution.state.is_active())
            || self
                .activities
                .iter()
                .chain(self.delegated.iter())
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
            permission: self.permission.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        }
    }
}

/// One row of the session list: the openAE conversation plus its provider
/// participations, latest execution and latest handoff.
#[derive(Clone, PartialEq)]
pub struct ConversationRow {
    pub record: ConversationRecord,
    pub participations: Vec<ProviderParticipation>,
    pub execution: Option<ExecutionRecord>,
    pub handoff: Option<HandoffRecord>,
    /// Nothing was ever sent in it.
    pub never_sent: bool,
}

impl ConversationRow {
    /// Whether the conversation has an execution still in flight.
    pub fn working(&self) -> bool {
        self.execution
            .as_ref()
            .is_some_and(|execution| execution.state.is_active())
    }
}

/// One status line of the conversation, with the severity the provider gave
/// it.
#[derive(Clone, Debug, PartialEq)]
pub struct NoticeLine {
    pub text: String,
    pub level: NoticeLevel,
    /// How many entries were there when it came: it stays behind those.
    pub at: usize,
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
    /// How many entries were there when it came: it stays behind those.
    pub at: usize,
}

impl ErrorLine {
    /// Builds an error line from a category, optional headline and detail.
    pub fn new(category: ErrorCategory, context: Option<&str>, detail: impl Into<String>) -> Self {
        Self {
            category,
            context: context.map(str::to_owned),
            detail: detail.into(),
            at: 0,
        }
    }

    /// Whether both report the same failure, wherever they came.
    fn says_same(&self, other: &Self) -> bool {
        (self.category, &self.context, &self.detail)
            == (other.category, &other.context, &other.detail)
    }
}

/// Has `sessions` keep the folder at `root` as a project, for stores that get
/// theirs from no window.
pub(crate) fn add_project(sessions: &SessionStore, root: &Path) -> ProjectId {
    let mut registry = sessions
        .projects()
        .log_err("chat", "read the projects")
        .unwrap_or_default()
        .registry;
    let project = registry.add(root, when::unix_now_ms(), || sessions.new_id());
    let rows: Vec<_> = (0..).zip(registry.projects).collect();
    sessions
        .save_projects(&rows)
        .log_err("chat", "store the project");
    project
}

pub struct ChatStore {
    project: ProjectId,
    /// The project's main folder.
    root: PathBuf,
    /// The project's folders. A store that only just started has none, and
    /// keeps every chat in the main one.
    folders: Option<Folders>,
    /// The checkout on show, which new chats work in.
    shown: Option<(i64, PathBuf)>,
    /// The main folder is a Git repo.
    is_repo: bool,
    /// The project's worktrees that were removed, and those whose folder a
    /// chat didn't find.
    removed: HashSet<i64>,
    missing: HashSet<i64>,
    /// How the branches of those stand, as far as that was read.
    branches_left: HashMap<i64, git::BranchLeft>,
    /// The worktrees agents want the user asked about, once they are done.
    to_remove: HashSet<PathBuf>,
    /// The session database. What is stored and read goes through its queue.
    db: Database,
    /// The provider new chats start on.
    harness_kind: HarnessKind,
    /// What new chats start on, from settings.
    default_chat: Option<settings::DefaultChat>,
    /// Whether messages reach an agent that is at work, from settings.
    steering: bool,
    /// Whether a provider that is left sums up a long conversation, from
    /// settings.
    summaries: bool,
    /// Whether agents get openAE's titles for the chats it started, from
    /// settings.
    marking: bool,
    /// Whether the steps of a turn start unfolded, from settings.
    unfold_steps: bool,
    /// Whether chats warn of limits nearly used up, and the ones hidden until
    /// they start over, from settings.
    warn_limits: bool,
    hidden_limits: Vec<settings::HiddenLimit>,
    /// Chats a turn ended in, whose agent may not have the title yet.
    untold: HashSet<String>,
    /// Chats an agent writes the title of right now.
    naming: HashSet<String>,
    /// How many did, which numbers them.
    steered: u64,
    /// Provider switches and default models from the shared settings.
    provider_prefs: ProviderPreferences,
    /// Each provider: its connection and what it offers.
    providers: Providers,
    /// Each chat that is loaded or that something is under way in.
    chats: Chats,
    /// "provider_id:native_session_id" -> openAE conversation id, so provider
    /// events resolve without a database query.
    native_index: HashMap<String, String>,
    /// What the session list shows, as last read.
    lists: Lists,
    /// What of that is out of date.
    stale: Stale,
    filter: SessionFilter,
    /// The activity a conversation's tab was asked to show, until it does.
    asked_activity: Option<(String, Option<String>)>,
    /// The chats agents started since openAE was opened, and how many.
    started: Vec<Started>,
    agents_started: usize,
    /// Parents currently blocked in a wait tool, by conversation.
    delegation_waits: HashMap<String, delegations::WaitMark>,
    /// Tabs agents asked for while no window showed the project, and the
    /// conversation of each.
    kept_tabs: Vec<(String, crate::agent_tools::Opening)>,
    /// Kept so dropping the store cancels the ticker instead of leaving a
    /// timer loop behind (important for short-lived test contexts).
    ticker_task: Option<Task<()>>,
    refresh_count: usize,
    /// Its agents were let go of for good: what they still say is left out, as
    /// what they said before is stored already.
    ended: bool,
}

/// Kept by a tab for as long as it shows a conversation.
pub struct Watched;

/// Where a finished connection attempt is reported.
type ConnectWaiter = smol::channel::Sender<Result<Arc<dyn Harness>, String>>;

impl EventEmitter<ChatEvent> for ChatStore {}

mod activity;
mod away;
mod calls;
mod connect;
mod database;
mod delegations;
mod events;
mod folders;
mod handoff;
mod helpers;
mod limits;
mod linked;
mod lists;
mod manage;
mod modes;
mod open;
pub mod samples;
mod send;
mod staging;
mod started;
mod state;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod titles;
mod unsent;

pub use connect::ModelsRead;
pub use database::Database;
pub use folders::{ChatDoing, FolderChat, FolderChats, Folders, GoOn, Lost, Making, PlaceChoice};
use lists::{Lists, Stale};
pub use manage::FiledAs;
pub use modes::{EffortChoice, ModeChoice};
pub(crate) use started::{Progress, Started};
use state::{Chat, Chats, Providers};
pub use unsent::{PutAway, Standing};

pub(crate) use connect::wait_for_ends;
pub(crate) use delegations::{
    ACTIVITY_PREFIX as DELEGATION_ACTIVITY_PREFIX, DelegationRequest, access_word, parse_access,
};
pub use delegations::{DelegationPhase, DelegationRun, DelegationSummary};

impl Drop for ChatStore {
    fn drop(&mut self) {
        self.end_agents();
    }
}

impl ChatStore {
    /// An in-memory session store, used by tests and previews.
    pub fn new(root: PathBuf) -> Self {
        #[expect(
            clippy::expect_used,
            reason = "an empty in-memory database always opens"
        )]
        let sessions = SessionStore::open_in_memory().expect("open in-memory session store");
        let project = add_project(&sessions, &root);
        Self::with_store(project, root, Database::immediate(sessions))
    }

    /// The store of a project in the shared on-disk session database, whose
    /// main folder is `root`.
    pub fn with_store(project: ProjectId, root: PathBuf, db: Database) -> Self {
        let mut this = Self {
            project,
            root,
            folders: None,
            shown: None,
            is_repo: false,
            removed: HashSet::new(),
            missing: HashSet::new(),
            branches_left: HashMap::new(),
            to_remove: HashSet::new(),
            db,
            harness_kind: HarnessKind::default(),
            default_chat: None,
            steering: false,
            marking: false,
            unfold_steps: false,
            warn_limits: true,
            hidden_limits: Vec::new(),
            untold: HashSet::new(),
            naming: HashSet::new(),
            summaries: false,
            steered: 0,
            provider_prefs: ProviderPreferences::default(),
            providers: Providers::default(),
            chats: Chats::default(),
            native_index: HashMap::new(),
            lists: Lists::default(),
            stale: Stale::default(),
            filter: SessionFilter::default(),
            asked_activity: None,
            started: Vec::new(),
            agents_started: 0,
            delegation_waits: HashMap::new(),
            kept_tabs: Vec::new(),
            ticker_task: None,
            refresh_count: 0,
            ended: false,
        };
        // It says which tabs come back, so the window waits for it, unless it
        // was read ahead.
        this.read_lists_now();
        this.reconcile_delegations_on_open();
        this
    }

    /// The shared session database.
    pub fn database(&self) -> Database {
        self.db.clone()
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

    /// Asks the workspace to open what a chat links to on GitHub beside it.
    pub fn request_open_web(
        &mut self,
        conversation_id: &str,
        link: forge::WebLink,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ChatEvent::OpenWeb {
            conversation_id: conversation_id.to_owned(),
            link,
        });
    }

    /// The main folder of the project this store serves. A chat may work in
    /// another one: [`Self::folder_of`].
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether an agent is working, or a message is on its way to one.
    pub fn busy(&self) -> bool {
        self.chats.iter().any(|(_, chat)| chat.sending())
            || self.chats.lives().any(LiveSession::working)
    }

    /// How many chats have an agent at work, or a message on its way to one.
    pub(crate) fn working_chats(&self) -> usize {
        self.chats
            .iter()
            .filter(|(id, chat)| {
                !self.is_delegated(id)
                    && (chat.sending() || self.chats.live(id).is_some_and(LiveSession::working))
            })
            .count()
    }

    /// Whether everything here was ended for good.
    pub(crate) fn ended(&self) -> bool {
        self.ended
    }

    /// The agents at work, or with a message on its way to them.
    pub(crate) fn working_agents(&self) -> Vec<HarnessKind> {
        HarnessKind::ALL
            .into_iter()
            .filter(|kind| self.has_work_on(*kind))
            .collect()
    }

    /// Ends everything here for good: the window closed. A message that still
    /// waited is a draft again.
    pub(in crate::chat) fn end(&mut self, cx: &mut Context<Self>) {
        self.end_agents();
        self.give_up_waiting(cx);
    }

    /// Lets go of every provider, and ends what its agents are on. What they
    /// said so far is kept.
    fn end_agents(&mut self) {
        self.ended = true;
        let now = when::unix_now();
        for live in self.chats.lives_mut() {
            events::keep_unfinished(&self.db, live, now);
            handoff::abandon(&self.db, live, now);
        }
        for kind in HarnessKind::ALL {
            if let Some(harness) = self.providers[kind].harness.take() {
                connect::end(harness, self.work_of(kind));
            }
        }
    }

    /// What the agents of `kind` are on, to end it.
    fn work_of(&self, kind: HarnessKind) -> Vec<connect::Work> {
        self.chats
            .lives()
            .filter(|live| live.harness == kind && live.working())
            .filter_map(|live| {
                Some(connect::Work {
                    session: SessionRef {
                        provider_session_id: live.native_session_id.clone()?,
                    },
                    background: connect::stop_handles(live),
                })
            })
            .collect()
    }

    /// The provider new chats start on.
    pub fn default_provider(&self) -> HarnessKind {
        self.default_chat()
            .map_or(self.harness_kind, |(kind, _)| kind)
    }

    /// The project folder's display name.
    pub fn project_name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.root.to_string_lossy().to_string())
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
        // The project's last window may have left something in the queue that
        // the list was read ahead of.
        self.reload_lists(cx);
    }

    /// One tick: expires timed snoozes and repaints while anything is
    /// running, preparing or snoozed until a time.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        self.restart_outdated(cx);
        self.rest_idle(cx);
        let now = when::unix_now();
        // Only ask SQLite when a timed snooze is actually due.
        let due = self.lists.conversations.iter().any(|row| {
            row.record.deleted_at.is_none()
                && row
                    .record
                    .snoozed_until
                    .is_some_and(|until| until > 0 && until <= now)
        });
        if due {
            self.with_database(
                move |db| db.expire_snoozes(now).log_err("chat", "end the snoozes"),
                |this, expired, cx| {
                    for id in expired.unwrap_or_default() {
                        this.reload_row(&id, cx);
                    }
                },
                cx,
            );
        }
        let running = self.chats.lives().any(LiveSession::working)
            || self
                .lists
                .conversations
                .iter()
                .any(|row| row.record.deleted_at.is_none() && row.working());
        let timed_snooze = self.lists.conversations.iter().any(|row| {
            row.record.deleted_at.is_none()
                && row.record.snoozed_until.is_some_and(|until| until > 0)
        });
        let preparing = self.lists.conversations.iter().any(|row| {
            row.handoff
                .as_ref()
                .is_some_and(|handoff| handoff.state == HandoffState::Preparing)
        });
        // A timed snooze only shows minutes, so it repaints once a minute.
        let minute = timed_snooze && now % 60 == 0;
        if running || minute || preparing {
            cx.notify();
            cx.emit(ChatEvent::Changed);
        }
    }
}
