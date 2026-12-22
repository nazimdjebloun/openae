//! Temp repos built with the `git` CLI, shared by the integration tests.

#![allow(dead_code, missing_docs)]

use std::path::Path;
use std::process::Command;

use git::{RepoInfo, open};

/// Runs git in `dir` with a fixed identity and config; returns stdout.
/// `may_fail` is for commands that stop on a conflict on purpose.
pub fn run(dir: &Path, args: &[&str], may_fail: bool) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
        ])
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "advice.detachedHead=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    if !output.status.success() && !may_fail {
        panic!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    run(dir, args, false)
}

/// Writes `text` to `dir/path`, making folders as needed.
pub fn write(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("make folders");
    std::fs::write(path, text).expect("write file");
}

/// A repo in `dir` with one commit holding `files` (or a single `file.txt`).
pub fn init_with(dir: &Path, files: &[(&str, &str)]) {
    std::fs::create_dir_all(dir).expect("make the repo folder");
    git(dir, &["init", "-q"]);
    let files = if files.is_empty() {
        &[("file.txt", "one\n")][..]
    } else {
        files
    };
    for (path, text) in files {
        write(dir, path, text);
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "first"]);
}

pub fn init_with_commit(dir: &Path) {
    init_with(dir, &[]);
}

pub fn info(folder: &Path) -> RepoInfo {
    open(folder).expect("opens").expect("a repo")
}

/// The same folder however it is spelled (short names, `\\?\`, case).
pub fn same(a: &Path, b: &Path) -> bool {
    a.canonicalize().expect("a exists") == b.canonicalize().expect("b exists")
}

/// Two commits on `main` and `other` that both change `file.txt`, so merging
/// or rebasing one onto the other stops on a conflict.
pub fn diverged(dir: &Path) {
    init_with_commit(dir);
    git(dir, &["checkout", "-q", "-b", "other"]);
    write(dir, "file.txt", "theirs\n");
    git(dir, &["commit", "-q", "-am", "theirs"]);
    git(dir, &["checkout", "-q", "main"]);
    write(dir, "file.txt", "ours\n");
    git(dir, &["commit", "-q", "-am", "ours"]);
}

/// Commits everything (staged or not) at time `t`, seconds after a fixed
/// epoch, as `author`, so "newest first" has one right answer. Returns the new
/// commit's id.
pub fn commit_as(dir: &Path, message: &str, t: u32, author: &str) -> String {
    git(dir, &["add", "-A"]);
    let date = format!("@{} +0000", 1_700_000_000 + t);
    let output = Command::new("git")
        .args([
            "-c",
            &format!("user.name={author}"),
            "-c",
            "user.email=dev@example.com",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            message,
        ])
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    git(dir, &["rev-parse", "HEAD"])
}

/// [`commit_as`] by the default author.
pub fn commit_at(dir: &Path, message: &str, t: u32) -> String {
    commit_as(dir, message, t, "openAE")
}

/// An empty repo in `dir`.
pub fn new_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("make the repo folder");
    git(dir, &["init", "-q"]);
}
