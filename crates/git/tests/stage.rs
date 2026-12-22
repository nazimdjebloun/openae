//! Staging, unstaging and discarding through the `git` CLI, checked with
//! `read_worktree_status` on real repos in temp folders.

mod common;

use assert_fs::TempDir;
use common::{git, info, init_with, new_repo, write};
use git::{
    Change, FileEntry, GitError, WorktreeStatus, discard, read_worktree_status, stage, stage_all,
    unstage, unstage_all,
};

fn status(dir: &std::path::Path) -> WorktreeStatus {
    read_worktree_status(&info(dir)).expect("status reads")
}

fn entry(status: &WorktreeStatus, path: &str) -> FileEntry {
    status
        .get(path)
        .cloned()
        .unwrap_or_else(|| panic!("{path} not in {:#?}", status.files))
}

/// A repo with `files` committed. The `git` the app runs reads the user's
/// own config, so the tests pin what would otherwise vary between machines.
fn repo(root: &std::path::Path, files: &[(&str, &str)]) {
    init_with(root, files);
    git(root, &["config", "core.autocrlf", "false"]);
}

fn paths(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| path.to_string()).collect()
}

#[test]
fn staging_takes_edits_new_files_and_deletions() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(
        root,
        &[("a.txt", "a\n"), ("gone.txt", "g\n"), ("keep.txt", "k\n")],
    );
    write(root, "a.txt", "a2\n");
    write(root, "new.txt", "n\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    write(root, "keep.txt", "k2\n");

    stage(root, &paths(&["a.txt", "new.txt", "gone.txt"])).expect("stages");
    let status = status(root);
    assert_eq!(entry(&status, "a.txt").staged, Some(Change::Modified));
    assert_eq!(entry(&status, "new.txt").staged, Some(Change::Added));
    assert_eq!(entry(&status, "gone.txt").staged, Some(Change::Deleted));
    let keep = entry(&status, "keep.txt");
    assert_eq!((keep.staged, keep.unstaged), (None, Some(Change::Modified)));
}

#[test]
fn unstaging_keeps_the_file_on_disk() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root, &[("a.txt", "a\n")]);
    write(root, "a.txt", "a2\n");
    write(root, "new.txt", "n\n");
    stage_all(root).expect("stages");

    unstage(root, &paths(&["a.txt", "new.txt"])).expect("unstages");
    let status = status(root);
    let a = entry(&status, "a.txt");
    assert_eq!((a.staged, a.unstaged), (None, Some(Change::Modified)));
    assert!(entry(&status, "new.txt").untracked);
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "a2\n");
}

#[test]
fn unstaging_works_before_the_first_commit() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    git(root, &["config", "core.autocrlf", "false"]);
    write(root, "a.txt", "a\n");
    write(root, "b.txt", "b\n");
    stage_all(root).expect("stages");
    unstage(root, &paths(&["a.txt"])).expect("unstages one");
    let status = status(root);
    assert!(entry(&status, "a.txt").untracked);
    assert_eq!(entry(&status, "b.txt").staged, Some(Change::Added));
    unstage_all(root).expect("unstages all");
    assert!(entry(&self::status(root), "b.txt").untracked);
}

#[test]
fn a_staged_rename_unstages_whole_with_both_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(
        root,
        &[("old.txt", "a file that moves\nwith a few lines\n")],
    );
    git(root, &["mv", "old.txt", "new.txt"]);
    assert_eq!(
        entry(&status(root), "new.txt").staged,
        Some(Change::Renamed)
    );

    unstage(root, &paths(&["new.txt", "old.txt"])).expect("unstages");
    let status = status(root);
    assert!(entry(&status, "new.txt").untracked);
    let old = entry(&status, "old.txt");
    assert_eq!((old.staged, old.unstaged), (None, Some(Change::Deleted)));
}

#[test]
fn discarding_restores_what_is_staged() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(
        root,
        &[("a.txt", "a\n"), ("b.txt", "b\n"), ("gone.txt", "g\n")],
    );
    write(root, "a.txt", "staged\n");
    git(root, &["add", "a.txt"]);
    write(root, "a.txt", "staged, then edited\n");
    write(root, "b.txt", "b2\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();

    discard(root, &paths(&["a.txt", "b.txt", "gone.txt"])).expect("discards");
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(read("a.txt"), "staged\n", "the staged change stays");
    assert_eq!(read("b.txt"), "b\n");
    assert_eq!(read("gone.txt"), "g\n", "a deleted file comes back");
    let status = status(root);
    assert_eq!(entry(&status, "a.txt").unstaged, None);
    assert!(status.get("b.txt").is_none());
}

#[test]
fn names_are_taken_literally() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root, &[("x.txt", "x\n")]);
    write(root, "[a]b.txt", "pattern\n");
    write(root, "ab.txt", "would match the pattern\n");
    write(root, "space name.txt", "s\n");
    stage(root, &paths(&["[a]b.txt", "space name.txt"])).expect("stages");
    let status = status(root);
    assert_eq!(entry(&status, "[a]b.txt").staged, Some(Change::Added));
    assert_eq!(entry(&status, "space name.txt").staged, Some(Change::Added));
    assert!(
        entry(&status, "ab.txt").untracked,
        "the pattern matched nothing else"
    );
}

#[test]
fn a_failure_reads_as_git_said_it() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root, &[("a.txt", "a\n")]);
    let err = discard(root, &paths(&["missing.txt"])).expect_err("nothing to restore");
    let GitError::Command { command, message } = &err else {
        panic!("a command error, not {err:?}");
    };
    assert_eq!(command, "git restore");
    assert!(
        message.starts_with("Pathspec 'missing.txt' did not match"),
        "{message}"
    );
}
