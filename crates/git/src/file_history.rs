//! One file's history, followed through renames.
//!
//! Commits are walked newest first from `HEAD`. A commit is kept when the
//! file differs from every parent (git's default simplification, as in the
//! log's path filter). When the file appears in a commit and its first parent
//! lacks it, the commit's diff is checked for a rename to this path; if there
//! is one, older commits are followed under the old name. Like
//! `git log --follow`, one name is tracked at a time, so a commit on a side
//! branch walked after the switch is checked against the old name.

use std::collections::HashSet;

use gix::bstr::ByteSlice;
use gix::revision::walk::Sorting;
use gix::traverse::commit::simple::CommitTimeOrder;

use crate::error::GitError;
use crate::history::{CommitSummary, LogCursor, decorations, entry_at, summary};
use crate::refs::{Upstreams, read_refs_in};
use crate::repo::{RepoInfo, open_gix, read_error};
use crate::status::Change;

/// One commit in a file's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHistoryEntry {
    /// The commit.
    pub commit: CommitSummary,
    /// The file's path at this commit.
    pub path: String,
    /// What the commit did to the file: added, modified, deleted or renamed.
    pub change: Change,
    /// For a rename, the path the file had before this commit.
    pub original_path: Option<String>,
}

/// A page of a file's history, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileHistoryPage {
    /// The commits on this page.
    pub entries: Vec<FileHistoryEntry>,
    /// More commits follow.
    pub has_more: bool,
    /// Where to resume for the next page, when there is one.
    pub next: Option<LogCursor>,
}

/// The commits that changed `path` (repo-relative with `/`), returning at
/// most `limit`. A page carries on from `resume` (the previous page's
/// [`FileHistoryPage::next`]) when given; otherwise it walks from `HEAD` and
/// skips the first `skip` matching commits.
pub fn read_file_history(
    info: &RepoInfo,
    path: &str,
    skip: usize,
    limit: usize,
    resume: Option<&LogCursor>,
) -> Result<FileHistoryPage, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "file history");
    let (starts, mut walked, mut skip, mut current) = match resume {
        Some(cursor) => (
            cursor.frontier.clone(),
            cursor.walked.clone(),
            0,
            cursor
                .follow
                .clone()
                .unwrap_or_else(|| path.trim_matches('/').to_owned()),
        ),
        None => match info.head.commit() {
            Some(head) => (
                vec![head.0],
                HashSet::new(),
                skip,
                path.trim_matches('/').to_owned(),
            ),
            None => return Ok(FileHistoryPage::default()),
        },
    };
    if starts.is_empty() {
        return Ok(FileHistoryPage::default());
    }
    let refs = read_refs_in(&repo, info, Upstreams::Skipped)?;
    let labels = decorations(info, &refs);
    let walk = repo
        .rev_walk(starts.iter().copied())
        .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
        .all()
        .map_err(|err| error(err.to_string()))?;

    let mut page = FileHistoryPage::default();
    // What the walk will want next, kept as it goes: see `LogCursor`.
    let mut waiting: HashSet<gix::ObjectId> = starts.into_iter().collect();
    for step in walk {
        let step = step.map_err(|err| error(err.to_string()))?;
        if walked.contains(&step.id) {
            waiting.remove(&step.id);
            continue;
        }
        let commit = step.object().map_err(|err| error(err.to_string()))?;
        let found = classify(&repo, &commit, &current).map_err(&error)?;
        if found.is_some() && skip == 0 && page.entries.len() == limit {
            // Left unwalked, and its rename not followed yet: it leads the
            // next page.
            page.has_more = true;
            break;
        }
        waiting.remove(&step.id);
        walked.insert(step.id);
        waiting.extend(
            step.parent_ids
                .iter()
                .copied()
                .filter(|parent| !walked.contains(parent)),
        );
        let Some((change, original_path)) = found else {
            continue;
        };
        let at_path = current.clone();
        if let Some(old) = &original_path {
            current = old.clone();
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        page.entries.push(FileHistoryEntry {
            commit: summary(&commit, &labels).map_err(&error)?,
            path: at_path,
            change,
            original_path,
        });
    }
    if page.has_more {
        let mut frontier: Vec<gix::ObjectId> = waiting.into_iter().collect();
        frontier.sort();
        page.next = Some(LogCursor {
            frontier,
            walked,
            follow: Some(current),
        });
    }
    Ok(page)
}

/// What `commit` did to `path`, or `None` if it left it as some parent had it.
fn classify(
    repo: &gix::Repository,
    commit: &gix::Commit<'_>,
    path: &str,
) -> Result<Option<(Change, Option<String>)>, String> {
    let here = entry_at(commit, path)?;
    let mut parents = Vec::new();
    for id in commit.parent_ids() {
        parents.push(
            repo.find_commit(id.detach())
                .map_err(|err| err.to_string())?,
        );
    }
    let Some(first) = parents.first() else {
        return Ok(here.map(|_| (Change::Added, None)));
    };
    let mut first_entry = None;
    for (i, parent) in parents.iter().enumerate() {
        let there = entry_at(parent, path)?;
        if there == here {
            return Ok(None);
        }
        if i == 0 {
            first_entry = there;
        }
    }
    Ok(Some(match (first_entry, here) {
        (_, None) => (Change::Deleted, None),
        (None, Some(_)) => match renamed_from(repo, first, commit, path)? {
            Some(old) => (Change::Renamed, Some(old)),
            None => (Change::Added, None),
        },
        (Some(_), Some(_)) => (Change::Modified, None),
    }))
}

/// The old path, if `commit` renamed something to `path` since `parent`.
fn renamed_from(
    repo: &gix::Repository,
    parent: &gix::Commit<'_>,
    commit: &gix::Commit<'_>,
    path: &str,
) -> Result<Option<String>, String> {
    let old = parent.tree().map_err(|err| err.to_string())?;
    let new = commit.tree().map_err(|err| err.to_string())?;
    let changes = repo
        .diff_tree_to_tree(&old, &new, None::<gix::diff::Options>)
        .map_err(|err| err.to_string())?;
    Ok(changes.into_iter().find_map(|change| match change {
        gix::object::tree::diff::ChangeDetached::Rewrite {
            source_location,
            location,
            copy: false,
            ..
        } if location == path => Some(source_location.to_str_lossy().into_owned()),
        _ => None,
    }))
}
