//! Staging, unstaging and discarding chosen lines, on real repos.

mod common;

use assert_fs::TempDir;
use common::{git, info, init_with, write};
use git::{LineRef, LinesAction, apply_lines, read_worktree_status};

const BEFORE: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven\ntwelve\n";

/// A repo with f.txt committed as `BEFORE`, then edited near the top and
/// near the bottom: two hunks.
fn repo(root: &std::path::Path) {
    init_with(root, &[("f.txt", BEFORE)]);
    git(root, &["config", "core.autocrlf", "false"]);
    write(
        root,
        "f.txt",
        "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven\ntwelve\nthirteen\n",
    );
}

/// f.txt in the index, byte for byte.
fn index(root: &std::path::Path) -> String {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(["show", ":f.txt"])
        .output()
        .expect("git runs");
    String::from_utf8(output.stdout).expect("utf-8")
}

fn disk(root: &std::path::Path) -> String {
    std::fs::read_to_string(root.join("f.txt")).expect("f.txt reads")
}

#[test]
fn staging_one_hunk_leaves_the_other() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    // The first hunk: `two` became `TWO`.
    let lines = [LineRef::Removed(2), LineRef::Added(2)];
    apply_lines(root, "f.txt", &lines, LinesAction::Stage).expect("stages");
    assert_eq!(index(root), BEFORE.replace("two", "TWO"));
    assert!(
        disk(root).ends_with("thirteen\n"),
        "the file on disk is untouched"
    );
}

#[test]
fn staging_one_line_of_a_change() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    // Only the addition of `TWO`; `two` stays in the index.
    apply_lines(root, "f.txt", &[LineRef::Added(2)], LinesAction::Stage).expect("stages");
    assert!(
        index(root).starts_with("one\ntwo\nTWO\nthree\n"),
        "{}",
        index(root)
    );
}

#[test]
fn unstaging_takes_lines_back_out_of_the_index() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    git(root, &["add", "f.txt"]);
    apply_lines(root, "f.txt", &[LineRef::Added(13)], LinesAction::Unstage).expect("unstages");
    assert_eq!(index(root), BEFORE.replace("two", "TWO"));
    assert!(disk(root).ends_with("thirteen\n"));
}

#[test]
fn discarding_puts_lines_back_on_disk() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    let lines = [LineRef::Removed(2), LineRef::Added(2)];
    apply_lines(root, "f.txt", &lines, LinesAction::Discard).expect("discards");
    assert_eq!(disk(root), format!("{BEFORE}thirteen\n"));
    assert_eq!(index(root), BEFORE, "the index is untouched");
}

#[test]
fn crlf_lines_survive() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let before = "a\r\nb\r\nc\r\n";
    init_with(root, &[("f.txt", before)]);
    git(root, &["config", "core.autocrlf", "false"]);
    write(root, "f.txt", "a\r\nB\r\nc\r\nd\r\n");
    apply_lines(root, "f.txt", &[LineRef::Added(4)], LinesAction::Stage).expect("stages");
    assert_eq!(index(root), "a\r\nb\r\nc\r\nd\r\n");
    apply_lines(
        root,
        "f.txt",
        &[LineRef::Removed(2), LineRef::Added(2)],
        LinesAction::Discard,
    )
    .expect("discards");
    assert_eq!(disk(root), "a\r\nb\r\nc\r\nd\r\n");
}

#[test]
fn a_new_file_is_staged_whole_only() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    write(root, "new.txt", "n\n");
    git(root, &["add", "new.txt"]);
    let err = apply_lines(root, "new.txt", &[LineRef::Added(1)], LinesAction::Unstage)
        .expect_err("whole file only");
    assert!(err.to_string().contains("whole"), "{err}");
}

#[test]
fn autocrlf_files_discard_and_stage() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(root, &[("f.txt", "a\nb\nc\n")]);
    git(root, &["config", "core.autocrlf", "true"]);
    // Check out again so the file on disk has CRLF, as it would here. Plain
    // git: the helper pins autocrlf off.
    std::fs::remove_file(root.join("f.txt")).unwrap();
    let checkout = std::process::Command::new("git")
        .current_dir(root)
        .args(["checkout", "--", "f.txt"])
        .status()
        .expect("git runs");
    assert!(checkout.success());
    assert_eq!(disk(root), "a\r\nb\r\nc\r\n");
    write(root, "f.txt", "a\r\nB\r\nc\r\nd\r\n");

    apply_lines(root, "f.txt", &[LineRef::Added(4)], LinesAction::Stage).expect("stages");
    assert_eq!(index(root), "a\nb\nc\nd\n");
    apply_lines(
        root,
        "f.txt",
        &[LineRef::Removed(2), LineRef::Added(2)],
        LinesAction::Discard,
    )
    .expect("discards");
    assert_eq!(disk(root), "a\r\nb\r\nc\r\nd\r\n");
}

#[test]
fn staging_more_lines_of_a_partly_staged_file_changes_its_status() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    repo(root);
    let status = || read_worktree_status(&info(root)).expect("status reads");
    apply_lines(root, "f.txt", &[LineRef::Added(13)], LinesAction::Stage).expect("stages");
    let before = status();
    let lines = [LineRef::Removed(2), LineRef::Added(2)];
    apply_lines(root, "f.txt", &lines, LinesAction::Stage).expect("stages");
    let after = status();
    let kinds = |status: &git::WorktreeStatus| {
        let file = status.get("f.txt").expect("f.txt changed").clone();
        (file.staged, file.unstaged)
    };
    assert_ne!(kinds(&before), kinds(&after), "partly staged, then whole");
    // Unstage one line again: still staged and unstaged, but not the same.
    apply_lines(root, "f.txt", &[LineRef::Added(2)], LinesAction::Unstage).expect("unstages");
    let partly = status();
    assert_eq!(kinds(&before), kinds(&partly));
    assert_ne!(before, partly, "the index blob tells the two apart");
}
