//! Moving a conversation from one provider to another.

use rusqlite::{OptionalExtension, params};

use super::conversations::model_columns;
use super::participations::session_named;
use super::rows::{HANDOFF_COLUMNS, all, handoff_from_row, handoff_row, ms};
use super::{SessionError, SessionStore};
use crate::model::{HandoffFinalize, HandoffRecord, NewHandoff};

impl SessionStore {
    /// Creates a handoff row for a conversation.
    pub fn create_handoff(&self, handoff: NewHandoff) -> Result<HandoffRecord, SessionError> {
        let id = handoff.id.unwrap_or_else(|| self.new_id());
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        tx.execute(
            "INSERT INTO switches (
                id, chat_id, from_provider, to_provider, state, error, first_message_id,
                last_message_id, summary_limit, created_at, ended_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                (SELECT id FROM messages WHERE chat_id = ?2 AND ?7 > 0 AND position >= ?7
                 ORDER BY position LIMIT 1),
                (SELECT id FROM messages WHERE chat_id = ?2 AND position <= ?8
                 ORDER BY position DESC LIMIT 1),
                ?9, ?10, ?11
             )",
            params![
                id,
                handoff.conversation_id,
                handoff.from_provider,
                handoff.to_provider,
                handoff.state.as_str(),
                handoff.error,
                handoff.context_from_seq,
                handoff.context_to_seq,
                handoff.destination_limit,
                ms(handoff.created_at),
                handoff.completed_at.map(ms),
            ],
        )?;
        let row =
            handoff_row(&tx, id)?.ok_or_else(|| SessionError::NotFound(format!("handoff {id}")))?;
        tx.commit()?;
        Ok(row)
    }

    /// One handoff by id.
    pub fn handoff(&self, id: i64) -> Result<Option<HandoffRecord>, SessionError> {
        handoff_row(&self.connection.lock(), id)
    }

    /// Every handoff of a conversation, oldest first. Previous handoffs are
    /// never overwritten.
    pub fn handoffs(&self, conversation_id: &str) -> Result<Vec<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {HANDOFF_COLUMNS}, h.summary FROM switches h WHERE h.chat_id = ?1
             ORDER BY h.id"
        ))?;
        all(statement.query_map(params![conversation_id], handoff_from_row)?)
    }

    /// The newest handoff row of a conversation, whatever its state.
    pub fn latest_handoff(
        &self,
        conversation_id: &str,
    ) -> Result<Option<HandoffRecord>, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(&format!(
                "SELECT {HANDOFF_COLUMNS}, h.summary FROM switches h WHERE h.chat_id = ?1
                 ORDER BY h.id DESC LIMIT 1"
            ))?
            .query_row(params![conversation_id], handoff_from_row)
            .optional()?)
    }

    /// The newest completed handoff whose summary has not been delivered
    /// with a user message yet. Earlier undelivered handoffs are superseded
    /// by newer ones and are kept only as history.
    pub fn undelivered_handoff(
        &self,
        conversation_id: &str,
    ) -> Result<Option<HandoffRecord>, SessionError> {
        Ok(self.latest_handoff(conversation_id)?.filter(|handoff| {
            handoff.state == crate::HandoffState::Completed && handoff.delivered_at.is_none()
        }))
    }

    /// The last message there was when the conversation moved into the session
    /// `native` of a provider: what comes after it was said there. 0 when it
    /// never moved into it.
    pub fn moved_in_after(
        &self,
        conversation_id: &str,
        provider: &str,
        native: &str,
    ) -> Result<i64, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(
                "SELECT COALESCE((SELECT position FROM messages WHERE id = h.last_message_id), 0)
                 FROM switches h JOIN chat_sessions s ON s.id = h.to_session_id
                 WHERE h.chat_id = ?1 AND h.state = 'completed'
                   AND s.provider = ?2 AND s.native_id = ?3
                 ORDER BY h.id DESC LIMIT 1",
            )?
            .query_row(params![conversation_id, provider, native], |row| row.get(0))
            .optional()?
            .unwrap_or(0))
    }

    /// Finishes a preparing handoff: stores its summary, marks it completed
    /// and has the conversation go on in the destination's session. Fails
    /// cleanly if the handoff was cancelled or already finished.
    pub fn finalize_handoff(&self, finalize: HandoffFinalize) -> Result<bool, SessionError> {
        let chat = finalize.conversation_id.as_str();
        let now = ms(finalize.now);
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE switches SET state = 'completed', summary = ?1, ended_at = ?2, error = NULL
             WHERE id = ?3 AND chat_id = ?4 AND state = 'preparing'",
            params![finalize.summary, now, finalize.handoff_id, chat],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        if let Some(checkout) = finalize.checkout_id {
            tx.execute(
                "UPDATE chats SET checkout_id = ?1 WHERE id = ?2",
                params![checkout, chat],
            )?;
            // They keep their names: they are still this chat's.
            tx.execute(
                "UPDATE chat_sessions SET left_behind = 1 WHERE chat_id = ?1",
                params![chat],
            )?;
        }
        let new_id = || self.new_id();
        let session = session_named(
            &tx,
            chat,
            &finalize.to_provider,
            &finalize.native_session_id,
            finalize.now,
            new_id,
        )?;
        let switched = tx.execute(
            "UPDATE chats SET active_session_id = ?1, updated_at = ?2
             WHERE id = ?3 AND status <> 'trashed'",
            params![session, now, chat],
        )?;
        if switched == 0 {
            return Ok(false);
        }
        let model = model_columns(finalize.model.as_ref());
        tx.execute(
            "UPDATE chat_sessions SET
                mode = COALESCE(?1, mode), permission = COALESCE(?2, permission), effort = ?3,
                model_provider = COALESCE(?4, model_provider),
                model_id = COALESCE(?5, model_id),
                model_name = COALESCE(?6, model_name),
                used_at = ?7
             WHERE id = ?8",
            params![
                finalize.agent,
                finalize.permission,
                finalize.effort,
                model.0,
                model.1,
                model.2,
                now,
                session
            ],
        )?;
        tx.execute(
            "UPDATE switches SET to_session_id = ?1 WHERE id = ?2",
            params![session, finalize.handoff_id],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Marks a preparing handoff failed with its error.
    pub fn fail_handoff(&self, id: i64, error: &str, now: i64) -> Result<bool, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE switches SET state = 'failed', error = ?1, ended_at = ?2
             WHERE id = ?3 AND state = 'preparing'",
            params![error, ms(now), id],
        )?;
        Ok(changed > 0)
    }

    /// Marks every preparing handoff failed with `error`. Used at startup:
    /// a handoff that was preparing when openAE closed can never finish.
    pub fn fail_stale_handoffs(&self, error: &str, now: i64) -> Result<usize, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE switches SET state = 'failed', error = ?1, ended_at = ?2
             WHERE state = 'preparing'",
            params![error, ms(now)],
        )?;
        Ok(changed)
    }

    /// Cancels a preparing handoff.
    pub fn cancel_handoff(&self, id: i64, now: i64) -> Result<bool, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE switches SET state = 'cancelled', ended_at = ?1
             WHERE id = ?2 AND state = 'preparing'",
            params![ms(now), id],
        )?;
        Ok(changed > 0)
    }

    /// Records that a completed handoff's summary was delivered with a user
    /// message. Only the first delivery is recorded.
    pub fn mark_handoff_delivered(&self, id: i64, now: i64) -> Result<bool, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE switches SET delivered_at = ?1
             WHERE id = ?2 AND state = 'completed' AND delivered_at IS NULL",
            params![ms(now), id],
        )?;
        Ok(changed > 0)
    }
}
