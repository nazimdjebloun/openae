//! Fetch, pull and push, on the Source Control panel's branch line.
//!
//! At rest: fetch, pull (with how many commits are behind) and push (how
//! many are ahead), or Publish for a branch with no upstream, plus a menu
//! for the explicit choices (merge or rebase, force push). While one runs:
//! what git is doing and how far along, with Cancel where that is safe.
//!
//! When git refuses for a reason the user can act on, it asks: a rejected
//! push offers to pull first, a pull over local changes offers to stash
//! them, and diverged branches offer a merge (or a rebase from the menu).
//! A force push always asks, and is lease-protected (`git::sync`).
//!
//! It also owns the window's [`AutoFetch`].

use git::{Head, Remote, SyncWrite, Upstream};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::h_flex;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window,
};

use crate::git::auto_fetch::AutoFetch;
use crate::git::repo_store::{RepoStore, SyncFinished, SyncRun};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::{self, color, size, space, text};

mod runs;
#[cfg(test)]
mod testing;
mod view;

/// A question asked before running `then`.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub title: SharedString,
    pub body: SharedString,
    pub ok: SharedString,
    /// The answer can lose work (on the remote): a red button.
    pub danger: bool,
    pub then: SyncWrite,
}

pub struct SyncButtons {
    repo: Entity<RepoStore>,
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "kept alive here; it runs by itself")
    )]
    auto_fetch: Entity<AutoFetch>,
    /// The question the last action asked, kept for tests to answer.
    #[cfg(test)]
    asked: Option<Prompt>,
    _subscriptions: [Subscription; 2],
}

/// The current branch, with its upstream if it has one.
struct OnBranch {
    name: String,
    upstream: Option<Upstream>,
}

impl SyncButtons {
    pub fn new(repo: Entity<RepoStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let auto_fetch = cx.new(|cx| AutoFetch::new(repo.clone(), cx));
        let subscriptions = [
            cx.observe(&repo, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &repo,
                window,
                |this, _, event: &SyncFinished, window, cx| {
                    this.sync_finished(event, window, cx);
                },
            ),
        ];
        Self {
            repo,
            auto_fetch,
            #[cfg(test)]
            asked: None,
            _subscriptions: subscriptions,
        }
    }

    /// The window's auto-fetch, for whatever else learns that a remote may
    /// have moved (a relay, later).
    #[cfg(test)]
    pub fn auto_fetch(&self) -> &Entity<AutoFetch> {
        &self.auto_fetch
    }

    fn on_branch(&self, cx: &App) -> Option<OnBranch> {
        let store = self.repo.read(cx);
        let Some(Head::Branch { name, .. }) = store.info().map(|info| &info.head) else {
            return None;
        };
        let upstream = store
            .refs()
            .and_then(|refs| refs.head_branch())
            .and_then(|branch| branch.upstream.clone());
        Some(OnBranch {
            name: name.clone(),
            upstream,
        })
    }

    fn remotes<'a>(&self, cx: &'a App) -> &'a [Remote] {
        self.repo
            .read(cx)
            .info()
            .map_or(&[], |info| info.remotes.as_slice())
    }

    /// Where Publish pushes a branch with no upstream: `origin`, else the
    /// first remote.
    fn publish_remote(&self, cx: &App) -> Option<String> {
        let remotes = self.remotes(cx);
        remotes
            .iter()
            .find(|remote| remote.name == "origin")
            .or_else(|| remotes.first())
            .map(|remote| remote.name.clone())
    }

    fn running(&self, run: &SyncRun, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let verb = match (&run.write, run.waiting) {
            (_, true) => "Waiting to pull",
            (SyncWrite::Fetch { .. }, _) => "Fetching",
            (SyncWrite::Pull { .. }, _) => "Pulling",
            (SyncWrite::Push { .. } | SyncWrite::PushTags { .. }, _) => "Pushing",
            (SyncWrite::DeleteRemote { .. }, _) => "Deleting on the remote",
        };
        let label = match run.progress.as_ref().and_then(|step| step.percent) {
            Some(percent) => format!("{verb} {percent}%"),
            None => format!("{verb}…"),
        };
        let phase: Option<SharedString> = run.progress.as_ref().map(|step| match step.percent {
            Some(percent) => format!("{} {percent}%", step.phase).into(),
            None => step.phase.clone().into(),
        });
        h_flex()
            .id("sync-running")
            .flex_shrink_0()
            .gap(space::s1())
            .items_center()
            .text_size(text::xs())
            .text_color(color::text_secondary())
            .child(glyph(
                "sync-spin",
                Glyph::Spin,
                size::icon_sm().into(),
                color::text_secondary(),
            ))
            .child(label)
            .when_some(phase, |this, phase| {
                this.tooltip(move |window, cx| Tooltip::new(phase.clone()).build(window, cx))
            })
            .when(run.can_cancel() || run.waiting, |this| {
                this.child(
                    ui::icon_button("sync-cancel", Lucide::X, "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.repo.update(cx, |repo, cx| repo.cancel_sync(cx));
                        },
                    )),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
