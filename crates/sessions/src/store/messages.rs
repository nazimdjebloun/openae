//! The canonical messages of a conversation.

use std::collections::HashMap;

use rusqlite::params;

use super::rows::{MESSAGE_COLUMNS, message_from_row};
use super::{SessionError, SessionStore};
use crate::model::{CanonicalMessage, NewMessage, OrderedMessage};

impl SessionStore {
    /// Appends one canonical message at the next sequence number and marks
    /// conversation activity. Returns the stored row.
    pub fn append_message(
        &self,
        conversation_id: &str,
        message: NewMessage,
    ) -> Result<CanonicalMessage, SessionError> {
        let id = message.id.unwrap_or_else(|| self.new_id());
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM canonical_messages WHERE conversation_id = ?1",
            params![conversation_id],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO canonical_messages (
                conversation_id, seq, kind, text, tool_name, tool_ok, tool_ref,
                provider_id, execution_id, handoff_id, created_at, provider_key, id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                conversation_id,
                seq,
                message.kind.as_str(),
                message.text,
                message.tool_name,
                message.tool_ok.map(i64::from),
                message.tool_ref,
                message.provider_id,
                message.execution_id,
                message.handoff_id,
                message.created_at,
                message.provider_key,
                id
            ],
        )?;
        tx.execute(
            "UPDATE conversations SET updated_at = ?1, last_activity_at = ?1 WHERE id = ?2",
            params![message.created_at, conversation_id],
        )?;
        let row = tx.query_row(
            &format!("SELECT {MESSAGE_COLUMNS} FROM canonical_messages WHERE id = ?1"),
            params![id],
            message_from_row,
        )?;
        tx.commit()?;
        Ok(row)
    }

    /// Records how a tool call ended that was stored while it still ran.
    pub fn finish_tool_message(&self, id: i64, ok: bool, text: &str) -> Result<(), SessionError> {
        self.connection.lock().execute(
            "UPDATE canonical_messages SET tool_ok = ?1, text = ?2 WHERE id = ?3",
            params![i64::from(ok), text, id],
        )?;
        Ok(())
    }

    /// The canonical history of a conversation up to `up_to_seq`, oldest
    /// first.
    pub fn messages(
        &self,
        conversation_id: &str,
        up_to_seq: Option<i64>,
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let connection = self.connection.lock();
        let mut out = Vec::new();
        if let Some(up_to) = up_to_seq {
            let mut statement = connection.prepare_cached(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM canonical_messages
                 WHERE conversation_id = ?1 AND seq <= ?2 ORDER BY seq ASC"
            ))?;
            let rows = statement.query_map(params![conversation_id, up_to], message_from_row)?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut statement = connection.prepare_cached(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM canonical_messages
                 WHERE conversation_id = ?1 ORDER BY seq ASC"
            ))?;
            let rows = statement.query_map(params![conversation_id], message_from_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// The newest `limit` canonical messages of a conversation, oldest first.
    pub fn messages_tail(
        &self,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM canonical_messages
             WHERE conversation_id = ?1 ORDER BY seq DESC LIMIT ?2"
        ))?;
        let rows = statement.query_map(params![conversation_id, limit as i64], message_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    /// Up to `limit` canonical messages immediately older than `before_seq`,
    /// oldest first.
    pub fn messages_before(
        &self,
        conversation_id: &str,
        before_seq: i64,
        limit: usize,
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM canonical_messages
             WHERE conversation_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3"
        ))?;
        let rows = statement.query_map(
            params![conversation_id, before_seq, limit as i64],
            message_from_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    /// Rewrites a conversation's canonical message order in one transaction.
    ///
    /// `ordered` must list every existing message of the conversation exactly
    /// once plus any new messages. Existing row ids, executions and handoff
    /// links are preserved; sequence numbers are renumbered from 1. Provider
    /// transcript keys are refreshed and new rows inserted in provider order.
    /// Rows that stay as they are are not written.
    /// Returns the conversation's messages in their final order.
    pub fn replace_ordered_messages(
        &self,
        conversation_id: &str,
        ordered: &[OrderedMessage],
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        // Where each row is now, and its provider key.
        let existing: HashMap<i64, (i64, Option<String>)> = {
            let mut statement = tx.prepare(
                "SELECT id, seq, provider_key FROM canonical_messages WHERE conversation_id = ?1",
            )?;
            let rows = statement.query_map(params![conversation_id], |row| {
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let mut listed_ids = std::collections::HashSet::new();
        for item in ordered {
            if let OrderedMessage::Existing { id, .. } = item
                && (!existing.contains_key(id) || !listed_ids.insert(*id))
            {
                return Err(SessionError::NotFound(format!(
                    "canonical message {id} in {conversation_id}"
                )));
            }
        }
        if listed_ids.len() != existing.len() {
            return Err(SessionError::NotFound(format!(
                "every canonical message of {conversation_id}"
            )));
        }
        let max_seq = existing.values().map(|(seq, _)| *seq).max().unwrap_or(0);
        let offset = max_seq.max(ordered.len() as i64) + 1;
        let stays = |index: usize, item: &OrderedMessage| match item {
            OrderedMessage::Existing {
                id,
                provider_key,
                refresh: None,
            } => existing
                .get(id)
                .is_some_and(|(seq, key)| *seq == index as i64 + 1 && key == provider_key),
            _ => false,
        };
        // Move every row that changes out of the target sequence range and
        // clear its provider key first, so renumbering and key reassignment
        // cannot collide.
        {
            let mut step_aside = tx.prepare(
                "UPDATE canonical_messages SET seq = seq + ?1, provider_key = NULL WHERE id = ?2",
            )?;
            for (index, item) in ordered.iter().enumerate() {
                if let OrderedMessage::Existing { id, .. } = item
                    && !stays(index, item)
                {
                    step_aside.execute(params![offset, id])?;
                }
            }
        }
        let mut newest: Option<i64> = None;
        for (index, item) in ordered.iter().enumerate() {
            if stays(index, item) {
                continue;
            }
            let seq = index as i64 + 1;
            match item {
                OrderedMessage::Existing {
                    id,
                    provider_key,
                    refresh,
                } => {
                    if let Some(content) = refresh {
                        newest =
                            Some(newest.map_or(content.created_at, |t| t.max(content.created_at)));
                        let changed = tx.execute(
                            "UPDATE canonical_messages SET
                                seq = ?1, provider_key = ?2, kind = ?3, text = ?4,
                                tool_name = ?5, tool_ok = ?6, tool_ref = ?7, provider_id = ?8
                             WHERE id = ?9 AND conversation_id = ?10",
                            params![
                                seq,
                                provider_key,
                                content.kind.as_str(),
                                content.text,
                                content.tool_name,
                                content.tool_ok.map(i64::from),
                                content.tool_ref,
                                content.provider_id,
                                id,
                                conversation_id
                            ],
                        )?;
                        if changed == 0 {
                            return Err(SessionError::NotFound(format!(
                                "canonical message {id} in {conversation_id}"
                            )));
                        }
                    } else {
                        let changed = tx.execute(
                            "UPDATE canonical_messages SET seq = ?1, provider_key = ?2
                             WHERE id = ?3 AND conversation_id = ?4",
                            params![seq, provider_key, id, conversation_id],
                        )?;
                        if changed == 0 {
                            return Err(SessionError::NotFound(format!(
                                "canonical message {id} in {conversation_id}"
                            )));
                        }
                    }
                }
                OrderedMessage::New(message) => {
                    newest = Some(newest.map_or(message.created_at, |t| t.max(message.created_at)));
                    tx.execute(
                        "INSERT INTO canonical_messages (
                            conversation_id, seq, kind, text, tool_name, tool_ok, tool_ref,
                            provider_id, execution_id, handoff_id, created_at, provider_key, id
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            conversation_id,
                            seq,
                            message.kind.as_str(),
                            message.text,
                            message.tool_name,
                            message.tool_ok.map(i64::from),
                            message.tool_ref,
                            message.provider_id,
                            message.execution_id,
                            message.handoff_id,
                            message.created_at,
                            message.provider_key,
                            message.id.unwrap_or_else(|| self.new_id())
                        ],
                    )?;
                }
            }
        }
        if let Some(newest) = newest {
            tx.execute(
                "UPDATE conversations SET
                    updated_at = MAX(updated_at, ?1),
                    last_activity_at = MAX(last_activity_at, ?1)
                 WHERE id = ?2",
                params![newest, conversation_id],
            )?;
        }
        let messages = {
            let mut statement = tx.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM canonical_messages
                 WHERE conversation_id = ?1 ORDER BY seq ASC"
            ))?;
            let rows = statement.query_map(params![conversation_id], message_from_row)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };
        tx.commit()?;
        Ok(messages)
    }

    /// Canonical messages after a sequence number, oldest first.
    pub fn messages_after(
        &self,
        conversation_id: &str,
        after_seq: i64,
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM canonical_messages
             WHERE conversation_id = ?1 AND seq > ?2 ORDER BY seq ASC"
        ))?;
        let rows = statement.query_map(params![conversation_id, after_seq], message_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The highest canonical sequence number (0 when empty).
    pub fn max_seq(&self, conversation_id: &str) -> Result<i64, SessionError> {
        let connection = self.connection.lock();
        let seq: Option<i64> = connection.query_row(
            "SELECT MAX(seq) FROM canonical_messages WHERE conversation_id = ?1",
            params![conversation_id],
            |row| row.get(0),
        )?;
        Ok(seq.unwrap_or(0))
    }
}
