//! Delegated sub-agent rows: a parent chat's link to a hidden child chat and
//! the child's parent-visible lifecycle.

use rusqlite::{OptionalExtension, Row, params};

use super::conversations::model_columns;
use super::rows::model_at;
use super::{SessionError, SessionStore};
use crate::model::{DelegationRecord, DelegationState, NewDelegation};

const DELEGATION_COLUMNS: &str = "id, parent_chat_id, child_chat_id, handle, position, \
    parent_turn_id, title, state, provider, model_provider, model_id, model_name, effort, access, \
    worktree, task, error, created_at, started_at, ended_at, updated_at";

fn delegation_from_row(row: &Row<'_>) -> rusqlite::Result<DelegationRecord> {
    let state: String = row.get(7)?;
    Ok(DelegationRecord {
        id: row.get(0)?,
        parent_chat_id: row.get(1)?,
        child_chat_id: row.get(2)?,
        handle: row.get(3)?,
        position: row.get(4)?,
        parent_turn_id: row.get(5)?,
        title: row.get(6)?,
        state: DelegationState::parse(&state).unwrap_or(DelegationState::Interrupted),
        provider: row.get(8)?,
        model: model_at(row, 9)?,
        effort: row.get(12)?,
        access: row.get(13)?,
        worktree: row.get(14)?,
        task: row.get(15)?,
        error: row.get(16)?,
        created_at: row.get(17)?,
        started_at: row.get(18)?,
        ended_at: row.get(19)?,
        updated_at: row.get(20)?,
    })
}

impl SessionStore {
    /// Stores one delegated run. The child conversation must already exist.
    pub fn create_delegation(&self, new: &NewDelegation) -> Result<DelegationRecord, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let model = model_columns(new.model.as_ref());
        tx.prepare_cached(
            "INSERT INTO delegations (
                id, parent_chat_id, child_chat_id, handle, position, parent_turn_id, title, state,
                provider, model_provider, model_id, model_name, effort, access, worktree, task,
                error, created_at, started_at, ended_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                NULL, ?17, ?18, NULL, ?17
             )",
        )?
        .execute(params![
            new.id,
            new.parent_chat_id,
            new.child_chat_id,
            new.handle,
            new.position,
            new.parent_turn_id,
            new.title,
            new.state.as_str(),
            new.provider,
            model.0,
            model.1,
            model.2,
            new.effort,
            new.access,
            new.worktree,
            new.task,
            new.created_at,
            (new.state == DelegationState::Running).then_some(new.created_at),
        ])?;
        let record = tx
            .prepare_cached(&format!(
                "SELECT {DELEGATION_COLUMNS} FROM delegations WHERE id = ?1"
            ))?
            .query_row(params![new.id], delegation_from_row)?;
        tx.commit()?;
        Ok(record)
    }

    /// The delegations of one parent chat, in the order they were asked for.
    pub fn delegations_for_parent(
        &self,
        parent_chat_id: &str,
    ) -> Result<Vec<DelegationRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {DELEGATION_COLUMNS} FROM delegations
             WHERE parent_chat_id = ?1 ORDER BY position, created_at"
        ))?;
        let rows = statement.query_map(params![parent_chat_id], delegation_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every delegation of the conversations of a project, oldest first.
    pub fn delegations_for_project(
        &self,
        project: &str,
    ) -> Result<Vec<DelegationRecord>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {DELEGATION_COLUMNS} FROM delegations
             WHERE parent_chat_id IN (SELECT id FROM chats WHERE project_id = ?1)
             ORDER BY parent_chat_id, position, created_at"
        ))?;
        let rows = statement.query_map(params![project], delegation_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One delegation by its id.
    pub fn delegation(&self, id: &str) -> Result<Option<DelegationRecord>, SessionError> {
        let connection = self.connection.lock();
        Ok(connection
            .prepare_cached(&format!(
                "SELECT {DELEGATION_COLUMNS} FROM delegations WHERE id = ?1"
            ))?
            .query_row(params![id], delegation_from_row)
            .optional()?)
    }

    /// Changes the lifecycle state of a delegation.
    pub fn set_delegation_state(
        &self,
        id: &str,
        state: DelegationState,
        error: Option<&str>,
        now: i64,
    ) -> Result<bool, SessionError> {
        let terminal = state.is_terminal();
        let running = state == DelegationState::Running;
        Ok(self.change(
            "UPDATE delegations
             SET state = ?2, error = ?3, updated_at = ?4,
                 started_at = CASE WHEN ?5 THEN COALESCE(started_at, ?4) ELSE started_at END,
                 ended_at = CASE WHEN ?6 THEN ?4 ELSE NULL END
             WHERE id = ?1",
            params![id, state.as_str(), error, now, running, terminal],
        )?)
    }

    /// Reopens a finished delegation for a follow-up message on the same child.
    pub fn reopen_delegation(&self, id: &str, now: i64) -> Result<bool, SessionError> {
        Ok(self.change(
            "UPDATE delegations
             SET state = 'running', error = NULL, ended_at = NULL, updated_at = ?2,
                 started_at = COALESCE(started_at, ?2)
             WHERE id = ?1",
            params![id, now],
        )?)
    }
}
