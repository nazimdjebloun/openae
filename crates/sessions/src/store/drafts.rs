//! Messages that were typed and not sent, and chats nothing was ever sent in.

use std::collections::HashSet;

use rusqlite::params;

use super::conversations::insert_conversation;
use super::rows::conversation_row;
use super::{SessionError, SessionStore};
use crate::model::{ConversationRecord, DraftRecord};

/// Holds for a conversation nothing was ever sent in. One that was adopted
/// from a provider has its history there.
const NEVER_SENT: &str = "adopted = 0
    AND NOT EXISTS (SELECT 1 FROM messages WHERE chat_id = chats.id)
    AND NOT EXISTS (SELECT 1 FROM turns WHERE chat_id = chats.id)
    AND NOT EXISTS (SELECT 1 FROM switches WHERE chat_id = chats.id)";

impl SessionStore {
    /// Keeps an unsent message, in place of the one its conversation had.
    /// Does nothing when the conversation is gone.
    pub fn save_draft(&self, draft: &DraftRecord, now: i64) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached(
                "INSERT INTO drafts (chat_id, text, files, updated_at)
                 SELECT id, ?2, ?3, ?4 FROM chats WHERE id = ?1
                 ON CONFLICT (chat_id) DO UPDATE SET
                    text = excluded.text, files = excluded.files, updated_at = excluded.updated_at",
            )?
            .execute(params![
                draft.conversation_id,
                draft.text,
                draft.files_json,
                super::rows::ms(now)
            ])?;
        Ok(())
    }

    /// Forgets a conversation's unsent message.
    pub fn delete_draft(&self, conversation_id: &str) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached("DELETE FROM drafts WHERE chat_id = ?1")?
            .execute(params![conversation_id])?;
        Ok(())
    }

    /// The unsent messages of every conversation of a project.
    pub fn drafts_for_project(&self, project: &str) -> Result<Vec<DraftRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(
            "SELECT d.chat_id, d.text, d.files
             FROM drafts d JOIN chats c ON c.id = d.chat_id WHERE c.project_id = ?1",
        )?;
        let rows = statement.query_map(params![project], |row| {
            Ok(DraftRecord {
                conversation_id: row.get(0)?,
                text: row.get(1)?,
                files_json: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The conversations outside the trash that have an unsent message, each
    /// with its project.
    pub fn chats_with_drafts(&self) -> Result<Vec<(String, String)>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(
            "SELECT c.id, c.project_id
             FROM drafts d JOIN chats c ON c.id = d.chat_id WHERE c.status <> 'trashed'",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The conversations of a project nothing was ever sent in.
    pub fn never_sent_for_project(&self, project: &str) -> Result<HashSet<String>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT id FROM chats WHERE project_id = ?1 AND {NEVER_SENT}"
        ))?;
        let rows = statement.query_map(params![project], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether nothing was ever sent in a conversation.
    pub fn never_sent(&self, id: &str) -> Result<bool, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(&format!(
                "SELECT 1 FROM chats WHERE id = ?1 AND {NEVER_SENT}"
            ))?
            .exists(params![id])?)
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
        let record = conversation_row(&tx, id)?;
        let gone = tx.execute(
            &format!("DELETE FROM chats WHERE id = ?1 AND status <> 'trashed' AND {NEVER_SENT}"),
            params![id],
        )?;
        tx.commit()?;
        Ok(record.filter(|_| gone > 0))
    }

    /// Removes those of `ids` that hold nothing at all: nothing sent, nothing
    /// typed, no name of their own. Returns how many went.
    pub fn discard_empty(&self, ids: &[String]) -> Result<usize, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let mut gone = 0;
        for id in ids {
            gone += tx
                .prepare_cached(&format!(
                    "DELETE FROM chats
                     WHERE id = ?1 AND status <> 'trashed' AND title_locked = 0 AND {NEVER_SENT}
                       AND NOT EXISTS (SELECT 1 FROM drafts WHERE chat_id = chats.id)"
                ))?
                .execute(params![id])?;
        }
        tx.commit()?;
        Ok(gone)
    }

    /// Puts a discarded conversation back the way it was.
    pub fn put_back_conversation(&self, record: &ConversationRecord) -> Result<(), SessionError> {
        let session = self.new_id();
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        insert_conversation(&tx, record, session)?;
        tx.commit()?;
        Ok(())
    }
}
