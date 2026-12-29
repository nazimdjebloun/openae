//! Shortcuts from every focus, the command palette and the rail: each runs
//! its command once.

use std::path::Path;

use gpui_kit::component::command::CommandState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Entity, FocusHandle, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    point, px,
};

use super::super::{Panel, Workspace};
use super::{
    FocusTarget, active, layout, open_files, open_workspace, press, read, tab_count, tree,
    workspace_root,
};
use crate::commands::COMMANDS;
use crate::editor::file_panel::FilePanel;

/// Presses every shortcut in the table with focus at `focus`, checking each
/// one's effect. Tab shortcuts are checked when `tabs` files are open.
fn check_shortcuts(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, focus: FocusTarget) {
    let sidebar = read(workspace, cx, |ws, _| ws.sidebar_open);
    press(workspace, cx, focus, "ctrl-b");
    assert_eq!(read(workspace, cx, |ws, _| ws.sidebar_open), !sidebar);
    press(workspace, cx, focus, "ctrl-b");
    assert_eq!(read(workspace, cx, |ws, _| ws.sidebar_open), sidebar);

    press(workspace, cx, focus, "ctrl-b");
    press(workspace, cx, focus, "ctrl-shift-e");
    assert!(read(workspace, cx, |ws, _| ws.sidebar_open
        && ws.panel == Panel::Files));

    press(workspace, cx, focus, "ctrl-shift-p");
    assert!(read(workspace, cx, |ws, _| ws.palette.is_some()));
    // Focus is in the palette now; the same keys close it again.
    let palette_key = super::shortcut("ctrl-shift-p");
    cx.update(|window, cx| window.press(&palette_key, cx));
    assert!(read(workspace, cx, |ws, _| ws.palette.is_none()));

    let tabs = tab_count(workspace, cx);
    if tabs == 0 {
        for key in ["ctrl-w", "ctrl-tab", "ctrl-shift-tab", "ctrl-\\", "ctrl-1"] {
            press(workspace, cx, focus, key);
        }
        assert_eq!(active(workspace, cx), None);
        return;
    }
    assert_eq!(tabs, 3);
    // The last file opened is the one showing.
    assert_eq!(active(workspace, cx), Some((0, 2)));
    for (key, ix) in [
        ("ctrl-tab", 0),
        ("ctrl-pagedown", 1),
        ("ctrl-shift-tab", 0),
        ("ctrl-pageup", 2),
    ] {
        press(workspace, cx, focus, key);
        assert_eq!(active(workspace, cx), Some((0, ix)), "{key}");
    }

    // Split right copies c.txt into a second pane, which becomes active.
    press(workspace, cx, focus, "ctrl-\\");
    assert_eq!(layout(workspace, cx).len(), 2);
    assert_eq!(active(workspace, cx), Some((1, 0)));
    press(workspace, cx, focus, "ctrl-1");
    assert_eq!(active(workspace, cx), Some((0, 2)));
    press(workspace, cx, focus, "ctrl-2");
    assert_eq!(active(workspace, cx), Some((1, 0)));
    // Pane 3 doesn't exist, so nothing changes.
    press(workspace, cx, focus, "ctrl-3");
    assert_eq!(active(workspace, cx), Some((1, 0)));

    // Closing the second pane's only tab removes the pane.
    press(workspace, cx, focus, "ctrl-w");
    assert_eq!(layout(workspace, cx).len(), 1);
    assert_eq!(tab_count(workspace, cx), 3);
    press(workspace, cx, focus, "ctrl-1");
    press(workspace, cx, focus, "ctrl-w");
    assert_eq!(tab_count(workspace, cx), 2);
    press(workspace, cx, focus, "ctrl-f4");
    assert_eq!(tab_count(workspace, cx), 1);
}

/// The code view of the active pane's displayed file.
fn active_file(workspace: &Workspace, cx: &gpui_kit::App) -> FocusHandle {
    let shown = workspace
        .active_pane(cx)
        .and_then(|pane| pane.displayed())
        .and_then(|panel| workspace.panel(panel, cx))
        .expect("a tab is showing");
    let file = shown
        .as_any()
        .downcast_ref::<Entity<FilePanel>>()
        .expect("a file tab");
    file.read(cx).view().read(cx).focus_handle(cx)
}

#[gpui_kit::test]
fn shortcuts_work_in_the_empty_well(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    check_shortcuts(&workspace, cx, workspace_root);
}

#[gpui_kit::test]
fn shortcuts_work_from_the_tree(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_files(&workspace, cx, dir.path());
    check_shortcuts(&workspace, cx, tree);
}

#[gpui_kit::test]
fn shortcuts_work_from_a_file_tab(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_files(&workspace, cx, dir.path());
    check_shortcuts(&workspace, cx, active_file);
}

#[gpui_kit::test]
fn palette_lists_filters_and_runs_commands(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_files(&workspace, cx, dir.path());
    // The bindings live in the workspace root's key context, so hints are
    // looked up there: once the palette opens, focus is in its input,
    // outside that context, and a current-focus lookup finds nothing.
    let root_focus = read(&workspace, cx, workspace_root);
    press(&workspace, cx, workspace_root, "ctrl-shift-p");

    let palette: Entity<CommandState> = read(&workspace, cx, |ws, _| {
        ws.palette.as_ref().expect("palette open").0.clone()
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(palette.read(cx).matched_count(), COMMANDS.len());
        // Each row's key hint is the binding GPUI finds for its action here.
        // The hint is the main (first) key.
        let os = cx.platform_info().os;
        for spec in COMMANDS {
            let hint = window
                .highest_precedence_binding_for_action_in(&*(spec.action)(), &root_focus)
                .map(|binding| binding.keystrokes()[0].unparse(os));
            assert_eq!(hint, spec.keys().next(), "{}", spec.label);
        }
        window.input("close", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(palette.read(cx).query(cx).as_ref(), "close");
        assert_eq!(palette.read(cx).matched_count(), 3);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    // "Close all tabs" (the first match) asks before closing; Enter confirms.
    cx.update(|window, cx| window.press("enter", cx));
    cx.run_until_parked();
    assert_eq!(tab_count(&workspace, cx), 0);
    assert!(read(&workspace, cx, |ws, _| ws.palette.is_none()));
}

#[gpui_kit::test]
fn escape_closes_the_palette(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    press(&workspace, cx, workspace_root, "ctrl-shift-p");
    cx.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(read(&workspace, cx, |ws, _| ws.palette.is_none()));
}

#[gpui_kit::test]
fn escape_closes_the_palette_with_a_query(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    press(&workspace, cx, workspace_root, "ctrl-shift-p");
    cx.update(|window, cx| window.input("close", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(read(&workspace, cx, |ws, _| ws.palette.is_none()));
}

#[gpui_kit::test]
fn rail_buttons_switch_panels_and_title_button_toggles_sidebar(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    // The open panel's own button keeps the sidebar open.
    cx.update(|window, cx| window.click("rail-files", cx));
    assert!(read(&workspace, cx, |ws, _| ws.sidebar_open
        && ws.panel == Panel::Files));
    cx.update(|window, cx| window.click("rail-git", cx));
    assert!(read(&workspace, cx, |ws, _| ws.sidebar_open
        && ws.panel == Panel::SourceControl));
    // The title bar button is what collapses and reopens it.
    cx.update(|window, cx| window.click("toggle-sidebar", cx));
    assert!(!read(&workspace, cx, |ws, _| ws.sidebar_open));
    cx.update(|window, cx| window.click("toggle-sidebar", cx));
    assert!(read(&workspace, cx, |ws, _| ws.sidebar_open));
}

#[gpui_kit::test]
fn a_title_button_keeps_its_click_with_a_slight_drift(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let at = cx.update(|window, _| window.find("toggle-sidebar").bounds().center());
    let drift = point(at.x + px(1.), at.y);
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::none());
    assert!(!read(&workspace, cx, |ws, _| ws.sidebar_open));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::none());
    assert!(read(&workspace, cx, |ws, _| ws.sidebar_open));
}

#[gpui_kit::test]
fn the_settings_rail_button_opens_the_settings_overlay(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    let windows = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.windows().len());
    assert_eq!(windows(cx), 1);
    cx.update(|window, cx| window.click("rail-settings", cx));
    cx.run_until_parked();
    assert_eq!(
        windows(cx),
        1,
        "settings is an overlay in the workspace window"
    );
    assert!(read(&workspace, cx, |ws, _| ws.settings_panel.is_some()));
    cx.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(read(&workspace, cx, |ws, _| ws.settings_panel.is_none()));
}

/// Keys are declared only in `commands.rs`.
#[test]
fn keys_are_declared_in_one_place() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src];
    let mut declaring = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && !path.ends_with("tests.rs")
                && !path.components().any(|part| part.as_os_str() == "tests")
                && std::fs::read_to_string(&path)
                    .expect("read source")
                    .contains("KeyBinding")
            {
                declaring.push(path);
            }
        }
    }
    assert_eq!(declaring.len(), 1, "{declaring:?}");
    assert!(declaring[0].ends_with("commands.rs"));
}

#[gpui_kit::test]
fn ctrl_p_opens_quick_open_and_escape_closes_it(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    press(&workspace, cx, workspace_root, "ctrl-p");
    assert!(read(&workspace, cx, |ws, _| ws.quick_open.is_some()));
    assert!(read(&workspace, cx, |ws, _| ws.palette.is_none()));
    cx.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(read(&workspace, cx, |ws, _| ws.quick_open.is_none()));
}

#[gpui_kit::test]
fn quick_open_finds_and_opens_a_file(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    press(&workspace, cx, workspace_root, "ctrl-p");
    cx.update(|window, cx| {
        window.input("a.txt", cx);
    });
    cx.run_until_parked();
    // Wait for the background file walk to land.
    for _ in 0..20 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
    }
    cx.update(|window, cx| window.press("enter", cx));
    cx.run_until_parked();
    assert_eq!(tab_count(&workspace, cx), 1);
    assert_eq!(layout(&workspace, cx)[0][0], "a.txt");
}

#[gpui_kit::test]
fn the_usage_rail_button_opens_the_overlay_in_this_window(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_workspace(cx);
    let windows = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.windows().len());
    assert_eq!(windows(cx), 1);
    cx.update(|window, cx| window.click("rail-usage", cx));
    cx.run_until_parked();
    assert_eq!(
        windows(cx),
        1,
        "usage is an overlay in the workspace window"
    );
    assert!(read(&workspace, cx, |ws, _| ws.usage_panel.is_some()));
    cx.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(read(&workspace, cx, |ws, _| ws.usage_panel.is_none()));
}
