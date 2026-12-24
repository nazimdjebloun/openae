//! Rendering methods for the workspace.

use crate::ui::Button;
use gpui_kit::component::IconName;
use gpui_kit::component::dock::DockPlacement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClickEvent, Div, FontWeight, div, hsla};

use crate::commands::{self, ShowWorktrees};
use crate::project_store::Folder;
use crate::ui::{self, color, size, space, text};

use super::{Panel, Workspace, dispatch, new_tab};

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
        // Clear, so the window tint shows through evenly up to the top edge.
        TitleBar::new().bg(hsla(0., 0., 0., 0.)).child(
            h_flex()
                .gap(space::s2())
                .items_center()
                .text_size(text::sm())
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

    /// Which of the project's folders is on show, once it has more than its
    /// own. It opens the tab that lists them.
    fn folder_button(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let shown = self.checkout.as_ref()?;
        let others = self.projects.read(cx).checkouts(&shown.project).len() > 1;
        (others || !shown.is_main).then(|| {
            h_flex()
                .gap(space::s2())
                .items_center()
                .child(div().text_color(color::text_tertiary()).child("/"))
                .child(
                    Button::new("title-folder")
                        .label(shown.name())
                        .ghost()
                        .xsmall()
                        .tooltip("Show the project's worktrees")
                        .on_click(dispatch(ShowWorktrees)),
                )
        })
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
        if self.dock.read(cx).is_empty(DockPlacement::Center, cx) {
            // The hint names what the sidebar can actually do right now.
            let hint = match self.panel {
                Panel::Files => "Pick a file in the explorer.",
                Panel::SourceControl => "Pick a changed file in Source Control to see its diff.",
                Panel::GitHub => "Open a pull request, issue or CI run from the GitHub panel.",
                Panel::Chats => "Start a new conversation with +, or open a file.",
            };
            return ui::empty_state(IconName::FolderOpen, "Nothing open", hint)
                .child(new_tab::buttons())
                .into_any_element();
        }
        self.dock.clone().into_any_element()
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
}
