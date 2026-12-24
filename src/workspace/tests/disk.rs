//! Changes on disk: tabs reload, follow and note deletes; rescans; which
//! reads an edit starts.

use std::path::Path;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use files_core::documents::DocumentState;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{
    disk_batch, git, open_file, open_workspace, open_workspace_at, read, run, shown_texts,
    tab_count,
};
use crate::files::watcher::WatcherEvent;

/// How many loads of the document at `path` have finished, and its state.
fn document_loads(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    path: &Path,
) -> (u64, Option<DocumentState>) {
    read(workspace, cx, |ws, cx| {
        let documents = ws.documents.read(cx);
        documents
            .id_for_path(path)
            .and_then(|id| documents.document(id))
            .map_or((0, None), |document| {
                (document.loads(), Some(document.state().clone()))
            })
    })
}

#[gpui_kit::test]
fn a_saved_file_reloads_its_tabs_once(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let a = dir.child("a.txt");
    open_file(&workspace, cx, a.path());
    run(&workspace, cx, "ctrl-\\");
    assert_eq!(document_loads(&workspace, cx, a.path()).0, 1);

    // An editor's save shows up as several events for the file and its
    // folder; the batch holds each path once and the document loads once.
    a.write_str("saved").expect("write file");
    disk_batch(
        &workspace,
        cx,
        vec![a.to_path_buf(), dir.to_path_buf(), a.to_path_buf()],
    );
    assert_eq!(document_loads(&workspace, cx, a.path()).0, 2);
    assert_eq!(shown_texts(&workspace, cx), ["saved", "saved"]);
}

#[gpui_kit::test]
fn a_deleted_file_shows_a_note_until_it_comes_back(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let a = dir.child("a.txt");
    open_file(&workspace, cx, a.path());

    std::fs::remove_file(a.path()).expect("delete file");
    disk_batch(&workspace, cx, vec![a.to_path_buf()]);
    let (_, state) = document_loads(&workspace, cx, a.path());
    assert_eq!(state, Some(DocumentState::Failed("File deleted".into())));
    assert_eq!(tab_count(&workspace, cx), 1, "the tab stays open");

    a.write_str("back").expect("restore file");
    disk_batch(&workspace, cx, vec![a.to_path_buf()]);
    assert_eq!(shown_texts(&workspace, cx), ["back"]);
}

#[gpui_kit::test]
fn renaming_a_folder_deletes_the_files_inside(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let inner = dir.child("folder/inner.txt");
    inner.write_str("inner").expect("write file");
    open_file(&workspace, cx, inner.path());
    let renamed = dir.path().join("renamed");
    std::fs::rename(dir.child("folder").path(), &renamed).expect("rename folder");
    // A folder rename reports the folder's two paths only.
    disk_batch(&workspace, cx, vec![dir.path().join("folder"), renamed]);
    let (_, state) = document_loads(&workspace, cx, inner.path());
    assert_eq!(state, Some(DocumentState::Failed("File deleted".into())));
}

#[gpui_kit::test]
fn an_open_tab_follows_its_file_even_where_the_tree_hides_it(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let log = dir.child("out/run.log");
    log.write_str("one").expect("write file");
    dir.child(".gitignore")
        .write_str("out/\n")
        .expect("write .gitignore");
    // Read the new rules, as a change to `.gitignore` does.
    disk_batch(&workspace, cx, vec![dir.path().join(".gitignore")]);
    open_file(&workspace, cx, log.path());
    assert_eq!(document_loads(&workspace, cx, log.path()).0, 1);

    log.write_str("two").expect("write file");
    disk_batch(&workspace, cx, vec![log.to_path_buf()]);
    assert_eq!(document_loads(&workspace, cx, log.path()).0, 2);
    assert_eq!(shown_texts(&workspace, cx), ["two"]);

    // Other paths, `.git` ones included, leave it alone.
    disk_batch(
        &workspace,
        cx,
        vec![
            dir.path().join("target/debug/app"),
            dir.path().join(".git/index"),
        ],
    );
    assert_eq!(document_loads(&workspace, cx, log.path()).0, 2);
}

#[gpui_kit::test]
fn a_rescan_reloads_what_the_watcher_missed(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let a = dir.child("a.txt");
    open_file(&workspace, cx, a.path());
    assert_eq!(document_loads(&workspace, cx, a.path()).0, 1);

    // Changed with no batch for it, as when the OS's buffer overflowed.
    a.write_str("missed").expect("write file");
    dir.child("late.txt").write_str("new").expect("write file");
    cx.update(|_, cx| {
        let watcher = workspace.read(cx).watcher.clone();
        watcher.update(cx, |_, cx| cx.emit(WatcherEvent::Rescan));
    });
    cx.run_until_parked();
    assert_eq!(shown_texts(&workspace, cx), ["missed"]);
    let late = dir.path().join("late.txt");
    assert!(read(&workspace, cx, |ws, cx| ws.tree.read(cx).knows(&late)));
}

#[gpui_kit::test]
fn edits_read_only_their_paths_and_git_noise_reads_nothing(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    dir.child("a.txt").write_str("a").expect("write file");
    // Tracked, though the tree hides every folder named `target`.
    dir.child("src/target/t.rs")
        .write_str("t")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);

    let root = dir.path().to_path_buf();
    let (workspace, cx) = open_workspace_at(cx, root);
    cx.run_until_parked();
    let reads = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        read(workspace, cx, |ws, cx| {
            let repo = ws.repo.read(cx);
            (repo.reads(), repo.path_reads())
        })
    };
    let unstaged = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        read(workspace, cx, |ws, cx| {
            ws.repo.read(cx).status().map_or_else(Vec::new, |status| {
                status
                    .unstaged()
                    .map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            })
        })
    };
    let (start, _) = reads(&workspace, cx);

    dir.child("src/target/t.rs")
        .write_str("edited")
        .expect("write file");
    disk_batch(&workspace, cx, vec![dir.path().join("src/target/t.rs")]);
    assert_eq!(unstaged(&workspace, cx), ["src/target/t.rs"]);
    assert_eq!(
        reads(&workspace, cx),
        (start + 1, 1),
        "one read, of that path"
    );

    // New objects and reflogs change nothing shown.
    disk_batch(
        &workspace,
        cx,
        vec![
            dir.path().join(".git/objects/ab/cdef"),
            dir.path().join(".git/logs/HEAD"),
            dir.path().join(".git/index.lock"),
        ],
    );
    assert_eq!(reads(&workspace, cx), (start + 1, 1));

    // The index moving reads the whole status, not a path.
    git(dir.path(), &["add", "src/target/t.rs"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/index")]);
    assert_eq!(reads(&workspace, cx), (start + 2, 1));
    assert!(unstaged(&workspace, cx).is_empty());
}

#[gpui_kit::test]
fn builds_writing_to_ignored_folders_start_no_reads(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    git(dir.path(), &["init", "-q"]);
    dir.child(".gitignore")
        .write_str("out/\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    let (workspace, cx) = open_workspace_at(cx, dir.path().to_path_buf());
    cx.run_until_parked();
    let reads = |cx: &mut VisualTestContext| {
        read(&workspace, cx, |ws, cx| {
            let repo = ws.repo.read(cx);
            (repo.reads(), repo.path_reads())
        })
    };
    let (start, _) = reads(cx);
    let built = |cx: &mut VisualTestContext, name: &str| {
        let file = dir.child("out/deep").child(name);
        file.write_str("built").expect("write file");
        disk_batch(&workspace, cx, vec![file.path().to_path_buf()]);
    };

    // The first read finds out; from then on it is known.
    built(cx, "one.o");
    assert_eq!(reads(cx), (start + 1, 1));
    built(cx, "two.o");
    built(cx, "three.o");
    assert_eq!(reads(cx), (start + 1, 1));

    // Something there is tracked after all: git's word counts again.
    git(dir.path(), &["add", "-f", "out/deep/one.o"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/index")]);
    assert_eq!(reads(cx), (start + 2, 1));
    dir.child("out/deep/one.o")
        .write_str("built again")
        .expect("write file");
    disk_batch(&workspace, cx, vec![dir.path().join("out/deep/one.o")]);
    assert_eq!(reads(cx), (start + 3, 2));
    let unstaged = read(&workspace, cx, |ws, cx| {
        let status = ws.repo.read(cx).status().cloned();
        status.is_some_and(|status| status.unstaged().count() == 1)
    });
    assert!(unstaged);
}
