//! Git status for a project: which files differ from `HEAD` or the index, which
//! folders contain such files, and the current branch. Built on gix's status
//! API, so it needs no `git` binary.
//!
//! This is the file tree's folded view — one strongest status per file, with
//! the folder rollup. The panels read the split index/worktree picture from
//! [`crate::status`] instead; [`crate::marks`] folds that into this shape.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub use crate::paths::repo_base;

use gix::bstr::{BStr, ByteSlice};
use gix::diff::index::ChangeRef;
use gix::status::index_worktree::iter::Summary;
use gix::status::{Item, UntrackedFiles};

/// How a file differs from what git has recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileStatus {
    /// Tracked, with changes staged or on disk.
    Modified,
    /// New in the index.
    Added,
    /// Tracked, but gone from the index or the disk.
    Deleted,
    /// Staged as a rename; marks the new path.
    Renamed,
    /// On disk, not in the index, not ignored.
    Untracked,
    /// Unmerged: the index holds conflict stages.
    Conflicted,
}

impl FileStatus {
    /// The letter a tree row shows after its name.
    pub fn letter(self) -> char {
        match self {
            Self::Modified => 'M',
            Self::Added => 'A',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Untracked => 'U',
            Self::Conflicted => 'C',
        }
    }

    /// Which status wins when the index and the worktree both report a file:
    /// a staged new file edited again is still new, and a file removed from
    /// the index but still on disk is untracked.
    fn file_rank(self) -> u8 {
        match self {
            Self::Deleted => 0,
            Self::Untracked => 1,
            Self::Modified => 2,
            Self::Renamed => 3,
            Self::Added => 4,
            Self::Conflicted => 5,
        }
    }

    /// The status a folder takes from a file below it. Folders only show
    /// `Conflicted`, `Modified`, `Added` or `Untracked`: a deleted file changes
    /// its folder like a modified one, and a renamed file arrives like an added one.
    fn for_folder(self) -> Self {
        match self {
            Self::Deleted => Self::Modified,
            Self::Renamed => Self::Added,
            other => other,
        }
    }

    fn folder_rank(self) -> u8 {
        match self.for_folder() {
            Self::Conflicted => 3,
            Self::Modified => 2,
            Self::Added => 1,
            _ => 0,
        }
    }
}

/// A project's git state at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    /// The branch name, or the short commit id when `HEAD` is detached.
    pub branch: String,
    /// Changed files under the project root, by absolute path.
    pub files: HashMap<PathBuf, FileStatus>,
    /// Folders under the project root that contain changed files.
    pub folders: HashMap<PathBuf, FileStatus>,
}

impl GitStatus {
    /// Builds the tree's view from file statuses under `root` (absolute
    /// paths). A path listed more than once, such as staged and then edited
    /// again, keeps its strongest status; folders get the rollup.
    pub fn from_files(
        root: &Path,
        branch: String,
        entries: impl IntoIterator<Item = (PathBuf, FileStatus)>,
    ) -> Self {
        let mut files: HashMap<PathBuf, FileStatus> = HashMap::new();
        for (path, status) in entries {
            files
                .entry(path)
                .and_modify(|known| {
                    if status.file_rank() > known.file_rank() {
                        *known = status;
                    }
                })
                .or_insert(status);
        }
        let folders = rollup(root, &files);
        Self {
            branch,
            files,
            folders,
        }
    }

    /// The mark a tree row shows: a file's own status, or a folder's rollup.
    pub fn of(&self, path: &Path, is_dir: bool) -> Option<FileStatus> {
        if is_dir {
            self.folders.get(path).copied()
        } else {
            self.files.get(path).copied()
        }
    }
}

/// The repo was found but could not be read.
#[derive(Debug, thiserror::Error)]
#[error("git status failed: {0}")]
pub struct GitError(String);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The branch of the repo that contains `root`, or the short commit id when
/// `HEAD` is detached. Reads `HEAD` alone, so it is there long before a
/// status.
pub fn current_branch(root: &Path) -> Option<String> {
    let repo = gix::discover(root).ok()?;
    repo.workdir()?;
    branch(&repo).ok().filter(|name| !name.is_empty())
}

/// Reads the git status of the repo that contains `root`, keeping only paths
/// under `root`. Returns `None` when `root` is not inside a work tree.
pub fn read_status(root: &Path) -> Result<Option<GitStatus>, GitError> {
    let repo = match gix::discover(root) {
        Ok(repo) => repo,
        Err(err) if err.is_not_found() => return Ok(None),
        Err(err) => return Err(GitError(err.to_string())),
    };
    let Some(workdir) = repo.workdir() else {
        return Ok(None);
    };
    let base = repo_base(workdir, root);
    read_repo(&repo, &base, root)
        .map(Some)
        .map_err(|err| GitError(err.to_string()))
}

fn read_repo(repo: &gix::Repository, base: &Path, root: &Path) -> Result<GitStatus, BoxError> {
    let mut files = HashMap::new();
    let changes = repo
        .status(gix::progress::Discard)?
        .untracked_files(UntrackedFiles::Files)
        .into_iter(Vec::new())?;
    for item in changes {
        let item = item?;
        let Some((rela_path, status)) = item_status(&item) else {
            continue;
        };
        let path = join_rela(base, rela_path);
        if !path.starts_with(root) || path == root {
            continue;
        }
        files
            .entry(path)
            .and_modify(|known: &mut FileStatus| {
                if status.file_rank() > known.file_rank() {
                    *known = status;
                }
            })
            .or_insert(status);
    }
    let folders = rollup(root, &files);
    Ok(GitStatus {
        branch: branch(repo)?,
        files,
        folders,
    })
}

/// Maps one gix status item to the repo-relative path it marks and its status.
/// Items that mark nothing (a stat-only refresh, an ignored entry) give `None`.
pub(crate) fn item_status(item: &Item) -> Option<(&BStr, FileStatus)> {
    match item {
        Item::IndexWorktree(item) => {
            let status = worktree_status(item.summary()?)?;
            Some((item.rela_path(), status))
        }
        Item::TreeIndex(change) => Some((change.location(), index_status(change))),
    }
}

/// Index against worktree: what changed on disk since the last `git add`.
fn worktree_status(summary: Summary) -> Option<FileStatus> {
    Some(match summary {
        Summary::Removed => FileStatus::Deleted,
        Summary::Added | Summary::Copied => FileStatus::Untracked,
        Summary::Modified | Summary::TypeChange => FileStatus::Modified,
        Summary::Renamed => FileStatus::Renamed,
        Summary::IntentToAdd => FileStatus::Added,
        Summary::Conflict => FileStatus::Conflicted,
    })
}

/// `HEAD` against index: what is staged.
fn index_status(change: &ChangeRef<'_, '_>) -> FileStatus {
    match change {
        ChangeRef::Addition { .. } => FileStatus::Added,
        ChangeRef::Deletion { .. } => FileStatus::Deleted,
        ChangeRef::Modification { .. } => FileStatus::Modified,
        ChangeRef::Rewrite { copy: true, .. } => FileStatus::Added,
        ChangeRef::Rewrite { copy: false, .. } => FileStatus::Renamed,
    }
}

fn join_rela(base: &Path, rela_path: &BStr) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in rela_path.split_str("/") {
        path.push(&*part.to_str_lossy());
    }
    path
}

/// Gives each folder strictly below `root` the strongest status of the files
/// under it: `Conflicted` > `Modified` > `Added` > `Untracked`.
pub(crate) fn rollup(
    root: &Path,
    files: &HashMap<PathBuf, FileStatus>,
) -> HashMap<PathBuf, FileStatus> {
    let mut folders: HashMap<PathBuf, FileStatus> = HashMap::new();
    for (path, status) in files {
        let status = status.for_folder();
        for folder in path.ancestors().skip(1) {
            if folder == root || !folder.starts_with(root) {
                break;
            }
            match folders.get_mut(folder) {
                Some(known) if known.folder_rank() >= status.folder_rank() => break,
                Some(known) => *known = status,
                None => {
                    folders.insert(folder.to_path_buf(), status);
                }
            }
        }
    }
    folders
}

fn branch(repo: &gix::Repository) -> Result<String, BoxError> {
    let head = repo.head()?;
    if let Some(name) = head.referent_name() {
        return Ok(name.shorten().to_string());
    }
    Ok(head
        .id()
        .map(|id| id.shorten_or_id().to_string())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(entries: &[(&str, FileStatus)]) -> HashMap<PathBuf, FileStatus> {
        entries
            .iter()
            .map(|(path, status)| (Path::new("/p").join(path), *status))
            .collect()
    }

    fn folder(folders: &HashMap<PathBuf, FileStatus>, path: &str) -> Option<FileStatus> {
        folders.get(&Path::new("/p").join(path)).copied()
    }

    #[test]
    fn a_folder_takes_the_strongest_status_below_it() {
        use FileStatus::*;
        let folders = rollup(
            Path::new("/p"),
            &files(&[
                ("a/new.rs", Untracked),
                ("a/b/added.rs", Added),
                ("a/b/c/edited.rs", Modified),
                ("a/x/conflict.rs", Conflicted),
                ("d/only.rs", Untracked),
            ]),
        );
        assert_eq!(folder(&folders, "a"), Some(Conflicted));
        assert_eq!(folder(&folders, "a/x"), Some(Conflicted));
        assert_eq!(folder(&folders, "a/b"), Some(Modified));
        assert_eq!(folder(&folders, "a/b/c"), Some(Modified));
        assert_eq!(folder(&folders, "d"), Some(Untracked));
        assert_eq!(folder(&folders, ""), None, "the root has no row");
        assert_eq!(folders.len(), 5);
    }

    #[test]
    fn deleted_and_renamed_files_roll_up_as_modified_and_added() {
        use FileStatus::*;
        let folders = rollup(
            Path::new("/p"),
            &files(&[
                ("gone/a.rs", Deleted),
                ("moved/b.rs", Renamed),
                ("moved/c.rs", Untracked),
            ]),
        );
        assert_eq!(folder(&folders, "gone"), Some(Modified));
        assert_eq!(folder(&folders, "moved"), Some(Added));
    }

    #[test]
    fn the_rollup_does_not_depend_on_order() {
        use FileStatus::*;
        let forward = [
            ("a/b/1.rs", Untracked),
            ("a/2.rs", Added),
            ("a/b/3.rs", Conflicted),
        ];
        let mut backward = forward;
        backward.reverse();
        // HashMap iteration order differs between the two maps' seeds anyway;
        // building them from different orders makes that explicit.
        assert_eq!(
            rollup(Path::new("/p"), &files(&forward)),
            rollup(Path::new("/p"), &files(&backward))
        );
    }

    #[test]
    fn index_and_worktree_reports_merge_by_rank() {
        use FileStatus::*;
        assert!(Added.file_rank() > Modified.file_rank());
        assert!(Untracked.file_rank() > Deleted.file_rank());
        assert!(Conflicted.file_rank() > Added.file_rank());
    }
}
