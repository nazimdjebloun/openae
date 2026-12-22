//! The drawer that rises out of the composer's top edge: what the agent asks
//! for, a message that can't go out yet, and a staged or running switch.
//!
//! It is a little narrower than the composer and stands on its top line, so
//! the two read as one piece. Its height is on a spring: it slides out from
//! behind the composer, follows what it holds as that changes, and slides
//! back in once it is empty.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Pixels, Rgba, Window, canvas, div, linear_color_stop,
    linear_gradient, px,
};

use crate::chat::ui::composer::CARD_RADIUS;
use crate::ui::glyph::snap;
use crate::ui::tokens::{color, radius, space};

/// How much narrower than the composer it is on either side: past the
/// composer's round corners, so it stands on the straight part of its edge.
const INSET: f32 = 6.;
/// The line along its top.
const EDGE: Pixels = px(1.);
/// How far down the color of a request reaches.
const GLOW: Pixels = px(72.);

/// What the drawer holds, from the top down, and the color of its edge.
#[derive(Default)]
pub(super) struct Drawer {
    parts: Vec<AnyElement>,
    /// The color of what waits for the user in it.
    asks: Option<Rgba>,
}

impl Drawer {
    pub(super) fn part(mut self, part: Option<impl IntoElement>) -> Self {
        self.parts.extend(part.map(IntoElement::into_any_element));
        self
    }

    pub(super) fn asks(mut self, asks: Option<Rgba>) -> Self {
        self.asks = asks;
        self
    }

    /// The drawer, to be placed right on top of the composer's card.
    pub(super) fn render(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let empty = self.parts.is_empty();
        // The height of what it holds, as last laid out. Unknown while a chat
        // opens with something in the drawer: that is there from the start.
        let state = window.use_keyed_state("chat-drawer-height", cx, |_, _| {
            empty.then_some(Pixels::ZERO)
        });
        let known = *state.read(cx);
        let target = if empty {
            Some(Pixels::ZERO)
        } else {
            known.map(|height| height + EDGE)
        };
        let measured = state.clone();
        let ruled = self.parts.into_iter().enumerate().map(|(ix, part)| {
            div()
                .w_full()
                .min_w_0()
                .px(space::s3())
                .py(space::s2())
                .when(ix > 0, |part| {
                    part.border_t_1().border_color(color::separator())
                })
                .child(part)
        });
        let content = div()
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .children(ruled)
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let height = bounds.size.height;
                        if *measured.read(cx) != Some(height) {
                            measured.update(cx, |known, _| *known = Some(height));
                            window.request_animation_frame();
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        // A breath of color coming down from the top, and an edge no firmer
        // than the composer's.
        let edge: Rgba = match self.asks {
            Some(tint) => tint.opacity(0.14),
            None => color::border_subtle(),
        };
        let glow = self.asks.map(|tint| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(GLOW)
                .rounded_t(radius::XL - EDGE)
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(tint.opacity(0.09), 0.),
                    linear_color_stop(tint.opacity(0.), 1.),
                ))
        });
        let shell = v_flex()
            .relative()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .rounded_t(radius::XL)
            .border_t(EDGE)
            .border_l_1()
            .border_r_1()
            .border_color(edge)
            .bg(color::raised())
            .children(glow)
            .children((!empty).then_some(content));
        let Some(target) = target else {
            return inset(shell).into_any_element();
        };
        inset(shell.with_spring(
            "chat-drawer",
            snap(f32::from(target)).with_epsilon(0.05),
            |shell, height| {
                if height < 0.5 {
                    // Not even its edge shows.
                    shell.h_0().invisible()
                } else {
                    shell.h(px(height))
                }
            },
        ))
        .into_any_element()
    }
}

fn inset(shell: impl IntoElement) -> impl IntoElement {
    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .px(CARD_RADIUS + px(INSET))
        .child(shell)
}
