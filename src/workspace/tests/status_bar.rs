//! The status bar under file and diff tabs.

use assert_fs::prelude::*;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{
    disk_batch, dispatch, open_diff, open_file, open_repo_workspace, open_workspace, read,
    set_caret,
};
use crate::commands;

/// The status bar's labels for the active tab.
fn status_labels(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    read(workspace, cx, |ws, cx| ws.active_status(cx))
        .map(|status| status.items().into_iter().map(|(label, _)| label).collect())
        .unwrap_or_default()
}

#[gpui_kit::test]
fn the_status_bar_describes_the_file_and_follows_the_caret(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    let main = dir.child("main.rs");
    main.write_str(
        "fn main() {\r\n    let x = 1;\r\n    if x > 0 {\r\n        go();\r\n    }\r\n}\r\n",
    )
    .expect("write file");
    open_file(&workspace, cx, main.path());
    assert_eq!(
        status_labels(&workspace, cx),
        [
            "main.rs",
            "Ln 1, Col 1",
            "Spaces: 4",
            "UTF-8",
            "CRLF",
            "Rust"
        ]
    );
    set_caret(&workspace, cx, 3);
    assert_eq!(status_labels(&workspace, cx)[1], "Ln 4, Col 1");

    // Another file says its own.
    let tabs = dir.child("tabs.go");
    tabs.write_str("func a() {\n\tb()\n}\n")
        .expect("write file");
    open_file(&workspace, cx, tabs.path());
    assert_eq!(
        status_labels(&workspace, cx),
        ["tabs.go", "Ln 1, Col 1", "Tabs", "UTF-8", "LF", "Go"]
    );
}

#[gpui_kit::test]
fn a_diff_tab_shows_its_language_and_history_nothing(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("notes.md", "a\n")]);
    dir.child("notes.md").write_str("b\n").expect("write file");
    disk_batch(&workspace, cx, vec![dir.child("notes.md").to_path_buf()]);
    open_diff(&workspace, cx, dir.child("notes.md").path());
    assert_eq!(status_labels(&workspace, cx), ["notes.md", "Markdown"]);
    dispatch(cx, Box::new(commands::ShowHistory));
    assert_eq!(status_labels(&workspace, cx), Vec::<String>::new());
}
