//! A picture's room in a file tab.

use gpui_kit::{Pixels, px};

/// The room around a picture that is fitted.
pub fn margin() -> Pixels {
    px(20.)
}

/// How large a drawing smaller than this is shown at first.
pub fn small_drawing() -> Pixels {
    px(420.)
}

/// How far one line of a wheel moves it.
pub fn wheel_line() -> Pixels {
    px(33.)
}

/// The width of the zoom in numbers, so the buttons beside it stay put.
pub fn percent() -> Pixels {
    px(44.)
}

/// One square of what shows through a clear picture.
pub fn check() -> f32 {
    8.
}

/// The mark in place of one that can't be read.
pub fn missing() -> Pixels {
    px(24.)
}
