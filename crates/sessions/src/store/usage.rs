//! What turns used.
//!
//! Agents report what a session used in all, and some also what the last turn
//! did. So the session keeps the total it was last heard to have, and a turn
//! used what came on top of that. When the total before a turn isn't known,
//! neither is what the turn used, and nothing is stored for it.

use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::{SessionError, SessionStore, clamp_i64};
use crate::model::{SessionUsage, Tokens};

/// The total of a session, kept as JSON with it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Counted {
    /// The turn it was last reported in; 0 for none.
    turn: i64,
    /// The total that turn started from, if known.
    before: Option<SessionUsage>,
    now: SessionUsage,
}

/// The total of a session nothing was said in.
const NOTHING: SessionUsage = SessionUsage {
    cost_usd: Some(0.),
    tokens: Tokens {
        input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
        reasoning: 0,
    },
};

/// Two sums of the same costs may differ by this.
const ROUNDING: f64 = 1e-9;

impl SessionUsage {
    /// Whether this can't be a later total than `other`: the agent has started
    /// counting anew, or this is old news.
    fn is_below(&self, other: &Self) -> bool {
        let cheaper = match (self.cost_usd, other.cost_usd) {
            (Some(now), Some(then)) => now + ROUNDING < then,
            _ => false,
        };
        cheaper
            || self.tokens.input < other.tokens.input
            || self.tokens.output < other.tokens.output
    }

    /// What came on top of `before`.
    fn since(&self, before: &Self) -> Self {
        let (now, then) = (self.tokens, before.tokens);
        Self {
            cost_usd: self
                .cost_usd
                .zip(before.cost_usd)
                .map(|(now, then)| (now - then).max(0.)),
            tokens: Tokens {
                input: now.input.saturating_sub(then.input),
                output: now.output.saturating_sub(then.output),
                cache_read: now.cache_read.saturating_sub(then.cache_read),
                cache_write: now.cache_write.saturating_sub(then.cache_write),
                reasoning: now.reasoning.saturating_sub(then.reasoning),
            },
        }
    }

    fn plus(&self, more: &Self) -> Self {
        let (all, more_tokens) = (self.tokens, more.tokens);
        Self {
            cost_usd: self
                .cost_usd
                .zip(more.cost_usd)
                .map(|(all, more)| all + more),
            tokens: Tokens {
                input: all.input.saturating_add(more_tokens.input),
                output: all.output.saturating_add(more_tokens.output),
                cache_read: all.cache_read.saturating_add(more_tokens.cache_read),
                cache_write: all.cache_write.saturating_add(more_tokens.cache_write),
                reasoning: all.reasoning.saturating_add(more_tokens.reasoning),
            },
        }
    }
}

impl SessionStore {
    /// Stores what `turn` used so far, now that its session is at `total`.
    /// `tokens` are those of the turn, from an agent that tells them; they are
    /// added to what it told of the turn before. Does nothing when the turn is
    /// gone.
    pub fn record_usage(
        &self,
        turn: i64,
        total: &SessionUsage,
        tokens: Option<&Tokens>,
    ) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        let found: Option<(i64, Option<String>, bool)> = tx
            .prepare_cached(
                "SELECT s.id, s.usage_total,
                        c.adopted = 0 AND NOT EXISTS (
                            SELECT 1 FROM turns WHERE session_id = s.id AND id < t.id)
                 FROM turns t
                 JOIN chat_sessions s ON s.id = t.session_id
                 JOIN chats c ON c.id = t.chat_id
                 WHERE t.id = ?1",
            )?
            .query_row(params![turn], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let Some((session, counted, first)) = found else {
            return Ok(());
        };
        let mut before = match read(counted) {
            Some(counted) if counted.turn == turn => counted.before,
            Some(counted) => Some(counted.now),
            None => first.then_some(NOTHING),
        };
        if before.is_some_and(|before| total.is_below(&before)) {
            before = Some(NOTHING);
        }
        let counted = Counted {
            turn,
            before,
            now: *total,
        };
        write(&tx, session, &counted)?;
        let used = before.map(|before| total.since(&before));
        tx.prepare_cached("UPDATE turns SET cost_usd = ?2 WHERE id = ?1")?
            .execute(params![turn, used.and_then(|used| used.cost_usd)])?;
        let (set, tokens) = match tokens {
            Some(tokens) => (
                "tokens_input = COALESCE(tokens_input, 0) + ?2,
                 tokens_output = COALESCE(tokens_output, 0) + ?3,
                 tokens_cache_read = COALESCE(tokens_cache_read, 0) + ?4,
                 tokens_cache_write = COALESCE(tokens_cache_write, 0) + ?5,
                 tokens_reasoning = COALESCE(tokens_reasoning, 0) + ?6",
                Some(*tokens),
            ),
            None => (
                "tokens_input = ?2, tokens_output = ?3, tokens_cache_read = ?4,
                 tokens_cache_write = ?5, tokens_reasoning = ?6",
                used.map(|used| used.tokens),
            ),
        };
        let count = |of: fn(&Tokens) -> u64| tokens.as_ref().map(|tokens| clamp_i64(of(tokens)));
        tx.prepare_cached(&format!("UPDATE turns SET {set} WHERE id = ?1"))?
            .execute(params![
                turn,
                count(|tokens| tokens.input),
                count(|tokens| tokens.output),
                count(|tokens| tokens.cache_read),
                count(|tokens| tokens.cache_write),
                count(|tokens| tokens.reasoning),
            ])?;
        tx.commit()?;
        Ok(())
    }

    /// Takes over the totals of `sessions` of a provider, by its own names for
    /// them, while no turn runs in them: what was used outside openAE belongs
    /// to none of its turns.
    pub fn note_usage(
        &self,
        provider: &str,
        sessions: &[(String, SessionUsage)],
    ) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        for (native, total) in sessions {
            let found: Option<(i64, Option<String>)> = tx
                .prepare_cached(
                    "SELECT id, usage_total FROM chat_sessions
                     WHERE provider = ?1 AND native_id = ?2",
                )?
                .query_row(params![provider, native], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            let Some((session, counted)) = found else {
                continue;
            };
            let counted = match read(counted) {
                Some(known) if known.now == *total || total.is_below(&known.now) => continue,
                Some(known) => Counted {
                    before: known
                        .before
                        .map(|before| before.plus(&total.since(&known.now))),
                    now: *total,
                    ..known
                },
                None => Counted {
                    turn: 0,
                    before: None,
                    now: *total,
                },
            };
            write(&tx, session, &counted)?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn read(counted: Option<String>) -> Option<Counted> {
    serde_json::from_str(&counted?).ok()
}

fn write(connection: &Connection, session: i64, counted: &Counted) -> Result<(), SessionError> {
    let counted = serde_json::to_string(counted).map_err(std::io::Error::from)?;
    connection
        .prepare_cached("UPDATE chat_sessions SET usage_total = ?1 WHERE id = ?2")?
        .execute(params![counted, session])?;
    Ok(())
}
