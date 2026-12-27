//! Conversation rows: their identity, settings and list state.

use rusqlite::{Connection, ToSql, params};

use super::rows::{
    CONVERSATIONS, EXECUTION_COLUMNS, HANDOFF_COLUMNS, PARTICIPATIONS, all, conversation_from_row,
    conversation_row, execution_from_row, handoff_from_row, ms, participation_from_row,
};
use super::{SessionError, SessionStore};
use crate::model::{
    ConversationRecord, ExecutionRecord, HandoffRecord, ModelSpec, NewConversation,
    ProviderParticipation,
};

/// The newest turn of every conversation of a project. Each is looked up on
/// its own: grouping the table would read every project's.
pub(super) fn latest_executions() -> String {
    format!(
        "SELECT {EXECUTION_COLUMNS}
         FROM chats c
         JOIN turns t ON t.id = (SELECT MAX(id) FROM turns WHERE chat_id = c.id)
         JOIN chat_sessions s ON s.id = t.session_id
         WHERE c.project_id = ?1"
    )
}

/// The newest handoff of every conversation of a project, looked up the same
/// way. Without what was handed over, which a list has no use for.
pub(super) fn latest_handoffs() -> String {
    format!(
        "SELECT {HANDOFF_COLUMNS}
         FROM chats c
         JOIN switches h ON h.id = (SELECT MAX(id) FROM switches WHERE chat_id = c.id)
         WHERE c.project_id = ?1"
    )
}

/// The conversations of a project, those with the newest activity first.
pub(super) fn conversations_of_project() -> String {
    format!(
        "{CONVERSATIONS} WHERE c.project_id = ?1
         ORDER BY c.active_at DESC, c.created_at DESC, c.rowid DESC"
    )
}

/// The providers of every conversation of a project.
pub(super) fn participations_of_project() -> String {
    format!(
        "{PARTICIPATIONS} AND s.chat_id IN (SELECT id FROM chats WHERE project_id = ?1)
         ORDER BY s.created_at, s.id"
    )
}

/// The model's three columns.
pub(super) fn model_columns(
    model: Option<&ModelSpec>,
) -> (Option<&str>, Option<&str>, Option<&str>) {
    (
        model.map(|model| model.provider_id.as_str()),
        model.map(|model| model.model_id.as_str()),
        model.map(|model| model.name.as_str()),
    )
}

/// Stores a conversation as `record` has it, and the session it goes on in as
/// `session`. The checkout 0 stands for the project's main one.
pub(super) fn insert_conversation(
    connection: &Connection,
    record: &ConversationRecord,
    session: i64,
) -> Result<(), SessionError> {
    let (status, status_at) = [
        ("trashed", record.deleted_at),
        ("archived", record.archived_at),
        ("done", record.done_at),
        ("snoozed", record.snoozed_until.map(|_| record.updated_at)),
    ]
    .into_iter()
    .find_map(|(status, at)| Some((status, Some(at?))))
    .unwrap_or(("open", None));
    let until = record
        .snoozed_until
        .filter(|until| status == "snoozed" && *until > 0);
    connection
        .prepare_cached(
            "INSERT INTO chats (
                id, project_id, checkout_id, title, title_locked, active_session_id, status,
                status_at, snoozed_until, adopted, seen_turn_id, created_at, updated_at, active_at
             ) VALUES (
                ?1, ?2,
                COALESCE(NULLIF(?3, 0),
                         (SELECT id FROM checkouts WHERE project_id = ?2 AND is_main = 1)),
                ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
             )",
        )?
        .execute(params![
            record.id,
            record.project_id,
            record.checkout_id,
            record.title,
            record.title_locked,
            session,
            status,
            status_at.map(ms),
            until.map(ms),
            record.adopted,
            record.seen_execution_id,
            ms(record.created_at),
            ms(record.updated_at),
            ms(record.last_activity_at),
        ])?;
    let model = model_columns(record.model.as_ref());
    connection
        .prepare_cached(
            "INSERT INTO chat_sessions (
                id, chat_id, provider, native_id, mode, permission, effort, model_provider,
                model_id, model_name, created_at, used_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        )?
        .execute(params![
            session,
            record.id,
            record.active_provider,
            record.active_native_session_id,
            record.agent,
            record.permission,
            record.effort,
            model.0,
            model.1,
            model.2,
            ms(record.created_at),
        ])?;
    Ok(())
}

impl SessionStore {
    /// Has a chat that nothing was said in yet work in another checkout of
    /// its project. `false` when it has started, or is gone.
    pub fn move_chat(&self, id: &str, checkout: i64) -> Result<bool, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE chats SET checkout_id = ?2
             WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM turns WHERE chat_id = ?1)",
            params![id, checkout],
        )?;
        if changed > 0 {
            // A session its agent made already belongs to the other folder.
            tx.execute(
                "UPDATE chat_sessions SET native_id = NULL, given_title = NULL WHERE chat_id = ?1",
                params![id],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Creates one openAE conversation in a project that is stored, with the
    /// session its agent has or is yet to make.
    pub fn create_conversation(
        &self,
        conversation: NewConversation,
    ) -> Result<ConversationRecord, SessionError> {
        let session = self.new_id();
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let id = conversation.id.clone();
        let record = ConversationRecord {
            id: conversation.id,
            project_id: conversation.project_id,
            project_root: String::new(),
            checkout_id: conversation.checkout_id.unwrap_or(0),
            folder: String::new(),
            title: conversation.title,
            title_locked: false,
            active_provider: conversation.active_provider,
            active_native_session_id: conversation.active_native_session_id,
            agent: conversation.agent,
            permission: conversation.permission,
            model: conversation.model,
            effort: None,
            seen_execution_id: None,
            snoozed_until: None,
            archived_at: None,
            done_at: None,
            deleted_at: None,
            adopted: conversation.adopted,
            delegated: false,
            created_at: conversation.created_at,
            updated_at: conversation.created_at,
            last_activity_at: conversation.created_at,
        };
        insert_conversation(&tx, &record, session)?;
        let record =
            conversation_row(&tx, &id)?.ok_or_else(|| SessionError::NotFound(id.clone()))?;
        tx.commit()?;
        Ok(record)
    }

    /// One conversation by openAE id, whether active, archived or trashed.
    pub fn conversation(&self, id: &str) -> Result<Option<ConversationRecord>, SessionError> {
        conversation_row(&self.connection.lock(), id)
    }

    /// Every conversation of a project, whichever checkout it works in
    /// (archived and trashed included), newest activity first.
    pub fn conversations_for_project(
        &self,
        project: &str,
    ) -> Result<Vec<ConversationRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&conversations_of_project())?;
        all(statement.query_map(params![project], conversation_from_row)?)
    }

    /// Every provider participation of every conversation of a project. One
    /// query for the whole session list, grouped by conversation id in
    /// memory.
    pub fn participations_for_project(
        &self,
        project: &str,
    ) -> Result<Vec<ProviderParticipation>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&participations_of_project())?;
        all(statement.query_map(params![project], participation_from_row)?)
    }

    /// The newest execution of every conversation of a project.
    pub fn latest_executions_for_project(
        &self,
        project: &str,
    ) -> Result<Vec<ExecutionRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&latest_executions())?;
        all(statement.query_map(params![project], execution_from_row)?)
    }

    /// The newest handoff of every conversation of a project, without their
    /// summaries.
    pub fn latest_handoffs_for_project(
        &self,
        project: &str,
    ) -> Result<Vec<HandoffRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&latest_handoffs())?;
        all(statement.query_map(params![project], handoff_from_row)?)
    }

    /// Runs a statement that changes at most one conversation and says
    /// whether it did.
    pub(super) fn change(
        &self,
        statement: &str,
        given: impl rusqlite::Params,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let changed = connection.prepare_cached(statement)?.execute(given)?;
        Ok(changed > 0)
    }

    /// Renames a conversation and locks the title against later automatic
    /// title updates.
    pub fn rename_conversation(
        &self,
        id: &str,
        title: &str,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.change(
            "UPDATE chats SET title = ?1, title_locked = 1, updated_at = ?2 WHERE id = ?3",
            params![title, ms(now), id],
        )
    }

    /// Applies a provider-reported title while the user has not renamed the
    /// conversation.
    pub fn auto_title_conversation(
        &self,
        id: &str,
        title: &str,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.change(
            "UPDATE chats SET title = ?1, updated_at = ?2
             WHERE id = ?3 AND title_locked = 0 AND title <> ?1",
            params![title, ms(now), id],
        )
    }

    /// Marks real conversation activity (a message, a finished turn).
    pub fn touch_conversation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        self.change(
            "UPDATE chats SET updated_at = ?1, active_at = ?1 WHERE id = ?2",
            params![ms(now), id],
        )
    }

    /// Changes the session a conversation goes on in. `set` has the time as
    /// its first parameter and the conversation as its second.
    fn change_active_session(
        &self,
        set: &str,
        id: &str,
        given: &[&dyn ToSql],
        now: i64,
    ) -> Result<bool, SessionError> {
        let now = ms(now);
        let given = [&[&now as &dyn ToSql, &id], given].concat();
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx
            .prepare_cached(&format!(
                "UPDATE chat_sessions SET {set}, used_at = ?1
                 WHERE id = (SELECT active_session_id FROM chats WHERE id = ?2)"
            ))?
            .execute(&given[..])?;
        tx.prepare_cached("UPDATE chats SET updated_at = ?1 WHERE id = ?2")?
            .execute(params![now, id])?;
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Stores the active provider's model.
    pub fn set_conversation_model(
        &self,
        id: &str,
        model: Option<&ModelSpec>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let model = model_columns(model);
        let set = "model_provider = ?3, model_id = ?4, model_name = ?5";
        self.change_active_session(set, id, &[&model.0, &model.1, &model.2], now)
    }

    /// Stores the active provider's agent mode.
    pub fn set_conversation_agent(
        &self,
        id: &str,
        agent: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.change_active_session("mode = ?3", id, &[&agent], now)
    }

    /// Stores the active provider's separate permission mode.
    pub fn set_conversation_permission(
        &self,
        id: &str,
        permission: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.change_active_session("permission = ?3", id, &[&permission], now)
    }

    /// Stores the active provider's reasoning effort; `None` for the
    /// model's default.
    pub fn set_conversation_effort(
        &self,
        id: &str,
        effort: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.change_active_session("effort = ?3", id, &[&effort], now)
    }

    /// Remembers that the user has seen how the conversation's turns up to
    /// `execution_id` ended.
    pub fn mark_seen(&self, id: &str, execution_id: i64) -> Result<bool, SessionError> {
        self.change(
            "UPDATE chats SET seen_turn_id = ?1
             WHERE id = ?2 AND COALESCE(seen_turn_id, 0) < ?1",
            params![execution_id, id],
        )
    }

    /// Puts a conversation that isn't in the trash away as `status`, in place
    /// of how it was put away before.
    fn put_away(
        &self,
        id: &str,
        status: &str,
        until: Option<i64>,
        now: i64,
    ) -> Result<bool, SessionError> {
        self.change(
            "UPDATE chats SET status = ?1, status_at = ?2, snoozed_until = ?3, updated_at = ?2
             WHERE id = ?4 AND status <> 'trashed'",
            params![status, ms(now), until.map(ms), id],
        )
    }

    /// Takes a conversation out of `status`. One that was put away some other
    /// way stays so.
    fn bring_back(&self, id: &str, status: &str, now: i64) -> Result<bool, SessionError> {
        self.change(
            "UPDATE chats SET status = 'open', status_at = NULL, snoozed_until = NULL,
                updated_at = ?1
             WHERE id = ?2 AND status = ?3",
            params![ms(now), id, status],
        )
    }

    /// Snoozes a conversation: `Some(0)` indefinitely, `Some(ts)` until that
    /// Unix second, `None` clears the snooze.
    pub fn set_snoozed(
        &self,
        id: &str,
        snoozed_until: Option<i64>,
        now: i64,
    ) -> Result<bool, SessionError> {
        match snoozed_until {
            Some(until) => self.put_away(id, "snoozed", Some(until).filter(|at| *at > 0), now),
            None => self.bring_back(id, "snoozed", now),
        }
    }

    /// Archives or unarchives a conversation.
    pub fn set_archived(&self, id: &str, archived: bool, now: i64) -> Result<bool, SessionError> {
        if archived {
            self.put_away(id, "archived", None, now)
        } else {
            self.bring_back(id, "archived", now)
        }
    }

    /// Marks a conversation done or not done. Done is the user's "work
    /// accepted, start something else" state: separate from archived and
    /// trashed, kept with its history, and undoable.
    pub fn set_done(&self, id: &str, done: bool, now: i64) -> Result<bool, SessionError> {
        if done {
            self.put_away(id, "done", None, now)
        } else {
            self.bring_back(id, "done", now)
        }
    }

    /// Moves a conversation to trash (soft delete). Provider sessions are
    /// never touched.
    pub fn soft_delete_conversation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        self.put_away(id, "trashed", None, now)
    }

    /// Restores a soft-deleted conversation from trash.
    pub fn restore_conversation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        self.bring_back(id, "trashed", now)
    }

    /// Clears every timed snooze at or before `now` and returns the
    /// conversations that came back.
    pub fn expire_snoozes(&self, now: i64) -> Result<Vec<String>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(
            "UPDATE chats SET status = 'open', status_at = NULL, snoozed_until = NULL,
                updated_at = ?1
             WHERE snoozed_until <= ?1 RETURNING id",
        )?;
        all(statement.query_map(params![ms(now)], |row| row.get(0))?)
    }
}
