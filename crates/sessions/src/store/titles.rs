//! What openAE's chats are called in the agents' own lists.

use rusqlite::{OptionalExtension as _, params};

use super::{SessionError, SessionStore};
use crate::model::ChatTitles;

impl SessionStore {
    /// The titles of a chat openAE started and of the session it goes on in.
    /// `None` for one that began elsewhere, or that has no session yet.
    pub fn chat_titles(&self, chat: &str) -> Result<Option<ChatTitles>, SessionError> {
        let connection = self.connection.lock();
        let titles = connection
            .prepare_cached(
                "SELECT s.provider, s.native_id, c.title, c.title_locked, s.given_title, f.title
                 FROM chats c
                 JOIN chat_sessions s ON s.id = c.active_session_id
                 LEFT JOIN found_sessions f ON f.checkout_id = c.checkout_id
                      AND f.provider = s.provider AND f.native_id = s.native_id
                 WHERE c.id = ?1 AND c.adopted = 0 AND s.native_id IS NOT NULL",
            )?
            .query_row(params![chat], |row| {
                Ok(ChatTitles {
                    provider_id: row.get(0)?,
                    native_session_id: row.get(1)?,
                    title: row.get(2)?,
                    locked: row.get(3)?,
                    given: row.get(4)?,
                    found: row.get(5)?,
                })
            })
            .optional()?;
        Ok(titles)
    }

    /// Notes what an agent was told to call one of its sessions.
    pub fn note_given_title(
        &self,
        provider: &str,
        native: &str,
        title: &str,
    ) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "UPDATE chat_sessions SET given_title = ?3 WHERE provider = ?1 AND native_id = ?2",
            params![provider, native, title],
        )?;
        Ok(())
    }
}
