//! The parts of Settings → Worktrees: a place with its projects and their
//! worktrees, and the folders openAE doesn't know. They only draw.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, FontWeight, SharedString, div};

use super::rows::{self, Line, RowAction, count, disk_size};
use crate::ui::{Button, color, radius, size, space, text};

/// What a place shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Section {
    /// Tells it from the others.
    pub(crate) id: usize,
    pub(crate) title: SharedString,
    /// The folder, or what else there is to say about it.
    pub(crate) about: SharedString,
    pub(crate) size: Option<u64>,
    /// Says what is odd about it, or that nothing is in it.
    pub(crate) note: Option<SharedString>,
    pub(crate) projects: Vec<ProjectLines>,
}

/// A project's worktrees in one place.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProjectLines {
    pub(crate) name: SharedString,
    /// Its own folder: two projects can have one name.
    pub(crate) path: SharedString,
    pub(crate) size: Option<u64>,
    pub(crate) lines: Vec<Line>,
}

/// What a click on a worktree's button does.
pub(crate) type OnRow = Rc<dyn Fn(&Path, RowAction, &mut App)>;
/// What a click on a folder does that openAE doesn't know.
pub(crate) type OnFolder = Rc<dyn Fn(&Path, &mut App)>;

/// The words over a card, with a size on their right.
fn heading(title: SharedString, about: SharedString, size: Option<u64>) -> Div {
    let quiet = |words: SharedString| {
        div()
            .text_size(text::sm())
            .text_color(color::text_secondary())
            .child(words)
    };
    v_flex()
        .w_full()
        .px(space::s1())
        .child(
            h_flex()
                .w_full()
                .gap(space::s2())
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(text::xs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text_tertiary())
                        .child(title.to_uppercase()),
                )
                .children(size.map(|size| quiet(disk_size(size).into()).flex_shrink_0())),
        )
        .child(quiet(about).w_full())
}

fn card() -> Div {
    v_flex()
        .w_full()
        .rounded(radius::LG)
        .bg(color::group())
        .border_1()
        .border_color(color::separator())
        .overflow_hidden()
}

fn note(words: SharedString) -> Div {
    div()
        .w_full()
        .px(space::s4())
        .py(space::s3())
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(words)
}

/// One place.
pub(crate) fn section(section: &Section, on: &OnRow) -> impl IntoElement + use<> {
    let projects = section
        .projects
        .iter()
        .enumerate()
        .map(|(ix, project)| project_block(ix, project, on));
    v_flex()
        .id(("worktrees-place", section.id))
        .w_full()
        .gap(space::s2())
        .child(heading(
            section.title.clone(),
            section.about.clone(),
            section.size,
        ))
        .child(
            card()
                .children(section.note.clone().map(note))
                .children(projects),
        )
}

fn project_block(ix: usize, project: &ProjectLines, on: &OnRow) -> impl IntoElement + use<> {
    let many = count(project.lines.len(), "worktree");
    let much = project.size.map_or_else(
        || many.clone(),
        |size| format!("{many} · {}", disk_size(size)),
    );
    let head = h_flex()
        .w_full()
        .min_w_0()
        .px(space::s3())
        .py(space::s2())
        .gap(space::s3())
        .items_center()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(project.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_ellipsis_start()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child(project.path.clone()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child(much),
        );
    let lines = project.lines.iter().enumerate().map(|(ix, line)| {
        let (on, path) = (on.clone(), line.path.clone());
        div()
            .w_full()
            .border_t_1()
            .border_color(color::separator())
            // The first of a list has no line over it, and all have one here.
            .child(rows::row(0, 0, line, move |action, cx| {
                on(&path, action, cx)
            }))
            .id(("worktree-line", ix))
    });
    v_flex()
        .id(("worktrees-project", ix))
        .w_full()
        .when(ix > 0, |block| {
            block.border_t_1().border_color(color::separator())
        })
        .child(head)
        .children(lines)
}

/// The folders in a place that are no worktrees.
pub(crate) fn unknown(folders: &[(PathBuf, Option<u64>)], show: &OnFolder) -> Div {
    let rows = folders.iter().enumerate().map(|(ix, (folder, size))| {
        let (show, path) = (show.clone(), folder.clone());
        h_flex()
            .w_full()
            .min_w_0()
            .px(space::s3())
            .py(space::s2())
            .gap(space::s3())
            .items_center()
            .when(ix > 0, |row| {
                row.border_t_1().border_color(color::separator())
            })
            .child(
                Icon::new(IconName::Folder)
                    .size(size::icon())
                    .flex_shrink_0()
                    .text_color(color::text_secondary()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_start()
                    .child(folder.display().to_string()),
            )
            .children(size.map(|size| {
                div()
                    .flex_shrink_0()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(disk_size(size))
            }))
            .child(
                Button::new(("worktrees-unknown", ix))
                    .label("Show in folder")
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| show(&path, cx)),
            )
    });
    v_flex()
        .w_full()
        .gap(space::s2())
        .child(heading(
            "Folders openAE doesn't know".into(),
            "They lie among the worktrees but aren't any. openAE never touches them.".into(),
            None,
        ))
        .child(card().children(rows))
}
