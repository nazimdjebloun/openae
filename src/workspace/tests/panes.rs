//! Panes: opening files where the focus is, splitting and moving tabs.

use assert_fs::prelude::*;
use gpui_kit::component::dock::{DockPlacement, PaneRef};
use gpui_kit::{Axis, TestAppContext};

use super::{
    active, document_tabs, layout, open_file, open_files, open_workspace, read, run, shown_texts,
};
use crate::commands;

#[gpui_kit::test]
fn one_file_in_two_panes_shares_its_document(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let a = dir.child("a.txt");
    open_file(&workspace, cx, a.path());
    run(&workspace, cx, "ctrl-\\");
    assert_eq!(layout(&workspace, cx), [["a.txt"], ["a.txt"]]);
    assert_eq!(document_tabs(&workspace, cx, a.path()), 2);
    assert_eq!(shown_texts(&workspace, cx), ["a.txt", "a.txt"]);

    // A change on disk reloads both tabs.
    a.write_str("changed").expect("write file");
    let paths = vec![a.path().to_path_buf()];
    cx.update(|_, cx| {
        let documents = workspace.read(cx).documents.clone();
        documents.update(cx, |documents, cx| documents.reload_paths(&paths, cx));
    });
    cx.run_until_parked();
    assert_eq!(shown_texts(&workspace, cx), ["changed", "changed"]);

    // Closing one tab keeps the document; closing both releases it, and the
    // well shows the empty state.
    run(&workspace, cx, "ctrl-w");
    assert_eq!(document_tabs(&workspace, cx, a.path()), 1);
    run(&workspace, cx, "ctrl-w");
    assert_eq!(document_tabs(&workspace, cx, a.path()), 0);
    assert!(read(&workspace, cx, |ws, cx| ws
        .dock
        .read(cx)
        .is_empty(DockPlacement::Center, cx)));
}

#[gpui_kit::test]
fn files_open_in_the_active_pane(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let (a, b) = (dir.child("a.txt"), dir.child("b.txt"));
    open_file(&workspace, cx, a.path());
    run(&workspace, cx, "ctrl-\\");

    // The second pane is active: b opens there, and a is already there.
    open_file(&workspace, cx, b.path());
    assert_eq!(
        layout(&workspace, cx),
        [vec!["a.txt"], vec!["a.txt", "b.txt"]]
    );
    open_file(&workspace, cx, a.path());
    assert_eq!(
        layout(&workspace, cx),
        [vec!["a.txt"], vec!["a.txt", "b.txt"]]
    );
    assert_eq!(active(&workspace, cx), Some((1, 0)));

    // In the first pane, b gets a tab of its own, sharing the document.
    run(&workspace, cx, "ctrl-1");
    open_file(&workspace, cx, b.path());
    assert_eq!(
        layout(&workspace, cx),
        [vec!["a.txt", "b.txt"], vec!["a.txt", "b.txt"]]
    );
    assert_eq!(document_tabs(&workspace, cx, b.path()), 2);
}

#[gpui_kit::test]
fn split_down_stacks_panes(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_file(&workspace, cx, dir.child("a.txt").path());
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(commands::SplitDown), cx);
    });
    cx.run_until_parked();
    // Two panes, in a split along the vertical axis.
    assert_eq!(layout(&workspace, cx), [["a.txt"], ["a.txt"]]);
    let axes = read(&workspace, cx, |ws, cx| {
        let mut axes = Vec::new();
        if let Some(tree) = ws.dock.read(cx).layout(DockPlacement::Center) {
            tree.root().walk(&mut |node| {
                if let PaneRef::Split { axis, children, .. } = node.kind()
                    && children.len() == 2
                {
                    axes.push(axis);
                }
            });
        }
        axes
    });
    assert_eq!(axes, [Axis::Vertical]);
}

#[gpui_kit::test]
fn a_tab_moves_to_the_next_pane(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_files(&workspace, cx, dir.path());
    let next = || Box::new(commands::MoveTabToNextPane);

    // With one pane, the tab moves into a new pane on the right.
    cx.update(|window, cx| window.dispatch_action(next(), cx));
    cx.run_until_parked();
    assert_eq!(
        layout(&workspace, cx),
        [vec!["a.txt", "b.txt"], vec!["c.txt"]]
    );
    assert_eq!(active(&workspace, cx), Some((1, 0)));

    // Moving the last tab out of a pane removes it.
    cx.update(|window, cx| window.dispatch_action(next(), cx));
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [vec!["a.txt", "b.txt", "c.txt"]]);
    assert_eq!(active(&workspace, cx), Some((0, 2)));
}
