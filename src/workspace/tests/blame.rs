//! Inline blame, "show commit for this line" and file history.

use std::path::Path;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{
    commit_at, diff_text, disk_batch, dispatch, file_view, git, history, history_click,
    history_file_click, layout, open_file, open_repo_workspace, read, reopen, run, saved,
    set_caret, tab_count,
};
use crate::commands;
use crate::editor::file_panel::FilePanel;
use crate::git::history_panel::HistoryPanel;

/// Commits what is staged as `message`, by `author`, `at` seconds from now.
fn commit_by(dir: &Path, message: &str, author: &str, at: i64) {
    let date = format!("@{} +0000", crate::when::unix_now() + at);
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
        ])
        .args(["-c", "commit.gpgsign=false", "commit", "-q", "-m", message])
        .env("GIT_AUTHOR_NAME", author)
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
}

/// The active file tab's inline blame, once the reads behind it are done.
fn blame_note(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<(u32, String)> {
    cx.run_until_parked();
    let view = file_view(workspace, cx);
    cx.update(|_, cx| view.read(cx).blame_note())
}

/// f.txt: `one` and `three` from `first` (by openAE, two hours ago), `two`
/// from `second` (by Ana, an hour ago). f.txt open.
fn blame_workspace(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, TempDir) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("other.txt", "x\n")]);
    dir.child("f.txt")
        .write_str("one\n2\nthree\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_by(dir.path(), "first", "openAE", -7200);
    dir.child("f.txt")
        .write_str("one\ntwo\nthree\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_by(dir.path(), "second", "Ana", -3600);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    open_file(&workspace, cx, dir.child("f.txt").path());
    (workspace, cx, dir)
}

#[gpui_kit::test]
fn inline_blame_follows_the_caret(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = blame_workspace(cx);
    assert_eq!(
        blame_note(&workspace, cx),
        Some((0, "openAE, 2 hours ago · first".into()))
    );
    set_caret(&workspace, cx, 1);
    assert_eq!(
        blame_note(&workspace, cx),
        Some((1, "Ana, 1 hour ago · second".into()))
    );

    // A line edited on disk isn't committed; the others keep their commit.
    let f = dir.child("f.txt");
    f.write_str("one\ntwo\nthree, edited\n")
        .expect("write file");
    disk_batch(&workspace, cx, vec![f.to_path_buf()]);
    set_caret(&workspace, cx, 2);
    assert_eq!(
        blame_note(&workspace, cx),
        Some((2, "Not committed yet".into()))
    );
    set_caret(&workspace, cx, 1);
    assert_eq!(blame_note(&workspace, cx).map(|note| note.0), Some(1));

    // A file that isn't in HEAD has none.
    dir.child("new.txt").write_str("n\n").expect("write file");
    open_file(&workspace, cx, dir.child("new.txt").path());
    assert_eq!(blame_note(&workspace, cx), None);
}

#[gpui_kit::test]
fn a_commit_updates_the_inline_blame(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = blame_workspace(cx);
    let f = dir.child("f.txt");
    f.write_str("ONE\ntwo\nthree\n").expect("write file");
    disk_batch(&workspace, cx, vec![f.to_path_buf()]);
    assert_eq!(
        blame_note(&workspace, cx),
        Some((0, "Not committed yet".into()))
    );
    git(dir.path(), &["add", "-A"]);
    commit_by(dir.path(), "shout", "Bo", -60);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    assert_eq!(
        blame_note(&workspace, cx),
        Some((0, "Bo, 1 minute ago · shout".into()))
    );
}

#[gpui_kit::test]
fn the_inline_blame_toggle_reaches_every_tab_and_is_saved(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = blame_workspace(cx);
    run(&workspace, cx, "ctrl-\\");
    open_file(&workspace, cx, dir.child("f.txt").path());
    let views = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        read(workspace, cx, |ws, cx| {
            ws.panes(cx)
                .into_iter()
                .flat_map(|pane| pane.panels)
                .filter_map(|panel| {
                    let panel = ws.panel(panel, cx)?;
                    let file = panel.as_any().downcast_ref::<Entity<FilePanel>>()?;
                    Some(file.read(cx).view().read(cx).blame_note().is_some())
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(views(&workspace, cx), [true, true]);
    dispatch(cx, Box::new(commands::ToggleInlineBlame));
    assert_eq!(views(&workspace, cx), [false, false]);
    let state = saved(&workspace, cx);
    assert!(!state.view.inline_blame);

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(views(&restored, cx), [false, false]);
    dispatch(cx, Box::new(commands::ToggleInlineBlame));
    assert_eq!(views(&restored, cx), [true, true]);
}

#[gpui_kit::test]
fn show_commit_for_this_line_selects_it_in_history(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = blame_workspace(cx);
    set_caret(&workspace, cx, 1);
    dispatch(cx, Box::new(commands::ShowLineCommit));
    assert_eq!(layout(&workspace, cx), [["f.txt", "History"]]);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.detail_text(cx)),
        ["second", "M f.txt"]
    );
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.selected_subject(cx)).as_deref(),
        Some("second")
    );

    // A line not committed yet has no commit to show.
    open_file(&workspace, cx, dir.child("f.txt").path());
    let f = dir.child("f.txt");
    f.write_str("one\ntwo\nthree\nfour\n").expect("write file");
    disk_batch(&workspace, cx, vec![f.to_path_buf()]);
    set_caret(&workspace, cx, 3);
    dispatch(cx, Box::new(commands::ShowLineCommit));
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.detail_text(cx))[0],
        "second"
    );
}

#[gpui_kit::test]
fn show_commit_for_this_line_reads_the_blame_when_the_inline_blame_is_off(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = blame_workspace(cx);
    dispatch(cx, Box::new(commands::ToggleInlineBlame));
    // Closed and opened again with the blame off: nothing has read it.
    let state = saved(&workspace, cx);
    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(blame_note(&restored, cx), None);
    set_caret(&restored, cx, 1);
    dispatch(cx, Box::new(commands::ShowLineCommit));
    cx.run_until_parked();
    assert_eq!(layout(&restored, cx), [["f.txt", "History"]]);
    assert_eq!(
        history(&restored, cx, |tab, cx| tab.selected_subject(cx)).as_deref(),
        Some("second")
    );
    // Still off: reading it for the command shows no note.
    run(&restored, cx, "ctrl-shift-tab");
    assert_eq!(blame_note(&restored, cx), None);
}

/// a.txt: `first` adds it, `edit a` edits it, `rename to b` renames it to
/// b.txt (and edits it), `edit b` edits b.txt; `other` touches only c.txt.
fn renamed_file_workspace(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, TempDir) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("c.txt", "c\n")]);
    let lines = "1\n2\n3\n4\n5\n";
    dir.child("a.txt").write_str(lines).expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "first", 100);
    dir.child("a.txt")
        .write_str("1\n2\n3\n4\n5\n6\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "edit a", 200);
    git(dir.path(), &["mv", "a.txt", "b.txt"]);
    dir.child("b.txt")
        .write_str("1\n2\n3\n4\n5\n6\n7\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "rename to b", 300);
    dir.child("c.txt").write_str("c2\n").expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "other", 400);
    dir.child("b.txt")
        .write_str("1\n2\n3\n4\n5\n6\n7\n8\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "edit b", 500);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    (workspace, cx, dir)
}

#[gpui_kit::test]
fn file_history_follows_a_rename(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = renamed_file_workspace(cx);
    open_file(&workspace, cx, dir.child("b.txt").path());
    dispatch(cx, Box::new(commands::ShowFileHistory));
    assert_eq!(layout(&workspace, cx), [["b.txt", "b.txt · History"]]);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.file_rows(cx)),
        [
            "M edit b",
            "R rename to b",
            "M edit a as a.txt",
            "A first as a.txt"
        ]
    );

    // A commit from before the rename diffs the file under its old name,
    // and lists it first.
    history_click(&workspace, cx, "edit a", false);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.detail_text(cx))[..2],
        ["edit a", "M a.txt"]
    );
    history_file_click(&workspace, cx, "M a.txt");
    assert!(diff_text(&workspace, cx).starts_with("--- a/a.txt\n+++ b/a.txt\n"));
    assert!(diff_text(&workspace, cx).ends_with(" 5\n+6\n"));
    // The rename diffs old name against new.
    let b = dir.child("b.txt").to_path_buf();
    cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.open_file_history(&b, window, cx)));
    history_click(&workspace, cx, "rename to b", false);
    history_file_click(&workspace, cx, "R b.txt");
    assert!(diff_text(&workspace, cx).starts_with("--- a/a.txt\n+++ b/b.txt\n"));
    assert!(diff_text(&workspace, cx).ends_with(" 6\n+7\n"));

    // From b.txt's tab, the command turns to its history again; from the
    // old name's diff it would open a.txt's own history.
    open_file(&workspace, cx, dir.child("b.txt").path());
    dispatch(cx, Box::new(commands::ShowFileHistory));
    assert_eq!(layout(&workspace, cx)[0][..2], ["b.txt", "b.txt · History"]);
    assert_eq!(tab_count(&workspace, cx), 4, "no new file history tab");
}

#[gpui_kit::test]
fn the_tree_and_source_control_open_file_history(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = renamed_file_workspace(cx);
    let b = dir.child("b.txt").to_path_buf();
    let tree = read(&workspace, cx, |ws, _| ws.tree.clone());
    cx.update(|_, cx| {
        tree.update(cx, |_, cx| {
            cx.emit(crate::files::file_tree::FileTreeEvent::FileHistory(
                b.clone(),
            ))
        })
    });
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [["b.txt · History"]]);
    let scm = read(&workspace, cx, |ws, _| ws.source_control.clone());
    let event = crate::git::source_control::SourceControlEvent::FileHistory(b.clone());
    cx.update(|_, cx| scm.update(cx, |_, cx| cx.emit(event)));
    cx.run_until_parked();
    assert_eq!(
        layout(&workspace, cx),
        [["b.txt · History"]],
        "turns to the same tab"
    );
    // The log is a tab of its own.
    dispatch(cx, Box::new(commands::ShowHistory));
    assert_eq!(layout(&workspace, cx), [["b.txt · History", "History"]]);
}

#[gpui_kit::test]
fn a_file_history_tab_comes_back(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = renamed_file_workspace(cx);
    open_file(&workspace, cx, dir.child("b.txt").path());
    dispatch(cx, Box::new(commands::ShowFileHistory));
    dispatch(cx, Box::new(commands::ShowHistory));
    let state = saved(&workspace, cx);

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(
        layout(&restored, cx),
        [["b.txt", "b.txt · History", "History"]]
    );
    run(&restored, cx, "ctrl-1");
    let file_history = read(&restored, cx, |ws, cx| {
        let pane = ws.active_pane(cx).expect("a pane");
        let panel = ws.panel(pane.panels[1], cx).expect("the tab");
        panel
            .as_any()
            .downcast_ref::<Entity<HistoryPanel>>()
            .cloned()
    })
    .expect("a History tab");
    let rows = cx.update(|_, cx| file_history.read(cx).file_rows(cx));
    assert_eq!(rows.len(), 4);
}
