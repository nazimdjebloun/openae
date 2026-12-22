//! Turns and the background work they started.

use rusqlite::{OptionalExtension, params};

use super::rows::{
    ACTIVITY_COLUMNS, EXECUTION_COLUMNS, activity_from_row, execution_from_row, execution_row,
};
use super::{SessionError, SessionStore};
use crate::model::{ActivityRecord, ExecutionRecord, ExecutionState};

impl SessionStore {
    /// Creates one queued execution for a conversation.
    pub fn create_execution(
        &self,
        conversation_id: &str,
        provider_id: &str,
        native_session_id: Option<&str>,
        now: i64,
    ) -> Result<ExecutionRecord, SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "INSERT INTO executions (
                conversation_id, provider_id, native_session_id, state, created_at, updated_at
             ) VALUES (?1, ?2, ?3, 'queued', ?4, ?4)",
            params![conversation_id, provider_id, native_session_id, now],
        )?;
        let id = connection.last_insert_rowid();
        execution_row(&connection, id)?
            .ok_or_else(|| SessionError::NotFound(format!("execution {id}")))
    }

    /// Marks a queued or waiting execution as running, recording the start
    /// timestamp on first transition.
    pub fn mark_execution_running(
        &self,
        id: i64,
        native_session_id: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE executions SET
                state = 'running',
                started_at = COALESCE(started_at, ?1),
                native_session_id = COALESCE(?2, native_session_id),
                updated_at = ?1
             WHERE id = ?3 AND state IN ('queued', 'waiting_input')",
            params![now, native_session_id, id],
        )?;
        Ok(changed > 0)
    }

    /// Marks a running execution as waiting for permission or an answer.
    pub fn mark_execution_waiting(&self, id: i64, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE executions SET
                state = 'waiting_input',
                started_at = COALESCE(started_at, ?1),
                updated_at = ?1
             WHERE id = ?2 AND state IN ('queued', 'running')",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Moves a running execution back to running once input is provided.
    pub fn mark_execution_resumed(&self, id: i64, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE executions SET state = 'running', updated_at = ?1
             WHERE id = ?2 AND state = 'waiting_input'",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Finishes an active execution with a terminal state.
    pub fn finish_execution(
        &self,
        id: i64,
        state: ExecutionState,
        finished_at: i64,
        error: Option<&str>,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE executions SET state = ?1, finished_at = ?2, updated_at = ?2,
                error = COALESCE(?3, error)
             WHERE id = ?4 AND state IN ('queued', 'running', 'waiting_input')",
            params![state.as_str(), finished_at, error, id],
        )?;
        Ok(changed > 0)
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
