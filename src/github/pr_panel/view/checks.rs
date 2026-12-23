//! The checks tab: how the lot stands, then each check, what failed first.

use forge::{CheckRun, CheckState, CheckSummary, RunConclusion};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, FontWeight, SharedString, Stateful, div};

use super::{CONTENT_WIDTH, PullRequestPanel, Read, standing_in};
use crate::github::panel::checks_words;
use crate::github::pr_panel::PullRequestEvent;
use crate::github::run_panel::took;
use crate::github::widgets::{
    check_meter, check_verdict, framed, group_label, page, ruled, skeleton_cards, verdict,
};
use crate::ui::tokens;
use crate::ui::{InteractionExt as _, color, size, space, text};

/// The groups checks are listed in, in the order they want looking at.
const GROUPS: [&str; 4] = ["Failed", "Running", "Passed", "Skipped"];

fn group_of(check: &CheckRun) -> usize {
    match (check.check_state(), check.conclusion) {
        (_, Some(RunConclusion::Skipped | RunConclusion::Neutral)) => 3,
        (CheckState::Failure, _) => 0,
        (CheckState::Success, _) => 2,
        _ => 1,
    }
}

impl PullRequestPanel {
    /// Each check on the head commit; a CI job opens its run's tab.
    pub(in crate::github::pr_panel) fn checks(
        &self,
        read: &Read,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match standing_in(
            &read.check_runs,
            || skeleton_cards(5),
            "No checks ran on the head commit.",
        ) {
            Some(standing_in) => standing_in,
            None => {
                let runs = read.check_runs.value().map_or(&[][..], Vec::as_slice);
                let mut groups: [Vec<Stateful<Div>>; 4] = Default::default();
                for (ix, check) in runs.iter().enumerate() {
                    groups[group_of(check)].push(self.check_row(ix, check, cx));
                }
                let tints = [
                    color::danger(),
                    color::warning(),
                    color::success(),
                    color::text_tertiary(),
                ];
                v_flex()
                    .gap(space::s4())
                    .children(read.checks.value().map(summary_card))
                    .children(groups.into_iter().enumerate().filter_map(|(ix, rows)| {
                        let count = rows.len();
                        (count > 0).then(|| {
                            v_flex()
                                .gap(space::s1())
                                .child(group_label(GROUPS[ix], count, tints[ix]))
                                .child(ruled(rows))
                        })
                    }))
                    .into_any_element()
            }
        };
        page("pr-checks", &self.checks_scroll, CONTENT_WIDTH, content)
    }

    fn check_row(&self, ix: usize, check: &CheckRun, cx: &Context<Self>) -> Stateful<Div> {
        let face = verdict(check.status, check.conclusion);
        let run = check.actions_run();
        let url = check.details_url.clone().or_else(|| check.url.clone());
        let opens = match (run, &url) {
            (Some(_), _) => "Open the run",
            (None, Some(_)) => "Open its page",
            (None, None) => "",
        };
        let took = took(check.started_at, check.completed_at).filter(|_| !face.quiet);
        h_flex()
            .id(("pr-check", ix))
            .w_full()
            .min_w_0()
            .h(size::control_xl())
            .px(space::s3())
            .gap(space::s3())
            .items_center()
            .text_size(text::sm())
            .when(!opens.is_empty(), |row| {
                row.clickable_row()
                    .tooltip(move |window, cx| Tooltip::new(opens).build(window, cx))
            })
            .on_click(cx.listener(move |_, _, _, cx| match (run, &url) {
                (Some(run), _) => cx.emit(PullRequestEvent::OpenRun(run)),
                (None, Some(url)) => cx.open_url(url),
                (None, None) => {}
            }))
            .child(face.mark(("pr-check-mark", ix), 15.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if face.quiet {
                        color::text_secondary()
                    } else {
                        color::text()
                    })
                    .child(check.name.clone()),
            )
            .children(check.app.clone().map(|app| {
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(app)
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .child(face.line(&format!("pr-check-{ix}"))),
            )
            .child(
                h_flex()
                    .w(tokens::github::CHECK_TIME)
                    .flex_shrink_0()
                    .justify_end()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .children(took),
            )
            .child(
                Icon::new(if run.is_some() {
                    Lucide::ChevronRight
                } else {
                    Lucide::ArrowUpRight
                })
                .size(size::icon_sm())
                .flex_shrink_0()
                .text_color(color::text_tertiary()),
            )
    }
}

/// How the checks stand together: the verdict, the counts, and the split.
fn summary_card(summary: &CheckSummary) -> AnyElement {
    let state = summary.state();
    let face = check_verdict(state);
    let title: SharedString = match state {
        CheckState::Failure if summary.pending > 0 => "Some checks failed, others still run".into(),
        CheckState::Failure => "Some checks failed".into(),
        CheckState::Pending => "Checks are running".into(),
        CheckState::Success => "All checks passed".into(),
        CheckState::None => "No checks".into(),
    };
    framed()
        .p(space::s4())
        .gap(space::s3())
        .child(
            h_flex()
                .gap(space::s3())
                .items_center()
                .child(face.mark("pr-checks-mark", 20.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(text::base())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::text())
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(text::sm())
                                .text_color(color::text_secondary())
                                .child(checks_words(summary)),
                        ),
                ),
        )
        .child(check_meter("pr-checks-meter", summary))
        .into_any_element()
}
