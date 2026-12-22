//! The repo store and the tree's Git marks following edits, stages and
//! commits.

use std::path::Path;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{disk_batch, git, open_repo_workspace, open_workspace, open_workspace_at, read};

/// The marks the tree holds, as sorted root-relative paths and letters;
/// folders end in `/`.
fn tree_marks(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    read(workspace, cx, |ws, cx| {
        let Some(status) = ws.tree.read(cx).git_status() else {
            return Vec::new();
        };
        let name = |path: &Path| {
            path.strip_prefix(&ws.root)
                .expect("under the root")
                .to_string_lossy()
                .replace('\\', "/")
        };
        let mut marks: Vec<String> = status
            .files
            .iter()
            .map(|(path, status)| format!("{} {}", name(path), status.letter()))
            .chain(
                status
                    .folders
                    .iter()
                    .map(|(path, status)| format!("{}/ {}", name(path), status.letter())),
            )
            .collect();
        marks.sort();
        marks
    })
}

fn branch(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    read(workspace, cx, |ws, cx| {
        ws.repo.read(cx).branch().map(str::to_string)
    })
}

#[gpui_kit::test]
fn the_tree_marks_changes_until_they_are_committed(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    for name in ["a.txt", "b.txt", "lib/c.txt"] {
        dir.child(name).write_str(name).expect("write file");
    }
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    dir.child("a.txt").write_str("edited").expect("write file");
    dir.child("lib/new.txt")
        .write_str("new")
        .expect("write file");

    let root = dir.path().to_path_buf();
    let (workspace, cx) = open_workspace_at(cx, root);
    cx.run_until_parked();
    assert_eq!(branch(&workspace, cx).as_deref(), Some("main"));
    assert_eq!(
        tree_marks(&workspace, cx),
        ["a.txt M", "lib/ U", "lib/new.txt U"]
    );

    // A commit touches only `.git`, which the watcher reports on its own.
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "second"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/index")]);
    assert!(tree_marks(&workspace, cx).is_empty());

    // An edit the tree shows reads the status again.
    dir.child("b.txt").write_str("edited").expect("write file");
    disk_batch(&workspace, cx, vec![dir.path().join("b.txt")]);
    assert_eq!(tree_marks(&workspace, cx), ["b.txt M"]);

    // So does switching branches.
    git(dir.path(), &["checkout", "-q", "-b", "topic"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/HEAD")]);
    assert_eq!(branch(&workspace, cx).as_deref(), Some("topic"));
}

#[gpui_kit::test]
fn a_folder_outside_a_repo_does_no_git_work(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let reads = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        read(workspace, cx, |ws, cx| ws.repo.read(cx).reads())
    };
    assert_eq!(reads(&workspace, cx), 1, "one read finds no repo");
    dir.child("a.txt").write_str("edited").expect("write file");
    disk_batch(&workspace, cx, vec![dir.path().join("a.txt")]);
    assert_eq!(reads(&workspace, cx), 1, "file changes start no read");
    assert_eq!(branch(&workspace, cx), None);
    assert!(tree_marks(&workspace, cx).is_empty());
    assert!(read(&workspace, cx, |ws, cx| ws.repo.read(cx).error()).is_none());

    // `git init` writes under `.git`, which tries again.
    git(dir.path(), &["init", "-q"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/HEAD")]);
    assert_eq!(branch(&workspace, cx).as_deref(), Some("main"));
    assert_eq!(
        tree_marks(&workspace, cx),
        ["a.txt U", "b.txt U", "c.txt U"]
    );
}

#[gpui_kit::test]
fn refreshes_asked_for_during_a_read_queue_one_rerun(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    let git = read(&workspace, cx, |ws, _| ws.repo.clone());
    cx.update(|_, cx| {
        git.update(cx, |git, cx| {
            for _ in 0..5 {
                git.refresh(cx);
            }
        });
    });
    cx.run_until_parked();
    // The startup read, then one read for the first refresh and one rerun
    // for the four that arrived while it ran.
    assert_eq!(cx.update(|_, cx| git.read(cx).reads()), 3);
}

#[gpui_kit::test]
fn the_repo_store_follows_stages_commits_and_edits(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;

    use git::Change;

    use crate::git::repo_store::RepoChanged;

    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a"), ("b.txt", "b")]);
    let repo = read(&workspace, cx, |ws, _| ws.repo.clone());
    let events: Rc<RefCell<Vec<RepoChanged>>> = Rc::default();
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&repo, move |_, event: &RepoChanged, _| {
            seen.borrow_mut().push(*event)
        })
        .detach();
    });
    let staged = |cx: &mut VisualTestContext, path: &str| {
        cx.update(|_, cx| {
            let status = repo.read(cx).status().cloned();
            status.and_then(|s| s.get(path).and_then(|f| f.staged))
        })
    };
    let head_commit = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let refs = repo.read(cx).refs().cloned();
            refs.and_then(|r| r.head_branch().map(|b| b.commit.hex()))
        })
    };

    // Staging touches only `.git`; the store sees it as staged.
    dir.child("a.txt").write_str("edited").expect("write file");
    git(dir.path(), &["add", "a.txt"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/index")]);
    assert_eq!(staged(cx, "a.txt"), Some(Change::Modified));

    // A commit moves the branch, which the refs show. It writes the branch
    // through a lock file renamed over it; an index change alone leaves
    // the refs unread.
    git(dir.path(), &["commit", "-q", "-m", "second"]);
    disk_batch(
        &workspace,
        cx,
        vec![
            dir.path().join(".git/index"),
            dir.path().join(".git/refs/heads/main.lock"),
            dir.path().join(".git/refs/heads/main"),
        ],
    );
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir.path())
        .output()
        .expect("git runs");
    let head = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    assert_eq!(head_commit(cx), Some(head));
    assert_eq!(staged(cx, "a.txt"), None);

    // An edit re-reads the status only.
    events.borrow_mut().clear();
    dir.child("b.txt").write_str("edited").expect("write file");
    disk_batch(&workspace, cx, vec![dir.path().join("b.txt")]);
    assert_eq!(
        events.borrow().as_slice(),
        [RepoChanged {
            status: true,
            refs: false
        }]
    );
    let unstaged = cx.update(|_, cx| {
        let status = repo.read(cx).status().cloned();
        status.and_then(|s| s.get("b.txt").and_then(|f| f.unstaged))
    });
    assert_eq!(unstaged, Some(Change::Modified));
}
