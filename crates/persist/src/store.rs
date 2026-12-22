//! Small persistence helpers: JSON written atomically (a unique temp file
//! renamed into place), copies of unreadable files set aside as `<path>.bak`,
//! and a clock for timestamps.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

use serde::Serialize;

/// Counter for temp file names, so concurrent savers never collide.
static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `<path>.bak`, where a file that couldn't be read is kept.
pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    PathBuf::from(name)
}

/// Moves `path` aside to [`backup_path`], best effort.
pub fn set_aside(path: &Path) {
    let _ = fs::rename(path, backup_path(path));
}

/// Writes `value` to `path` as pretty JSON atomically, creating the folder
/// if needed. The rename over `path` is the commit point, so a crash or a
/// failed write leaves the old file intact.
pub fn write_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        SAVE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = PathBuf::from(temp);
    fs::write(&temp, text)?;
    match fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            Err(err)
        }
    }
}

/// Seconds since the Unix epoch, or 0 if the clock is before it.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}
