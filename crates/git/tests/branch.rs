//! Creating, switching, renaming and deleting branches on real repos.

mod common;

use std::path::Path;

use assert_fs::TempDir;
use common::{git, info, init_with, write};
use git::{
    BranchWrite, SwitchTo, is_blocked_by_changes, is_unmerged, read_refs, read_stashes,
    write_branch,
};

/// A repo with `f.txt` committed on `main`. The `git` the app runs reads
/// the user's own config, so line endings and signing are pinned.
fn repo(root: &Path) {
    init_with(root, &[("f.txt", "main\n")]);
    for (key, value) in [
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
    ] {
        git(root, &["config", key, value]);
    }
}

fn head(root: &Path) -> String {
    git(root, &["branch", "--show-current"])
}

fn branches(root: &Path) -> Vec<String> {
    let refs = read_refs(&info(root)).expect("refs read");
    refs.branches
        .into_iter()
        .map(|branch| branch.name)
        .collect()
}

fn create(root: &Path, name: &str, switch: bool) {
    let write = BranchWrite::Create {
        name: name.into(),
        start: None,
        switch,
    };
    write_branch(root, &write).expect("creates");
}

fn switch(root: &Path, name: &str, stash: bool) -> Result<(), git::GitError> {
    let write = BranchWrite::Switch {
        to: SwitchTo::Local(name.into()),
        stash,
    };
    write_branch(root, &write)
}

/// A branch `other` where f.txt reads `other`, then back on `main`.
fn diverged(root: &Path) {
    create(root, "other", true);
    write(root, "f.txt", "other\n");
    git(root, &["commit", "-qam", "other"]);
    switch(root, "main", false).expect("back to main");
}

#[test]
fn branches_are_created_with_or_without_switching() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    repo(root);
    create(root, "later", false);
    assert_eq!(head(root), "main");
    create(root, "feature/now", true);
    assert_eq!(head(root), "feature/now");
    assert_eq!(branches(root), ["feature/now", "later", "main"]);

    let taken = BranchWrite::Create {
        name: "later".into(),
        start: None,
        switch: true,
    };
    let err = write_branch(root, &taken).expect_err("the name is taken");
    assert!(err.to_string().contains("already exists"), "{err}");
}

#[test]
fn a_branch_starts_where_it_is_told() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    repo(root);
    let first = git(root, &["rev-parse", "HEAD"]);
    write(root, "f.txt", "second\n");
    git(root, &["commit", "-qam", "second"]);
    let write = BranchWrite::Create {
        name: "old".into(),
        start: Some(first.clone()),
        switch: false,
    };
    write_branch(root, &write).expect("creates");
    assert_eq!(git(root, &["rev-parse", "old"]), first);
}

#[test]
fn a_switch_carries_changes_git_can_keep() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    repo(root);
    diverged(root);
    write(root, "new.txt", "mine\n");
    switch(root, "other", false).expect("switches");
    assert_eq!(head(root), "other");
    assert_eq!(
        std::fs::read_to_string(root.join("new.txt")).expect("read"),
        "mine\n"
    );
}

#[test]
fn changes_a_switch_would_overwrite_block_it_until_stashed() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    repo(root);
    diverged(root);
    write(root, "f.txt", "edited on main\n");

    let err = switch(root, "other", false).expect_err("would overwrite");
    assert!(is_blocked_by_changes(&err.to_string()), "{err}");
    assert_eq!(head(root), "main");

    switch(root, "other", true).expect("stashes, then switches");
    assert_eq!(head(root), "other");
    assert_eq!(
        std::fs::read_to_string(root.join("f.txt")).expect("read"),
        "other\n"
    );
    let stashes = read_stashes(&info(root)).expect("stashes read");
    assert_eq!(stashes.len(), 1);
    assert!(
        stashes[0]
            .message
            .contains("openAE: before switching to other"),
        "{:?}",
        stashes[0]
    );
}

#[test]
fn a_remote_branch_switches_to_a_local_one_that_tracks_it() {
    let dir = TempDir::new().expect("temp dir");
    let origin = dir.path().join("origin");
    repo(&origin);
    create(&origin, "feature", false);
    let clone = dir.path().join("clone");
    git(dir.path(), &["clone", "-q", "origin", "clone"]);
    git(&clone, &["config", "core.autocrlf", "false"]);

    let write = BranchWrite::Switch {
        to: SwitchTo::Remote("origin/feature".into()),
        stash: false,
    };
    write_branch(&clone, &write).expect("switches");
    assert_eq!(head(&clone), "feature");
    let refs = read_refs(&info(&clone)).expect("refs read");
    let feature = refs.head_branch().expect("on a branch");
    assert_eq!(
        feature
            .upstream
            .as_ref()
            .map(|upstream| upstream.name.as_str()),
        Some("origin/feature")
    );
}

#[test]
fn branches_rename_and_delete() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    repo(root);
    create(root, "old", false);
    let rename = BranchWrite::Rename {
        from: "old".into(),
        to: "new".into(),
    };
    write_branch(root, &rename).expect("renames");
    assert_eq!(branches(root), ["main", "new"]);

    let delete = |name: &str, force| BranchWrite::Delete {
        name: name.into(),
        force,
    };
    write_branch(root, &delete("new", false)).expect("a merged branch deletes");
    assert_eq!(branches(root), ["main"]);

    diverged(root);
    let err = write_branch(root, &delete("other", false)).expect_err("not merged");
    assert!(is_unmerged(&err.to_string()), "{err}");
    write_branch(root, &delete("other", true)).expect("forced");
    assert_eq!(branches(root), ["main"]);
}
