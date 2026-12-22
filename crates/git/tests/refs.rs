//! Branches, tags, stashes, worktrees and submodules against real repos that
//! the `git` CLI builds in temp folders.

mod common;

use std::path::Path;

use assert_fs::TempDir;
use common::{git, info, init_with_commit, same, write};
use git::{
    AheadBehind, Branch, Head, Upstream, read_refs, read_stashes, read_submodules, read_worktrees,
};

fn commit(dir: &Path, file: &str, text: &str) {
    write(dir, file, text);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", text]);
}

/// `source` with one commit, cloned to `clone`.
fn cloned(parent: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let source = parent.join("source");
    let clone = parent.join("clone");
    init_with_commit(&source);
    git(parent, &["clone", "-q", "source", "clone"]);
    (source, clone)
}

fn branch<'a>(branches: &'a [Branch], name: &str) -> &'a Branch {
    branches
        .iter()
        .find(|b| b.name == name)
        .unwrap_or_else(|| panic!("no branch {name} in {branches:#?}"))
}

fn counts(upstream: &Option<Upstream>) -> Option<(usize, usize)> {
    upstream
        .as_ref()
        .and_then(|u| u.state)
        .map(|AheadBehind { ahead, behind, .. }| (ahead, behind))
}

#[test]
fn upstreams_ahead_behind_both_gone_and_none() {
    let parent = TempDir::new().unwrap();
    let (source, clone) = cloned(parent.path());
    git(&source, &["branch", "topic"]);
    git(&clone, &["fetch", "-q"]);
    git(&clone, &["branch", "-q", "--track", "old", "origin/main"]);
    git(
        &clone,
        &["branch", "-q", "--track", "topic-local", "origin/topic"],
    );
    git(&clone, &["branch", "plain"]);

    // The remote moves on; `topic` is deleted there.
    commit(&source, "remote.txt", "on the remote");
    git(&source, &["branch", "-D", "topic"]);
    git(&clone, &["fetch", "-q", "--prune"]);
    // `main` gets a local commit; `mine` starts at the new remote tip and adds one.
    commit(&clone, "local.txt", "local on main");
    git(
        &clone,
        &["checkout", "-q", "-b", "mine", "--track", "origin/main"],
    );
    commit(&clone, "mine.txt", "local on mine");

    let refs = read_refs(&info(&clone)).unwrap();
    let main = branch(&refs.branches, "main");
    assert_eq!(
        main.upstream.as_ref().map(|u| u.name.as_str()),
        Some("origin/main")
    );
    assert_eq!(counts(&main.upstream), Some((1, 1)), "diverged");
    assert_eq!(
        counts(&branch(&refs.branches, "old").upstream),
        Some((0, 1)),
        "behind"
    );
    assert_eq!(
        counts(&branch(&refs.branches, "mine").upstream),
        Some((1, 0)),
        "ahead"
    );

    let gone = branch(&refs.branches, "topic-local")
        .upstream
        .as_ref()
        .unwrap();
    assert_eq!(
        (gone.name.as_str(), gone.state),
        ("origin/topic", None),
        "gone"
    );
    assert_eq!(branch(&refs.branches, "plain").upstream, None);

    assert_eq!(refs.head_branch().map(|b| b.name.as_str()), Some("mine"));
    let names: Vec<_> = refs.branches.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["main", "mine", "old", "plain", "topic-local"]);

    let upstream_tip = git(&clone, &["rev-parse", "origin/main"]);
    let state = main.upstream.as_ref().unwrap().state.unwrap();
    assert_eq!(state.commit.hex(), upstream_tip);
}

#[test]
fn remote_branches_leave_out_origin_head() {
    let parent = TempDir::new().unwrap();
    let (source, clone) = cloned(parent.path());
    git(&source, &["branch", "feature/x"]);
    git(&clone, &["fetch", "-q"]);
    assert!(
        clone.join(".git/refs/remotes/origin/HEAD").exists(),
        "the clone made origin/HEAD"
    );

    let refs = read_refs(&info(&clone)).unwrap();
    let names: Vec<_> = refs.remote_branches.iter().map(|b| b.full_name()).collect();
    assert_eq!(names, ["origin/feature/x", "origin/main"]);
    assert_eq!(refs.remote_branches[0].remote, "origin");
    assert_eq!(refs.remote_branches[0].name, "feature/x");
}

#[test]
fn lightweight_annotated_and_tree_tags() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with_commit(root);
    git(root, &["tag", "light"]);
    git(root, &["tag", "-a", "v1.0", "-m", "Release one\n\nNotes."]);
    git(root, &["tag", "tree-tag", "HEAD^{tree}"]);

    let refs = read_refs(&info(root)).unwrap();
    let names: Vec<_> = refs.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["light", "tree-tag", "v1.0"]);
    let head = git(root, &["rev-parse", "HEAD"]);

    let light = &refs.tags[0];
    assert_eq!(light.commit.map(|c| c.hex()), Some(head.clone()));
    assert_eq!(light.annotation, None);

    assert_eq!(refs.tags[1].commit, None, "a tag on a tree has no commit");

    let annotated = &refs.tags[2];
    assert_eq!(
        annotated.commit.map(|c| c.hex()),
        Some(head),
        "peeled to the commit"
    );
    let note = annotated.annotation.as_ref().unwrap();
    assert_eq!(note.message, "Release one\n\nNotes.");
    assert_eq!(
        note.tagger.as_ref().map(|t| t.name.as_str()),
        Some("openAE")
    );
}

#[test]
fn stashes_newest_first() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with_commit(root);
    assert!(read_stashes(&info(root)).unwrap().is_empty());
    write(root, "file.txt", "first change\n");
    git(root, &["stash", "push", "-q", "-m", "first"]);
    write(root, "file.txt", "second change\n");
    git(root, &["stash", "push", "-q", "-m", "second"]);

    let stashes = read_stashes(&info(root)).unwrap();
    assert_eq!(stashes.len(), 2);
    assert_eq!(stashes[0].index, 0);
    assert!(
        stashes[0].message.ends_with("second"),
        "{}",
        stashes[0].message
    );
    assert!(
        stashes[1].message.ends_with("first"),
        "{}",
        stashes[1].message
    );
    assert_eq!(
        stashes[0].commit.hex(),
        git(root, &["rev-parse", "stash@{0}"])
    );
    assert_eq!(stashes[0].created.name, "openAE");
}

#[test]
fn main_and_linked_worktrees_locked_and_prunable() {
    let parent = TempDir::new().unwrap();
    let main_dir = parent.path().join("main");
    init_with_commit(&main_dir);
    git(&main_dir, &["worktree", "add", "-q", "-b", "a", "../wt-a"]);
    git(&main_dir, &["worktree", "add", "-q", "-b", "b", "../wt-b"]);
    git(
        &main_dir,
        &["worktree", "lock", "--reason", "on a USB drive", "../wt-a"],
    );
    std::fs::remove_dir_all(parent.path().join("wt-b")).unwrap();

    let list = read_worktrees(&info(&parent.path().join("wt-a"))).unwrap();
    assert_eq!(list.len(), 3);

    let main = &list[0];
    assert!(main.is_main && !main.is_current);
    assert!(same(main.path.as_deref().unwrap(), &main_dir));
    assert_eq!(main.head.as_ref().and_then(Head::branch), Some("main"));

    let a = &list[1];
    assert!(!a.is_main && a.is_current);
    assert_eq!(a.locked.as_deref(), Some("on a USB drive"));
    assert!(!a.prunable);
    assert_eq!(a.head.as_ref().and_then(Head::branch), Some("a"));

    let b = &list[2];
    assert!(b.prunable, "its folder is gone");
    assert_eq!(b.locked, None);
    assert_eq!(
        b.head.as_ref().and_then(Head::branch),
        Some("b"),
        "HEAD is in the git dir"
    );
}

#[test]
fn an_initialized_submodule() {
    let parent = TempDir::new().unwrap();
    let lib = parent.path().join("lib");
    let app = parent.path().join("app");
    init_with_commit(&lib);
    init_with_commit(&app);
    git(
        &app,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            "../lib",
            "vendor/lib",
        ],
    );
    git(&app, &["commit", "-q", "-m", "add lib"]);

    let modules = read_submodules(&info(&app)).unwrap();
    assert_eq!(modules.len(), 1);
    let module = &modules[0];
    assert_eq!(module.name, "vendor/lib");
    assert_eq!(module.path, "vendor/lib");
    assert!(module.url.as_deref().is_some_and(|u| u.contains("lib")));
    assert!(module.initialized);
    let lib_head = git(&lib, &["rev-parse", "HEAD"]);
    assert_eq!(module.recorded.map(|c| c.hex()), Some(lib_head.clone()));
    assert_eq!(module.checked_out.map(|c| c.hex()), Some(lib_head));
    assert!(!module.is_out_of_date());

    // Opened from inside the submodule, the repo is a submodule.
    assert_eq!(info(&app.join("vendor/lib")).kind, git::RepoKind::Submodule);
}
