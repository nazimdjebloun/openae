//! Small steps the store's parts share.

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

/// Adds a notice, skipping an exact repeat of the last one.
pub(super) fn push_notice(live: &mut LiveSession, text: String, level: NoticeLevel) {
    if live
        .notices
        .last()
        .is_some_and(|notice| notice.text == text)
    {
        return;
    }
    live.notices.push(NoticeLine { text, level });
}

/// Adds an expandable error card line, skipping an exact repeat of the last
/// one.
pub(super) fn push_error(live: &mut LiveSession, error: ErrorLine) {
    if live.errors.last() == Some(&error) {
        return;
    }
    live.errors.push(error);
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

/// Provider placeholder names never replace a conversation's title.
pub(super) fn is_meaningful_title(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    !lower.is_empty()
        && !matches!(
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

/// Keeps when a message of the user was sent: what the agent started since
/// belongs to it.
pub(super) fn remember_when_said(live: &mut LiveSession, message: &CanonicalMessage) {
    if message.kind == sessions::MessageKind::User {
        live.said_at.insert(message.id, message.created_at);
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
pub(super) fn place_steered(db: &SessionStore, live: &mut LiveSession, now: i64) {
    let speaking = !live.streaming_text.is_empty() || !live.streaming_thinking.is_empty();
    if !speaking {
        place_steered_where(db, live, now, |steered| steered.taken);
    }
}

/// [`place_steered`] for all of them, when a new turn shows that the provider
/// has them.
pub(super) fn place_all_steered(db: &SessionStore, live: &mut LiveSession, now: i64) {
    place_steered_where(db, live, now, |_| true);
}

fn place_steered_where(
    db: &SessionStore,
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
        match db
            .append_message(&conversation_id, message)
            .log_err("chat", "store a message sent during the turn")
        {
            Some(stored) => push_stored(live, &stored),
            None => push_live_entry(live, TranscriptEntry::User { text: steered.text }),
        }
    }
}

/// Persists live entries that are not stored canonically yet. Reasoning is
/// skipped: private chain-of-thought never becomes canonical data.
pub(super) fn flush_live_entries(
    db: &SessionStore,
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
        if let Some(stored) = db
            .append_message(conversation_id, message)
            .log_err("chat", "store a message")
        {
            live.persisted[index] = Some(stored.id);
        }
    }
}

/// Makes sure an active execution is running and records its start time.
pub(super) fn mark_execution_running(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
    native_session_id: Option<&str>,
    live_execution: &mut Option<ExecutionRecord>,
    now: i64,
) {
    let active = live_execution
        .clone()
        .filter(|execution| execution.state.is_active())
        .or_else(|| db.active_execution(conversation_id).ok().flatten());
    let id = match active {
        Some(execution) => {
            if execution.state != ExecutionState::Running {
                db.mark_execution_running(execution.id, native_session_id, now)
                    .log_err("chat", "store that the turn runs");
            }
            execution.id
        }
        None => match db
            .create_execution(conversation_id, kind.id(), native_session_id, now)
            .log_err("chat", "store a turn")
        {
            Some(execution) => {
                db.mark_execution_running(execution.id, native_session_id, now)
                    .log_err("chat", "store that the turn runs");
                execution.id
            }
            None => return,
        },
    };
    if let Ok(Some(execution)) = db.execution(id) {
        *live_execution = Some(execution);
    }
}

/// Queues a request the turn now waits on.
pub(super) fn hold_request(
    db: &SessionStore,
    live: &mut LiveSession,
    request: HeldRequest,
    now: i64,
) {
    live.hold(request);
    let native = live.native_session_id.clone();
    mark_execution_waiting(
        db,
        &live.conversation_id,
        live.harness,
        native.as_deref(),
        &mut live.execution,
        now,
    );
}

/// Makes sure an active execution is waiting for permission or an answer.
pub(super) fn mark_execution_waiting(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
    native_session_id: Option<&str>,
    live_execution: &mut Option<ExecutionRecord>,
    now: i64,
) {
    let active = live_execution
        .clone()
        .filter(|execution| execution.state.is_active())
        .or_else(|| db.active_execution(conversation_id).ok().flatten());
    let id = match active {
        Some(execution) => {
            if execution.state != ExecutionState::WaitingForInput {
                db.mark_execution_waiting(execution.id, now)
                    .log_err("chat", "store that the turn waits");
            }
            execution.id
        }
        None => match db
            .create_execution(conversation_id, kind.id(), native_session_id, now)
            .log_err("chat", "store a turn")
        {
            Some(execution) => {
                db.mark_execution_waiting(execution.id, now)
                    .log_err("chat", "store that the turn waits");
                execution.id
            }
            None => return,
        },
    };
    if let Ok(Some(execution)) = db.execution(id) {
        *live_execution = Some(execution);
    }
}

pub(super) fn resume_execution(
    db: &SessionStore,
    live_execution: &mut Option<ExecutionRecord>,
    now: i64,
) {
    if let Some(execution) = live_execution.as_ref()
        && execution.state == ExecutionState::WaitingForInput
    {
        db.mark_execution_resumed(execution.id, now)
            .log_err("chat", "store that the turn goes on");
        if let Ok(Some(execution)) = db.execution(execution.id) {
            *live_execution = Some(execution);
        }
    }
}

/// Finishes the active execution, or creates a terminal one when an event
/// arrived without a preceding start (reattached sessions, tests).
#[allow(clippy::too_many_arguments)]
pub(super) fn finish_current_execution(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
    native_session_id: Option<&str>,
    live_execution: &mut Option<ExecutionRecord>,
    state: ExecutionState,
    error: Option<&str>,
    now: i64,
) {
    let active = live_execution
        .clone()
        .filter(|execution| execution.state.is_active())
        .or_else(|| db.active_execution(conversation_id).ok().flatten());
    let id = match active {
        Some(execution) => {
            db.finish_execution(execution.id, state, now, error)
                .log_err("chat", "store how the turn ended");
            execution.id
        }
        None => match db
            .create_execution(conversation_id, kind.id(), native_session_id, now)
            .log_err("chat", "store a turn")
        {
            Some(execution) => {
                db.finish_execution(execution.id, state, now, error)
                    .log_err("chat", "store how the turn ended");
                execution.id
            }
            None => return,
        },
    };
    if let Ok(Some(execution)) = db.execution(id) {
        *live_execution = Some(execution);
    }
}
