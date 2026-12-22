//! The tree marks derived from the split status, checked against v1's own
//! reader (`git::git_status::read_status`) on the same repos: the tree
//! must look exactly as it did. Also `read_snapshot`'s scopes.

mod common;

use std::path::Path;

use assert_fs::TempDir;
use common::{diverged, git, init_with, run, write};
use git::git_status::{FileStatus, GitStatus, read_status};
use git::{Scope, read_snapshot};

/// v1's marks and the new ones for `root`, which must match.
fn both(root: &Path) -> GitStatus {
    let v1 = read_status(root).expect("v1 reads").expect("a repo");
    let snapshot = read_snapshot(root, Scope::STATUS)
        .expect("reads")
        .expect("a repo");
    let marks = snapshot.marks.expect("status was in scope");
    assert_eq!(marks, v1, "the tree marks must match v1's");
    marks
}

fn file(status: &GitStatus, root: &Path, path: &str) -> Option<FileStatus> {
    let mut full = root.to_path_buf();
    full.extend(path.split('/'));
    status.files.get(&full).copied()
}

#[test]
fn every_kind_of_change_marks_as_v1_did() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(
        root,
        &[
            ("edited.txt", "one\n"),
            ("old.txt", "a file that moves\nacross the tree\n"),
            ("src/kept.rs", "fn kept() {}\n"),
            ("src/gone.rs", "fn gone() {}\n"),
            ("both.txt", "1\n"),
        ],
    );
    write(root, "edited.txt", "two\n");
    write(root, "staged.txt", "new\n");
    git(root, &["add", "staged.txt"]);
    write(root, "staged.txt", "newer\n");
    write(root, "fresh/untracked.txt", "?\n");
    std::fs::remove_file(root.join("src/gone.rs")).unwrap();
    git(root, &["mv", "old.txt", "moved.txt"]);
    write(root, "both.txt", "2\n");
    git(root, &["add", "both.txt"]);
    write(root, "both.txt", "3\n");

    let marks = both(root);
    assert_eq!(
        file(&marks, root, "staged.txt"),
        Some(FileStatus::Added),
        "staged, edited again"
    );
    assert_eq!(file(&marks, root, "moved.txt"), Some(FileStatus::Renamed));
    assert_eq!(file(&marks, root, "both.txt"), Some(FileStatus::Modified));
    assert_eq!(
        file(&marks, root, "fresh/untracked.txt"),
        Some(FileStatus::Untracked)
    );
    assert_eq!(file(&marks, root, "src/gone.rs"), Some(FileStatus::Deleted));
}

#[test]
fn a_conflict_and_ignored_files() {
    let dir = TempDir::new().unwrap();
    diverged(dir.path());
    write(dir.path(), ".gitignore", "*.log\n");
    write(dir.path(), "run.log", "x\n");
    run(dir.path(), &["merge", "other"], true);
    let marks = both(dir.path());
    assert_eq!(
        file(&marks, dir.path(), "file.txt"),
        Some(FileStatus::Conflicted)
    );
    assert_eq!(file(&marks, dir.path(), "run.log"), None);
}

#[test]
fn a_root_below_the_repo_top_sees_only_its_own_files() {
    let dir = TempDir::new().unwrap();
    init_with(
        dir.path(),
        &[("app/main.rs", "fn main() {}\n"), ("top.txt", "t\n")],
    );
    write(dir.path(), "app/main.rs", "fn main() { }\n");
    write(dir.path(), "app/deep/new.rs", "\n");
    write(dir.path(), "top.txt", "changed\n");

    let root = dir.path().join("app");
    let marks = both(&root);
    assert_eq!(marks.files.len(), 2, "top.txt is outside the opened folder");
    assert_eq!(file(&marks, &root, "main.rs"), Some(FileStatus::Modified));
}

#[test]
fn branch_labels_for_detached_and_unborn() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[]);
    git(dir.path(), &["checkout", "-q", "--detach"]);
    let marks = both(dir.path());
    assert_eq!(
        marks.branch,
        git(dir.path(), &["rev-parse", "--short=7", "HEAD"])
    );

    let fresh = TempDir::new().unwrap();
    git(fresh.path(), &["init", "-q"]);
    write(fresh.path(), "first.txt", "1");
    assert_eq!(both(fresh.path()).branch, "main");
}

#[test]
fn scopes_read_only_what_they_name() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[]);
    git(dir.path(), &["tag", "v1"]);

    let status_only = read_snapshot(dir.path(), Scope::STATUS).unwrap().unwrap();
    assert!(status_only.status.is_some() && status_only.marks.is_some());
    assert!(status_only.refs.is_none() && status_only.stashes.is_none());
    assert!(status_only.worktrees.is_none() && status_only.submodules.is_none());

    let all = read_snapshot(dir.path(), Scope::ALL).unwrap().unwrap();
    assert_eq!(all.refs.as_ref().map(|r| r.tags.len()), Some(1));
    assert_eq!(all.worktrees.as_ref().map(Vec::len), Some(1));
    assert_eq!(all.stashes, Some(Vec::new()));

    let bare = TempDir::new().unwrap();
    git(bare.path(), &["init", "-q", "--bare"]);
    let snapshot = read_snapshot(bare.path(), Scope::ALL).unwrap().unwrap();
    assert!(
        snapshot.status.is_none() && snapshot.marks.is_none(),
        "a bare repo has no status"
    );
    assert!(snapshot.refs.is_some());

    let outside = TempDir::new().unwrap();
    assert_eq!(read_snapshot(outside.path(), Scope::ALL).unwrap(), None);
    assert_eq!(Scope::STATUS.union(Scope::ALL), Scope::ALL);
}
