//! `read_snapshot_paths`: after edits on disk, reading only the edited paths
//! again must give exactly what a full read gives.

mod common;

use std::path::{Path, PathBuf};

use assert_fs::TempDir;
use common::{diverged, git, init_with, run, write};
use git::{Change, Scope, Snapshot, WorktreeStatus, read_snapshot, read_snapshot_paths};

fn full(root: &Path) -> Snapshot {
    read_snapshot(root, Scope::STATUS)
        .expect("status reads")
        .expect("a repo")
}

fn status_of(snapshot: &Snapshot) -> &WorktreeStatus {
    snapshot.status.as_ref().expect("a work tree")
}

/// Reads `changed` (relative to `root`) again on top of `before` and checks
/// the result against a full read, marks included. Returns the status.
fn refresh_matches_full(root: &Path, before: &Snapshot, changed: &[&str]) -> WorktreeStatus {
    let paths: Vec<PathBuf> = changed.iter().map(|path| root.join(path)).collect();
    let refreshed = read_snapshot_paths(root, status_of(before), &paths)
        .expect("refresh reads")
        .expect("a repo");
    let full = full(root);
    assert_eq!(
        status_of(&refreshed),
        status_of(&full),
        "status after {changed:?}"
    );
    assert_eq!(refreshed.marks, full.marks, "marks after {changed:?}");
    assert_eq!(refreshed.refs, None, "a path read leaves the refs alone");
    status_of(&full).clone()
}

#[test]
fn edits_new_files_and_deletes_match_a_full_read() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(
        root,
        &[("a.txt", "a\n"), ("b.txt", "b\n"), ("lib/c.txt", "c\n")],
    );
    // Staged, then edited again: the staged side must survive the refresh.
    write(root, "b.txt", "b2\n");
    git(root, &["add", "b.txt"]);
    let before = full(root);

    write(root, "a.txt", "a2\n");
    write(root, "b.txt", "b3\n");
    write(root, "new/deep/n.txt", "n\n");
    std::fs::remove_file(root.join("lib/c.txt")).unwrap();
    let status = refresh_matches_full(root, &before, &["a.txt", "b.txt", "new", "lib/c.txt"]);
    let b = status.get("b.txt").expect("b.txt differs");
    assert_eq!(
        (b.staged, b.unstaged),
        (Some(Change::Modified), Some(Change::Modified))
    );
}

#[test]
fn an_edit_undone_drops_the_entry() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(root, &[("a.txt", "a\n")]);
    write(root, "a.txt", "changed\n");
    let before = full(root);
    assert!(!status_of(&before).is_clean());

    write(root, "a.txt", "a\n");
    let status = refresh_matches_full(root, &before, &["a.txt"]);
    assert!(status.is_clean());
}

#[test]
fn a_folder_rename_reported_as_its_two_paths_matches_a_full_read() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(
        root,
        &[("folder/x.txt", "x\n"), ("folder/sub/y.txt", "y\n")],
    );
    let before = full(root);

    std::fs::rename(root.join("folder"), root.join("renamed")).unwrap();
    refresh_matches_full(root, &before, &["folder", "renamed"]);
}

#[test]
fn tracked_files_the_tree_hides_still_count() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // Tracked before `out/` was ignored, and a tracked file in a `target`
    // folder that isn't the build output.
    init_with(root, &[("out/kept.txt", "k\n"), ("src/target/t.rs", "t\n")]);
    write(root, ".gitignore", "out/\n");
    git(root, &["add", ".gitignore"]);
    git(root, &["commit", "-q", "-m", "ignore out"]);
    let before = full(root);

    write(root, "out/kept.txt", "k2\n");
    write(root, "out/new.log", "ignored\n");
    write(root, "src/target/t.rs", "t2\n");
    let status = refresh_matches_full(
        root,
        &before,
        &["out/kept.txt", "out/new.log", "src/target/t.rs"],
    );
    assert_eq!(
        status
            .unstaged()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["out/kept.txt", "src/target/t.rs"]
    );
    assert_eq!(status.untracked().count(), 0, "ignored files stay out");
}

#[test]
fn ignored_churn_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(root, &[(".gitignore", "build/\n"), ("a.txt", "a\n")]);
    write(root, "a.txt", "a2\n");
    let before = full(root);

    for i in 0..100 {
        write(root, &format!("build/obj/f{i}.o"), "o");
    }
    let changed: Vec<String> = (0..100).map(|i| format!("build/obj/f{i}.o")).collect();
    let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
    let status = refresh_matches_full(root, &before, &changed);
    assert_eq!(&status, status_of(&before));
}

#[test]
fn many_paths_collapse_to_their_folders_and_still_match() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(root, &[("keep.txt", "k\n")]);
    let before = full(root);

    let names: Vec<String> = (0..150)
        .map(|i| format!("gen/part{}/f{i}.txt", i % 7))
        .collect();
    for name in &names {
        write(root, name, "x");
    }
    write(root, "keep.txt", "k2\n");
    let mut changed: Vec<&str> = names.iter().map(String::as_str).collect();
    changed.push("keep.txt");
    let status = refresh_matches_full(root, &before, &changed);
    assert_eq!(status.untracked().count(), 150);
}

#[test]
fn a_folder_opened_inside_the_repo_reads_paths_from_the_top() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path();
    init_with(repo, &[("app/a.txt", "a\n"), ("other.txt", "o\n")]);
    let root = repo.join("app");
    let before = full(&root);

    write(repo, "app/a.txt", "a2\n");
    let status = refresh_matches_full(&root, &before, &["a.txt"]);
    assert_eq!(
        status
            .unstaged()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["app/a.txt"]
    );
}

#[test]
fn a_conflict_survives_an_edit_of_the_conflicted_file() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    diverged(root);
    run(root, &["merge", "-q", "other"], true);
    let before = full(root);
    assert_eq!(status_of(&before).conflicts().count(), 1);

    write(root, "file.txt", "resolving\n");
    refresh_matches_full(root, &before, &["file.txt"]);
}

#[test]
fn names_with_glob_characters_are_taken_literally() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(
        root,
        &[("a[1].txt", "a\n"), ("a1.txt", "1\n"), ("star.txt", "s\n")],
    );
    write(root, "a1.txt", "edited\n");
    let before = full(root);

    // Only `a[1].txt` is named; as a glob it would match `a1.txt` too, and
    // drop that file's edit from the merge.
    write(root, "a[1].txt", "edited\n");
    refresh_matches_full(root, &before, &["a[1].txt"]);
}

#[test]
fn ignored_folders_are_named_unless_something_there_is_tracked() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(root, &[("out/kept.txt", "k\n"), ("src/a.txt", "a\n")]);
    write(root, ".gitignore", "out/\nbuild/\n*.log\n");
    git(root, &["add", ".gitignore"]);
    git(root, &["commit", "-q", "-m", "rules"]);
    let before = full(root);

    let changed = [
        "app/build/x/y.o",
        "build",
        "out/new.txt",
        "src/a.log",
        "src/new.txt",
    ];
    for path in ["app/build/x/y.o", "build/z.o", "out/new.txt", "src/a.log"] {
        write(root, path, "x");
    }
    write(root, "src/new.txt", "x");
    let paths = changed.map(|path| root.join(path));
    let refreshed = read_snapshot_paths(root, status_of(&before), &paths)
        .expect("refresh reads")
        .expect("a repo");
    let ignored: Vec<PathBuf> = [root.join("app").join("build"), root.join("build")].into();
    assert_eq!(refreshed.ignored, ignored);
    refresh_matches_full(root, &before, &changed);
}

#[test]
fn new_ignore_rules_count_for_everything_below_them() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    init_with(root, &[("app/a.txt", "a\n")]);
    write(root, "app/gen/one.txt", "1\n");
    write(root, "app/gen/two.txt", "2\n");
    write(root, "other.txt", "o\n");
    let before = full(root);
    assert_eq!(status_of(&before).untracked().count(), 3);

    // Files that were listed go away, also when they change themselves.
    write(root, "app/.gitignore", "gen/\n");
    write(root, "app/gen/one.txt", "11\n");
    let changed = ["app/.gitignore", "app/gen/one.txt"];
    let status = refresh_matches_full(root, &before, &changed);
    assert_eq!(status.untracked().count(), 2);

    let before = full(root);
    std::fs::remove_file(root.join("app/.gitignore")).unwrap();
    let status = refresh_matches_full(root, &before, &changed[..1]);
    assert_eq!(status.untracked().count(), 3);
}
