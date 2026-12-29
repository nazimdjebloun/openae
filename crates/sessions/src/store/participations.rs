//! Which providers a conversation ran on, and with which sessions.

use rusqlite::{Connection, OptionalExtension, params};

use super::conversations::model_columns;
use super::rows::{PARTICIPATIONS, all, ms, participation_from_row};
use super::{SessionError, SessionStore};
use crate::model::{ModelSpec, ProviderParticipation};

/// The session something said by `provider` in a conversation belongs to: the
/// one it goes on in, or else the one used last. Makes one when it had none.
pub(super) fn session_of(
    connection: &Connection,
    conversation_id: &str,
    provider: &str,
    now: i64,
    new_id: impl FnOnce() -> i64,
) -> Result<i64, SessionError> {
    let found = connection
        .prepare_cached(
            "SELECT id FROM chat_sessions WHERE chat_id = ?1 AND provider = ?2
             ORDER BY id = (SELECT active_session_id FROM chats WHERE id = ?1) DESC,
                      used_at DESC, id DESC
             LIMIT 1",
        )?
        .query_row(params![conversation_id, provider], |row| row.get(0))
        .optional()?;
    match found {
        Some(session) => Ok(session),
        None => insert(connection, conversation_id, provider, None, now, new_id()),
    }
}

/// The session `native` of a conversation, as its provider calls it. That
/// name goes to the one that had none yet, or else to a new session: one that
/// was said something in keeps its own. One left behind in another folder
/// never got a name and never gets one.
pub(super) fn session_named(
    connection: &Connection,
    conversation_id: &str,
    provider: &str,
    native: &str,
    now: i64,
    new_id: impl FnOnce() -> i64,
) -> Result<i64, SessionError> {
    let found: Option<(i64, bool)> = connection
        .prepare_cached(
            "SELECT id, native_id IS NULL FROM chat_sessions
             WHERE chat_id = ?1 AND provider = ?2
               AND (native_id = ?3 OR (native_id IS NULL AND left_behind = 0))
             ORDER BY native_id IS NULL, used_at DESC, id DESC
             LIMIT 1",
        )?
        .query_row(params![conversation_id, provider, native], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let (session, nameless) = match found {
        Some(found) => found,
        None => {
            return insert(
                connection,
                conversation_id,
                provider,
                Some(native),
                now,
                new_id(),
            );
        }
    };
    if nameless {
        connection
            .prepare_cached("UPDATE chat_sessions SET native_id = ?1 WHERE id = ?2")?
            .execute(params![native, session])?;
    }
    Ok(session)
}

fn insert(
    connection: &Connection,
    conversation_id: &str,
    provider: &str,
    native: Option<&str>,
    now: i64,
    id: i64,
) -> Result<i64, SessionError> {
    connection
        .prepare_cached(
            "INSERT INTO chat_sessions (id, chat_id, provider, native_id, created_at, used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        )?
        .execute(params![id, conversation_id, provider, native, ms(now)])?;
    Ok(id)
}

impl SessionStore {
    /// Retargets a conversation that has not started yet (no canonical
    /// messages or executions) to a provider and model, optionally binding
    /// the native session created for its first message. With no native
    /// session this only records the draft destination: the sessions on other
    /// providers are forgotten unless something ran in them (an eagerly
    /// created empty session from before lazy creation). A mode and an effort
    /// belong to their provider, so changing it clears them.
    pub fn retarget_conversation(
        &self,
        conversation_id: &str,
        provider_id: &str,
        model: Option<&ModelSpec>,
        native_session_id: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let current: Option<(i64, String)> = tx
            .query_row(
                "SELECT s.id, s.provider
                 FROM chats c JOIN chat_sessions s ON s.id = c.active_session_id
                 WHERE c.id = ?1 AND c.status <> 'trashed'",
                params![conversation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((current, current_provider)) = current else {
            return Ok(false);
        };
        let moves = current_provider != provider_id;
        let session = match native_session_id {
            Some(native) => {
                let new_id = || self.new_id();
                session_named(&tx, conversation_id, provider_id, native, now, new_id)?
            }
            None if moves => insert(&tx, conversation_id, provider_id, None, now, self.new_id())?,
            None => current,
        };
        let model = model_columns(model);
        tx.execute(
            "UPDATE chat_sessions SET
                mode = CASE WHEN ?1 THEN NULL ELSE mode END,
                permission = CASE WHEN ?1 THEN NULL ELSE permission END,
                effort = CASE WHEN ?1 THEN NULL ELSE effort END,
                model_provider = ?2, model_id = ?3, model_name = ?4, used_at = ?5
             WHERE id = ?6",
            params![moves, model.0, model.1, model.2, ms(now), session],
        )?;
        tx.execute(
            "UPDATE chats SET active_session_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![session, ms(now), conversation_id],
        )?;
        if moves {
            tx.execute(
                "DELETE FROM chat_sessions
                 WHERE chat_id = ?1 AND provider <> ?2
                   AND NOT EXISTS (SELECT 1 FROM turns WHERE session_id = chat_sessions.id)",
                params![conversation_id, provider_id],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Records (or refreshes) one provider's native session for a
    /// conversation.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_participation(
        &self,
        conversation_id: &str,
        provider_id: &str,
        native_session_id: &str,
        agent: Option<&str>,
        permission: Option<&str>,
        model: Option<&ModelSpec>,
        now: i64,
    ) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let owner: Option<String> = tx
            .query_row(
                "SELECT chat_id FROM chat_sessions WHERE provider = ?1 AND native_id = ?2",
                params![provider_id, native_session_id],
                |row| row.get(0),
            )
            .optional()?;
        if owner.is_some_and(|owner| owner != conversation_id) {
            return Err(SessionError::AlreadyLinked {
                provider_id: provider_id.to_owned(),
                native_session_id: native_session_id.to_owned(),
            });
        }
        let new_id = || self.new_id();
        let session = session_named(
            &tx,
            conversation_id,
            provider_id,
            native_session_id,
            now,
            new_id,
        )?;
        let model = model_columns(model);
        tx.execute(
            "UPDATE chat_sessions SET
                mode = COALESCE(?1, mode),
                permission = COALESCE(?2, permission),
                model_provider = COALESCE(?3, model_provider),
                model_id = COALESCE(?4, model_id),
                model_name = COALESCE(?5, model_name),
                used_at = ?6
             WHERE id = ?7",
            params![
                agent,
                permission,
                model.0,
                model.1,
                model.2,
                ms(now),
                session
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every provider a conversation has run on, in first-use order.
    pub fn participations(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<ProviderParticipation>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "{PARTICIPATIONS} AND s.chat_id = ?1 ORDER BY s.created_at, s.id"
        ))?;
        all(statement.query_map(params![conversation_id], participation_from_row)?)
    }

    /// Refreshes a provider participation's metadata from a provider session
    /// list without changing when it was last used.
    pub fn update_participation_metadata(
        &self,
        conversation_id: &str,
        provider_id: &str,
        native_session_id: &str,
        agent: Option<&str>,
        model: Option<&ModelSpec>,
    ) -> Result<bool, SessionError> {
        let connection = self.connection.lock();
        let model = model_columns(model);
        let changed = connection.execute(
            "UPDATE chat_sessions SET
                mode = COALESCE(?1, mode),
                model_provider = COALESCE(?2, model_provider),
                model_id = COALESCE(?3, model_id),
                model_name = COALESCE(?4, model_name)
             WHERE chat_id = ?5 AND provider = ?6 AND native_id = ?7",
            params![
                agent,
                model.0,
                model.1,
                model.2,
                conversation_id,
                provider_id,
                native_session_id
            ],
        )?;
        Ok(changed > 0)
    }

    /// The conversation linked to a provider-native session, if any. A
    /// trashed conversation still counts as linked.
    pub fn conversation_for_native_session(
        &self,
        provider_id: &str,
        native_session_id: &str,
    ) -> Result<Option<String>, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(
                "SELECT chat_id FROM chat_sessions WHERE provider = ?1 AND native_id = ?2",
            )?
            .query_row(params![provider_id, native_session_id], |row| row.get(0))
            .optional()?)
    }
}
