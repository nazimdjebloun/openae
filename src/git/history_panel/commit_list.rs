//! The commit list: one row per commit with its labels, paged as it nears
//! its end.

use git::{CommitId, CommitSummary, Decoration, DecorationKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IndexPath, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, FontWeight, SharedString, WeakEntity, Window, div};

use super::HistoryPanel;
use super::file_list::change_mark;
use super::pages::FileStep;
use crate::ui::tokens;
use crate::ui::{self, color, size, space, text, tight};
use crate::when::ago;

/// The log's rows, for gpui-component's `List`.
pub struct Commits {
    pub(super) commits: Vec<CommitSummary>,
    /// In a file history, what each commit did to the file.
    pub(super) steps: Vec<FileStep>,
    /// In a file history, the file's path now, so older names stand out.
    pub(super) current: Option<String>,
    pub(super) has_more: bool,
    /// The graph's row for each commit; empty when the graph is hidden (a
    /// search, or a file history, where commits skip their neighbours).
    pub(super) graph: Vec<git::GraphRow>,
    /// The widest graph row, which every row's graph column is as wide as.
    pub(super) graph_width: u16,
    /// A page is being read: don't ask for another.
    pub(super) loading: bool,
    /// The last click or Enter had Ctrl held.
    pub(super) secondary: bool,
    /// The other commit of a compare, marked in its row.
    pub(super) anchor: Option<CommitId>,
    pub(super) panel: WeakEntity<HistoryPanel>,
    pub(super) now: i64,
}

impl ListDelegate for Commits {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.commits.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let commit = self.commits.get(ix.row)?;
        let anchor = self.anchor == Some(commit.id);
        let step = self.steps.get(ix.row);
        let current = self.current.as_deref();
        let graph = self
            .graph
            .get(ix.row)
            .map(|row| (row.clone(), self.graph_width));
        Some(commit_row(
            commit, step, current, graph, ix.row, anchor, self.now,
        ))
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let commit = self.commits.get(ix.row)?;
        let labels: Vec<&str> = commit.decorations.iter().map(|d| d.name.as_str()).collect();
        let labels = if labels.is_empty() {
            String::new()
        } else {
            format!(" ({})", labels.join(", "))
        };
        Some(
            format!(
                "{}{labels}, {}, {}, {}",
                commit.subject,
                commit.author.name,
                ago(self.now - commit.committer.seconds),
                commit.id.short()
            )
            .into(),
        )
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }

    fn confirm(&mut self, secondary: bool, _: &mut Window, _: &mut Context<ListState<Self>>) {
        self.secondary = secondary;
    }

    fn has_more(&self, _: &App) -> bool {
        self.has_more && !self.loading
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if !self.has_more || self.loading {
            return;
        }
        self.loading = true;
        let panel = self.panel.clone();
        // The panel updates this list when the page arrives; not from inside
        // the list's own update.
        window.defer(cx, move |window, cx| {
            panel
                .update(cx, |panel, cx| panel.load_more(window, cx))
                .ok();
        });
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div()
            .px(space::s3())
            .pt(space::s2())
            .text_size(text::sm())
            .text_color(color::text_tertiary())
            .child("No commits.")
    }
}

/// A branch or tag label on a commit: a soft filled tag in the kind's
/// color, with the kind's icon. The current branch is green, other
/// branches blue, remote ones gray, tags purple.
pub(super) fn chip(decoration: &Decoration) -> gpui_kit::AnyElement {
    let (fill, icon) = match decoration.kind {
        DecorationKind::Head => (color::warning(), IconName::GitCommitVertical),
        DecorationKind::Branch { is_head: true } => (color::git_added(), IconName::GitBranch),
        DecorationKind::Branch { is_head: false } => (color::info(), IconName::GitBranch),
        DecorationKind::RemoteBranch => (color::text_secondary(), IconName::Cloud),
        DecorationKind::Tag => (color::git_renamed(), IconName::Tag),
    };
    ui::wash_chip(decoration.name.clone(), fill, Some(icon))
}

pub(super) fn commit_row(
    commit: &CommitSummary,
    step: Option<&FileStep>,
    current: Option<&str>,
    graph: Option<(git::GraphRow, u16)>,
    ix: usize,
    anchor: bool,
    now: i64,
) -> ListItem {
    const SHOWN_LABELS: usize = 3;
    let more = commit.decorations.len().saturating_sub(SHOWN_LABELS);
    // In a file history: what the commit did to the file, and the name it
    // had then if that isn't its name now.
    let mark = step.map(|step| {
        let (letter, status, word) = change_mark(step.change);
        div()
            .id(("history-step", ix))
            .w(size::git_letter())
            .flex_shrink_0()
            .flex()
            .justify_center()
            .text_size(text::xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(ui::git_color(status))
            .child(letter.to_string())
            .tooltip(move |window, cx| Tooltip::new(word).build(window, cx))
    });
    let old_name = step
        .filter(|step| current.is_some_and(|current| current != step.path))
        .map(|step| {
            // Gives way before the subject does.
            div()
                .flex_shrink(100.)
                .min_w_0()
                .truncate()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(format!("as {}", step.path))
        });
    let decorations = commit.decorations.iter().take(SHOWN_LABELS).map(chip);
    ui::list_item(("history-commit", ix), false)
        .h(size::commit_row())
        .my(tight::XXS)
        .ml(space::s2())
        .px(space::s3())
        .py(space::s2())
        // Clear of the list's scrollbar, so it never sits on a row.
        .mr(size::scrollbar_lane())
        .child(
            h_flex()
                .gap(space::s2())
                .items_center()
                .children(graph.map(|(row, width)| super::graph::lanes(row, width)))
                .children(mark)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(tight::SM)
                        .child(
                            h_flex()
                                .h(size::commit_line())
                                .min_w_0()
                                .gap(space::s2())
                                .items_center()
                                .when(anchor, |row| {
                                    row.child(
                                        Icon::new(IconName::GitCompare)
                                            .size(size::icon_sm())
                                            .text_color(color::text_secondary()),
                                    )
                                })
                                .child(
                                    div()
                                        .id(("history-subject", ix))
                                        .flex_shrink(1.)
                                        // Branch chips shrink first; the
                                        // subject keeps a readable floor
                                        // instead of collapsing to one letter.
                                        .min_w(tokens::git::COMMIT_SUBJECT)
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .tooltip({
                                            let subject = commit.subject.clone();
                                            move |window, cx| {
                                                Tooltip::new(subject.clone()).build(window, cx)
                                            }
                                        })
                                        .child(commit.subject.clone()),
                                )
                                .children(old_name)
                                .children(decorations)
                                .when(more > 0, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(text::xs())
                                            .text_color(color::text_tertiary())
                                            .child(format!("+{more}")),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .h(size::commit_meta_line())
                                .min_w_0()
                                .gap(tight::LG)
                                .items_center()
                                .text_size(text::xs())
                                .text_color(color::text_tertiary())
                                .child(
                                    div()
                                        .flex_shrink(1.)
                                        .min_w_0()
                                        .truncate()
                                        .text_color(color::text_secondary())
                                        .child(commit.author.name.clone()),
                                )
                                .child(
                                    div().flex_shrink_0().child(format!(
                                        "· {}",
                                        ago(now - commit.committer.seconds)
                                    )),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family(crate::ui::fonts::code())
                                        .child(commit.id.short()),
                                ),
                        ),
                ),
        )
}
