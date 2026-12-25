//! Small steps the store's parts share.

use host::steps::COMPACTION;

use super::*;

/// What one applied event changes, for notification granularity.
#[derive(Default)]
pub(super) struct EventEffect {
    /// Session list / header / metadata changed; notify observers.
    pub(super) changed: bool,
    /// Transcript rows changed; only transcript views need to sync.
    pub(super) transcript: bool,
    /// The provider session list should be read again.
    pub(super) refresh_sessions: Option<HarnessKind>,
    /// Reconcile the active provider's transcript after this event.
    pub(super) sync_transcript: bool,
}

/// Key of a provider-native session in the store's index.
pub(super) fn native_key(kind: Option<HarnessKind>, native: &str) -> String {
    match kind {
        Some(kind) => format!("{}:{native}", kind.id()),
        None => format!("unknown:{native}"),
    }
}

/// Merges adjacent streaming deltas for the same session in one batch.
pub(super) fn coalesce_updates(updates: Vec<SessionUpdate>) -> Vec<SessionUpdate> {
    let mut out: Vec<SessionUpdate> = Vec::with_capacity(updates.len());
    for update in updates {
        let SessionUpdate { session, mut event } = update;
        if let Some(last) = out.last_mut()
            && last.session.provider_session_id == session.provider_session_id
        {
            match (&mut last.event, &mut event) {
                (AgentEvent::TextDelta { delta: last_delta }, AgentEvent::TextDelta { delta })
                | (
                    AgentEvent::ThinkingDelta { delta: last_delta },
                    AgentEvent::ThinkingDelta { delta },
                ) => {
                    last_delta.push_str(delta);
                    continue;
                }
                (
                    AgentEvent::ActivityOutput {
                        id: last_id,
                        text: last_delta,
                    },
                    AgentEvent::ActivityOutput { id, text: delta },
                ) if last_id == id => {
                    last_delta.push_str(delta);
                    continue;
                }
                _ => {}
            }
        }
        out.push(SessionUpdate { session, event });
    }
    out
}

/// Adds a notice where the conversation is now, skipping an exact repeat of
/// the last one.
pub(super) fn push_notice(live: &mut LiveSession, text: String, level: NoticeLevel) {
    if live
        .notices
        .last()
        .is_some_and(|notice| notice.text == text)
    {
        return;
    }
    let at = live.entries.len();
    live.notices.push(NoticeLine { text, level, at });
}

/// Adds an expandable error card line, skipping an exact repeat of the last
/// one.
pub(super) fn push_error(live: &mut LiveSession, error: ErrorLine) {
    if live
        .errors
        .last()
        .is_some_and(|last| last.says_same(&error))
    {
        return;
    }
    let at = live.entries.len();
    live.errors.push(ErrorLine { at, ..error });
}

/// Keeps notices and errors where they are in the conversation when entries
/// came or went: `place` says where a place is now.
pub(super) fn move_lines(live: &mut LiveSession, place: impl Fn(usize) -> usize) {
    for notice in &mut live.notices {
        notice.at = place(notice.at);
    }
    for error in &mut live.errors {
        error.at = place(error.at);
    }
}

/// The step in which the agent compacts its session right now.
pub(super) fn open_compaction(live: &LiveSession) -> Option<&str> {
    live.entries.iter().rev().find_map(|entry| match entry {
        TranscriptEntry::Tool {
            id, name, ok: None, ..
        } if name == COMPACTION => Some(id.as_str()),
        _ => None,
    })
}

/// Adds one structured provider error as a transcript card.
pub(super) fn push_agent_error(live: &mut LiveSession, error: AgentError) {
    push_error(live, ErrorLine::new(error.category, None, error.detail));
}

pub(super) fn push_live_entry(live: &mut LiveSession, entry: TranscriptEntry) {
    live.entries.push(entry);
    live.persisted.push(None);
}

pub(super) fn model_spec_from_ref(model: &ModelRef) -> ModelSpec {
    ModelSpec {
        provider_id: model.provider_id.clone(),
        model_id: model.model_id.clone(),
        name: model.name.clone(),
    }
}

pub(super) fn model_ref_from_spec(model: &ModelSpec) -> ModelRef {
    ModelRef {
        provider_id: model.provider_id.clone(),
        model_id: model.model_id.clone(),
        name: model.name.clone(),
    }
}

pub(super) fn discovered_input_from_summary(summary: &SessionSummary) -> DiscoveredSessionInput {
    DiscoveredSessionInput {
        provider_id: String::new(),
        native_session_id: summary.session.provider_session_id.clone(),
        title: summary.title.clone(),
        agent: summary.agent.clone(),
        model: summary.model.as_ref().map(model_spec_from_ref),
        cost_usd: summary.cost_usd,
        tokens_input: summary.tokens.input,
        tokens_output: summary.tokens.output,
        tokens_cache_read: summary.tokens.cache_read,
        tokens_cache_write: summary.tokens.cache_write,
        tokens_reasoning: summary.tokens.reasoning,
        updated_unix: summary.updated_unix,
    }
}

pub(super) fn tokens_to_store(tokens: &TokenCounts) -> Tokens {
    Tokens {
        input: tokens.input,
        output: tokens.output,
        cache_read: tokens.cache_read,
        cache_write: tokens.cache_write,
        reasoning: tokens.reasoning,
    }
}

/// Stores what the turn that runs has used, or, when none does, what the
/// session has.
pub(super) fn store_usage(db: &Database, live: &LiveSession, kind: HarnessKind) {
    let usage = &live.usage;
    let tokens = tokens_to_store(&usage.tokens);
    let of_turn = usage.tokens_of_turn.then_some(tokens);
    let total = SessionUsage {
        cost_usd: usage.cost_usd,
        tokens: if usage.tokens_of_turn {
            Tokens::default()
        } else {
            tokens
        },
    };
    let turn = live
        .execution
        .as_ref()
        .filter(|execution| execution.state.is_active())
        .map(|execution| execution.id);
    if let Some(turn) = turn {
        db.write("store what a turn used", move |db| {
            db.record_usage(turn, &total, of_turn.as_ref())
        });
    } else if let Some(native) = live.native_session_id.clone() {
        db.write("store what a session used", move |db| {
            db.note_usage(kind.id(), &[(native, total)])
        });
    }
}

/// Provider placeholder names never replace a conversation's title. Nor does
/// the text a switch brings: Codex names a session after its first message.
pub(super) fn is_meaningful_title(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    !lower.is_empty() && !sessions::is_handoff_package(title) && !is_placeholder(title)
}

/// The title a chat gets from its first message, until there is a better one.
/// Empty when that says nothing.
pub(super) fn first_title(text: &str) -> String {
    crate::chat::ui::sent::headline(text)
        .chars()
        .take(48)
        .collect()
}

/// What a session is called until it has a title. OpenCode's own has the time
/// in it: "New session - 2026-12-24T21:08:00.000Z".
pub(super) fn is_placeholder(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    let dated = lower
        .strip_prefix("new session - ")
        .is_some_and(|when| when.len() == 24 && when.ends_with('z') && when.contains('t'));
    dated
        || matches!(
            lower.as_str(),
            "new chat" | "new session" | "untitled" | "untitled session" | "new conversation"
        )
}

/// The handoff states the chat panel shows: preparing, failed, or completed
/// but not yet delivered with a user message.
pub(super) fn visible_handoff(handoff: &HandoffRecord) -> bool {
    handoff.state == HandoffState::Preparing
        || handoff.state == HandoffState::Failed
        || (handoff.state == HandoffState::Completed && handoff.delivered_at.is_none())
}

pub(super) fn entry_from_canonical(message: &CanonicalMessage) -> Option<TranscriptEntry> {
    match message.kind {
        sessions::MessageKind::User => Some(TranscriptEntry::User {
            text: message.text.clone(),
        }),
        sessions::MessageKind::Assistant => Some(TranscriptEntry::AssistantText {
            text: message.text.clone(),
        }),
        sessions::MessageKind::Tool => Some(TranscriptEntry::Tool {
            id: message
                .tool_ref
                .clone()
                .unwrap_or_else(|| format!("tool-{}", message.seq)),
            name: message
                .tool_name
                .clone()
                .unwrap_or_else(|| "tool".to_owned()),
            ok: message.tool_ok,
            summary: message.text.clone(),
        }),
    }
}

/// Adds a stored message to the end of the transcript.
pub(super) fn push_stored(live: &mut LiveSession, message: &CanonicalMessage) {
    if let Some(entry) = entry_from_canonical(message) {
        remember_when_said(live, message);
        live.entries.push(entry);
        live.persisted.push(Some(message.id));
    }
}

/// Keeps when a message of the user was sent, as what the agent started since
/// belongs to it, and the provider switch it completed.
pub(super) fn remember_when_said(live: &mut LiveSession, message: &CanonicalMessage) {
    if message.kind == sessions::MessageKind::User {
        live.said_at.insert(message.id, message.created_at);
        if let Some(handoff) = message.handoff_id {
            live.brought.insert(message.id, handoff);
        }
    }
}

/// A message sent while the agent was at work.
#[derive(Clone, Debug)]
pub(crate) struct Steered {
    pub(super) number: u64,
    pub(super) text: String,
    /// The provider has it.
    pub(super) taken: bool,
}

/// Gives the messages the provider took their place in the conversation,
/// unless the agent is in the middle of saying something: that comes first.
pub(super) fn place_steered(db: &Database, live: &mut LiveSession, now: i64) {
    let speaking = !live.streaming_text.is_empty() || !live.streaming_thinking.is_empty();
    if !speaking {
        place_steered_where(db, live, now, |steered| steered.taken);
    }
}

/// [`place_steered`] for all of them, when a new turn shows that the provider
/// has them.
pub(super) fn place_all_steered(db: &Database, live: &mut LiveSession, now: i64) {
    place_steered_where(db, live, now, |_| true);
}

fn place_steered_where(
    db: &Database,
    live: &mut LiveSession,
    now: i64,
    ready: impl Fn(&Steered) -> bool,
) {
    if !live.steered.iter().any(&ready) {
        return;
    }
    let (placed, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut live.steered)
        .into_iter()
        .partition(ready);
    live.steered = waiting;
    let conversation_id = live.conversation_id.clone();
    let provider = live.harness.id();
    let execution_id = live.execution.as_ref().map(|execution| execution.id);
    // What came before goes to disk first, so it is read back in this order.
    // A step still running is brought up to date there when it ends.
    flush_live_entries(
        db,
        &conversation_id,
        live,
        provider,
        execution_id,
        None,
        now,
    );
    for steered in placed {
        let mut message = NewMessage::user(steered.text.clone(), Some(provider.to_owned()), now);
        message.execution_id = execution_id;
        let id = store_message(db, &conversation_id, message);
        push_said(live, id, steered.text, now);
    }
}

/// Stores a message at the end of a conversation, and says which row it gets.
fn store_message(db: &Database, conversation_id: &str, mut message: NewMessage) -> i64 {
    let id = db.new_id();
    message.id = Some(id);
    let conversation_id = conversation_id.to_owned();
    db.write("store a message", move |db| {
        db.append_message(&conversation_id, message)
    });
    id
}

/// Adds a message of the user to the end of the transcript.
pub(super) fn push_said(live: &mut LiveSession, id: i64, text: String, now: i64) {
    live.persisted.resize(live.entries.len(), None);
    live.entries.push(TranscriptEntry::User { text });
    live.persisted.push(Some(id));
    live.said_at.insert(id, now);
}

/// Persists live entries that are not stored canonically yet. Reasoning is
/// skipped: private chain-of-thought never becomes canonical data.
pub(super) fn flush_live_entries(
    db: &Database,
    conversation_id: &str,
    live: &mut LiveSession,
    provider_id: &str,
    execution_id: Option<i64>,
    handoff_id: Option<i64>,
    now: i64,
) {
    if live.persisted.len() != live.entries.len() {
        live.persisted.resize(live.entries.len(), None);
    }
    for index in 0..live.entries.len() {
        if live.persisted[index].is_some() {
            continue;
        }
        let message = match &live.entries[index] {
            TranscriptEntry::User { text } => {
                NewMessage::user(text.clone(), Some(provider_id.to_owned()), now)
            }
            TranscriptEntry::AssistantText { text } => {
                NewMessage::assistant(text.clone(), Some(provider_id.to_owned()), now)
            }
            TranscriptEntry::Tool {
                id,
                name,
                ok,
                summary,
            } => NewMessage::tool(
                name.clone(),
                *ok,
                summary.clone(),
                Some(id.clone()),
                Some(provider_id.to_owned()),
                now,
            ),
            TranscriptEntry::Reasoning { .. } => continue,
        };
        let mut message = message;
        message.execution_id = execution_id;
        message.handoff_id = handoff_id;
        live.persisted[index] = Some(store_message(db, conversation_id, message));
    }
}

/// The turn under way. An event can come without one, when its start was
/// missed: then it begins here.
fn current_turn<'a>(db: &Database, live: &'a mut LiveSession, now: i64) -> &'a mut ExecutionRecord {
    let begin = || {
        ExecutionRecord::queued(
            db.new_id(),
            &live.conversation_id,
            live.harness.id(),
            live.native_session_id.as_deref(),
            now,
        )
    };
    if live
        .execution
        .as_ref()
        .is_some_and(|turn| !turn.state.is_active())
    {
        live.execution = None;
    }
    live.execution.get_or_insert_with(begin)
}

/// Stores a turn as it is now.
fn save_turn(db: &Database, turn: &ExecutionRecord) {
    let turn = turn.clone();
    db.write("store a turn", move |db| db.save_execution(&turn));
}

/// The agent works.
pub(super) fn turn_runs(db: &Database, live: &mut LiveSession, now: i64) {
    let native = live.native_session_id.clone();
    let turn = current_turn(db, live, now);
    if turn.run(native.as_deref(), now) {
        save_turn(db, turn);
    }
}

/// Queues a request the turn now waits on.
pub(super) fn hold_request(db: &Database, live: &mut LiveSession, request: HeldRequest, now: i64) {
    live.hold(request);
    let turn = current_turn(db, live, now);
    if turn.wait(now) {
        save_turn(db, turn);
    }
}

/// The last request the turn waited on is answered.
pub(super) fn turn_resumes(db: &Database, live: &mut LiveSession, now: i64) {
    if let Some(turn) = &mut live.execution
        && turn.state == ExecutionState::WaitingForInput
        && turn.run(None, now)
    {
        save_turn(db, turn);
    }
}

/// The turn is over.
pub(super) fn turn_ended(
    db: &Database,
    live: &mut LiveSession,
    state: ExecutionState,
    error: Option<&str>,
    now: i64,
) {
    let turn = current_turn(db, live, now);
    turn.finish(state, error, now);
    save_turn(db, turn);
}

/// The most messages that a page takes on top of its own, to start with the
/// message of the user's that began a turn.
const REACH: usize = HISTORY_PAGE;

/// A stretch of a conversation's stored history, oldest first.
#[derive(Default)]
pub(super) struct Page {
    pub(super) messages: Vec<CanonicalMessage>,
    /// Whether older ones remain.
    pub(super) has_older: bool,
    /// The message that began the turn the page starts in the middle of: some
    /// turns are too long to be read at once.
    pub(super) began: Option<CanonicalMessage>,
}

/// Where the newest `page` of `messages` start: with the user's message that
/// began a turn, when one is near enough.
fn page_start(messages: &[CanonicalMessage], page: usize) -> usize {
    let start = messages.len().saturating_sub(page);
    let near = start.saturating_sub(REACH);
    (near..=start)
        .rev()
        .find(|at| {
            *at == 0
                || messages
                    .get(*at)
                    .is_some_and(|message| message.kind == sessions::MessageKind::User)
        })
        .unwrap_or(start)
}

/// The newest `page` of `messages`, which are all there are.
pub(super) fn newest_page(messages: &[CanonicalMessage], page: usize) -> Page {
    let start = page_start(messages, page);
    let (older, newest) = messages.split_at(start);
    let is_said = |message: &&CanonicalMessage| message.kind == sessions::MessageKind::User;
    Page {
        messages: newest.to_vec(),
        has_older: start > 0,
        began: match newest.first() {
            Some(first) if !is_said(&first) => older.iter().rfind(is_said).cloned(),
            _ => None,
        },
    }
}

/// Reads the newest `page` of a conversation's canonical history before
/// `before_seq`. One more than can be used is read, to know whether older
/// ones remain.
pub(super) fn read_newest_page(
    db: &SessionStore,
    conversation_id: &str,
    before_seq: i64,
    page: usize,
) -> Result<Page, sessions::SessionError> {
    let read = db.messages_before(conversation_id, before_seq, page + REACH + 1)?;
    let mut page = newest_page(&read, page);
    // What was read may itself start in the middle of the turn.
    if page.began.is_none()
        && page.has_older
        && let Some(first) = page.messages.first()
        && first.kind != sessions::MessageKind::User
    {
        page.began = db.said_before(conversation_id, first.seq)?;
    }
    Ok(page)
}
