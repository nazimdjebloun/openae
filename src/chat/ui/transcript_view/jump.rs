//! The way back down: a round button over the end of the transcript while
//! the reader is above it. It says so when something came in meanwhile.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, Context, FontWeight, Role, TestSupportExt as _, div,
};

use super::TranscriptView;
use crate::ui::glyph::{on, pop, swap};
use crate::ui::tokens;
use crate::ui::{color, size, space, text, tight};

const GROUP: &str = "jump-latest";

impl TranscriptView {
    pub(super) fn jump_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let scroller = self.scroller.read(cx);
        let shown = scroller.is_scrolled_up();
        if !shown {
            self.unseen = false;
        }
        let unseen = self.unseen;
        let view = cx.weak_entity();
        h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom(space::s3())
            .justify_center()
            .with_spring("jump-latest-in", pop(on(shown)), move |slot, v| {
                if v < 0.02 {
                    return slot;
                }
                let view = view.clone();
                let arrow = Icon::new(IconName::ArrowDown)
                    .size(tokens::chat::JUMP_ICON)
                    .text_color(if unseen {
                        color::accent()
                    } else {
                        color::text_secondary()
                    });
                let button = h_flex()
                    .id("jump-latest")
                    .test_support()
                    .group(GROUP)
                    .role(Role::Button)
                    .aria_label("Jump to latest")
                    .tab_index(0)
                    .relative()
                    .top(tokens::chat::JUMP_RISE * (1. - v))
                    .opacity(v.min(1.))
                    .h(size::control_lg())
                    .min_w(size::control_lg())
                    .justify_center()
                    .items_center()
                    .when(unseen, |button| {
                        button.pl(tokens::chat::JUMP_LEFT).pr(space::s3())
                    })
                    .gap(tight::LG)
                    .rounded_full()
                    .occlude()
                    .bg(color::overlay())
                    .border_1()
                    .border_color(color::border())
                    .shadow_md()
                    .cursor_pointer()
                    .hover(|button| button.border_color(color::text_tertiary()))
                    .active(|button| button.bg(color::dialog()))
                    .focus_visible(|button| button.border_color(color::accent()))
                    .on_click(move |_, _, cx| {
                        view.update(cx, |view, cx| view.scroll_to_latest(cx)).ok();
                    })
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .group_hover(GROUP, |arrow| arrow.top(tight::XXS))
                            .child(arrow),
                    )
                    .children(unseen.then(|| {
                        swap(
                            "jump-latest-new".to_owned(),
                            div()
                                .text_size(text::sm())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::text())
                                .child("New output"),
                        )
                    }));
                // The words say enough.
                slot.child(if unseen {
                    button
                } else {
                    button.tooltip(|window, cx| Tooltip::new("Jump to latest").build(window, cx))
                })
            })
            .into_any_element()
    }
}
