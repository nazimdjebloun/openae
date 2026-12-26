//! Where a Mac's close, minimize and zoom buttons go in a window that has a
//! tall header of its own instead of a title bar. Elsewhere such a window has
//! only the close button it draws itself.

use gpui_kit::component::TitleBar;
use gpui_kit::{Pixels, Window, WindowOptions, point, px};

use super::{size, space};

/// The system puts the buttons into the window, so it needs none of its own.
pub const BY_SYSTEM: bool = cfg!(target_os = "macos");

/// How high the buttons are.
const HEIGHT: Pixels = px(14.);
/// From the left of the first to the right of the last, and the gap to what
/// follows them.
const WIDTH: Pixels = px(72.);

/// The options of a window whose header is [`size::settings_header`] high,
/// with the buttons in the middle of it.
pub fn in_header() -> WindowOptions {
    let mut options = super::window_identity::identify(TitleBar::window_options());
    if let Some(title_bar) = &mut options.titlebar {
        let top = (size::settings_header() - HEIGHT) / 2.;
        title_bar.traffic_light_position = Some(point(space::s4(), top));
    }
    options
}

/// Where the header's own content starts: after the buttons, which a window
/// that fills the screen doesn't have.
pub fn header_start(window: &Window) -> Pixels {
    if BY_SYSTEM && !window.is_fullscreen() {
        space::s4() + WIDTH
    } else {
        space::s6()
    }
}
