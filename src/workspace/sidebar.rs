//! Sidebar panel management.

use std::path::Path;

use forge::CheckState;
use gpui_kit::component::{IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, Animation, AnimationExt, CursorStyle, Div, Entity, Focusable, MouseButton,
    MouseDownEvent, Pixels, Stateful, StyleRefinement, TestSupportExt, Window, div, px,
};
use settings::SidebarSide;

use crate::commands::{
    CloseAllTabs, CollapseFolders, OpenDesignSystem, OpenSettings, OpenUsage, RefreshSourceControl,
    ShowChats, ShowExplorer, ShowGitHub, ShowHistory, ShowSourceControl, ToggleSidebar,
};
use crate::github::panel::GitHubPanel;

use crate::ui::{self, RailState, color, motion, size, space};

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
            ui::glyph::arrive();
            self.schedule_save(cx);
        }
        if panel == Panel::Chats {
            self.chats.update(cx, |store, cx| {
                store.ensure_connected(cx);
                if store.filter() == settings::SessionFilter::AllProviderSessions {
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

    /// A click on a panel's rail button: shows the panel, or hides the
    /// sidebar when that panel is already on show.
    fn click_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_open && self.panel == panel {
            self.toggle_sidebar(cx);
        } else {
            self.show_panel(panel, window, cx);
        }
    }

    /// A panel's button on the rail. `label` says what the panel has to tell
    /// while it is closed; open, the button says that it hides it.
    fn panel_button(
        &self,
        id: &'static str,
        icon: &'static str,
        panel: Panel,
        label: String,
        action: impl Action,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = self.rail_tooltip_key;
        // Without a project there is nothing for a panel to show.
        if self.project_id.is_none() || self.missing.is_some() {
            let tip = ui::RailTip::new(format!("{} · no project open", panel.name()), key);
            return ui::rail_button(id, icon, tip, RailState::Off);
        }
        let open = self.sidebar_open && self.panel == panel;
        let (tip, state) = if open {
            let words = format!("Hide {}", panel.name());
            let tip = ui::RailTip::new(words, key).action(ToggleSidebar);
            (tip, RailState::Open)
        } else {
            let tip = ui::RailTip::new(label, key).action(action);
            (tip, RailState::Rest)
        };
        ui::rail_button(id, icon, tip, state)
            .on_click(cx.listener(move |this, _, window, cx| this.click_panel(panel, window, cx)))
    }

    /// The strip of icons at the window's edge, in three groups: the panels
    /// of the open project, the projects, and what belongs to the whole app.
    pub(super) fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let key = self.rail_tooltip_key;
        let changes: usize = self
            .repos
            .iter()
            .filter_map(|slot| Some(slot.store.read(cx).status()?.files.len()))
            .sum();
        let git_label = match changes {
            0 => Panel::SourceControl.name().to_owned(),
            1 => "Source control · 1 changed file".to_owned(),
            count => format!("Source control · {count} changed files"),
        };
        let chats_label = match self.chats_waiting {
            0 => Panel::Chats.name().to_owned(),
            1 => "Chats · 1 is waiting for you".to_owned(),
            count => format!("Chats · {count} are waiting for you"),
        };
        let has_project = self.project_id.is_some() && self.missing.is_none();
        let ci_failed = has_project
            && self
                .selected_repo()
                .github
                .read(cx)
                .branch_ci(cx)
                .is_some_and(|ci| ci.state == CheckState::Failure);
        let github_label = if ci_failed {
            "GitHub · CI failed on this branch".to_owned()
        } else {
            Panel::GitHub.name().to_owned()
        };
        v_flex()
            .w(size::rail())
            .h_full()
            .flex_shrink_0()
            .items_center()
            .gap(space::s1())
            .pb(space::s1())
            .child(
                self.panel_button(
                    "rail-files",
                    "icons/rail-files.svg",
                    Panel::Files,
                    Panel::Files.name().to_owned(),
                    ShowExplorer,
                    cx,
                )
                .test_support(),
            )
            .child(
                self.panel_button(
                    "rail-git",
                    "icons/rail-source-control.svg",
                    Panel::SourceControl,
                    git_label,
                    ShowSourceControl,
                    cx,
                )
                .when(has_project && changes > 0, |button| {
                    button.child(ui::rail_count(changes, color::rail_count()))
                })
                .test_support(),
            )
            .child(
                self.panel_button(
                    "rail-github",
                    "icons/github.svg",
                    Panel::GitHub,
                    github_label,
                    ShowGitHub,
                    cx,
                )
                .when(ci_failed, |button| {
                    button.child(ui::rail_dot(color::danger()))
                })
                .test_support(),
            )
            .child(
                self.panel_button(
                    "rail-chats",
                    "icons/rail-chat.svg",
                    Panel::Chats,
                    chats_label,
                    ShowChats,
                    cx,
                )
                .when(has_project && self.chats_waiting > 0, |button| {
                    button.child(ui::rail_count(self.chats_waiting, color::info()))
                })
                .test_support(),
            )
            .child(
                // Inset hairline between the panels and the projects.
                div()
                    .w(size::project_avatar())
                    .h(size::hairline())
                    .flex_shrink_0()
                    .my(space::s1())
                    .bg(color::separator()),
            )
            .child(self.project_rail(cx))
            .children(crate::provider_updates::menu::rail(&self.updates, key, cx))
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
                            ui::RailTip::new("Design system", key).action(OpenDesignSystem),
                            RailState::Rest,
                        )
                        .on_click(dispatch(OpenDesignSystem))
                        .test_support()
                    }),
            )
            .child(
                ui::rail_button(
                    "rail-usage",
                    "icons/rail-usage.svg",
                    ui::RailTip::new("Usage", key).action(OpenUsage),
                    RailState::Rest,
                )
                .on_click(dispatch(OpenUsage))
                .test_support(),
            )
            .child(
                ui::rail_button(
                    "rail-settings",
                    "icons/rail-settings.svg",
                    ui::RailTip::new("Settings", key).action(OpenSettings),
                    RailState::Rest,
                )
                .on_click(dispatch(OpenSettings))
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
                    .child(reused(&self.tree))
                    .into_any_element(),
            ),
            Panel::SourceControl => (
                ui::section_header("SOURCE CONTROL")
                    .when(self.source_control.read(cx).has_repo(cx), |header| {
                        header.child(
                            ui::icon_button(
                                "scm-history",
                                gpui_kit::assets::IconName::GitCommitHorizontal,
                                "History",
                            )
                            .on_click(dispatch(ShowHistory)),
                        )
                    })
                    .child(
                        ui::icon_menu_button(
                            "scm-refresh",
                            gpui_kit::assets::IconName::RefreshCw,
                            "Refresh",
                            cx,
                        )
                        .on_click(dispatch(RefreshSourceControl)),
                    )
                    .when(self.source_control.read(cx).has_repo(cx), |header| {
                        use gpui_kit::component::menu::DropdownMenu as _;
                        let panel = self.source_control.downgrade();
                        header.child(
                            ui::icon_menu_button("scm-more", IconName::Ellipsis, "More", cx)
                                .dropdown_menu(move |menu, _, cx| {
                                    crate::git::source_control::SourceControl::header_menu(
                                        panel.clone(),
                                        menu,
                                        cx,
                                    )
                                }),
                        )
                    }),
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(self.repo_selector(cx))
                    .child(reused(&self.source_control))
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
                    .child(reused(&self.selected_repo().github))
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
                    .child(reused(&self.chats_list))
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
        let card = ui::card()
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
                        .w(size::resize_handle())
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
                                this.sidebar_drag =
                                    Some(SidebarDrag::at(event.position.x, this.sidebar_width()));
                                cx.notify();
                            }),
                        ),
                )
            });
        let at = move |card: Div, shown: f32| {
            card.w(width * shown)
                // Drop the hairline border too once fully closed.
                .when(shown == 0., |card| card.border_0())
        };
        // Until it is toggled it stands as it was left: a window that opens
        // has nothing to animate.
        if self.sidebar_toggles == 0 {
            return at(card, ui::glyph::on(open)).into_any_element();
        }
        card.with_animation(
            ("sidebar", self.sidebar_toggles),
            Animation::new(motion::fast()),
            move |card, delta| at(card, if open { delta } else { 1. - delta }),
        )
        .into_any_element()
    }
}

/// A panel of the sidebar, filling what is left of it. It is drawn again only
/// when it says it changed (`cx.notify`), not with every change elsewhere in
/// the window, so a panel must watch all that it shows.
fn reused<V: Render>(panel: &Entity<V>) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .child(panel.clone().cached(StyleRefinement::default().size_full()))
}

/// A sidebar resize under way. The width it is at stays here until the
/// button comes up, so a drag is stored once, not hundreds of times.
#[derive(Clone, Copy)]
pub(super) struct SidebarDrag {
    /// Where the pointer was, and how wide the sidebar, when it started.
    from: (Pixels, Pixels),
    width: Pixels,
}

impl SidebarDrag {
    fn at(pointer: Pixels, width: Pixels) -> Self {
        Self {
            from: (pointer, width),
            width,
        }
    }
}

impl Workspace {
    /// How wide the sidebar is right now.
    fn sidebar_width(&self) -> Pixels {
        if let Some(drag) = self.sidebar_drag {
            return drag.width;
        }
        // Where it can't be dragged, one width goes for every project.
        let draggable = ui::runtime::with(|runtime| runtime.sidebar_resizable);
        self.sidebar_width
            .filter(|_| draggable)
            .map_or_else(size::sidebar, |width| px(f32::from(width)))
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

    /// The resize ended: the width it got to stays with the project.
    pub(super) fn end_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_drag.take() else {
            return;
        };
        self.sidebar_width = Some(f32::from(drag.width) as u16);
        self.schedule_save(cx);
        cx.notify();
    }
}
