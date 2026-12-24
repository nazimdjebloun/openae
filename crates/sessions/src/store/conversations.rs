//! Conversation rows: their identity, settings and list state.

use rusqlite::params;

use super::rows::{
    CONVERSATION_COLUMNS, PARTICIPATION_COLUMNS, conversation_from_row, conversation_row,
    execution_from_row, handoff_from_row, participation_from_row,
};
use super::{SessionError, SessionStore};
use crate::model::{
    ConversationRecord, ExecutionRecord, HandoffRecord, ModelSpec, NewConversation,
    ProviderParticipation,
};

/// The newest execution of every conversation of a project. Each is looked up
/// on its own: grouping the table would read every project's.
pub(super) const LATEST_EXECUTIONS: &str =
    "SELECT e.id, e.conversation_id, e.provider_id, e.native_session_id, e.state,
            e.started_at, e.finished_at, e.error, e.created_at, e.updated_at
     FROM conversations c
     JOIN executions e ON e.id =
         (SELECT MAX(id) FROM executions WHERE conversation_id = c.id)
     WHERE c.project_root = ?1";

/// The newest handoff of every conversation of a project, looked up the same
/// way.
pub(super) const LATEST_HANDOFFS: &str =
    "SELECT h.id, h.conversation_id, h.from_provider, h.to_provider, h.state, h.summary,
            h.summary_version, h.context_from_seq, h.context_to_seq, h.destination_limit,
            h.from_native_session_id, h.to_native_session_id, h.error, h.delivered_at,
            h.created_at, h.completed_at
     FROM conversations c
     JOIN handoffs h ON h.id =
         (SELECT MAX(id) FROM handoffs WHERE conversation_id = c.id)
     WHERE c.project_root = ?1";

impl SessionStore {
    /// Creates one openAE conversation and, when a native session is already
    /// known, its first provider participation.
    pub fn create_conversation(
        &self,
        conversation: NewConversation,
    ) -> Result<ConversationRecord, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        tx.execute(
            "INSERT INTO conversations (
                id, project_root, title, title_locked, active_provider,
                active_native_session_id, agent, model_provider_id, model_id, model_name,
                external_origin, created_at, updated_at, last_activity_at
             ) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?11)",
            params![
                conversation.id,
                conversation.project_root,
                conversation.title,
                conversation.active_provider,
                conversation.active_native_session_id,
                conversation.agent,
                conversation
                    .model
                    .as_ref()
                    .map(|model| model.provider_id.clone()),
                conversation
                    .model
                    .as_ref()
                    .map(|model| model.model_id.clone()),
                conversation.model.as_ref().map(|model| model.name.clone()),
                conversation.external_origin,
                conversation.created_at,
            ],
        )?;
        if let Some(native_session_id) = &conversation.active_native_session_id {
            tx.execute(
                "INSERT INTO provider_participations (
                    conversation_id, provider_id, native_session_id, agent,
                    model_provider_id, model_id, model_name, first_used_at, last_used_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![
                    conversation.id,
                    conversation.active_provider,
                    native_session_id,
                    conversation.agent,
                    conversation
                        .model
                        .as_ref()
                        .map(|model| model.provider_id.clone()),
                    conversation
                        .model
                        .as_ref()
                        .map(|model| model.model_id.clone()),
                    conversation.model.as_ref().map(|model| model.name.clone()),
                    conversation.created_at,
                ],
            )?;
        }
        let record = conversation_row(&tx, &conversation.id)?
            .ok_or_else(|| SessionError::NotFound(conversation.id.clone()))?;
        tx.commit()?;
        Ok(record)
    }

    /// One conversation by openAE id, whether active, archived or trashed.
    pub fn conversation(&self, id: &str) -> Result<Option<ConversationRecord>, SessionError> {
        let connection = self.connection.lock();
        conversation_row(&connection, id)
    }

    /// Every conversation of `project_root` (archived and trashed included),
    /// newest activity first.
    pub fn conversations_for_project(
        &self,
        project_root: &str,
    ) -> Result<Vec<ConversationRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {CONVERSATION_COLUMNS} FROM conversations
             WHERE project_root = ?1
             ORDER BY last_activity_at DESC, created_at DESC, rowid DESC"
        ))?;
        let rows = statement.query_map(params![project_root], conversation_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Every provider participation of every conversation of `project_root`.
    /// One query for the whole session list, grouped by conversation id in
    /// memory.
    pub fn participations_for_project(
        &self,
        project_root: &str,
    ) -> Result<Vec<ProviderParticipation>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {PARTICIPATION_COLUMNS} FROM provider_participations
             WHERE conversation_id IN (SELECT id FROM conversations WHERE project_root = ?1)
             ORDER BY first_used_at ASC, rowid ASC"
        ))?;
        let rows = statement.query_map(params![project_root], participation_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The newest execution of every conversation of `project_root`.
    pub fn latest_executions_for_project(
        &self,
        project_root: &str,
    ) -> Result<Vec<ExecutionRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(LATEST_EXECUTIONS)?;
        let rows = statement.query_map(params![project_root], execution_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The newest handoff of every conversation of `project_root`.
    pub fn latest_handoffs_for_project(
        &self,
        project_root: &str,
    ) -> Result<Vec<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(LATEST_HANDOFFS)?;
        let rows = statement.query_map(params![project_root], handoff_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Renames a conversation and locks the title against later automatic
    /// title updates.
    pub fn rename_conversation(
        &self,
        id: &str,
        title: &str,
        now: i64,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE conversations SET title = ?1, title_locked = 1, updated_at = ?2 WHERE id = ?3",
            params![title, now, id],
        )?;
        Ok(changed > 0)
    }

    /// Applies a provider-reported title while the user has not renamed the
    /// conversation.
    pub fn auto_title_conversation(
        &self,
        id: &str,
        title: &str,
        now: i64,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE conversations SET title = ?1, updated_at = ?2
             WHERE id = ?3 AND title_locked = 0 AND title <> ?1",
            params![title, now, id],
        )?;
        Ok(changed > 0)
    }

    /// Marks real conversation activity (a message, a finished turn).
    pub fn touch_conversation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE conversations SET updated_at = ?1, last_activity_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Stores the active provider's model and updates that provider's
    /// participation.
    pub fn set_conversation_model(
        &self,
        id: &str,
        model: Option<&ModelSpec>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE conversations SET
                model_provider_id = ?1, model_id = ?2, model_name = ?3, updated_at = ?4
             WHERE id = ?5",
            params![
                model.map(|model| model.provider_id.as_str()),
                model.map(|model| model.model_id.as_str()),
                model.map(|model| model.name.as_str()),
                now,
                id
            ],
        )?;
        if changed > 0 {
            tx.execute(
                "UPDATE provider_participations SET
                    model_provider_id = ?1, model_id = ?2, model_name = ?3, last_used_at = ?4
                 WHERE conversation_id = ?5
                   AND provider_id = (SELECT active_provider FROM conversations WHERE id = ?5)",
                params![
                    model.map(|model| model.provider_id.as_str()),
                    model.map(|model| model.model_id.as_str()),
                    model.map(|model| model.name.as_str()),
                    now,
                    id
                ],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Stores the active provider's agent mode.
    pub fn set_conversation_agent(
        &self,
        id: &str,
        agent: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.set_provider_choice(id, "agent", agent, now)
    }

    /// Stores the active provider's reasoning effort; `None` for the
    /// model's default.
    pub fn set_conversation_effort(
        &self,
        id: &str,
        effort: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.set_provider_choice(id, "effort", effort, now)
    }

    /// Writes one column both the conversation and its active provider's
    /// participation have.
    fn set_provider_choice(
        &self,
        id: &str,
        column: &'static str,
        value: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx.execute(
            &format!("UPDATE conversations SET {column} = ?1, updated_at = ?2 WHERE id = ?3"),
            params![value, now, id],
        )?;
        if changed > 0 {
            tx.execute(
                &format!(
                    "UPDATE provider_participations SET {column} = ?1, last_used_at = ?2
                     WHERE conversation_id = ?3
                       AND provider_id = (SELECT active_provider FROM conversations WHERE id = ?3)"
                ),
                params![value, now, id],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Remembers that the user has seen how the conversation's turns up to
    /// `execution_id` ended.
    pub fn mark_seen(&self, id: &str, execution_id: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE conversations SET seen_execution_id = ?1
             WHERE id = ?2 AND COALESCE(seen_execution_id, 0) < ?1",
            params![execution_id, id],
        )?;
        Ok(changed > 0)
    }

    /// Snoozes a conversation: `Some(0)` indefinitely, `Some(ts)` until that
    /// Unix second, `None` clears the snooze. Snoozing clears an archive.
    pub fn set_snoozed(
        &self,
        id: &str,
        snoozed_until: Option<i64>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = if snoozed_until.is_some() {
            connection.execute(
                "UPDATE conversations SET snoozed_until = ?1, archived_at = NULL, done_at = NULL, updated_at = ?2
                 WHERE id = ?3 AND deleted_at IS NULL",
                params![snoozed_until, now, id],
            )?
        } else {
            connection.execute(
                "UPDATE conversations SET snoozed_until = NULL, updated_at = ?1
                 WHERE id = ?2",
                params![now, id],
            )?
        };
        Ok(changed > 0)
    }

    /// Archives or unarchives a conversation. Archiving clears a snooze.
    pub fn set_archived(&self, id: &str, archived: bool, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = if archived {
            connection.execute(
                "UPDATE conversations SET archived_at = ?1, snoozed_until = NULL, done_at = NULL, updated_at = ?1
                 WHERE id = ?2 AND deleted_at IS NULL",
                params![now, id],
            )?
        } else {
            connection.execute(
                "UPDATE conversations SET archived_at = NULL, updated_at = ?1
                 WHERE id = ?2 AND deleted_at IS NULL",
                params![now, id],
            )?
        };
        Ok(changed > 0)
    }

    /// Marks a conversation done or not done. Done is the user's "work
    /// accepted, start something else" state: separate from archived and
    /// trashed, kept with its history, and undoable. Marking done clears
    /// any snooze or archive.
    pub fn set_done(&self, id: &str, done: bool, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = if done {
            connection.execute(
                "UPDATE conversations SET done_at = ?1, snoozed_until = NULL, archived_at = NULL, updated_at = ?1
                 WHERE id = ?2 AND deleted_at IS NULL",
                params![now, id],
            )?
        } else {
            connection.execute(
                "UPDATE conversations SET done_at = NULL, updated_at = ?1
                 WHERE id = ?2 AND deleted_at IS NULL",
                params![now, id],
            )?
        };
        Ok(changed > 0)
    }

    /// Moves a conversation to trash (soft delete). Provider sessions are
    /// never touched.
    pub fn soft_delete_conversation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE conversations SET deleted_at = ?1, snoozed_until = NULL, archived_at = NULL, done_at = NULL,
                updated_at = ?1
             WHERE id = ?2 AND deleted_at IS NULL",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Restores a soft-deleted conversation from trash.
    pub fn restore_conversation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute(
            "UPDATE conversations SET deleted_at = NULL, updated_at = ?1
             WHERE id = ?2 AND deleted_at IS NOT NULL",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Permanently removes an openAE conversation and its rows. This never
    /// deletes anything on a provider: native sessions remain on the
    /// provider and may reappear through discovery.
    pub fn purge_conversation(&self, id: &str) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.execute("DELETE FROM conversations WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    /// Clears every timed snooze at or before `now` and returns the
    /// conversations that came back.
    pub fn expire_snoozes(&self, now: i64) -> Result<Vec<String>, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let ids: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT id FROM conversations
                 WHERE deleted_at IS NULL AND snoozed_until IS NOT NULL
                   AND snoozed_until > 0 AND snoozed_until <= ?1",
            )?;
            let rows = statement.query_map(params![now], |row| row.get::<_, String>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        };
        for id in &ids {
            tx.execute(
                "UPDATE conversations SET snoozed_until = NULL, updated_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }
}
