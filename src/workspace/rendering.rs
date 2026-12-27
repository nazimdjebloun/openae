//! Rendering methods for the workspace.

use crate::ui::Button;
use gpui_kit::component::IconName;
use gpui_kit::component::dock::DockPlacement;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClickEvent, Div, FontWeight, Rgba, SharedString, div, hsla};

use crate::chat::store::FolderChats;
use crate::commands::{self, ShowWorktrees};
use crate::project_store::{Checkout, Folder};
use crate::ui::{self, color, size, space, text};
use crate::worktrees::rows::count;

use super::{Panel, Workspace, new_tab};

/// What goes on in a folder of the project, for the menu that lists them.
fn folder_words(folder: &Checkout, chats: &FolderChats) -> (SharedString, Rgba) {
    let quiet = color::text_tertiary();
    if folder.leaving {
        return ("Goes once no program uses its folder".into(), quiet);
    }
    if let [kind, more @ ..] = &chats.waiting[..] {
        let words = match more.len() {
            0 => format!("{} is waiting for you", kind.label()),
            more => format!("{} agents are waiting for you", more + 1),
        };
        return (words.into(), color::warning());
    }
    if let [kind, more @ ..] = &chats.working[..] {
        let words = match more.len() {
            0 => format!("{} is working", kind.label()),
            more => format!("{} agents are working", more + 1),
        };
        return (words.into(), color::accent());
    }
    let words = match chats.count {
        0 => "No chats".to_owned(),
        many => count(many, "chat"),
    };
    (words.into(), quiet)
}

impl Workspace {
    // Rendering --------------------------------------------------------------

    pub(super) fn title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let project = self.project(cx);
        let has_folder = project.is_some() && self.missing.is_none();
        let branch = if has_folder {
            self.selected_repo()
                .store
                .read(cx)
                .branch()
                .map(str::to_string)
        } else {
            None
        };
        // The newest CI run on this branch, as a dot beside the branch
        // name: the branch's health without opening the GitHub panel.
        let ci_dot = if has_folder {
            self.selected_repo().github.read(cx).branch_ci(cx)
        } else {
            None
        }
        .map(|ci| {
            let tint = ui::check_tint(ci.state);
            let words = format!("CI on this branch: {}", ci.words);
            let this = cx.entity().downgrade();
            let store = self.selected_repo().github.read(cx).forge_store();
            let id = ci.id;
            div()
                .id(("title-ci", id as usize))
                .size(size::git_dot())
                .rounded_full()
                .bg(tint)
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.open_run(&store, id, window, cx))
                        .ok();
                })
                .into_any_element()
        });
        let project_name = project.map(|project| project.name);
        let sidebar_on_right =
            ui::runtime::with(|runtime| runtime.sidebar_side == settings::SidebarSide::Right);
        let sidebar_button = has_folder.then(|| {
            let icon = if sidebar_on_right {
                IconName::PanelRight
            } else {
                IconName::PanelLeft
            };
            let label = if self.sidebar_open {
                "Hide sidebar"
            } else {
                "Show sidebar"
            };
            let this = cx.entity().downgrade();
            ui::icon_button("toggle-sidebar", icon, label)
                .action(Box::new(crate::commands::ToggleSidebar))
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.toggle_sidebar(cx)).ok();
                })
        });
        // Clear, so the window tint shows through evenly up to the top edge.
        TitleBar::new().bg(hsla(0., 0., 0., 0.)).child(
            h_flex()
                .gap(space::s2())
                .items_center()
                .text_size(text::sm())
                .children(sidebar_button)
                .child(ui::wordmark(size::wordmark()))
                .when_some(project_name, |row, name| {
                    row.child(div().text_color(color::text_tertiary()).child("/"))
                        .child(self.project_switcher(name, cx))
                })
                .children(self.folder_button(cx))
                .when_some(branch, |row, branch| {
                    row.child(
                        h_flex()
                            .gap(space::s1())
                            .items_center()
                            .text_color(color::text_tertiary())
                            .child(
                                gpui_kit::component::Icon::new(
                                    gpui_kit::assets::IconName::GitBranch,
                                )
                                .size(size::icon_sm()),
                            )
                            .child(branch)
                            .children(ci_dot),
                    )
                }),
        )
    }

    /// Which of the project's folders is on show, and the way to its others:
    /// for any project that can have worktrees.
    fn folder_button(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let shown = self.checkout.as_ref()?;
        let folders = self.projects.read(cx).checkouts_there(&shown.project);
        if folders.len() < 2 && !self.chats.read(cx).can_have_worktrees() {
            return None;
        }
        let (this, chats, current) = (cx.weak_entity(), self.chats.clone(), shown.id);
        let button = Button::new("title-folder")
            .label(shown.name())
            .ghost()
            .xsmall()
            .dropdown_caret(true)
            .tooltip("Project folder and worktrees")
            .dropdown_menu(move |mut menu, _, cx| {
                for folder in &folders {
                    let doing = folder_words(folder, &chats.read(cx).chats_in(folder.id));
                    let name = folder.name();
                    let (this, folder) = (this.clone(), folder.clone());
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            let (words, tint) = doing.clone();
                            v_flex()
                                .child(name.clone())
                                .child(div().text_size(text::xs()).text_color(tint).child(words))
                        })
                        .checked(folder.id == current)
                        .on_click(move |event, window, cx| {
                            let apart = event.modifiers().secondary(cx);
                            this.update(cx, |this, cx| {
                                if apart {
                                    this.open_checkout_window(&folder, cx);
                                } else {
                                    this.open_checkout(folder.clone(), window, cx);
                                }
                            })
                            .ok();
                        }),
                    );
                }
                let new = this.clone();
                let key = if cfg!(target_os = "macos") {
                    "\u{2318}"
                } else {
                    "Ctrl"
                };
                let apart = format!("{key}-click opens it in a new window");
                menu.separator()
                    .item(
                        PopupMenuItem::new("New worktree…").on_click(move |_, window, cx| {
                            new.update(cx, |this, cx| this.new_worktree_dialog(None, window, cx))
                                .ok();
                        }),
                    )
                    .menu("Manage worktrees", Box::new(ShowWorktrees))
                    .when(folders.len() > 1, |menu| {
                        menu.separator().item(
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(apart.clone())
                            })
                            .disabled(true),
                        )
                    })
            });
        Some(
            h_flex()
                .gap(space::s2())
                .items_center()
                .child(div().text_color(color::text_tertiary()).child("/"))
                .child(button),
        )
    }

    /// The dock, the empty state, or the prompt for a missing or absent
    /// project.
    pub(super) fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(missing) = self.missing.clone() {
            return self.missing_project_prompt(&missing, cx);
        }
        if self.project_id.is_none() {
            return self.no_project_prompt(cx);
        }
        // The dock stays mounted from the start, with the empty state over it:
        // opening the first file then adds a tab instead of rebuilding half
        // the window.
        let empty = self.dock.read(cx).is_empty(DockPlacement::Center, cx);
        let mut well = div()
            .size_full()
            .relative()
            .child(self.dock.clone().into_any_element());
        if empty {
            // The hint names what the sidebar can actually do right now.
            let hint = match self.panel {
                Panel::Files => "Pick a file in the explorer.",
                Panel::SourceControl if self.source_control.read(cx).has_repo(cx) => {
                    "Pick a changed file in Source Control to see its diff."
                }
                Panel::SourceControl => "Pick a file in the explorer.",
                Panel::GitHub => "Open a pull request, issue or CI run from the GitHub panel.",
                Panel::Chats => "Start a new conversation with +, or open a file.",
            };
            well = well.child(
                div().absolute().inset_0().occlude().child(
                    ui::empty_state(IconName::FolderOpen, "Nothing open", hint)
                        .child(new_tab::buttons()),
                ),
            );
        }
        well.into_any_element()
    }

    /// Shown when there are no projects to open: add an existing folder or
    /// create a new one.
    fn no_project_prompt(&self, cx: &mut Context<Self>) -> AnyElement {
        let add = cx.listener(|this, _: &ClickEvent, window, cx| this.open_folder(window, cx));
        let new =
            cx.listener(|this, _: &ClickEvent, window, cx| this.new_project_dialog(window, cx));
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(space::s3())
            .child(ui::wordmark(size::start_wordmark()))
            .child(
                div()
                    .text_size(text::lg())
                    .font_weight(FontWeight::MEDIUM)
                    .child("No project open"),
            )
            .child(
                div()
                    .max_w(size::start_words())
                    .text_center()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child("Add an existing folder or create a new project to get started."),
            )
            .child(
                h_flex()
                    .gap(space::s2())
                    .child(
                        Button::new("no-project-open")
                            .label("Add project…")
                            .outline()
                            .on_click(add),
                    )
                    .child(
                        Button::new("no-project-new")
                            .label("New project…")
                            .primary()
                            .on_click(new),
                    ),
            )
            .into_any_element()
    }

    /// Shown when the open project's folder is gone: relink it or remove the
    /// project, rather than silently dropping either.
    fn missing_project_prompt(
        &self,
        missing: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let relink =
            cx.listener(|this, _: &ClickEvent, window, cx| this.prompt_relink_current(window, cx));
        let remove =
            cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_remove_current(window, cx));
        let name = self
            .project(cx)
            .map(|project| project.name)
            .unwrap_or_else(|| "Project".to_owned());
        let silent = self
            .project_id
            .as_ref()
            .is_some_and(|id| self.projects.read(cx).folder(id) == Folder::Silent);
        let (title, hint) = if silent {
            (
                format!("{name} folder isn't answering"),
                "It may be on a network drive that is asleep or out of reach. openAE opens it as soon as it answers.",
            )
        } else {
            (
                format!("{name} folder not found"),
                "Relink it to a folder to keep its saved tabs, or remove the project from openAE.",
            )
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(space::s3())
            .child(
                gpui_kit::component::Icon::new(gpui_kit::assets::IconName::FolderSymlink)
                    .size(size::icon_lg())
                    .text_color(color::warning()),
            )
            .child(
                div()
                    .text_size(text::lg())
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                div()
                    .max_w(size::prompt())
                    .text_center()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(missing.display().to_string()),
            )
            .child(
                div()
                    .max_w(size::prompt())
                    .text_center()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(hint),
            )
            .child(
                h_flex()
                    .gap(space::s2())
                    .child(
                        Button::new("missing-relink")
                            .label("Relink folder…")
                            .primary()
                            .on_click(relink),
                    )
                    .child(
                        Button::new("missing-remove")
                            .label("Remove project…")
                            .outline()
                            .on_click(remove),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn palette(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (state, _) = self.palette.as_ref()?;
        let this = cx.entity().downgrade();
        Some(ui::command_palette(
            state,
            commands::palette_groups(),
            move |window, cx| {
                this.update(cx, |this, cx| this.close_palette(window, cx))
                    .ok();
            },
        ))
    }

    /// The usage view as a modal card over the whole window, like Settings.
    pub(super) fn usage_overlay(&self) -> Option<Div> {
        let (view, _) = self.usage_panel.as_ref()?;
        Some(modal_card(view.clone(), size::usage_overlay()))
    }

    /// The settings view as a modal card over the whole window, with a scrim
    /// that keeps the workspace behind it from answering.
    pub(super) fn settings_overlay(&self) -> Option<Div> {
        let (panel, _) = self.settings_panel.as_ref()?;
        Some(modal_card(panel.clone(), size::settings_window()))
    }
}

/// A centered modal card over the whole window with a scrim that keeps the
/// workspace behind it from answering.
fn modal_card(child: impl IntoElement, extent: gpui_kit::Size<gpui_kit::Pixels>) -> Div {
    div()
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(space::s4())
        .bg(color::dialog_backdrop())
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .w(extent.width)
                .h(extent.height)
                .max_w_full()
                .max_h_full()
                .flex()
                .rounded(crate::ui::radius::XL)
                .border_1()
                .border_color(color::border())
                .bg(color::window_opaque())
                .shadow_lg()
                .overflow_hidden()
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(child),
        )
}
