//! The sub-agents and background work a step started, in the conversation
//! where they were asked for.

use agent::activity::ActivityStatus;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Role, SharedString, TestSupportExt as _, WeakEntity, Window, div,
    px, relative,
};

use super::{
    ActivityPage, MARK, RowView, TranscriptEvent, TranscriptView, quiet_time, step, step_line,
};
use crate::chat::ui::activity_monitor::{agents_label, now_ms, step_mark, summarize_steps};
use crate::chat::ui::transcript::{AgentStep, AgentsBlock};
use crate::ui::glyph::{Glyph, glyph, resting, shimmer, swap};
use crate::ui::{self, color, radius, space, text, tight};
use crate::when;

/// How many sub-agents a block lists; the panel has the rest.
const AGENTS_LISTED: usize = 8;

impl RowView {
    /// The sub-agents and background work a step started: one line for all
    /// of them, and each under it with what it is doing now.
    pub(super) fn agents(
        &self,
        block: &AgentsBlock,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let working = block.working();
        // Finished work folds itself away; a click overrules either way.
        let open = (working > 0) != self.opened.turned_groups.contains(&block.key);
        let now = now_ms();
        let label = agents_label(&block.agents);
        let (mark, words): (AnyElement, AnyElement) = if working > 0 {
            (
                glyph(
                    SharedString::from(format!("agents-mark-{}", block.key)),
                    Glyph::Agents(working.min(6) as u8),
                    MARK,
                    color::accent(),
                ),
                shimmer(
                    SharedString::from(format!("agents-words-{}", block.key)),
                    label.clone(),
                    color::text_secondary(),
                    color::text(),
                    0.,
                ),
            )
        } else {
            let mark = summarize_steps(&block.agents).ending_mark();
            let tint = if mark == Glyph::Error {
                color::danger()
            } else {
                color::text_tertiary()
            };
            (
                resting(mark, MARK, tint).into_any_element(),
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color::text_secondary())
                    .child(label.clone())
                    .into_any_element(),
            )
        };
        let (fold_view, fold_key) = (self.view.clone(), block.key.clone());
        let all_view = self.view.clone();
        let header = step_line()
            .child(
                h_flex()
                    .id(SharedString::from(format!("agents-fold-{}", block.key)))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_expanded(open)
                    .flex_1()
                    .min_w_0()
                    .gap(space::s2())
                    .items_center()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        fold_view
                            .update(cx, |view, cx| view.toggle_block(&fold_key, cx))
                            .ok();
                    })
                    .child(mark)
                    .child(swap(format!("agents-{}-{label}", block.key), words))
                    .child(ui::chevron(
                        SharedString::from(format!("agents-chevron-{}", block.key)),
                        open,
                    )),
            )
            .child(
                div()
                    .id("activity-strip-counter")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Open activity panel")
                    .tab_index(0)
                    .flex_shrink_0()
                    .px(space::s2())
                    .py(tight::XXS)
                    .rounded(radius::MD)
                    .cursor_pointer()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .hover(|link| link.bg(color::hover()).text_color(color::text()))
                    .focus_visible(|link| link.bg(color::selected()))
                    .aria_expanded(self.beside == Some(None))
                    .when(self.beside == Some(None), |link| {
                        link.bg(color::selected()).text_color(color::text())
                    })
                    .on_click(move |click, _, cx| toggle_activity(&all_view, None, click, cx))
                    .child("Details"),
            );
        let body = ui::unfold(
            format!("agents-body-{}", block.key),
            open,
            window,
            cx,
            |_, _| {
                // The ones still going come first; the panel has the rest.
                let mut agents: Vec<&AgentStep> = block.agents.iter().collect();
                agents.sort_by_key(|agent| !agent.status.is_active());
                let left = agents.len().saturating_sub(AGENTS_LISTED);
                let shown = agents.len() - left;
                let more_view = self.view.clone();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .children(
                        agents[..shown]
                            .iter()
                            .enumerate()
                            .map(|(at, agent)| self.agent(at, agent, at + 1 < shown, now)),
                    )
                    .children((left > 0).then(|| {
                        step_line()
                            .id("activity-strip-more")
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Show all activity")
                            .rounded(radius::MD)
                            .cursor_pointer()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .hover(|row| row.bg(color::hover()).text_color(color::text()))
                            .on_click(move |click, _, cx| {
                                toggle_activity(&more_view, None, click, cx);
                            })
                            .child(div().w(px(MARK)).flex_shrink_0())
                            .child(format!("{left} more"))
                    }))
                    .into_any_element()
            },
        );
        v_flex()
            .w_full()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// One sub-agent or background task. A click opens it in the panel, and
    /// another one closes that again.
    fn agent(&self, at: usize, agent: &AgentStep, joined: bool, now: i64) -> AnyElement {
        let mark = step_mark("agent", agent);
        let active = agent.status.is_active();
        let detail = (!agent.detail.is_empty()).then(|| {
            let line = div().min_w_0().flex_1().text_size(text::xs());
            if active {
                line.child(swap(
                    format!("agent-doing-{}-{}", agent.id, agent.detail),
                    shimmer(
                        SharedString::from(format!("agent-words-{}", agent.id)),
                        agent.detail.clone(),
                        color::text_tertiary(),
                        color::text_secondary(),
                        (at as f32 * 0.37).fract(),
                    ),
                ))
            } else {
                line.truncate()
                    .text_color(if agent.status == ActivityStatus::Failed {
                        color::danger()
                    } else {
                        color::text_tertiary()
                    })
                    .child(agent.detail.clone())
            }
        });
        let (view, id) = (self.view.clone(), agent.id.clone());
        let beside = matches!(&self.beside, Some(Some(shown)) if *shown == id);
        step(joined)
            .child(
                step_line()
                    .id(SharedString::from(format!(
                        "activity-strip-row-{}",
                        agent.id
                    )))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("Show details for {}", agent.title))
                    .aria_expanded(beside)
                    .tab_index(0)
                    .rounded(radius::MD)
                    .cursor_pointer()
                    .when(beside, |row| row.bg(color::selected()))
                    .when(!beside, |row| row.hover(|row| row.bg(color::hover())))
                    .active(|row| row.bg(color::pressed()))
                    .focus_visible(|row| row.bg(color::selected()))
                    .on_click(move |click, _, cx| {
                        toggle_activity(&view, Some(id.clone()), click, cx);
                    })
                    .child(mark)
                    .child(
                        div()
                            .flex_shrink(1.)
                            .min_w_0()
                            // Alone, it has the whole line.
                            .when(detail.is_some(), |title| title.max_w(relative(0.6)))
                            .truncate()
                            .text_color(if active {
                                color::text()
                            } else {
                                color::text_secondary()
                            })
                            .child(agent.title.clone()),
                    )
                    .child(detail.unwrap_or_else(|| div().flex_grow(1.)))
                    .children(
                        agent
                            .seconds(now)
                            .map(|seconds| quiet_time(when::elapsed(seconds))),
                    ),
            )
            .into_any_element()
    }
}

fn toggle_activity(
    view: &WeakEntity<TranscriptView>,
    page: ActivityPage,
    click: &ClickEvent,
    cx: &mut App,
) {
    // The second half of a double click would close what the first opened.
    if click.click_count() > 1 {
        return;
    }
    view.update(cx, |_, cx| cx.emit(TranscriptEvent::ToggleActivity(page)))
        .ok();
}
