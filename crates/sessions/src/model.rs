//! Plain data shapes shared by the store, compaction and the UI layer.

use serde::{Deserialize, Serialize};

/// The lifecycle of one execution (one user turn or attempted turn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionState {
    /// Accepted, waiting for the provider to start.
    Queued,
    /// The provider is answering.
    Running,
    /// The provider is waiting for a permission or question answer.
    WaitingForInput,
    /// The turn finished normally.
    Completed,
    /// The turn failed.
    Failed,
    /// The user stopped the turn.
    Interrupted,
}

impl ExecutionState {
    /// Stable database value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingForInput => "waiting_input",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parses a stored database value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "waiting_input" => Some(Self::WaitingForInput),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    /// Whether the execution is still in flight.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::WaitingForInput)
    }
}

/// Tokens an agent used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// What it was given, from its provider's cache or not.
    pub input: u64,
    /// What it said.
    pub output: u64,
    /// How much of the input came from the cache.
    pub cache_read: u64,
    /// How much of the input was put into the cache.
    pub cache_write: u64,
    /// Those it thought with, when its provider counts them apart.
    pub reasoning: u64,
}

/// What a chat is called here and in its agent's own list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatTitles {
    /// The provider it goes on with.
    pub provider_id: String,
    /// That provider's id of the session.
    pub native_session_id: String,
    /// Its title in openAE.
    pub title: String,
    /// The user gave it that title.
    pub locked: bool,
    /// What openAE last told the agent to call it.
    pub given: Option<String>,
    /// What the agent last said it is called.
    pub found: Option<String>,
}

/// What a session has used so far, as its agent reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionUsage {
    /// The agent's own estimate in US dollars, when it makes one.
    pub cost_usd: Option<f64>,
    /// Zero from an agent that only tells what each turn used.
    pub tokens: Tokens,
}

/// The lifecycle of a provider handoff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffState {
    /// Compaction and provider session setup are in progress.
    Preparing,
    /// The summary is ready and will be delivered with the next user message.
    Completed,
    /// Preparation failed; the previous provider stays active.
    Failed,
    /// The user cancelled preparation.
    Cancelled,
}

impl HandoffState {
    /// Stable database value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses a stored database value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "preparing" => Some(Self::Preparing),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// The kind of one canonical message. Reasoning is intentionally absent:
/// private chain-of-thought is never stored as canonical conversation data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    /// A message the user sent.
    User,
    /// Assistant-visible reply text.
    Assistant,
    /// A tool call and its outcome.
    Tool,
}

impl MessageKind {
    /// Stable database value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }

    /// Parses a stored database value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

/// A provider's model identity, stored without depending on the `agent` crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSpec {
    /// The model provider ("anthropic", "openai", ...).
    pub provider_id: String,
    /// The model id on that provider.
    pub model_id: String,
    /// The display name.
    pub name: String,
}

/// One openAE-owned conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct ConversationRecord {
    /// openAE's own conversation id; stable across provider switches.
    pub id: String,
    /// The project it belongs to.
    pub project_id: String,
    /// That project's main folder.
    pub project_root: String,
    /// The checkout of the project its agent works in.
    pub checkout_id: i64,
    /// That checkout's folder: the main one, or that of a worktree.
    pub folder: String,
    /// The conversation title.
    pub title: String,
    /// Whether the title was set by the user and should not be auto-replaced.
    pub title_locked: bool,
    /// The provider currently active for this conversation.
    pub active_provider: String,
    /// The active provider's native session id, when one exists.
    pub active_native_session_id: Option<String>,
    /// The active provider's agent mode, when known.
    pub agent: Option<String>,
    /// The active provider's separate permission mode, when known.
    pub permission: Option<String>,
    /// The active provider's model, when known.
    pub model: Option<ModelSpec>,
    /// The reasoning effort picked for that model; `None` for its default.
    pub effort: Option<String>,
    /// The newest turn whose outcome the user has seen.
    pub seen_execution_id: Option<i64>,
    /// `None` for no snooze, `Some(0)` for indefinite, `Some(ts)` until `ts`.
    pub snoozed_until: Option<i64>,
    /// When the conversation was archived.
    pub archived_at: Option<i64>,
    /// When the user marked the conversation done (work accepted; a
    /// separate state from archived/trashed, and undoable).
    pub done_at: Option<i64>,
    /// When the conversation was soft-deleted (moved to trash).
    pub deleted_at: Option<i64>,
    /// Whether it was started outside openAE and taken over from its provider.
    pub adopted: bool,
    /// Whether another chat started it as a delegated sub-agent. Delegated
    /// chats keep their session, transcript and usage, and are left out of
    /// the user's chat lists.
    pub delegated: bool,
    /// Creation time, Unix seconds.
    pub created_at: i64,
    /// Last metadata update, Unix seconds.
    pub updated_at: i64,
    /// Last real conversation activity, Unix seconds.
    pub last_activity_at: i64,
}

/// Lifecycle of one delegated sub-agent run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationState {
    /// Accepted, waiting for a concurrency slot.
    Queued,
    /// Started; the child may be starting, working or waiting for the user.
    Running,
    /// The child finished its turn normally.
    Completed,
    /// The child or its provider failed.
    Failed,
    /// The user or the parent stopped it.
    Cancelled,
    /// openAE closed before it finished.
    Interrupted,
}

impl DelegationState {
    /// Stable database value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parses a stored database value.
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            _ => return None,
        })
    }

    /// Whether the run is still going or waiting for a slot.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    /// Whether it has ended for good.
    pub fn is_terminal(self) -> bool {
        !self.is_active()
    }
}

/// One delegated sub-agent run, owned by a parent chat.
#[derive(Clone, Debug, PartialEq)]
pub struct DelegationRecord {
    /// openAE id of the delegation.
    pub id: String,
    /// The chat whose agent asked for it.
    pub parent_chat_id: String,
    /// Hidden conversation the child works in.
    pub child_chat_id: String,
    /// Short handle the parent uses, such as `d1`.
    pub handle: String,
    /// Ordering among the parent's children.
    pub position: i64,
    /// Parent turn that asked, when known.
    pub parent_turn_id: Option<i64>,
    /// Short name shown in the UI.
    pub title: String,
    /// Current lifecycle state.
    pub state: DelegationState,
    /// Provider the child runs on.
    pub provider: String,
    /// Chosen model, when resolved.
    pub model: Option<ModelSpec>,
    /// Chosen reasoning effort, when set.
    pub effort: Option<String>,
    /// Abstract access level (`read_only`, `ask`, `edits`, `auto`, `full`).
    pub access: Option<String>,
    /// Whether the child works in a worktree of its own.
    pub worktree: bool,
    /// Task given at spawn.
    pub task: String,
    /// Failure text, when failed.
    pub error: Option<String>,
    /// Creation time, Unix seconds.
    pub created_at: i64,
    /// When it started running, Unix seconds.
    pub started_at: Option<i64>,
    /// When it reached a terminal state, Unix seconds.
    pub ended_at: Option<i64>,
    /// Last metadata update, Unix seconds.
    pub updated_at: i64,
}

/// Input for creating a delegation row.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDelegation {
    /// openAE id of the delegation.
    pub id: String,
    /// The chat whose agent asked for it.
    pub parent_chat_id: String,
    /// Hidden conversation the child works in.
    pub child_chat_id: String,
    /// Short handle the parent uses.
    pub handle: String,
    /// Ordering among the parent's children.
    pub position: i64,
    /// Parent turn that asked, when known.
    pub parent_turn_id: Option<i64>,
    /// Short name shown in the UI.
    pub title: String,
    /// Current lifecycle state.
    pub state: DelegationState,
    /// Provider the child runs on.
    pub provider: String,
    /// Chosen model, when resolved.
    pub model: Option<ModelSpec>,
    /// Chosen reasoning effort, when set.
    pub effort: Option<String>,
    /// Abstract access level.
    pub access: Option<String>,
    /// Whether the child works in a worktree of its own.
    pub worktree: bool,
    /// Task given at spawn.
    pub task: String,
    /// Creation time, Unix seconds.
    pub created_at: i64,
}

/// A message that was typed in a conversation and not sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftRecord {
    /// openAE conversation id.
    pub conversation_id: String,
    /// What was typed.
    pub text: String,
    /// The attached files and folders: a JSON list of paths.
    pub files_json: String,
}

/// Input for creating a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct NewConversation {
    /// openAE conversation id.
    pub id: String,
    /// The project it belongs to.
    pub project_id: String,
    /// The checkout of the project its agent works in; `None` for the
    /// project's main folder.
    pub checkout_id: Option<i64>,
    /// Initial title.
    pub title: String,
    /// Active provider id.
    pub active_provider: String,
    /// Active native session id, when one already exists.
    pub active_native_session_id: Option<String>,
    /// Active agent mode.
    pub agent: Option<String>,
    /// Active permission mode, when the provider separates it from the agent.
    pub permission: Option<String>,
    /// Active model.
    pub model: Option<ModelSpec>,
    /// Whether it was started outside openAE.
    pub adopted: bool,
    /// Creation and initial activity time.
    pub created_at: i64,
}

/// One provider's participation in a conversation: the newest session the
/// conversation has there.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderParticipation {
    /// openAE conversation id.
    pub conversation_id: String,
    /// Provider id ("claude", "codex", "opencode").
    pub provider_id: String,
    /// That provider's own native session id.
    pub native_session_id: String,
    /// Last agent mode used on this provider.
    pub agent: Option<String>,
    /// Last permission mode used on this provider, when separate.
    pub permission: Option<String>,
    /// Last model used on this provider.
    pub model: Option<ModelSpec>,
    /// Last reasoning effort used on this provider.
    pub effort: Option<String>,
    /// First time this provider was used.
    pub first_used_at: i64,
    /// Last time this provider was used.
    pub last_used_at: i64,
    /// The conversation moved to another folder since, so it can't go on in
    /// this session.
    pub left_behind: bool,
}

/// One canonical message row.
#[derive(Clone, Debug, PartialEq)]
pub struct CanonicalMessage {
    /// Database row id.
    pub id: i64,
    /// openAE conversation id.
    pub conversation_id: String,
    /// Its place in the conversation. Later messages have larger ones, with
    /// numbers left out in between.
    pub seq: i64,
    /// Message kind.
    pub kind: MessageKind,
    /// User text, assistant text, or a tool summary.
    pub text: String,
    /// Tool name for [`MessageKind::Tool`].
    pub tool_name: Option<String>,
    /// Tool success for [`MessageKind::Tool`].
    pub tool_ok: Option<bool>,
    /// Provider tool reference, when known.
    pub tool_ref: Option<String>,
    /// Provider active for this message.
    pub provider_id: Option<String>,
    /// Stable identity of the provider transcript entry this row mirrors,
    /// when the message was imported from or linked to a provider transcript.
    pub provider_key: Option<String>,
    /// Execution that produced this message.
    pub execution_id: Option<i64>,
    /// Handoff that delivered context with this message, when any.
    pub handoff_id: Option<i64>,
    /// Creation time, Unix seconds.
    pub created_at: i64,
}

/// One row supplied to [`crate::SessionStore::replace_ordered_messages`].
#[derive(Clone, Debug, PartialEq)]
pub enum OrderedMessage {
    /// Keeps an existing row id at this position.
    Existing {
        /// The existing row id.
        id: i64,
        /// Final provider transcript key for the row, if any.
        provider_key: Option<String>,
        /// When set, refreshes the row's content from the provider.
        refresh: Option<NewMessage>,
    },
    /// Inserts a new canonical row at this position.
    New(NewMessage),
}

/// Input for appending a canonical message.
#[derive(Clone, Debug, PartialEq)]
pub struct NewMessage {
    /// The row's id, when it was picked beforehand with
    /// [`crate::SessionStore::new_id`].
    pub id: Option<i64>,
    /// Message kind.
    pub kind: MessageKind,
    /// Text or tool summary.
    pub text: String,
    /// Tool name.
    pub tool_name: Option<String>,
    /// Tool success.
    pub tool_ok: Option<bool>,
    /// Tool reference.
    pub tool_ref: Option<String>,
    /// Provider active at the time.
    pub provider_id: Option<String>,
    /// Stable provider transcript key linking this row to its source entry.
    pub provider_key: Option<String>,
    /// Execution id, when known.
    pub execution_id: Option<i64>,
    /// Handoff id that was delivered with this message, when any.
    pub handoff_id: Option<i64>,
    /// Creation time.
    pub created_at: i64,
}

impl NewMessage {
    /// A user message.
    pub fn user(text: impl Into<String>, provider_id: Option<String>, created_at: i64) -> Self {
        Self {
            id: None,
            kind: MessageKind::User,
            text: text.into(),
            tool_name: None,
            tool_ok: None,
            tool_ref: None,
            provider_id,
            provider_key: None,
            execution_id: None,
            handoff_id: None,
            created_at,
        }
    }

    /// An assistant-visible reply block.
    pub fn assistant(
        text: impl Into<String>,
        provider_id: Option<String>,
        created_at: i64,
    ) -> Self {
        Self {
            id: None,
            kind: MessageKind::Assistant,
            text: text.into(),
            tool_name: None,
            tool_ok: None,
            tool_ref: None,
            provider_id,
            provider_key: None,
            execution_id: None,
            handoff_id: None,
            created_at,
        }
    }

    /// A tool call and its outcome.
    pub fn tool(
        name: impl Into<String>,
        ok: Option<bool>,
        summary: impl Into<String>,
        tool_ref: Option<String>,
        provider_id: Option<String>,
        created_at: i64,
    ) -> Self {
        Self {
            id: None,
            kind: MessageKind::Tool,
            text: summary.into(),
            tool_name: Some(name.into()),
            tool_ok: ok,
            tool_ref,
            provider_id,
            provider_key: None,
            execution_id: None,
            handoff_id: None,
            created_at,
        }
    }

    /// Records the provider transcript key this row mirrors.
    pub fn with_provider_key(mut self, key: Option<String>) -> Self {
        self.provider_key = key;
        self
    }
}

/// One persisted execution row.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionRecord {
    /// Database id.
    pub id: i64,
    /// openAE conversation id.
    pub conversation_id: String,
    /// Provider executing the turn.
    pub provider_id: String,
    /// Provider native session id, when known.
    pub native_session_id: Option<String>,
    /// Current lifecycle state.
    pub state: ExecutionState,
    /// When the provider started running, Unix seconds.
    pub started_at: Option<i64>,
    /// When the execution reached a terminal state.
    pub finished_at: Option<i64>,
    /// Failure message, when failed.
    pub error: Option<String>,
    /// Creation time.
    pub created_at: i64,
}

impl ExecutionRecord {
    /// A turn that waits for its provider to start.
    pub fn queued(
        id: i64,
        conversation_id: &str,
        provider_id: &str,
        native_session_id: Option<&str>,
        now: i64,
    ) -> Self {
        Self {
            id,
            conversation_id: conversation_id.to_owned(),
            provider_id: provider_id.to_owned(),
            native_session_id: native_session_id.map(str::to_owned),
            state: ExecutionState::Queued,
            started_at: None,
            finished_at: None,
            error: None,
            created_at: now,
        }
    }

    /// The provider works on it. Returns whether that is news.
    pub fn run(&mut self, native_session_id: Option<&str>, now: i64) -> bool {
        if !self.go(ExecutionState::Running, now) {
            return false;
        }
        if let Some(native) = native_session_id {
            self.native_session_id = Some(native.to_owned());
        }
        true
    }

    /// It waits for a permission or an answer. Returns whether that is news.
    pub fn wait(&mut self, now: i64) -> bool {
        self.go(ExecutionState::WaitingForInput, now)
    }

    fn go(&mut self, state: ExecutionState, now: i64) -> bool {
        if !self.state.is_active() || self.state == state {
            return false;
        }
        self.state = state;
        self.started_at.get_or_insert(now);
        true
    }

    /// It ended. One that had ended before stays as it was.
    pub fn finish(&mut self, state: ExecutionState, error: Option<&str>, now: i64) -> bool {
        if !self.state.is_active() {
            return false;
        }
        self.state = state;
        self.finished_at = Some(now);
        if let Some(error) = error {
            self.error = Some(error.to_owned());
        }
        true
    }
}

/// Input for creating one handoff row.
#[derive(Clone, Debug, PartialEq)]
pub struct NewHandoff {
    /// The row's id, when it was picked beforehand with
    /// [`crate::SessionStore::new_id`].
    pub id: Option<i64>,
    /// openAE conversation id.
    pub conversation_id: String,
    /// Provider left behind.
    pub from_provider: String,
    /// Destination provider.
    pub to_provider: String,
    /// Initial state.
    pub state: HandoffState,
    /// The first message the destination hasn't seen; 0 for all of them.
    pub context_from_seq: i64,
    /// The last message there was.
    pub context_to_seq: i64,
    /// Destination summary character budget.
    pub destination_limit: i64,
    /// Error for an immediately failed handoff.
    pub error: Option<String>,
    /// Creation time.
    pub created_at: i64,
    /// Completion/failure time, when already terminal.
    pub completed_at: Option<i64>,
}

/// One handoff row.
#[derive(Clone, Debug, PartialEq)]
pub struct HandoffRecord {
    /// Database id.
    pub id: i64,
    /// openAE conversation id.
    pub conversation_id: String,
    /// Provider left behind.
    pub from_provider: String,
    /// Destination provider.
    pub to_provider: String,
    /// Lifecycle state.
    pub state: HandoffState,
    /// Prepared summary, empty until compaction finishes.
    pub summary: String,
    /// The first message the destination hadn't seen; 0 for all of them.
    pub context_from_seq: i64,
    /// The last message there was then; 0 for none.
    pub context_to_seq: i64,
    /// Summary character budget for the destination.
    pub destination_limit: i64,
    /// Failure message, when failed.
    pub error: Option<String>,
    /// When the prepared summary was first delivered with a user message.
    pub delivered_at: Option<i64>,
    /// Creation time.
    pub created_at: i64,
    /// Completion/failure/cancel time.
    pub completed_at: Option<i64>,
}

impl From<&NewHandoff> for HandoffRecord {
    /// The handoff as it can be shown before it is stored. It has no id when
    /// none was picked.
    fn from(handoff: &NewHandoff) -> Self {
        let handoff = handoff.clone();
        Self {
            id: handoff.id.unwrap_or_default(),
            conversation_id: handoff.conversation_id,
            from_provider: handoff.from_provider,
            to_provider: handoff.to_provider,
            state: handoff.state,
            summary: String::new(),
            context_from_seq: handoff.context_from_seq,
            context_to_seq: handoff.context_to_seq,
            destination_limit: handoff.destination_limit,
            error: handoff.error,
            delivered_at: None,
            created_at: handoff.created_at,
            completed_at: handoff.completed_at,
        }
    }
}

/// Input that atomically finalizes a preparing handoff and switches the
/// conversation's active provider.
#[derive(Clone, Debug, PartialEq)]
pub struct HandoffFinalize {
    /// Handoff row to finish.
    pub handoff_id: i64,
    /// openAE conversation id.
    pub conversation_id: String,
    /// Destination provider id.
    pub to_provider: String,
    /// Prepared compaction summary for the destination.
    pub summary: String,
    /// Destination native session id.
    pub native_session_id: String,
    /// Destination model to restore, when the provider was used before.
    pub model: Option<ModelSpec>,
    /// Destination agent mode, when known.
    pub agent: Option<String>,
    /// Destination permission mode, when the provider separates it.
    pub permission: Option<String>,
    /// Destination reasoning effort; `None` for the model's default.
    pub effort: Option<String>,
    /// The checkout the chat goes on in, when that changes too.
    pub checkout_id: Option<i64>,
    /// Current time.
    pub now: i64,
}

/// A discovered provider session ready to be stored.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredSessionInput {
    /// Provider that owns the native session.
    pub provider_id: String,
    /// Provider native session id.
    pub native_session_id: String,
    /// Provider title.
    pub title: String,
    /// Agent mode, when the provider reports one.
    pub agent: Option<String>,
    /// Model, when the provider reports one.
    pub model: Option<ModelSpec>,
    /// Cost in USD, when reported.
    pub cost_usd: Option<f64>,
    /// Prompt tokens.
    pub tokens_input: u64,
    /// Reply tokens.
    pub tokens_output: u64,
    /// Cache-read tokens.
    pub tokens_cache_read: u64,
    /// Cache-write tokens.
    pub tokens_cache_write: u64,
    /// Reasoning tokens.
    pub tokens_reasoning: u64,
    /// Provider last-updated timestamp, Unix seconds.
    pub updated_unix: Option<f64>,
}

/// One stored external (unlinked) provider session.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredSessionRecord {
    /// The checkout in whose folder it was found.
    pub checkout_id: i64,
    /// Provider that owns the session.
    pub provider_id: String,
    /// Provider native session id.
    pub native_session_id: String,
    /// Provider title.
    pub title: String,
    /// Agent mode.
    pub agent: Option<String>,
    /// Model.
    pub model: Option<ModelSpec>,
    /// Cost in USD.
    pub cost_usd: Option<f64>,
    /// Prompt tokens.
    pub tokens_input: u64,
    /// Reply tokens.
    pub tokens_output: u64,
    /// Cache-read tokens.
    pub tokens_cache_read: u64,
    /// Cache-write tokens.
    pub tokens_cache_write: u64,
    /// Reasoning tokens.
    pub tokens_reasoning: u64,
    /// Provider last-updated timestamp.
    pub updated_unix: Option<f64>,
    /// When openAE first found it as it is.
    pub discovered_at: i64,
}

/// One persisted long-running activity (subagent, background task, dev
/// server or other process) as the app layer snapshots it.
///
/// This crate stays provider-independent: every field is a plain value
/// or an opaque JSON string the app layer serialized (`tools_json`,
/// `progress_json`), and kind/status use the stable persisted strings
/// the app layer defines.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityRecord {
    /// Stable activity id, unique within its conversation.
    pub id: String,
    /// Provider id that reported it ("claude", "codex", "opencode").
    pub provider_id: String,
    /// Stable kind string ("subagent", "background_task", "dev_server",
    /// "process").
    pub kind: String,
    /// "reported" or "inferred".
    pub confidence: String,
    /// Reconciliation scope, when the provider has one.
    pub scope: Option<String>,
    /// Provider-native id of the work, when known.
    pub native_id: Option<String>,
    /// Id of the spawning work/tool, when known.
    pub parent_id: Option<String>,
    /// Display title.
    pub title: String,
    /// Short task description.
    pub description: Option<String>,
    /// Original task prompt.
    pub prompt: Option<String>,
    /// Subagent type/agent name.
    pub agent_type: Option<String>,
    /// Model name, when known.
    pub model: Option<String>,
    /// Whether the model was reported for this activity itself.
    pub model_reported: bool,
    /// Stable status string.
    pub status: String,
    /// Start time, Unix milliseconds.
    pub started_at_ms: Option<i64>,
    /// End time, Unix milliseconds.
    pub completed_at_ms: Option<i64>,
    /// Serialized progress, when reported.
    pub progress_json: Option<String>,
    /// Bounded output tail (never reasoning).
    pub output: String,
    /// Serialized tool calls.
    pub tools_json: String,
    /// Provider error text.
    pub error: Option<String>,
    /// Exit code, when reported.
    pub exit_code: Option<i64>,
    /// Announced local URL.
    pub url: Option<String>,
    /// Announced port.
    pub port: Option<i64>,
    /// Process id, when reported.
    pub pid: Option<i64>,
    /// Working directory.
    pub cwd: Option<String>,
    /// Command line.
    pub command: Option<String>,
    /// Newline-joined resources.
    pub resources: String,
    /// Whether the provider supports stopping this activity.
    pub can_stop: bool,
    /// Provider stop handle, when applicable.
    pub stop_handle: Option<String>,
    /// When this snapshot was written, Unix seconds.
    pub updated_at: i64,
}
