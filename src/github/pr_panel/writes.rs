//! What the tab sends GitHub: comments, reviews, the merge, open or closed.

use forge::ReviewVerdict;
use gpui_kit::{App, Context, Window};

use super::PullRequestPanel;
use crate::github::panel::Need;
use crate::github::tools::Host as _;
use crate::github::write;

impl PullRequestPanel {
    pub(super) fn reply_text(&self, cx: &App) -> String {
        self.reply.read(cx).value().trim().to_owned()
    }

    /// After a write that changes what the tab shows: clear the box when it
    /// was sent, and read again.
    pub(super) fn landed(
        &mut self,
        done: &str,
        clear: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if clear {
            self.reply
                .update(cx, |reply, cx| reply.set_value("", window, cx));
        }
        self.writes.set_done(done.to_owned());
        self.refresh(cx);
        write::again_soon(cx, Self::refresh);
    }

    pub(super) fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.reply_text(cx);
        if body.is_empty() {
            return;
        }
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Commenting…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.add_comment(repo, number, &body),
            |this, _, window, cx| this.landed("Commented", true, window, cx),
        );
    }

    pub(super) fn review(
        &mut self,
        verdict: ReviewVerdict,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = self.reply_text(cx);
        let (number, store) = (self.number, self.store.clone());
        let done = match verdict {
            ReviewVerdict::Approve => "Approved",
            ReviewVerdict::RequestChanges => "Asked for changes",
            ReviewVerdict::Comment => "Reviewed",
        };
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Sending the review…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.submit_review(repo, number, verdict, &body),
            move |this, _, window, cx| this.landed(done, true, window, cx),
        );
    }

    pub(super) fn merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(head) = self.read.as_ref().map(|read| read.pull.head_sha.clone()) else {
            return;
        };
        let (number, store, method) = (self.number, self.store.clone(), self.merge_method);
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Merging…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.merge_pull_request(repo, number, method, &head),
            |this, _, window, cx| this.landed("Merged", false, window, cx),
        );
    }

    pub(super) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            if open { "Reopening…" } else { "Closing…" },
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.set_pull_open(repo, number, open),
            move |this, _, window, cx| {
                this.landed(if open { "Reopened" } else { "Closed" }, false, window, cx);
            },
        );
    }
}
