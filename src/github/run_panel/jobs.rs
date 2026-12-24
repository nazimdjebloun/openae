//! The run's jobs: a card each, unfolding to its steps, and a step to its
//! log.

use std::collections::HashSet;
use std::time::SystemTime;

use forge::{CheckState, CheckSummary, Job, JobStep, RunConclusion, RunStatus};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, SharedString, Window, canvas, div};

use super::log::log_view;
use super::rows::{file_link, took};
use super::{LogState, RunPanel};
use crate::github::panel::checks_words;
use crate::github::widgets::{check_meter, fact, fold, framed, group_label, step_pips, verdict};
use crate::ui::glyph::{Glyph, glyph, shimmer};
use crate::ui::tokens;
use crate::ui::{self, Button, InteractionExt as _, card_note, color, radius, space, text};

/// The jobs counted the way checks are.
fn tally(jobs: &[Job]) -> CheckSummary {
    let mut summary = CheckSummary::default();
    for job in jobs {
        let count = match (job.check_state(), job.conclusion) {
            (_, Some(RunConclusion::Skipped | RunConclusion::Neutral)) => &mut summary.skipped,
            (CheckState::Success, _) => &mut summary.passed,
            (CheckState::Failure, _) => &mut summary.failed,
            _ => &mut summary.pending,
        };
        *count += 1;
    }
    summary
}

/// The step a job failed at.
pub(super) fn failed_step(job: &Job) -> Option<&JobStep> {
    job.steps.iter().find(|step| {
        step.check_state() == CheckState::Failure && step.conclusion != Some(RunConclusion::Skipped)
    })
}

/// What stands out about a job, beside its name: where it failed, or what
/// it is doing. A job that passed has nothing to add.
fn job_line(job: &Job) -> Option<AnyElement> {
    let face = verdict(job.status, job.conclusion);
    if face.moving {
        let step = job
            .steps
            .iter()
            .find(|step| step.status == RunStatus::InProgress)?;
        return Some(shimmer(
            SharedString::from(format!("run-job-now-{}", job.id)),
            step.name.clone(),
            color::text_tertiary(),
            color::text(),
            0.,
        ));
    }
    let words: SharedString = match (job.check_state(), failed_step(job)) {
        (CheckState::Failure, Some(step)) => format!("{} at {}", face.words, step.name).into(),
        (CheckState::Success, _) if !face.quiet => return None,
        _ => face.words.into(),
    };
    Some(
        div()
            .min_w_0()
            .truncate()
            .text_color(if face.quiet {
                color::text_tertiary()
            } else {
                face.tint
            })
            .child(words)
            .into_any_element(),
    )
}

/// How long something has been at it, or took.
fn time_of(
    status: RunStatus,
    start: Option<SystemTime>,
    end: Option<SystemTime>,
) -> Option<String> {
    match status {
        RunStatus::Completed => took(start, end),
        RunStatus::InProgress => took(start, Some(SystemTime::now())),
        _ => None,
    }
}

impl RunPanel {
    pub(super) fn jobs(
        &self,
        jobs: &[Job],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if jobs.is_empty() {
            return card_note("No jobs yet");
        }
        let summary = tally(jobs);
        let any_open = self.open.any_open();
        let first_failed = jobs
            .iter()
            .position(|job| job.check_state() == CheckState::Failure);
        let head = h_flex()
            .w_full()
            .gap(space::s3())
            .items_center()
            .child(group_label(
                "Jobs",
                jobs.len(),
                if summary.failed > 0 {
                    color::danger()
                } else {
                    color::text_tertiary()
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(checks_words(&summary)),
            )
            .child(
                Button::new("run-toggle-all")
                    .label(if any_open {
                        "Collapse all"
                    } else {
                        "Expand all"
                    })
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all_jobs(cx))),
            );
        let cards: Vec<AnyElement> = jobs
            .iter()
            .enumerate()
            .map(|(ix, job)| self.job_card(ix, job, first_failed == Some(ix), window, cx))
            .collect();
        v_flex()
            .w_full()
            .min_w_0()
            .gap(space::s2())
            .child(head)
            .child(
                div()
                    .pb(space::s1())
                    .child(check_meter("run-jobs-meter", &summary)),
            )
            .children(cards)
            .into_any_element()
    }

    fn job_card(
        &self,
        ix: usize,
        job: &Job,
        marks_failure: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = job.id;
        let open = self.open.is_open(&id);
        let face = verdict(job.status, job.conclusion);
        let can_rerun = self.store.read(cx).can_push()
            && job.status == RunStatus::Completed
            && !self.writes.busy();
        let rerun = can_rerun.then(|| {
            ui::icon_button(("run-job-rerun", ix), Lucide::RotateCcw, "Re-run this job")
                .compact()
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.rerun_job(id, window, cx);
                }))
        });
        let web = job.url.clone().map(|url| {
            ui::icon_button(("run-job-log", ix), Lucide::ExternalLink, "Open on GitHub")
                .compact()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
        });
        let head = h_flex()
            .id(("run-job", ix))
            .w_full()
            .min_w_0()
            .h(tokens::github::JOB_HEAD)
            .pl(space::s3())
            .pr(space::s2())
            .gap(space::s2())
            .items_center()
            // The card's own corners: it doesn't round what it holds.
            .rounded_t(radius::LG)
            .when(!open, |head| head.rounded_b(radius::LG))
            .clickable_row()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_job(id, cx)))
            .child(ui::chevron(("run-job-chevron", ix), open))
            .child(face.mark(("run-job-mark", ix), 15.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if face.quiet {
                        color::text_secondary()
                    } else {
                        color::text()
                    })
                    .child(job.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(text::xs())
                    .children(job_line(job)),
            )
            .child(step_pips(&format!("run-job-{id}"), &job.steps))
            .children(
                time_of(job.status, job.started_at, job.completed_at)
                    .filter(|_| !face.quiet)
                    .map(|took| {
                        h_flex()
                            .min_w(tokens::github::JOB_TIME)
                            .flex_shrink_0()
                            .justify_end()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(took)
                    }),
            )
            .children(rerun)
            .children(web);
        let content = self.open.draws(&id).then(|| self.job_body(job, window, cx));
        // Where the banner's jump goes.
        let spot = marks_failure.then(|| {
            let failed_at = self.failed_at.clone();
            canvas(
                move |bounds, _, _| failed_at.set(Some(bounds.top())),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
        });
        framed()
            .relative()
            .w_full()
            .children(spot)
            .child(head)
            .child(fold(
                format!("run-job-fold-{id}"),
                open,
                content,
                window,
                cx,
            ))
            .into_any_element()
    }

    /// An open job: the machine and the files it points at, then its steps.
    fn job_body(&self, job: &Job, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut facts: Vec<AnyElement> = Vec::new();
        if let Some(runner) = &job.runner {
            facts.push(fact(Lucide::Server, runner.clone()).into_any_element());
        }
        facts.extend(self.job_files(job, cx));
        let steps: Vec<AnyElement> = job
            .steps
            .iter()
            .map(|step| self.step(job, step, window, cx))
            .collect();
        v_flex()
            .w_full()
            .min_w_0()
            .border_t_1()
            .border_color(color::border_subtle())
            .when(!facts.is_empty(), |body| {
                body.child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_x(space::s3())
                        .gap_y(space::s1())
                        .px(space::s3())
                        .pt(space::s2())
                        .items_center()
                        .text_size(text::xs())
                        .children(facts),
                )
            })
            .child(if steps.is_empty() {
                card_note("No steps yet")
            } else {
                v_flex()
                    .w_full()
                    .py(space::s1())
                    .children(steps)
                    .into_any_element()
            })
            .into_any_element()
    }

    /// Annotation paths are the files a job points back to in this checkout.
    /// Keep them with the open job so the log and source stay together.
    fn job_files(&self, job: &Job, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut seen = HashSet::new();
        let annotations = self.read.as_ref().map_or(&[][..], |read| &read.annotations);
        annotations
            .iter()
            .filter(|(name, _)| name == &job.name)
            .filter_map(|(_, annotation)| {
                if annotation.path.is_empty()
                    || annotation.path == ".github"
                    || !seen.insert(annotation.path.as_str())
                {
                    return None;
                }
                let path = self.local(&annotation.path, cx)?;
                let line = (annotation.start_line > 0).then_some(annotation.start_line);
                Some(file_link(
                    SharedString::from(format!("run-job-file-{}-{}", job.id, annotation.path)),
                    annotation.path.clone(),
                    path,
                    line,
                    cx,
                ))
            })
            .collect()
    }

    fn step(
        &self,
        job: &Job,
        step: &JobStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (job_id, number) = (job.id, step.number);
        let key = (job_id, number);
        let open = self.open_steps.is_open(&key);
        let face = verdict(step.status, step.conclusion);
        let id = format!("run-step-{job_id}-{number}");
        let head = h_flex()
            .id(SharedString::from(id.clone()))
            .w_full()
            .min_w_0()
            .h(tokens::github::STEP_ROW)
            .pl(space::s6())
            .pr(space::s3())
            .gap(space::s2())
            .items_center()
            .text_size(text::sm())
            .clickable_row()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_step(job_id, number, cx)))
            .child(ui::chevron(
                SharedString::from(format!("{id}-chevron")),
                open,
            ))
            .child(face.mark(SharedString::from(format!("{id}-mark")), 14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if face.quiet {
                        color::text_tertiary()
                    } else {
                        color::text()
                    })
                    .child(step.name.clone()),
            )
            .children(
                time_of(step.status, step.started_at, step.completed_at)
                    .filter(|_| !face.quiet)
                    .map(|took| {
                        div()
                            .flex_shrink_0()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(took)
                    }),
            );
        let content = self
            .open_steps
            .draws(&key)
            .then(|| self.step_log(job, step, window, cx));
        v_flex()
            .w_full()
            .min_w_0()
            .child(head)
            .child(fold(format!("{id}-fold"), open, content, window, cx))
            .into_any_element()
    }

    fn step_log(
        &self,
        job: &Job,
        step: &JobStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = |mark: Option<AnyElement>, words: AnyElement, action: Option<Button>| {
            h_flex()
                .w_full()
                .min_w_0()
                .px(space::s6())
                .py(space::s3())
                .gap(space::s2())
                .items_center()
                .bg(color::sunken())
                .border_t_1()
                .border_color(color::border_subtle())
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .children(mark)
                .child(div().min_w_0().child(words))
                .children(action)
                .into_any_element()
        };
        let plain = |words: &str| div().child(words.to_owned()).into_any_element();
        if job.status != RunStatus::Completed {
            return note(
                None,
                plain("GitHub has the log once the whole job finishes."),
                None,
            );
        }
        let (job_id, key) = (job.id, format!("run-log-{}-{}", job.id, step.number));
        let retry = || {
            Button::new(SharedString::from(format!("{key}-retry")))
                .label("Try again")
                .retry()
                .ghost()
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| this.retry_log(job_id, cx)))
        };
        match self.logs.get(&job.id) {
            // Nothing is reading it: say so rather than look busy.
            None => {
                let why = match self.store.read(cx).client(cx) {
                    Ok(_) => "The log hasn't been read.".into(),
                    Err(why) => why,
                };
                note(None, plain(&why), Some(retry()))
            }
            Some(LogState::Loading { .. }) => note(
                Some(glyph(
                    SharedString::from(format!("{key}-reading")),
                    Glyph::Read,
                    15.,
                    color::text_tertiary(),
                )),
                shimmer(
                    SharedString::from(format!("{key}-reading-words")),
                    "Reading the log",
                    color::text_tertiary(),
                    color::text(),
                    0.,
                ),
                None,
            ),
            Some(LogState::Failed { note: why, .. }) => note(
                Some(
                    crate::ui::glyph::resting(Glyph::Error, 15., color::danger())
                        .into_any_element(),
                ),
                plain(why),
                Some(retry()),
            ),
            Some(LogState::Ready(log)) if log.step(step.number).is_empty() => {
                note(None, plain("Nothing logged."), None)
            }
            Some(LogState::Ready(log)) => log_view(
                key.into(),
                log,
                step.number,
                step.check_state() == CheckState::Failure,
                window,
                cx,
            ),
        }
    }
}
