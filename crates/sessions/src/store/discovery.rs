//! Sessions found on providers that no conversation owns.

use rusqlite::params;

use super::rows::{DISCOVERED_COLUMNS, DISCOVERED_COLUMNS_ADV, discovered_from_row};
use super::{SessionError, SessionStore, clamp_i64};
use crate::model::{DiscoveredSessionInput, DiscoveredSessionRecord};

impl SessionStore {
    /// Replaces the discovered sessions of one provider for one project.
    /// Discovery never touches openAE conversations or linked sessions.
    pub fn replace_discovered_sessions(
        &self,
        project_root: &str,
        provider_id: &str,
        sessions: &[DiscoveredSessionInput],
        now: i64,
    ) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        tx.execute(
            "DELETE FROM discovered_provider_sessions WHERE project_root = ?1 AND provider_id = ?2",
            params![project_root, provider_id],
        )?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO discovered_provider_sessions (
                    project_root, provider_id, native_session_id, title, agent,
                    model_provider_id, model_id, model_name, cost_usd,
                    tokens_input, tokens_output, tokens_cache_read, tokens_cache_write,
                    tokens_reasoning, updated_unix, discovered_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
                 ON CONFLICT (project_root, provider_id, native_session_id) DO UPDATE SET
                    title = excluded.title,
                    agent = excluded.agent,
                    model_provider_id = excluded.model_provider_id,
                    model_id = excluded.model_id,
                    model_name = excluded.model_name,
                    cost_usd = excluded.cost_usd,
                    tokens_input = excluded.tokens_input,
                    tokens_output = excluded.tokens_output,
                    tokens_cache_read = excluded.tokens_cache_read,
                    tokens_cache_write = excluded.tokens_cache_write,
                    tokens_reasoning = excluded.tokens_reasoning,
                    updated_unix = excluded.updated_unix,
                    discovered_at = excluded.discovered_at",
            )?;
            for session in sessions {
                insert.execute(params![
                    project_root,
                    provider_id,
                    session.native_session_id,
                    session.title,
                    session.agent,
                    session
                        .model
                        .as_ref()
                        .map(|model| model.provider_id.clone()),
                    session.model.as_ref().map(|model| model.model_id.clone()),
                    session.model.as_ref().map(|model| model.name.clone()),
                    session.cost_usd,
                    clamp_i64(session.tokens_input),
                    clamp_i64(session.tokens_output),
                    clamp_i64(session.tokens_cache_read),
                    clamp_i64(session.tokens_cache_write),
                    clamp_i64(session.tokens_reasoning),
                    session.updated_unix,
                    now
                ])?;
            }
        }
        tx.commit()?;
        let _ = provider_id;
        Ok(())
    }

    /// Every discovered provider session stored for a project, newest
    /// provider update first.
    pub fn discovered_sessions(
        &self,
        project_root: &str,
    ) -> Result<Vec<DiscoveredSessionRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare(&format!(
            "SELECT {DISCOVERED_COLUMNS} FROM discovered_provider_sessions
             WHERE project_root = ?1
             ORDER BY COALESCE(updated_unix, 0) DESC, id DESC"
        ))?;
        let rows = statement.query_map(params![project_root], discovered_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Discovered provider sessions that are not linked to any openAE
    /// conversation (even a trashed or archived one still counts as linked).
    pub fn unlinked_discovered_sessions(
        &self,
        project_root: &str,
    ) -> Result<Vec<DiscoveredSessionRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare(&format!(
            "SELECT {DISCOVERED_COLUMNS_ADV} FROM discovered_provider_sessions d
             WHERE d.project_root = ?1
               AND NOT EXISTS (
                   SELECT 1 FROM provider_participations p
                   WHERE p.provider_id = d.provider_id
                     AND p.native_session_id = d.native_session_id
               )
             ORDER BY COALESCE(d.updated_unix, 0) DESC, d.id DESC"
        ))?;
        let rows = statement.query_map(params![project_root], discovered_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}
