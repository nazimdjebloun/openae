//! `git_status` against real repos that the `git` CLI builds in temp folders.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use git::git_status::{FileStatus, GitStatus, read_status};

use FileStatus::*;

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
    // A merge that stops on a conflict exits non-zero on purpose.
    if !output.status.success() && args[0] != "merge" {
        panic!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// A repo with one commit holding `files`.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    for (path, text) in files {
        dir.child(path).write_str(text).expect("write file");
    }
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    dir
}

fn status(root: &Path) -> GitStatus {
    read_status(root).expect("status reads").expect("a repo")
}

/// Files as sorted root-relative paths, for readable assertions.
fn marks(
    root: &Path,
    map: &std::collections::HashMap<std::path::PathBuf, FileStatus>,
) -> BTreeMap<String, FileStatus> {
    map.iter()
        .map(|(path, status)| {
            let rel = path.strip_prefix(root).expect("under the root");
            (rel.to_string_lossy().replace('\\', "/"), *status)
        })
        .collect()
}

fn expect(entries: &[(&str, FileStatus)]) -> BTreeMap<String, FileStatus> {
    entries.iter().map(|(p, s)| (p.to_string(), *s)).collect()
}

#[test]
fn each_kind_of_change_gets_its_mark() {
    let dir = repo(&[
        ("edited.txt", "one\n"),
        ("old.txt", "a file that moves\n"),
        ("src/kept.rs", "fn kept() {}\n"),
        ("src/gone.rs", "fn gone() {}\n"),
    ]);
    let root = dir.path();
    dir.child("edited.txt").write_str("two\n").unwrap();
    dir.child("staged.txt").write_str("new\n").unwrap();
    git(root, &["add", "staged.txt"]);
    dir.child("fresh/untracked.txt").write_str("?\n").unwrap();
    std::fs::remove_file(root.join("src/gone.rs")).unwrap();
    git(root, &["mv", "old.txt", "moved.txt"]);

    let status = status(root);
    assert_eq!(status.branch, "main");
    assert_eq!(
        marks(root, &status.files),
        expect(&[
            ("edited.txt", Modified),
            ("fresh/untracked.txt", Untracked),
            ("moved.txt", Renamed),
            ("src/gone.rs", Deleted),
            ("staged.txt", Added),
        ])
    );
    assert_eq!(
        marks(root, &status.folders),
        expect(&[("fresh", Untracked), ("src", Modified)])
    );
}

#[test]
fn a_staged_file_edited_again_stays_added() {
    let dir = repo(&[("a.txt", "a\n")]);
    dir.child("b.txt").write_str("one\n").unwrap();
    git(dir.path(), &["add", "b.txt"]);
    dir.child("b.txt").write_str("two\n").unwrap();
    assert_eq!(
        marks(dir.path(), &status(dir.path()).files),
        expect(&[("b.txt", Added)])
    );
}

#[test]
fn a_merge_conflict_is_marked_conflicted() {
    let dir = repo(&[("lib/shared.txt", "base\n"), ("other.txt", "x\n")]);
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "theirs"]);
    dir.child("lib/shared.txt").write_str("theirs\n").unwrap();
    git(root, &["commit", "-q", "-am", "theirs"]);
    git(root, &["checkout", "-q", "main"]);
    dir.child("lib/shared.txt").write_str("ours\n").unwrap();
    git(root, &["commit", "-q", "-am", "ours"]);
    git(root, &["merge", "-q", "theirs"]);

    let status = status(root);
    assert_eq!(
        marks(root, &status.files),
        expect(&[("lib/shared.txt", Conflicted)])
    );
    assert_eq!(marks(root, &status.folders), expect(&[("lib", Conflicted)]));
}

#[test]
fn committing_clears_the_marks() {
    let dir = repo(&[("a.txt", "a\n")]);
    dir.child("a.txt").write_str("b\n").unwrap();
    dir.child("n/new.txt").write_str("new\n").unwrap();
    assert_eq!(status(dir.path()).files.len(), 2);

    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "second"]);
    let status = status(dir.path());
    assert!(status.files.is_empty(), "{:?}", status.files);
    assert!(status.folders.is_empty());
}

#[test]
fn ignored_files_get_no_mark() {
    let dir = repo(&[(".gitignore", "build/\n*.log\n")]);
    dir.child("build/out.bin").write_str("0").unwrap();
    dir.child("run.log").write_str("log").unwrap();
    dir.child("kept.txt").write_str("k").unwrap();
    assert_eq!(
        marks(dir.path(), &status(dir.path()).files),
        expect(&[("kept.txt", Untracked)])
    );
}

#[test]
fn a_root_inside_a_repo_sees_only_its_own_files() {
    let dir = repo(&[("app/main.rs", "fn main() {}\n"), ("top.txt", "t\n")]);
    dir.child("app/main.rs")
        .write_str("fn main() { }\n")
        .unwrap();
    dir.child("app/deep/new.rs").write_str("\n").unwrap();
    dir.child("top.txt").write_str("changed\n").unwrap();

    let root = dir.path().join("app");
    let status = status(&root);
    assert_eq!(status.branch, "main");
    assert_eq!(
        marks(&root, &status.files),
        expect(&[("deep/new.rs", Untracked), ("main.rs", Modified)])
    );
    assert_eq!(
        marks(&root, &status.folders),
        expect(&[("deep", Untracked)])
    );
}

#[test]
fn a_detached_head_shows_the_short_id() {
    let dir = repo(&[("a.txt", "a\n")]);
    git(dir.path(), &["checkout", "-q", "--detach"]);
    let branch = status(dir.path()).branch;
    assert!(
        branch.len() >= 7 && branch.chars().all(|c| c.is_ascii_hexdigit()),
        "{branch}"
    );
}

#[test]
fn a_new_repo_reports_its_unborn_branch() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    dir.child("first.txt").write_str("1").unwrap();
    let status = status(dir.path());
    assert_eq!(status.branch, "main");
    assert_eq!(
        marks(dir.path(), &status.files),
        expect(&[("first.txt", Untracked)])
    );
}

#[test]
fn a_folder_outside_any_repo_has_no_status() {
    let dir = TempDir::new().unwrap();
    dir.child("a.txt").write_str("a").unwrap();
    assert_eq!(read_status(dir.path()).unwrap(), None);
}
