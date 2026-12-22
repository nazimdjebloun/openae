//! What the tests drive and read on the buttons.

use git::PullHow;
use gpui_kit::{Context, Window};

use super::{Prompt, SyncButtons};

impl SyncButtons {
    pub fn asked(&self) -> Option<&Prompt> {
        self.asked.as_ref()
    }

    /// Says yes to the question asked.
    pub fn accept(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.asked.take() {
            self.repo.update(cx, |repo, cx| {
                repo.sync(prompt.then, cx);
            });
        }
    }

    pub fn click_fetch(&mut self, cx: &mut Context<Self>) {
        self.fetch(cx);
    }

    pub fn click_pull(&mut self, how: PullHow, cx: &mut Context<Self>) {
        self.pull(how, cx);
    }

    pub fn click_push(&mut self, cx: &mut Context<Self>) {
        self.push(cx);
    }

    pub fn click_force_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.force_push(window, cx);
    }
}
