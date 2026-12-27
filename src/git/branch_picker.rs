//! The branch picker: the branch name at the top of the Source Control
//! panel, which opens a filterable list of branches.
//!
//! - Picking a local branch switches to it; picking a remote one switches
//!   to a local branch that tracks it (the local one, if it exists).
//! - Typing a name no branch has offers to create it from `HEAD` and
//!   switch to it, saying what is wrong with the name if git won't take it.
//! - A local branch's row can rename it (the filter becomes its new name)
//!   or delete it.
//!
//! git keeps uncommitted changes across a switch when it can. When they
//! would be overwritten it refuses, and the picker offers to stash them
//! first. A branch that isn't merged is deleted only after asking again.
//! Any other refusal shows in the panel's error line, as other writes do.

use git::Head;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::{List, ListState};
use gpui_kit::component::popover::Popover;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, Render, SharedString,
    StyleRefinement, Styled as _, Subscription, Window, px,
};

use crate::git::branch_picker::list::Branches;
use crate::git::repo_store::{GitWrite, RepoChanged, RepoStore, WriteFinished};

mod actions;
mod list;
#[cfg(test)]
mod testing;

/// What the picker asks the panel to do, beyond the store.
#[derive(Debug, Clone, PartialEq)]
pub enum BranchPickerEvent {
    /// Open this folder (the worktree a branch is checked out in).
    OpenFolder(std::path::PathBuf),
    /// Add a worktree for this branch.
    AddWorktree(String),
}

impl gpui_kit::EventEmitter<BranchPickerEvent> for BranchPicker {}

pub struct BranchPicker {
    repo: Entity<RepoStore>,
    list: Entity<ListState<Branches>>,
    open: bool,
    /// The question last put to the user, for tests (which can't open
    /// dialogs).
    #[cfg(test)]
    asked: Option<Prompt>,
    _subscriptions: Vec<Subscription>,
}

/// A question before a write: a title, what will happen, the button.
#[derive(Clone, Debug)]
pub struct Prompt {
    pub title: SharedString,
    pub body: SharedString,
    pub ok: SharedString,
    /// The button is red: yes loses work.
    pub danger: bool,
    write: GitWrite,
}

/// What typing in the filter does.
#[derive(Clone, Debug, PartialEq)]
enum Mode {
    /// Filters the branches, and names a new one.
    Pick,
    /// Names the branch's new name.
    Rename(String),
}

impl BranchPicker {
    pub fn new(repo: Entity<RepoStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = cx.weak_entity();
        let list = cx.new(|cx| {
            let branches = Branches {
                owner,
                mode: Mode::Pick,
                query: String::new(),
                refs: None,
                rows: Vec::new(),
                selected: None,
            };
            ListState::new(branches, window, cx).searchable(true)
        });
        let subscriptions = vec![
            cx.subscribe(&repo, |this, _, changed: &RepoChanged, cx| {
                if this.open && (changed.refs || changed.status) {
                    this.refresh(cx);
                }
            }),
            cx.subscribe_in(
                &repo,
                window,
                |this, _, finished: &WriteFinished, window, cx| {
                    this.write_finished(finished, window, cx);
                },
            ),
        ];
        Self {
            repo,
            list,
            open: false,
            #[cfg(test)]
            asked: None,
            _subscriptions: subscriptions,
        }
    }

    /// Reads the branches again from the store.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let refs = self.repo.read(cx).refs().cloned();
        self.list.update(cx, |list, cx| {
            let branches = list.delegate_mut();
            branches.refs = refs;
            branches.rebuild();
            cx.notify();
        });
    }

    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.list.update(cx, |list, cx| {
                list.delegate_mut().mode = Mode::Pick;
                list.set_query("", window, cx);
            });
            self.refresh(cx);
            self.list.update(cx, |list, cx| list.focus(window, cx));
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    /// Escape: out of renaming, else closed.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let renaming = matches!(self.list.read(cx).delegate().mode, Mode::Rename(_));
        if renaming {
            self.set_open(true, window, cx);
        } else {
            self.close(cx);
        }
    }

    /// The name the button shows: the branch, or where `HEAD` is.
    fn head_label(&self, cx: &App) -> SharedString {
        match self.repo.read(cx).info().map(|info| &info.head) {
            Some(Head::Branch { name, .. }) => name.clone().into(),
            Some(Head::Unborn { name }) => format!("{name} (no commits yet)").into(),
            Some(Head::Detached { commit }) => format!("Detached at {}", commit.short()).into(),
            None => "No branch".into(),
        }
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let list = self.list.clone();
        let focus = self.list.focus_handle(cx);
        let label = self.head_label(cx);
        Popover::new("branch-picker")
            // The panel gives the picker a shrinking slot; the trigger
            // container has to shrink with it or a long branch name paints
            // over what sits beside it.
            .trigger_style(StyleRefinement::default().min_w_0())
            .p(px(4.))
            .rounded(crate::ui::radius::LG)
            .open(self.open)
            .on_open_change(move |open, window, cx| {
                this.update(cx, |picker, cx| picker.set_open(*open, window, cx))
                    .ok();
            })
            .track_focus(&focus)
            .trigger(
                Button::new("scm-branch-picker")
                    .label(label.clone())
                    .ghost()
                    .xsmall()
                    .min_w_0()
                    .flex_shrink_1()
                    .tooltip(format!("{label} · Switch branch")),
            )
            .content(move |_, _, _| {
                List::new(&list)
                    .search_placeholder("Switch to, or name a new branch")
                    .w(px(300.))
                    .max_h(px(360.))
            })
    }
}

#[cfg(test)]
mod tests;
