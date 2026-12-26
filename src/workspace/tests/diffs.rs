//! Diff tabs: following their file, the view toggles, new and binary files.

use assert_fs::prelude::*;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{
    diff_text, disk_batch, dispatch, document_tabs, git, layout, open_diff, open_file,
    open_repo_workspace, open_workspace, run, shown_diff,
};
use crate::commands;

#[gpui_kit::test]
fn a_diff_tab_follows_its_file(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("src/a.txt", "one\ntwo\n")]);
    let a = dir.child("src/a.txt");
    a.write_str("one\n2\n").expect("write file");
    disk_batch(&workspace, cx, vec![a.to_path_buf()]);
    open_diff(&workspace, cx, a.path());
    assert_eq!(layout(&workspace, cx), [["a.txt · Diff"]]);
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/src/a.txt\n+++ b/src/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n"
    );

    // An edit on disk rebuilds it.
    a.write_str("one\n2\nthree\n").expect("write file");
    disk_batch(&workspace, cx, vec![a.to_path_buf()]);
    assert!(diff_text(&workspace, cx).ends_with("+2\n+three\n"));

    // Back to the committed text.
    a.write_str("one\ntwo\n").expect("write file");
    disk_batch(&workspace, cx, vec![a.to_path_buf()]);
    assert_eq!(diff_text(&workspace, cx), "[No changes]");
}

#[gpui_kit::test]
fn new_files_diff_against_nothing(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a\n")]);
    let staged = dir.child("staged.txt");
    staged.write_str("s\n").expect("write file");
    git(dir.path(), &["add", "staged.txt"]);
    let loose = dir.child("loose.txt");
    loose.write_str("l\n").expect("write file");
    disk_batch(
        &workspace,
        cx,
        vec![staged.to_path_buf(), loose.to_path_buf()],
    );

    open_diff(&workspace, cx, staged.path());
    assert_eq!(
        diff_text(&workspace, cx),
        "--- /dev/null\n+++ b/staged.txt\n@@ -0,0 +1 @@\n+s\n"
    );
    open_diff(&workspace, cx, loose.path());
    assert_eq!(
        diff_text(&workspace, cx),
        "--- /dev/null\n+++ b/loose.txt\n@@ -0,0 +1 @@\n+l\n"
    );
}

#[gpui_kit::test]
fn committing_empties_an_open_diff(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a\n")]);
    let a = dir.child("a.txt");
    a.write_str("b\n").expect("write file");
    disk_batch(&workspace, cx, vec![a.to_path_buf()]);
    open_diff(&workspace, cx, a.path());
    assert!(diff_text(&workspace, cx).contains("+b"));

    git(dir.path(), &["commit", "-q", "-am", "second"]);
    disk_batch(&workspace, cx, vec![dir.path().join(".git/index")]);
    assert_eq!(diff_text(&workspace, cx), "[No changes]");
}

#[gpui_kit::test]
fn a_binary_file_shows_the_file_tab_note(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a")]);
    let pic = dir.child("pic.bin");
    pic.write_binary(b"\x00\x01").expect("write file");
    open_diff(&workspace, cx, pic.path());
    assert_eq!(diff_text(&workspace, cx), "[Binary file — no preview]");
}

#[gpui_kit::test]
fn open_diff_does_nothing_outside_a_git_repository(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let a = dir.child("a.txt");
    open_file(&workspace, cx, a.path());
    dispatch(cx, Box::new(commands::OpenDiff));
    assert_eq!(layout(&workspace, cx), [["a.txt"]]);
}

#[gpui_kit::test]
fn a_file_and_its_diff_sit_in_two_panes(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a\n")]);
    let a = dir.child("a.txt");
    a.write_str("b\n").expect("write file");
    open_file(&workspace, cx, a.path());
    dispatch(cx, Box::new(commands::OpenDiff));
    assert_eq!(layout(&workspace, cx), [["a.txt", "a.txt · Diff"]]);
    dispatch(cx, Box::new(commands::MoveTabToNextPane));
    assert_eq!(layout(&workspace, cx), [["a.txt"], ["a.txt · Diff"]]);
    // One document behind both.
    assert_eq!(document_tabs(&workspace, cx, a.path()), 2);
    assert!(diff_text(&workspace, cx).contains("+b"));

    // Opening the diff again from the file's pane adds one there.
    run(&workspace, cx, "ctrl-1");
    dispatch(cx, Box::new(commands::OpenDiff));
    assert_eq!(
        layout(&workspace, cx),
        [vec!["a.txt", "a.txt · Diff"], vec!["a.txt · Diff"]]
    );
}

#[gpui_kit::test]
fn the_diff_view_toggles_and_new_tabs_follow(cx: &mut TestAppContext) {
    use gpui_kit::component::diff::DiffMode;
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    open_diff(&workspace, cx, dir.child("a.txt").path());
    let view = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        let diff = shown_diff(workspace, cx).expect("a diff tab");
        cx.update(|_, cx| {
            let diff = diff.read(cx);
            (diff.mode(cx), diff.prefs().wrap)
        })
    };
    // Inline folds around changes; side by side shows every line.
    assert_eq!(view(&workspace, cx), ((DiffMode::Unified, Some(3)), false));
    dispatch(cx, Box::new(commands::ToggleDiffMode));
    dispatch(cx, Box::new(commands::ToggleDiffWrap));
    assert_eq!(view(&workspace, cx), ((DiffMode::Split, None), true));

    open_diff(&workspace, cx, dir.child("b.txt").path());
    assert_eq!(view(&workspace, cx), ((DiffMode::Split, None), true));
    assert_eq!(diff_text(&workspace, cx), "[No changes]");

    dispatch(cx, Box::new(commands::ToggleDiffMode));
    assert_eq!(view(&workspace, cx), ((DiffMode::Unified, Some(3)), true));
}
