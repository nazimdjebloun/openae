//! SQLite persistence for openAE-owned conversations.
//!
//! One database holds canonical conversations, provider participations,
//! canonical messages, executions, versioned handoffs, discovered external
//! provider sessions and small preferences. Schema changes go through the
//! versioned list in [`schema`] and are recorded in `schema_migrations`;
//! migrations only ever add to the schema.

mod conversations;
mod discovery;
mod drafts;
mod executions;
mod handoffs;
mod links;
mod messages;
mod participations;
mod preferences;
mod rows;
mod schema;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use host::log::LogErr as _;
use host::owner::Claim;
use parking_lot::Mutex;
use rusqlite::Connection;

use self::schema::apply_migrations;

/// The preference key holding the session list filter.
const SESSION_FILTER_KEY: &str = "session_filter";

/// Everything the session store can fail at.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// SQLite reported an error.
    #[error("session database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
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
    /// Opens (or creates) the SQLite file at `path`, applies pending
    /// migrations and enables WAL plus foreign keys.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        if let Some(parent) = path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let path = path.as_ref();
        // A second openAE on the same database must leave the first one's
        // running turns alone.
        let claim = Claim::take(&path.with_extension("lock"));
        if let Err(err) = &claim {
            host::log::warn(
                "sessions",
                format_args!("couldn't claim the database: {err}"),
            );
        }
        let first = claim.as_ref().map_or(true, Claim::is_first);
        let mut store = Self::from_connection(Connection::open(path)?, true)?;
        store._claim = claim.ok().map(Arc::new);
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
        let connection = Connection::open_in_memory()?;
        Self::from_connection(connection, false)
    }

    fn from_connection(mut connection: Connection, wal: bool) -> Result<Self, SessionError> {
        if wal {
            let _ = connection.pragma_update(None, "journal_mode", "WAL");
            // WAL with NORMAL keeps commits durable across app crashes and
            // skips the per-commit fsync that FULL forces on every message.
            let _ = connection.pragma_update(None, "synchronous", "NORMAL");
        }
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let _ = connection.busy_timeout(std::time::Duration::from_secs(5));
        apply_migrations(&mut connection)?;
        let newest_id = connection.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM sqlite_sequence",
            [],
            |row| row.get(0),
        )?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            newest_id: Arc::new(AtomicI64::new(newest_id)),
            _claim: None,
        })
    }

    /// A new id for a turn, a message or a handoff: larger than every id
    /// before it. It is known without asking the database, so what it stands
    /// for can be shown and referred to before it is stored.
    ///
    /// Ids follow the clock, in microseconds. That keeps them apart from
    /// those of another openAE on the same database, and above the small ones
    /// SQLite counted itself.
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

    /// The highest applied schema migration version.
    pub fn schema_version(&self) -> Result<i64, SessionError> {
        let connection = self.connection.lock();
        let version: Option<i64> =
            connection.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })?;
        Ok(version.unwrap_or(0))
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
