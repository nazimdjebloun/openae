//! `repo::open` against real repos that the `git` CLI builds in temp folders.

mod common;

use std::path::PathBuf;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use common::{diverged, git, info, init_with_commit, run, same};
use git::{Head, Operation, RepoKind, open};

#[test]
fn a_folder_in_no_repo_is_none() {
    let dir = TempDir::new().unwrap();
    assert_eq!(open(dir.path()).unwrap(), None);
}

#[test]
fn a_fresh_repo_is_on_an_unborn_branch() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    let info = info(dir.path());
    assert_eq!(
        info.head,
        Head::Unborn {
            name: "main".into()
        }
    );
    assert_eq!(info.kind, RepoKind::Main);
    assert_eq!(info.operation, None);
    assert!(info.remotes.is_empty());
    assert!(same(info.workdir.as_deref().unwrap(), dir.path()));
    assert_eq!(info.repo.common_dir(), info.worktree.git_dir());
}

#[test]
fn a_branch_with_commits() {
    let dir = TempDir::new().unwrap();
    init_with_commit(dir.path());
    let info = info(dir.path());
    let Head::Branch { name, commit } = &info.head else {
        panic!("expected a branch, got {:?}", info.head);
    };
    assert_eq!(name, "main");
    assert_eq!(commit.hex(), git(dir.path(), &["rev-parse", "HEAD"]));
    assert_eq!(
        commit.short(),
        git(dir.path(), &["rev-parse", "--short=7", "HEAD"])
    );
}

#[test]
fn a_detached_head() {
    let dir = TempDir::new().unwrap();
    init_with_commit(dir.path());
    git(dir.path(), &["checkout", "-q", "--detach"]);
    let info = info(dir.path());
    let expected = git(dir.path(), &["rev-parse", "HEAD"]);
    assert!(matches!(&info.head, Head::Detached { commit } if commit.hex() == expected));
    assert_eq!(info.head.branch(), None);
}

#[test]
fn a_folder_below_the_repo_top_finds_the_repo() {
    let dir = TempDir::new().unwrap();
    init_with_commit(dir.path());
    dir.child("src/deep/x.rs").write_str("fn x() {}\n").unwrap();
    let below = info(&dir.path().join("src/deep"));
    let top = info(dir.path());
    assert_eq!(below, top);
    assert!(same(below.workdir.as_deref().unwrap(), dir.path()));
}

#[test]
fn a_linked_worktree_shares_the_repo_but_not_the_worktree() {
    let parent = TempDir::new().unwrap();
    let main_dir = parent.path().join("main");
    let linked_dir = parent.path().join("linked");
    init_with_commit(&main_dir);
    git(
        &main_dir,
        &["worktree", "add", "-q", "-b", "feature", "../linked"],
    );

    let main = info(&main_dir);
    let linked = info(&linked_dir);
    assert_eq!(main.repo, linked.repo, "one repo");
    assert_ne!(main.worktree, linked.worktree, "two worktrees");
    assert_eq!(main.kind, RepoKind::Main);
    assert_eq!(linked.kind, RepoKind::Linked);
    assert_eq!(linked.head.branch(), Some("feature"));
    assert_eq!(main.head.branch(), Some("main"));
    assert!(same(linked.workdir.as_deref().unwrap(), &linked_dir));
    assert!(same(main.repo.common_dir(), &main_dir.join(".git")));
}

#[test]
fn a_bare_repo_has_no_workdir() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q", "--bare"]);
    let info = info(dir.path());
    assert_eq!(info.kind, RepoKind::Bare);
    assert_eq!(info.workdir, None);
}

#[test]
fn a_merge_stopped_on_a_conflict() {
    let dir = TempDir::new().unwrap();
    diverged(dir.path());
    run(dir.path(), &["merge", "other"], true);
    assert_eq!(info(dir.path()).operation, Some(Operation::Merge));
}

#[test]
fn a_rebase_stopped_on_a_conflict() {
    let dir = TempDir::new().unwrap();
    diverged(dir.path());
    run(dir.path(), &["rebase", "other"], true);
    let info = info(dir.path());
    assert!(
        matches!(info.operation, Some(Operation::Rebase { .. })),
        "got {:?}",
        info.operation
    );
    // A rebase in progress leaves HEAD detached on the commit being rebuilt.
    assert!(matches!(info.head, Head::Detached { .. }));
}

#[test]
fn remotes_are_sorted_with_host_and_path() {
    let dir = TempDir::new().unwrap();
    init_with_commit(dir.path());
    let root = dir.path();
    git(
        root,
        &[
            "remote",
            "add",
            "upstream",
            "https://github.com/up/project.git",
        ],
    );
    git(
        root,
        &["remote", "add", "origin", "git@github.com:me/project.git"],
    );
    git(
        root,
        &[
            "remote",
            "set-url",
            "--push",
            "upstream",
            "https://example.com/mirror/project",
        ],
    );

    let remotes = info(root).remotes;
    let names: Vec<_> = remotes.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["origin", "upstream"]);

    let origin = remotes[0].fetch.as_ref().unwrap();
    assert_eq!(origin.host.as_deref(), Some("github.com"));
    assert_eq!(origin.path, "me/project.git");
    assert_eq!(
        remotes[0].push, remotes[0].fetch,
        "push falls back to fetch"
    );

    let upstream = &remotes[1];
    let fetch = upstream.fetch.as_ref().unwrap();
    assert_eq!(fetch.host.as_deref(), Some("github.com"));
    assert_eq!(fetch.path, "up/project.git");
    let push = upstream.push.as_ref().unwrap();
    assert_eq!(push.host.as_deref(), Some("example.com"));
    assert_eq!(push.path, "mirror/project");
}

#[test]
fn a_local_path_remote_has_no_host() {
    let parent = TempDir::new().unwrap();
    let source: PathBuf = parent.path().join("source");
    let clone = parent.path().join("clone");
    init_with_commit(&source);
    git(parent.path(), &["clone", "-q", "source", "clone"]);
    let remotes = info(&clone).remotes;
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].fetch.as_ref().unwrap().host, None);
}
