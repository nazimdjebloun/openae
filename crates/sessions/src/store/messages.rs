//! The canonical messages of a conversation.
//!
//! Their positions leave room in between, so that what a provider turns out
//! to have said earlier is put where it belongs without touching the rest.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension as _, params};

use super::participations::session_of;
use super::rows::{MESSAGES, all, message_from_row, ms};
use super::{SessionError, SessionStore};
use crate::model::{CanonicalMessage, MessageKind, NewMessage, OrderedMessage};

/// How far apart messages are that were added one after the other.
const STEP: i64 = 1000;

/// A stored message, as far as its place is concerned.
struct Placed {
    position: i64,
    provider_key: Option<String>,
    /// Its session, and that one's provider.
    session: Option<(i64, String)>,
}

impl SessionStore {
    /// Appends one canonical message and marks conversation activity. Returns
    /// the stored row.
    pub fn append_message(
        &self,
        conversation_id: &str,
        message: NewMessage,
    ) -> Result<CanonicalMessage, SessionError> {
        let id = message.id.unwrap_or_else(|| self.new_id());
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let position = last_position(&tx, conversation_id)? + STEP;
        self.insert_message(&tx, conversation_id, id, position, &message)?;
        tx.prepare_cached("UPDATE chats SET updated_at = ?1, active_at = ?1 WHERE id = ?2")?
            .execute(params![ms(message.created_at), conversation_id])?;
        let row = tx
            .prepare_cached(&format!("{MESSAGES} WHERE m.id = ?1"))?
            .query_row(params![id], message_from_row)?;
        tx.commit()?;
        Ok(row)
    }

    fn insert_message(
        &self,
        connection: &Connection,
        conversation_id: &str,
        id: i64,
        position: i64,
        message: &NewMessage,
    ) -> Result<(), SessionError> {
        let session = self.session_of_message(connection, conversation_id, message)?;
        connection
            .prepare_cached(
                "INSERT INTO messages
                    (id, chat_id, position, session_id, turn_id, provider_key, kind, text,
                     tool_name, tool_ok, tool_ref, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?
            .execute(params![
                id,
                conversation_id,
                position,
                session,
                message.execution_id,
                message.provider_key,
                message.kind.as_str(),
                message.text,
                message.tool_name,
                message.tool_ok,
                message.tool_ref,
                ms(message.created_at),
            ])?;
        name_pictures(connection, id, message.kind, &message.text)?;
        if let Some(handoff) = message.handoff_id {
            connection
                .prepare_cached("UPDATE switches SET delivered_message_id = ?1 WHERE id = ?2")?
                .execute(params![id, handoff])?;
        }
        Ok(())
    }

    fn session_of_message(
        &self,
        connection: &Connection,
        conversation_id: &str,
        message: &NewMessage,
    ) -> Result<Option<i64>, SessionError> {
        let Some(provider) = &message.provider_id else {
            return Ok(None);
        };
        let new_id = || self.new_id();
        session_of(
            connection,
            conversation_id,
            provider,
            message.created_at,
            new_id,
        )
        .map(Some)
    }

    /// Records how a tool call ended that was stored while it still ran.
    pub fn finish_tool_message(&self, id: i64, ok: bool, text: &str) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let known = tx
            .prepare_cached("UPDATE messages SET tool_ok = ?1, text = ?2 WHERE id = ?3")?
            .execute(params![ok, text, id])?;
        if known > 0 {
            forget_pictures(&tx, id)?;
            name_pictures(&tx, id, MessageKind::Tool, text)?;
        }
        tx.commit()?;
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
        let mut statement = connection.prepare_cached(&format!(
            "{MESSAGES} WHERE m.chat_id = ?1 AND m.position <= ?2 ORDER BY m.position"
        ))?;
        let up_to = up_to_seq.unwrap_or(i64::MAX);
        all(statement.query_map(params![conversation_id, up_to], message_from_row)?)
    }

    /// The newest `limit` canonical messages of a conversation, oldest first.
    pub fn messages_tail(
        &self,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        self.messages_before(conversation_id, i64::MAX, limit)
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
            "{MESSAGES} WHERE m.chat_id = ?1 AND m.position < ?2
             ORDER BY m.position DESC LIMIT ?3"
        ))?;
        let given = params![conversation_id, before_seq, limit as i64];
        let mut found = all(statement.query_map(given, message_from_row)?)?;
        found.reverse();
        Ok(found)
    }

    /// The last message the user sent before `before_seq`.
    pub fn said_before(
        &self,
        conversation_id: &str,
        before_seq: i64,
    ) -> Result<Option<CanonicalMessage>, SessionError> {
        Ok(self
            .connection
            .lock()
            .prepare_cached(&format!(
                "{MESSAGES} WHERE m.chat_id = ?1 AND m.position < ?2 AND m.kind = 'user'
                 ORDER BY m.position DESC LIMIT 1"
            ))?
            .query_row(params![conversation_id, before_seq], message_from_row)
            .optional()?)
    }

    /// Canonical messages after a sequence number, oldest first.
    pub fn messages_after(
        &self,
        conversation_id: &str,
        after_seq: i64,
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let connection = self.connection.lock();
        let mut statement = connection.prepare_cached(&format!(
            "{MESSAGES} WHERE m.chat_id = ?1 AND m.position > ?2 ORDER BY m.position"
        ))?;
        all(statement.query_map(params![conversation_id, after_seq], message_from_row)?)
    }

    /// The highest canonical sequence number (0 when empty).
    pub fn max_seq(&self, conversation_id: &str) -> Result<i64, SessionError> {
        last_position(&self.connection.lock(), conversation_id)
    }

    /// Puts a conversation's messages in the order of `ordered`, in one
    /// transaction.
    ///
    /// `ordered` must list every existing message of the conversation exactly
    /// once plus any new messages. Existing row ids, executions and handoff
    /// links are preserved. Provider transcript keys are refreshed and new
    /// rows inserted in provider order. Rows that stay as they are, relative
    /// to the others, are not written.
    /// Returns the conversation's messages in their final order.
    pub fn replace_ordered_messages(
        &self,
        conversation_id: &str,
        ordered: &[OrderedMessage],
    ) -> Result<Vec<CanonicalMessage>, SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let existing = placed(&tx, conversation_id)?;
        let mut listed = HashSet::new();
        for item in ordered {
            if let OrderedMessage::Existing { id, .. } = item
                && (!existing.contains_key(id) || !listed.insert(*id))
            {
                return Err(SessionError::NotFound(format!(
                    "canonical message {id} in {conversation_id}"
                )));
            }
        }
        if listed.len() != existing.len() {
            return Err(SessionError::NotFound(format!(
                "every canonical message of {conversation_id}"
            )));
        }
        let was: Vec<Option<i64>> = ordered
            .iter()
            .map(|item| match item {
                OrderedMessage::Existing { id, .. } => existing.get(id).map(|row| row.position),
                OrderedMessage::New(_) => None,
            })
            .collect();
        let positions = positions(&was);

        // Rows that go elsewhere or get another key step aside first, so that
        // none is in the way of another.
        let highest = |positions: &mut dyn Iterator<Item = i64>| positions.max().unwrap_or(0);
        let aside = highest(&mut existing.values().map(|row| row.position))
            .max(highest(&mut positions.iter().copied()));
        {
            let mut step_aside = tx.prepare_cached(
                "UPDATE messages SET position = position + ?1, provider_key = NULL WHERE id = ?2",
            )?;
            for (item, position) in ordered.iter().zip(&positions) {
                if let OrderedMessage::Existing {
                    id, provider_key, ..
                } = item
                    && let Some(row) = existing.get(id)
                    && (row.position != *position || row.provider_key != *provider_key)
                {
                    step_aside.execute(params![aside, id])?;
                }
            }
        }
        let mut newest: Option<i64> = None;
        for (item, position) in ordered.iter().zip(positions) {
            match item {
                OrderedMessage::Existing {
                    id,
                    provider_key,
                    refresh: None,
                } => {
                    let stays = existing.get(id).is_some_and(|row| {
                        row.position == position && row.provider_key == *provider_key
                    });
                    if !stays {
                        tx.prepare_cached(
                            "UPDATE messages SET position = ?1, provider_key = ?2 WHERE id = ?3",
                        )?
                        .execute(params![position, provider_key, id])?;
                    }
                }
                OrderedMessage::Existing {
                    id,
                    provider_key,
                    refresh: Some(content),
                } => {
                    newest = newest.max(Some(content.created_at));
                    let known = existing.get(id).and_then(|row| row.session.as_ref());
                    let session = match known {
                        Some((session, provider))
                            if content.provider_id.as_ref() == Some(provider) =>
                        {
                            Some(*session)
                        }
                        _ => self.session_of_message(&tx, conversation_id, content)?,
                    };
                    tx.prepare_cached(
                        "UPDATE messages SET
                            position = ?1, provider_key = ?2, kind = ?3, text = ?4,
                            tool_name = ?5, tool_ok = ?6, tool_ref = ?7, session_id = ?8
                         WHERE id = ?9",
                    )?
                    .execute(params![
                        position,
                        provider_key,
                        content.kind.as_str(),
                        content.text,
                        content.tool_name,
                        content.tool_ok,
                        content.tool_ref,
                        session,
                        id,
                    ])?;
                    forget_pictures(&tx, *id)?;
                    name_pictures(&tx, *id, content.kind, &content.text)?;
                }
                OrderedMessage::New(message) => {
                    newest = newest.max(Some(message.created_at));
                    let id = message.id.unwrap_or_else(|| self.new_id());
                    self.insert_message(&tx, conversation_id, id, position, message)?;
                }
            }
        }
        if let Some(newest) = newest {
            tx.execute(
                "UPDATE chats SET
                    updated_at = MAX(updated_at, ?1), active_at = MAX(active_at, ?1)
                 WHERE id = ?2",
                params![ms(newest), conversation_id],
            )?;
        }
        let messages = all(tx
            .prepare_cached(&format!(
                "{MESSAGES} WHERE m.chat_id = ?1 ORDER BY m.position"
            ))?
            .query_map(params![conversation_id], message_from_row)?)?;
        tx.commit()?;
        Ok(messages)
    }
}

/// Remembers which of the pictures openAE keeps a message shows.
fn name_pictures(
    connection: &Connection,
    message: i64,
    kind: MessageKind,
    text: &str,
) -> Result<(), SessionError> {
    let names = match kind {
        MessageKind::User => host::pictures::attached_in(text),
        MessageKind::Tool => host::pictures::kept_in(text),
        MessageKind::Assistant => Vec::new(),
    };
    for name in names {
        connection
            .prepare_cached(
                "INSERT OR IGNORE INTO message_files (message_id, name) VALUES (?1, ?2)",
            )?
            .execute(params![message, name])?;
    }
    Ok(())
}

fn forget_pictures(connection: &Connection, message: i64) -> Result<(), SessionError> {
    connection
        .prepare_cached("DELETE FROM message_files WHERE message_id = ?1")?
        .execute(params![message])?;
    Ok(())
}

fn last_position(connection: &Connection, conversation_id: &str) -> Result<i64, SessionError> {
    Ok(connection
        .prepare_cached(
            "SELECT position FROM messages WHERE chat_id = ?1 ORDER BY position DESC LIMIT 1",
        )?
        .query_row(params![conversation_id], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

fn placed(
    connection: &Connection,
    conversation_id: &str,
) -> Result<HashMap<i64, Placed>, SessionError> {
    let mut statement = connection.prepare_cached(
        "SELECT m.id, m.position, m.provider_key, s.id, s.provider
         FROM messages m LEFT JOIN chat_sessions s ON s.id = m.session_id
         WHERE m.chat_id = ?1",
    )?;
    let rows = statement.query_map(params![conversation_id], |row| {
        let session: Option<i64> = row.get(3)?;
        let provider: Option<String> = row.get(4)?;
        Ok((
            row.get(0)?,
            Placed {
                position: row.get(1)?,
                provider_key: row.get(2)?,
                session: session.zip(provider),
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A position for each message, given where those that are stored already
/// `was`. As many of these as possible keep theirs; the others are spread over
/// the room in between. Without enough of it, everything is numbered anew.
fn positions(was: &[Option<i64>]) -> Vec<i64> {
    let stays = longest_rising(was);
    let mut out = Vec::with_capacity(was.len());
    let mut before = 0;
    let mut waiting = 0;
    for (index, position) in was.iter().enumerate() {
        let Some(position) = position.filter(|_| stays.contains(&index)) else {
            waiting += 1;
            continue;
        };
        let step = (position - before) / (waiting + 1);
        if step == 0 {
            return (1..=was.len() as i64).map(|place| place * STEP).collect();
        }
        out.extend((1..=waiting).map(|place| before + place * step));
        out.push(position);
        (before, waiting) = (position, 0);
    }
    out.extend((1..=waiting).map(|place| before + place * STEP));
    out
}

/// Which of `values` make up the longest series that only goes up.
fn longest_rising(values: &[Option<i64>]) -> HashSet<usize> {
    // The end of the best series of each length so far, and what came before
    // each value in its own.
    let mut ends: Vec<(i64, usize)> = Vec::new();
    let mut previous: Vec<Option<usize>> = vec![None; values.len()];
    for (index, value) in values.iter().enumerate() {
        let Some(value) = *value else { continue };
        let length = ends.partition_point(|(end, _)| *end < value);
        previous[index] = length.checked_sub(1).map(|shorter| ends[shorter].1);
        if length == ends.len() {
            ends.push((value, index));
        } else {
            ends[length] = (value, index);
        }
    }
    let mut at = ends.last().map(|(_, index)| *index);
    let mut rising = HashSet::new();
    while let Some(index) = at {
        rising.insert(index);
        at = previous[index];
    }
    rising
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_only_move_as_far_as_they_have_to() {
        for (was, expected) in [
            (vec![Some(1000), Some(2000)], vec![1000, 2000]),
            (
                vec![Some(1000), None, None, Some(2000), None],
                vec![1000, 1333, 1666, 2000, 3000],
            ),
            (
                vec![Some(3000), Some(1000), Some(2000)],
                vec![500, 1000, 2000],
            ),
            // No room is left between these two.
            (vec![Some(7), None, Some(8)], vec![1000, 2000, 3000]),
            (vec![None, None], vec![1000, 2000]),
        ] {
            assert_eq!(positions(&was), expected, "{was:?}");
        }
    }
}
