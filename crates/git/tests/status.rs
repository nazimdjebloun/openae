//! `read_worktree_status` against real repos that the `git` CLI builds in temp
//! folders.

mod common;

use assert_fs::TempDir;
use common::{diverged, git, info, init_with, init_with_commit, run, write};
use git::{Change, Conflict, FileEntry, GitError, WorktreeStatus, read_worktree_status};

fn status(dir: &std::path::Path) -> WorktreeStatus {
    read_worktree_status(&info(dir)).expect("status reads")
}

fn file<'a>(status: &'a WorktreeStatus, path: &str) -> &'a FileEntry {
    status
        .get(path)
        .unwrap_or_else(|| panic!("{path} not in {:#?}", status.files))
}

fn paths<'a>(it: impl Iterator<Item = &'a FileEntry>) -> Vec<&'a str> {
    it.map(|f| f.path.as_str()).collect()
}

#[test]
fn a_clean_repo_has_no_entries() {
    let dir = TempDir::new().unwrap();
    init_with_commit(dir.path());
    assert!(status(dir.path()).is_clean());
}

#[test]
fn a_file_staged_then_edited_is_in_both_groups() {
    let dir = TempDir::new().unwrap();
    init_with_commit(dir.path());
    let root = dir.path();
    write(root, "file.txt", "two\n");
    git(root, &["add", "file.txt"]);
    write(root, "file.txt", "three\n");
    write(root, "new.txt", "new\n");
    git(root, &["add", "new.txt"]);
    write(root, "new.txt", "newer\n");

    let status = status(root);
    let edited = file(&status, "file.txt");
    assert_eq!(edited.staged, Some(Change::Modified));
    assert_eq!(edited.unstaged, Some(Change::Modified));
    let new = file(&status, "new.txt");
    assert_eq!(new.staged, Some(Change::Added));
    assert_eq!(new.unstaged, Some(Change::Modified));
    assert_eq!(paths(status.staged()), ["file.txt", "new.txt"]);
    assert_eq!(paths(status.unstaged()), ["file.txt", "new.txt"]);
}

#[test]
fn a_staged_rename_keeps_its_old_path() {
    let dir = TempDir::new().unwrap();
    init_with(
        dir.path(),
        &[("old.txt", "a file that moves\nwith a few lines\n")],
    );
    git(dir.path(), &["mv", "old.txt", "moved.txt"]);

    let status = status(dir.path());
    let moved = file(&status, "moved.txt");
    assert_eq!(moved.staged, Some(Change::Renamed));
    assert_eq!(moved.original_path.as_deref(), Some("old.txt"));
    assert_eq!(moved.unstaged, None);
    assert_eq!(
        status.get("old.txt"),
        None,
        "the source is folded into the rename"
    );
}

#[test]
fn an_unstaged_rename_is_a_delete_and_an_untracked_file() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("old.txt", "a file that moves\n")]);
    std::fs::rename(dir.path().join("old.txt"), dir.path().join("moved.txt")).unwrap();

    let status = status(dir.path());
    assert_eq!(file(&status, "old.txt").unstaged, Some(Change::Deleted));
    assert!(file(&status, "moved.txt").untracked);
}

#[test]
fn deleted_on_disk_is_unstaged_and_git_rm_is_staged() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("disk.txt", "1\n"), ("rm.txt", "2\n")]);
    std::fs::remove_file(dir.path().join("disk.txt")).unwrap();
    git(dir.path(), &["rm", "-q", "rm.txt"]);

    let status = status(dir.path());
    let disk = file(&status, "disk.txt");
    assert_eq!((disk.staged, disk.unstaged), (None, Some(Change::Deleted)));
    let rm = file(&status, "rm.txt");
    assert_eq!((rm.staged, rm.unstaged), (Some(Change::Deleted), None));
}

#[test]
fn a_merge_conflict_is_only_a_conflict() {
    let dir = TempDir::new().unwrap();
    diverged(dir.path());
    run(dir.path(), &["merge", "other"], true);

    let status = status(dir.path());
    let conflicted = file(&status, "file.txt");
    assert_eq!(conflicted.conflict, Some(Conflict::BothModified));
    assert_eq!((conflicted.staged, conflicted.unstaged), (None, None));
    assert_eq!(paths(status.conflicts()), ["file.txt"]);
    assert!(paths(status.staged()).is_empty());
    assert!(paths(status.unstaged()).is_empty());
}

#[test]
fn a_conflict_where_they_deleted_the_file() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with_commit(root);
    git(root, &["checkout", "-q", "-b", "other"]);
    git(root, &["rm", "-q", "file.txt"]);
    git(root, &["commit", "-q", "-m", "delete"]);
    git(root, &["checkout", "-q", "main"]);
    write(root, "file.txt", "ours\n");
    git(root, &["commit", "-q", "-am", "edit"]);
    run(root, &["merge", "other"], true);

    let status = status(root);
    assert_eq!(
        file(&status, "file.txt").conflict,
        Some(Conflict::DeletedByThem)
    );
}

#[test]
fn untracked_files_show_but_ignored_ones_do_not() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[(".gitignore", "build/\n*.log\n")]);
    let root = dir.path();
    write(root, "notes/todo.md", "x\n");
    write(root, "build/out/app.bin", "x\n");
    write(root, "debug.log", "x\n");

    let status = status(root);
    assert_eq!(paths(status.untracked()), ["notes/todo.md"]);
    assert_eq!(status.files.len(), 1);
}

#[test]
fn a_staged_mode_change() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("run.sh", "echo hi\n")]);
    git(dir.path(), &["update-index", "--chmod=+x", "run.sh"]);

    let status = status(dir.path());
    let script = file(&status, "run.sh");
    assert_eq!(script.staged, Some(Change::Modified));
    assert!(script.staged_mode_change);
}

#[test]
fn a_binary_file_is_an_ordinary_change() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with_commit(root);
    write(root, "image.bin", [0u8, 159, 146, 150, 0, 1, 2]);
    git(root, &["add", "image.bin"]);
    git(root, &["commit", "-q", "-m", "binary"]);
    write(root, "image.bin", [0u8, 1, 2, 3, 0, 255]);

    let status = status(root);
    assert_eq!(file(&status, "image.bin").unstaged, Some(Change::Modified));
}

#[test]
fn an_unborn_branch_stages_additions() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    write(dir.path(), "first.txt", "x\n");
    git(dir.path(), &["add", "first.txt"]);

    let status = status(dir.path());
    assert_eq!(file(&status, "first.txt").staged, Some(Change::Added));
}

#[test]
fn paths_are_repo_relative_from_a_subfolder() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("src/deep/x.rs", "fn x() {}\n")]);
    write(dir.path(), "src/deep/x.rs", "fn y() {}\n");

    let status = read_worktree_status(&info(&dir.path().join("src/deep"))).unwrap();
    assert_eq!(paths(status.unstaged()), ["src/deep/x.rs"]);
}

#[test]
fn two_worktrees_have_their_own_status() {
    let parent = TempDir::new().unwrap();
    let main_dir = parent.path().join("main");
    let linked_dir = parent.path().join("linked");
    init_with_commit(&main_dir);
    git(
        &main_dir,
        &["worktree", "add", "-q", "-b", "feature", "../linked"],
    );
    write(&linked_dir, "file.txt", "changed only here\n");

    assert!(status(&main_dir).is_clean());
    assert_eq!(paths(status(&linked_dir).unstaged()), ["file.txt"]);
}

#[test]
fn a_bare_repo_has_no_status() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q", "--bare"]);
    let err = read_worktree_status(&info(dir.path())).unwrap_err();
    assert!(matches!(err, GitError::NoWorktree { .. }), "got {err:?}");
}
