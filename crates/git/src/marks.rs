//! The file tree's one-letter marks, derived from the split status.
//!
//! The tree shows one mark per file, so the staged and unstaged layers fold
//! back together here, with the ranking and folder rollup that
//! `crate::git_status` defines for the tree.

use std::path::{Path, PathBuf};

use crate::git_status::{FileStatus, GitStatus, repo_base};

use crate::repo::{Head, RepoInfo};
use crate::status::{Change, FileEntry, WorktreeStatus};

/// The tree's marks for the files under `root`, the folder the app opened
/// (the repo's top or a folder inside it). Paths are spelled the way `root`
/// spells them.
pub fn tree_marks(info: &RepoInfo, status: &WorktreeStatus, root: &Path) -> GitStatus {
    let base = info
        .workdir
        .as_deref()
        .map_or_else(|| root.to_path_buf(), |workdir| repo_base(workdir, root));
    let entries = status.files.iter().flat_map(|entry| {
        let path = entry.path_in(&base);
        marks(entry)
            .into_iter()
            .map(move |mark| (path.clone(), mark))
    });
    let under_root: Vec<(PathBuf, FileStatus)> = entries
        .filter(|(path, _)| path.starts_with(root) && path != root)
        .collect();
    GitStatus::from_files(root, branch_label(&info.head), under_root)
}

/// What the title bar shows: the branch, or the short id when detached.
pub fn branch_label(head: &Head) -> String {
    match head {
        Head::Branch { name, .. } | Head::Unborn { name } => name.clone(),
        Head::Detached { commit } => commit.short(),
    }
}

/// Every mark one entry's layers ask for; the strongest wins in
/// `GitStatus::from_files`.
fn marks(entry: &FileEntry) -> Vec<FileStatus> {
    if entry.conflict.is_some() {
        return vec![FileStatus::Conflicted];
    }
    let staged = entry.staged.map(|change| match change {
        Change::Added | Change::Copied => FileStatus::Added,
        Change::Modified | Change::TypeChanged => FileStatus::Modified,
        Change::Deleted => FileStatus::Deleted,
        Change::Renamed => FileStatus::Renamed,
    });
    let unstaged = entry.unstaged.map(|change| match change {
        // `git add -N`: in the index, no content yet.
        Change::Added | Change::Copied => FileStatus::Added,
        Change::Modified | Change::TypeChanged => FileStatus::Modified,
        Change::Deleted => FileStatus::Deleted,
        Change::Renamed => FileStatus::Renamed,
    });
    let untracked = entry.untracked.then_some(FileStatus::Untracked);
    [staged, unstaged, untracked]
        .into_iter()
        .flatten()
        .collect()
}
