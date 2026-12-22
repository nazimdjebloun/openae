//! Mouse events as the bytes a terminal program reads, for programs that
//! asked for them.

use alacritty_terminal::term::TermMode;

use crate::Modes;
use crate::keys::Held;

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// A button went down.
    Press(Button),
    /// A button came up.
    Release(Button),
    /// The mouse moved, with this button down if any.
    Move(Option<Button>),
    /// The wheel turned one step away from the user.
    WheelUp,
    /// The wheel turned one step towards the user.
    WheelDown,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// The left one.
    Left,
    /// The middle one.
    Middle,
    /// The right one.
    Right,
}

/// A mouse event at a cell of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// What happened.
    pub action: Action,
    /// The cell across, from 0.
    pub column: usize,
    /// The row down, from 0.
    pub row: usize,
    /// The keys held.
    pub held: Held,
}

/// The bytes for `event`, or `None` when the program didn't ask for it.
pub(crate) fn encode(event: Event, modes: Modes) -> Option<Vec<u8>> {
    let modes = modes.0;
    if !modes.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let number = |button| match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
    };
    let (code, released) = match event.action {
        Action::Press(button) => (number(button), false),
        Action::Release(button) => (number(button), true),
        Action::Move(Some(button))
            if modes.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) =>
        {
            (32 + number(button), false)
        }
        Action::Move(None) if modes.contains(TermMode::MOUSE_MOTION) => (35, false),
        Action::Move(_) => return None,
        Action::WheelUp => (64, false),
        Action::WheelDown => (65, false),
    };
    let held = 4 * u8::from(event.held.shift)
        + 8 * u8::from(event.held.alt)
        + 16 * u8::from(event.held.control);
    if modes.contains(TermMode::SGR_MOUSE) {
        let last = if released { 'm' } else { 'M' };
        let (code, column, row) = (code + held, event.column + 1, event.row + 1);
        return Some(format!("\x1b[<{code};{column};{row}{last}").into_bytes());
    }
    // The old form: one byte each, so far corners can't be told.
    let place = |cell: usize| u8::try_from(cell + 33).ok();
    let code = if released { 3 } else { code } + held;
    Some(vec![
        0x1b,
        b'[',
        b'M',
        code + 32,
        place(event.column)?,
        place(event.row)?,
    ])
}
