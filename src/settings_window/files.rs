//! The Files page: the sidebar and explorer behavior — resizable sidebar
//! and its width, build folders, sort order, and how files open.

use gpui_kit::component::h_flex;
use gpui_kit::component::slider::Slider;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Window, div};
use settings::{ExplorerSort, OpenClick, Settings};

use super::SettingsWindow;
use super::controls::{group, row};
use crate::ui::{color, size, space, text};

const SORTS: &[&str] = &["Name", "Recently modified", "Extension"];

const CLICKS: &[&str] = &["Single click", "Double click"];

fn sort_ix(sort: ExplorerSort) -> usize {
    match sort {
        ExplorerSort::Name => 0,
        ExplorerSort::RecentlyModified => 1,
        ExplorerSort::Extension => 2,
    }
}

fn sort_from_ix(ix: usize) -> ExplorerSort {
    match ix {
        1 => ExplorerSort::RecentlyModified,
        2 => ExplorerSort::Extension,
        _ => ExplorerSort::Name,
    }
}

impl SettingsWindow {
    pub(super) fn files_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let defaults = Settings::default();
        let width_slider = h_flex()
            .gap(space::s3())
            .items_center()
            .child(
                div()
                    .w(size::settings_slider())
                    .child(Slider::new(&self.sidebar_width_slider).bg(self.accent_color(cx))),
            )
            .child(
                div()
                    .w(size::stepper_value())
                    .flex_shrink_0()
                    .text_right()
                    .whitespace_nowrap()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(format!("{} px", current.sidebar_width)),
            );
        vec![
            group(
                "Sidebar",
                vec![
                    row(
                        "Resizable sidebar",
                        "Show a drag handle on the sidebar's inner edge, like a pane divider. Dragging it sets the width below.",
                        self.with_reset(
                            "reset-sidebar-resizable",
                            current.sidebar_resizable != defaults.sidebar_resizable,
                            self.switch(
                                "sidebar-resizable",
                                current.sidebar_resizable,
                                |settings: &mut Settings, on| settings.sidebar_resizable = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.sidebar_resizable = Settings::default().sidebar_resizable;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Sidebar width",
                        "How wide the sidebar is, in pixels.",
                        self.with_reset_listener(
                            "reset-sidebar-width",
                            current.sidebar_width != defaults.sidebar_width,
                            width_slider,
                            cx.listener(|this, _, window, cx| {
                                this.settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.sidebar_width = Settings::default().sidebar_width;
                                    });
                                });
                                let width = f32::from(Settings::default().sidebar_width);
                                this.sidebar_width_value = width;
                                this.sidebar_width_slider.update(cx, |slider, cx| {
                                    slider.set_value(width, window, cx);
                                });
                                cx.notify();
                            }),
                        ),
                    ),
                ],
            ),
            group(
                "Explorer",
                vec![
                    row(
                        "Show build folders",
                        "List target and node_modules in the explorer. .git stays hidden either way.",
                        self.with_reset(
                            "reset-show-build-folders",
                            current.show_build_folders != defaults.show_build_folders,
                            self.switch(
                                "show-build-folders",
                                current.show_build_folders,
                                |settings: &mut Settings, on| {
                                    settings.show_build_folders = on;
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.show_build_folders =
                                    Settings::default().show_build_folders;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Sort folders by",
                        "Folders always come first; this orders what follows.",
                        self.with_reset(
                            "reset-explorer-sort",
                            current.explorer_sort != defaults.explorer_sort,
                            self.segmented(
                                "explorer-sort",
                                SORTS,
                                sort_ix(current.explorer_sort),
                                |settings: &mut Settings, ix| {
                                    settings.explorer_sort = sort_from_ix(ix);
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.explorer_sort = Settings::default().explorer_sort;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Open files on",
                        "Single click opens at once. Double click selects first, then opens.",
                        self.with_reset(
                            "reset-open-click",
                            current.open_click != defaults.open_click,
                            self.segmented(
                                "open-click",
                                CLICKS,
                                usize::from(current.open_click == OpenClick::Double),
                                |settings: &mut Settings, ix| {
                                    settings.open_click = if ix == 1 {
                                        OpenClick::Double
                                    } else {
                                        OpenClick::Single
                                    };
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.open_click = Settings::default().open_click;
                            },
                            cx,
                        ),
                    ),
                ],
            ),
        ]
    }
}
