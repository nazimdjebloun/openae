//! An empty folder for programs that want one when no project is meant.
//!
//! Asked something without a folder, OpenCode takes the user's home and reads
//! all of it, however little the question has to do with files. On a Mac the
//! user is then asked whether openAE may see their contacts, calendars,
//! reminders and documents, as it was openAE that started OpenCode.

use std::path::PathBuf;
use std::sync::OnceLock;

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Makes `folder` the empty one from now on. Later calls are ignored.
pub fn keep_in(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// The empty folder, which is there after this.
pub fn folder() -> PathBuf {
    let folder = FOLDER
        .get()
        .cloned()
        .unwrap_or_else(|| std::env::temp_dir().join("openae-no-project"));
    if let Err(error) = std::fs::create_dir_all(&folder) {
        crate::log::warn(
            "no project",
            format_args!("couldn't make {}: {error}", folder.display()),
        );
    }
    folder
}
