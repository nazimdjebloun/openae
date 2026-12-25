//! Reading one folder: its entries sorted folders first, the names the tree
//! hides, and what a `.gitignore` says of them.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

use ignore::Match;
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

/// What of a folder is listed, and in which order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListOptions {
    /// How the entries are ordered.
    pub sort: SortOrder,
    /// List [`BUILD_NAMES`].
    pub build_folders: bool,
    /// List what a `.gitignore` leaves out, marked [`Entry::ignored`].
    pub ignored: bool,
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
    /// Whether a `.gitignore` leaves it out.
    pub ignored: bool,
    /// When the entry last changed, read only for the recently-modified sort.
    /// `None` also when the filesystem would not say.
    pub modified: Option<SystemTime>,
}

/// Reads a folder's visible children, alphabetical ignoring case. Leaves
/// out [`HIDDEN_NAMES`] and whatever a `.gitignore` in the folder or above
/// it ignores, git repo or not.
pub fn read_dir_sorted(dir: &Path) -> io::Result<Vec<Entry>> {
    read_dir_sorted_with(dir, dir, ListOptions::default())
}

/// [`read_dir_sorted`] of `dir`, a folder in the project at `root`, with the
/// user's choice of what is listed.
pub fn read_dir_sorted_with(
    root: &Path,
    dir: &Path,
    options: ListOptions,
) -> io::Result<Vec<Entry>> {
    let listed = fs::read_dir(dir)?;
    let mut rules: Vec<(PathBuf, Gitignore)> = dir
        .ancestors()
        .take_while(|above| *above != root)
        .chain(std::iter::once(root))
        .filter_map(|above| Some((above.to_path_buf(), read_ignore_file(above)?)))
        .collect();
    rules.extend(rules_above(root));
    let rules: Vec<(&Path, &Gitignore)> = rules
        .iter()
        .map(|(folder, rules)| (folder.as_path(), rules))
        .collect();
    // Nothing in an ignored folder can be taken back in, as in git.
    let all_ignored = is_ignored(root, dir, true, &rules);
    let mut entries = Vec::new();
    // An entry that vanished or can't be inspected is skipped.
    for entry in listed.flatten() {
        let name = entry.file_name();
        if is_hidden_name_in(&name, options.build_folders) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let (path, is_dir) = (entry.path(), file_type.is_dir());
        let ignored = all_ignored || verdict(&path, is_dir, &rules);
        if ignored && !options.ignored {
            continue;
        }
        // One more question to the disk for every file, except on Windows.
        let modified = (options.sort == SortOrder::RecentlyModified)
            .then(|| entry.metadata().ok()?.modified().ok())
            .flatten();
        entries.push(Entry {
            name: name.to_string_lossy().into_owned(),
            path,
            is_dir,
            ignored,
            modified,
        });
    }
    sort_entries_with(&mut entries, options.sort);
    Ok(entries)
}

/// The rules of the folders above `root` that apply inside it, the nearest
/// first: up to the top of its repo, which is where git stops.
pub fn rules_above(root: &Path) -> Vec<(PathBuf, Gitignore)> {
    let mut rules = Vec::new();
    let mut inside = root;
    while !inside.join(".git").exists()
        && let Some(above) = inside.parent()
    {
        rules.extend(read_ignore_file(above).map(|found| (above.to_path_buf(), found)));
        inside = above;
    }
    rules
}

/// Whether `path`, in the project at `root`, is ignored or in a folder that
/// is. `rules` are those of the folders above it, the nearest first.
pub(super) fn is_ignored(
    root: &Path,
    path: &Path,
    is_dir: bool,
    rules: &[(&Path, &Gitignore)],
) -> bool {
    if rules.is_empty() {
        return false;
    }
    path.ancestors()
        .take_while(|part| *part != root && part.starts_with(root))
        .any(|part| verdict(part, is_dir || part != path, rules))
}

/// What `rules` say of `path` itself. The nearest file that has a say wins,
/// as in git.
fn verdict(path: &Path, is_dir: bool, rules: &[(&Path, &Gitignore)]) -> bool {
    rules
        .iter()
        .filter(|(folder, _)| path != *folder && path.starts_with(folder))
        .find_map(|(_, rules)| match rules.matched(path, is_dir) {
            Match::None => None,
            Match::Ignore(_) => Some(true),
            Match::Whitelist(_) => Some(false),
        })
        .unwrap_or(false)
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
