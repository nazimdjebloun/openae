//! The small window for when the chats take a while to open, or don't.

use gpui_kit::{Pixels, Size, px};

/// Room for a line on what is going on.
pub const WORKING: Size<Pixels> = Size {
    width: px(400.),
    height: px(156.),
};
/// Room for what went wrong and what to do about it.
pub const FAILED: Size<Pixels> = Size {
    width: px(480.),
    height: px(280.),
};
/// Room for a line on what is waited for, and two on why.
pub const WAITING: Size<Pixels> = Size {
    width: px(440.),
    height: px(176.),
};
/// Room for the question which openAE to go on with.
pub const QUESTION: Size<Pixels> = Size {
    width: px(480.),
    height: px(188.),
};
/// The same, with what closing the other one ends.
pub const QUESTION_AND_LOSS: Size<Pixels> = Size {
    width: px(480.),
    height: px(268.),
};

/// The app's name on top.
pub const WORDMARK: Pixels = px(18.);
/// How much of the bar moves along it.
pub const MOVING_PART: f32 = 0.3;
