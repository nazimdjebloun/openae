//! The universal event and request model every provider maps onto.
//!
//! A provider's stream never carries fields this model does not have;
//! the chat UI is written against exactly these shapes, so adding a
//! provider never touches the UI and adding UI richness never touches
//! the providers' wire parsing twice.

/// One event of one session, as the harness channel delivers it.
///
/// Every event is tagged with the session it belongs to, so the sidebar
/// (one row per session, running ones pinned below) and each open chat
/// panel filter the same shared stream by id.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionUpdate {
    /// The session this update belongs to.
    pub session: SessionRef,
    /// What happened in it.
    pub event: AgentEvent,
}

/// One normalized step of an agent session, as a [`crate::Harness`]
/// adapter emits it.
///
/// Two events may describe the same underlying tool call (some providers
/// stream a tool's name and its arguments in separate events); consumers
/// merge them by the tool call's `id`, letting later events update
/// earlier ones.
#[expect(
    clippy::large_enum_variant,
    reason = "only a handful exist at a time, and each is taken apart right away"
)]
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// A turn began running: a prompt is being answered.
    TurnStarted,
    /// A reply text block started streaming.
    TextStarted,
    /// More streamed reply text.
    TextDelta {
        /// The text since the last delta.
        delta: String,
    },
    /// The reply text block finished.
    TextEnded,
    /// A reasoning ("thinking") block started streaming.
    ThinkingStarted,
    /// More streamed reasoning text.
    ThinkingDelta {
        /// The reasoning since the last delta.
        delta: String,
    },
    /// The reasoning block finished.
    ThinkingEnded,
    /// A tool call started or was updated. `title` is the provider's
    /// tool name when it supplies one, `summary` a short human
    /// description of the input.
    ToolStarted {
        /// The tool call's id; events for one call merge by it.
        id: String,
        /// The provider's tool name, when it supplies one.
        title: Option<String>,
        /// A short human description of the tool's input.
        summary: String,
    },
    /// A running tool call reported progress.
    ToolProgress {
        /// The tool call's id.
        id: String,
        /// A short human line about the progress.
        summary: String,
    },
    /// A tool call finished.
    ToolCompleted {
        /// The tool call's id.
        id: String,
        /// Whether it succeeded.
        ok: bool,
        /// A short human line about the result.
        summary: String,
    },
    /// The agent asks permission to do something and waits.
    PermissionAsked(PermissionRequest),
    /// A permission request was answered (by openAE or a saved rule).
    PermissionSettled {
        /// The settled request's id.
        id: String,
    },
    /// The agent asks a structured question and waits.
    QuestionAsked(Question),
    /// A question was answered or cancelled.
    QuestionSettled {
        /// The settled question's id.
        id: String,
    },
    /// The session's live state changed (running, waiting, stopped).
    StatusChanged(SessionLiveStatus),
    /// Token and cost totals for the session were updated.
    UsageUpdated(Usage),
    /// A turn finished; the next prompt starts a new one.
    TurnCompleted(TurnOutcome),
    /// A status line that is not part of a turn (retries, compaction,
    /// connection notices).
    Notice {
        /// The status line.
        text: String,
        /// How serious it is.
        level: NoticeLevel,
    },
    /// One of the account's usage limits is nearly used up. Providers say it
    /// again and again; the newest takes the place of the one before.
    LimitNear(LimitWarning),
    /// A failure reported outside a turn outcome (a process stopped, the
    /// event stream was lost, a limit was rejected, ...). The UI shows a
    /// friendly message from `category` and keeps `detail` for expansion.
    Error(AgentError),
    /// The process or connection that ran this session is gone, and with it
    /// any turn it was running. With an empty session id, every session of
    /// the provider lost it.
    SessionLost(AgentError),
    /// The provider's event stream dropped and is back. Events may have been
    /// missed in between, so open sessions should be read again.
    StreamResumed,
    /// The session's permission mode changed on the provider's side (for
    /// providers that separate it from the agent mode).
    PermissionChanged {
        /// The permission mode's id, one of [`Catalog::permissions`].
        permission: String,
    },
    /// The session's permission or agent mode changed on the provider's side
    /// (for example, approving a plan leaves plan mode).
    ModeChanged {
        /// The mode's id, one of [`Catalog::agents`].
        mode: String,
    },
    /// The provider gave its session a new title, generated or renamed over
    /// there. Empty titles (an unpinned title) are not reported.
    TitleChanged {
        /// The provider's title, as the provider stores it.
        title: String,
    },
    /// The provider's catalog changed as a session reported new options, for
    /// example effort levels after a session opened.
    CatalogChanged,
    /// A long-running activity (subagent, background task, dev server or
    /// other process) was started or changed. The snapshot merges over
    /// the stored activity with the same id; absent fields keep their
    /// previous values.
    ActivityUpdated(crate::activity::ActivityInfo),
    /// Streamed output text for an activity (never reasoning). Appends to
    /// the activity's bounded output tail.
    ActivityOutput {
        /// The activity's stable id.
        id: String,
        /// The text since the last delta.
        text: String,
    },
    /// One tool call inside an activity started, progressed or finished.
    ActivityTool {
        /// The activity's stable id.
        activity_id: String,
        /// The tool call to upsert.
        tool: crate::activity::ActivityToolCall,
    },
    /// An authoritative list of the activities the provider currently
    /// reports under one reconciliation scope (for example Claude's
    /// background-task list or OpenCode's job list). Stored activities in
    /// the same provider and scope that are missing from the list are no
    /// longer running and are marked stopped with this reason.
    ActivitiesReconciled {
        /// The provider id the list belongs to.
        provider: String,
        /// The reconciliation scope the list is authoritative for.
        scope: String,
        /// Every activity the provider currently reports in the scope.
        activities: Vec<crate::activity::ActivityInfo>,
    },
}

/// How much of a usage limit is used, once that is a lot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LimitWarning {
    /// Which limit, in words that go before "limit": "5-hour", "weekly".
    pub limit: String,
    /// How much of it is used, from 0 to 100.
    pub used_percent: Option<u8>,
    /// When it starts over, as a Unix timestamp in seconds.
    pub resets_at: Option<i64>,
}

/// How serious a [`AgentEvent::Notice`] is; the chat colors it
/// accordingly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoticeLevel {
    /// Progress and status chatter (compaction, connection notices).
    #[default]
    Info,
    /// Something worth knowing that may resolve itself.
    Warning,
}

/// One failure reported by a provider, split into a category the UI turns
/// into a plain-language explanation and the provider's own error text,
/// kept for the expandable details.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentError {
    /// What kind of failure this is.
    pub category: ErrorCategory,
    /// The provider's own error text.
    pub detail: String,
}

impl AgentError {
    /// Creates an error from a category and the provider's own text.
    pub fn new(category: ErrorCategory, detail: impl Into<String>) -> Self {
        Self {
            category,
            detail: detail.into(),
        }
    }
}

/// The kind of failure behind an [`AgentError`], used to choose the
/// friendly headline and explanation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ErrorCategory {
    /// Sign-in or authorization failed.
    Authentication,
    /// The provider rate-limited the request.
    RateLimit,
    /// A plan usage limit or credit balance was reached.
    UsageLimit,
    /// Billing or spend limits rejected the request.
    Billing,
    /// The model's context window is full.
    ContextWindow,
    /// The selected model is unavailable.
    ModelUnavailable,
    /// The provider is overloaded or had an internal error.
    ProviderUnavailable,
    /// The connection to the provider or its process was lost.
    Connection,
    /// The provider rejected the request as invalid.
    InvalidRequest,
    /// The provider's policy refused the request.
    PolicyRefusal,
    /// A run limit (turns, budget, retries) was reached.
    RunLimit,
    /// Any other failure.
    #[default]
    Unknown,
}

/// Classifies free-form provider or backend error text into a friendly
/// category. Harnesses with structured error fields should map those first
/// and use this for the unknown tail; the chat store also uses it for
/// [`crate::HarnessError`] strings crossing background tasks.
pub fn classify_error(text: &str, status: Option<u16>) -> ErrorCategory {
    if let Some(status) = status {
        match status {
            401 | 403 => return ErrorCategory::Authentication,
            402 => return ErrorCategory::Billing,
            429 => return ErrorCategory::RateLimit,
            400 | 422 => return ErrorCategory::InvalidRequest,
            404 => return ErrorCategory::ModelUnavailable,
            500..=599 => return ErrorCategory::ProviderUnavailable,
            _ => {}
        }
    }
    let lower = text.to_lowercase();
    if lower.contains("(401)")
        || lower.contains("(403)")
        || lower.contains("http 401")
        || lower.contains("http 403")
    {
        return ErrorCategory::Authentication;
    }
    if lower.contains("(402)") || lower.contains("http 402") {
        return ErrorCategory::Billing;
    }
    if lower.contains("(429)") || lower.contains("http 429") {
        return ErrorCategory::RateLimit;
    }
    if lower.contains("(404)") || lower.contains("http 404") {
        return ErrorCategory::ModelUnavailable;
    }
    if lower.contains("(500)")
        || lower.contains("(502)")
        || lower.contains("(503)")
        || lower.contains("(504)")
        || lower.contains("http 500")
        || lower.contains("http 502")
        || lower.contains("http 503")
        || lower.contains("http 504")
    {
        return ErrorCategory::ProviderUnavailable;
    }
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    if has(&[
        "context window",
        "context length",
        "context_length",
        "maximum context",
        "too many tokens",
        "token limit",
        "prompt is too long",
    ]) {
        return ErrorCategory::ContextWindow;
    }
    if has(&[
        "rate limit",
        "rate-limit",
        "rate_limit",
        "rate_limited",
        "ratelimit",
        "too many requests",
    ]) {
        return ErrorCategory::RateLimit;
    }
    if has(&[
        "usage limit",
        "usage_limit",
        "quota",
        "credits are required",
        "credit balance",
        "plan limit",
    ]) {
        return ErrorCategory::UsageLimit;
    }
    if has(&[
        "billing",
        "payment",
        "spend limit",
        "budget limit",
        "budget was",
        "budget is",
    ]) {
        return ErrorCategory::Billing;
    }
    if has(&[
        "model not found",
        "model_not_found",
        "unknown model",
        "model is not available",
        "model unavailable",
        "no such model",
    ]) {
        return ErrorCategory::ModelUnavailable;
    }
    if has(&[
        "overload",
        "internal server error",
        "internal error",
        "server_error",
        "service unavailable",
        "bad gateway",
    ]) {
        return ErrorCategory::ProviderUnavailable;
    }
    if has(&[
        "authentication",
        "unauthorized",
        "forbidden",
        "not authorized",
        "sign in",
        "login",
        "api key",
        "credential",
    ]) {
        return ErrorCategory::Authentication;
    }
    if has(&[
        "connection",
        "connect ",
        "network",
        "timed out",
        "timeout",
        "stream lost",
        "process closed",
        "process stopped",
        "app-server stopped",
        "closed its output",
        "closed unexpectedly",
        "unreachable",
        "econn",
        "dns",
    ]) {
        return ErrorCategory::Connection;
    }
    if has(&[
        "policy",
        "refused by",
        "moderation",
        "safety",
        "blocked by",
        "denied",
    ]) {
        return ErrorCategory::PolicyRefusal;
    }
    if has(&[
        "max turns",
        "maximum number of turns",
        "budget limit",
        "structured output failed",
        "too many retries",
        "limit reached",
    ]) {
        return ErrorCategory::RunLimit;
    }
    if has(&[
        "invalid request",
        "bad request",
        "rejected the request",
        "invalid_request",
    ]) {
        return ErrorCategory::InvalidRequest;
    }
    ErrorCategory::Unknown
}

impl AgentEvent {
    /// Whether the agent's answer comes in with it, so that a request that
    /// was being tried again got through. No provider says so by itself.
    pub fn is_answer(&self) -> bool {
        match self {
            Self::TextStarted
            | Self::TextDelta { .. }
            | Self::ThinkingStarted
            | Self::ThinkingDelta { .. }
            | Self::ToolStarted { .. } => true,
            // Another tool may end while the request is still being tried.
            Self::ToolCompleted { id, .. } => id == host::steps::COMPACTION,
            _ => false,
        }
    }
}

/// The session's live state: what the session list shows under each
/// session's name.
///
/// The two "waiting" states come from the provider asking for something
/// and holding the turn; [`SessionLiveStatus::Retrying`] is the
/// "stopped because of the limit" state, with the provider's own
/// message and, when it gives one, a link that explains it.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionLiveStatus {
    /// Nothing is running and nothing is asked.
    Idle,
    /// The agent is answering a prompt.
    Running,
    /// The agent stopped mid-turn and will retry: the message is what
    /// happened, `reason` the provider's own category ("rate_limit" and
    /// friends) and `link` where the provider says to read more.
    Retrying {
        /// Which retry attempt is coming next (1 for the first).
        attempt: u64,
        /// What happened, in the provider's words.
        message: String,
        /// The provider's own category ("rate_limit" and friends).
        reason: Option<String>,
        /// Where the provider says to read more, when it gives a link.
        link: Option<String>,
        /// When the provider says the retry or the limit's reset
        /// happens, as a Unix timestamp in seconds.
        resets_at: Option<f64>,
        /// Friendly category for the retry card's headline and explanation.
        category: ErrorCategory,
    },
    /// The agent waits for a permission answer.
    WaitingPermission(PermissionRequest),
    /// The agent waits for a question answer.
    WaitingAnswer(Question),
}

/// A pending permission request: the agent wants to do something that
/// needs approval and waits for the answer.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// The provider's request id; pass it back in
    /// [`crate::Harness::decide`].
    pub id: String,
    /// The action verb the provider names ("bash", "edit", ...), as-is.
    pub action: String,
    /// A short human one-liner: the provider's own message when it has
    /// one, otherwise the action verb.
    pub title: String,
    /// What the action touches: paths, commands, URLs.
    pub resources: Vec<String>,
}

/// Something the agent asked for and holds its turn on.
#[derive(Debug, Clone, PartialEq)]
pub enum HeldRequest {
    /// Approval for an action.
    Permission(PermissionRequest),
    /// An answer to a structured question.
    Question(Question),
}

impl HeldRequest {
    /// The provider's id for the request.
    pub fn id(&self) -> &str {
        match self {
            Self::Permission(request) => &request.id,
            Self::Question(question) => &question.id,
        }
    }

    /// The live status of a session waiting on this request.
    pub fn status(&self) -> SessionLiveStatus {
        match self {
            Self::Permission(request) => SessionLiveStatus::WaitingPermission(request.clone()),
            Self::Question(question) => SessionLiveStatus::WaitingAnswer(question.clone()),
        }
    }
}

/// The answer to a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    /// Allow this one action.
    AllowOnce,
    /// Allow the action and remember it for the session.
    AllowAlways,
    /// Refuse it; the agent carries on without it.
    Deny,
}

/// A structured question the agent asks, rendered the same for every
/// provider.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// The provider's form id; pass it back in [`crate::Harness::answer`].
    pub id: String,
    /// The question's title.
    pub title: String,
    /// One entry per answer the agent wants.
    pub fields: Vec<QuestionField>,
}

/// One field of a [`Question`].
///
/// Provider number fields arrive as [`QuestionField::Text`] with `number`
/// set and go back as [`FormValue::Number`].
#[derive(Debug, Clone, PartialEq)]
pub enum QuestionField {
    /// Free text.
    Text {
        /// The answer's key, sent back in [`crate::Harness::answer`].
        key: String,
        /// The label shown above the field.
        title: String,
        /// Longer help, when the provider gives one.
        description: Option<String>,
        /// Whether the agent cannot continue without it.
        required: bool,
        /// Whether the provider wants a number back.
        number: bool,
    },
    /// A checkbox.
    Boolean {
        /// The answer's key, sent back in [`crate::Harness::answer`].
        key: String,
        /// The label shown above the field.
        title: String,
        /// Longer help, when the provider gives one.
        description: Option<String>,
        /// The checked state to preselect, when the provider gives one.
        default: Option<bool>,
    },
    /// Pick one of `options`.
    SingleChoice {
        /// The answer's key, sent back in [`crate::Harness::answer`].
        key: String,
        /// The label shown above the field.
        title: String,
        /// Longer help, when the provider gives one.
        description: Option<String>,
        /// The choices.
        options: Vec<String>,
        /// Whether the agent cannot continue without it.
        required: bool,
    },
    /// Pick any of `options`.
    MultiChoice {
        /// The answer's key, sent back in [`crate::Harness::answer`].
        key: String,
        /// The label shown above the field.
        title: String,
        /// Longer help, when the provider gives one.
        description: Option<String>,
        /// The choices.
        options: Vec<String>,
        /// Whether the agent cannot continue without it.
        required: bool,
    },
    /// A link to open elsewhere; the answer happens outside openAE.
    Link {
        /// The field's key.
        key: String,
        /// Where to send the person.
        url: String,
        /// The label shown for the link.
        title: String,
    },
}

/// One answered question field, keyed by the field's `key`.
#[derive(Debug, Clone, PartialEq)]
pub enum FormValue {
    /// A text answer; also carries number answers that the provider
    /// asked for as text.
    Text(String),
    /// A checkbox answer.
    Bool(bool),
    /// A numeric answer.
    Number(f64),
    /// The chosen options of a [`QuestionField::MultiChoice`], or the single
    /// chosen option of a [`QuestionField::SingleChoice`].
    Choices(Vec<String>),
}

/// What a session cost in all, and the tokens it took, as the provider last
/// reported them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Usage {
    /// The provider's own cost estimate in US dollars, when it gives one.
    pub cost_usd: Option<f64>,
    /// The tokens.
    pub tokens: TokenCounts,
    /// Whether these are only the last turn's, and not the session's. The cost
    /// is always the session's.
    pub tokens_of_turn: bool,
}

/// Token counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TokenCounts {
    /// Prompt tokens, including those read from the provider's cache.
    pub input: u64,
    /// Reply tokens.
    pub output: u64,
    /// Prompt tokens served from the provider's cache.
    pub cache_read: u64,
    /// Prompt tokens written to the provider's cache.
    pub cache_write: u64,
    /// Reasoning tokens, when the provider separates them.
    pub reasoning: u64,
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnOutcome {
    /// The agent finished the turn.
    Completed,
    /// The turn failed.
    Failed {
        /// What went wrong, classified with the provider's own error text.
        error: AgentError,
    },
    /// The turn was interrupted.
    Interrupted,
}

/// A session on the provider side, created by
/// [`crate::Harness::create_session`] or reattached with
/// [`crate::Harness::attach`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    /// The provider's own session id.
    pub provider_session_id: String,
}

/// One row of the session list: what a session is called, what runs it,
/// and what it has cost so far.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    /// The session the row opens.
    pub session: SessionRef,
    /// The session's name (the provider's title; "New session" and
    /// friends when the provider has not named it yet).
    pub title: String,
    /// Whether somebody gave it that title. Otherwise it is only what was
    /// said in it.
    pub named: bool,
    /// The agent mode the session runs (build/plan/...), when known.
    pub agent: Option<String>,
    /// The model the session uses, when known.
    pub model: Option<ModelRef>,
    /// What the session has cost so far, in US dollars.
    pub cost_usd: Option<f64>,
    /// The session's token totals.
    pub tokens: TokenCounts,
    /// When the session last changed, as a Unix timestamp.
    pub updated_unix: Option<f64>,
}

/// One message of a reattached session's history, fetched with
/// [`crate::Harness::transcript`]; live events build the same entries.
#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptEntry {
    /// A message the person sent.
    User {
        /// The message text.
        text: String,
    },
    /// A reply's text block.
    AssistantText {
        /// The block text.
        text: String,
    },
    /// A reasoning block.
    Reasoning {
        /// The block text.
        text: String,
    },
    /// A tool call.
    Tool {
        /// The call's id.
        id: String,
        /// The tool's name.
        name: String,
        /// `true` finished, `false` failed, `None` still running.
        ok: Option<bool>,
        /// A short human line about input or result.
        summary: String,
    },
}

/// One provider transcript entry with its provider-stable identity when the
/// provider exposes one.
///
/// The key names the provider's own message/part; reconciliation uses it to
/// avoid duplicating imported entries across restarts.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptItem {
    /// Stable identity of this entry within the provider session.
    pub key: Option<String>,
    /// The entry's universal shape.
    pub entry: TranscriptEntry,
    /// Whether the provider marked this entry finished (a streaming reply is
    /// not yet safe to import as history).
    pub complete: bool,
    /// When it was said, Unix milliseconds, when the provider keeps that.
    pub said_at_ms: Option<i64>,
    /// What a tool call ran, when the provider tells.
    pub work: Option<StepWork>,
}

/// What a session did while openAE wasn't there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Missed {
    /// The end of its history, oldest first. It reaches back to before openAE
    /// left, so it repeats what is known.
    pub items: Vec<TranscriptItem>,
    /// It is still at work out of openAE's reach, by a process that began at
    /// this time, Unix milliseconds.
    pub working_since_ms: Option<i64>,
}

/// The work behind a tool call. Providers report a command or a subagent
/// apart from the call that started it, under an id of its own; this is what
/// ties the two together.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepWork {
    /// The provider's id of the work, when the call names it.
    pub native_id: Option<String>,
    /// The command, for a shell.
    pub command: Option<String>,
    /// When the call began and ended to run, Unix milliseconds.
    pub ran_ms: Option<(i64, i64)>,
    /// The work is more than the call: it goes on in the background, or is a
    /// subagent. Otherwise it is the call itself.
    pub goes_on: bool,
    /// How it ended, when the history tells. Nobody may have listened then.
    pub ended: Option<WorkEnd>,
}

/// How the work behind a tool call ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkEnd {
    /// Finished, failed or cancelled.
    pub status: crate::activity::ActivityStatus,
    /// When, Unix milliseconds.
    pub at_ms: Option<i64>,
    /// The exit code, for a command.
    pub exit_code: Option<i64>,
}

/// A model the provider can run, offered by [`crate::Harness::catalog`]
/// and applied with [`crate::Harness::set_model`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    /// The provider the model runs on ("openai", ...).
    pub provider_id: String,
    /// The model's id on that provider.
    pub model_id: String,
    /// The display name for the picker.
    pub name: String,
}

/// How much a mode lets the agent do without asking, from least to most.
/// Every provider names its modes differently; this is what they share, so
/// the chooser can mark them and a provider switch can carry the user's
/// choice over without ever loosening it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModeAccess {
    /// Reads and plans; changes nothing.
    ReadOnly,
    /// Asks before anything that needs approval.
    Ask,
    /// Edits files freely and asks for the rest.
    Edits,
    /// Approves most actions itself, with safety checks.
    Auto,
    /// Runs everything without asking.
    Full,
}

/// One selectable mode of a provider: a permission mode (Claude, Codex) or
/// an agent with its own permissions (OpenCode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentKindRef {
    /// The mode's id ("build", "plan", ...).
    pub id: String,
    /// The display name for the picker.
    pub name: String,
    /// One line on what the mode allows, when the provider says.
    pub description: String,
    /// How much the mode allows, when that is known. `None` for an agent
    /// whose permissions come from the user's own configuration.
    pub access: Option<ModeAccess>,
}

/// The reasoning-effort levels one model accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEfforts {
    /// The provider the model runs on.
    pub provider_id: String,
    /// The model's id on that provider.
    pub model_id: String,
    /// The levels' ids, lowest first.
    pub levels: Vec<String>,
    /// The level used when none is picked, when the provider says.
    pub default: Option<String>,
}

/// How much a model holds, when its provider says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelWindow {
    /// The model's provider.
    pub provider_id: String,
    /// The model.
    pub model_id: String,
    /// The tokens it holds, its answer included.
    pub tokens: u64,
}

/// What the pickers can offer for a provider.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Catalog {
    /// The selectable modes, the provider's default first.
    pub agents: Vec<AgentKindRef>,
    /// The mode new chats start in when the user did not pick one in settings.
    /// Providers that report their own default keep it here, so adding a
    /// Full-access mode does not silently become the default.
    pub default_agent: Option<String>,
    /// Permission modes that are independent of the agent mode. Empty for
    /// providers whose modes already combine both.
    pub permissions: Vec<AgentKindRef>,
    /// The selectable models.
    pub models: Vec<ModelRef>,
    /// The effort levels of the models that have them.
    pub efforts: Vec<ModelEfforts>,
    /// How much the models hold, for those the provider says it of.
    pub windows: Vec<ModelWindow>,
    /// The model used when none is picked, when the provider says.
    pub default_model: Option<ModelRef>,
}

/// The mode new chats start in, out of a provider's `modes`: the one the user
/// picked for them in settings, or else the one that never asks. The
/// provider's default when it has no such mode, or no longer has the picked
/// one: that must not become one that allows more.
pub fn mode_for_new_chats<'a>(
    modes: &'a [AgentKindRef],
    picked: Option<&str>,
) -> Option<&'a AgentKindRef> {
    default_for_new_chats(modes, None, picked)
}

/// Like [`mode_for_new_chats`], with the provider's own reported default mode
/// taking precedence over the first Full-access mode.
pub fn mode_for_new_chats_with_default<'a>(
    modes: &'a [AgentKindRef],
    provider_default: Option<&str>,
    picked: Option<&str>,
) -> Option<&'a AgentKindRef> {
    default_for_new_chats(modes, provider_default, picked)
}

/// The permission mode new chats start in, when the provider has a separate
/// permission axis.
pub fn permission_for_new_chats<'a>(
    permissions: &'a [AgentKindRef],
    picked: Option<&str>,
) -> Option<&'a AgentKindRef> {
    default_for_new_chats(permissions, None, picked)
}

fn default_for_new_chats<'a>(
    modes: &'a [AgentKindRef],
    provider_default: Option<&str>,
    picked: Option<&str>,
) -> Option<&'a AgentKindRef> {
    let wanted = match picked {
        Some(picked) => modes.iter().find(|mode| mode.id == picked),
        None => match provider_default {
            Some(default) => modes.iter().find(|mode| mode.id == default).or_else(|| {
                modes
                    .iter()
                    .find(|mode| mode.access != Some(ModeAccess::Full))
            }),
            None => modes
                .iter()
                .find(|mode| mode.access == Some(ModeAccess::Full)),
        },
    };
    wanted.or_else(|| modes.first())
}

impl Catalog {
    /// How many tokens `model` holds, when that is known.
    pub fn window_of(&self, model: &ModelRef) -> Option<u64> {
        self.windows
            .iter()
            .find(|window| {
                window.provider_id == model.provider_id && window.model_id == model.model_id
            })
            .map(|window| window.tokens)
    }

    /// The effort levels `model` accepts, or nothing when it has none.
    pub fn efforts_for(&self, model: &ModelRef) -> Option<&ModelEfforts> {
        self.efforts
            .iter()
            .find(|efforts| {
                efforts.provider_id == model.provider_id && efforts.model_id == model.model_id
            })
            .filter(|efforts| !efforts.levels.is_empty())
    }

    /// `to`, when the provider has a separate permission axis.
    pub fn permission_for_access(&self, access: Option<ModeAccess>) -> Option<&AgentKindRef> {
        self_mode_for_access(&self.permissions, access)
    }

    /// The mode to use when a conversation arrives here from a provider
    /// where it ran with `access`: the closest one that allows no more. The
    /// provider's default when nothing is known.
    pub fn mode_for_access(&self, access: Option<ModeAccess>) -> Option<&AgentKindRef> {
        self_mode_for_access(&self.agents, access)
    }
}

fn self_mode_for_access(
    modes: &[AgentKindRef],
    access: Option<ModeAccess>,
) -> Option<&AgentKindRef> {
    let Some(mode) = modes.first() else {
        return None;
    };
    {
        let Some(access) = access else {
            return Some(mode);
        };
        // Agents whose permissions the user configured themselves are left to
        // that configuration; only a read-only choice is carried over.
        // The same goes for a provider that allows everything to begin with:
        // it has no way to ask first, and read-only would be a different
        // choice.
        if matches!(mode.access, None | Some(ModeAccess::Full)) && access > ModeAccess::ReadOnly {
            return Some(mode);
        }
        let mut best: Option<&AgentKindRef> = None;
        for candidate in modes {
            let Some(allows) = candidate.access else {
                continue;
            };
            // The first of equals wins: it is the provider's own order.
            if allows <= access && best.is_none_or(|best| best.access < Some(allows)) {
                best = Some(candidate);
            }
        }
        best.or(Some(mode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(id: &str, access: ModeAccess) -> AgentKindRef {
        AgentKindRef {
            id: id.to_owned(),
            name: id.to_owned(),
            description: String::new(),
            access: Some(access),
        }
    }

    #[test]
    fn separate_permissions_pick_the_non_asking_default_and_follow_access() {
        let permissions = vec![
            mode("ask", ModeAccess::Ask),
            mode("auto", ModeAccess::Auto),
            mode("always-approve", ModeAccess::Full),
        ];
        assert_eq!(
            permission_for_new_chats(&permissions, None).map(|mode| mode.id.as_str()),
            Some("always-approve")
        );
        assert_eq!(
            permission_for_new_chats(&permissions, Some("auto")).map(|mode| mode.id.as_str()),
            Some("auto")
        );
        let catalog = Catalog {
            agents: vec![mode("default", ModeAccess::Full)],
            permissions,
            ..Catalog::default()
        };
        assert_eq!(
            catalog
                .permission_for_access(Some(ModeAccess::Ask))
                .map(|mode| mode.id.as_str()),
            Some("ask")
        );
        assert_eq!(
            catalog
                .permission_for_access(Some(ModeAccess::Auto))
                .map(|mode| mode.id.as_str()),
            Some("auto")
        );
        assert_eq!(
            catalog
                .permission_for_access(Some(ModeAccess::Full))
                .map(|mode| mode.id.as_str()),
            Some("always-approve")
        );
    }

    #[test]
    fn reported_default_that_is_missing_never_falls_back_to_full() {
        let modes = vec![
            mode("auto", ModeAccess::Auto),
            mode("plan", ModeAccess::ReadOnly),
            mode("full", ModeAccess::Full),
        ];
        let picked = mode_for_new_chats_with_default(&modes, Some("gone"), None)
            .expect("a non-full fallback");
        assert_eq!(picked.id, "auto");
        assert_ne!(picked.access, Some(ModeAccess::Full));
    }
}
