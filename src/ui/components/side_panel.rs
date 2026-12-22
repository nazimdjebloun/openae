//! A panel that slides in at the right edge of a view, for what was just
//! clicked, and slides out again.
//!
//! In a wide view it takes its own room and the content beside it moves
//! over. In a narrow one it floats above, over a veil whose click closes
//! it. Either way it follows one spring, so closing it half open turns the
//! motion around. The view keeps a [`SidePanelState`]; [`side_panel`] draws
//! it.

use std::time::{Duration, Instant};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, CursorStyle, Div, MouseButton, MouseDownEvent, Pixels,
    SharedString, TestSupportExt as _, Window, div, px,
};

use crate::ui::glyph::{on, snap};
use crate::ui::tokens::{color, size};

/// How narrow and how wide a panel can be dragged.
const NARROWEST: Pixels = px(300.);
const WIDEST: Pixels = px(760.);
/// The room the content beside a panel needs; with less, the panel floats.
const BESIDE: Pixels = px(440.);
/// The strip of the content that stays in view beside a floating panel.
const PEEK: Pixels = px(36.);
/// How long a closed panel stays drawn: until it has slid out.
pub const SLIDE: Duration = Duration::from_millis(450);

/// A panel's place, as its view keeps it.
pub struct SidePanelState {
    pub open: bool,
    /// When it was last closed.
    closed: Option<Instant>,
    /// The width asked for, by dragging or at first.
    width: Pixels,
    /// The view's own width, once it was laid out.
    room: Pixels,
    /// A resize under way: where the pointer was, and how wide the panel.
    drag: Option<(Pixels, Pixels)>,
}

impl SidePanelState {
    pub fn new(width: Pixels) -> Self {
        Self {
            open: false,
            closed: None,
            width,
            room: px(0.),
            drag: None,
        }
    }

    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.drag = None;
            self.closed = Some(Instant::now());
        }
    }

    /// Whether there is anything of it to see.
    pub fn is_drawn(&self) -> bool {
        self.open || self.closed.is_some_and(|at| at.elapsed() < SLIDE)
    }

    /// Whether it floats over the content rather than beside it.
    fn floats(&self) -> bool {
        self.room > px(0.) && self.room < NARROWEST + BESIDE
    }

    fn drawn_width(&self) -> Pixels {
        if self.room <= px(0.) {
            return self.width;
        }
        let widest = if self.floats() {
            self.room - PEEK
        } else {
            self.room - BESIDE
        };
        self.width.min(widest.max(NARROWEST.min(self.room)))
    }

    /// The view was laid out `room` wide. Says whether the panel has to be
    /// drawn again for it.
    pub fn set_room(&mut self, room: Pixels) -> bool {
        let before = (self.floats(), self.drawn_width());
        self.room = room;
        before != (self.floats(), self.drawn_width())
    }

    /// The pointer took the panel's edge at `x`.
    pub fn grab(&mut self, x: Pixels) {
        self.drag = Some((x, self.drawn_width()));
    }

    /// The pointer moved to `x`. Says whether that changed the width.
    pub fn drag_to(&mut self, x: Pixels) -> bool {
        let Some((from, width)) = self.drag else {
            return false;
        };
        let width = (width + from - x).round().clamp(NARROWEST, WIDEST);
        let changed = width != self.width;
        self.width = width;
        changed
    }

    /// Lets go of the edge, and gives the new width if it was held.
    pub fn release(&mut self) -> Option<Pixels> {
        self.drag.take().map(|_| self.width)
    }
}

/// Draws the panel `state` describes, around `content`, which is `None`
/// once it has slid out. Always give it to the view's row, as its last
/// child, so the spring keeps its place.
pub fn side_panel(
    id: impl Into<SharedString>,
    state: &SidePanelState,
    content: Option<AnyElement>,
    on_grab: impl Fn(Pixels, &mut Window, &mut App) + 'static,
    on_leave: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    let (width, floats) = (state.drawn_width(), state.floats());
    let spring = snap(on(state.open)).with_epsilon(0.001);
    let key = SharedString::from(format!("{id}-slide"));
    let panel = content.map(|content| {
        v_flex()
            .id(id)
            .test_support()
            .occlude()
            .absolute()
            .top_0()
            .bottom_0()
            .w(width)
            .border_l_1()
            .border_color(if state.drag.is_some() {
                color::accent()
            } else {
                color::border_subtle()
            })
            .child(content)
            .child(
                div()
                    .id("side-panel-edge")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(6.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            on_grab(event.position.x, window, cx);
                        },
                    ),
            )
    });
    if !floats {
        return div()
            .relative()
            .flex_shrink_0()
            .h_full()
            .overflow_hidden()
            .children(panel.map(|panel| panel.left_0()))
            .with_spring(key, spring, move |slot, v| slot.w(width * v.clamp(0., 1.)))
            .into_any_element();
    }
    let slot = div().absolute().top_0().bottom_0().right_0();
    let Some(panel) = panel else {
        return slot
            .w_0()
            .with_spring(key, spring, |slot, _| slot)
            .into_any_element();
    };
    let panel = panel.bg(color::overlay()).shadow_lg();
    slot.left_0()
        .overflow_hidden()
        .with_spring(key, spring, move |slot, v| {
            let v = v.clamp(0., 1.);
            slot.child(
                div()
                    .id("side-panel-veil")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(color::window_opaque().opacity(0.55 * v))
                    .on_click(move |_, window, cx| on_leave(window, cx)),
            )
            .child(panel.right(-width * (1. - v)))
        })
        .into_any_element()
}

/// The bar across the top of a side panel.
pub fn side_panel_header() -> Div {
    h_flex()
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .h(size::chat_header())
        .px(crate::ui::space::s3())
        .gap(crate::ui::space::s2())
        .items_center()
        .border_b_1()
        .border_color(color::border_subtle())
}
