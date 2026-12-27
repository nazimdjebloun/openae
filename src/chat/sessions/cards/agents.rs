//! A thread's working sub-agents: their count in the row, and a line for
//! each under it.

use super::super::data::AgentLine;
use super::super::*;
use super::RowContext;
use crate::ui::glyph::{once, swap};
use crate::ui::motion;
use crate::ui::tight;
use crate::ui::tokens;

/// One sub-agent's line under an opened row, and the gap under the last.
pub(super) const AGENT_LINE: f32 = 24.;
pub(super) const AGENTS_FOOT: f32 = 6.;
/// How many a row lists, so that a crowd doesn't push every other thread
/// away; the side panel has them all.
const LISTED: usize = 8;

/// How many of `count` sub-agents a row lists, and how many lines that
/// takes: one more when some are left out.
pub(super) fn listed(count: usize) -> (usize, usize) {
    if count <= LISTED + 1 {
        (count, count)
    } else {
        (LISTED, LISTED + 1)
    }
}

/// How many sub-agents are working: a dot circling for each, and the
/// number. Clicking it shows them.
pub(super) fn agents_pill(context: &RowContext, id: &str, count: usize) -> AnyElement {
    let open = context.open_agents.contains(id);
    let noun = if count == 1 {
        "sub-agent"
    } else {
        "sub-agents"
    };
    let tip = format!("{count} {noun} working");
    let list = context.list.clone();
    let row_id = id.to_owned();
    h_flex()
        .id(format!("thread-agents-{id}"))
        .role(Role::Button)
        .aria_label(tip.clone())
        .test_support()
        .flex_shrink_0()
        .h(tokens::chat::AGENTS_PILL)
        .pl(tight::SM)
        .pr(tight::LG)
        .gap(tight::SM)
        .items_center()
        .rounded_full()
        .bg(if open {
            color::selected()
        } else {
            color::hover()
        })
        .text_color(color::text_secondary())
        .hover(|pill| pill.bg(color::selected()).text_color(color::text()))
        .active(|pill| pill.bg(color::pressed()))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            list.update(cx, |list, cx| list.toggle_agents(&row_id, cx))
                .ok();
        })
        .child(glyph(
            SharedString::from(format!("thread-orbit-{id}")),
            Glyph::Agents(count.min(6) as u8),
            12.,
            color::text_secondary(),
        ))
        .child(swap(
            format!("thread-count-{id}-{count}"),
            div()
                .line_height(tokens::chat::AGENTS_PILL)
                .child(count.to_string()),
        ))
        .into_any_element()
}

/// The line for the sub-agents a row leaves out. A click opens the thread
/// with all of them in its side panel.
pub(super) fn more_line(context: &RowContext, id: &str, left: usize, spine: Pixels) -> AnyElement {
    let inset = space::s2() + space::s1();
    let open = context.on_store(id, |store, id, cx| store.show_activity(id, None, cx));
    h_flex()
        .id(SharedString::from(format!("agent-more-{id}")))
        .role(Role::Button)
        .aria_label("Show all sub-agents")
        .test_support()
        .w_full()
        .min_w_0()
        .h(px(AGENT_LINE))
        .flex_shrink_0()
        .pl(spine)
        .pr(inset)
        .gap(space::s2())
        .items_center()
        .cursor_pointer()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .rounded(radius::MD)
        .hover(|line| line.bg(color::hover()).text_color(color::text()))
        .active(|line| line.bg(color::pressed()))
        .on_click(move |_, _, cx| open(cx))
        .child(
            div()
                .flex_shrink_0()
                .w(tokens::chat::AGENT_BRANCH)
                .h(size::hairline())
                .bg(color::border()),
        )
        .child(swap(
            format!("agent-more-{id}-{left}"),
            format!("{left} more"),
        ))
        .into_any_element()
}

/// One working sub-agent under an opened row, hanging from the line `spine`
/// in from the row's edge. A click opens the thread with
/// that sub-agent in its side panel.
pub(super) fn agent_line(
    context: &RowContext,
    id: &str,
    ix: usize,
    agent: &AgentLine,
    spine: Pixels,
) -> AnyElement {
    let delay = ix.min(5) as f32 * 0.1;
    let inset = space::s2() + space::s1();
    let line_key = format!("{id}-{}", agent.id);
    let tooltip = agent.title.clone();
    let agent_id = agent.id.clone();
    let open = context.on_store(id, move |store, id, cx| {
        store.show_activity(id, Some(&agent_id), cx);
    });
    h_flex()
        .id(SharedString::from(format!("agent-line-{line_key}")))
        .role(Role::Button)
        .aria_label(format!("Show {}", agent.title))
        .test_support()
        .relative()
        .w_full()
        .min_w_0()
        .h(px(AGENT_LINE))
        .flex_shrink_0()
        .pl(spine)
        .pr(inset)
        .gap(space::s2())
        .items_center()
        .cursor_pointer()
        .text_size(text::xs())
        .text_color(color::text_secondary())
        .rounded(radius::MD)
        .hover(|line| line.bg(color::hover()).text_color(color::text()))
        .active(|line| line.bg(color::pressed()))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(move |_, _, cx| open(cx))
        .child(
            div()
                .flex_shrink_0()
                .w(tokens::chat::AGENT_BRANCH)
                .h(size::hairline())
                .bg(color::border()),
        )
        .child(match agent.provider {
            Some(kind) => Harness::from(kind).logo(px(12.)).into_any_element(),
            None => glyph(
                SharedString::from(format!("agent-glyph-{line_key}-{}", agent.glyph.key())),
                agent.glyph,
                12.,
                color::text_secondary(),
            )
            .into_any_element(),
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(agent.title.clone()),
        )
        .children(agent.state.as_ref().map(|state| {
            div()
                .flex_shrink_0()
                .text_color(color::text_tertiary())
                .child(state.clone())
        }))
        .children(agent.since.map(|since| {
            div()
                .flex_shrink_0()
                .text_color(color::text_tertiary())
                .child(when::elapsed((context.now - since).max(0)))
        }))
        .with_animation(
            SharedString::from(format!("agent-line-in-{line_key}")),
            once(320),
            move |line, t| {
                let shown = 1. - (1. - ((t - delay) / 0.5).clamp(0., 1.)).powi(3);
                line.left(-motion::SLIDE * (1. - shown)).opacity(shown)
            },
        )
        .into_any_element()
}
