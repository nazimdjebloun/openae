//! The edge around a text field: a sunken face with a hairline that turns to
//! the accent while the field has focus.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Entity, FocusHandle, Focusable as _, IntoElement,
    SharedString, StyleRefinement, Window, div,
};

use crate::ui::glyph::{on, snap};
use crate::ui::runtime::mix;
use crate::ui::tokens::{color, radius};

/// A one-line text field.
pub fn field(state: &Entity<InputState>, cx: &App) -> Field {
    let id = SharedString::from(format!("field-{}", state.entity_id()));
    field_frame(
        id,
        state.focus_handle(cx),
        Input::new(state).appearance(false),
    )
}

/// A one-line text field, set up further by the caller: its size, an icon in
/// front or a clear button.
pub fn field_with(
    state: &Entity<InputState>,
    cx: &App,
    set_up: impl FnOnce(Input) -> Input,
) -> Field {
    let id = SharedString::from(format!("field-{}", state.entity_id()));
    let input = set_up(Input::new(state).appearance(false));
    field_frame(id, state.focus_handle(cx), input)
}

/// A field of several lines.
pub fn text_area(state: &Entity<TextareaState>, cx: &App) -> Field {
    let id = SharedString::from(format!("field-{}", state.entity_id()));
    field_frame(
        id,
        state.focus_handle(cx),
        Textarea::new(state).appearance(false).small(),
    )
}

fn field_frame(id: SharedString, focus: FocusHandle, child: impl IntoElement) -> Field {
    Field {
        id,
        focus,
        child: child.into_any_element(),
        style: StyleRefinement::default(),
    }
}

/// See [`field`].
#[derive(IntoElement)]
pub struct Field {
    id: SharedString,
    focus: FocusHandle,
    child: AnyElement,
    style: StyleRefinement,
}

impl Styled for Field {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let mut frame = div()
            .w_full()
            .min_w_0()
            .rounded(radius::MENU)
            .border_1()
            .bg(color::sunken())
            .child(self.child);
        frame.style().refine(&self.style);
        frame.with_spring(self.id, snap(on(focused)), |frame, v| {
            frame.border_color(mix(color::border(), color::accent(), v.clamp(0., 1.)))
        })
    }
}
