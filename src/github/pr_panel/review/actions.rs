//! Actions on the pull request itself: draft state, branch updates,
//! checkout, and the buttons for them.

use forge::PrState;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Window};

use super::super::{PullRequestPanel, Read};
use crate::git::repo_store::GitWrite;
use crate::github::panel::Need;
use crate::github::tools::Host as _;
use crate::github::write;
use crate::ui::{self, Button};

impl PullRequestPanel {
    // The pull request ------------------------------------------------------------

    pub(super) fn set_draft(&mut self, draft: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            if draft {
                "Converting to a draft…"
            } else {
                "Marking ready…"
            },
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.set_draft(repo, number, draft),
            move |this, (), window, cx| {
                this.landed(
                    if draft {
                        "Converted to a draft"
                    } else {
                        "Ready for review"
                    },
                    false,
                    window,
                    cx,
                );
            },
        );
    }

    pub(in crate::github::pr_panel) fn update_branch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(head) = self.read.as_ref().map(|read| read.pull.head_sha.clone()) else {
            return;
        };
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Updating the branch…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.update_branch(repo, number, &head),
            |this, (), window, cx| {
                this.landed(
                    "Updating the branch: GitHub merges the base in shortly",
                    false,
                    window,
                    cx,
                );
            },
        );
    }

    pub(super) fn delete_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.read.as_ref().map(|read| read.pull.head_branch.clone()) else {
            return;
        };
        let store = self.store.clone();
        let done = format!("Deleted {branch} on GitHub");
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Deleting the branch…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.delete_branch(repo, &branch),
            move |this, (), window, cx| this.landed(&done, false, window, cx),
        );
    }

    /// Fetches the head and checks it out locally, through the repo's
    /// write queue; the tab hears back in [`Self::checkout_finished`].
    pub(super) fn checkout(&mut self, worktree: bool, cx: &mut Context<Self>) {
        let Some(read) = &self.read else {
            return;
        };
        let store = self.store.read(cx);
        let (Some((remote, _)), Some(workdir)) = (store.remote().cloned(), store.workdir(cx))
        else {
            self.writes
                .set_error("This repo has no GitHub remote to fetch the pull request from");
            cx.notify();
            return;
        };
        let fork = read.pull.head.contains(':');
        let mut checkout = git::PullCheckout {
            number: self.number,
            remote,
            branch: (!fork).then(|| read.pull.head_branch.clone()),
            worktree: None,
        };
        let folder = worktree.then(|| {
            // Named after the repo's main folder, also from one of its
            // worktrees.
            let main = store
                .repo_store()
                .read(cx)
                .worktrees()
                .iter()
                .find(|worktree| worktree.is_main)
                .and_then(|worktree| worktree.path.clone())
                .unwrap_or(workdir);
            crate::worktrees::folder_for(&main, &checkout.local_branch(), cx)
        });
        let repo_store = store.repo_store().clone();
        cx.spawn(async move |_, cx| {
            if let Some(folder) = folder {
                checkout.worktree = Some(folder.await);
            }
            repo_store.update(cx, |repo, cx| {
                repo.write(GitWrite::CheckoutPull(checkout), cx)
            });
        })
        .detach();
        self.writes
            .set_done(format!("Checking out #{}…", self.number));
        cx.notify();
    }

    pub(in crate::github::pr_panel) fn checkout_finished(
        &mut self,
        finished: &crate::git::repo_store::WriteFinished,
        cx: &mut Context<Self>,
    ) {
        let GitWrite::CheckoutPull(checkout) = &finished.write else {
            return;
        };
        if checkout.number != self.number {
            return;
        }
        match (&finished.error, &finished.note) {
            (Some(error), _) => self.writes.set_error(error.clone()),
            (None, Some(note)) => self.writes.set_done(note.clone()),
            (None, None) => self.writes.set_done("Checked out"),
        }
        cx.notify();
    }

    /// What the header offers: checking it out, marking it ready, merging
    /// it once nothing is missing, and the rest under More.
    pub(in crate::github::pr_panel) fn actions(
        &self,
        read: &Read,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let pull = &read.pull;
        if pull.state != PrState::Open {
            return Vec::new();
        }
        let store = self.store.read(cx);
        let can_push = store.can_push();
        let own = store.login(cx).as_deref() == Some(pull.author.as_str());
        let local = store.workdir(cx).is_some() && store.remote().is_some();
        let busy = self.writes.busy();
        let mut buttons: Vec<AnyElement> = Vec::new();
        if local {
            let weak = cx.weak_entity();
            buttons.push(
                Button::new("pr-checkout")
                    .label("Check out")
                    .icon(Lucide::GitBranch)
                    .small()
                    .dropdown_menu(move |menu, _, _| {
                        let (here, tree) = (weak.clone(), weak.clone());
                        menu.item(
                            PopupMenuItem::new("Check out here").on_click(move |_, _, cx| {
                                here.update(cx, |this, cx| this.checkout(false, cx)).ok();
                            }),
                        )
                        .item(
                            PopupMenuItem::new("Check out in a new worktree").on_click(
                                move |_, _, cx| {
                                    tree.update(cx, |this, cx| this.checkout(true, cx)).ok();
                                },
                            ),
                        )
                    })
                    .into_any_element(),
            );
        }
        if (can_push || own) && pull.draft {
            buttons.push(
                Button::new("pr-ready")
                    .label("Ready for review")
                    .icon(Lucide::GitPullRequestArrow)
                    .small()
                    .disabled(busy)
                    .loading(self.writes.doing("Marking ready…"))
                    .on_click(cx.listener(|this, _, window, cx| this.set_draft(false, window, cx)))
                    .into_any_element(),
            );
        }
        if can_push && Self::ready_to_merge(read) {
            buttons.push(self.merge_button("pr-merge-now", read, true, cx));
        }
        if can_push || own {
            let weak = cx.weak_entity();
            let draft = pull.draft;
            buttons.push(
                ui::icon_menu_button("pr-more", Lucide::Ellipsis, "More", cx)
                    .disabled(busy)
                    .dropdown_menu(move |menu, _, _| {
                        let (update, to_draft) = (weak.clone(), weak.clone());
                        menu.item(
                            PopupMenuItem::new("Update branch from the base")
                                .disabled(!can_push)
                                .on_click(move |_, window, cx| {
                                    update
                                        .update(cx, |this, cx| this.update_branch(window, cx))
                                        .ok();
                                }),
                        )
                        .item(
                            PopupMenuItem::new("Convert to draft")
                                .disabled(draft)
                                .on_click(move |_, window, cx| {
                                    to_draft
                                        .update(cx, |this, cx| this.set_draft(true, window, cx))
                                        .ok();
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }
        buttons
    }

    /// Deletes the head branch once the pull request is over.
    pub(in crate::github::pr_panel) fn delete_branch_button(
        &self,
        read: &Read,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let pull = &read.pull;
        let fork = pull.head.contains(':');
        if !self.store.read(cx).can_push()
            || fork
            || read.head_gone
            || !read.pull_landed
            || pull.state == PrState::Open
        {
            return None;
        }
        let (weak, branch) = (cx.weak_entity(), pull.head_branch.clone());
        Some(
            Button::new("pr-delete-branch")
                .label("Delete branch")
                .icon(Lucide::Trash)
                .small()
                .disabled(self.writes.busy())
                .loading(self.writes.doing("Deleting the branch…"))
                .on_click(move |_, window, cx| {
                    let weak = weak.clone();
                    ui::confirm(
                        window,
                        cx,
                        format!("Delete {branch} on GitHub?"),
                        "The branch goes from the GitHub repo; local branches stay.",
                        "Delete",
                        true,
                        move |window, cx| {
                            weak.update(cx, |this, cx| this.delete_branch(window, cx))
                                .ok();
                        },
                    );
                })
                .into_any_element(),
        )
    }
}
