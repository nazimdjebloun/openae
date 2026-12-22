//! Status bar and inline blame handling.

use gpui_kit::component::{IconName, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, div};

use crate::editor::file_panel::FilePanel;
use crate::editor::file_view::FileView;
use crate::editor::status_bar::TabStatus;
use crate::tab::TabKind;
use crate::ui::{self, color, space};

use super::Workspace;

impl Workspace {
    /// What the status bar shows for the active tab: everything for a
    /// file, the language for a diff, nothing for the rest.
    pub(super) fn active_status(&self, cx: &App) -> Option<TabStatus> {
        match self.active_kind(cx)? {
            TabKind::File(_) => Some(self.active_file_view(cx)?.read(cx).status(cx)),
            TabKind::Diff(id, _) => {
                let path = self.document_path(id, cx)?;
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_owned());
                Some(TabStatus {
                    file_name,
                    language: Some(files_core::file_content::language_name(&path)),
                    ..TabStatus::default()
                })
            }
            _ => None,
        }
    }

    /// Warnings over the status bar: settings, projects or this project's
    /// saved layout couldn't be read or written, each with a dismiss button.
    pub(super) fn state_problems(&self, cx: &App) -> Vec<Div> {
        let mut lines = Vec::new();
        let mut ix = 0usize;
        if let Some(message) = self.settings.read(cx).problem() {
            let store = self.settings.downgrade();
            lines.push(problem_line(
                ("state-problem-close", ix),
                message,
                move |cx| {
                    store.update(cx, |store, cx| store.dismiss_problem(cx)).ok();
                },
            ));
            ix += 1;
        }
        if let Some(message) = self.projects.read(cx).problem() {
            let store = self.projects.downgrade();
            lines.push(problem_line(
                ("state-problem-close", ix),
                message,
                move |cx| {
                    store.update(cx, |store, cx| store.dismiss_problem(cx)).ok();
                },
            ));
            ix += 1;
        }
        if let Some(id) = &self.project_id
            && let Some(message) = self.projects.read(cx).state_problem(id)
        {
            let store = self.projects.downgrade();
            lines.push(problem_line(
                ("state-problem-close", ix),
                message,
                move |cx| {
                    store.update(cx, |store, cx| store.dismiss_problem(cx)).ok();
                },
            ));
        }
        lines
    }

    /// Turns the inline blame off or on, in every file tab and for new ones.
    pub(super) fn toggle_inline_blame(&mut self, cx: &mut Context<Self>) {
        self.inline_blame = !self.inline_blame;
        let on = self.inline_blame;
        let views: Vec<Entity<FileView>> = self
            .panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .filter_map(|panel| {
                let panel = self.panel(panel, cx)?;
                let file = panel.as_any().downcast_ref::<Entity<FilePanel>>()?;
                Some(file.read(cx).view().clone())
            })
            .collect();
        for view in views {
            view.update(cx, |view, cx| view.set_inline_blame(on, cx));
        }
        self.schedule_save(cx);
    }
}

/// One warning line with a dismiss button.
fn problem_line(
    id: (&'static str, usize),
    message: gpui_kit::SharedString,
    dismiss: impl Fn(&mut App) + 'static,
) -> Div {
    h_flex()
        .flex_shrink_0()
        .w_full()
        .pr(space::s2())
        .border_t_1()
        .border_color(color::border_subtle())
        .items_center()
        .child(div().flex_1().min_w_0().child(ui::note_line(message)))
        .child(
            ui::icon_button(id, IconName::Close, "Dismiss").on_click(move |_, _, cx| {
                dismiss(cx);
            }),
        )
}
