//! Finding the repos inside an opened folder, so a folder of projects (or a
//! repo with nested repos and submodules) shows each one.
//!
//! The walk is shallow and skips what never holds a project of its own:
//! hidden folders, dependency and build output. It stops at the first
//! [`MAX_REPOS`] repos and doesn't look inside a repo it found, other than
//! the opened folder's own. The opened repo's own worktrees aren't listed: they
//! are other folders of the same repo, not repos inside it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::checkouts::common_dir_of;

/// How far below the opened folder a repo is looked for.
pub const MAX_DEPTH: usize = 3;
/// At most this many repos are listed.
pub const MAX_REPOS: usize = 32;

/// Folders never walked into: dependencies, build output, caches.
const SKIP: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    "vendor",
    "bin",
    "obj",
    "__pycache__",
    "venv",
];

/// The repos strictly below `root`, up to [`MAX_DEPTH`] folders down, in
/// path order. A folder holding `.git` (a folder, or a file as worktrees
/// and submodules have) is a repo.
pub fn find_repos(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(root, 0, common_dir_of(root).as_deref(), &mut found);
    found.sort();
    found
}

/// The repo below `root` that holds `path`, as [`find_repos`] would find it.
pub fn repo_inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let mut dir = root.to_path_buf();
    for part in path.strip_prefix(root).ok()?.components().take(MAX_DEPTH) {
        let name = part.as_os_str().to_string_lossy();
        if name.starts_with('.') || SKIP.contains(&name.as_ref()) {
            return None;
        }
        dir.push(part);
        if dir.join(".git").exists() {
            return (!is_worktree_of(&dir, common_dir_of(root).as_deref())).then_some(dir);
        }
    }
    None
}

/// `dir`, the top of a repo, is a worktree of the one whose git data is in
/// `common`.
fn is_worktree_of(dir: &Path, common: Option<&Path>) -> bool {
    common.is_some() && dir.join(".git").is_file() && common_dir_of(dir).as_deref() == common
}

/// `path` or a folder above it is a repo.
pub fn in_repo(path: &Path) -> bool {
    path.ancestors().any(|dir| dir.join(".git").exists())
}

fn walk(dir: &Path, depth: usize, common: Option<&Path>, found: &mut Vec<PathBuf>) {
    if depth >= MAX_DEPTH || found.len() >= MAX_REPOS {
        return;
    }
    // A Mac keeps what programs store in there, and asks the user before their
    // calendars and contacts are looked into.
    if cfg!(target_os = "macos")
        && std::env::var_os("HOME").is_some_and(|home| dir == Path::new(&home).join("Library"))
    {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.') && !SKIP.contains(&name.as_ref())
        })
        .map(|entry| entry.path())
        .collect();
    children.sort();
    for child in children {
        if found.len() >= MAX_REPOS {
            return;
        }
        if child.join(".git").exists() {
            if !is_worktree_of(&child, common) {
                found.push(child);
            }
        } else {
            walk(&child, depth + 1, common, found);
        }
    }
}
