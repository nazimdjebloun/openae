//! Sessions found on providers that no conversation owns.

use rusqlite::params;

use super::conversations::model_columns;
use super::rows::{all, discovered_from_row, ms};
use super::{SessionError, SessionStore, clamp_i64};
use crate::model::{DiscoveredSessionInput, DiscoveredSessionRecord};

impl SessionStore {
    /// Replaces the discovered sessions of one provider for one checkout.
    /// Those that are as they were are not written.
    /// Discovery never touches openAE conversations or linked sessions.
    pub fn replace_discovered_sessions(
        &self,
        checkout: i64,
        provider_id: &str,
        sessions: &[DiscoveredSessionInput],
        now: i64,
    ) -> Result<(), SessionError> {
        let found: Vec<&str> = sessions
            .iter()
            .map(|session| session.native_session_id.as_str())
            .collect();
        let found = serde_json::to_string(&found).map_err(std::io::Error::from)?;
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        tx.execute(
            "DELETE FROM found_sessions
             WHERE checkout_id = ?1 AND provider = ?2
               AND native_id NOT IN (SELECT value FROM json_each(?3))",
            params![checkout, provider_id, found],
        )?;
        {
            let mut store = tx.prepare_cached(
                "INSERT INTO found_sessions (
                    checkout_id, provider, native_id, title, mode, model_provider, model_id,
                    model_name, cost_usd, tokens_input, tokens_output, tokens_cache_read,
                    tokens_cache_write, tokens_reasoning, updated_at, found_at
                 )
                 SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
                 FROM checkouts WHERE id = ?1
                 ON CONFLICT (checkout_id, provider, native_id) DO UPDATE SET
                    title = excluded.title, mode = excluded.mode,
                    model_provider = excluded.model_provider, model_id = excluded.model_id,
                    model_name = excluded.model_name, cost_usd = excluded.cost_usd,
                    tokens_input = excluded.tokens_input,
                    tokens_output = excluded.tokens_output,
                    tokens_cache_read = excluded.tokens_cache_read,
                    tokens_cache_write = excluded.tokens_cache_write,
                    tokens_reasoning = excluded.tokens_reasoning,
                    updated_at = excluded.updated_at, found_at = excluded.found_at
                 WHERE (title, mode, model_provider, model_id, model_name, cost_usd,
                        tokens_input, tokens_output, tokens_cache_read, tokens_cache_write,
                        tokens_reasoning, updated_at)
                    IS NOT (excluded.title, excluded.mode, excluded.model_provider,
                        excluded.model_id, excluded.model_name, excluded.cost_usd,
                        excluded.tokens_input, excluded.tokens_output,
                        excluded.tokens_cache_read, excluded.tokens_cache_write,
                        excluded.tokens_reasoning, excluded.updated_at)",
            )?;
            for session in sessions {
                let model = model_columns(session.model.as_ref());
                store.execute(params![
                    checkout,
                    provider_id,
                    session.native_session_id,
                    session.title,
                    session.agent,
                    model.0,
                    model.1,
                    model.2,
                    session.cost_usd,
                    clamp_i64(session.tokens_input),
                    clamp_i64(session.tokens_output),
                    clamp_i64(session.tokens_cache_read),
                    clamp_i64(session.tokens_cache_write),
                    clamp_i64(session.tokens_reasoning),
                    session
                        .updated_unix
                        .map(|updated| (updated * 1000.).round() as i64),
                    ms(now),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The sessions found in the folders of a project that no openAE
    /// conversation is linked to, the newest first (even a trashed or
    /// archived one still counts as linked).
    pub fn unlinked_discovered_sessions(
        &self,
        project: &str,
    ) -> Result<Vec<DiscoveredSessionRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(
            "SELECT f.checkout_id, f.provider, f.native_id, f.title, f.mode, f.model_provider,
                    f.model_id, f.model_name, f.cost_usd, f.tokens_input, f.tokens_output,
                    f.tokens_cache_read, f.tokens_cache_write, f.tokens_reasoning, f.updated_at,
                    f.found_at
             FROM checkouts k JOIN found_sessions f ON f.checkout_id = k.id
             WHERE k.project_id = ?1 AND k.removed_at IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM chat_sessions s
                   WHERE s.provider = f.provider AND s.native_id = f.native_id
               )
             ORDER BY f.updated_at DESC, f.native_id",
        )?;
        all(statement.query_map(params![project], discovered_from_row)?)
    }
}
