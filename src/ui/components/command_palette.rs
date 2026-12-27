//! The command palette: gpui-component's `Command` in a floating card, centered
//! near the top of whatever it is placed over. The caller supplies the groups;
//! picking an item dispatches its action, then `on_close` runs. Escape, or a
//! click outside the card, also closes it.

use std::rc::Rc;

use gpui_kit::component::command::{Command, CommandGroup, CommandState};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, Window, div};

use crate::ui::tokens::{color, radius, size, space};

/// A palette over its parent, which must be `relative`. `state` holds the
/// query and selection; focus it when the palette opens.
pub fn command_palette(
    state: &Entity<CommandState>,
    groups: Vec<CommandGroup>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let on_close = Rc::new(on_close);
    let palette = groups
        .into_iter()
        .fold(Command::new(state), Command::group)
        .rounded(radius::MD)
        .placeholder("Run a command…")
        .bordered(false)
        .large()
        .max_h(size::palette_list())
        .on_confirm({
            let on_close = on_close.clone();
            move |_, window, cx| on_close(window, cx)
        })
        .on_cancel({
            let on_close = on_close.clone();
            // Cancel runs while the palette's state is mid-update; closing
            // reads that state, so wait for the update to end.
            move |window, cx| {
                let on_close = on_close.clone();
                window.defer(cx, move |window, cx| on_close(window, cx));
            }
        });

    h_flex()
        .absolute()
        .top(size::palette_top())
        .left_0()
        .right_0()
        .justify_center()
        .child(
            div()
                .w(size::palette_width())
                // Never wider than the area it floats over (narrow panes).
                .max_w_full()
                .p(space::s1())
                .bg(color::dialog())
                .border_1()
                .border_color(color::border())
                .rounded(radius::LG)
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(move |_, window, cx| on_close(window, cx))
                .child(palette),
        )
}
