//! What a commit's detail offers to do with it: cherry-pick it onto the
//! current branch, revert it, rebase the commits after it, and bisect.
//!
//! Each asks first, saying what will happen, then goes to the store as a
//! [`GitWrite`]. A conflict leaves the operation in progress; Source
//! Control's banner continues or aborts it.

use crate::ui::Button;
use git::{BisectVerdict, BisectWrite, CommitDetail, CommitId, Head, Operation, PickWrite};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::{App, Context, IntoElement, Window};

use super::{HistoryEvent, HistoryPanel};
use crate::git::repo_store::GitWrite;
use crate::ui;

/// What the actions menu needs to know about the repo.
#[derive(Clone)]
struct Where {
    /// The branch checked out, or `None` when detached.
    branch: Option<String>,
    /// The commit `HEAD` is at.
    head: Option<CommitId>,
    bisecting: bool,
    /// Something is already in progress (a merge, a rebase…).
    busy: bool,
}

impl HistoryPanel {
    fn where_now(&self, cx: &App) -> Where {
        let info = self.repo.read(cx).info().cloned();
        let (branch, head) = match info.as_ref().map(|info| &info.head) {
            Some(Head::Branch { name, commit, .. }) => (Some(name.clone()), Some(*commit)),
            Some(Head::Detached { commit }) => (None, Some(*commit)),
            _ => (None, None),
        };
        let operation = info.and_then(|info| info.operation);
        Where {
            branch,
            head,
            bisecting: operation == Some(Operation::Bisect),
            busy: operation.is_some_and(|operation| operation != Operation::Bisect),
        }
    }

    /// The selected commit's actions, in a menu.
    pub(super) fn commit_actions(
        &self,
        commit: &CommitDetail,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let here = self.where_now(cx);
        let id = commit.summary.id;
        let merge = commit.summary.is_merge();
        let is_head = here.head == Some(id);
        let this = cx.weak_entity();
        Button::new("history-commit-actions")
            .label("Actions")
            .icon(Lucide::ChevronDown)
            .ghost()
            .xsmall()
            .dropdown_menu(move |mut menu, _, _| {
                let item = |label: &'static str,
                            run: fn(
                    &mut HistoryPanel,
                    CommitId,
                    bool,
                    &mut Window,
                    &mut Context<HistoryPanel>,
                )| {
                    let this = this.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| run(this, id, merge, window, cx))
                            .ok();
                    })
                };
                if !here.busy && !here.bisecting {
                    if !is_head {
                        menu = menu.item(item(
                            "Cherry-pick onto the current branch…",
                            |this, id, merge, window, cx| this.pick(id, merge, false, window, cx),
                        ));
                    }
                    menu = menu.item(item(
                        "Revert this commit…",
                        |this, id, merge, window, cx| this.pick(id, merge, true, window, cx),
                    ));
                    if !is_head && here.branch.is_some() {
                        menu = menu.item(item(
                            "Rebase the commits after this…",
                            |_, id, _, _, cx| {
                                cx.emit(HistoryEvent::Rebase(id));
                            },
                        ));
                    }
                    if !is_head {
                        menu = menu.separator().item(item(
                            "Bisect: this commit is good, HEAD is bad…",
                            |this, id, _, window, cx| this.start_bisect(id, window, cx),
                        ));
                    }
                }
                if here.bisecting {
                    for (label, verdict) in [
                        ("Bisect: mark this commit good", BisectVerdict::Good),
                        ("Bisect: mark this commit bad", BisectVerdict::Bad),
                        ("Bisect: skip this commit", BisectVerdict::Skip),
                    ] {
                        let this = this.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.mark_bisect(id, verdict, cx))
                                .ok();
                        }));
                    }
                }
                if here.busy {
                    menu = menu.item(
                        PopupMenuItem::new("Finish or abort the operation in Source Control first")
                            .disabled(true),
                    );
                }
                menu
            })
    }

    fn write(&mut self, write: GitWrite, cx: &mut Context<Self>) {
        self.repo.update(cx, |repo, cx| repo.write(write, cx));
    }

    /// Cherry-picks (or reverts) `id`, asking first.
    fn pick(
        &mut self,
        id: CommitId,
        merge: bool,
        revert: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.where_now(cx);
        let onto = here
            .branch
            .unwrap_or_else(|| "the detached HEAD".to_owned());
        let commit = id.hex();
        let mainline = merge.then_some(1);
        let short = id.short();
        let (title, body, ok, write) = if revert {
            (
                format!("Revert {short}?"),
                format!(
                    "A new commit on {onto} undoes what {short} changed{}. A conflict stops it \
                     half done, to resolve or abort in Source Control.",
                    if merge {
                        ", going back to its first parent's side"
                    } else {
                        ""
                    }
                ),
                "Revert",
                GitWrite::Pick(PickWrite::Revert { commit, mainline }),
            )
        } else {
            (
                format!("Cherry-pick {short} onto {onto}?"),
                format!(
                    "Its change is applied on top of {onto} and committed with its message{}. \
                     A conflict stops it half done, to resolve or abort in Source Control.",
                    if merge {
                        " (as the change against its first parent)"
                    } else {
                        ""
                    }
                ),
                "Cherry-pick",
                GitWrite::Pick(PickWrite::CherryPick { commit, mainline }),
            )
        };
        let this = cx.weak_entity();
        ui::confirm(window, cx, title, body, ok, false, move |_, cx| {
            let write = write.clone();
            this.update(cx, |this, cx| this.write(write, cx)).ok();
        });
    }

    /// Starts a bisect between `good` and `HEAD`, asking first.
    fn start_bisect(&mut self, good: CommitId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(head) = self.where_now(cx).head else {
            return;
        };
        let write = GitWrite::Bisect(BisectWrite::Start {
            bad: head.hex(),
            good: good.hex(),
        });
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Start a bisect?",
            format!(
                "Git checks out the commit halfway between {} (good) and {} (bad). Test it, \
                 then mark it Good or Bad in Source Control; git halves the range each time \
                 until it finds the first bad commit. End puts HEAD back.",
                good.short(),
                head.short()
            ),
            "Start bisect",
            false,
            move |_, cx| {
                let write = write.clone();
                this.update(cx, |this, cx| this.write(write, cx)).ok();
            },
        );
    }

    fn mark_bisect(&mut self, id: CommitId, verdict: BisectVerdict, cx: &mut Context<Self>) {
        self.write(
            GitWrite::Bisect(BisectWrite::Mark {
                commit: Some(id.hex()),
                verdict,
            }),
            cx,
        );
    }
}
