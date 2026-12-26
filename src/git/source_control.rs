//! The Source Control panel in the sidebar: the repo's branch and upstream,
//! then its changes in groups (Conflicts, Staged Changes, Changes,
//! Untracked) and its stashes.
//!
//! Everything comes from [`RepoStore`]; the panel reads no git itself and
//! rebuilds its rows whenever the store says something changed. Clicking a
//! file opens the diff that matches its group (a conflict opens the file,
//! which holds the markers).
//!
//! Each file row, and each group header, has buttons that show on hover (or
//! when the row is selected): stage, unstage, and discard. The same actions
//! head the row's menu. They go to the store as [`GitWrite`]s. Discarding
//! asks first: changes to tracked files are gone for good, and untracked
//! files go to the Recycle Bin, as git can't bring them back. Above the
//! list sits the [`CommitBox`]. A failed
//! write shows git's message above the list until it's closed or the next
//! write works. The rows sit in
//! gpui-component's virtualized `List`, so a large change set stays cheap,
//! and the list gives keyboard selection (up, down, Enter) for free. Group
//! headers are rows too, so a collapsed group keeps its header.
//!
//! [`GitWrite`]: crate::git::repo_store::GitWrite

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use git::git_status::repo_base;
use git::{CommitId, LfsStatus, LineCounts, Refs, Stash, Submodule, WorktreeEntry, WorktreeStatus};
use gpui_kit::component::IndexPath;
use gpui_kit::component::list::{ListEvent, ListState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window};

use crate::git::branch_picker::{BranchPicker, BranchPickerEvent};
use crate::git::commit_box::CommitBox;
use crate::git::diff_panel::DiffTarget;
use crate::git::repo_store::{LinesMoved, RepoChanged, RepoStore, WriteFinished};
use crate::git::sync_buttons::SyncButtons;
use crate::when::unix_now;

mod rows;
pub(crate) use rows::renamed_from;
pub use rows::{FileRow, Group, Outside, Row, View, in_view, rows};
mod actions;
#[cfg(test)]
use actions::DiscardPrompt;
pub use actions::Target;
pub(crate) use actions::is_delete_conflict;
mod list;
pub use list::Rows;
mod refs;
mod view;
mod worktrees;

/// What the panel asks the workspace to do.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceControlEvent {
    OpenFile(PathBuf),
    OpenDiff(DiffTarget),
    /// Show the file in the explorer.
    Reveal(PathBuf),
    /// Show a commit (a stash) in the History tab.
    ShowCommit(CommitId),
    /// Show a file's history.
    FileHistory(PathBuf),
    /// Open another folder (a worktree) in this window.
    OpenFolder(PathBuf),
    /// Make a worktree, for this branch if one was picked.
    NewWorktree(Option<String>),
    /// Delete a worktree, after asking.
    RemoveWorktree(PathBuf),
    /// Show all the project's worktrees in a tab.
    ShowWorktrees,
    /// Open a conflicted file in the merge editor.
    OpenMerge(PathBuf),
}

pub struct SourceControl {
    root: PathBuf,
    repo: Entity<RepoStore>,
    list: Entity<ListState<Rows>>,
    collapsed: HashSet<Group>,
    /// The tab on show: changes, stashes, or the rest of the repo.
    view: View,
    /// Files changed and stashes, for the tabs' counts.
    totals: (usize, usize),
    /// The repo top as the open folder spells it, for the worktree folder it
    /// was worked out from.
    base: Option<(PathBuf, PathBuf)>,
    commit_box: Entity<CommitBox>,
    /// The branch name, which opens the branches to switch to.
    branch_picker: Entity<BranchPicker>,
    /// Fetch, pull and push, beside the branch name.
    sync_buttons: Entity<SyncButtons>,
    /// The status, stashes and refs (for the tags) the rows were last
    /// built from, so a change that left them alone rebuilds nothing.
    built_from: Option<BuiltFrom>,
    /// Ask before discarding changes. Off discards at once.
    confirm_discard: bool,
    /// The last discard prompt, answered yes at once (tests have no dialogs).
    #[cfg(test)]
    asked: Option<DiscardPrompt>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SourceControlEvent> for SourceControl {}

impl Focusable for SourceControl {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.list.focus_handle(cx)
    }
}

/// What the rows were built from: the status, stashes, refs, worktrees,
/// submodules, LFS files and line counts.
type BuiltFrom = (
    Arc<WorktreeStatus>,
    Arc<[Stash]>,
    Option<Arc<Refs>>,
    Arc<[WorktreeEntry]>,
    (Arc<[Submodule]>, Option<LfsStatus>, Option<Arc<LineCounts>>),
);

impl SourceControl {
    pub fn new(
        root: PathBuf,
        repo: Entity<RepoStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows = Rows {
            rows: Vec::new(),
            owner: cx.weak_entity(),
            selected: None,
            staging: HashSet::new(),
            view: View::Changes,
        };
        let list = cx.new(|cx| ListState::new(rows, window, cx));
        let commit_box = cx.new(|cx| CommitBox::new(repo.clone(), window, cx));
        let branch_picker = cx.new(|cx| BranchPicker::new(repo.clone(), window, cx));
        let sync_buttons = cx.new(|cx| SyncButtons::new(repo.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&repo, window, |this, _, _: &RepoChanged, window, cx| {
                this.refresh(window, cx);
            }),
            // Drawing reads the line counts again.
            cx.subscribe(&repo, |this, _, _: &LinesMoved, cx| {
                if this.view == View::Changes {
                    cx.notify();
                }
            }),
            // Line counts arrive after the status, with a notify only. So do
            // errors and slow writes, which are read while drawing.
            cx.observe_in(&repo, window, |this, _, window, cx| {
                this.refresh(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &repo,
                window,
                |this, _, event: &WriteFinished, window, cx| {
                    // What git refused goes back to how it was.
                    if event.error.is_some() {
                        this.list.update(cx, |list, cx| {
                            list.delegate_mut().staging.clear();
                            cx.notify();
                        });
                    }
                    this.worktree_written(event, window, cx);
                },
            ),
            cx.subscribe_in(
                &branch_picker,
                window,
                |_, _, event: &BranchPickerEvent, _, cx| match event {
                    BranchPickerEvent::OpenFolder(path) => {
                        cx.emit(SourceControlEvent::OpenFolder(path.clone()));
                    }
                    BranchPickerEvent::AddWorktree(name) => {
                        cx.emit(SourceControlEvent::NewWorktree(Some(name.clone())));
                    }
                },
            ),
            cx.subscribe_in(&list, window, |this, _, event: &ListEvent, window, cx| {
                if let ListEvent::Confirm(ix) = event {
                    this.confirm(ix.row, window, cx);
                }
            }),
        ];
        let mut this = Self {
            root,
            repo,
            list,
            // A repo can have hundreds of tags: they wait to be opened.
            collapsed: HashSet::from([Group::Tags]),
            view: View::Changes,
            totals: (0, 0),
            base: None,
            commit_box,
            branch_picker,
            sync_buttons,
            built_from: None,
            confirm_discard: true,
            #[cfg(test)]
            asked: None,
            _subscriptions: subscriptions,
        };
        this.rebuild(window, cx);
        this
    }

    /// Sets whether discarding asks first (the confirm-discard setting).
    pub fn set_confirm_discard(&mut self, confirm: bool) {
        self.confirm_discard = confirm;
    }

    /// Whether the folder the panel was made for is in a Git repository.
    pub fn has_repo(&self, cx: &App) -> bool {
        self.repo.read(cx).info().is_some()
    }

    /// The commit box at the top of the panel, for tests.
    #[cfg(test)]
    pub fn commit_box(&self) -> &Entity<CommitBox> {
        &self.commit_box
    }

    /// The rows on show, for tests.
    #[cfg(test)]
    pub fn rows<'a>(&self, cx: &'a App) -> &'a [Row] {
        &self.list.read(cx).delegate().rows
    }

    /// Shows another tab.
    pub fn set_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        self.view = view;
        self.list.update(cx, |list, cx| {
            list.set_selected_index(None, window, cx);
        });
        self.rebuild(window, cx);
    }

    /// Rebuilds the rows if the store's status or stashes are new.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.repo.read(cx);
        let same = match (&self.built_from, store.status()) {
            (Some((status, stashes, refs, worktrees, (submodules, lfs, counts))), Some(now)) => {
                Arc::ptr_eq(status, now)
                    && Arc::ptr_eq(stashes, store.stashes())
                    && Arc::ptr_eq(worktrees, store.worktrees())
                    && Arc::ptr_eq(submodules, store.submodules())
                    && *lfs == store.lfs()
                    && match (counts, store.line_counts()) {
                        (Some(counts), Some(now)) => Arc::ptr_eq(counts, now),
                        (None, None) => true,
                        _ => false,
                    }
                    && match (refs, store.refs()) {
                        (Some(refs), Some(now)) => Arc::ptr_eq(refs, now),
                        (None, None) => true,
                        _ => false,
                    }
            }
            _ => false,
        };
        if !same {
            self.rebuild(window, cx);
        }
    }

    /// Reads the store's status and stashes into rows, keeping the selection
    /// on the same row when it is still there.
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.repo.read(cx);
        self.built_from = store.status().map(|status| {
            (
                status.clone(),
                store.stashes().clone(),
                store.refs().cloned(),
                store.worktrees().clone(),
                (
                    store.submodules().clone(),
                    store.lfs(),
                    store.line_counts().cloned(),
                ),
            )
        });
        self.totals = (
            store.status().map_or(0, |status| status.files.len()),
            store.stashes().len(),
        );
        let workdir = store.info().and_then(|info| info.workdir.clone());
        let base = workdir.map(|workdir| match &self.base {
            Some((known, base)) if *known == workdir => base.clone(),
            _ => {
                let base = repo_base(&workdir, &self.root);
                self.base = Some((workdir, base.clone()));
                base
            }
        });
        let rows = match (store.status(), base) {
            (Some(status), Some(base)) => {
                let tags = store.refs().map_or(&[][..], |refs| refs.tags.as_slice());
                rows(
                    status,
                    store.stashes(),
                    tags,
                    store.worktrees(),
                    Outside {
                        submodules: store.submodules(),
                        lfs: store.lfs(),
                        counts: store.line_counts().map(|counts| &**counts),
                    },
                    &base,
                    &self.collapsed,
                    unix_now(),
                )
            }
            _ => Vec::new(),
        };
        let view = self.view;
        let rows = in_view(rows, view);
        self.list.update(cx, |list, cx| {
            let selected = list
                .selected_index()
                .and_then(|ix| list.delegate().rows.get(ix.row))
                .map(Row::key);
            let keep = selected.and_then(|key| rows.iter().position(|row| row.key() == key));
            list.delegate_mut().rows = rows;
            list.delegate_mut().staging.clear();
            list.delegate_mut().view = view;
            list.set_selected_index(keep.map(IndexPath::new), window, cx);
            cx.notify();
        });
        cx.notify();
    }
}
