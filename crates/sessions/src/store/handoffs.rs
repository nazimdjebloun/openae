//! Moving a conversation from one provider to another.

use rusqlite::{OptionalExtension, params};

use super::rows::{HANDOFF_COLUMNS, handoff_from_row, handoff_row};
use super::{SessionError, SessionStore};
use crate::model::{HandoffFinalize, HandoffRecord, NewHandoff};

impl SessionStore {
    /// Creates the next versioned handoff row for a conversation.
    pub fn create_handoff(&self, handoff: NewHandoff) -> Result<HandoffRecord, SessionError> {
        let id = handoff.id.unwrap_or_else(|| self.new_id());
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let version: i64 = tx.query_row(
            "SELECT COALESCE(MAX(summary_version), 0) + 1 FROM handoffs WHERE conversation_id = ?1",
            params![handoff.conversation_id],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO handoffs (
                conversation_id, from_provider, to_provider, state, summary, summary_version,
                context_from_seq, context_to_seq, destination_limit,
                from_native_session_id, error, created_at, completed_at, id
             ) VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                handoff.conversation_id,
                handoff.from_provider,
                handoff.to_provider,
                handoff.state.as_str(),
                version,
                handoff.context_from_seq,
                handoff.context_to_seq,
                handoff.destination_limit,
                handoff.from_native_session_id,
                handoff.error,
                handoff.created_at,
                handoff.completed_at,
                id
            ],
        )?;
        let row =
            handoff_row(&tx, id)?.ok_or_else(|| SessionError::NotFound(format!("handoff {id}")))?;
        tx.commit()?;
        Ok(row)
    }

    /// One handoff by id.
    pub fn handoff(&self, id: i64) -> Result<Option<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        handoff_row(&connection, id)
    }

    /// Every handoff of a conversation, oldest version first. Previous
    /// handoffs are never overwritten.
    pub fn handoffs(&self, conversation_id: &str) -> Result<Vec<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare(&format!(
            "SELECT {HANDOFF_COLUMNS} FROM handoffs
             WHERE conversation_id = ?1 ORDER BY summary_version ASC, id ASC"
        ))?;
        let rows = statement.query_map(params![conversation_id], handoff_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The handoff currently preparing for a conversation, when any.
    pub fn preparing_handoff(
        &self,
        conversation_id: &str,
    ) -> Result<Option<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let row = connection
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE conversation_id = ?1 AND state = 'preparing'
                     ORDER BY id DESC LIMIT 1"
                ),
                params![conversation_id],
                handoff_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// The newest handoff row of a conversation, whatever its state.
    pub fn latest_handoff(
        &self,
        conversation_id: &str,
    ) -> Result<Option<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let row = connection
            .prepare_cached(&format!(
                "SELECT {HANDOFF_COLUMNS} FROM handoffs
                 WHERE conversation_id = ?1 ORDER BY id DESC LIMIT 1"
            ))?
            .query_row(params![conversation_id], handoff_from_row)
            .optional()?;
        Ok(row)
    }

    /// The newest completed handoff whose summary has not been delivered
    /// with a user message yet. Earlier undelivered handoffs are superseded
    /// by newer ones and are kept only as history.
    pub fn undelivered_handoff(
        &self,
        conversation_id: &str,
    ) -> Result<Option<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let row = connection
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE id = (SELECT MAX(id) FROM handoffs WHERE conversation_id = ?1)
                       AND state = 'completed' AND delivered_at IS NULL"
                ),
                params![conversation_id],
                handoff_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Finishes a preparing handoff: stores its summary, marks it completed,
    /// switches the conversation to the destination provider and records the
    /// destination participation. Fails cleanly if the handoff was cancelled
    /// or already finished.
    pub fn finalize_handoff(&self, finalize: HandoffFinalize) -> Result<bool, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE handoffs SET
                state = 'completed', summary = ?1, to_native_session_id = ?2,
                completed_at = ?3, error = NULL
             WHERE id = ?4 AND conversation_id = ?5 AND state = 'preparing'",
            params![
                finalize.summary,
                finalize.native_session_id,
                finalize.now,
                finalize.handoff_id,
                finalize.conversation_id
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let switched = tx.execute(
            "UPDATE conversations SET
                active_provider = ?1,
                active_native_session_id = ?2,
                agent = ?3,
                model_provider_id = ?4,
                model_id = ?5,
                model_name = ?6,
                updated_at = ?7,
                effort = ?9
             WHERE id = ?8 AND deleted_at IS NULL",
            params![
                finalize.to_provider,
                finalize.native_session_id,
                finalize.agent,
                finalize
                    .model
                    .as_ref()
                    .map(|model| model.provider_id.as_str()),
                finalize.model.as_ref().map(|model| model.model_id.as_str()),
                finalize.model.as_ref().map(|model| model.name.as_str()),
                finalize.now,
                finalize.conversation_id,
                finalize.effort
            ],
        )?;
        if switched == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO provider_participations (
                conversation_id, provider_id, native_session_id, agent,
                model_provider_id, model_id, model_name, first_used_at, last_used_at, effort
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9)
             ON CONFLICT (conversation_id, provider_id) DO UPDATE SET
                native_session_id = excluded.native_session_id,
                agent = COALESCE(excluded.agent, agent),
                model_provider_id = COALESCE(excluded.model_provider_id, model_provider_id),
                model_id = COALESCE(excluded.model_id, model_id),
                model_name = COALESCE(excluded.model_name, model_name),
                last_used_at = excluded.last_used_at,
                effort = excluded.effort",
            params![
                finalize.conversation_id,
                finalize.to_provider,
                finalize.native_session_id,
                finalize.agent,
                finalize
                    .model
                    .as_ref()
                    .map(|model| model.provider_id.as_str()),
                finalize.model.as_ref().map(|model| model.model_id.as_str()),
                finalize.model.as_ref().map(|model| model.name.as_str()),
                finalize.now,
                finalize.effort
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Marks a preparing handoff failed with its error.
    pub fn fail_handoff(&self, id: i64, error: &str, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE handoffs SET state = 'failed', error = ?1, completed_at = ?2
             WHERE id = ?3 AND state = 'preparing'",
            params![error, now, id],
        )?;
        Ok(changed > 0)
    }

    /// Marks every preparing handoff failed with `error`. Used at startup:
    /// a handoff that was preparing when openAE closed can never finish.
    pub fn fail_stale_handoffs(&self, error: &str, now: i64) -> Result<usize, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE handoffs SET state = 'failed', error = ?1, completed_at = ?2
             WHERE state = 'preparing'",
            params![error, now],
        )?;
        Ok(changed)
    }

    /// Cancels a preparing handoff.
    pub fn cancel_handoff(&self, id: i64, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE handoffs SET state = 'cancelled', completed_at = ?1
             WHERE id = ?2 AND state = 'preparing'",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Records that a completed handoff's summary was delivered with a user
    /// message. Only the first delivery is recorded.
    pub fn mark_handoff_delivered(&self, id: i64, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE handoffs SET delivered_at = ?1
             WHERE id = ?2 AND state = 'completed' AND delivered_at IS NULL",
            params![now, id],
        )?;
        Ok(changed > 0)
    }
}
