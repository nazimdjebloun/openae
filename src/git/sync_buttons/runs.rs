//! Running fetch, pull and push through the store, and turning a refusal
//! the user can act on into a question.

use git::{PullHow, SyncProblem, SyncWrite};
use gpui_kit::{Context, Window};

use super::{OnBranch, Prompt, SyncButtons};
use crate::git::repo_store::SyncFinished;

impl SyncButtons {
    fn run(&mut self, write: SyncWrite, cx: &mut Context<Self>) {
        self.repo.update(cx, |repo, cx| {
            repo.sync(write, cx);
        });
    }

    pub(super) fn fetch(&mut self, cx: &mut Context<Self>) {
        self.run(SyncWrite::Fetch { background: false }, cx);
    }

    pub(super) fn pull(&mut self, how: PullHow, cx: &mut Context<Self>) {
        self.run(
            SyncWrite::Pull {
                how,
                autostash: false,
            },
            cx,
        );
    }

    pub(super) fn push(&mut self, cx: &mut Context<Self>) {
        let publish_to = match self.on_branch(cx) {
            Some(OnBranch { upstream: None, .. }) => self.publish_remote(cx),
            _ => None,
        };
        self.run(
            SyncWrite::Push {
                publish_to,
                force: false,
            },
            cx,
        );
    }

    pub(super) fn force_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OnBranch {
            name,
            upstream: Some(upstream),
        }) = self.on_branch(cx)
        else {
            return;
        };
        let target = upstream.name;
        self.ask(
            Prompt {
                title: format!("Force push {name} to {target}?").into(),
                body: format!(
                    "This replaces {target} with {name}. Commits on {target} that {name} \
                     doesn't have are lost there. It stops if {target} has commits you \
                     haven't pulled."
                )
                .into(),
                ok: "Force push".into(),
                danger: true,
                then: SyncWrite::Push {
                    publish_to: None,
                    force: true,
                },
            },
            window,
            cx,
        );
    }

    /// Asks how to go on after git refused, when the user can choose.
    pub(super) fn sync_finished(
        &mut self,
        event: &SyncFinished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(problem) = event.problem() else {
            return;
        };
        let Some(OnBranch { name, upstream }) = self.on_branch(cx) else {
            return;
        };
        let upstream = upstream.map_or_else(|| "the remote branch".to_owned(), |up| up.name);
        let prompt = match (&event.write, problem) {
            (SyncWrite::Push { force: false, .. }, SyncProblem::Rejected) => Prompt {
                title: format!("{upstream} has commits {name} doesn't").into(),
                body: format!(
                    "Someone pushed to {upstream} since you last pulled. Pull their commits \
                     first, then push again."
                )
                .into(),
                ok: "Pull".into(),
                danger: false,
                then: SyncWrite::Pull {
                    how: PullHow::Config,
                    autostash: false,
                },
            },
            (SyncWrite::Pull { autostash, .. }, SyncProblem::Diverged) => Prompt {
                title: format!("{name} and {upstream} have both moved").into(),
                body: format!(
                    "Merge {upstream}'s commits into {name}? To replay {name}'s commits on \
                     top of them instead, choose Pull with rebase from the menu."
                )
                .into(),
                ok: "Merge".into(),
                danger: false,
                then: SyncWrite::Pull {
                    how: PullHow::Merge,
                    autostash: *autostash,
                },
            },
            (
                SyncWrite::Pull {
                    how,
                    autostash: false,
                },
                SyncProblem::LocalChanges,
            ) => Prompt {
                title: "Stash your changes and pull?".into(),
                body: "Pulling would overwrite some of your changes. They can be stashed, \
                       then put back once the pull is done."
                    .into(),
                ok: "Stash and pull".into(),
                danger: false,
                then: SyncWrite::Pull {
                    how: *how,
                    autostash: true,
                },
            },
            _ => return,
        };
        // The question says it all; the panel's error line would repeat it.
        self.repo
            .update(cx, |repo, cx| repo.dismiss_write_error(cx));
        self.ask(prompt, window, cx);
    }

    fn ask(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            let _ = (window, cx);
            self.asked = Some(prompt);
        }
        #[cfg(not(test))]
        {
            let repo = self.repo.downgrade();
            let then = prompt.then.clone();
            crate::ui::confirm(
                window,
                cx,
                prompt.title.clone(),
                prompt.body.clone(),
                prompt.ok.clone(),
                prompt.danger,
                move |_, cx| {
                    repo.update(cx, |repo, cx| {
                        repo.sync(then.clone(), cx);
                    })
                    .ok();
                },
            );
        }
    }
}
