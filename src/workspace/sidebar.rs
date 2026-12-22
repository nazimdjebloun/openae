//! Sidebar panel management.

use std::path::Path;

use gpui_kit::component::{IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, CursorStyle, Focusable, MouseButton, MouseDownEvent, Pixels,
    TestSupportExt, Window, div, px,
};
use settings::SidebarSide;

use crate::commands::{
    CloseAllTabs, CollapseFolders, NewBrowserTab, NewTerminal, OpenDesignSystem, OpenSettings,
    OpenUsage, RefreshSourceControl, ShowChats, ShowExplorer, ShowGitHub, ShowHistory,
    ShowSourceControl, ToggleSidebar,
};
use crate::github::panel::GitHubPanel;

use crate::ui::{self, color, motion, size, space};

use super::dispatch;
use super::{Panel, Workspace};

impl Workspace {
    // Sidebar ----------------------------------------------------------------

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.sidebar_toggles += 1;
        self.update_github_visibility(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn show_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        // The list on show stops rendering when another replaces it; don't
        // leave focus on it, or commands would stop reaching the workspace.
        let leaving = match self.panel {
            Panel::Files => Some(self.tree.focus_handle(cx)),
            Panel::SourceControl => Some(self.source_control.focus_handle(cx)),
            Panel::GitHub => Some(self.selected_repo().github.focus_handle(cx)),
            Panel::Chats => Some(self.chats_list.focus_handle(cx)),
        };
        if panel != self.panel && leaving.is_some_and(|focus| focus.contains_focused(window, cx)) {
            window.focus(&self.focus, cx);
        }
        if self.panel != panel {
            self.panel = panel;
            self.schedule_save(cx);
        }
        if panel == Panel::Chats {
            self.chats.update(cx, |store, cx| {
                store.ensure_connected(cx);
                if store.filter() == sessions::SessionFilter::AllProviderSessions {
                    store.refresh_discovery(cx);
                }
            });
        }
        if !self.sidebar_open {
            self.toggle_sidebar(cx);
        }
        self.update_github_visibility(cx);
        cx.notify();
    }

    /// Shows `path` in the explorer: the file tree on show, its folders
    /// open, its row selected.
    pub(super) fn reveal(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.show_panel(Panel::Files, window, cx);
        self.tree
            .update(cx, |tree, cx| tree.reveal(path.to_path_buf(), cx));
    }

    pub(super) fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let showing = |panel| self.sidebar_open && self.panel == panel;
        // With the sidebar open, right-side rail tooltips cover its content.
        // Rail icons are icon-only; their tooltips must show whether or not
        // the sidebar is open (the sidebar does not explain every rail item).
        let show_tooltip = true;
        let (toggle_icon, toggle_label) = if self.sidebar_open {
            ("icons/rail-sidebar-hide.svg", "Hide sidebar")
        } else {
            ("icons/rail-sidebar-show.svg", "Show sidebar")
        };
        let changes: usize = self
            .repos
            .iter()
            .filter_map(|slot| Some(slot.store.read(cx).status()?.files.len()))
            .sum();
        let git_label = match changes {
            0 => "Source control".to_owned(),
            1 => "Source control · 1 changed file".to_owned(),
            count => format!("Source control · {count} changed files"),
        };
        let chats_label = match self.chats_waiting {
            0 => "Chats".to_owned(),
            1 => "Chats · 1 is waiting for you".to_owned(),
            count => format!("Chats · {count} are waiting for you"),
        };
        v_flex()
            .w(size::rail())
            .h_full()
            .flex_shrink_0()
            .items_center()
            .gap(space::s1())
            .pb(space::s1())
            .child(
                ui::rail_button(
                    "rail-files",
                    "icons/rail-files.svg",
                    "Explorer",
                    showing(Panel::Files),
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(ShowExplorer))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-git",
                    "icons/rail-source-control.svg",
                    git_label,
                    showing(Panel::SourceControl),
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .when(changes > 0, |button| {
                    button.child(ui::rail_dot(color::git_modified()))
                })
                .on_click(dispatch(ShowSourceControl))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-github",
                    "icons/github.svg",
                    "GitHub",
                    showing(Panel::GitHub),
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(ShowGitHub))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-chats",
                    "icons/rail-chat.svg",
                    chats_label,
                    showing(Panel::Chats),
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .when(self.chats_waiting > 0, |button| {
                    button.child(ui::rail_dot(color::info()))
                })
                .on_click(dispatch(ShowChats))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-terminal",
                    "icons/rail-terminal.svg",
                    "New terminal",
                    false,
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(NewTerminal))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-browser",
                    "icons/rail-browser.svg",
                    "New browser tab",
                    false,
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(NewBrowserTab))
                .test_support(),
            )
            // The design system is a main-pane tab, not a sidebar panel: the
            // button just opens (or turns to) that tab. Off unless asked for
            // on the About settings page.
            .children(
                self.settings
                    .read(cx)
                    .settings()
                    .show_design_system
                    .then(|| {
                        ui::rail_button(
                            "rail-gallery",
                            "icons/rail-gallery.svg",
                            "Design system",
                            false,
                            self.rail_tooltip_key,
                            show_tooltip,
                        )
                        .on_click(dispatch(OpenDesignSystem))
                        .test_support()
                    }),
            )
            .child(
                // Inset hairline between the navigation icons and projects.
                div()
                    .w(size::project_avatar())
                    .h(px(1.))
                    .flex_shrink_0()
                    .my(space::s1())
                    .bg(color::separator()),
            )
            .child(self.project_rail(cx))
            .children(crate::provider_updates::menu::rail(
                &self.updates,
                self.rail_tooltip_key,
                cx,
            ))
            .child(
                ui::rail_button(
                    "rail-usage",
                    "icons/rail-usage.svg",
                    "Usage",
                    false,
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(OpenUsage))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-settings",
                    "icons/rail-settings.svg",
                    "Settings",
                    false,
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(OpenSettings))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-sidebar",
                    toggle_icon,
                    toggle_label,
                    false,
                    self.rail_tooltip_key,
                    show_tooltip,
                )
                .on_click(dispatch(ToggleSidebar))
                .test_support(),
            )
    }

    pub(super) fn sidebar(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (header, body) = match self.panel {
            Panel::Files => (
                ui::section_header("EXPLORER").child(
                    h_flex()
                        .items_center()
                        .gap(space::s1())
                        .child(
                            ui::icon_button(
                                "collapse-all",
                                IconName::ChevronUp,
                                "Collapse folders",
                            )
                            .on_click(dispatch(CollapseFolders)),
                        )
                        .child(
                            ui::icon_button("close-all-tabs", IconName::Close, "Close all tabs")
                                .on_click(dispatch(CloseAllTabs)),
                        ),
                ),
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(self.watcher.read(cx).error().map(ui::note_line))
                    .children(self.repo.read(cx).error().map(ui::note_line))
                    .child(div().flex_1().min_h_0().child(self.tree.clone()))
                    .into_any_element(),
            ),
            Panel::SourceControl => (
                ui::section_header("SOURCE CONTROL")
                    .child(
                        ui::icon_button(
                            "scm-history",
                            gpui_kit::assets::IconName::GitCommitHorizontal,
                            "History",
                        )
                        .on_click(dispatch(ShowHistory)),
                    )
                    .child(
                        ui::icon_menu_button(
                            "scm-refresh",
                            gpui_kit::assets::IconName::RefreshCw,
                            "Refresh",
                            cx,
                        )
                        .on_click(dispatch(RefreshSourceControl)),
                    )
                    .child({
                        use gpui_kit::component::menu::DropdownMenu as _;
                        let panel = self.source_control.downgrade();
                        ui::icon_menu_button("scm-more", IconName::Ellipsis, "More", cx)
                            .dropdown_menu(move |menu, _, cx| {
                                crate::git::source_control::SourceControl::header_menu(
                                    panel.clone(),
                                    menu,
                                    cx,
                                )
                            })
                    }),
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(self.repo_selector(cx))
                    .child(self.source_control.clone())
                    .into_any_element(),
            ),
            Panel::GitHub => (
                {
                    let github = &self.selected_repo().github;
                    ui::section_header("GITHUB")
                        .pr(space::s3())
                        .children(GitHubPanel::header_actions(github, cx))
                },
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(self.repo_selector(cx))
                    .child(self.selected_repo().github.clone())
                    .into_any_element(),
            ),
            Panel::Chats => (
                // The session list draws its own header: workspace identity,
                // search, new conversation and the provider filter.
                div(),
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .overflow_hidden()
                    .child(self.chats_list.clone())
                    .into_any_element(),
            ),
        };

        let open = self.sidebar_open;
        let width = self.sidebar_width();
        let (resizable, on_right) = ui::runtime::with(|runtime| {
            (
                runtime.sidebar_resizable,
                runtime.sidebar_side == SidebarSide::Right,
            )
        });
        ui::card()
            .h_full()
            .min_w_0()
            .flex_shrink_0()
            .overflow_hidden()
            .child(
                // Fill the card's interior: the card's animated `.w()` is the
                // single source of truth, so no fixed width here can overflow
                // the 1 px border and eat the right inset.
                v_flex()
                    .size_full()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .child(header)
                    .child(body),
            )
            // The resize handle, only when the user turned resizable
            // sidebars on: a 10px strip on the card's inner edge, like a
            // dock pane divider. Moves and the release are handled at the
            // workspace root.
            .when(resizable, |card| {
                card.child(
                    div()
                        .id("sidebar-resize-handle")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(10.))
                        .map(|handle| {
                            if on_right {
                                handle.left_0()
                            } else {
                                handle.right_0()
                            }
                        })
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.sidebar_drag = Some(SidebarDrag::at(event.position.x));
                                cx.notify();
                            }),
                        ),
                )
            })
            .with_animation(
                ("sidebar", self.sidebar_toggles),
                Animation::new(motion::fast()),
                move |panel, delta| {
                    let shown = if open { delta } else { 1. - delta };
                    // Drop the hairline border too once fully closed.
                    panel
                        .w(width * shown)
                        .when(shown == 0., |panel| panel.border_0())
                },
            )
    }
}

/// A sidebar resize under way. The width it is at stays here until the
/// button comes up, so a drag is one change to the settings, not hundreds.
#[derive(Clone, Copy)]
pub(super) struct SidebarDrag {
    /// Where the pointer was, and how wide the sidebar, when it started.
    from: (Pixels, Pixels),
    width: Pixels,
}

impl SidebarDrag {
    fn at(pointer: Pixels) -> Self {
        let width = size::sidebar();
        Self {
            from: (pointer, width),
            width,
        }
    }
}

impl Workspace {
    /// How wide the sidebar is right now.
    fn sidebar_width(&self) -> Pixels {
        self.sidebar_drag
            .map_or_else(size::sidebar, |drag| drag.width)
    }

    /// The pointer moved to `x` while resizing.
    pub(super) fn drag_sidebar(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.sidebar_drag else {
            return;
        };
        let on_right = ui::runtime::with(|runtime| runtime.sidebar_side == SidebarSide::Right);
        let delta = x - drag.from.0;
        let width = if on_right {
            drag.from.1 - delta
        } else {
            drag.from.1 + delta
        };
        let (narrowest, widest) = (
            px(f32::from(*settings::SIDEBAR_WIDTH_RANGE.start())),
            px(f32::from(*settings::SIDEBAR_WIDTH_RANGE.end())),
        );
        let width = width.round().clamp(narrowest, widest);
        if drag.width != width {
            drag.width = width;
            cx.notify();
        }
    }

    /// The resize ended: the width it got to becomes the setting.
    pub(super) fn end_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_drag.take() else {
            return;
        };
        let width = f32::from(drag.width) as u16;
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| settings.sidebar_width = width);
        });
        cx.notify();
    }
}
