//! A browser tab's room.

use gpui_kit::{Pixels, px};

/// The room around a page shown at a device's size.
pub fn margin() -> Pixels {
    px(12.)
}

/// How far one notch of a wheel scrolls a page, for each line the system
/// says it is.
pub fn wheel_line() -> Pixels {
    px(33.)
}

/// The console under the page.
pub fn console_height() -> Pixels {
    px(200.)
}

/// The widest a question a page asks gets, and what stands in for a page.
pub fn card_width() -> Pixels {
    px(380.)
}
