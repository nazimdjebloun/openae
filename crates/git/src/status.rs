//! One worktree's status, with what is staged and what is not kept apart.
//!
//! A file can be in both layers at once: staged, then edited again. The
//! Source Control panel shows it under Staged and under Changes, and staging
//! or discarding one layer must leave the other alone, so the two are never
//! folded together here. (`crate::git_status` does fold them, for the file
//! tree's one-letter marks.)
//!
//! Like `git status`, a rename is only detected once it is staged. An unstaged
//! rename shows as the old path deleted and the new path untracked.
//!
//! A file edit can't change the index, so after one only the work tree side
//! of the edited paths needs reading again: `refresh_paths_in` does that
//! and keeps everything else from the last status. Scanning only those paths
//! keeps an edit cheap however big the work tree is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gix::bstr::{BStr, ByteSlice};
use gix::diff::index::ChangeRef;
use gix::index::entry::Mode;
use gix::status::plumbing::index_as_worktree::{self as iw, EntryStatus};
use gix::status::{Item, UntrackedFiles, index_worktree};

use crate::error::GitError;
use crate::repo::{RepoInfo, open_gix, read_error};

mod ignored;
mod porcelain;
mod scoped;
pub(crate) use ignored::split_ignored;
pub(crate) use scoped::refresh_paths_in;
#[cfg(test)]
mod tests;

/// How one layer of a file differs from the layer below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Change {
    /// New in this layer.
    Added,
    /// Content changed (and maybe the mode with it).
    Modified,
    /// Gone from this layer.
    Deleted,
    /// Moved from [`FileEntry::original_path`]. Staged only.
    Renamed,
    /// Copied from [`FileEntry::original_path`]. Staged only, and only when
    /// copy detection is configured.
    Copied,
    /// Became a different kind of entry, such as a file turning into a
    /// symlink.
    TypeChanged,
}

/// Which sides of a merge touched a conflicted file, the way `git status`
/// words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Conflict {
    /// Both sides changed it.
    BothModified,
    /// Both sides added it, with different content.
    BothAdded,
    /// Both sides deleted it (in a rename/rename conflict).
    BothDeleted,
    /// We added it; they changed it.
    AddedByUs,
    /// They added it; we changed it.
    AddedByThem,
    /// We deleted it; they changed it.
    DeletedByUs,
    /// They deleted it; we changed it.
    DeletedByThem,
}

impl From<iw::Conflict> for Conflict {
    fn from(conflict: iw::Conflict) -> Self {
        match conflict {
            iw::Conflict::BothModified => Self::BothModified,
            iw::Conflict::BothAdded => Self::BothAdded,
            iw::Conflict::BothDeleted => Self::BothDeleted,
            iw::Conflict::AddedByUs => Self::AddedByUs,
            iw::Conflict::AddedByThem => Self::AddedByThem,
            iw::Conflict::DeletedByUs => Self::DeletedByUs,
            iw::Conflict::DeletedByThem => Self::DeletedByThem,
        }
    }
}

/// One path that differs from `HEAD`, from the index, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileEntry {
    /// Repo-relative, with `/` between parts on every platform.
    pub path: String,
    /// Where a staged rename or copy came from.
    pub original_path: Option<String>,
    /// `HEAD` against the index: what the next commit takes.
    pub staged: Option<Change>,
    /// The index against the work tree: what `git add` would still pick up.
    pub unstaged: Option<Change>,
    /// On disk, not in the index, not ignored.
    pub untracked: bool,
    /// Unmerged, with conflict stages in the index. A conflicted file has no
    /// `staged` or `unstaged` change: it is resolved, not staged.
    pub conflict: Option<Conflict>,
    /// The staged change includes a file-mode change (such as `+x`).
    pub staged_mode_change: bool,
    /// The unstaged change includes a file-mode change. Only seen where git
    /// tracks the executable bit (`core.fileMode`, off by default on Windows).
    pub unstaged_mode_change: bool,
    /// The path is a submodule.
    pub submodule: bool,
    /// What the index holds for the file. It changes whenever what is
    /// staged does, even when the kind of change stays the same (staging
    /// more lines of a file already partly staged).
    pub index_blob: Option<BlobId>,
}

/// A file's content as git stores it, by object id: equal ids, equal
/// content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlobId(gix::ObjectId);

impl FileEntry {
    /// The file on disk, given the worktree folder.
    pub fn path_in(&self, workdir: &Path) -> PathBuf {
        let mut path = workdir.to_path_buf();
        path.extend(self.path.split('/'));
        path
    }

    /// The Staged group takes it.
    pub fn is_staged(&self) -> bool {
        self.staged.is_some()
    }

    /// The Changes group takes it.
    pub fn is_unstaged(&self) -> bool {
        self.unstaged.is_some()
    }
}

/// A worktree's status: every path that differs, sorted by path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeStatus {
    /// One entry per path, sorted by [`FileEntry::path`].
    pub files: Vec<FileEntry>,
}

impl WorktreeStatus {
    /// Nothing staged, nothing changed, nothing untracked, no conflicts.
    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }

    /// The Staged group: files with a change in the index.
    pub fn staged(&self) -> impl Iterator<Item = &FileEntry> {
        self.files.iter().filter(|f| f.is_staged())
    }

    /// The Changes group: tracked files with a change on disk.
    pub fn unstaged(&self) -> impl Iterator<Item = &FileEntry> {
        self.files.iter().filter(|f| f.is_unstaged())
    }

    /// The Untracked group.
    pub fn untracked(&self) -> impl Iterator<Item = &FileEntry> {
        self.files.iter().filter(|f| f.untracked)
    }

    /// The Conflicts group.
    pub fn conflicts(&self) -> impl Iterator<Item = &FileEntry> {
        self.files.iter().filter(|f| f.conflict.is_some())
    }

    /// The entry for a repo-relative path, if it differs.
    pub fn get(&self, path: &str) -> Option<&FileEntry> {
        self.files
            .binary_search_by(|f| f.path.as_str().cmp(path))
            .ok()
            .map(|i| &self.files[i])
    }
}

/// Reads the status of the worktree `info` describes. Blocking: the app calls
/// it on its background executor.
pub fn read_worktree_status(info: &RepoInfo) -> Result<WorktreeStatus, GitError> {
    if info.workdir.is_none() {
        return Err(GitError::NoWorktree {
            path: info.worktree.git_dir().to_path_buf(),
        });
    }
    read_worktree_status_in(&open_gix(info)?, info)
}

/// [`read_worktree_status`] on a repo the caller already opened.
pub(crate) fn read_worktree_status_in(
    repo: &gix::Repository,
    info: &RepoInfo,
) -> Result<WorktreeStatus, GitError> {
    let Some(workdir) = info.workdir.as_deref() else {
        return Err(GitError::NoWorktree {
            path: info.worktree.git_dir().to_path_buf(),
        });
    };
    // Should git not manage, gix may: it needs no `git` installed.
    if porcelain::is_big(&repo.index_path())
        && let Ok(status) = porcelain::read(workdir)
    {
        return Ok(status);
    }
    read_with_gix(repo)
}

fn read_with_gix(repo: &gix::Repository) -> Result<WorktreeStatus, GitError> {
    let read_error = read_error(repo, "status");
    let items = repo
        .status(gix::progress::Discard)
        .map_err(|err| read_error(err.to_string()))?
        .untracked_files(UntrackedFiles::Files)
        .into_iter(Vec::new())
        .map_err(|err| read_error(err.to_string()))?;

    let mut files = Files::default();
    for item in items {
        match item.map_err(|err| read_error(err.to_string()))? {
            Item::TreeIndex(change) => files.staged(&change),
            Item::IndexWorktree(item) => files.unstaged(&item),
        }
    }
    Ok(files.finish())
}

/// Entries by path while the status items come in.
#[derive(Default)]
struct Files(BTreeMap<String, FileEntry>);

impl Files {
    fn entry(&mut self, path: &BStr) -> &mut FileEntry {
        let path = path.to_str_lossy().into_owned();
        self.0.entry(path.clone()).or_insert_with(|| FileEntry {
            path,
            ..FileEntry::default()
        })
    }

    /// `HEAD` against the index.
    fn staged(&mut self, diff: &ChangeRef<'_, '_>) {
        let (change, mode_change, source, mode) = match diff {
            ChangeRef::Addition { entry_mode, .. } => (Change::Added, false, None, *entry_mode),
            ChangeRef::Deletion { entry_mode, .. } => (Change::Deleted, false, None, *entry_mode),
            ChangeRef::Modification {
                previous_entry_mode,
                entry_mode,
                ..
            } => {
                let (change, mode_change) = modified(*previous_entry_mode, *entry_mode);
                (change, mode_change, None, *entry_mode)
            }
            ChangeRef::Rewrite {
                source_location,
                source_entry_mode,
                entry_mode,
                copy,
                ..
            } => {
                let change = if *copy {
                    Change::Copied
                } else {
                    Change::Renamed
                };
                let mode_change = source_entry_mode != entry_mode;
                (
                    change,
                    mode_change,
                    Some(source_location.as_ref()),
                    *entry_mode,
                )
            }
        };
        let id =
            (!matches!(diff, ChangeRef::Deletion { .. })).then(|| BlobId(diff.id().to_owned()));
        let entry = self.entry(diff.location());
        if id.is_some() {
            entry.index_blob = id;
        }
        entry.staged = Some(change);
        entry.staged_mode_change = mode_change;
        entry.original_path = source.map(|s| s.to_str_lossy().into_owned());
        entry.submodule |= mode == Mode::COMMIT;
    }

    /// The index against the work tree, and untracked files.
    fn unstaged(&mut self, item: &index_worktree::Item) {
        match item {
            index_worktree::Item::Modification {
                rela_path,
                status,
                entry,
                ..
            } => {
                let submodule = entry.mode == Mode::COMMIT;
                match status {
                    EntryStatus::Conflict { summary, .. } => {
                        let file = self.entry(rela_path.as_ref());
                        file.conflict = Some((*summary).into());
                        file.submodule |= submodule;
                    }
                    EntryStatus::Change(change) => {
                        let Some((change, mode_change)) = worktree_change(change) else {
                            return;
                        };
                        let file = self.entry(rela_path.as_ref());
                        file.unstaged = Some(change);
                        file.unstaged_mode_change = mode_change;
                        file.index_blob.get_or_insert(BlobId(entry.id));
                        file.submodule |= submodule;
                    }
                    // `git add -N`: in the index with no content yet. Git
                    // lists it as a new file not staged for commit.
                    EntryStatus::IntentToAdd => {
                        self.entry(rela_path.as_ref()).unstaged = Some(Change::Added);
                    }
                    EntryStatus::NeedsUpdate(_) => {}
                }
            }
            index_worktree::Item::DirectoryContents { entry, .. } => {
                if entry.status == gix::dir::entry::Status::Untracked {
                    self.entry(entry.rela_path.as_ref()).untracked = true;
                }
            }
            // Only reported when index-to-worktree rename tracking is on; it is
            // off (as in `git status`), but map it rather than drop it.
            index_worktree::Item::Rewrite {
                source,
                dirwalk_entry,
                ..
            } => {
                self.entry(source.rela_path()).unstaged = Some(Change::Deleted);
                self.entry(dirwalk_entry.rela_path.as_ref()).untracked = true;
            }
        }
    }

    /// A conflicted file is resolved, not staged: drop what the `HEAD`/index
    /// diff saw in its conflict stages.
    fn finish(self) -> WorktreeStatus {
        let files = self
            .0
            .into_values()
            .map(|mut file| {
                if file.conflict.is_some() {
                    file.staged = None;
                    file.unstaged = None;
                    file.original_path = None;
                    file.staged_mode_change = false;
                    file.unstaged_mode_change = false;
                }
                file
            })
            .filter(|f| {
                f.staged.is_some() || f.unstaged.is_some() || f.untracked || f.conflict.is_some()
            })
            .collect();
        WorktreeStatus { files }
    }
}

/// A staged modification: a type change when the kind of entry changed, else a
/// content change that may carry a mode change.
fn modified(before: Mode, after: Mode) -> (Change, bool) {
    if before == after {
        return (Change::Modified, false);
    }
    let is_file = |mode: Mode| mode == Mode::FILE || mode == Mode::FILE_EXECUTABLE;
    if is_file(before) && is_file(after) {
        (Change::Modified, true)
    } else {
        (Change::TypeChanged, false)
    }
}

/// An index-against-worktree change, or `None` when only the stat data moved.
fn worktree_change<T, U>(change: &iw::Change<T, U>) -> Option<(Change, bool)> {
    match change {
        iw::Change::Removed => Some((Change::Deleted, false)),
        iw::Change::Type { .. } => Some((Change::TypeChanged, false)),
        iw::Change::Modification {
            executable_bit_changed,
            content_change,
            ..
        } => match (content_change.is_some(), *executable_bit_changed) {
            (false, false) => None,
            (_, mode_change) => Some((Change::Modified, mode_change)),
        },
        iw::Change::SubmoduleModification(_) => Some((Change::Modified, false)),
    }
}
