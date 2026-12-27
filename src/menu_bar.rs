//! The menu bar a Mac shows for openAE. Other systems have none: there the
//! title bar and the command palette do.

use gpui_kit::component::input;
use gpui_kit::{App, Menu, MenuItem, OsAction, SystemMenuType, Window};

use crate::commands::{
    CloseTab, CommandPalette, GoToFile, Hide, HideOthers, Minimize, NewBrowserTab, NewChat,
    NewTerminal, NextTab, OpenFolder, OpenSettings, OpenUsage, PreviousTab, Quit, ReopenClosedTab,
    ShowChats, ShowExplorer, ShowGitHub, ShowSourceControl, ShowWorktrees, SplitDown, SplitRight,
    ToggleSidebar, Zoom,
};

/// Puts the menus in the menu bar, and answers those that are about openAE as
/// a whole. Call it once the keys are bound: the menus show them.
pub(crate) fn install(cx: &mut App) {
    if cfg!(not(target_os = "macos")) {
        return;
    }
    // Each waits until the window that passed it on is free again.
    cx.on_action(|_: &Quit, cx| cx.defer(crate::app::quit));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &Minimize, cx| in_front(cx, Window::minimize_window));
    cx.on_action(|_: &Zoom, cx| in_front(cx, Window::zoom_window));
    cx.set_menus(menus());
}

fn in_front(cx: &mut App, what: fn(&Window)) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, _| what(window)).ok();
        }
    });
}

fn menus() -> [Menu; 5] {
    [
        // The system puts the program's name over the first.
        Menu::new("openAE").items([
            MenuItem::action("Settings\u{2026}", OpenSettings),
            MenuItem::action("Usage", OpenUsage),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide openAE", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::separator(),
            MenuItem::action("Quit openAE", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Chat", NewChat),
            MenuItem::action("New Terminal", NewTerminal),
            MenuItem::action("New Browser Tab", NewBrowserTab),
            MenuItem::separator(),
            MenuItem::action("Open Folder\u{2026}", OpenFolder),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
        ]),
        // The system's own dialogs take these keys from here.
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Command Palette\u{2026}", CommandPalette),
            MenuItem::action("Go to File\u{2026}", GoToFile),
            MenuItem::separator(),
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Explorer", ShowExplorer),
            MenuItem::action("Source Control", ShowSourceControl),
            MenuItem::action("GitHub", ShowGitHub),
            MenuItem::action("Chats", ShowChats),
            MenuItem::action("Worktrees", ShowWorktrees),
            MenuItem::separator(),
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PreviousTab),
        ]),
    ]
}
