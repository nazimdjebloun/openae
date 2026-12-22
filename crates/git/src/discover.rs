//! Finding the repos inside an opened folder, so a folder of projects (or a
//! repo with nested repos and submodules) shows each one.
//!
//! The walk is shallow and skips what never holds a project of its own:
//! hidden folders, dependency and build output. It stops at the first
//! [`MAX_REPOS`] repos and doesn't look inside a repo it found, other than
//! the opened folder's own.

use std::fs;
use std::path::{Path, PathBuf};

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
    walk(root, 0, &mut found);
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
            return Some(dir);
        }
    }
    None
}

/// `path` or a folder above it is a repo.
pub fn in_repo(path: &Path) -> bool {
    path.ancestors().any(|dir| dir.join(".git").exists())
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth >= MAX_DEPTH || found.len() >= MAX_REPOS {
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
            found.push(child);
        } else {
            walk(&child, depth + 1, found);
        }
    }
}
