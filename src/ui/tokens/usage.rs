//! The usage window.

use gpui_kit::{Pixels, Size, px};

/// The smallest the window gets.
pub const WINDOW_LEAST: Size<Pixels> = Size {
    width: px(400.),
    height: px(320.),
};

/// A provider and one of its limits, for the height the window opens at, and
/// the least that is.
pub const GROUP_GUESS: Pixels = px(56.);
pub const ROW_GUESS: Pixels = px(62.);
pub const OPENING_LEAST: Pixels = px(360.);

/// A provider's logo, and the ones shown where there is no usage yet.
pub const LOGO: Pixels = px(15.);
pub const EMPTY_LOGO: Pixels = px(22.);
pub const EMPTY_WIDTH: Pixels = px(300.);

/// A limit's name, and how much of it is used.
pub const LABEL: Pixels = px(150.);
pub const VALUE: Pixels = px(68.);

/// What stands in for a limit's name, its reset and its value.
pub const BAR_LABEL: Pixels = px(64.);
pub const BAR_RESET: Pixels = px(96.);
pub const BAR_VALUE: Pixels = px(40.);
