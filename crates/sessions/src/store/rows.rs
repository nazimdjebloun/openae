//! Turning database rows into the records of [`crate::model`].

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::SessionError;
use crate::model::{
    ActivityRecord, CanonicalMessage, ConversationRecord, DiscoveredSessionRecord, ExecutionRecord,
    ExecutionState, HandoffRecord, HandoffState, MessageKind, ModelSpec, ProviderParticipation,
};

pub(super) fn model_from_columns(
    provider: Option<String>,
    model: Option<String>,
    name: Option<String>,
) -> Option<ModelSpec> {
    let provider_id = provider.filter(|value| !value.is_empty())?;
    let model_id = model.filter(|value| !value.is_empty())?;
    let name = name
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| model_id.clone());
    Some(ModelSpec {
        provider_id,
        model_id,
        name,
    })
}

pub(super) const CONVERSATION_COLUMNS: &str = "id, project_root, title, title_locked, active_provider, \
    active_native_session_id, agent, model_provider_id, model_id, model_name, snoozed_until, \
    archived_at, deleted_at, external_origin, created_at, updated_at, last_activity_at, done_at, \
    effort, seen_execution_id";

pub(super) fn conversation_from_row(row: &Row<'_>) -> rusqlite::Result<ConversationRecord> {
    let model = model_from_columns(row.get(7)?, row.get(8)?, row.get(9)?);
    Ok(ConversationRecord {
        id: row.get(0)?,
        project_root: row.get(1)?,
        title: row.get(2)?,
        title_locked: row.get::<_, i64>(3)? != 0,
        active_provider: row.get(4)?,
        active_native_session_id: row.get(5)?,
        agent: row.get(6)?,
        model,
        snoozed_until: row.get(10)?,
        archived_at: row.get(11)?,
        deleted_at: row.get(12)?,
        external_origin: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        last_activity_at: row.get(16)?,
        done_at: row.get(17)?,
        effort: row.get(18)?,
        seen_execution_id: row.get(19)?,
    })
}

pub(super) fn conversation_row(
    connection: &Connection,
    id: &str,
) -> Result<Option<ConversationRecord>, SessionError> {
    let row = connection
        .query_row(
            &format!("SELECT {CONVERSATION_COLUMNS} FROM conversations WHERE id = ?1"),
            params![id],
            conversation_from_row,
        )
        .optional()?;
    Ok(row)
}

pub(super) const PARTICIPATION_COLUMNS: &str = "conversation_id, provider_id, native_session_id, agent, \
    model_provider_id, model_id, model_name, first_used_at, last_used_at, effort";

pub(super) fn participation_from_row(row: &Row<'_>) -> rusqlite::Result<ProviderParticipation> {
    let model = model_from_columns(row.get(4)?, row.get(5)?, row.get(6)?);
    Ok(ProviderParticipation {
        conversation_id: row.get(0)?,
        provider_id: row.get(1)?,
        native_session_id: row.get(2)?,
        agent: row.get(3)?,
        model,
        first_used_at: row.get(7)?,
        last_used_at: row.get(8)?,
        effort: row.get(9)?,
    })
}

pub(super) fn participation_row(
    connection: &Connection,
    conversation_id: &str,
    provider_id: &str,
) -> Result<Option<ProviderParticipation>, SessionError> {
    let row = connection
        .query_row(
            &format!(
                "SELECT {PARTICIPATION_COLUMNS} FROM provider_participations
                 WHERE conversation_id = ?1 AND provider_id = ?2"
            ),
            params![conversation_id, provider_id],
            participation_from_row,
        )
        .optional()?;
    Ok(row)
}

pub(super) const MESSAGE_COLUMNS: &str = "id, conversation_id, seq, kind, text, tool_name, tool_ok, \
    tool_ref, provider_id, execution_id, handoff_id, created_at, provider_key";

pub(super) fn message_from_row(row: &Row<'_>) -> rusqlite::Result<CanonicalMessage> {
    let kind_text: String = row.get(3)?;
    let kind = MessageKind::parse(&kind_text).unwrap_or(MessageKind::Assistant);
    Ok(CanonicalMessage {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        seq: row.get(2)?,
        kind,
        text: row.get(4)?,
        tool_name: row.get(5)?,
        tool_ok: row.get::<_, Option<i64>>(6)?.map(|value| value != 0),
        tool_ref: row.get(7)?,
        provider_id: row.get(8)?,
        execution_id: row.get(9)?,
        handoff_id: row.get(10)?,
        created_at: row.get(11)?,
        provider_key: row.get(12)?,
    })
}

pub(super) const ACTIVITY_COLUMNS: &str = "activity_id, provider_id, kind, confidence, scope, native_id, \
    parent_id, title, description, prompt, agent_type, model, model_reported, status, \
    started_at_ms, completed_at_ms, progress_json, output, tools_json, error, exit_code, url, \
    port, pid, cwd, command, resources, can_stop, stop_handle, updated_at";

pub(super) fn activity_from_row(row: &Row<'_>) -> rusqlite::Result<ActivityRecord> {
    Ok(ActivityRecord {
        id: row.get(0)?,
        provider_id: row.get(1)?,
        kind: row.get(2)?,
        confidence: row.get(3)?,
        scope: row.get(4)?,
        native_id: row.get(5)?,
        parent_id: row.get(6)?,
        title: row.get(7)?,
        description: row.get(8)?,
        prompt: row.get(9)?,
        agent_type: row.get(10)?,
        model: row.get(11)?,
        model_reported: row.get::<_, i64>(12)? != 0,
        status: row.get(13)?,
        started_at_ms: row.get(14)?,
        completed_at_ms: row.get(15)?,
        progress_json: row.get(16)?,
        output: row.get(17)?,
        tools_json: row.get(18)?,
        error: row.get(19)?,
        exit_code: row.get(20)?,
        port: row.get(22)?,
        url: row.get(21)?,
        pid: row.get(23)?,
        cwd: row.get(24)?,
        command: row.get(25)?,
        resources: row.get(26)?,
        can_stop: row.get::<_, i64>(27)? != 0,
        stop_handle: row.get(28)?,
        updated_at: row.get(29)?,
    })
}

pub(super) const EXECUTION_COLUMNS: &str = "id, conversation_id, provider_id, native_session_id, state, started_at, finished_at, error, \
    created_at, updated_at";

pub(super) fn execution_from_row(row: &Row<'_>) -> rusqlite::Result<ExecutionRecord> {
    let state_text: String = row.get(4)?;
    let state = ExecutionState::parse(&state_text).unwrap_or(ExecutionState::Queued);
    Ok(ExecutionRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        provider_id: row.get(2)?,
        native_session_id: row.get(3)?,
        state,
        started_at: row.get(5)?,
        finished_at: row.get(6)?,
        error: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub(super) fn execution_row(
    connection: &Connection,
    id: i64,
) -> Result<Option<ExecutionRecord>, SessionError> {
    let row = connection
        .query_row(
            &format!("SELECT {EXECUTION_COLUMNS} FROM executions WHERE id = ?1"),
            params![id],
            execution_from_row,
        )
        .optional()?;
    Ok(row)
}

pub(super) const HANDOFF_COLUMNS: &str = "id, conversation_id, from_provider, to_provider, state, summary, \
    summary_version, context_from_seq, context_to_seq, destination_limit, \
    from_native_session_id, to_native_session_id, error, delivered_at, created_at, completed_at";

pub(super) fn handoff_from_row(row: &Row<'_>) -> rusqlite::Result<HandoffRecord> {
    let state_text: String = row.get(4)?;
    let state = HandoffState::parse(&state_text).unwrap_or(HandoffState::Preparing);
    Ok(HandoffRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        from_provider: row.get(2)?,
        to_provider: row.get(3)?,
        state,
        summary: row.get(5)?,
        summary_version: row.get(6)?,
        context_from_seq: row.get(7)?,
        context_to_seq: row.get(8)?,
        destination_limit: row.get(9)?,
        from_native_session_id: row.get(10)?,
        to_native_session_id: row.get(11)?,
        error: row.get(12)?,
        delivered_at: row.get(13)?,
        created_at: row.get(14)?,
        completed_at: row.get(15)?,
    })
}

pub(super) fn handoff_row(
    connection: &Connection,
    id: i64,
) -> Result<Option<HandoffRecord>, SessionError> {
    let row = connection
        .query_row(
            &format!("SELECT {HANDOFF_COLUMNS} FROM handoffs WHERE id = ?1"),
            params![id],
            handoff_from_row,
        )
        .optional()?;
    Ok(row)
}

pub(super) const DISCOVERED_COLUMNS: &str = "project_root, provider_id, native_session_id, title, agent, \
    model_provider_id, model_id, model_name, cost_usd, tokens_input, tokens_output, \
    tokens_cache_read, tokens_cache_write, tokens_reasoning, updated_unix, discovered_at";

pub(super) const DISCOVERED_COLUMNS_ADV: &str = "d.project_root, d.provider_id, d.native_session_id, \
    d.title, d.agent, d.model_provider_id, d.model_id, d.model_name, d.cost_usd, \
    d.tokens_input, d.tokens_output, d.tokens_cache_read, d.tokens_cache_write, \
    d.tokens_reasoning, d.updated_unix, d.discovered_at";

pub(super) fn discovered_from_row(row: &Row<'_>) -> rusqlite::Result<DiscoveredSessionRecord> {
    let model = model_from_columns(row.get(5)?, row.get(6)?, row.get(7)?);
    Ok(DiscoveredSessionRecord {
        project_root: row.get(0)?,
        provider_id: row.get(1)?,
        native_session_id: row.get(2)?,
        title: row.get(3)?,
        agent: row.get(4)?,
        model,
        cost_usd: row.get(8)?,
        tokens_input: row.get::<_, i64>(9)?.max(0) as u64,
        tokens_output: row.get::<_, i64>(10)?.max(0) as u64,
        tokens_cache_read: row.get::<_, i64>(11)?.max(0) as u64,
        tokens_cache_write: row.get::<_, i64>(12)?.max(0) as u64,
        tokens_reasoning: row.get::<_, i64>(13)?.max(0) as u64,
        updated_unix: row.get(14)?,
        discovered_at: row.get(15)?,
    })
}
