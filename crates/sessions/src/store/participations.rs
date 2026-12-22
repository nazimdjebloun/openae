//! Which providers a conversation ran on, and with which session.

use rusqlite::{OptionalExtension, params};

use super::rows::{PARTICIPATION_COLUMNS, participation_from_row, participation_row};
use super::{SessionError, SessionStore};
use crate::model::{ModelSpec, ProviderParticipation};

impl SessionStore {
    /// Records the provider-native session a conversation is now running on,
    /// creating the participation when needed. Used when a new conversation
    /// is opened before its provider session exists.
    pub fn set_active_native_session(
        &self,
        conversation_id: &str,
        provider_id: &str,
        native_session_id: &str,
        now: i64,
    ) -> Result<bool, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE conversations SET active_native_session_id = ?1, updated_at = ?2
             WHERE id = ?3",
            params![native_session_id, now, conversation_id],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO provider_participations (
                conversation_id, provider_id, native_session_id, agent,
                model_provider_id, model_id, model_name, first_used_at, last_used_at
             )
             SELECT ?1, ?2, ?3, agent, model_provider_id, model_id, model_name, ?4, ?4
             FROM conversations WHERE id = ?1
             ON CONFLICT (conversation_id, provider_id) DO UPDATE SET
                native_session_id = excluded.native_session_id,
                last_used_at = excluded.last_used_at",
            params![conversation_id, provider_id, native_session_id, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Retargets a conversation that has not started yet (no canonical
    /// messages or executions) to a provider and model, optionally binding
    /// the native session created for its first message. With no native
    /// session this only records the draft destination: the current native
    /// session is cleared when the provider changes, and other providers'
    /// participations are dropped when no execution references them (an
    /// eagerly created empty session from before lazy creation). A mode and
    /// an effort belong to their provider, so changing it clears them.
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
        let current: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT active_provider, active_native_session_id FROM conversations
                 WHERE id = ?1 AND deleted_at IS NULL",
                params![conversation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((current_provider, current_native)) = current else {
            return Ok(false);
        };
        let effective_native = match native_session_id {
            Some(native) => Some(native.to_owned()),
            None if current_provider == provider_id => current_native.clone(),
            None => None,
        };
        let changed = tx.execute(
            "UPDATE conversations SET
                active_provider = ?1,
                active_native_session_id = ?2,
                agent = CASE WHEN active_provider = ?1 THEN agent END,
                effort = CASE WHEN active_provider = ?1 THEN effort END,
                model_provider_id = ?3,
                model_id = ?4,
                model_name = ?5,
                updated_at = ?6
             WHERE id = ?7 AND deleted_at IS NULL",
            params![
                provider_id,
                effective_native.as_deref(),
                model.map(|model| model.provider_id.as_str()),
                model.map(|model| model.model_id.as_str()),
                model.map(|model| model.name.as_str()),
                now,
                conversation_id,
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        if let Some(native) = &effective_native {
            tx.execute(
                "INSERT INTO provider_participations (
                    conversation_id, provider_id, native_session_id, agent,
                    model_provider_id, model_id, model_name, first_used_at, last_used_at
                 ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?7)
                 ON CONFLICT (conversation_id, provider_id) DO UPDATE SET
                    native_session_id = excluded.native_session_id,
                    model_provider_id = COALESCE(
                        excluded.model_provider_id, provider_participations.model_provider_id),
                    model_id = COALESCE(
                        excluded.model_id, provider_participations.model_id),
                    model_name = COALESCE(
                        excluded.model_name, provider_participations.model_name),
                    last_used_at = excluded.last_used_at",
                params![
                    conversation_id,
                    provider_id,
                    native,
                    model.map(|model| model.provider_id.as_str()),
                    model.map(|model| model.model_id.as_str()),
                    model.map(|model| model.name.as_str()),
                    now,
                ],
            )?;
        }
        if current_provider != provider_id {
            let others: Vec<String> = {
                let mut statement = tx.prepare(
                    "SELECT provider_id FROM provider_participations
                     WHERE conversation_id = ?1 AND provider_id != ?2",
                )?;

                statement
                    .query_map(params![conversation_id, provider_id], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for other in others {
                let referenced: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM executions
                         WHERE conversation_id = ?1 AND provider_id = ?2 LIMIT 1",
                        params![conversation_id, other],
                        |row| row.get(0),
                    )
                    .optional()?;
                if referenced.is_none() {
                    tx.execute(
                        "DELETE FROM provider_participations
                         WHERE conversation_id = ?1 AND provider_id = ?2",
                        params![conversation_id, other],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Records (or refreshes) one provider's native session for a
    /// conversation.
    pub fn ensure_participation(
        &self,
        conversation_id: &str,
        provider_id: &str,
        native_session_id: &str,
        agent: Option<&str>,
        model: Option<&ModelSpec>,
        now: i64,
    ) -> Result<ProviderParticipation, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let Some(existing_native) = tx
            .query_row(
                "SELECT native_session_id FROM provider_participations
                 WHERE conversation_id = ?1 AND provider_id = ?2",
                params![conversation_id, provider_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            let taken: Option<String> = tx
                .query_row(
                    "SELECT conversation_id FROM provider_participations
                     WHERE provider_id = ?1 AND native_session_id = ?2",
                    params![provider_id, native_session_id],
                    |row| row.get(0),
                )
                .optional()?;
            if taken.is_some() {
                return Err(SessionError::AlreadyLinked {
                    provider_id: provider_id.to_owned(),
                    native_session_id: native_session_id.to_owned(),
                });
            }
            tx.execute(
                "INSERT INTO provider_participations (
                    conversation_id, provider_id, native_session_id, agent,
                    model_provider_id, model_id, model_name, first_used_at, last_used_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![
                    conversation_id,
                    provider_id,
                    native_session_id,
                    agent,
                    model.map(|model| model.provider_id.as_str()),
                    model.map(|model| model.model_id.as_str()),
                    model.map(|model| model.name.as_str()),
                    now
                ],
            )?;
            tx.commit()?;
            return Ok(ProviderParticipation {
                conversation_id: conversation_id.to_owned(),
                provider_id: provider_id.to_owned(),
                native_session_id: native_session_id.to_owned(),
                agent: agent.map(str::to_owned),
                model: model.cloned(),
                effort: None,
                first_used_at: now,
                last_used_at: now,
            });
        };
        if existing_native != native_session_id {
            let taken: Option<String> = tx
                .query_row(
                    "SELECT conversation_id FROM provider_participations
                     WHERE provider_id = ?1 AND native_session_id = ?2",
                    params![provider_id, native_session_id],
                    |row| row.get(0),
                )
                .optional()?;
            if taken.is_some() {
                return Err(SessionError::AlreadyLinked {
                    provider_id: provider_id.to_owned(),
                    native_session_id: native_session_id.to_owned(),
                });
            }
        }
        tx.execute(
            "UPDATE provider_participations SET
                native_session_id = ?1,
                agent = COALESCE(?2, agent),
                model_provider_id = COALESCE(?3, model_provider_id),
                model_id = COALESCE(?4, model_id),
                model_name = COALESCE(?5, model_name),
                last_used_at = ?6
             WHERE conversation_id = ?7 AND provider_id = ?8",
            params![
                native_session_id,
                agent,
                model.map(|model| model.provider_id.as_str()),
                model.map(|model| model.model_id.as_str()),
                model.map(|model| model.name.as_str()),
                now,
                conversation_id,
                provider_id
            ],
        )?;
        let participation = participation_row(&tx, conversation_id, provider_id)?
            .ok_or_else(|| SessionError::NotFound(format!("{conversation_id}:{provider_id}")))?;
        tx.commit()?;
        Ok(participation)
    }

    /// One provider's participation in a conversation.
    pub fn participation(
        &self,
        conversation_id: &str,
        provider_id: &str,
    ) -> Result<Option<ProviderParticipation>, SessionError> {
        let connection = self.connection.lock();
        participation_row(&connection, conversation_id, provider_id)
    }

    /// Every provider a conversation has run on, in first-use order.
    pub fn participations(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<ProviderParticipation>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {PARTICIPATION_COLUMNS} FROM provider_participations
             WHERE conversation_id = ?1
             ORDER BY first_used_at ASC, rowid ASC"
        ))?;
        let rows = statement.query_map(params![conversation_id], participation_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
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
        let changed = connection.execute(
            "UPDATE provider_participations SET
                agent = COALESCE(?1, agent),
                model_provider_id = COALESCE(?2, model_provider_id),
                model_id = COALESCE(?3, model_id),
                model_name = COALESCE(?4, model_name)
             WHERE conversation_id = ?5 AND provider_id = ?6 AND native_session_id = ?7",
            params![
                agent,
                model.map(|model| model.provider_id.as_str()),
                model.map(|model| model.model_id.as_str()),
                model.map(|model| model.name.as_str()),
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
        let connection = self.connection.lock();
        let found = connection
            .prepare_cached(
                "SELECT conversation_id FROM provider_participations
                 WHERE provider_id = ?1 AND native_session_id = ?2",
            )?
            .query_row(params![provider_id, native_session_id], |row| row.get(0))
            .optional()?;
        Ok(found)
    }
}
