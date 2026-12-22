//! The app's name as it is drawn, not typed: a light "open" and a heavy
//! "AE" with a cut along its fold.

use gpui_kit::prelude::*;
use gpui_kit::{Pixels, Svg, svg};

use crate::ui::color;

/// Width over height of `assets/brands/openae-wordmark.svg`.
const ASPECT: f32 = 2268. / 780.;

/// The openAE wordmark in the theme's text color, `height` tall with room
/// for the "p" below the line and as much above, so it centers on its
/// capitals.
pub fn wordmark(height: Pixels) -> Svg {
    svg()
        .path("brands/openae-wordmark.svg")
        .flex_shrink_0()
        .h(height)
        .w(height * ASPECT)
        .text_color(color::text())
}
