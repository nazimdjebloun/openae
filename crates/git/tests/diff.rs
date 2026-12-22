//! `head_text` against real repos that the `git` CLI builds in temp folders.

use std::path::Path;
use std::process::Command;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use files_core::file_content::{LoadError, MAX_PREVIEW_BYTES};
use git::diff::head_text;

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
        ])
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn committed(files: &[(&str, &[u8])]) -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    for (path, bytes) in files {
        dir.child(path).write_binary(bytes).expect("write file");
    }
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    dir
}

fn head(path: &Path) -> Option<String> {
    head_text(path, MAX_PREVIEW_BYTES).expect("head text reads")
}

#[test]
fn a_modified_file_reads_its_committed_text() {
    let dir = committed(&[("src/lib.rs", b"old\r\ntext\r\n")]);
    let file = dir.child("src/lib.rs");
    file.write_str("new\n").expect("write file");
    // Decoded like a file on disk: line endings become `\n`.
    assert_eq!(head(file.path()).as_deref(), Some("old\ntext\n"));
}

#[test]
fn new_and_untracked_files_have_no_head_text() {
    let dir = committed(&[("a.txt", b"a")]);
    dir.child("staged.txt").write_str("s").expect("write file");
    git(dir.path(), &["add", "staged.txt"]);
    dir.child("loose.txt").write_str("l").expect("write file");
    assert_eq!(head(&dir.path().join("staged.txt")), None);
    assert_eq!(head(&dir.path().join("loose.txt")), None);
}

#[test]
fn a_repo_with_no_commit_has_no_head_text() {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    dir.child("a.txt").write_str("a").expect("write file");
    assert_eq!(head(&dir.path().join("a.txt")), None);
}

#[test]
fn a_file_outside_any_repo_has_no_head_text() {
    let dir = TempDir::new().expect("temp dir");
    dir.child("a.txt").write_str("a").expect("write file");
    assert_eq!(head(&dir.path().join("a.txt")), None);
}

#[test]
fn a_binary_or_oversized_blob_is_refused() {
    let dir = committed(&[("pic.bin", b"\x00\x01\x02"), ("big.txt", b"0123456789")]);
    assert!(matches!(
        head_text(&dir.path().join("pic.bin"), MAX_PREVIEW_BYTES),
        Err(LoadError::Binary)
    ));
    assert!(matches!(
        head_text(&dir.path().join("big.txt"), 4),
        Err(LoadError::TooLarge { bytes: 10 })
    ));
}

#[test]
fn a_deleted_file_still_has_head_text() {
    let dir = committed(&[("gone.txt", b"was here\n")]);
    std::fs::remove_file(dir.path().join("gone.txt")).expect("remove file");
    assert_eq!(
        head(&dir.path().join("gone.txt")).as_deref(),
        Some("was here\n")
    );
}
