//! `read_file_text`: a file's text at `HEAD` and in the index.

mod common;

use std::path::Path;

use assert_fs::TempDir;
use common::{diverged, git, init_with, run, write};
use files_core::file_content::LoadError;
use git::{CommitId, FileVersion, read_file_text};

const MAX: u64 = 1024 * 1024;

fn both(path: &Path) -> (Option<String>, Option<String>) {
    let head = read_file_text(path, FileVersion::Head, MAX).expect("HEAD reads");
    let index = read_file_text(path, FileVersion::Index, MAX).expect("index reads");
    (head, index)
}

fn text(s: &str) -> Option<String> {
    Some(s.to_owned())
}

#[test]
fn staged_and_unstaged_layers_read_apart() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("a.txt", "one\n")]);
    write(dir.path(), "a.txt", "two\n");
    git(dir.path(), &["add", "a.txt"]);
    write(dir.path(), "a.txt", "three\n");

    assert_eq!(
        both(&dir.path().join("a.txt")),
        (text("one\n"), text("two\n"))
    );
}

#[test]
fn a_file_below_a_subfolder_and_crlf_text() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("src/deep/x.rs", "a\r\nb\r\n")]);

    assert_eq!(
        both(&dir.path().join("src").join("deep").join("x.rs")),
        (text("a\nb\n"), text("a\nb\n")),
    );
}

#[test]
fn untracked_new_and_deleted_files() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("a.txt", "one\n"), ("gone.txt", "bye\n")]);
    write(dir.path(), "untracked.txt", "u\n");
    write(dir.path(), "added.txt", "new\n");
    git(dir.path(), &["add", "added.txt"]);
    git(dir.path(), &["rm", "-q", "gone.txt"]);

    assert_eq!(both(&dir.path().join("untracked.txt")), (None, None));
    assert_eq!(both(&dir.path().join("added.txt")), (None, text("new\n")));
    assert_eq!(both(&dir.path().join("gone.txt")), (text("bye\n"), None));
}

#[test]
fn intent_to_add_has_no_index_text() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[]);
    write(dir.path(), "later.txt", "x\n");
    git(dir.path(), &["add", "-N", "later.txt"]);

    assert_eq!(both(&dir.path().join("later.txt")), (None, None));
}

#[test]
fn a_conflict_reads_ours_from_the_index() {
    let dir = TempDir::new().unwrap();
    diverged(dir.path());
    run(dir.path(), &["merge", "other"], true);

    assert_eq!(
        both(&dir.path().join("file.txt")),
        (text("ours\n"), text("ours\n")),
    );
}

#[test]
fn an_unborn_branch_has_index_text_only() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    write(dir.path(), "a.txt", "first\n");
    git(dir.path(), &["add", "a.txt"]);

    assert_eq!(both(&dir.path().join("a.txt")), (None, text("first\n")));
}

#[test]
fn outside_a_repo_there_is_nothing() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "a.txt", "x\n");

    assert_eq!(both(&dir.path().join("a.txt")), (None, None));
}

#[test]
fn binary_and_oversized_blobs_are_errors() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[]);
    write(dir.path(), "bin.dat", b"\0\x01\x02");
    write(dir.path(), "big.txt", "x".repeat(2048));
    git(dir.path(), &["add", "-A"]);
    let bin = dir.path().join("bin.dat");
    let big = dir.path().join("big.txt");

    assert!(matches!(
        read_file_text(&bin, FileVersion::Index, MAX),
        Err(LoadError::Binary)
    ));
    assert!(matches!(
        read_file_text(&big, FileVersion::Index, 1024),
        Err(LoadError::TooLarge { bytes: 2048 })
    ));
}

#[test]
fn text_at_a_commit_follows_that_commit() {
    let dir = TempDir::new().unwrap();
    init_with(dir.path(), &[("a.txt", "one\n")]);
    let first = git(dir.path(), &["rev-parse", "HEAD"]);
    git(dir.path(), &["mv", "a.txt", "b.txt"]);
    write(dir.path(), "b.txt", "two\n");
    git(dir.path(), &["commit", "-q", "-am", "rename"]);
    let second = git(dir.path(), &["rev-parse", "HEAD"]);
    let at = |id: &str, name: &str| {
        let commit = CommitId::from_hex(id).expect("a full id");
        read_file_text(&dir.path().join(name), FileVersion::Commit(commit), MAX).expect("reads")
    };

    assert_eq!(at(&first, "a.txt"), text("one\n"));
    assert_eq!(at(&first, "b.txt"), None);
    assert_eq!(at(&second, "a.txt"), None);
    assert_eq!(at(&second, "b.txt"), text("two\n"));
}

#[test]
fn from_hex_takes_only_a_full_id() {
    let full = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        CommitId::from_hex(full).map(|id| id.hex()),
        Some(full.into())
    );
    assert_eq!(CommitId::from_hex("0123456"), None);
    assert_eq!(CommitId::from_hex("not hex at all"), None);
}
