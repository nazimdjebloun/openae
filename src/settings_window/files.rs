//! The Files page: the sidebar and explorer behavior — resizable sidebar
//! and its width, build folders, sort order, and how files open.

use gpui_kit::prelude::*;
use gpui_kit::{Div, Window};
use settings::{ExplorerSort, OpenClick};

use super::SettingsWindow;
use super::controls::{Choices, Setting, group};

const SORTS: Choices<ExplorerSort> = &[
    ("Name", ExplorerSort::Name),
    ("Recently modified", ExplorerSort::RecentlyModified),
    ("Extension", ExplorerSort::Extension),
];

const CLICKS: Choices<OpenClick> = &[
    ("Single click", OpenClick::Single),
    ("Double click", OpenClick::Double),
];

impl SettingsWindow {
    pub(super) fn files_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let width = format!("{} px", self.settings.read(cx).settings().sidebar_width);
        let width = self.labeled_slider(&self.sidebar_width, width, cx);
        vec![
            group(
                "Sidebar",
                vec![
                    self.switch_row(Setting { id: "sidebar-resizable", title: "Resizable sidebar", about: "Show a drag handle on the sidebar's inner edge, like a pane divider. Each project keeps the width you drag it to.", get: |settings| settings.sidebar_resizable, set: |settings, on| settings.sidebar_resizable = on }, cx),
self.setting_row(&Setting { id: "sidebar-width", title: "Sidebar width", about: "How wide the sidebar is in projects where you haven't dragged it, in pixels.", get: |settings| settings.sidebar_width, set: |settings, width| settings.sidebar_width = width }, width, cx),
                ],
            ),
            group(
                "Explorer",
                vec![
                    self.switch_row(Setting { id: "show-ignored", title: "Show ignored files", about: "List what .gitignore leaves out, such as .env and dist, in a quieter color. Build folders have their own switch.", get: |settings| settings.show_ignored, set: |settings, on| settings.show_ignored = on }, cx),
                    self.switch_row(Setting { id: "show-build-folders", title: "Show build folders", about: "List target and node_modules in the explorer. .git stays hidden either way.", get: |settings| settings.show_build_folders, set: |settings, on| settings.show_build_folders = on }, cx),
                    self.choice_row(Setting { id: "explorer-sort", title: "Sort folders by", about: "Folders always come first; this orders what follows.", get: |settings| settings.explorer_sort, set: |settings, choice| settings.explorer_sort = choice }, SORTS, cx),
                    self.choice_row(Setting { id: "open-click", title: "Open files on", about: "Single click opens at once. Double click selects first, then opens.", get: |settings| settings.open_click, set: |settings, choice| settings.open_click = choice }, CLICKS, cx),
                ],
            ),
        ]
    }
}
