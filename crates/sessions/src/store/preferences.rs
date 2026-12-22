//! Small settings kept with the sessions.

use rusqlite::{OptionalExtension, params};

use super::{SESSION_FILTER_KEY, SessionError, SessionStore};
use crate::model::SessionFilter;

impl SessionStore {
    /// Reads a stored preference.
    pub fn preference(&self, key: &str) -> Result<Option<String>, SessionError> {
        let connection = self.connection.lock();
        let value = connection
            .query_row(
                "SELECT value FROM preferences WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    /// Writes a preference.
    pub fn set_preference(&self, key: &str, value: &str) -> Result<(), SessionError> {
        let connection = self.connection.lock();
        connection.execute(
            "INSERT INTO preferences (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// The persisted session list filter, defaulting to openAE sessions.
    pub fn session_filter(&self) -> Result<SessionFilter, SessionError> {
        Ok(self
            .preference(SESSION_FILTER_KEY)?
            .as_deref()
            .and_then(SessionFilter::parse)
            .unwrap_or_default())
    }

    /// Persists the session list filter.
    pub fn set_session_filter(&self, filter: SessionFilter) -> Result<(), SessionError> {
        self.set_preference(SESSION_FILTER_KEY, filter.as_str())
    }
}
