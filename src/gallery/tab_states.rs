//! Every state a chat's tab can be in, in real tabs, and one tab walking
//! through them.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, SharedString, div, px};

use super::exhibit;
use super::motion::Motion;
use crate::chat::panel::tab_mark::TabMark;
use crate::chat::ui::brand::Harness;
use crate::ui::{Button, TabEnd, color, radius, size, space, tab, text};

fn name(state: TabMark) -> &'static str {
    match state {
        TabMark::Idle => "Idle",
        TabMark::Draft => "Draft",
        TabMark::Working => "Working",
        TabMark::Retrying => "Trying again",
        TabMark::Permission => "Needs permission",
        TabMark::Question => "Has a question",
        TabMark::Waiting => "Waiting on agents",
        TabMark::Limit => "Limit hit",
        TabMark::Queued => "Queued",
        TabMark::Failed => "Failed",
        TabMark::Interrupted => "Interrupted",
        TabMark::Done => "Done",
    }
}

fn chat_tab(id: &str, state: TabMark) -> impl IntoElement {
    let face = h_flex()
        .gap(space::s1())
        .items_center()
        .flex_shrink_0()
        .child(state.draw(id))
        .child(Harness::Claude.logo(size::icon_sm()));
    let id = SharedString::from(format!("tab-{id}"));
    tab(id, "Rework the sidebar", true, face, TabEnd::default())
}

fn labelled(state: TabMark, tab: impl IntoElement) -> Div {
    h_flex()
        .h(px(40.))
        .items_center()
        .text_size(text::sm())
        .child(
            div()
                .w(px(150.))
                .flex_shrink_0()
                .text_color(color::text_secondary())
                .child(name(state)),
        )
        .child(tab)
}

pub(super) fn tab_states(at: usize, cx: &mut Context<Motion>) -> Div {
    let state = TabMark::ALL[at % TabMark::ALL.len()];
    let walk = labelled(state, chat_tab("walk", state))
        .w_full()
        .h(px(52.))
        .px(space::s3())
        .rounded(radius::LG)
        .bg(color::sunken())
        .child(div().flex_1())
        .child(
            Button::new("tab-walk-next")
                .label("Next state")
                .secondary()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab_state += 1;
                    cx.notify();
                })),
        );
    let all = TabMark::ALL.into_iter().enumerate().map(|(ix, state)| {
        labelled(state, chat_tab(&format!("state-{ix}"), state))
            .w(px(400.))
            .px(space::s3())
    });
    exhibit(
        "Chat tab states",
        v_flex()
            .w_full()
            .min_w_0()
            .gap(space::s3())
            .child(walk)
            .child(h_flex().w_full().flex_wrap().children(all)),
    )
}
