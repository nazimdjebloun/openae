//! The relay's SQLite file. It holds only what the relay can't do without:
//! webhook delivery ids seen (for deduplication), sign-ins halfway, one-time
//! grants and sessions. Codes and refresh tokens are kept as SHA-256 hashes;
//! no GitHub token, payload, source or text from GitHub is stored.

use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension as _, params};

use crate::crypto::{now, sha256};

/// How long a delivery id is remembered. GitHub redelivers within hours.
const DELIVERY_KEEP_SECS: u64 = 3 * 24 * 3600;

/// A storage failure.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// SQLite said no.
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The blocking task died.
    #[error("database task: {0}")]
    Task(String),
}

/// A sign-in on its way through GitHub.
#[derive(Debug, Clone)]
pub struct AuthStart {
    /// openAE's PKCE challenge.
    pub challenge: String,
    /// openAE's loopback port.
    pub port: u16,
    /// openAE's own state, echoed back to it.
    pub client_state: String,
}

/// Who a grant or session belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// GitHub's id for the account.
    pub id: u64,
    /// Its login when it signed in.
    pub login: String,
}

/// A grant openAE can swap for a session.
#[derive(Debug, Clone)]
pub struct Grant {
    /// Its owner.
    pub user: User,
    /// The challenge it was started with.
    pub challenge: String,
}

/// What a refresh did.
#[derive(Debug)]
pub enum Refreshed {
    /// The session, now with the new refresh token.
    Session {
        /// Its id.
        id: String,
        /// Its owner.
        user: User,
    },
    /// No such token, or the session ended.
    Unknown,
    /// A refresh token that was already swapped came back: someone has a
    /// copy. The session is revoked.
    Reused,
}

/// The database, shared by every request.
#[derive(Clone)]
pub struct Storage {
    connection: Arc<Mutex<Connection>>,
}

impl Storage {
    /// Opens (or makes) the database at `path`.
    ///
    /// # Errors
    ///
    /// When SQLite can't open or set it up.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let connection = Connection::open(path)?;
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS deliveries (
                 id TEXT PRIMARY KEY,
                 seen_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS auth_starts (
                 state TEXT PRIMARY KEY,
                 challenge TEXT NOT NULL,
                 port INTEGER NOT NULL,
                 client_state TEXT NOT NULL,
                 expires_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS grants (
                 code_hash BLOB PRIMARY KEY,
                 user_id INTEGER NOT NULL,
                 login TEXT NOT NULL,
                 challenge TEXT NOT NULL,
                 expires_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS sessions (
                 id TEXT PRIMARY KEY,
                 user_id INTEGER NOT NULL,
                 login TEXT NOT NULL,
                 refresh_hash BLOB NOT NULL UNIQUE,
                 previous_hash BLOB,
                 created_at INTEGER NOT NULL,
                 refreshed_at INTEGER NOT NULL,
                 expires_at INTEGER NOT NULL,
                 revoked_at INTEGER
             );
             CREATE INDEX IF NOT EXISTS sessions_user ON sessions (user_id);
             CREATE INDEX IF NOT EXISTS sessions_previous ON sessions (previous_hash);",
        )?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    ) -> Result<T, StorageError> {
        let connection = self.connection.clone();
        tokio::task::spawn_blocking(move || {
            let connection = connection.lock();
            work(&connection)
        })
        .await
        .map_err(|error| StorageError::Task(error.to_string()))?
        .map_err(StorageError::from)
    }

    /// The database answers.
    pub async fn ready(&self) -> bool {
        self.run(|connection| connection.query_row("SELECT 1", [], |_| Ok(())))
            .await
            .is_ok()
    }

    /// Notes delivery `id`: `true` the first time, `false` for a
    /// redelivery.
    pub async fn first_delivery(&self, id: String) -> Result<bool, StorageError> {
        self.run(move |connection| {
            let added = connection.execute(
                "INSERT OR IGNORE INTO deliveries (id, seen_at) VALUES (?1, ?2)",
                params![id, now()],
            )?;
            Ok(added == 1)
        })
        .await
    }

    /// Drops what has run out: old delivery ids, sign-ins and grants never
    /// finished, sessions expired or revoked a while ago.
    pub async fn prune(&self) -> Result<(), StorageError> {
        self.run(|connection| {
            let now = now();
            connection.execute(
                "DELETE FROM deliveries WHERE seen_at < ?1",
                params![now.saturating_sub(DELIVERY_KEEP_SECS)],
            )?;
            connection.execute(
                "DELETE FROM auth_starts WHERE expires_at < ?1",
                params![now],
            )?;
            connection.execute("DELETE FROM grants WHERE expires_at < ?1", params![now])?;
            connection.execute(
                "DELETE FROM sessions WHERE expires_at < ?1 OR revoked_at < ?2",
                params![now, now.saturating_sub(7 * 24 * 3600)],
            )?;
            Ok(())
        })
        .await
    }

    /// Keeps a sign-in under `state` for `ttl` seconds.
    pub async fn put_auth_start(
        &self,
        state: String,
        start: AuthStart,
        ttl: u64,
    ) -> Result<(), StorageError> {
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO auth_starts (state, challenge, port, client_state, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    state,
                    start.challenge,
                    start.port,
                    start.client_state,
                    now() + ttl
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Takes the sign-in under `state`, once.
    pub async fn take_auth_start(&self, state: String) -> Result<Option<AuthStart>, StorageError> {
        self.run(move |connection| {
            let start = connection
                .query_row(
                    "SELECT challenge, port, client_state FROM auth_starts
                     WHERE state = ?1 AND expires_at >= ?2",
                    params![state, now()],
                    |row| {
                        Ok(AuthStart {
                            challenge: row.get(0)?,
                            port: row.get(1)?,
                            client_state: row.get(2)?,
                        })
                    },
                )
                .optional()?;
            connection.execute("DELETE FROM auth_starts WHERE state = ?1", params![state])?;
            Ok(start)
        })
        .await
    }

    /// Keeps a grant (by its code's hash) for `ttl` seconds.
    pub async fn put_grant(&self, code: &str, grant: Grant, ttl: u64) -> Result<(), StorageError> {
        let hash = sha256(code.as_bytes());
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO grants (code_hash, user_id, login, challenge, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    hash,
                    grant.user.id,
                    grant.user.login,
                    grant.challenge,
                    now() + ttl
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Takes the grant for `code`, once.
    pub async fn take_grant(&self, code: &str) -> Result<Option<Grant>, StorageError> {
        let hash = sha256(code.as_bytes());
        self.run(move |connection| {
            let grant = connection
                .query_row(
                    "SELECT user_id, login, challenge FROM grants
                     WHERE code_hash = ?1 AND expires_at >= ?2",
                    params![hash, now()],
                    |row| {
                        Ok(Grant {
                            user: User {
                                id: row.get(0)?,
                                login: row.get(1)?,
                            },
                            challenge: row.get(2)?,
                        })
                    },
                )
                .optional()?;
            connection.execute("DELETE FROM grants WHERE code_hash = ?1", params![hash])?;
            Ok(grant)
        })
        .await
    }

    /// Starts a session for `user` with `refresh` as its refresh token.
    pub async fn create_session(
        &self,
        id: String,
        user: User,
        refresh: &str,
        ttl: u64,
    ) -> Result<(), StorageError> {
        let hash = sha256(refresh.as_bytes());
        self.run(move |connection| {
            let now = now();
            connection.execute(
                "INSERT INTO sessions (id, user_id, login, refresh_hash, created_at, refreshed_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
                params![id, user.id, user.login, hash, now, now + ttl],
            )?;
            Ok(())
        })
        .await
    }

    /// Swaps refresh token `old` for `new`, extending the session by `ttl`.
    pub async fn refresh_session(
        &self,
        old: &str,
        new: &str,
        ttl: u64,
    ) -> Result<Refreshed, StorageError> {
        let (old_hash, new_hash) = (sha256(old.as_bytes()), sha256(new.as_bytes()));
        self.run(move |connection| {
            let now = now();
            let found = connection
                .query_row(
                    "SELECT id, user_id, login FROM sessions
                     WHERE refresh_hash = ?1 AND revoked_at IS NULL AND expires_at >= ?2",
                    params![old_hash, now],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            User {
                                id: row.get(1)?,
                                login: row.get(2)?,
                            },
                        ))
                    },
                )
                .optional()?;
            if let Some((id, user)) = found {
                connection.execute(
                    "UPDATE sessions SET previous_hash = refresh_hash, refresh_hash = ?1,
                     refreshed_at = ?2, expires_at = ?3 WHERE id = ?4",
                    params![new_hash, now, now + ttl, id],
                )?;
                return Ok(Refreshed::Session { id, user });
            }
            let reused = connection.execute(
                "UPDATE sessions SET revoked_at = ?1
                 WHERE previous_hash = ?2 AND revoked_at IS NULL",
                params![now, old_hash],
            )?;
            Ok(if reused > 0 {
                Refreshed::Reused
            } else {
                Refreshed::Unknown
            })
        })
        .await
    }

    /// Ends the session `refresh` belongs to; returns its id.
    pub async fn revoke_by_refresh(&self, refresh: &str) -> Result<Option<String>, StorageError> {
        let hash = sha256(refresh.as_bytes());
        self.run(move |connection| {
            let id: Option<String> = connection
                .query_row(
                    "SELECT id FROM sessions WHERE refresh_hash = ?1",
                    params![hash],
                    |row| row.get(0),
                )
                .optional()?;
            connection.execute(
                "UPDATE sessions SET revoked_at = ?1 WHERE refresh_hash = ?2 AND revoked_at IS NULL",
                params![now(), hash],
            )?;
            Ok(id)
        })
        .await
    }

    /// Ends every session of GitHub account `user_id`.
    pub async fn revoke_user(&self, user_id: u64) -> Result<usize, StorageError> {
        self.run(move |connection| {
            connection.execute(
                "UPDATE sessions SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
                params![now(), user_id],
            )
        })
        .await
    }

    /// Session `id` is live: not revoked, not expired.
    pub async fn session_live(&self, id: String) -> Result<bool, StorageError> {
        self.run(move |connection| {
            let live = connection
                .query_row(
                    "SELECT 1 FROM sessions WHERE id = ?1 AND revoked_at IS NULL AND expires_at >= ?2",
                    params![id, now()],
                    |_| Ok(()),
                )
                .optional()?;
            Ok(live.is_some())
        })
        .await
    }
}
