//! A CI run in a tab: what ran and why (workflow, branch, commit, pull
//! requests, attempt), its annotations (errors and warnings on files'
//! lines, each opening the local file there), each job with its steps and
//! each step's log, and the artifacts it kept.
//!
//! A failed job opens on its failed step's log. Logs are read when a step
//! is first opened, once the job has finished (GitHub has none before).
//! The run is read again when the runs list shows it changed, so a run in
//! progress fills in as it goes. Not saved with the layout.
//!
//! The page is a column of cards: what went wrong first, then the jobs,
//! each unfolding to its steps, and a step to its log. A log is capped in
//! height and scrolls itself, so one long log can't stretch the page.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use forge::{
    Annotation, Artifact, CheckState, Forge, ForgeError, Job, RemoteRepo, RunConclusion, RunStatus,
    WorkflowRun,
};
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, FocusHandle, Focusable, Pixels, ScrollHandle,
    SharedString, Subscription, Task, Window, div, px,
};

use super::forge_store::{ForgeChanged, ForgeStore};
use super::job_log::JobLog;
use super::panel::{Need, explain};
use super::reads::{Lane, Reads, pause};
use super::widgets::{Folds, page, placeholder, skeleton_cards, skeleton_page, trouble};
use super::write::{self, Writes};
use crate::tab::{TabActivated, TabPanel};
use crate::ui::glyph::Glyph;
use crate::ui::{Button, color, size, space};

mod actions;
mod jobs;
mod log;
mod rows;
mod view;

pub(crate) use rows::{status_words, took};

/// How wide the page's cards grow before they stop, centered.
const CONTENT_WIDTH: f32 = super::tools::CONVERSATION_WIDTH;
/// Jobs whose annotations are read, at most.
const ANNOTATED_JOBS: usize = 20;
/// How often a log that couldn't be read is tried again by itself: GitHub
/// may take a moment to have it once its job has finished.
const LOG_TRIES: u32 = 4;

/// What a run tab asks the workspace to do.
#[derive(Debug, Clone)]
#[allow(
    clippy::enum_variant_names,
    reason = "each one asks for something to be opened"
)]
pub enum RunEvent {
    /// Open a pull request's tab.
    OpenPullRequest(u64),
    /// Open the local copy of a file, at a line (1-based) if given.
    OpenFile(PathBuf, Option<u32>),
    /// Open the file in its own pane split beside this tab.
    OpenFileSplit(PathBuf, Option<u32>),
}

#[derive(Clone)]
struct Read {
    run: WorkflowRun,
    jobs: Vec<Job>,
    /// Each annotation, with the job that left it.
    annotations: Vec<(String, Annotation)>,
    /// Whether `jobs` came from the run's own read. While false the header
    /// can already show (seeded from the runs list) and jobs show a skeleton.
    jobs_loaded: bool,
}

enum LogState {
    Loading {
        _read: Task<()>,
    },
    Ready(Arc<JobLog>),
    Failed {
        note: SharedString,
        /// Tries again by itself.
        _again: Option<Task<()>>,
    },
}

pub struct RunPanel {
    store: Entity<ForgeStore>,
    id: u64,
    read: Option<Read>,
    /// The files the run kept.
    artifacts: Vec<Artifact>,
    error: Option<SharedString>,
    /// There was no sign-in to read with: read once there is.
    waiting: bool,
    /// The run and its jobs.
    reads: Reads,
    /// What fills in around them: annotations and artifacts, which must not
    /// hold them up.
    extras: Reads,
    artifacts_out: bool,
    /// Jobs whose steps show, by id. Failed jobs open on first read.
    open: Folds<u64>,
    /// Jobs the user opened or closed: a reread leaves them as they are.
    touched: HashSet<u64>,
    /// Steps whose log shows, by job id and step number.
    open_steps: Folds<(u64, u64)>,
    /// Every annotation shows, not just the first few.
    all_annotations: bool,
    /// The page's scroll, and where the first failed job's card was laid
    /// out in it.
    scroll: ScrollHandle,
    failed_at: Rc<Cell<Option<Pixels>>>,
    /// Logs read, by job id.
    logs: HashMap<u64, LogState>,
    /// Failed reads of a job's log, in a row.
    log_failures: HashMap<u64, u32>,
    /// Finished jobs whose annotations have been read for this attempt.
    annotated: HashSet<u64>,
    /// Jobs whose annotations are being read.
    annotating: HashSet<u64>,
    writes: Writes,
    focus: FocusHandle,
    /// Reads again shortly while the run is going.
    follow: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// How often an open tab reads a run that is still going.
const FOLLOW_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// How soon it is read again when that failed.
const FOLLOW_AFTER_ERROR: std::time::Duration = std::time::Duration::from_secs(20);

/// The run hasn't finished.
fn going(read: &Read) -> bool {
    read.run.status != RunStatus::Completed
}

impl EventEmitter<PanelEvent> for RunPanel {}
impl EventEmitter<TabActivated> for RunPanel {}
impl EventEmitter<RunEvent> for RunPanel {}

impl Focusable for RunPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for RunPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "github-run"
    }

    fn dump(&self, cx: &App) -> PanelState {
        let number = Some(self.id);
        self.store.read(cx).saved_tab(self.panel_name(), number, cx)
    }
}

impl RunPanel {
    pub fn new(
        store: Entity<ForgeStore>,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&store, |this: &mut Self, store, _: &ForgeChanged, cx| {
                if this.waiting {
                    this.refresh(cx);
                    return;
                }
                // A log opened while there was no sign-in.
                this.load_open_logs(cx);
                let listed = store.read(cx).runs().value().and_then(|runs| {
                    runs.iter()
                        .find(|run| run.id == this.id)
                        .map(|run| (run.updated_at, run.status))
                });
                let shown = this
                    .read
                    .as_ref()
                    .map(|read| (read.run.updated_at, read.run.status));
                if let (Some(listed), Some(shown)) = (listed, shown)
                    && (listed.0 > shown.0 || listed.1 != shown.1)
                {
                    this.refresh(cx);
                }
            }),
        ];
        let seeded = store
            .read(cx)
            .runs()
            .value()
            .and_then(|runs| runs.iter().find(|run| run.id == id).cloned())
            .map(|run| Read {
                run,
                jobs: Vec::new(),
                annotations: Vec::new(),
                jobs_loaded: false,
            });
        let mut this = Self {
            store,
            id,
            read: seeded,
            artifacts: Vec::new(),
            error: None,
            waiting: false,
            reads: Reads::default(),
            extras: Reads::default(),
            artifacts_out: false,
            open: Folds::default(),
            touched: HashSet::new(),
            open_steps: Folds::default(),
            all_annotations: false,
            scroll: ScrollHandle::new(),
            failed_at: Rc::default(),
            logs: HashMap::new(),
            log_failures: HashMap::new(),
            annotated: HashSet::new(),
            annotating: HashSet::new(),
            writes: Writes::default(),
            focus,
            follow: None,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    /// The tab's label.
    pub fn title(&self) -> SharedString {
        match &self.read {
            Some(read) => format!("{} #{}", read.run.name, read.run.number).into(),
            None => "CI run".into(),
        }
    }

    /// Where the run stands, for the tab's icon.
    pub fn check_state(&self) -> Option<CheckState> {
        self.read.as_ref().map(|read| read.run.check_state())
    }

    /// The run and its jobs.
    const READS: Lane<Self> = Lane {
        reads: |this| &mut this.reads,
        again: Self::refresh,
        done: |_, _| {},
    };

    /// Annotations and artifacts.
    const EXTRAS: Lane<Self> = Lane {
        reads: |this| &mut this.extras,
        again: Self::read_extras,
        done: |_, _| {},
    };

    /// The user asks for it anew: what looks stuck is given up, and what
    /// failed is tried again at once.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let stuck = Self::READS.give_up(self);
        let extras_stuck = Self::EXTRAS.give_up(self);
        if extras_stuck {
            self.artifacts_out = false;
            self.annotating.clear();
        }
        if stuck || extras_stuck {
            self.store.read(cx).reconnect(cx);
        }
        self.error = None;
        self.log_failures.clear();
        self.logs
            .retain(|_, state| !matches!(state, LogState::Failed { .. }));
        self.load_open_logs(cx);
        self.refresh(cx);
    }

    /// Reads the run, its jobs, annotations and artifacts.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let client = self.store.read(cx).client(cx);
        self.waiting = client.is_err();
        let (repo, forge) = match client {
            Ok(client) => client,
            Err(note) => {
                self.error = Some(note);
                cx.notify();
                return;
            }
        };
        if !Self::READS.begin(self, cx) {
            return;
        }
        let id = self.id;
        // The runs list may already know this run: show its header at once
        // and let the jobs fill in under a skeleton.
        if self.read.is_none() {
            let listed = self
                .store
                .read(cx)
                .runs()
                .value()
                .and_then(|runs| runs.iter().find(|run| run.id == id).cloned());
            if let Some(run) = listed {
                self.read = Some(Read {
                    run,
                    jobs: Vec::new(),
                    annotations: Vec::new(),
                    jobs_loaded: false,
                });
            }
        }
        // The run and its jobs are asked for side by side, and show as soon
        // as both are here. Artifacts and annotations (a call per finished
        // job) are extras that fill in when they land. A sign-in that can't
        // read them still sees the run.
        Self::READS.read(
            self,
            cx,
            move || {
                std::thread::scope(|scope| {
                    let run = scope.spawn(|| forge.workflow_run(&repo, id));
                    let jobs = forge.run_jobs(&repo, id);
                    let run = run
                        .join()
                        .map_err(|_| ForgeError::Decode("reading the run failed".to_owned()))?;
                    Ok((run?, jobs?))
                })
            },
            Self::landed,
        );
        self.read_extras(cx);
        cx.notify();
    }

    /// The run and its jobs are here, or why not.
    fn landed(
        &mut self,
        answer: Result<(WorkflowRun, Vec<Job>), ForgeError>,
        cx: &mut Context<Self>,
    ) {
        let (run, jobs) = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.error = Some(explain(&error, Need::Actions).into());
                // One failed read must not freeze a run that is still going.
                // A failure that may pass is tried again anyway.
                if !error.is_transient() && self.read.as_ref().is_some_and(going) {
                    self.follow_after(FOLLOW_AFTER_ERROR, cx);
                }
                return;
            }
        };
        // Keep the annotations on a follow-up read of the same attempt, so
        // they don't blink out. A new attempt starts clean.
        let annotations = match self.read.take() {
            Some(old) if old.run.id == run.id && old.run.attempt == run.attempt => old.annotations,
            _ => {
                self.annotated.clear();
                Vec::new()
            }
        };
        self.took_in(
            Read {
                run,
                jobs,
                annotations,
                jobs_loaded: true,
            },
            cx,
        );
        if let Ok((repo, forge)) = self.store.read(cx).client(cx) {
            self.read_annotations(&repo, &forge, cx);
        }
    }

    /// Reads the artifacts, and the annotations that are missing.
    fn read_extras(&mut self, cx: &mut Context<Self>) {
        let Ok((repo, forge)) = self.store.read(cx).client(cx) else {
            return;
        };
        if !self.artifacts_out {
            self.artifacts_out = true;
            let (id, repo, forge) = (self.id, repo.clone(), forge.clone());
            Self::EXTRAS.join(self, cx);
            Self::EXTRAS.read(
                self,
                cx,
                move || forge.run_artifacts(&repo, id),
                |this, answer, _| {
                    this.artifacts_out = false;
                    // A failed read keeps the last good list.
                    if let Ok(artifacts) = answer {
                        this.artifacts = artifacts;
                    }
                },
            );
        }
        self.read_annotations(&repo, &forge, cx);
    }

    /// Reads the annotations of jobs that have finished since, a call each.
    fn read_annotations(
        &mut self,
        repo: &RemoteRepo,
        forge: &Arc<dyn Forge>,
        cx: &mut Context<Self>,
    ) {
        let finished: Vec<(u64, String)> = self
            .read
            .iter()
            .flat_map(|read| &read.jobs)
            .filter(|job| {
                job.status == RunStatus::Completed
                    && !self.annotated.contains(&job.id)
                    && !self.annotating.contains(&job.id)
            })
            .take(ANNOTATED_JOBS.saturating_sub(self.annotating.len()))
            .map(|job| (job.id, job.name.clone()))
            .collect();
        for (job, name) in finished {
            self.annotating.insert(job);
            let (repo, forge) = (repo.clone(), forge.clone());
            Self::EXTRAS.join(self, cx);
            Self::EXTRAS.read(
                self,
                cx,
                move || forge.annotations(&repo, job),
                move |this, answer, _| {
                    this.annotating.remove(&job);
                    // Not of an attempt that has been left behind.
                    if let Ok(found) = answer
                        && let Some(read) = &mut this.read
                        && read.jobs.iter().any(|known| known.id == job)
                        && this.annotated.insert(job)
                    {
                        let found = found.into_iter().map(|note| (name.clone(), note));
                        read.annotations.extend(found);
                    }
                },
            );
        }
    }

    /// Shows a fresh read: failed jobs open on their failed steps, whose
    /// logs are read.
    fn took_in(&mut self, read: Read, cx: &mut Context<Self>) {
        for job in &read.jobs {
            if self.touched.contains(&job.id) || job.check_state() != CheckState::Failure {
                continue;
            }
            self.open.open(job.id);
            for step in &job.steps {
                if step.check_state() == CheckState::Failure
                    && step.conclusion != Some(RunConclusion::Skipped)
                {
                    self.open_steps.open((job.id, step.number));
                }
            }
        }
        // A job that finished since the last read has a log now.
        let finished: HashSet<u64> = read
            .jobs
            .iter()
            .filter(|job| job.status == RunStatus::Completed)
            .map(|job| job.id)
            .collect();
        self.logs.retain(|job, state| {
            !matches!(state, LogState::Failed { .. }) || finished.contains(job)
        });
        // Steps move on inside a job without the run list noticing: follow
        // the run here until it's done.
        if going(&read) {
            self.follow_after(FOLLOW_EVERY, cx);
        } else {
            self.follow = None;
        }
        self.read = Some(read);
        self.error = None;
        self.load_open_logs(cx);
    }

    /// Reads the run again after `wait`.
    fn follow_after(&mut self, wait: std::time::Duration, cx: &mut Context<Self>) {
        self.follow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| this.refresh(cx)).ok();
        }));
    }

    /// Reads the logs of every open step whose job has finished: a step can
    /// be opened before there is a log, or before there is a sign-in.
    fn load_open_logs(&mut self, cx: &mut Context<Self>) {
        let jobs: HashSet<u64> = self.open_steps.open_keys().map(|(job, _)| *job).collect();
        for job in jobs {
            self.load_log(job, cx);
        }
    }

    fn load_log(&mut self, job_id: u64, cx: &mut Context<Self>) {
        if self.logs.contains_key(&job_id) {
            return;
        }
        let Some(job) = self
            .read
            .as_ref()
            .and_then(|read| read.jobs.iter().find(|job| job.id == job_id))
            .cloned()
        else {
            return;
        };
        if job.status != RunStatus::Completed {
            return;
        }
        let Ok((repo, forge)) = self.store.read(cx).client(cx) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let log = smol::unblock(move || {
                forge
                    .job_log(&repo, job.id)
                    .map(|text| JobLog::parse(&text, &job.steps))
            })
            .await;
            this.update(cx, |this, cx| {
                let state = match log {
                    Ok(log) => {
                        this.log_failures.remove(&job_id);
                        LogState::Ready(Arc::new(log))
                    }
                    Err(error) => this.log_failed(job_id, &error, cx),
                };
                this.logs.insert(job_id, state);
                cx.notify();
            })
            .ok();
        });
        self.logs.insert(job_id, LogState::Loading { _read: task });
        cx.notify();
    }

    /// Why a job's log isn't here. A failure that may pass is tried again a
    /// few times.
    fn log_failed(&mut self, job: u64, error: &ForgeError, cx: &mut Context<Self>) -> LogState {
        let failures = self.log_failures.entry(job).or_default();
        *failures += 1;
        let may_pass = error.is_transient() || matches!(error, ForgeError::NotFound);
        let again = (may_pass && *failures < LOG_TRIES).then(|| {
            let wait = pause(error, *failures);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    this.logs.remove(&job);
                    this.load_log(job, cx);
                    cx.notify();
                })
                .ok();
            })
        });
        let note = match error {
            ForgeError::NotFound => {
                "GitHub has no log for this job: not yet, or not any more.".to_owned()
            }
            ForgeError::Http { status: 410, .. } => "GitHub no longer keeps this log.".to_owned(),
            other => explain(other, Need::Actions),
        };
        LogState::Failed {
            note: note.into(),
            _again: again,
        }
    }

    /// Reads a job's log anew.
    fn retry_log(&mut self, job: u64, cx: &mut Context<Self>) {
        self.log_failures.remove(&job);
        self.logs.remove(&job);
        self.load_log(job, cx);
        cx.notify();
    }

    fn toggle_job(&mut self, id: u64, cx: &mut Context<Self>) {
        self.touched.insert(id);
        self.open.toggle(id);
        cx.notify();
    }

    fn toggle_step(&mut self, job: u64, step: u64, cx: &mut Context<Self>) {
        if self.open_steps.toggle((job, step)) {
            self.load_log(job, cx);
        }
        cx.notify();
    }

    /// Opens every job's step list — structure only. Logs stay folded
    /// behind their steps; unfolding every log at once buries the run.
    fn expand_all_jobs(&mut self, cx: &mut Context<Self>) {
        let Some(read) = self.read.clone() else {
            return;
        };
        for job in &read.jobs {
            self.touched.insert(job.id);
            self.open.open(job.id);
        }
        cx.notify();
    }

    /// Goes to what failed: opens the failed jobs on their failed steps and
    /// scrolls to the first.
    fn jump_to_failure(&mut self, cx: &mut Context<Self>) {
        self.expand_failed(cx);
        if let Some(top) = self.failed_at.get() {
            let mut offset = self.scroll.offset();
            offset.y += self.scroll.bounds().top() + space::s3() - top;
            offset.y = offset.y.min(px(0.));
            self.scroll.set_offset(offset);
        }
    }

    /// Opens the failed jobs and their failed steps, reading those logs.
    fn expand_failed(&mut self, cx: &mut Context<Self>) {
        let Some(read) = self.read.clone() else {
            return;
        };
        let mut finished = Vec::new();
        for job in &read.jobs {
            if job.check_state() != CheckState::Failure {
                continue;
            }
            self.touched.insert(job.id);
            self.open.open(job.id);
            for step in &job.steps {
                if step.check_state() == CheckState::Failure {
                    self.open_steps.open((job.id, step.number));
                }
            }
            if job.status == RunStatus::Completed {
                finished.push(job.id);
            }
        }
        for job in finished {
            self.load_log(job, cx);
        }
        cx.notify();
    }

    /// Closes every job and step; a reread leaves them closed.
    fn collapse_all_jobs(&mut self, cx: &mut Context<Self>) {
        let jobs: Vec<u64> = self
            .read
            .as_ref()
            .map(|read| read.jobs.iter().map(|job| job.id).collect())
            .unwrap_or_default();
        for job in jobs {
            self.touched.insert(job);
        }
        self.open.fold_all();
        self.open_steps.fold_all();
        cx.notify();
    }

    /// Expand all when every job is closed, collapse all otherwise:
    /// the one button over the jobs offers.
    fn toggle_all_jobs(&mut self, cx: &mut Context<Self>) {
        if !self.open.any_open() {
            self.expand_all_jobs(cx);
        } else {
            self.collapse_all_jobs(cx);
        }
    }

    /// A repo-relative path, if the local copy has the file.
    fn local(&self, path: &str, cx: &App) -> Option<PathBuf> {
        let workdir = self.store.read(cx).workdir(cx)?;
        Some(workdir.join(path)).filter(|path| path.is_file())
    }
}

impl Render for RunPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(read) = self.read.clone() else {
            let body = match self.error.clone() {
                Some(error) => placeholder(
                    Glyph::Error,
                    "Couldn't read this run",
                    Some(error),
                    Some(
                        Button::new("run-retry")
                            .label("Try again")
                            .retry()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                            .into_any_element(),
                    ),
                ),
                None => skeleton_page(0, CONTENT_WIDTH, skeleton_cards(5)),
            };
            let slow = self.reads.slow() && self.error.is_none();
            return v_flex()
                .size_full()
                .track_focus(&self.focus)
                .children(trouble(
                    None,
                    slow,
                    cx.listener(|this, _, _, cx| this.restart(cx)),
                ))
                .child(body)
                .into_any_element();
        };
        let strip = write::strip(self, Self::writes, window, cx);
        let content = v_flex().w_full().min_w_0().gap(space::s6());
        let content = if read.jobs_loaded {
            content
                .children(self.failure(&read, cx))
                .children(self.annotations(&read.annotations, cx))
                .child(self.jobs(&read.jobs, window, cx))
                .children(self.artifacts(&self.artifacts, &read.run.url, cx))
        } else if self.reads.going() {
            content.child(skeleton_cards(4))
        } else {
            content
        };
        v_flex()
            .size_full()
            .min_w_0()
            .track_focus(&self.focus)
            .child(self.header(&read.run, cx))
            .child(strip)
            .children(trouble(
                self.error.clone(),
                self.reads.slow() && !read.jobs_loaded,
                cx.listener(|this, _, _, cx| this.restart(cx)),
            ))
            .child(
                div()
                    .w_full()
                    .h(size::hairline())
                    .flex_shrink_0()
                    .bg(color::border_subtle()),
            )
            .child(page("run-scroll", &self.scroll, CONTENT_WIDTH, content))
            .into_any_element()
    }
}

impl TabPanel for RunPanel {
    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        // The tab's icon takes the run's state color, so a failed run is
        // visible in a strip of tabs.
        let icon = match self.check_state() {
            Some(state) => crate::ui::check_state_icon(state, crate::ui::size::icon_sm()),
            None => crate::tab::tab_icon(gpui_kit::assets::IconName::Play).into_any_element(),
        };
        (self.title(), icon)
    }
}
