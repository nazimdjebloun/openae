//! One commit's detail, and the files changed between two trees with their
//! lines counted.

use gix::bstr::ByteSlice;

use super::{decorations, summary};
use crate::CommitSummary;
use crate::error::GitError;
use crate::refs::{Upstreams, read_refs_in};
use crate::repo::{CommitId, RepoInfo, open_gix, read_error};
use crate::status::Change;

/// One commit with its full message and changed files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    /// What the log shows for it.
    pub summary: CommitSummary,
    /// The whole message, trailing whitespace removed.
    pub message: String,
    /// Its changes against the first parent, or against an empty tree for a
    /// root commit. Merges show the first-parent diff, as GitHub does.
    pub diff: TreeDiff,
}

/// The files changed between two trees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeDiff {
    /// Changed files, sorted by path.
    pub files: Vec<ChangedFile>,
    /// Totals over `files`.
    pub stats: DiffStats,
}

/// One file in a [`TreeDiff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// Repo-relative with `/`: the new path for a rename.
    pub path: String,
    /// The old path of a rename or copy.
    pub original_path: Option<String>,
    /// What happened to it.
    pub change: Change,
    /// Lines added; 0 for a binary file.
    pub additions: usize,
    /// Lines removed; 0 for a binary file.
    pub deletions: usize,
    /// Either side is binary, so lines weren't counted.
    pub binary: bool,
}

/// Totals for a [`TreeDiff`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    /// Files changed.
    pub files: usize,
    /// Lines added.
    pub additions: usize,
    /// Lines removed.
    pub deletions: usize,
    /// Files renamed (a subset of `files`).
    pub renames: usize,
}

/// Reads one commit with its diff against its first parent.
pub fn read_commit(info: &RepoInfo, id: CommitId) -> Result<CommitDetail, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "commit");
    let refs = read_refs_in(&repo, info, Upstreams::Skipped)?;
    let labels = decorations(info, &refs);
    let commit = repo
        .find_commit(id.0)
        .map_err(|err| error(err.to_string()))?;
    let summary = summary(&commit, &labels).map_err(&error)?;
    let message = commit
        .message_raw()
        .map_err(|err| error(err.to_string()))?
        .to_str_lossy()
        .trim_end()
        .to_owned();
    let parent = summary.parents.first().copied();
    let diff = diff_commits(&repo, parent, id).map_err(&error)?;
    Ok(CommitDetail {
        summary,
        message,
        diff,
    })
}

/// A commit's whole message, trailing whitespace removed. Cheaper than
/// [`read_commit`]: no diff.
pub fn read_message(info: &RepoInfo, id: CommitId) -> Result<String, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "commit");
    let commit = repo
        .find_commit(id.0)
        .map_err(|err| error(err.to_string()))?;
    Ok(commit
        .message_raw()
        .map_err(|err| error(err.to_string()))?
        .to_str_lossy()
        .trim_end()
        .to_owned())
}

/// The files changed from `from` to `to`.
pub fn compare(info: &RepoInfo, from: CommitId, to: CommitId) -> Result<TreeDiff, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "comparison");
    diff_commits(&repo, Some(from), to).map_err(error)
}

pub(super) fn diff_commits(
    repo: &gix::Repository,
    from: Option<CommitId>,
    to: CommitId,
) -> Result<TreeDiff, String> {
    let tree_of = |id: CommitId| {
        repo.find_commit(id.0)
            .and_then(|c| c.tree())
            .map_err(|err| err.to_string())
    };
    let new = tree_of(to)?;
    let old = from.map(tree_of).transpose()?;
    let changes = repo
        .diff_tree_to_tree(old.as_ref(), &new, None::<gix::diff::Options>)
        .map_err(|err| err.to_string())?;
    let mut files = changed_files(repo, &changes)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let stats = DiffStats {
        files: files.len(),
        additions: files.iter().map(|f| f.additions).sum(),
        deletions: files.iter().map(|f| f.deletions).sum(),
        renames: files.iter().filter(|f| f.change == Change::Renamed).count(),
    };
    Ok(TreeDiff { files, stats })
}

/// Below this many changed files the lines are counted on this thread.
pub(super) const PARALLEL_FROM: usize = 64;

/// Each change as a file with its lines counted. A wide commit is counted
/// on several threads: counting is a blob load and a diff per file.
pub(super) fn changed_files(
    repo: &gix::Repository,
    changes: &[gix::object::tree::diff::ChangeDetached],
) -> Result<Vec<ChangedFile>, String> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if changes.len() < PARALLEL_FROM || threads == 1 {
        let mut files = Vec::with_capacity(changes.len());
        for change in changes {
            files.extend(changed_file(repo, change)?);
        }
        return Ok(files);
    }
    let shared = repo.clone().into_sync();
    let per_thread = changes.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let counting: Vec<_> = changes
            .chunks(per_thread)
            .map(|chunk| {
                let shared = &shared;
                scope.spawn(move || {
                    let repo = shared.to_thread_local();
                    let mut files = Vec::with_capacity(chunk.len());
                    for change in chunk {
                        files.extend(changed_file(&repo, change)?);
                    }
                    Ok::<_, String>(files)
                })
            })
            .collect();
        let mut files = Vec::with_capacity(changes.len());
        for thread in counting {
            let counted = thread
                .join()
                .map_err(|_| "counting a commit's lines panicked".to_owned())?;
            files.extend(counted?);
        }
        Ok(files)
    })
}

pub(super) fn changed_file(
    repo: &gix::Repository,
    change: &gix::object::tree::diff::ChangeDetached,
) -> Result<Option<ChangedFile>, String> {
    use gix::object::tree::diff::ChangeDetached as C;
    let lossy = |s: &gix::bstr::BStr| s.to_str_lossy().into_owned();
    let (path, original_path, kind, old, new, mode) = match change {
        C::Addition {
            location,
            entry_mode,
            id,
            ..
        } => (
            lossy(location.as_ref()),
            None,
            Change::Added,
            None,
            Some(*id),
            *entry_mode,
        ),
        C::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => (
            lossy(location.as_ref()),
            None,
            Change::Deleted,
            Some(*id),
            None,
            *entry_mode,
        ),
        C::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
            ..
        } => {
            let kind = if previous_entry_mode.kind() != entry_mode.kind()
                && !(previous_entry_mode.is_blob() && entry_mode.is_blob())
            {
                Change::TypeChanged
            } else {
                Change::Modified
            };
            (
                lossy(location.as_ref()),
                None,
                kind,
                Some(*previous_id),
                Some(*id),
                *entry_mode,
            )
        }
        C::Rewrite {
            source_location,
            source_id,
            location,
            id,
            entry_mode,
            copy,
            ..
        } => {
            let kind = if *copy {
                Change::Copied
            } else {
                Change::Renamed
            };
            (
                lossy(location.as_ref()),
                Some(lossy(source_location.as_ref())),
                kind,
                Some(*source_id),
                Some(*id),
                *entry_mode,
            )
        }
    };
    if mode.is_tree() {
        return Ok(None);
    }
    let counts = if mode.is_commit() {
        // A submodule moved to another commit: no lines to count.
        LineCounts::default()
    } else {
        line_counts(repo, old, new)?
    };
    Ok(Some(ChangedFile {
        path,
        original_path,
        change: kind,
        additions: counts.additions,
        deletions: counts.deletions,
        binary: counts.binary,
    }))
}

#[derive(Default)]
pub(super) struct LineCounts {
    additions: usize,
    deletions: usize,
    binary: bool,
}

/// Blobs larger than this aren't diffed line by line; they count as binary.
pub(super) const MAX_COUNTED_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn line_counts(
    repo: &gix::Repository,
    old: Option<gix::ObjectId>,
    new: Option<gix::ObjectId>,
) -> Result<LineCounts, String> {
    // Too big to count: decided from the object headers, without loading
    // either blob.
    let size = |id: Option<gix::ObjectId>| -> Result<u64, String> {
        match id {
            Some(id) => Ok(repo.find_header(id).map_err(|err| err.to_string())?.size()),
            None => Ok(0),
        }
    };
    if size(old)?.max(size(new)?) > MAX_COUNTED_BYTES as u64 {
        return Ok(LineCounts {
            binary: true,
            ..LineCounts::default()
        });
    }
    let blob = |id: Option<gix::ObjectId>| -> Result<Vec<u8>, String> {
        match id {
            Some(id) => Ok(repo
                .find_object(id)
                .map_err(|err| err.to_string())?
                .detach()
                .data),
            None => Ok(Vec::new()),
        }
    };
    let (old, new) = (blob(old)?, blob(new)?);
    if is_binary(&old) || is_binary(&new) {
        return Ok(LineCounts {
            binary: true,
            ..LineCounts::default()
        });
    }
    // gix's imara-diff, Myers like `git diff --numstat`: many times faster
    // than `similar` on wide commits (2,000 files of 300 lines: 14 s before).
    use gix::diff::blob::{Algorithm, Diff, InternedInput, sources::byte_lines};
    let input = InternedInput::new(byte_lines(&old), byte_lines(&new));
    let diff = Diff::compute(Algorithm::Myers, &input);
    Ok(LineCounts {
        additions: diff.count_additions() as usize,
        deletions: diff.count_removals() as usize,
        binary: false,
    })
}

/// Git's rule: a NUL byte in the first 8000 bytes. Very large blobs count too.
pub(super) fn is_binary(data: &[u8]) -> bool {
    data.len() > MAX_COUNTED_BYTES || data.iter().take(8000).any(|b| *b == 0)
}
