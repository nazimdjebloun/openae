//! Turning database rows into the records of [`crate::model`], and back where
//! several statements do that.
//!
//! The database counts time in milliseconds, the records mostly in seconds.
//! [`ms`] and [`seconds`] are where one becomes the other.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::SessionError;
use crate::model::{
    ActivityRecord, CanonicalMessage, ConversationRecord, DiscoveredSessionRecord, ExecutionRecord,
    ExecutionState, HandoffRecord, HandoffState, MessageKind, ModelSpec, ProviderParticipation,
};

/// Seconds as the database keeps them.
pub(super) fn ms(seconds: i64) -> i64 {
    seconds.saturating_mul(1000)
}

fn seconds(ms: i64) -> i64 {
    ms.div_euclid(1000)
}

/// Every row of a query that was asked for `Result`s.
pub(super) fn all<T>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> Result<Vec<T>, SessionError> {
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The model in the columns `at`, `at + 1` and `at + 2`.
pub(super) fn model_at(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<ModelSpec>> {
    let filled = |value: Option<String>| value.filter(|value| !value.is_empty());
    let (Some(provider_id), Some(model_id)) = (filled(row.get(at)?), filled(row.get(at + 1)?))
    else {
        return Ok(None);
    };
    let name = filled(row.get(at + 2)?).unwrap_or_else(|| model_id.clone());
    Ok(Some(ModelSpec {
        provider_id,
        model_id,
        name,
    }))
}

/// Chats with their folders and the session they go on in. Conditions follow.
pub(super) const CONVERSATIONS: &str = "SELECT c.id, c.project_id, main.path, c.checkout_id,
        at.path, c.title, c.title_locked, s.provider, s.native_id, s.mode, s.permission, s.effort,
        s.model_provider, s.model_id, s.model_name, c.seen_turn_id, c.status, c.status_at,
        c.snoozed_until, c.adopted, c.created_at, c.updated_at, c.active_at,
        EXISTS (SELECT 1 FROM delegations d WHERE d.child_chat_id = c.id)
     FROM chats c
     JOIN chat_sessions s ON s.id = c.active_session_id
     JOIN checkouts at ON at.id = c.checkout_id
     JOIN checkouts main ON main.project_id = c.project_id AND main.is_main = 1";

pub(super) fn conversation_from_row(row: &Row<'_>) -> rusqlite::Result<ConversationRecord> {
    let status: String = row.get(16)?;
    let status_at = row.get::<_, Option<i64>>(17)?.map(seconds);
    let since = |wanted: &str| status_at.filter(|_| status == wanted);
    let snoozed_until = row.get::<_, Option<i64>>(18)?.map_or(0, seconds);
    Ok(ConversationRecord {
        id: row.get(0)?,
        project_id: row.get(1)?,
        project_root: row.get(2)?,
        checkout_id: row.get(3)?,
        folder: row.get(4)?,
        title: row.get(5)?,
        title_locked: row.get(6)?,
        active_provider: row.get(7)?,
        active_native_session_id: row.get(8)?,
        agent: row.get(9)?,
        permission: row.get(10)?,
        effort: row.get(11)?,
        model: model_at(row, 12)?,
        seen_execution_id: row.get(15)?,
        snoozed_until: (status == "snoozed").then_some(snoozed_until),
        archived_at: since("archived"),
        done_at: since("done"),
        deleted_at: since("trashed"),
        adopted: row.get(19)?,
        delegated: row.get(23)?,
        created_at: seconds(row.get(20)?),
        updated_at: seconds(row.get(21)?),
        last_activity_at: seconds(row.get(22)?),
    })
}

pub(super) fn conversation_row(
    connection: &Connection,
    id: &str,
) -> Result<Option<ConversationRecord>, SessionError> {
    Ok(connection
        .prepare_cached(&format!("{CONVERSATIONS} WHERE c.id = ?1"))?
        .query_row(params![id], conversation_from_row)
        .optional()?)
}

/// The newest session chats have on each of their providers. Conditions
/// follow, about `s`.
pub(super) const PARTICIPATIONS: &str = "SELECT s.chat_id, s.provider, s.native_id, s.mode,
        s.permission, s.effort, s.model_provider, s.model_id, s.model_name, s.created_at, s.used_at,
        s.left_behind
     FROM chat_sessions s
     WHERE s.native_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM chat_sessions newer
           WHERE newer.chat_id = s.chat_id AND newer.provider = s.provider
             AND newer.native_id IS NOT NULL
             AND (newer.used_at, newer.id) > (s.used_at, s.id))";

pub(super) fn participation_from_row(row: &Row<'_>) -> rusqlite::Result<ProviderParticipation> {
    Ok(ProviderParticipation {
        conversation_id: row.get(0)?,
        provider_id: row.get(1)?,
        native_session_id: row.get(2)?,
        agent: row.get(3)?,
        permission: row.get(4)?,
        effort: row.get(5)?,
        model: model_at(row, 6)?,
        first_used_at: seconds(row.get(9)?),
        last_used_at: seconds(row.get(10)?),
        left_behind: row.get(11)?,
    })
}

/// Messages. Conditions follow, about `m`.
pub(super) const MESSAGES: &str = "SELECT m.id, m.chat_id, m.position, m.kind, m.text,
        m.tool_name, m.tool_ok, m.tool_ref, s.provider, m.turn_id,
        (SELECT id FROM switches WHERE delivered_message_id = m.id), m.created_at, m.provider_key
     FROM messages m LEFT JOIN chat_sessions s ON s.id = m.session_id";

pub(super) fn message_from_row(row: &Row<'_>) -> rusqlite::Result<CanonicalMessage> {
    let kind: String = row.get(3)?;
    Ok(CanonicalMessage {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        seq: row.get(2)?,
        kind: MessageKind::parse(&kind).unwrap_or(MessageKind::Assistant),
        text: row.get(4)?,
        tool_name: row.get(5)?,
        tool_ok: row.get(6)?,
        tool_ref: row.get(7)?,
        provider_id: row.get(8)?,
        execution_id: row.get(9)?,
        handoff_id: row.get(10)?,
        created_at: seconds(row.get(11)?),
        provider_key: row.get(12)?,
    })
}

/// What `activities.details` holds: everything about one that is neither
/// looked for nor sorted by.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ActivityDetails {
    #[serde(skip_serializing_if = "String::is_empty")]
    confidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    model_reported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    tools: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    resources: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_stop: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_handle: Option<String>,
}

impl From<&ActivityRecord> for ActivityDetails {
    fn from(activity: &ActivityRecord) -> Self {
        let activity = activity.clone();
        Self {
            confidence: activity.confidence,
            scope: activity.scope,
            description: activity.description,
            prompt: activity.prompt,
            agent_type: activity.agent_type,
            model: activity.model,
            model_reported: activity.model_reported,
            progress: activity.progress_json,
            tools: activity.tools_json,
            error: activity.error,
            exit_code: activity.exit_code,
            url: activity.url,
            port: activity.port,
            pid: activity.pid,
            cwd: activity.cwd,
            command: activity.command,
            resources: activity.resources,
            can_stop: activity.can_stop,
            stop_handle: activity.stop_handle,
        }
    }
}

pub(super) const ACTIVITY_COLUMNS: &str = "id, provider, kind, status, native_id, parent_id, title, \
    started_at, ended_at, updated_at, output, details";

pub(super) fn activity_from_row(row: &Row<'_>) -> rusqlite::Result<ActivityRecord> {
    let details: String = row.get(11)?;
    let details: ActivityDetails = serde_json::from_str(&details).unwrap_or_default();
    Ok(ActivityRecord {
        id: row.get(0)?,
        provider_id: row.get(1)?,
        kind: row.get(2)?,
        status: row.get(3)?,
        native_id: row.get(4)?,
        parent_id: row.get(5)?,
        title: row.get(6)?,
        started_at_ms: row.get(7)?,
        completed_at_ms: row.get(8)?,
        updated_at: seconds(row.get(9)?),
        output: row.get(10)?,
        confidence: details.confidence,
        scope: details.scope,
        description: details.description,
        prompt: details.prompt,
        agent_type: details.agent_type,
        model: details.model,
        model_reported: details.model_reported,
        progress_json: details.progress,
        tools_json: details.tools,
        error: details.error,
        exit_code: details.exit_code,
        url: details.url,
        port: details.port,
        pid: details.pid,
        cwd: details.cwd,
        command: details.command,
        resources: details.resources,
        can_stop: details.can_stop,
        stop_handle: details.stop_handle,
    })
}

/// What a turn is made of, about `t` and its session `s`.
pub(super) const EXECUTION_COLUMNS: &str = "t.id, t.chat_id, s.provider, s.native_id, t.state, \
    t.error, t.created_at, t.started_at, t.ended_at";

pub(super) fn execution_from_row(row: &Row<'_>) -> rusqlite::Result<ExecutionRecord> {
    let state: String = row.get(4)?;
    Ok(ExecutionRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        provider_id: row.get(2)?,
        native_session_id: row.get(3)?,
        state: ExecutionState::parse(&state).unwrap_or(ExecutionState::Queued),
        error: row.get(5)?,
        created_at: seconds(row.get(6)?),
        started_at: row.get::<_, Option<i64>>(7)?.map(seconds),
        finished_at: row.get::<_, Option<i64>>(8)?.map(seconds),
    })
}

/// What a switch is made of, about `h`, but for its summary.
pub(super) const HANDOFF_COLUMNS: &str = "h.id, h.chat_id, h.from_provider, h.to_provider, h.state, \
    h.error, h.summary_limit, h.created_at, h.ended_at, h.delivered_at, \
    COALESCE((SELECT position FROM messages WHERE id = h.first_message_id), 0), \
    COALESCE((SELECT position FROM messages WHERE id = h.last_message_id), 0)";

/// Reads [`HANDOFF_COLUMNS`], and the summary when it comes after them.
pub(super) fn handoff_from_row(row: &Row<'_>) -> rusqlite::Result<HandoffRecord> {
    let state: String = row.get(4)?;
    Ok(HandoffRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        from_provider: row.get(2)?,
        to_provider: row.get(3)?,
        state: HandoffState::parse(&state).unwrap_or(HandoffState::Preparing),
        error: row.get(5)?,
        destination_limit: row.get(6)?,
        created_at: seconds(row.get(7)?),
        completed_at: row.get::<_, Option<i64>>(8)?.map(seconds),
        delivered_at: row.get::<_, Option<i64>>(9)?.map(seconds),
        context_from_seq: row.get(10)?,
        context_to_seq: row.get(11)?,
        summary: match row.get(12) {
            Err(rusqlite::Error::InvalidColumnIndex(_)) => String::new(),
            summary => summary?,
        },
    })
}

pub(super) fn handoff_row(
    connection: &Connection,
    id: i64,
) -> Result<Option<HandoffRecord>, SessionError> {
    Ok(connection
        .prepare_cached(&format!(
            "SELECT {HANDOFF_COLUMNS}, h.summary FROM switches h WHERE h.id = ?1"
        ))?
        .query_row(params![id], handoff_from_row)
        .optional()?)
}

pub(super) fn discovered_from_row(row: &Row<'_>) -> rusqlite::Result<DiscoveredSessionRecord> {
    let count = |at: usize| row.get::<_, i64>(at).map(|count| count.max(0) as u64);
    Ok(DiscoveredSessionRecord {
        checkout_id: row.get(0)?,
        provider_id: row.get(1)?,
        native_session_id: row.get(2)?,
        title: row.get(3)?,
        agent: row.get(4)?,
        model: model_at(row, 5)?,
        cost_usd: row.get(8)?,
        tokens_input: count(9)?,
        tokens_output: count(10)?,
        tokens_cache_read: count(11)?,
        tokens_cache_write: count(12)?,
        tokens_reasoning: count(13)?,
        updated_unix: row
            .get::<_, Option<i64>>(14)?
            .map(|updated| updated as f64 / 1000.),
        discovered_at: seconds(row.get(15)?),
    })
}
