//! Re-reading only some paths and merging them into the last status.

use gix::bstr::{BString, ByteSlice};
use gix::status::UntrackedFiles;

use files_core::file_tree::IGNORE_FILE;

use super::{Files, read_worktree_status_in};
use crate::error::GitError;
use crate::repo::{RepoInfo, read_error};
use crate::{FileEntry, WorktreeStatus};

/// How many paths one partial read names before nearby ones are merged into
/// their folder: each name costs a little for every index entry.
pub(super) const MAX_PATHSPECS: usize = 64;

/// The last status with the work tree side of `paths` (repo-relative with
/// `/`) read again. A path names a file or a folder (everything under it);
/// `""` names the whole work tree, which reads everything.
///
/// The staged side is kept as it was: only a change to the index can move it,
/// and that reads everything.
pub(crate) fn refresh_paths_in(
    repo: &gix::Repository,
    info: &RepoInfo,
    prev: &WorktreeStatus,
    paths: Vec<String>,
) -> Result<WorktreeStatus, GitError> {
    let paths = collapse(paths.into_iter().map(ruled_by).collect(), MAX_PATHSPECS);
    if paths.is_empty() {
        return Ok(prev.clone());
    }
    if paths.iter().any(String::is_empty) {
        return read_worktree_status_in(repo, info);
    }
    let read_error = read_error(repo, "status");
    // From the top of the work tree, and taken literally: a name may hold
    // `*` or `[`.
    let specs: Vec<BString> = paths
        .iter()
        .map(|path| format!(":(top,literal){path}").into())
        .collect();
    let items = repo
        .status(gix::progress::Discard)
        .map_err(|err| read_error(err.to_string()))?
        .untracked_files(UntrackedFiles::Files)
        // Without `HEAD` against the index: that side is kept from `prev`.
        .into_index_worktree_iter(specs.clone())
        .map_err(|err| read_error(err.to_string()))?;
    let mut fresh = Files::default();
    for item in items {
        fresh.unstaged(&item.map_err(|err| read_error(err.to_string()))?);
    }

    // The status matched the paths with gix's own rules (case folding
    // included); the merge must use the same ones.
    let index = repo
        .index_or_empty()
        .map_err(|err| read_error(err.to_string()))?;
    let mut matched = repo
        .pathspec(
            false,
            &specs,
            true,
            &index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
        )
        .map_err(|err| read_error(err.to_string()))?;
    let mut files = Files::default();
    for old in &prev.files {
        let mut entry = old.clone();
        if matched.is_included(entry.path.as_bytes().as_bstr(), Some(false)) {
            clear_worktree_side(&mut entry);
        }
        files.0.insert(entry.path.clone(), entry);
    }
    for (path, new) in fresh.0 {
        let entry = files.entry(path.as_bytes().as_bstr());
        entry.unstaged = new.unstaged;
        entry.unstaged_mode_change = new.unstaged_mode_change;
        entry.untracked = new.untracked;
        entry.conflict = new.conflict;
        entry.submodule |= new.submodule;
        if entry.index_blob.is_none() {
            entry.index_blob = new.index_blob;
        }
    }
    Ok(files.finish())
}

/// What a change to `path` can move: a `.gitignore` decides about everything
/// next to it and below, anything else only about itself.
fn ruled_by(path: String) -> String {
    match path.rsplit_once('/') {
        Some((folder, IGNORE_FILE)) => folder.to_owned(),
        None if path == IGNORE_FILE => String::new(),
        _ => path,
    }
}

/// Forgets what the work tree side of a status said about `entry`, which is
/// read again. The index side stays. Conflicts come from the index too, but
/// are reported with the work tree side, so they are read again with it.
pub(super) fn clear_worktree_side(entry: &mut FileEntry) {
    entry.unstaged = None;
    entry.unstaged_mode_change = false;
    entry.untracked = false;
    entry.conflict = None;
    // Only the staged side sets the blob for sure; the work tree side sets
    // it again if the file still differs.
    if entry.staged.is_none() {
        entry.index_blob = None;
    }
}

/// Repo-relative paths (`/`-separated), each once, with paths inside a listed
/// folder dropped, and the deepest moved up to their folders until at most
/// `max` are left. `""` (everything) when even the top level has too many.
pub(super) fn collapse(mut paths: Vec<String>, max: usize) -> Vec<String> {
    loop {
        // By components, so a folder sorts right before what is in it
        // (`a`, `a/b`, `a-b`, where plain string order puts `a-b` between).
        paths.sort_by(|a, b| a.split('/').cmp(b.split('/')));
        paths.dedup();
        let mut kept: Vec<String> = Vec::with_capacity(paths.len());
        for path in paths {
            let inside_kept = kept.last().is_some_and(|folder| {
                folder.is_empty()
                    || path
                        .strip_prefix(folder.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            });
            if !inside_kept {
                kept.push(path);
            }
        }
        if kept.len() <= max || kept.iter().any(String::is_empty) {
            return kept;
        }
        let depth = |path: &str| path.split('/').count();
        let deepest = kept.iter().map(|path| depth(path)).max().unwrap_or(0);
        if deepest <= 1 {
            return vec![String::new()];
        }
        paths = kept
            .into_iter()
            .map(|path| {
                if depth(&path) == deepest {
                    path.rsplit_once('/')
                        .map_or_else(String::new, |(folder, _)| folder.to_owned())
                } else {
                    path
                }
            })
            .collect();
    }
}
