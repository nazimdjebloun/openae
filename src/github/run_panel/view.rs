//! The run page around its jobs: the header, what failed, the annotations
//! and the artifacts.

use forge::{Annotation, AnnotationLevel, Artifact, CheckState, Job, RunStatus, WorkflowRun};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, Rgba, SharedString, div};

use super::jobs::failed_step;
use super::rows::{bytes, file_link, took};
use super::{Read, RunEvent, RunPanel};
use crate::github::panel::since;
use crate::github::widgets::{
    Head, banner, copy_pill, fact, group_label, link, person, ruled, short_sha, tab_header, verdict,
};
use crate::ui::glyph::{Glyph, resting};
use crate::ui::tokens;
use crate::ui::{self, Button, InteractionExt as _, color, fonts, size, space, text, tight};

/// Annotations shown before the rest are asked for.
const ANNOTATIONS_SHOWN: usize = 5;
/// Lines of an annotation's message shown.
const MESSAGE_LINES: usize = 12;

fn level_face(level: AnnotationLevel) -> (Glyph, Rgba) {
    match level {
        AnnotationLevel::Failure => (Glyph::Error, color::danger()),
        AnnotationLevel::Warning => (Glyph::Error, color::warning()),
        AnnotationLevel::Notice => (Glyph::Ask, color::info()),
    }
}

impl RunPanel {
    /// What ran: the commit's or pull request's title, how it stands, then
    /// the workflow, where it ran from, who started it and how long it took.
    pub(super) fn header(&self, run: &WorkflowRun, cx: &mut Context<Self>) -> AnyElement {
        let face = verdict(run.status, run.conclusion);
        let mut facts: Vec<AnyElement> = Vec::new();
        // The workflow, which leads to its file when it is checked out.
        let workflow = match run.attempt {
            0 | 1 => run.name.clone(),
            attempt => format!("{}, attempt {attempt}", run.name),
        };
        let file = run
            .workflow_path
            .as_deref()
            .and_then(|path| self.local(path, cx));
        facts.push(match file {
            Some(file) => file_link("run-workflow", workflow, file, None, cx),
            None => fact(Lucide::Workflow, workflow).into_any_element(),
        });
        if let Some(branch) = &run.branch {
            facts.push(
                copy_pill(
                    "run-branch",
                    Lucide::GitBranch,
                    branch.clone(),
                    branch.clone(),
                )
                .into_any_element(),
            );
        }
        facts.push(
            copy_pill(
                "run-sha",
                Lucide::GitCommitHorizontal,
                short_sha(&run.sha),
                run.sha.clone(),
            )
            .into_any_element(),
        );
        facts.extend(run.pulls.iter().map(|&number| {
            link(
                ("run-pull", number as usize),
                Lucide::GitPullRequest,
                format!("#{number}"),
                cx.listener(move |_, _, _, cx| cx.emit(RunEvent::OpenPullRequest(number))),
            )
            .into_any_element()
        }));
        facts.extend(
            run.actor
                .as_ref()
                .map(|actor| person(actor).into_any_element()),
        );
        // A pull request's link already says what started it.
        if run.pulls.is_empty() {
            facts.push(fact(Lucide::Zap, event_words(&run.event)).into_any_element());
        }
        facts.push(fact(Lucide::Clock, since(run.started_at)).into_any_element());
        if run.status == RunStatus::Completed
            && let Some(took) = took(run.started_at, run.updated_at)
        {
            facts.push(fact(Lucide::Timer, took).into_any_element());
        }
        let (url, copied) = (run.url.clone(), run.url.clone());
        let title = if run.title.is_empty() {
            run.name.clone()
        } else {
            run.title.clone()
        };
        tab_header(Head {
            id: "run",
            state: face.chip("run-state"),
            title: title.into(),
            number: format!("#{}", run.number),
            updating: self.reads.going(),
            tools: vec![
                ui::icon_button("run-refresh", Lucide::RefreshCw, "Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                    .into_any_element(),
                ui::copy_button("run-copy", "Copy link", move |_| copied.clone())
                    .into_any_element(),
                ui::icon_button("run-web", Lucide::ExternalLink, "Open on GitHub")
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .into_any_element(),
            ],
            facts,
            actions: self.run_buttons(run, cx),
        })
    }

    /// The failure up front: how much failed, where it starts, and the way
    /// there.
    pub(super) fn failure(&self, read: &Read, cx: &mut Context<Self>) -> Option<AnyElement> {
        let failed: Vec<&Job> = read
            .jobs
            .iter()
            .filter(|job| job.check_state() == CheckState::Failure)
            .collect();
        let first = failed.first()?;
        let title = match (failed.len(), read.jobs.len()) {
            (1, 1) => "The job failed".to_owned(),
            (failed, all) => format!("{failed} of {all} jobs failed"),
        };
        let place = match failed_step(first) {
            Some(step) => format!("{}, at {}", first.name, step.name),
            None => first.name.clone(),
        };
        let detail = if failed.len() > 1 {
            format!("First: {place}")
        } else {
            place
        };
        Some(banner(
            "run-failure",
            color::danger(),
            resting(Glyph::Error, 18., color::danger()).into_any_element(),
            title,
            Some(detail.into()),
            Some(
                Button::new("run-expand-failed")
                    .label("Jump to failure")
                    .icon(Lucide::ArrowDown)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.jump_to_failure(cx)))
                    .into_any_element(),
            ),
        ))
    }

    /// What the jobs said about files' lines, errors first.
    pub(super) fn annotations(
        &self,
        annotations: &[(String, Annotation)],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if annotations.is_empty() {
            return None;
        }
        let rank = |level: AnnotationLevel| match level {
            AnnotationLevel::Failure => 0,
            AnnotationLevel::Warning => 1,
            AnnotationLevel::Notice => 2,
        };
        let mut sorted: Vec<&(String, Annotation)> = annotations.iter().collect();
        sorted.sort_by_key(|(_, annotation)| rank(annotation.level));
        let worst = level_face(sorted[0].1.level).1;
        let count = sorted.len();
        if !self.all_annotations {
            sorted.truncate(ANNOTATIONS_SHOWN);
        }
        let hidden = count - sorted.len();
        let rows: Vec<_> = sorted
            .into_iter()
            .enumerate()
            .map(|(ix, (job, annotation))| self.annotation(ix, job, annotation, cx))
            .collect();
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(space::s2())
                .child(group_label("Annotations", count, worst))
                .child(ruled(rows))
                .when(hidden > 0, |column| {
                    column.child(
                        h_flex().child(
                            Button::new("run-annotations-all")
                                .label(format!("Show {hidden} more"))
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.all_annotations = true;
                                    cx.notify();
                                })),
                        ),
                    )
                })
                .into_any_element(),
        )
    }

    fn annotation(
        &self,
        ix: usize,
        job: &str,
        annotation: &Annotation,
        cx: &Context<Self>,
    ) -> gpui_kit::Div {
        let (kind, tint) = level_face(annotation.level);
        // `.github` (or nothing) means the run itself, not a file.
        let about_file = !annotation.path.is_empty() && annotation.path != ".github";
        let place = if annotation.start_line > 0 && annotation.end_line > annotation.start_line {
            format!(
                "{}:{}–{}",
                annotation.path, annotation.start_line, annotation.end_line
            )
        } else if annotation.start_line > 0 {
            format!("{}:{}", annotation.path, annotation.start_line)
        } else {
            annotation.path.clone()
        };
        let line = (annotation.start_line > 0).then_some(annotation.start_line);
        let place = about_file.then(|| match self.local(&annotation.path, cx) {
            Some(local) => file_link(("run-annotation", ix), place, local, line, cx),
            None => fact(Lucide::FileCode, place).into_any_element(),
        });
        let mut lines = annotation.message.lines();
        let message = lines
            .by_ref()
            .take(MESSAGE_LINES)
            .map(|line| div().w_full().min_w_0().child(line.to_owned()))
            .collect::<Vec<_>>();
        let more = lines.count();
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .px(space::s3())
            .py(space::s2())
            .gap(space::s3())
            .child(
                div()
                    .pt(tight::XXS)
                    .flex_shrink_0()
                    .child(resting(kind, 15., tint)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space::s1())
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .min_h(size::control_xs())
                            .gap(space::s2())
                            .items_center()
                            .text_size(text::sm())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color::text())
                                    .child(
                                        annotation.title.clone().unwrap_or_else(|| job.to_owned()),
                                    ),
                            )
                            .when(annotation.title.is_some(), |head| {
                                head.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(text::xs())
                                        .text_color(color::text_tertiary())
                                        .child(job.to_owned()),
                                )
                            })
                            .child(div().flex_1())
                            .children(place),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .font_family(fonts::code())
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .children(message)
                            .when(more > 0, |message| {
                                message.child(
                                    div()
                                        .text_color(color::text_tertiary())
                                        .child(format!("… {more} more lines in the log")),
                                )
                            }),
                    ),
            )
    }

    /// The files the run kept. A click downloads one.
    pub(super) fn artifacts(
        &self,
        artifacts: &[Artifact],
        run_url: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if artifacts.is_empty() {
            return None;
        }
        let page = format!("{run_url}#artifacts");
        let rows: Vec<_> = artifacts
            .iter()
            .enumerate()
            .map(|(ix, artifact)| self.artifact(ix, artifact, page.clone(), cx))
            .collect();
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(space::s2())
                .child(group_label(
                    "Artifacts",
                    artifacts.len(),
                    color::text_tertiary(),
                ))
                .child(ruled(rows))
                .into_any_element(),
        )
    }

    fn artifact(
        &self,
        ix: usize,
        artifact: &Artifact,
        page: String,
        cx: &Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let expired = artifact.expired;
        let (id, name) = (artifact.id, artifact.name.clone());
        let quiet = |words: String| {
            div()
                .flex_shrink_0()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(words)
        };
        h_flex()
            .id(("run-artifact", ix))
            .w_full()
            .min_w_0()
            .h(size::control_xl())
            .px(space::s3())
            .gap(space::s3())
            .items_center()
            .text_size(text::sm())
            .when(!expired, |row| {
                row.clickable_row()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.download(id, name.clone(), window, cx);
                    }))
                    .tooltip(|window, cx| Tooltip::new("Download").build(window, cx))
            })
            .child(
                Icon::new(Lucide::Package)
                    .size(size::icon_md())
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if expired {
                        color::text_tertiary()
                    } else {
                        color::text()
                    })
                    .child(artifact.name.clone()),
            )
            .child(quiet(if expired {
                "Expired".to_owned()
            } else {
                since(artifact.created_at)
            }))
            .child(
                quiet(bytes(artifact.size))
                    .w(tokens::github::ARTIFACT_SIZE)
                    .text_right(),
            )
            .child(
                ui::icon_button(
                    ("run-artifact-page", ix),
                    Lucide::ExternalLink,
                    "Open on GitHub",
                )
                .compact()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&page);
                }),
            )
    }
}

/// What started the run.
fn event_words(event: &str) -> SharedString {
    match event {
        "push" => "push".into(),
        "pull_request" | "pull_request_target" => "pull request".into(),
        "workflow_dispatch" => "by hand".into(),
        "schedule" => "on schedule".into(),
        other => other.replace('_', " ").into(),
    }
}
