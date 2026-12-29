//! Committing through the `git` CLI, on real repos in temp folders.

mod common;

use assert_fs::TempDir;
use common::{git, info, init_with, new_repo, write};
use git::{CommitOptions, GitError, Head, commit, read_message, stage_all};

/// The `git` the app runs reads the user's own config: pin who commits and
/// turn signing off, so the tests don't depend on the machine.
fn pin_config(root: &std::path::Path) {
    for (key, value) in [
        ("user.name", "openAE"),
        ("user.email", "openae@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(root, &["config", key, value]);
    }
}

fn repo(root: &std::path::Path) {
    init_with(root, &[("a.txt", "a\n")]);
    pin_config(root);
}

fn head_message(root: &std::path::Path) -> String {
    let info = info(root);
    let Head::Branch { commit, .. } = info.head else {
        panic!("a branch with commits, not {:?}", info.head);
    };
    read_message(&info, commit).expect("reads the message")
}

fn commit_count(root: &std::path::Path) -> usize {
    git(root, &["rev-list", "--count", "HEAD"])
        .trim()
        .parse()
        .expect("a count")
}

#[test]
fn committing_records_what_is_staged_with_the_message() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    write(root, "a.txt", "a2\n");
    write(root, "loose.txt", "not staged\n");
    git(root, &["add", "a.txt"]);

    let message = "Change a\n\nWith a body\nover two lines.";
    commit(root, message, CommitOptions::default()).expect("commits");
    assert_eq!(head_message(root), message);
    assert_eq!(
        git(root, &["show", "--name-only", "--format=", "HEAD"]).trim(),
        "a.txt"
    );
    assert_eq!(git(root, &["status", "--short"]).trim(), "?? loose.txt");
}

#[test]
fn the_first_commit_works() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    pin_config(root);
    write(root, "a.txt", "a\n");
    stage_all(root).expect("stages");
    commit(root, "First", CommitOptions::default()).expect("commits");
    assert_eq!(head_message(root), "First");
}

#[test]
fn amending_replaces_the_last_commit() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    let before = commit_count(root);
    write(root, "b.txt", "forgotten\n");
    git(root, &["add", "b.txt"]);
    let amend = CommitOptions {
        amend: true,
        ..CommitOptions::default()
    };
    commit(root, "Better message", amend).expect("amends");
    assert_eq!(commit_count(root), before);
    assert_eq!(head_message(root), "Better message");
    assert!(git(root, &["show", "--name-only", "--format=", "HEAD"]).contains("b.txt"));
}

#[test]
fn signing_off_adds_the_trailer() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    write(root, "a.txt", "a2\n");
    git(root, &["add", "a.txt"]);
    let signoff = CommitOptions {
        signoff: true,
        ..CommitOptions::default()
    };
    commit(root, "Signed", signoff).expect("commits");
    assert_eq!(
        head_message(root),
        "Signed\n\nSigned-off-by: openAE <openae@example.com>"
    );
}

#[test]
fn a_refusing_hook_is_heard() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    write(
        root,
        ".git/hooks/pre-commit",
        "#!/bin/sh\necho 'lint: 2 problems in a.txt' >&2\nexit 1\n",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let hook = root.join(".git/hooks/pre-commit");
        let mut permissions = std::fs::metadata(&hook)
            .expect("hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&hook, permissions).expect("make hook executable");
    }
    write(root, "a.txt", "a2\n");
    git(root, &["add", "a.txt"]);
    let before = commit_count(root);
    let err = commit(root, "Blocked", CommitOptions::default()).expect_err("the hook refuses");
    assert_eq!(err.to_string(), "Lint: 2 problems in a.txt");
    assert_eq!(commit_count(root), before);
}

#[test]
fn nothing_staged_is_refused() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    repo(root);
    write(root, "a.txt", "changed but not staged\n");
    let err = commit(root, "Nothing", CommitOptions::default()).expect_err("nothing to commit");
    let GitError::Command { command, .. } = &err else {
        panic!("a command error, not {err:?}");
    };
    assert_eq!(command, "git commit");
}
