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

use forge::{Annotation, Artifact, CheckState, Job, RunConclusion, RunStatus, WorkflowRun};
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
use super::widgets::{Folds, page, placeholder, skeleton_cards, skeleton_page};
use super::write::{self, Writes};
use crate::tab::{TabActivated, TabPanel};
use crate::ui::glyph::Glyph;
use crate::ui::{self, Button, color, size, space};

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
    artifacts: Vec<Artifact>,
    /// Whether `jobs` came from the run's own read. While false the header
    /// can already show (seeded from the runs list) and jobs show a skeleton.
    jobs_loaded: bool,
}

enum LogState {
    Loading { _read: Task<()> },
    Ready(Arc<JobLog>),
    Failed(SharedString),
}

pub struct RunPanel {
    store: Entity<ForgeStore>,
    id: u64,
    read: Option<Read>,
    error: Option<SharedString>,
    loading: bool,
    /// There was no sign-in to read with: read once there is.
    waiting: bool,
    /// A refresh asked for while one was in flight; runs once it lands.
    pending_refresh: bool,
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
    /// Finished jobs whose annotations have been read for this attempt.
    annotated: HashSet<u64>,
    writes: Writes,
    focus: FocusHandle,
    task: Option<Task<()>>,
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
                artifacts: Vec::new(),
                jobs_loaded: false,
            });
        let mut this = Self {
            store,
            id,
            read: seeded,
            error: None,
            loading: false,
            waiting: false,
            pending_refresh: false,
            open: Folds::default(),
            touched: HashSet::new(),
            open_steps: Folds::default(),
            all_annotations: false,
            scroll: ScrollHandle::new(),
            failed_at: Rc::default(),
            logs: HashMap::new(),
            annotated: HashSet::new(),
            writes: Writes::default(),
            focus,
            task: None,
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

    /// Reads the run, its jobs, annotations and artifacts.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // A read already on its way will land fresh; don't stack another,
        // but remember to read again once it lands if asked to.
        if self.loading {
            self.pending_refresh = true;
            return;
        }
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
                    artifacts: Vec::new(),
                    jobs_loaded: false,
                });
            }
        }
        self.loading = true;
        let annotated = self.annotated.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            // First the run, its jobs and its artifacts, so the page can
            // show at once; annotations (a call per finished job) are
            // extras that fill in when they land. A sign-in that can't
            // read them still sees the run.
            let forge2 = forge.clone();
            let repo2 = repo.clone();
            // These are independent host requests. Run them concurrently so
            // opening a run waits for the slower request, not each in
            // series. Artifacts need only the run's id, so they no longer
            // wait behind the run and jobs.
            let run_read = smol::unblock({
                let forge = forge.clone();
                let repo = repo.clone();
                move || forge.workflow_run(&repo, id)
            });
            let jobs_read = smol::unblock({
                let forge = forge.clone();
                let repo = repo.clone();
                move || forge.run_jobs(&repo, id)
            });
            let artifacts_read = smol::unblock({
                let forge = forge.clone();
                let repo = repo.clone();
                move || forge.run_artifacts(&repo, id).ok()
            });
            let ((run, jobs), artifacts) =
                smol::future::zip(smol::future::zip(run_read, jobs_read), artifacts_read).await;
            let first = run.and_then(|run| jobs.map(|jobs| (run, jobs)));
            let attempt = first.as_ref().ok().map(|(run, _)| run.attempt);
            let finished: Vec<(u64, String)> = match &first {
                Ok((_, jobs)) => jobs
                    .iter()
                    .filter(|job| {
                        job.status == RunStatus::Completed && !annotated.contains(&job.id)
                    })
                    .take(ANNOTATED_JOBS)
                    .map(|job| (job.id, job.name.clone()))
                    .collect(),
                Err(_) => Vec::new(),
            };
            let mut loaded = false;
            this.update(cx, |this, cx| {
                match first {
                    Ok((run, jobs)) => {
                        loaded = true;
                        // Keep the previous extras on a follow-up read of the
                        // same attempt so sections don't blink out while the
                        // fresh ones are fetched. A new attempt starts clean.
                        let same_attempt = this.read.as_ref().is_some_and(|old| {
                            old.run.id == run.id && old.run.attempt == run.attempt
                        });
                        if !same_attempt {
                            this.annotated.clear();
                        }
                        let (annotations, kept_artifacts) = this
                            .read
                            .as_ref()
                            .filter(|old| old.run.id == run.id && old.run.attempt == run.attempt)
                            .map(|old| (old.annotations.clone(), old.artifacts.clone()))
                            .unwrap_or_default();
                        // A failed artifacts read keeps the last good list
                        // of this attempt, as the extras used to.
                        let artifacts = artifacts.unwrap_or(kept_artifacts);
                        this.took_in(
                            Read {
                                run,
                                jobs,
                                annotations,
                                artifacts,
                                jobs_loaded: true,
                            },
                            cx,
                        );
                    }
                    Err(error) => {
                        this.loading = false;
                        this.pending_refresh = false;
                        this.error = Some(explain(&error, Need::Actions).into());
                        // One failed read must not freeze a run that is
                        // still going.
                        if this.read.as_ref().is_some_and(going) {
                            this.follow_after(FOLLOW_AFTER_ERROR, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
            if !loaded {
                return;
            }
            let extras = smol::unblock(move || {
                // One call per newly finished job, all out together, so
                // opening a run waits for one round trip instead of a
                // chain of them.
                std::thread::scope(|scope| {
                    let jobs: Vec<_> = finished
                        .into_iter()
                        .map(|(job_id, name)| {
                            let (forge, repo) = (&forge2, &repo2);
                            scope.spawn(move || {
                                let read = forge.annotations(repo, job_id).ok().map(|found| {
                                    found
                                        .into_iter()
                                        .map(|annotation| (name.clone(), annotation))
                                        .collect::<Vec<_>>()
                                });
                                (job_id, read)
                            })
                        })
                        .collect();
                    let mut annotations: Vec<(String, Annotation)> = Vec::new();
                    let mut done: Vec<u64> = Vec::new();
                    for handle in jobs {
                        if let Ok((job_id, Some(found))) = handle.join() {
                            done.push(job_id);
                            annotations.extend(found);
                        }
                    }
                    (annotations, done)
                })
            })
            .await;
            let (new_annotations, annotated_jobs) = extras;
            this.update(cx, |this, cx| {
                this.loading = false;
                if let Some(read) = &mut this.read
                    && read.run.id == id
                    && Some(read.run.attempt) == attempt
                {
                    read.annotations.extend(new_annotations);
                    this.annotated.extend(annotated_jobs);
                }
                let again = std::mem::take(&mut this.pending_refresh);
                cx.notify();
                if again {
                    this.refresh(cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Shows a fresh read: failed jobs open on their failed steps, whose
    /// logs are read.
    fn took_in(&mut self, read: Read, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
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
                    wanted.push(job.id);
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
        self.logs
            .retain(|job, state| !matches!(state, LogState::Failed(_)) || finished.contains(job));
        // Steps move on inside a job without the run list noticing: follow
        // the run here until it's done.
        if going(&read) {
            self.follow_after(FOLLOW_EVERY, cx);
        } else {
            self.follow = None;
        }
        self.read = Some(read);
        self.error = None;
        for job in wanted {
            self.load_log(job, cx);
        }
    }

    /// Reads the run again after `wait`.
    fn follow_after(&mut self, wait: std::time::Duration, cx: &mut Context<Self>) {
        self.follow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| this.refresh(cx)).ok();
        }));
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
        let store = self.store.read(cx);
        let (Some((_, repo)), Some(forge)) = (store.remote().cloned(), store.forge(cx)) else {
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
                    Ok(log) => LogState::Ready(Arc::new(log)),
                    Err(error) => LogState::Failed(explain(&error, Need::Actions).into()),
                };
                this.logs.insert(job_id, state);
                cx.notify();
            })
            .ok();
        });
        self.logs.insert(job_id, LogState::Loading { _read: task });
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
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                            .into_any_element(),
                    ),
                ),
                None => skeleton_page(0, CONTENT_WIDTH, skeleton_cards(5)),
            };
            return v_flex()
                .size_full()
                .track_focus(&self.focus)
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
                .children(self.artifacts(&read.artifacts, &read.run.url, cx))
        } else if self.loading {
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
            .children(self.error.clone().map(ui::note_line))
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
