//! Reading one folder: its entries sorted folders first, the names the tree
//! hides, and its `.gitignore`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

use ignore::WalkBuilder;
use ignore::gitignore::Gitignore;

/// Folder names never shown in the tree, nor reported as changes.
pub const HIDDEN_NAMES: [&str; 3] = [".git", "target", "node_modules"];

/// The build folders among [`HIDDEN_NAMES`]: hidden by default, shown when
/// the user turns "show build folders" on. `.git` never shows.
pub const BUILD_NAMES: [&str; 2] = ["target", "node_modules"];

/// The file that holds a folder's ignore rules.
pub const IGNORE_FILE: &str = ".gitignore";

/// Whether a file or folder with this name is left out of the tree.
pub fn is_hidden_name(name: &OsStr) -> bool {
    HIDDEN_NAMES.iter().any(|hidden| name == *hidden)
}

/// Whether `name` is a build folder the user opted to show.
pub fn is_build_name(name: &OsStr) -> bool {
    BUILD_NAMES.iter().any(|hidden| name == *hidden)
}

/// Whether a file or folder with this name is left out of the tree, given
/// the "show build folders" choice.
pub fn is_hidden_name_in(name: &OsStr, show_build_folders: bool) -> bool {
    is_hidden_name(name) && !(show_build_folders && is_build_name(name))
}

/// How a folder's entries are ordered. Folders always come first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortOrder {
    /// Case-insensitive name.
    #[default]
    Name,
    /// Most recently changed first.
    RecentlyModified,
    /// By file extension, then name.
    Extension,
}

/// One child of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Full path.
    pub path: PathBuf,
    /// File name for display; lossy if the name isn't valid Unicode.
    pub name: String,
    /// True for folders. A symlink counts as a file, whatever it points to.
    pub is_dir: bool,
    /// When the entry last changed, for the recently-modified sort. `None`
    /// when the filesystem would not say.
    pub modified: Option<SystemTime>,
}

/// Reads a folder's visible children, alphabetical ignoring case. Leaves
/// out [`HIDDEN_NAMES`] and whatever a `.gitignore` in the folder or above
/// it ignores, git repo or not.
pub fn read_dir_sorted(dir: &Path) -> io::Result<Vec<Entry>> {
    read_dir_sorted_with(dir, SortOrder::Name, false)
}

/// [`read_dir_sorted`] with the user's sort order and build-folder choice.
pub fn read_dir_sorted_with(
    dir: &Path,
    sort: SortOrder,
    show_build_folders: bool,
) -> io::Result<Vec<Entry>> {
    // The walk reports an unreadable folder as one more item; reading it
    // here first turns that into the error.
    fs::read_dir(dir)?;
    let walk = WalkBuilder::new(dir)
        .max_depth(Some(1))
        .standard_filters(false)
        .hidden(false)
        .git_ignore(true)
        .parents(true)
        .require_git(false)
        .build();
    let mut entries = Vec::new();
    // An entry that vanished or can't be inspected is skipped.
    for entry in walk.flatten() {
        if entry.depth() == 0 || is_hidden_name_in(entry.file_name(), show_build_folders) {
            continue;
        }
        let Some(file_type) = entry.file_type() else {
            continue;
        };
        let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
        entries.push(Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.into_path(),
            is_dir: file_type.is_dir(),
            modified,
        });
    }
    sort_entries_with(&mut entries, sort);
    Ok(entries)
}

/// The rules in `dir`'s `.gitignore`, if it has one. Lines that don't parse
/// are skipped.
pub fn read_ignore_file(dir: &Path) -> Option<Gitignore> {
    let path = dir.join(IGNORE_FILE);
    if !path.is_file() {
        return None;
    }
    let (rules, _errors) = Gitignore::new(path);
    (!rules.is_empty()).then_some(rules)
}

/// Folders first, then case-insensitive name; exact name breaks ties so the
/// order never depends on the order the OS listed them in.
pub fn sort_entries(entries: &mut [Entry]) {
    sort_entries_with(entries, SortOrder::Name);
}

/// [`sort_entries`] in the given order. Folders always come first, and the
/// exact name breaks remaining ties.
pub fn sort_entries_with(entries: &mut [Entry], sort: SortOrder) {
    match sort {
        SortOrder::Name => {
            entries.sort_by_cached_key(|entry| {
                (!entry.is_dir, entry.name.to_lowercase(), entry.name.clone())
            });
        }
        SortOrder::RecentlyModified => {
            entries.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| b.modified.cmp(&a.modified))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
        SortOrder::Extension => {
            entries.sort_by_cached_key(|entry| {
                (
                    !entry.is_dir,
                    entry
                        .path
                        .extension()
                        .map(|ext| ext.to_string_lossy().to_lowercase())
                        .unwrap_or_default(),
                    entry.name.to_lowercase(),
                    entry.name.clone(),
                )
            });
        }
    }
}
