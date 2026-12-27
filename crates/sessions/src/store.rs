//! SQLite persistence for projects and openAE-owned conversations.
//!
//! One database holds the projects and the folders they are worked on in,
//! their conversations with the sessions these have on their providers, their
//! messages, turns and handoffs, and the sessions found on providers. How it
//! is laid out is in `migrations/`; [`opening`] brings an older file up to
//! date. Its names are shorter than those of [`crate::model`]: a conversation
//! is a chat there, an execution a turn and a handoff a switch.

mod conversations;
mod delegations;
mod discovery;
mod drafts;
mod executions;
mod handoffs;
mod links;
mod messages;
mod opening;
mod participations;
mod projects;
mod removal;
mod rows;
mod schema;
#[cfg(test)]
mod tests;
mod titles;
mod usage;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use host::log::LogErr as _;
use host::owner::Claim;
use parking_lot::Mutex;
use rusqlite::Connection;

pub use self::opening::{Backup, OpenStep, backups, restore_backup};
pub use self::projects::{SavedProjects, Worktree, WorktreeSetup};

/// Everything the session store can fail at.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// SQLite reported an error.
    #[error("SQLite reported: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A file of it couldn't be read, written or moved.
    #[error("{0}")]
    File(#[from] std::io::Error),
    /// A newer openAE has written it.
    #[error("a newer openAE saved it (version {found}; this one knows {newest})")]
    TooNew {
        /// Its version.
        found: i64,
        /// The newest one this openAE knows.
        newest: i64,
    },
    /// A build from between two releases made it, and what it lacks is now part
    /// of a file that does more.
    #[error("an unreleased openAE made it (version {found}), which this one can't update")]
    InBetween {
        /// Its version.
        found: i64,
    },
    /// The file is something else.
    #[error("the file isn't a database of openAE")]
    NotOurs,
    /// Another openAE works with it, which an update would get in the way of.
    #[error("another openAE is open; close it first")]
    InUse,
    /// An update left rows whose other half is missing, and was undone.
    #[error("the update lost track of something in {tables}, so it was undone")]
    Astray {
        /// The tables those rows are in.
        tables: String,
    },
    /// A requested row does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// A native session id is already linked to another conversation.
    #[error("provider session {provider_id}:{native_session_id} is already linked")]
    AlreadyLinked {
        /// Provider that owns the session.
        provider_id: String,
        /// Provider native session id.
        native_session_id: String,
    },
}

/// The error of a turn that was running when openAE closed.
pub const CLOSED_DURING_TURN: &str = "openAE closed before this turn finished.";

/// The error of a provider switch that was being prepared when openAE closed.
pub const CLOSED_DURING_SWITCH: &str = "openAE closed before the provider switch finished.";

/// Generates a new openAE conversation id. The identity is openAE's own and never
/// changes when the conversation moves between providers.
pub fn new_conversation_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("conv-{nanos:x}-{seq:x}")
}

/// A cloneable handle to the session database.
#[derive(Clone)]
pub struct SessionStore {
    connection: Arc<Mutex<Connection>>,
    /// The newest row id given out.
    newest_id: Arc<AtomicI64>,
    /// Shows other running copies of openAE that this database is in use.
    _claim: Option<Arc<Claim>>,
}

impl SessionStore {
    /// Opens the database at `path`, making it if there is none, and brings an
    /// older one up to date.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        Self::open_telling(path, |_| ())
    }

    /// [`Self::open`], saying what it is busy with when an update makes that
    /// take a while.
    pub fn open_telling(
        path: impl AsRef<Path>,
        tell: impl Fn(OpenStep),
    ) -> Result<Self, SessionError> {
        let opened = opening::open(path.as_ref(), &tell)?;
        // A second openAE on the same database must leave the first one's
        // running turns alone.
        let first = opened.claim.as_ref().is_none_or(Claim::is_first);
        let store = Self::over(opened.connection, opened.claim)?;
        if !first {
            return Ok(store);
        }
        // Opening an existing database file starts a new process lifetime:
        // in-flight work left by a previous run cannot keep running here, so
        // keep it in history as interrupted/failed instead of blocking new
        // turns or leaving a permanently preparing handoff.
        let now = now_seconds();
        store
            .interrupt_stale_executions(CLOSED_DURING_TURN, now)
            .log_err("sessions", "close turns left running");
        store
            .fail_stale_handoffs(CLOSED_DURING_SWITCH, now)
            .log_err("sessions", "close provider switches left running");
        store
            .interrupt_stale_activities(now)
            .log_err("sessions", "close activities left running");
        Ok(store)
    }

    /// Opens a fresh in-memory database, for tests and previews.
    pub fn open_in_memory() -> Result<Self, SessionError> {
        Self::over(opening::open_in_memory()?, None)
    }

    fn over(connection: Connection, claim: Option<Claim>) -> Result<Self, SessionError> {
        let newest_id = connection.query_row(
            "SELECT MAX((SELECT COALESCE(MAX(id), 0) FROM checkouts),
                        (SELECT COALESCE(MAX(id), 0) FROM chat_sessions),
                        (SELECT COALESCE(MAX(id), 0) FROM turns),
                        (SELECT COALESCE(MAX(id), 0) FROM messages),
                        (SELECT COALESCE(MAX(id), 0) FROM switches))",
            [],
            |row| row.get(0),
        )?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            newest_id: Arc::new(AtomicI64::new(newest_id)),
            _claim: claim.map(Arc::new),
        })
    }

    /// A new id for a turn, a message or a handoff: larger than every id
    /// before it. It is known without asking the database, so what it stands
    /// for can be shown and referred to before it is stored.
    ///
    /// Ids follow the clock, in microseconds. That keeps them apart from
    /// those of another openAE on the same database.
    pub fn new_id(&self) -> i64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_micros() as i64);
        let next = |newest: i64| now.max(newest + 1);
        next(
            self.newest_id
                .update(Ordering::Relaxed, Ordering::Relaxed, next),
        )
    }
}

fn clamp_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}
