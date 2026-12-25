//! Opening the database file: whose turn it is, a copy before it changes, and
//! bringing it up to date.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use host::log::LogErr as _;
use host::owner::Claim;
use rusqlite::backup::Backup as Copying;
use rusqlite::{Connection, TransactionBehavior};

use super::schema::{self, MIGRATIONS, Migration, Standing};
use super::{SessionError, now_seconds};

/// The folder beside the database that holds the copies made before updates.
const BACKUPS: &str = "backups";
/// How many of those are kept.
const KEPT_BACKUPS: usize = 3;
/// The log SQLite writes ahead shrinks back to this once it is written out.
const LOG_BYTES: i64 = 16 * 1024 * 1024;
/// Statements kept ready to run again. The chats use more than SQLite's 16.
const READY_STATEMENTS: usize = 96;

/// What opening the database is busy with, when that takes a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenStep {
    /// Another openAE is updating it.
    Waiting,
    /// It is copied before it changes.
    BackingUp,
    /// It is brought up to date.
    Updating,
    /// What came out is checked.
    Checking,
}

/// An open database that is up to date.
pub(super) struct Opened {
    pub(super) connection: Connection,
    /// Shows others that it is in use.
    pub(super) claim: Option<Claim>,
}

/// Opens the file at `path`, making it if there is none, and brings it up to
/// date.
pub(super) fn open(path: &Path, tell: &dyn Fn(OpenStep)) -> Result<Opened, SessionError> {
    open_with(path, MIGRATIONS, tell)
}

pub(super) fn open_with(
    path: &Path,
    migrations: &[Migration],
    tell: &dyn Fn(OpenStep),
) -> Result<Opened, SessionError> {
    if let Some(folder) = path.parent()
        && !folder.as_os_str().is_empty()
    {
        fs::create_dir_all(folder)?;
    }
    // One at a time: the next finds the file up to date.
    let _turn = take_turn(path, tell);
    let claim = Claim::take(&path.with_extension("lock"))
        .log_err("sessions", "show that the database is in use");
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    match schema::standing(&connection, migrations)? {
        Standing::Current => {}
        Standing::New => {
            make_shrinkable(&connection)?;
            schema::apply(&mut connection, migrations, 0, || ())?;
        }
        Standing::Behind(version) => {
            // It would go on writing what no longer fits.
            if claim.as_ref().is_some_and(|claim| !claim.is_first()) {
                return Err(SessionError::InUse);
            }
            tell(OpenStep::BackingUp);
            back_up(&connection, path, version)?;
            tell(OpenStep::Updating);
            schema::apply(&mut connection, migrations, version, || {
                tell(OpenStep::Checking);
            })?;
            drop_old_backups(path);
        }
    }
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "journal_size_limit", LOG_BYTES)?;
    // With the log, a crash of openAE still loses nothing, and not every
    // message waits for the disk.
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    prepare(&mut connection)?;
    Ok(Opened { connection, claim })
}

/// A new database that is only in memory.
pub(super) fn open_in_memory() -> Result<Connection, SessionError> {
    let mut connection = Connection::open_in_memory()?;
    make_shrinkable(&connection)?;
    schema::apply(&mut connection, MIGRATIONS, 0, || ())?;
    prepare(&mut connection)?;
    Ok(connection)
}

/// What every connection is set to.
fn prepare(connection: &mut Connection) -> Result<(), SessionError> {
    // Whoever is going to write says so at once, and waits for another openAE
    // on the same database. One that has only read until then is turned away
    // instead: SQLite doesn't let it wait.
    connection.set_transaction_behavior(TransactionBehavior::Immediate);
    connection.pragma_update(None, "foreign_keys", "ON")?;
    // What was deleted is overwritten too.
    connection.pragma_update(None, "secure_delete", "ON")?;
    connection.set_prepared_statement_cache_capacity(READY_STATEMENTS);
    Ok(())
}

/// Lets the file get smaller again. That has to be said before anything is in
/// it.
fn make_shrinkable(connection: &Connection) -> Result<(), SessionError> {
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    Ok(())
}

/// Waits until no other openAE is opening the database at `path`. Ends when
/// what it returns is dropped, or with the process.
fn take_turn(path: &Path, tell: &dyn Fn(OpenStep)) -> Option<File> {
    let turn = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("opening"))
        .log_err("sessions", "take turns opening the database")?;
    if turn.try_lock().is_err() {
        tell(OpenStep::Waiting);
        turn.lock()
            .log_err("sessions", "wait for the other openAE")?;
    }
    Some(turn)
}

/// A copy of the database, made before it was updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    /// The copy.
    pub file: PathBuf,
    /// When it was made, Unix seconds.
    pub made_at: i64,
}

/// The copies there are of the database at `path`, newest first.
pub fn backups(path: &Path) -> Vec<Backup> {
    let Ok(entries) = fs::read_dir(backup_folder(path)) else {
        return Vec::new();
    };
    let mut found: Vec<Backup> = entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.path();
            // `v3-1766595600.db`; one that isn't whole yet ends differently.
            let name = file.file_name()?.to_str()?.strip_suffix(".db")?;
            let made_at = name.rsplit_once('-')?.1.parse().ok()?;
            Some(Backup { file, made_at })
        })
        .collect();
    found.sort_by_key(|backup| std::cmp::Reverse(backup.made_at));
    found
}

fn backup_folder(path: &Path) -> PathBuf {
    path.with_file_name(BACKUPS)
}

fn back_up(connection: &Connection, path: &Path, version: i64) -> Result<(), SessionError> {
    let folder = backup_folder(path);
    fs::create_dir_all(&folder)?;
    let name = format!("v{version}-{}", now_seconds());
    // Under another name until it is whole.
    let part = folder.join(format!("{name}.part"));
    let _ = fs::remove_file(&part);
    {
        let mut copy = Connection::open(&part)?;
        Copying::new(connection, &mut copy)?.run_to_completion(4096, Duration::ZERO, None)?;
    }
    // It must be there before the database changes, a power cut included.
    OpenOptions::new().write(true).open(&part)?.sync_all()?;
    fs::rename(&part, folder.join(format!("{name}.db")))?;
    Ok(())
}

fn drop_old_backups(path: &Path) {
    for old in backups(path).into_iter().skip(KEPT_BACKUPS) {
        fs::remove_file(old.file).log_err("sessions", "delete an old backup");
    }
}

/// Puts `backup` in place of the database at `path`. That one is kept beside
/// it, under the name this returns.
///
/// # Errors
///
/// When another openAE has the database open, or a file can't be moved. The
/// database is then still where it was.
pub fn restore_backup(path: &Path, backup: &Backup) -> Result<PathBuf, SessionError> {
    let _turn = take_turn(path, &|_| ());
    let claim = Claim::take(&path.with_extension("lock"))?;
    if !claim.is_first() {
        return Err(SessionError::InUse);
    }
    let ready = path.with_extension("restoring");
    fs::copy(&backup.file, &ready)?;
    OpenOptions::new().write(true).open(&ready)?.sync_all()?;
    let aside = path.with_file_name(format!("replaced-{}.db", now_seconds()));
    move_database(path, &aside)?;
    if let Err(error) = fs::rename(&ready, path) {
        move_database(&aside, path)?;
        return Err(error.into());
    }
    Ok(aside)
}

/// Moves a database with the log beside it, which holds what was written last.
/// All of it or nothing: a log beside a database it doesn't belong to would
/// spoil that one.
fn move_database(from: &Path, to: &Path) -> io::Result<()> {
    let beside = |path: &Path, ending: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(ending);
        PathBuf::from(name)
    };
    let mut moved = Vec::new();
    for ending in ["-shm", "-wal", ""] {
        match fs::rename(beside(from, ending), beside(to, ending)) {
            Ok(()) => moved.push(ending),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                for ending in moved {
                    fs::rename(beside(to, ending), beside(from, ending))
                        .log_err("sessions", "put the database's log back");
                }
                return Err(error);
            }
        }
    }
    Ok(())
}
