//! The card above a list for the checked-out branch: its pull request, or
//! where to make one, or its newest CI run. It is what most visits to the
//! panel are for, so it never has to be looked for.

use forge::{CheckState, CheckSummary, PrState, PullRequest, WorkflowRun};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, SharedString, Window, div};

use super::rows::{checks_short, pr_icon, since_short};
use crate::github::run_panel::took;
use crate::github::widgets::{check_meter, check_verdict, framed, verdict};
use crate::ui::{Button, InteractionExt as _, color, fonts, radius, size, space, text, tight};

/// The card's frame: the branch on a quiet line, then `content`.
pub(crate) fn branch_card(branch: &str, content: Div) -> Div {
    framed()
        .mx(space::s2())
        .child(
            h_flex()
                .h(size::control_sm())
                .px(space::s3())
                .gap(tight::LG)
                .items_center()
                // The card's own corners: it doesn't round what it holds.
                .rounded_t(radius::LG)
                .bg(color::hover())
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(
                    Icon::new(Lucide::GitBranch)
                        .size(size::icon_xs())
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(fonts::code())
                        .text_color(color::text_secondary())
                        .child(branch.to_owned()),
                )
                .child(div().flex_shrink_0().child("This branch")),
        )
        .child(content.px(space::s3()).py(space::s2()))
}

/// A mark, a title on up to two lines, and what it says at the right.
fn headline(mark: AnyElement, title: impl Into<SharedString>, end: Option<String>) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(space::s2())
        .child(
            div()
                .flex_shrink_0()
                .h(text::sm() * 1.45)
                .flex()
                .items_center()
                .child(mark),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_clamp(2)
                .text_size(text::sm())
                .line_height(text::sm() * 1.45)
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title.into()),
        )
        .children(end.map(|end| {
            div()
                .flex_shrink_0()
                .text_size(text::xs())
                .line_height(text::sm() * 1.45)
                .text_color(color::text_tertiary())
                .child(end)
        }))
}

fn quiet_line() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_center()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
}

/// The branch's pull request, open or the last one it had, with how far its
/// checks are.
pub(crate) fn pull_card(
    branch: &str,
    pull: &PullRequest,
    checks: Option<CheckSummary>,
    opened: bool,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let (icon, tint) = pr_icon(pull);
    let state = match (pull.state, pull.draft) {
        (PrState::Merged, _) => "Merged",
        (PrState::Closed, _) => "Closed",
        (PrState::Open, true) => "Draft",
        (PrState::Open, false) => "Open",
    };
    let checks =
        checks.filter(|summary| summary.state() != CheckState::None && pull.state == PrState::Open);
    let content = v_flex()
        .gap(space::s1())
        .child(headline(
            Icon::new(icon)
                .size(size::icon_md())
                .text_color(tint)
                .into_any_element(),
            pull.title.clone(),
            None,
        ))
        .child(
            quiet_line()
                .child(div().flex_shrink_0().text_color(tint).child(state))
                .child(div().flex_shrink_0().child(format!("#{}", pull.number)))
                .child(div().flex_1())
                .children(checks.map(|summary| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(check_verdict(summary.state()).tint)
                        .child(checks_short(&summary))
                })),
        )
        .children(checks.map(|summary| {
            div()
                .pt(space::s1())
                .child(check_meter("github-branch-checks", &summary))
        }));
    branch_card(branch, content)
        .id("github-branch-pr")
        .when(opened, |card| card.bg(color::raised()))
        .clickable_row()
        .on_click(move |_, window, cx| on_open(window, cx))
        .into_any_element()
}

/// A branch that has never had a pull request, and the way to one.
pub(crate) fn missing_pull_card(
    branch: &str,
    on_create: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let content = h_flex()
        .gap(space::s2())
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child("No pull request yet"),
        )
        .child(
            Button::new("github-branch-new-pr")
                .label("Create")
                .icon(Lucide::GitPullRequestArrow)
                .small()
                .primary()
                .on_click(move |_, window, cx| on_create(window, cx)),
        );
    branch_card(branch, content).into_any_element()
}

/// The branch's newest CI run.
pub(crate) fn run_card(
    branch: &str,
    run: &WorkflowRun,
    opened: bool,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let face = verdict(run.status, run.conclusion);
    let took = took(run.started_at, run.updated_at).filter(|_| !face.moving && !face.quiet);
    let content = v_flex()
        .gap(space::s1())
        .child(headline(
            face.mark("github-branch-run-mark", 15.),
            run.title.clone(),
            Some(since_short(run.updated_at)),
        ))
        .child(
            quiet_line()
                .child(face.line("github-branch-run"))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("{} #{}", run.name, run.number)),
                )
                .child(div().flex_1())
                .children(took.map(|took| div().flex_shrink_0().child(took))),
        );
    branch_card(branch, content)
        .id("github-branch-run")
        .when(opened, |card| card.bg(color::raised()))
        .clickable_row()
        .on_click(move |_, window, cx| on_open(window, cx))
        .into_any_element()
}
