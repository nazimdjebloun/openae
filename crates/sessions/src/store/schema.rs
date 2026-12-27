//! The database's versions, and how an older one catches up.
//!
//! - `migrations/` holds the baseline and every released migration.
//! - `migrations/unreleased/` holds changes made before openAE's first release.
//!   They are ordinary numbered migrations while in development, so builds can
//!   upgrade each other's databases, and are folded into the first release
//!   migration together with the baseline. See
//!   `migrations/unreleased/README.md` for the rules.
//!
//! Each version is a file in `migrations/`, numbered from the baseline on.
//! The number of the last one applied is the file's `user_version`.
//!
//! Until openAE's first release, a change to the database is a new small file
//! in `migrations/unreleased/`, listed after the baseline, for those who build
//! openAE themselves. At the release they are folded into the baseline's
//! release file, which keeps the highest number of those it replaces:
//! `0002_v0.1.0.sql` for what were versions 1 and 2. A database at that number
//! needs nothing then, and one at a number that is gone is refused
//! ([`SessionError::InBetween`]).
//! From then on, a file that was released never changes, and is named after the
//! release it came with.

use rusqlite::Connection;

use super::SessionError;

/// One version of the database.
pub(super) struct Migration {
    pub(super) version: i64,
    pub(super) sql: &'static str,
}

/// Every version, oldest first. The first one makes a new database.
pub(super) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../../migrations/0001_baseline.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("../../migrations/unreleased/0002_permissions.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("../../migrations/unreleased/0003_delegations.sql"),
    },
];

/// Marks a file as openAE's: "oAE1".
const APPLICATION_ID: i64 = 0x6f41_4531;

/// How far a database is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// There is nothing in it yet.
    New,
    /// It is as `migrations` leave it.
    Current,
    /// It is at this version, and some are missing.
    Behind(i64),
}

/// Says what `connection` needs, and refuses what openAE can't or mustn't
/// touch.
pub(super) fn standing(
    connection: &Connection,
    migrations: &[Migration],
) -> Result<Standing, SessionError> {
    let number = |pragma: &str| connection.pragma_query_value(None, pragma, |row| row.get(0));
    let version: i64 = number("user_version")?;
    let owner: i64 = number("application_id")?;
    let tables: i64 =
        connection.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if version == 0 && owner == 0 && tables == 0 {
        return Ok(Standing::New);
    }
    if owner != APPLICATION_ID {
        return Err(SessionError::NotOurs);
    }
    let newest = migrations.last().map_or(0, |last| last.version);
    match version {
        found if found > newest => Err(SessionError::TooNew { found, newest }),
        found if found == newest => Ok(Standing::Current),
        found if migrations.iter().any(|known| known.version == found) => {
            Ok(Standing::Behind(found))
        }
        found => Err(SessionError::InBetween { found }),
    }
}

/// Applies the versions after `from`, all of them or none, and says when what
/// came out is being checked.
///
/// Foreign keys are off meanwhile. A table that others refer to is rebuilt by
/// dropping it, which would delete their rows along with it.
pub(super) fn apply(
    connection: &mut Connection,
    migrations: &[Migration],
    from: i64,
    checking: impl FnOnce(),
) -> Result<(), SessionError> {
    connection.pragma_update(None, "foreign_keys", "OFF")?;
    let applied = apply_in_one(connection, migrations, from, checking);
    connection.pragma_update(None, "foreign_keys", "ON")?;
    applied
}

fn apply_in_one(
    connection: &mut Connection,
    migrations: &[Migration],
    from: i64,
    checking: impl FnOnce(),
) -> Result<(), SessionError> {
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
    for migration in migrations.iter().filter(|next| next.version > from) {
        tx.execute_batch(migration.sql)?;
        tx.pragma_update(None, "user_version", migration.version)?;
    }
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    checking();
    let astray = {
        let mut check = tx.prepare("PRAGMA foreign_key_check")?;
        let mut rows = check.query([])?;
        let mut tables = std::collections::BTreeSet::new();
        while let Some(row) = rows.next()? {
            tables.insert(row.get::<_, String>(0)?);
        }
        tables
    };
    if !astray.is_empty() {
        let tables = astray.into_iter().collect::<Vec<_>>().join(", ");
        return Err(SessionError::Astray { tables });
    }
    tx.commit()?;
    Ok(())
}
