//! Messages that were typed and not sent, and chats nothing was ever sent in.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};

use super::rows::{CONVERSATION_COLUMNS, conversation_from_row};
use super::{SessionError, SessionStore};
use crate::model::{ConversationRecord, DraftRecord};

/// Holds for a conversation nothing was ever sent in. One that was adopted
/// from a provider has its history there.
const NEVER_SENT: &str = "external_origin IS NULL
    AND NOT EXISTS (SELECT 1 FROM canonical_messages WHERE conversation_id = conversations.id)
    AND NOT EXISTS (SELECT 1 FROM executions WHERE conversation_id = conversations.id)
    AND NOT EXISTS (SELECT 1 FROM handoffs WHERE conversation_id = conversations.id)";

impl SessionStore {
    /// Keeps an unsent message, in place of the one its conversation had.
    /// Does nothing when the conversation is gone.
    pub fn save_draft(&self, draft: &DraftRecord, now: i64) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "INSERT INTO drafts (conversation_id, text, files_json, updated_at)
             SELECT id, ?2, ?3, ?4 FROM conversations WHERE id = ?1
             ON CONFLICT (conversation_id) DO UPDATE SET
                text = excluded.text,
                files_json = excluded.files_json,
                updated_at = excluded.updated_at",
            params![draft.conversation_id, draft.text, draft.files_json, now],
        )?;
        Ok(())
    }

    /// Forgets a conversation's unsent message.
    pub fn delete_draft(&self, conversation_id: &str) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "DELETE FROM drafts WHERE conversation_id = ?1",
            params![conversation_id],
        )?;
        Ok(())
    }

    /// The unsent messages of every conversation of `project_root`.
    pub fn drafts_for_project(&self, project_root: &str) -> Result<Vec<DraftRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(
            "SELECT conversation_id, text, files_json FROM drafts
             JOIN conversations ON conversations.id = drafts.conversation_id
             WHERE project_root = ?1",
        )?;
        let rows = statement.query_map(params![project_root], |row| {
            Ok(DraftRecord {
                conversation_id: row.get(0)?,
                text: row.get(1)?,
                files_json: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The conversations of `project_root` nothing was ever sent in.
    pub fn never_sent_for_project(
        &self,
        project_root: &str,
    ) -> Result<HashSet<String>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT id FROM conversations WHERE project_root = ?1 AND {NEVER_SENT}"
        ))?;
        let rows = statement.query_map(params![project_root], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Removes a conversation nothing was ever sent in, with its unsent
    /// message, and returns it for [`Self::put_back_conversation`]. Any
    /// other is left alone: that has to go through the trash.
    pub fn discard_conversation(
        &self,
        id: &str,
    ) -> Result<Option<ConversationRecord>, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let record = tx
            .query_row(
                &format!(
                    "SELECT {CONVERSATION_COLUMNS} FROM conversations
                     WHERE id = ?1 AND deleted_at IS NULL AND {NEVER_SENT}"
                ),
                params![id],
                conversation_from_row,
            )
            .optional()?;
        if record.is_some() {
            tx.execute("DELETE FROM conversations WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(record)
    }

    /// Removes those of `ids` that hold nothing at all: nothing sent, nothing
    /// typed, no name of their own. Returns how many went.
    pub fn discard_empty(&self, ids: &[String]) -> Result<usize, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let mut gone = 0;
        for id in ids {
            gone += tx.execute(
                &format!(
                    "DELETE FROM conversations
                     WHERE id = ?1 AND deleted_at IS NULL AND title_locked = 0 AND {NEVER_SENT}
                       AND NOT EXISTS (SELECT 1 FROM drafts WHERE conversation_id = conversations.id)"
                ),
                params![id],
            )?;
        }
        tx.commit()?;
        Ok(gone)
    }

    /// Puts a discarded conversation back the way it was.
    pub fn put_back_conversation(&self, record: &ConversationRecord) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let model = record.model.as_ref();
        tx.execute(
            &format!(
                "INSERT INTO conversations ({CONVERSATION_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19, ?20)"
            ),
            params![
                record.id,
                record.project_root,
                record.title,
                record.title_locked,
                record.active_provider,
                record.active_native_session_id,
                record.agent,
                model.map(|model| &model.provider_id),
                model.map(|model| &model.model_id),
                model.map(|model| &model.name),
                record.snoozed_until,
                record.archived_at,
                record.deleted_at,
                record.external_origin,
                record.created_at,
                record.updated_at,
                record.last_activity_at,
                record.done_at,
                record.effort,
                record.seen_execution_id,
            ],
        )?;
        if let Some(native) = &record.active_native_session_id {
            tx.execute(
                "INSERT OR IGNORE INTO provider_participations (
                    conversation_id, provider_id, native_session_id, agent,
                    model_provider_id, model_id, model_name, first_used_at, last_used_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![
                    record.id,
                    record.active_provider,
                    native,
                    record.agent,
                    model.map(|model| &model.provider_id),
                    model.map(|model| &model.model_id),
                    model.map(|model| &model.name),
                    record.created_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
