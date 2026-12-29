//! The list: local branches, then remote ones, then a row to create the
//! name typed; filtered as the user types.

use std::sync::Arc;

use git::{Branch, Refs, branch_name_problem};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::{Icon, IndexPath, h_flex};
use gpui_kit::{
    App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Task, WeakEntity, Window, div,
};

use super::{BranchPicker, Mode};
use crate::ui::{self, color, size, space, text, tight};

/// One row of the list: what typing makes first, then the local branches,
/// then the remote ones, each group under a heading. (A list section's
/// heading must be as tall as every other's, so the groups are rows.)
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Heading(&'static str),
    /// Makes a branch named as typed, unless the name has `problem`.
    Create {
        name: String,
        problem: Option<&'static str>,
    },
    /// Renames `from` to what is typed, unless that has `problem`.
    Rename {
        from: String,
        to: String,
        problem: Option<&'static str>,
    },
    Local {
        name: String,
        current: bool,
        upstream: Option<String>,
    },
    /// `remote/name`.
    Remote {
        full: String,
    },
}

impl Row {
    pub(super) fn label(&self) -> String {
        match self {
            Row::Heading(title) => format!("# {title}"),
            Row::Create { name, problem } => match problem {
                Some(problem) => format!("{name}: {problem}"),
                None => format!("Create branch {name}"),
            },
            Row::Rename { from, to, problem } => match problem {
                Some(problem) => format!("{to}: {problem}"),
                None => format!("Rename {from} to {to}"),
            },
            Row::Local { name, current, .. } if *current => format!("{name} (current)"),
            Row::Local { name, .. } => name.clone(),
            Row::Remote { full } => full.clone(),
        }
    }
}

pub struct Branches {
    pub(super) owner: WeakEntity<BranchPicker>,
    pub(super) mode: Mode,
    pub(super) query: String,
    pub(super) refs: Option<Arc<Refs>>,
    pub(super) rows: Vec<Row>,
    pub(super) selected: Option<IndexPath>,
}

impl Branches {
    fn locals(&self) -> &[Branch] {
        self.refs.as_deref().map_or(&[], |refs| &refs.branches)
    }

    pub(super) fn has_local(&self, name: &str) -> bool {
        self.locals().iter().any(|branch| branch.name == name)
    }

    /// The rows for the query and mode.
    pub(super) fn rebuild(&mut self) {
        let query = self.query.trim().to_owned();
        let needle = query.to_lowercase();
        let matches = |name: &str| name.to_lowercase().contains(&needle);
        if let Mode::Rename(from) = &self.mode {
            let problem = if query == *from {
                Some("Type the new name")
            } else if self.has_local(&query) {
                Some("A branch has that name")
            } else {
                branch_name_problem(&query)
            };
            let rename = Row::Rename {
                from: from.clone(),
                to: query,
                problem,
            };
            self.rows = vec![rename];
            return;
        }
        let mut rows = Vec::new();
        if !query.is_empty() && !self.has_local(&query) {
            rows.push(Row::Create {
                problem: branch_name_problem(&query),
                name: query,
            });
        }
        let mut locals: Vec<Row> = self
            .locals()
            .iter()
            .filter(|branch| matches(&branch.name))
            .map(|branch| Row::Local {
                name: branch.name.clone(),
                current: branch.is_head,
                upstream: branch
                    .upstream
                    .as_ref()
                    .map(|upstream| upstream.name.clone()),
            })
            .collect();
        // The current branch first, the rest in name order.
        locals.sort_by_key(|row| !matches!(row, Row::Local { current: true, .. }));
        let remotes: Vec<Row> = self
            .refs
            .as_deref()
            .map(|refs| {
                refs.remote_branches
                    .iter()
                    .map(|branch| branch.full_name())
                    .filter(|full| matches(full))
                    .map(|full| Row::Remote { full })
                    .collect()
            })
            .unwrap_or_default();
        for (title, group) in [("Branches", locals), ("Remote branches", remotes)] {
            if !group.is_empty() {
                rows.push(Row::Heading(title));
                rows.extend(group);
            }
        }
        self.rows = rows;
    }

    fn row(&self, ix: IndexPath) -> Option<&Row> {
        self.rows.get(ix.row)
    }
}

impl ListDelegate for Branches {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_owned();
        self.rebuild();
        cx.notify();
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let selected = self.selected == Some(ix);
        let row = self.row(ix)?;
        Some(render_row(row, ix, &self.owner, selected))
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.row(ix).map(|row| row.label().into())
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        let before = self.selected.take();
        let Some(ix) = ix else {
            return;
        };
        if !matches!(self.row(ix), Some(Row::Heading(_))) {
            self.selected = Some(ix);
            return;
        }
        // A heading isn't a choice: move on to the row beyond it, the way
        // the selection was going (down, unless it came from below).
        let up = before.is_some_and(|before| before.row > ix.row);
        let is_choice = |row: &usize| !matches!(self.rows.get(*row), Some(Row::Heading(_)));
        let below = (ix.row + 1..self.rows.len()).find(is_choice);
        let above = (0..ix.row).rev().find(is_choice);
        let target = if up { above.or(below) } else { below.or(above) };
        if let Some(row) = target {
            self.selected = Some(IndexPath::new(row));
            cx.defer_in(window, move |list, window, cx| {
                list.set_selected_index(Some(IndexPath::new(row)), window, cx);
                cx.notify();
            });
        }
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(row) = self.selected.and_then(|ix| self.row(ix)).cloned() else {
            return;
        };
        let owner = self.owner.clone();
        // The picker updates this list, which is mid-update here.
        window.defer(cx, move |window, cx| {
            owner
                .update(cx, |picker, cx| picker.choose(row, window, cx))
                .ok();
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let owner = self.owner.clone();
        window.defer(cx, move |window, cx| {
            owner
                .update(cx, |picker, cx| picker.cancel(window, cx))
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
            .py(space::s2())
            .text_size(text::sm())
            .text_color(color::text_tertiary())
            .child("No branch has that in its name.")
    }
}

/// The hover group of one row. Each row has its own name: a single shared
/// name lets one row's group hitbox win while the pointer is over another
/// row's buttons, which hides them just as they are reached.
fn row_group(ix: usize) -> SharedString {
    format!("branch-row-{ix}").into()
}

/// An icon button in a row that keeps the row's hover group alive while the
/// pointer is on the button.
fn row_button(
    id: impl Into<gpui_kit::ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
) -> ui::IconButton {
    ui::icon_button(id, icon, tooltip).no_occlude()
}

fn render_row(
    row: &Row,
    ix: IndexPath,
    owner: &WeakEntity<BranchPicker>,
    selected: bool,
) -> ListItem {
    let item = ui::list_item(("branch-row", ix.row), selected).group(row_group(ix.row));
    if let Row::Heading(title) = row {
        return item.disabled(true).child(
            div()
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_tertiary())
                .child(*title),
        );
    }
    let (icon, name, detail): (Lucide, String, Option<String>) = match row {
        Row::Create { name, problem } => (
            Lucide::GitBranchPlus,
            match problem {
                Some(_) => name.clone(),
                None => format!("Create branch {name}"),
            },
            problem.map(str::to_owned),
        ),
        Row::Rename { from, to, problem } => (
            Lucide::Pencil,
            match problem {
                Some(_) => to.clone(),
                None => format!("Rename {from} to {to}"),
            },
            problem.map(str::to_owned),
        ),
        Row::Local {
            name,
            current,
            upstream,
        } => (
            if *current {
                Lucide::Check
            } else {
                Lucide::GitBranch
            },
            name.clone(),
            upstream.clone(),
        ),
        Row::Remote { full } => (Lucide::Cloud, full.clone(), None),
        Row::Heading(_) => unreachable!("headings return above"),
    };
    let problem = matches!(
        row,
        Row::Create {
            problem: Some(_),
            ..
        } | Row::Rename {
            problem: Some(_),
            ..
        }
    );
    let buttons = match row {
        Row::Local { name, current, .. } => Some(row_buttons(owner, name, *current, ix)),
        Row::Remote { full } => Some(remote_buttons(owner, full, ix)),
        _ => None,
    };
    item.child(
        h_flex()
            .gap(tight::LG)
            .items_center()
            .child(
                Icon::new(icon)
                    .size(size::icon_sm())
                    .text_color(color::text_tertiary()),
            )
            .child(div().flex_shrink(1.).min_w_0().truncate().child(name))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(if problem {
                        color::danger()
                    } else {
                        color::text_tertiary()
                    })
                    .children(detail),
            )
            .children(buttons),
    )
}

/// Rename and delete, shown while the pointer is over a local branch's row.
/// The current branch can't be deleted.
fn row_buttons(owner: &WeakEntity<BranchPicker>, name: &str, current: bool, ix: IndexPath) -> Div {
    let rename = {
        let (owner, name) = (owner.clone(), name.to_owned());
        row_button(("branch-rename", ix.row), Lucide::Pencil, "Rename").on_click(
            move |_, window, cx| {
                cx.stop_propagation();
                owner
                    .update(cx, |picker, cx| picker.start_rename(&name, window, cx))
                    .ok();
            },
        )
    };
    let delete = (!current).then(|| {
        let (owner, name) = (owner.clone(), name.to_owned());
        row_button(("branch-delete", ix.row), Lucide::Trash, "Delete")
            .danger()
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                owner
                    .update(cx, |picker, cx| picker.delete(&name, window, cx))
                    .ok();
            })
    });
    let upstream = {
        let (owner, name) = (owner.clone(), name.to_owned());
        row_button(("branch-upstream", ix.row), Lucide::Link, "Set upstream…").on_click(
            move |_, window, cx| {
                cx.stop_propagation();
                owner
                    .update(cx, |picker, cx| picker.set_upstream(&name, window, cx))
                    .ok();
            },
        )
    };
    let worktree = (!current).then(|| {
        let (owner, name) = (owner.clone(), name.to_owned());
        row_button(
            ("branch-worktree", ix.row),
            Lucide::FolderGit2,
            "New worktree…",
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            owner
                .update(cx, |picker, cx| picker.new_worktree(&name, cx))
                .ok();
        })
    });
    h_flex()
        .flex_shrink_0()
        .gap(tight::XXS)
        .invisible()
        .group_hover(row_group(ix.row), |style| style.visible())
        .children(worktree)
        .child(upstream)
        .child(rename)
        .children(delete)
}

/// Delete on the remote, shown while the pointer is over a remote branch.
fn remote_buttons(owner: &WeakEntity<BranchPicker>, full: &str, ix: IndexPath) -> Div {
    let (owner, full) = (owner.clone(), full.to_owned());
    h_flex()
        .flex_shrink_0()
        .invisible()
        .group_hover(row_group(ix.row), |style| style.visible())
        .child(
            row_button(
                ("branch-delete-remote", ix.row),
                Lucide::Trash,
                "Delete on the remote…",
            )
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                owner
                    .update(cx, |picker, cx| picker.delete_remote(&full, window, cx))
                    .ok();
            }),
        )
}
