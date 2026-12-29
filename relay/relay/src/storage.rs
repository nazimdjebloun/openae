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
const DELIVERY_KEEP_SECS: i64 = 3 * 24 * 3600;

/// SQLite stores signed 64-bit integers; openAE's ids and times fit.
fn sql_time(seconds: u64) -> i64 {
    i64::try_from(seconds).unwrap_or(i64::MAX)
}

fn sql_id(id: u64) -> i64 {
    i64::try_from(id).unwrap_or(i64::MAX)
}

fn id_from_sql(id: i64) -> u64 {
    u64::try_from(id).unwrap_or_default()
}

fn now_sql() -> i64 {
    sql_time(now())
}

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
                params![id, now_sql()],
            )?;
            Ok(added == 1)
        })
        .await
    }

    /// Drops what has run out: old delivery ids, sign-ins and grants never
    /// finished, sessions expired or revoked a while ago.
    pub async fn prune(&self) -> Result<(), StorageError> {
        self.run(|connection| {
            let now = now_sql();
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
                    sql_time(now().saturating_add(ttl))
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
                    params![state, now_sql()],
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
                    sql_id(grant.user.id),
                    grant.user.login,
                    grant.challenge,
                    sql_time(now().saturating_add(ttl))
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
                    params![hash, now_sql()],
                    |row| {
                        Ok(Grant {
                            user: User {
                                id: id_from_sql(row.get(0)?),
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
            let raw = now();
            let now = sql_time(raw);
            connection.execute(
                "INSERT INTO sessions (id, user_id, login, refresh_hash, created_at, refreshed_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
                params![
                    id,
                    sql_id(user.id),
                    user.login,
                    hash,
                    now,
                    sql_time(raw.saturating_add(ttl))
                ],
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
            let raw = now();
            let now = sql_time(raw);
            let found = connection
                .query_row(
                    "SELECT id, user_id, login FROM sessions
                     WHERE refresh_hash = ?1 AND revoked_at IS NULL AND expires_at >= ?2",
                    params![old_hash, now],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            User {
                                id: id_from_sql(row.get(1)?),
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
                    params![new_hash, now, sql_time(raw.saturating_add(ttl)), id],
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
                params![now_sql(), hash],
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
                params![now_sql(), sql_id(user_id)],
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
                    params![id, now_sql()],
                    |_| Ok(()),
                )
                .optional()?;
            Ok(live.is_some())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    struct TestDb {
        folder: PathBuf,
        storage: Option<Storage>,
    }

    impl TestDb {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let folder = std::env::temp_dir().join(format!(
                "openae-relay-storage-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&folder).expect("temp folder");
            let storage = Storage::open(&folder.join("relay.db")).expect("open");
            Self {
                folder,
                storage: Some(storage),
            }
        }

        fn storage(&self) -> &Storage {
            self.storage.as_ref().expect("storage")
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            drop(self.storage.take());
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn user(id: u64) -> User {
        User {
            id,
            login: "octo".to_owned(),
        }
    }

    #[tokio::test]
    async fn deliveries_are_recorded_once_and_old_ones_are_pruned() {
        let db = TestDb::new();
        let storage = db.storage();
        assert!(storage.ready().await);
        assert!(
            storage
                .first_delivery("delivery-1".to_owned())
                .await
                .expect("first")
        );
        assert!(
            !storage
                .first_delivery("delivery-1".to_owned())
                .await
                .expect("second")
        );
        storage
            .connection
            .lock()
            .execute("UPDATE deliveries SET seen_at = 0", [])
            .expect("age delivery");
        storage.prune().await.expect("prune");
        assert!(
            storage
                .first_delivery("delivery-1".to_owned())
                .await
                .expect("after prune")
        );
    }

    #[tokio::test]
    async fn auth_starts_are_single_use_and_expire() {
        let db = TestDb::new();
        let storage = db.storage();
        let start = AuthStart {
            challenge: "challenge".to_owned(),
            port: 43210,
            client_state: "state-value".to_owned(),
        };
        storage
            .put_auth_start("state-1".to_owned(), start.clone(), 60)
            .await
            .expect("put");
        let taken = storage
            .take_auth_start("state-1".to_owned())
            .await
            .expect("take")
            .expect("found");
        assert_eq!(taken.challenge, "challenge");
        assert_eq!(taken.port, 43210);
        assert_eq!(taken.client_state, "state-value");
        assert!(
            storage
                .take_auth_start("state-1".to_owned())
                .await
                .expect("second take")
                .is_none()
        );

        storage
            .put_auth_start("expired".to_owned(), start, 60)
            .await
            .expect("put expired");
        storage
            .connection
            .lock()
            .execute(
                "UPDATE auth_starts SET expires_at = 0 WHERE state = ?1",
                params!["expired"],
            )
            .expect("expire");
        assert!(
            storage
                .take_auth_start("expired".to_owned())
                .await
                .expect("take expired")
                .is_none()
        );
    }

    #[tokio::test]
    async fn grants_are_single_use_and_expire() {
        let db = TestDb::new();
        let storage = db.storage();
        let grant = Grant {
            user: user(4242),
            challenge: "challenge".to_owned(),
        };
        storage
            .put_grant("code-1", grant.clone(), 60)
            .await
            .expect("put");
        let taken = storage
            .take_grant("code-1")
            .await
            .expect("take")
            .expect("found");
        assert_eq!(taken.user, user(4242));
        assert_eq!(taken.challenge, "challenge");
        assert!(storage.take_grant("code-1").await.expect("again").is_none());

        storage
            .put_grant("expired", grant, 60)
            .await
            .expect("put expired");
        storage
            .connection
            .lock()
            .execute("UPDATE grants SET expires_at = 0", [])
            .expect("expire");
        assert!(
            storage
                .take_grant("expired")
                .await
                .expect("take expired")
                .is_none()
        );
    }

    #[tokio::test]
    async fn refresh_rotation_detects_reuse_and_revokes_the_session() {
        let db = TestDb::new();
        let storage = db.storage();
        storage
            .create_session("session-1".to_owned(), user(7), "refresh-1", 3600)
            .await
            .expect("create");
        assert!(
            storage
                .session_live("session-1".to_owned())
                .await
                .expect("live")
        );
        match storage
            .refresh_session("refresh-1", "refresh-2", 3600)
            .await
            .expect("refresh")
        {
            Refreshed::Session { id, user: owner } => {
                assert_eq!(id, "session-1");
                assert_eq!(owner, user(7));
            }
            other => panic!("unexpected refresh: {other:?}"),
        }
        assert!(
            storage
                .session_live("session-1".to_owned())
                .await
                .expect("still live")
        );
        assert!(matches!(
            storage
                .refresh_session("refresh-1", "refresh-3", 3600)
                .await
                .expect("reuse"),
            Refreshed::Reused
        ));
        assert!(
            !storage
                .session_live("session-1".to_owned())
                .await
                .expect("revoked")
        );
        assert!(matches!(
            storage
                .refresh_session("refresh-2", "refresh-4", 3600)
                .await
                .expect("after revoke"),
            Refreshed::Unknown
        ));
    }

    #[tokio::test]
    async fn expired_sessions_are_not_refreshed_or_live() {
        let db = TestDb::new();
        let storage = db.storage();
        storage
            .create_session("old".to_owned(), user(7), "refresh-old", 60)
            .await
            .expect("create");
        storage
            .connection
            .lock()
            .execute("UPDATE sessions SET expires_at = 0", [])
            .expect("expire");
        assert!(!storage.session_live("old".to_owned()).await.expect("live"));
        assert!(matches!(
            storage
                .refresh_session("refresh-old", "refresh-new", 60)
                .await
                .expect("refresh"),
            Refreshed::Unknown
        ));
    }

    #[tokio::test]
    async fn sessions_can_be_revoked_by_refresh_token_or_user() {
        let db = TestDb::new();
        let storage = db.storage();
        for (id, owner, refresh) in [("s1", 1, "r1"), ("s2", 1, "r2"), ("s3", 2, "r3")] {
            storage
                .create_session(id.to_owned(), user(owner), refresh, 3600)
                .await
                .expect("create");
        }
        assert_eq!(
            storage.revoke_by_refresh("r1").await.expect("revoke"),
            Some("s1".to_owned())
        );
        assert!(
            !storage
                .session_live("s1".to_owned())
                .await
                .expect("revoked")
        );
        assert_eq!(
            storage.revoke_by_refresh("missing").await.expect("unknown"),
            None
        );
        assert_eq!(storage.revoke_user(1).await.expect("user"), 1);
        assert_eq!(storage.revoke_user(1).await.expect("again"), 0);
        assert!(
            !storage
                .session_live("s2".to_owned())
                .await
                .expect("revoked")
        );
        assert!(
            storage
                .session_live("s3".to_owned())
                .await
                .expect("other user")
        );
    }

    #[test]
    fn sql_integer_conversions_clamp_instead_of_wrapping() {
        assert_eq!(sql_time(u64::MAX), i64::MAX);
        assert_eq!(sql_id(u64::MAX), i64::MAX);
        assert_eq!(id_from_sql(-1), 0);
        assert_eq!(sql_time(42), 42);
        assert_eq!(id_from_sql(42), 42);
    }
}
