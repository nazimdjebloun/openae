//! The virtualized list: one row drawn per header, file or stash, with its
//! buttons.
//!
//! Items are cards: a rounded, hairline-edged row with an icon, a name, a
//! dim detail (the folder, a stash's age), and for a changed file its lines
//! added and removed. The buttons take the counts' place while the pointer
//! is over the card or it is selected. Group headers sit between the cards
//! in plain text with a count pill. Every row is the same height: the list
//! measures one and lays out the rest by it.

use std::collections::HashSet;

use git::git_status::FileStatus;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IndexPath, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Role, SharedString, TestSupportExt as _,
    WeakEntity, Window, div,
};

use super::actions::{FileAction, action_id};
use super::{FileRow, Group, Row, SourceControl, SourceControlEvent, Target, View};
use crate::ui::tokens;
use crate::ui::{self, color, radius, size, space, text, tight};

/// The list's rows, for gpui-component's `List`.
pub struct Rows {
    pub(super) rows: Vec<Row>,
    /// The panel, which the row buttons act through.
    pub(super) owner: WeakEntity<SourceControl>,
    pub(super) selected: Option<usize>,
    /// Files whose box was just ticked or cleared: it shows the answer at
    /// once, and the row moves when git has done it.
    pub(super) staging: HashSet<String>,
    /// The tab the rows are for, which picks the empty note.
    pub(super) view: View,
}

impl ListDelegate for Rows {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let selected = self.selected == Some(ix.row);
        self.rows
            .get(ix.row)
            .map(|row| render_row(row, ix.row, &self.owner, selected, &self.staging))
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.rows.get(ix.row).map(Row::label)
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix.map(|ix| ix.row);
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        let (icon, title, body) = match self.view {
            View::Changes => (
                Lucide::CircleCheck,
                "Working tree clean",
                "Nothing to commit.",
            ),
            View::Stashes => (
                Lucide::Archive,
                "No stashes",
                "Stash changes to set them aside and switch tasks.",
            ),
            View::Repo => (
                Lucide::Tag,
                "Nothing here yet",
                "Tags, worktrees and submodules show here.",
            ),
        };
        let stash = (self.view == View::Stashes).then(|| {
            let owner = self.owner.clone();
            crate::ui::Button::new("scm-empty-stash")
                .label("Stash changes…")
                .icon(Lucide::Archive)
                .small()
                .on_click(move |_, window, cx| {
                    owner
                        .update(cx, |this, cx| this.stash_changes(window, cx))
                        .ok();
                })
        });
        v_flex()
            .size_full()
            .items_center()
            .pt(space::s8())
            .px(space::s4())
            .gap(space::s1())
            .child(
                Icon::new(icon)
                    .size(tokens::git::EMPTY_ICON)
                    .text_color(color::text_tertiary()),
            )
            .child(
                div()
                    .mt(space::s1())
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text_secondary())
                    .child(title),
            )
            .child(
                div()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .text_center()
                    .child(body),
            )
            .children(stash.map(|button| div().mt(space::s2()).child(button)))
    }
}

/// The hover group of one row. Each row has its own name: a single shared
/// name lets one row's group hitbox win while the pointer is over another
/// row's buttons, which hides them just as they are reached.
fn row_group(ix: usize) -> SharedString {
    format!("scm-row-{ix}").into()
}

/// An icon button in a row that keeps the row's hover group alive while the
/// pointer is on the button.
fn row_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
) -> ui::IconButton {
    ui::icon_button(id, icon, tooltip).no_occlude()
}

/// A card row: rounded, with a hairline edge, on the panel's surface.
fn card_item(ix: usize) -> ListItem {
    ListItem::new(("scm-row", ix))
        .group(row_group(ix))
        .h(size::card_row())
        .my(tight::XXS)
        .mx(size::panel_inset())
        .py_0()
        .pl(space::s2())
        .pr(space::s1())
        .rounded(radius::CARD_ROW)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::panel())
        .text_size(text::sm())
}

/// A group header row: plain, the same height as a card.
fn header_item(ix: usize) -> ListItem {
    ListItem::new(("scm-row", ix))
        .group(row_group(ix))
        .h(size::card_row())
        .my(tight::XXS)
        .mx(size::panel_inset())
        .py_0()
        .pl(tight::SM)
        .pr(space::s1())
        .rounded(radius::CARD_ROW)
        .text_size(text::sm())
}

/// Buttons shown while the pointer is over the row, or it is selected.
/// They keep their room while hidden (visibility, not display: an element
/// that hover took out of the layout between prepaint and paint would
/// panic).
fn hover_buttons(shown: bool, ix: usize) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(tight::HAIR)
        .items_center()
        .when(!shown, |buttons| {
            buttons
                .invisible()
                .group_hover(row_group(ix), |style| style.visible())
        })
}

/// One slot that shows `rest` (a file's counts, a stash's age) at rest
/// and `buttons` over it while the pointer is over the row or it is
/// selected. `count` buttons set the slot's least width.
fn swap_slot(rest: Option<Div>, buttons: Div, count: usize, selected: bool, ix: usize) -> Div {
    let Some(rest) = rest else {
        return buttons;
    };
    let rest = if selected {
        rest.invisible()
    } else {
        rest.group_hover(row_group(ix), |style| style.invisible())
    };
    h_flex()
        .relative()
        .flex_shrink_0()
        .h(size::control_xs())
        .min_w(tokens::git::ROW_ACTION * count as f32)
        .items_center()
        .justify_end()
        .child(rest)
        .child(buttons.absolute().right_0().top_0().h(size::control_xs()))
}

/// A file's `+12 −8`, or `binary`; `None` while uncounted.
fn line_stats(file: &FileRow) -> Option<Div> {
    let lines = file.lines?;
    // A rename that changed nothing has no counts worth the room.
    if file.repo_original.is_some() && lines.additions == 0 && lines.deletions == 0 {
        return None;
    }
    if lines.binary {
        return Some(
            div()
                .flex_shrink_0()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child("binary"),
        );
    }
    Some(ui::line_counts(
        &format!("scm-lines-{:?}-{}", file.group, file.repo_path),
        lines.additions as usize,
        lines.deletions as usize,
    ))
}

/// Whether a file's box on this group's rows stages or unstages it.
fn box_action(group: Group) -> Option<FileAction> {
    match group {
        Group::Staged => Some(FileAction::Unstage),
        Group::Changes | Group::Untracked => Some(FileAction::Stage),
        _ => None,
    }
}

/// What a file's row has buttons for: all but what its box does.
fn row_actions(group: Group) -> impl Iterator<Item = FileAction> {
    group
        .actions()
        .iter()
        .copied()
        .filter(move |action| box_action(group) != Some(*action))
}

/// The box that stages a file, or takes it back out.
fn stage_box(
    owner: &WeakEntity<SourceControl>,
    file: &FileRow,
    ix: usize,
    staging: bool,
) -> Option<AnyElement> {
    let action = box_action(file.group)?;
    let ticked = (file.group == Group::Staged) != staging;
    let owner = owner.clone();
    let label = file.group.action_label(action, false);
    Some(
        // A larger target than the box itself.
        div()
            .id((action_id(action), ix))
            .test_support()
            .role(Role::CheckBox)
            .aria_label(label.clone())
            .flex_shrink_0()
            .p(tight::SM)
            .ml(-tight::SM)
            .mr(-tight::XXS)
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                owner
                    .update(cx, |this, cx| {
                        this.act(Target::Row(ix), action, window, cx);
                    })
                    .ok();
            })
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .child(ui::check_box(
                SharedString::from(format!("scm-box-{:?}-{}", file.group, file.repo_path)),
                if ticked {
                    ui::Picked::All
                } else {
                    ui::Picked::None
                },
            ))
            .into_any_element(),
    )
}

/// A row's action buttons, shown while the pointer is over the row or it is
/// selected.
pub(super) fn action_buttons(
    owner: &WeakEntity<SourceControl>,
    group: Group,
    target: Target,
    ix: usize,
    shown: bool,
) -> Div {
    let all = matches!(target, Target::Group(_));
    let actions: Vec<FileAction> = if all {
        group.actions().to_vec()
    } else {
        row_actions(group).collect()
    };
    hover_buttons(shown, ix).children(actions.into_iter().map(|action| {
        let owner = owner.clone();
        // Discard is destructive: it wears the danger tint, and it trails
        // the safe action.
        let button = if matches!(action, FileAction::Discard) {
            row_button(
                (action_id(action), ix),
                group.action_icon(action),
                group.action_label(action, all),
            )
            .danger()
        } else {
            row_button(
                (action_id(action), ix),
                group.action_icon(action),
                group.action_label(action, all),
            )
        };
        button.on_click(move |_, window, cx| {
            cx.stop_propagation();
            owner
                .update(cx, |this, cx| this.act(target, action, window, cx))
                .ok();
        })
    }))
}

/// A card's icon in the muted tone, or lit for the current item.
fn row_icon(icon: Lucide, lit: bool) -> Icon {
    Icon::new(icon).size(size::icon_sm()).text_color(if lit {
        color::text()
    } else {
        color::text_tertiary()
    })
}

/// A card's name: never shrinks below its own width before the detail
/// does.
fn row_name(name: SharedString) -> Div {
    div().flex_shrink(1.).min_w_0().truncate().child(name)
}

/// A card's dim second part: the folder, a commit, a state.
fn row_detail(detail: SharedString) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child(detail)
}

pub(super) fn render_row(
    row: &Row,
    ix: usize,
    owner: &WeakEntity<SourceControl>,
    selected: bool,
    staging: &HashSet<String>,
) -> ListItem {
    match row {
        Row::Header {
            group,
            count,
            collapsed,
        } => header_item(ix).child(
            h_flex()
                .gap(tight::LG)
                .items_center()
                .child(ui::chevron(
                    SharedString::from(format!("scm-group-{group:?}")),
                    !*collapsed,
                ))
                .child(
                    div()
                        .flex_shrink(1.)
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text_secondary())
                        .child(group.title()),
                )
                .child(ui::count_pill(
                    *count,
                    if *group == Group::Conflicts {
                        color::warning()
                    } else {
                        color::text_tertiary()
                    },
                ))
                .child(div().flex_1())
                .child(action_buttons(
                    owner,
                    *group,
                    Target::Group(*group),
                    ix,
                    selected,
                ))
                .child(header_buttons(owner, *group, ix, selected)),
        ),
        Row::File(file) => {
            let tip = file.status_text.clone();
            let deleted = file.color == FileStatus::Deleted;
            card_item(ix)
                .when(file.group == Group::Conflicts, |card| {
                    card.border_color(ui::git_color(FileStatus::Conflicted))
                })
                .child(
                    h_flex()
                        .gap(tight::LG)
                        .items_center()
                        .children(stage_box(
                            owner,
                            file,
                            ix,
                            staging.contains(&file.repo_path),
                        ))
                        .child(ui::file_icon(&file.name))
                        .child(
                            row_name(file.name.clone())
                                .font_weight(FontWeight::MEDIUM)
                                .when(deleted, |name| {
                                    name.line_through().text_color(color::text_tertiary())
                                }),
                        )
                        .child(match &file.repo_original {
                            Some(original) => {
                                let from: SharedString = format!("Renamed from {original}").into();
                                row_detail(file.detail.clone())
                                    .id(("scm-from", ix))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(from.clone()).build(window, cx)
                                    })
                                    .into_any_element()
                            }
                            None => row_detail(file.detail.clone()).into_any_element(),
                        })
                        .child(swap_slot(
                            line_stats(file),
                            action_buttons(owner, file.group, Target::Row(ix), ix, selected),
                            row_actions(file.group).count(),
                            selected,
                            ix,
                        ))
                        .child(
                            div()
                                .id(("scm-mark", ix))
                                .w(size::git_letter())
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .text_size(text::xs())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ui::git_color(file.color))
                                .child(file.letter.to_string())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                }),
                        ),
                )
        }
        Row::Stash(stash) => card_item(ix).child(
            h_flex()
                .gap(tight::LG)
                .items_center()
                .child(row_icon(Lucide::Archive, false))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(stash.message.clone()),
                )
                .child(swap_slot(
                    Some(
                        div()
                            .flex_shrink_0()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(stash.ago.clone()),
                    ),
                    hover_buttons(selected, ix)
                        .child({
                            let (owner, commit) = (owner.clone(), stash.commit);
                            row_button(("scm-stash-apply", ix), Lucide::ArchiveRestore, "Apply")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    owner
                                        .update(cx, |this, cx| this.apply_stash(commit, false, cx))
                                        .ok();
                                })
                        })
                        .child({
                            let (owner, commit) = (owner.clone(), stash.commit);
                            row_button(("scm-stash-drop", ix), Lucide::Trash, "Drop…")
                                .danger()
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    owner
                                        .update(cx, |this, cx| this.drop_stash(commit, window, cx))
                                        .ok();
                                })
                        }),
                    2,
                    selected,
                    ix,
                )),
        ),
        Row::Tag(tag) => card_item(ix).child(
            h_flex()
                .gap(tight::LG)
                .items_center()
                .child(row_icon(Lucide::Tag, false))
                .child(row_name(tag.name.clone()))
                .child(row_detail(tag.detail.clone()))
                .child(
                    hover_buttons(selected, ix)
                        .child({
                            let (owner, name) = (owner.clone(), tag.name.to_string());
                            row_button(("scm-tag-push", ix), Lucide::CloudUpload, "Push tag")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    owner
                                        .update(cx, |this, cx| {
                                            this.push_tags(Some(name.clone()), cx)
                                        })
                                        .ok();
                                })
                        })
                        .child({
                            let (owner, name) = (owner.clone(), tag.name.to_string());
                            row_button(("scm-tag-delete", ix), Lucide::Trash, "Delete locally…")
                                .danger()
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    owner
                                        .update(cx, |this, cx| this.delete_tag(&name, window, cx))
                                        .ok();
                                })
                        }),
                ),
        ),
        Row::Submodule(module) => {
            let button = module.needs_update.then(|| {
                let (owner, path) = (owner.clone(), module.path.clone());
                row_button(("scm-submodule-update", ix), Lucide::RefreshCw, "Update").on_click(
                    move |_, _, cx| {
                        cx.stop_propagation();
                        owner
                            .update(cx, |this, cx| this.update_submodule(Some(path.clone()), cx))
                            .ok();
                    },
                )
            });
            outside_row(
                card_item(ix),
                Lucide::FolderGit2,
                module.name.clone(),
                module.detail.clone(),
                module.needs_update,
                button,
                selected,
                ix,
            )
        }
        Row::Lfs(lfs) => {
            let missing = lfs.installed && lfs.missing > 0;
            let button = missing.then(|| {
                let owner = owner.clone();
                row_button(
                    ("scm-lfs-pull", ix),
                    Lucide::CloudDownload,
                    "Pull LFS files",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    owner.update(cx, |this, cx| this.pull_lfs(cx)).ok();
                })
            });
            outside_row(
                card_item(ix),
                Lucide::HardDrive,
                "Git LFS".into(),
                super::rows::lfs_text(lfs).into(),
                missing || !lfs.installed,
                button,
                selected,
                ix,
            )
        }
        Row::Worktree(worktree) => {
            let can_open = worktree.path.is_some() && !worktree.is_current && !worktree.prunable;
            let can_remove = worktree.ours && !worktree.is_current && !worktree.prunable;
            let open = can_open.then(|| {
                let (owner, row) = (owner.clone(), worktree.clone());
                row_button(("scm-worktree-open", ix), Lucide::FolderOpen, "Open here").on_click(
                    move |_, _, cx| {
                        cx.stop_propagation();
                        owner
                            .update(cx, |this, cx| this.open_worktree(&row, cx))
                            .ok();
                    },
                )
            });
            let remove = can_remove.then(|| {
                let (owner, row) = (owner.clone(), worktree.clone());
                row_button(("scm-worktree-remove", ix), Lucide::Trash, "Remove…")
                    .danger()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        owner
                            .update(cx, |this, cx| this.remove_worktree(&row, cx))
                            .ok();
                    })
            });
            card_item(ix).child(
                h_flex()
                    .gap(tight::LG)
                    .items_center()
                    .child(row_icon(Lucide::FolderGit2, worktree.is_current))
                    .child(
                        row_name(worktree.name.clone())
                            .when(worktree.prunable, |name| name.line_through()),
                    )
                    .child(row_detail(worktree.detail.clone()))
                    .child(hover_buttons(selected, ix).children(open).children(remove)),
            )
        }
    }
}

/// A submodule's or the LFS files' row: an icon, a name, its state, and a
/// button that brings the content in when it is missing or stale.
#[allow(clippy::too_many_arguments)]
fn outside_row(
    item: ListItem,
    icon: Lucide,
    name: SharedString,
    detail: SharedString,
    warn: bool,
    button: Option<ui::IconButton>,
    selected: bool,
    ix: usize,
) -> ListItem {
    item.child(
        h_flex()
            .gap(tight::LG)
            .items_center()
            .child(row_icon(icon, false))
            .child(row_name(name))
            .child(row_detail(detail).when(warn, |detail| detail.text_color(color::warning())))
            .child(hover_buttons(selected, ix).children(button)),
    )
}

/// What a group header offers besides its files' actions: stashing the
/// changes, making a tag, pushing every tag.
fn header_buttons(owner: &WeakEntity<SourceControl>, group: Group, ix: usize, shown: bool) -> Div {
    let buttons = hover_buttons(shown, ix);
    match group {
        Group::Changes | Group::Stashes => {
            let owner = owner.clone();
            buttons.child(
                row_button(("scm-stash", ix), Lucide::Archive, "Stash all changes…").on_click(
                    move |_, window, cx| {
                        cx.stop_propagation();
                        owner
                            .update(cx, |this, cx| this.stash_changes(window, cx))
                            .ok();
                    },
                ),
            )
        }
        Group::Tags => {
            let (create, push) = (owner.clone(), owner.clone());
            buttons
                .child(
                    row_button(("scm-tag-create", ix), Lucide::Plus, "Create tag…").on_click(
                        move |_, window, cx| {
                            cx.stop_propagation();
                            create
                                .update(cx, |this, cx| this.create_tag(None, window, cx))
                                .ok();
                        },
                    ),
                )
                .child(
                    row_button(("scm-tags-push", ix), Lucide::CloudUpload, "Push all tags")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            push.update(cx, |this, cx| this.push_tags(None, cx)).ok();
                        }),
                )
        }
        Group::Submodules => {
            let owner = owner.clone();
            buttons.child(
                row_button(
                    ("scm-submodules-update", ix),
                    Lucide::RefreshCw,
                    "Update all",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    owner
                        .update(cx, |this, cx| this.update_submodule(None, cx))
                        .ok();
                }),
            )
        }
        Group::Worktrees => {
            let (owner, all) = (owner.clone(), owner.clone());
            let show_all = row_button(("scm-worktrees-all", ix), Lucide::List, "Show all in a tab")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    all.update(cx, |_, cx| cx.emit(SourceControlEvent::ShowWorktrees))
                        .ok();
                });
            buttons.child(show_all).child(
                row_button(("scm-worktree-add", ix), Lucide::Plus, "New worktree…").on_click(
                    move |_, _, cx| {
                        cx.stop_propagation();
                        owner
                            .update(cx, |_, cx| cx.emit(SourceControlEvent::NewWorktree(None)))
                            .ok();
                    },
                ),
            )
        }
        _ => buttons,
    }
}
