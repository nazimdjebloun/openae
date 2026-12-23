//! Turns and the background work they started.

use rusqlite::{OptionalExtension, params};

use super::rows::{
    ACTIVITY_COLUMNS, EXECUTION_COLUMNS, activity_from_row, execution_from_row, execution_row,
};
use super::{SessionError, SessionStore};
use crate::model::{ActivityRecord, ExecutionRecord};

impl SessionStore {
    /// Stores a turn as it is now, whether or not it was stored before. A
    /// stored turn that has ended stays as it ended.
    pub fn save_execution(&self, execution: &ExecutionRecord) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached(&format!(
                "INSERT INTO executions ({EXECUTION_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (id) DO UPDATE SET
                    native_session_id = excluded.native_session_id,
                    state = excluded.state,
                    started_at = excluded.started_at,
                    finished_at = excluded.finished_at,
                    error = excluded.error,
                    updated_at = excluded.updated_at
                 WHERE state IN ('queued', 'running', 'waiting_input')"
            ))?
            .execute(params![
                execution.id,
                execution.conversation_id,
                execution.provider_id,
                execution.native_session_id,
                execution.state.as_str(),
                execution.started_at,
                execution.finished_at,
                execution.error,
                execution.created_at,
                execution.updated_at,
            ])?;
        Ok(())
    }

    /// Marks every in-flight execution as interrupted. Used at startup: a
    /// turn that was running when openAE closed cannot keep the conversation
    /// blocked, while its start/finish timestamps stay in history.
    pub fn interrupt_stale_executions(&self, error: &str, now: i64) -> Result<usize, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE executions SET state = 'interrupted', finished_at = ?1, updated_at = ?1,
                error = COALESCE(error, ?2)
             WHERE state IN ('queued', 'running', 'waiting_input')",
            params![now, error],
        )?;
        Ok(changed)
    }

    /// Inserts or replaces one activity snapshot for a conversation.
    pub fn upsert_activity(
        &self,
        conversation_id: &str,
        activity: &ActivityRecord,
    ) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "INSERT INTO activities (
                conversation_id, activity_id, provider_id, kind, confidence, scope,
                native_id, parent_id, title, description, prompt, agent_type, model,
                model_reported, status, started_at_ms, completed_at_ms, progress_json,
                output, tools_json, error, exit_code, url, port, pid, cwd, command,
                resources, can_stop, stop_handle, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28,
                ?29, ?30, ?31
             )
             ON CONFLICT (conversation_id, activity_id) DO UPDATE SET
                provider_id = excluded.provider_id,
                kind = excluded.kind,
                confidence = excluded.confidence,
                scope = excluded.scope,
                native_id = excluded.native_id,
                parent_id = excluded.parent_id,
                title = excluded.title,
                description = excluded.description,
                prompt = excluded.prompt,
                agent_type = excluded.agent_type,
                model = excluded.model,
                model_reported = excluded.model_reported,
                status = excluded.status,
                started_at_ms = excluded.started_at_ms,
                completed_at_ms = excluded.completed_at_ms,
                progress_json = excluded.progress_json,
                output = excluded.output,
                tools_json = excluded.tools_json,
                error = excluded.error,
                exit_code = excluded.exit_code,
                url = excluded.url,
                port = excluded.port,
                pid = excluded.pid,
                cwd = excluded.cwd,
                command = excluded.command,
                resources = excluded.resources,
                can_stop = excluded.can_stop,
                stop_handle = excluded.stop_handle,
                updated_at = excluded.updated_at",
            params![
                conversation_id,
                activity.id,
                activity.provider_id,
                activity.kind,
                activity.confidence,
                activity.scope,
                activity.native_id,
                activity.parent_id,
                activity.title,
                activity.description,
                activity.prompt,
                activity.agent_type,
                activity.model,
                i64::from(activity.model_reported),
                activity.status,
                activity.started_at_ms,
                activity.completed_at_ms,
                activity.progress_json,
                activity.output,
                activity.tools_json,
                activity.error,
                activity.exit_code,
                activity.url,
                activity.port,
                activity.pid,
                activity.cwd,
                activity.command,
                activity.resources,
                i64::from(activity.can_stop),
                activity.stop_handle,
                activity.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Every activity snapshot of a conversation, oldest start first
    /// (undated last-reported rows keep insertion order after dated ones
    /// within their start group).
    pub fn activities(&self, conversation_id: &str) -> Result<Vec<ActivityRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare(&format!(
            "SELECT {ACTIVITY_COLUMNS} FROM activities
             WHERE conversation_id = ?1
             ORDER BY started_at_ms IS NULL, started_at_ms ASC, updated_at ASC, activity_id ASC"
        ))?;
        let rows = statement.query_map(params![conversation_id], activity_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Stores that a turn openAE closed on was finished by its provider all
    /// the same, at `finished_at`.
    pub fn finish_cut_off_execution(
        &self,
        id: i64,
        finished_at: i64,
    ) -> Result<bool, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE executions
             SET state = 'completed', error = NULL, finished_at = ?1, updated_at = ?1
             WHERE id = ?2 AND state = 'interrupted' AND error = ?3",
            params![finished_at, id, super::CLOSED_DURING_TURN],
        )?;
        Ok(changed > 0)
    }

    /// Marks every still-active activity as interrupted. Used when a
    /// database file is opened by a new process lifetime and when the
    /// app layer reloads snapshots: a reloaded entry must never read as
    /// running until the provider reports it again.
    pub fn interrupt_stale_activities(&self, now: i64) -> Result<usize, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE activities SET status = 'interrupted', updated_at = ?1
             WHERE status IN ('queued', 'starting', 'running', 'waiting')",
            params![now],
        )?;
        Ok(changed)
    }

    /// One execution by id.
    pub fn execution(&self, id: i64) -> Result<Option<ExecutionRecord>, SessionError> {
        let connection = self.connection.lock();
        execution_row(&connection, id)
    }

    /// Every execution of a conversation, oldest first.
    pub fn executions(&self, conversation_id: &str) -> Result<Vec<ExecutionRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare(&format!(
            "SELECT {EXECUTION_COLUMNS} FROM executions
             WHERE conversation_id = ?1 ORDER BY id ASC"
        ))?;
        let rows = statement.query_map(params![conversation_id], execution_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The newest still-active execution of a conversation, when any.
    pub fn active_execution(
        &self,
        conversation_id: &str,
    ) -> Result<Option<ExecutionRecord>, SessionError> {
        let connection = self.connection.lock();
        let row = connection
            .query_row(
                &format!(
                    "SELECT {EXECUTION_COLUMNS} FROM executions
                     WHERE conversation_id = ?1
                       AND state IN ('queued', 'running', 'waiting_input')
                     ORDER BY id DESC LIMIT 1"
                ),
                params![conversation_id],
                execution_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// The newest execution of a conversation, active or finished.
    pub fn latest_execution(
        &self,
        conversation_id: &str,
    ) -> Result<Option<ExecutionRecord>, SessionError> {
        let connection = self.connection.lock();
        let row = connection
            .prepare_cached(&format!(
                "SELECT {EXECUTION_COLUMNS} FROM executions
                 WHERE conversation_id = ?1 ORDER BY id DESC LIMIT 1"
            ))?
            .query_row(params![conversation_id], execution_from_row)
            .optional()?;
        Ok(row)
    }
}
