//! Which chats the user let the agent of another one see.
//!
//! The user sends a chat's link in a message, and from then on that
//! conversation's agent may look at the linked one and write in it. It goes
//! one way, and stays until the user takes it back or either chat is gone.

use rusqlite::params;

use super::{SessionError, SessionStore};

impl SessionStore {
    /// Lets the agent of `conversation_id` see `linked_id`. Does nothing when
    /// either is gone.
    pub fn link_chat(
        &self,
        conversation_id: &str,
        linked_id: &str,
        now: i64,
    ) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "INSERT OR IGNORE INTO chat_links (conversation_id, linked_id, created_at)
             SELECT reader.id, linked.id, ?3
             FROM conversations AS reader, conversations AS linked
             WHERE reader.id = ?1 AND linked.id = ?2 AND reader.id <> linked.id",
            params![conversation_id, linked_id, now],
        )?;
        Ok(())
    }

    /// Takes that back.
    pub fn unlink_chat(&self, conversation_id: &str, linked_id: &str) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "DELETE FROM chat_links WHERE conversation_id = ?1 AND linked_id = ?2",
            params![conversation_id, linked_id],
        )?;
        Ok(())
    }

    /// The chats the agent of `conversation_id` may see besides its own.
    pub fn linked_chats(&self, conversation_id: &str) -> Result<Vec<String>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(
            "SELECT linked_id FROM chat_links WHERE conversation_id = ?1 ORDER BY created_at",
        )?;
        let rows = statement.query_map(params![conversation_id], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
