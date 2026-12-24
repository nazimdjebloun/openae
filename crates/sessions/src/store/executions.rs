//! Turns and the background work they started.

use rusqlite::{OptionalExtension, params};

use super::participations::{session_named, session_of};
use super::rows::{
    ACTIVITY_COLUMNS, ActivityDetails, EXECUTION_COLUMNS, activity_from_row, all,
    execution_from_row, ms,
};
use super::{SessionError, SessionStore};
use crate::model::{ActivityRecord, ExecutionRecord};

/// How many ended activities a conversation keeps.
const KEPT_ACTIVITIES: i64 = 250;

impl SessionStore {
    /// Stores a turn as it is now, whether or not it was stored before, and
    /// what it runs with when it wasn't. A stored turn that has ended stays as
    /// it ended.
    pub fn save_execution(&self, execution: &ExecutionRecord) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let (chat, provider) = (&execution.conversation_id, &execution.provider_id);
        let (now, new_id) = (execution.created_at, || self.new_id());
        let session = match &execution.native_session_id {
            Some(native) => session_named(&tx, chat, provider, native, now, new_id)?,
            None => session_of(&tx, chat, provider, now, new_id)?,
        };
        tx.prepare_cached(
            "INSERT INTO turns
                (id, chat_id, session_id, state, error, created_at, started_at, ended_at,
                 mode, effort, model_provider, model_id)
             SELECT ?1, ?2, id, ?4, ?5, ?6, ?7, ?8, mode, effort, model_provider, model_id
             FROM chat_sessions WHERE id = ?3
             ON CONFLICT (id) DO UPDATE SET
                session_id = excluded.session_id,
                state = excluded.state,
                error = excluded.error,
                started_at = excluded.started_at,
                ended_at = excluded.ended_at
             WHERE state IN ('queued', 'running', 'waiting_input')",
        )?
        .execute(params![
            execution.id,
            chat,
            session,
            execution.state.as_str(),
            execution.error,
            ms(execution.created_at),
            execution.started_at.map(ms),
            execution.finished_at.map(ms),
        ])?;
        tx.commit()?;
        Ok(())
    }

    /// Marks every in-flight execution as interrupted. Used at startup: a
    /// turn that was running when openAE closed cannot keep the conversation
    /// blocked, while its start/finish timestamps stay in history.
    pub fn interrupt_stale_executions(&self, error: &str, now: i64) -> Result<usize, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE turns SET state = 'interrupted', ended_at = ?1, error = COALESCE(error, ?2)
             WHERE state IN ('queued', 'running', 'waiting_input')",
            params![ms(now), error],
        )?;
        Ok(changed)
    }

    /// Inserts or replaces one activity snapshot for a conversation. The
    /// oldest that ended make room for a new one.
    pub fn upsert_activity(
        &self,
        conversation_id: &str,
        activity: &ActivityRecord,
    ) -> Result<(), SessionError> {
        let details = serde_json::to_string(&ActivityDetails::from(activity))
            .map_err(std::io::Error::from)?;
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let given = params![
            conversation_id,
            activity.id,
            activity.provider_id,
            activity.kind,
            activity.status,
            activity.native_id,
            activity.parent_id,
            activity.title,
            activity.started_at_ms,
            activity.completed_at_ms,
            ms(activity.updated_at),
            activity.output,
            details,
        ];
        let known = tx
            .prepare_cached(
                "UPDATE activities SET
                    provider = ?3, kind = ?4, status = ?5, native_id = ?6, parent_id = ?7,
                    title = ?8, started_at = ?9, ended_at = ?10, updated_at = ?11,
                    output = ?12, details = ?13
                 WHERE chat_id = ?1 AND id = ?2",
            )?
            .execute(given)?;
        if known == 0 {
            tx.prepare_cached(
                "INSERT INTO activities
                    (chat_id, id, provider, kind, status, native_id, parent_id, title,
                     started_at, ended_at, updated_at, output, details)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?
            .execute(given)?;
            tx.prepare_cached(
                "DELETE FROM activities WHERE chat_id = ?1 AND id IN (
                    SELECT id FROM activities
                    WHERE chat_id = ?1
                      AND status NOT IN ('queued', 'starting', 'running', 'waiting')
                    ORDER BY COALESCE(ended_at, started_at, updated_at) DESC, id
                    LIMIT -1 OFFSET ?2)",
            )?
            .execute(params![conversation_id, KEPT_ACTIVITIES])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every activity snapshot of a conversation, oldest start first
    /// (undated last-reported rows keep insertion order after dated ones
    /// within their start group).
    pub fn activities(&self, conversation_id: &str) -> Result<Vec<ActivityRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {ACTIVITY_COLUMNS} FROM activities
             WHERE chat_id = ?1
             ORDER BY started_at IS NULL, started_at, updated_at, id"
        ))?;
        all(statement.query_map(params![conversation_id], activity_from_row)?)
    }

    /// Stores that a turn openAE closed on was finished by its provider all
    /// the same, at `finished_at`.
    pub fn finish_cut_off_execution(
        &self,
        id: i64,
        finished_at: i64,
    ) -> Result<bool, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE turns SET state = 'completed', error = NULL, ended_at = ?1
             WHERE id = ?2 AND state = 'interrupted' AND error = ?3",
            params![ms(finished_at), id, super::CLOSED_DURING_TURN],
        )?;
        Ok(changed > 0)
    }

    /// Marks every still-active activity as interrupted. Used when a
    /// database file is opened by a new process lifetime and when the
    /// app layer reloads snapshots: a reloaded entry must never read as
    /// running until the provider reports it again.
    pub fn interrupt_stale_activities(&self, now: i64) -> Result<usize, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE activities SET status = 'interrupted', updated_at = ?1
             WHERE status IN ('queued', 'starting', 'running', 'waiting')",
            params![ms(now)],
        )?;
        Ok(changed)
    }

    /// One execution by id.
    pub fn execution(&self, id: i64) -> Result<Option<ExecutionRecord>, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(&format!(
                "SELECT {EXECUTION_COLUMNS}
                 FROM turns t JOIN chat_sessions s ON s.id = t.session_id WHERE t.id = ?1"
            ))?
            .query_row(params![id], execution_from_row)
            .optional()?)
    }

    /// The newest execution of a conversation, active or finished.
    pub fn latest_execution(
        &self,
        conversation_id: &str,
    ) -> Result<Option<ExecutionRecord>, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(&format!(
                "SELECT {EXECUTION_COLUMNS}
                 FROM turns t JOIN chat_sessions s ON s.id = t.session_id
                 WHERE t.chat_id = ?1 ORDER BY t.id DESC LIMIT 1"
            ))?
            .query_row(params![conversation_id], execution_from_row)
            .optional()?)
    }
}
