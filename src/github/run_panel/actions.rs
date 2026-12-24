//! What the run's buttons do: rerun and cancel writes, and artifact downloads.

use std::path::PathBuf;

use crate::ui::Button;
use forge::{CheckState, RunStatus, WorkflowRun};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Window};

use super::super::panel::Need;
use super::super::write::{self, Writes};
use crate::ui;

use super::RunPanel;
impl RunPanel {
    // Writes ------------------------------------------------------------------

    pub(super) fn writes(this: &mut Self) -> &mut Writes {
        &mut this.writes
    }

    /// After a re-run or cancel: logs and open steps belong to the old
    /// attempt, so start over and read again.
    pub(super) fn restarted(&mut self, done: &str, cx: &mut Context<Self>) {
        // The old attempt's reads and extras are stale; stop them before
        // asking for the new attempt.
        self.reads.stop();
        self.extras.stop();
        self.artifacts_out = false;
        self.annotating.clear();
        self.follow = None;
        if let Some(read) = &mut self.read {
            read.jobs.clear();
            read.jobs_loaded = false;
            read.annotations.clear();
        }
        self.artifacts.clear();
        self.logs.clear();
        self.log_failures.clear();
        self.annotated.clear();
        self.open_steps.fold_all();
        self.touched.clear();
        self.all_annotations = false;
        self.writes.set_done(done.to_owned());
        self.refresh(cx);
    }

    pub(super) fn rerun(&mut self, failed_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Asks first, like stopping does: a re-run spends CI minutes.
        let this = cx.weak_entity();
        let (title, body) = if failed_only {
            (
                "Re-run failed jobs?",
                "Only the failed jobs run again; the rest keep their results.",
            )
        } else {
            (
                "Re-run this run?",
                "Every job runs again from the start, as a new attempt.",
            )
        };
        ui::confirm(
            window,
            cx,
            title,
            body,
            "Re-run",
            false,
            move |window, cx| {
                this.update(cx, |this, cx| this.rerun_now(failed_only, window, cx))
                    .ok();
            },
        );
    }

    pub(super) fn rerun_now(
        &mut self,
        failed_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, store) = (self.id, self.store.clone());
        write::start(
            self,
            Self::writes,
            &store,
            "Starting the run again…",
            Need::Actions,
            window,
            cx,
            move |forge, repo| forge.rerun(repo, id, failed_only),
            move |this, _, _, cx| {
                let done = if failed_only {
                    "Failed jobs started again"
                } else {
                    "Run started again"
                };
                this.restarted(done, cx);
            },
        );
    }

    pub(super) fn rerun_job(&mut self, job: u64, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .read
            .as_ref()
            .and_then(|read| read.jobs.iter().find(|known| known.id == job))
            .map(|known| known.name.clone())
            .unwrap_or_else(|| "This job".to_owned());
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Re-run this job?",
            format!("\"{name}\" runs again from the start."),
            "Re-run job",
            false,
            move |window, cx| {
                this.update(cx, |this, cx| this.rerun_job_now(job, window, cx))
                    .ok();
            },
        );
    }

    pub(super) fn rerun_job_now(&mut self, job: u64, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        write::start(
            self,
            Self::writes,
            &store,
            "Starting the job again…",
            Need::Actions,
            window,
            cx,
            move |forge, repo| forge.rerun_job(repo, job),
            |this, _, _, cx| this.restarted("Job started again", cx),
        );
    }

    pub(super) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, store) = (self.id, self.store.clone());
        write::start(
            self,
            Self::writes,
            &store,
            "Stopping…",
            Need::Actions,
            window,
            cx,
            move |forge, repo| forge.cancel_run(repo, id),
            |this, _, _, cx| this.restarted("Stopping: the run ends as cancelled", cx),
        );
    }

    /// Saves an artifact's zip into Downloads and shows it there.
    pub(super) fn download(
        &mut self,
        id: u64,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        write::start(
            self,
            Self::writes,
            &store,
            "Downloading…",
            Need::Actions,
            window,
            cx,
            move |forge, repo| {
                let bytes = forge.download_artifact(repo, id)?;
                let path = save_download(&name, &bytes)
                    .map_err(|error| forge::ForgeError::Decode(error.to_string()))?;
                Ok(path)
            },
            |this, path: PathBuf, _, cx| {
                this.writes.set_done(format!("Saved to {}", path.display()));
                cx.reveal_path(&path);
            },
        );
    }

    /// What an account that may write can do to the run: run it again once
    /// it is over (only what failed, when something did), or stop it.
    pub(super) fn run_buttons(&self, run: &WorkflowRun, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.store.read(cx).can_push() {
            return Vec::new();
        }
        let busy = self.writes.busy();
        if run.status == RunStatus::Completed {
            let failed = run.check_state() == CheckState::Failure;
            let again = |id: &'static str, label: &'static str, failed_only: bool| {
                Button::new(id)
                    .label(label)
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.rerun(failed_only, window, cx);
                    }))
            };
            if !failed {
                let all = again("run-rerun", "Re-run", false).icon(Lucide::RotateCcw);
                return vec![all.into_any_element()];
            }
            return vec![
                again("run-rerun", "Re-run all", false)
                    .ghost()
                    .into_any_element(),
                again("run-rerun-failed", "Re-run failed", true)
                    .icon(Lucide::RotateCcw)
                    .into_any_element(),
            ];
        }
        let this = cx.entity().downgrade();
        vec![
            Button::new("run-cancel")
                .label("Stop run")
                .icon(Lucide::CircleStop)
                .small()
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let this = this.clone();
                    ui::confirm(
                        window,
                        cx,
                        "Stop this run?",
                        "Jobs still going stop now; the run ends as cancelled.",
                        "Stop run",
                        true,
                        move |window, cx| {
                            this.update(cx, |this, cx| this.cancel(window, cx)).ok();
                        },
                    );
                })
                .into_any_element(),
        ]
    }
}

/// Writes `bytes` as `<name>.zip` in the Downloads folder, numbering the
/// name if taken.
fn save_download(name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| std::io::Error::other("no home folder"))?;
    let folder = home.join("Downloads");
    std::fs::create_dir_all(&folder)?;
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_. ".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut path = folder.join(format!("{clean}.zip"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = folder.join(format!("{clean} ({n}).zip"));
    }
    std::fs::write(&path, bytes)?;
    Ok(path)
}
