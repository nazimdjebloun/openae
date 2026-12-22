//! Shared interaction states for clickable rows and controls. The hover and
//! pressed fills come from one recipe so every list row, chip, tab and menu
//! target reacts the same way.

use gpui_kit::Div;
use gpui_kit::Stateful;
use gpui_kit::prelude::*;

use crate::ui::tokens::color;

/// Hover and press states for stateful elements.
pub trait InteractionExt: Sized {
    /// A hover fill only.
    fn hover_row(self) -> Self;
    /// A pressed fill only.
    fn press_row(self) -> Self;
    /// Pointer cursor plus the shared hover and pressed fills.
    fn clickable_row(self) -> Self;
}

impl InteractionExt for Stateful<Div> {
    fn hover_row(self) -> Self {
        self.hover(|row| row.bg(color::hover()))
    }

    fn press_row(self) -> Self {
        self.active(|row| row.bg(color::pressed()))
    }

    fn clickable_row(self) -> Self {
        self.cursor_pointer().hover_row().press_row()
    }
}

/// A plain div with the shared pressed style, for elements that already
/// register their own hover handler.
pub fn pressed_fill() -> gpui_kit::Rgba {
    crate::ui::runtime::mix(color::pressed(), color::text(), 0.08)
}
