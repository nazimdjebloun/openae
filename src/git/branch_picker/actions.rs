//! What a pick does: switch, create, rename or delete through the store,
//! and the question asked when git refuses for a reason the user can fix.

use git::{BranchWrite, SwitchTo, SyncWrite, is_blocked_by_changes, is_unmerged};
use gpui_kit::component::IndexPath;
use gpui_kit::{Context, Window};

use super::list::Row;
use super::{BranchPicker, Mode, Prompt};
use crate::git::repo_store::{GitWrite, WriteFinished};
use crate::ui;

impl BranchPicker {
    fn write(&self, write: BranchWrite, cx: &mut Context<Self>) {
        self.repo
            .update(cx, |repo, cx| repo.write(GitWrite::Branch(write), cx));
    }

    /// Enter or a click on `row`.
    pub(super) fn choose(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let write = match row {
            Row::Create {
                name,
                problem: None,
            } => BranchWrite::Create {
                name,
                start: None,
                switch: true,
            },
            Row::Rename {
                from,
                to,
                problem: None,
            } => BranchWrite::Rename { from, to },
            Row::Local { current: true, .. } => return self.close(cx),
            Row::Local { name, .. } => BranchWrite::Switch {
                to: SwitchTo::Local(name),
                stash: false,
            },
            Row::Remote { full } => {
                let to = SwitchTo::Remote(full);
                let local = to.local_name().to_owned();
                let has_local = self.list.read(cx).delegate().has_local(&local);
                BranchWrite::Switch {
                    to: if has_local {
                        SwitchTo::Local(local)
                    } else {
                        to
                    },
                    stash: false,
                }
            }
            // A name git won't take: nothing to do until it changes.
            Row::Create { .. } | Row::Rename { .. } | Row::Heading(_) => return,
        };
        self.write(write, cx);
        self.close(cx);
    }

    /// The filter becomes `name`'s new name.
    pub(super) fn start_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().mode = Mode::Rename(name.to_owned());
            list.set_query(name, window, cx);
            list.delegate_mut().rebuild();
            list.set_selected_index(Some(IndexPath::new(0)), window, cx);
            list.focus(window, cx);
        });
        cx.notify();
    }

    /// Asks, then deletes `name` (merged or not: one mental model, and a
    /// misclicked trash icon never silently drops a branch). An unmerged
    /// branch is refused by git and asked about again, with force.
    pub(super) fn delete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = Prompt {
            title: format!("Delete {name}?").into(),
            body: format!(
                "The branch pointer is removed. Commits that are only on \
                 {name} stay reachable through the reflog for a while, but \
                 nothing else points at them."
            )
            .into(),
            ok: "Delete".into(),
            danger: false,
            write: GitWrite::Branch(BranchWrite::Delete {
                name: name.to_owned(),
                force: false,
            }),
        };
        self.ask(prompt, window, cx);
        self.close(cx);
    }

    /// Turns a switch refused for local changes, or a delete refused for
    /// unmerged commits, into a question.
    pub(super) fn write_finished(
        &mut self,
        finished: &WriteFinished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (GitWrite::Branch(write), Some(error)) = (&finished.write, &finished.error) else {
            return;
        };
        if let (BranchWrite::Switch { to, .. }, Some(path)) = (write, checked_out_at(error)) {
            // The branch is another worktree's: going there is the switch.
            let name = to.local_name().to_owned();
            self.repo
                .update(cx, |repo, cx| repo.dismiss_write_error(cx));
            let picker = cx.weak_entity();
            ui::confirm(
                window,
                cx,
                format!("{name} is open in another worktree"),
                format!(
                    "A branch can be checked out in one worktree at a time, and {name} is at {}. Open that worktree here?",
                    path.display()
                ),
                "Open worktree",
                false,
                move |_, cx| {
                    picker
                        .update(cx, |_, cx| {
                            cx.emit(super::BranchPickerEvent::OpenFolder(path.clone()));
                        })
                        .ok();
                },
            );
            return;
        }
        let prompt = match write {
            BranchWrite::Switch { to, stash: false } if is_blocked_by_changes(error) => {
                let name = to.local_name();
                Prompt {
                    title: format!("Stash your changes and switch to {name}?").into(),
                    body: "Switching would overwrite uncommitted changes. openAE can stash \
                           them first: they stay under Stashes, to apply again later."
                        .into(),
                    ok: "Stash and switch".into(),
                    danger: false,
                    write: GitWrite::Branch(BranchWrite::Switch {
                        to: to.clone(),
                        stash: true,
                    }),
                }
            }
            BranchWrite::Delete { name, force: false } if is_unmerged(error) => Prompt {
                title: format!("Delete {name} anyway?").into(),
                body: format!(
                    "{name} has commits no other branch has. Deleting it loses them, \
                     though git keeps them in its reflog for a while."
                )
                .into(),
                ok: "Delete".into(),
                danger: true,
                write: GitWrite::Branch(BranchWrite::Delete {
                    name: name.clone(),
                    force: true,
                }),
            },
            _ => return,
        };
        // The question says it better than git's message.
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
            let write = prompt.write.clone();
            crate::ui::confirm(
                window,
                cx,
                prompt.title.clone(),
                prompt.body.clone(),
                prompt.ok.clone(),
                prompt.danger,
                move |_, cx| {
                    repo.update(cx, |repo, cx| repo.write(write.clone(), cx))
                        .ok();
                },
            );
        }
    }
}

impl BranchPicker {
    /// Asks which remote branch `name` should track; an empty answer stops
    /// it tracking one.
    pub(super) fn set_upstream(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.repo.read(cx);
        let refs = store.refs();
        let current = refs
            .and_then(|refs| refs.branches.iter().find(|branch| branch.name == name))
            .and_then(|branch| branch.upstream.as_ref())
            .map(|upstream| upstream.name.clone());
        let guess = current.clone().unwrap_or_else(|| {
            let remote = store
                .info()
                .and_then(|info| {
                    info.remotes
                        .iter()
                        .find(|remote| remote.name == "origin")
                        .or_else(|| info.remotes.first())
                })
                .map_or_else(|| "origin".to_owned(), |remote| remote.name.clone());
            format!("{remote}/{name}")
        });
        self.close(cx);
        let (repo, name) = (self.repo.downgrade(), name.to_owned());
        ui::text_prompt(
            window,
            cx,
            format!("Upstream of {name}"),
            "Set upstream",
            vec![
                ui::PromptField::new("Remote branch (empty to stop tracking)")
                    .placeholder("origin/main")
                    .value(guess)
                    .optional(),
            ],
            move |values, _, cx| {
                let upstream = values.into_iter().next().filter(|value| !value.is_empty());
                let write = BranchWrite::SetUpstream {
                    name: name.clone(),
                    upstream,
                };
                repo.update(cx, |repo, cx| repo.write(GitWrite::Branch(write), cx))
                    .ok();
            },
        );
    }

    /// Asks, then deletes the remote branch `full` (`origin/feature`) on its
    /// remote. A local branch of the same name stays.
    pub(super) fn delete_remote(
        &mut self,
        full: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((remote, name)) = self.repo.read(cx).refs().and_then(|refs| {
            refs.remote_branches
                .iter()
                .find(|branch| format!("{}/{}", branch.remote, branch.name) == full)
                .map(|branch| (branch.remote.clone(), branch.name.clone()))
        }) else {
            return;
        };
        self.close(cx);
        let repo = self.repo.downgrade();
        ui::confirm(
            window,
            cx,
            format!("Delete {name} on {remote}?"),
            format!(
                "This deletes the branch {name} on {remote} for everyone who uses it. Your \
                 local branches stay as they are."
            ),
            "Delete on remote",
            true,
            move |_, cx| {
                let write = SyncWrite::DeleteRemote {
                    remote: remote.clone(),
                    name: name.clone(),
                    tag: false,
                };
                repo.update(cx, |repo, cx| {
                    repo.sync(write, cx);
                })
                .ok();
            },
        );
    }
}

/// The folder git says a branch is already checked out in, from its
/// refusal: `'main' is already used by worktree at 'C:/src/app-main'` (or,
/// from older git, `is already checked out at '…'`).
fn checked_out_at(error: &str) -> Option<std::path::PathBuf> {
    let at = [
        "already used by worktree at '",
        "is already checked out at '",
    ]
    .iter()
    .find_map(|needle| error.find(needle).map(|start| start + needle.len()))?;
    let rest = &error[at..];
    let end = rest.find('\'')?;
    Some(std::path::PathBuf::from(&rest[..end]))
}

impl BranchPicker {
    /// Asks the panel to add a worktree for `name`.
    pub(super) fn new_worktree(&mut self, name: &str, cx: &mut Context<Self>) {
        self.close(cx);
        cx.emit(super::BranchPickerEvent::AddWorktree(name.to_owned()));
    }
}
