//! A terminal's colors and room. Text and background are the app's own;
//! programs pick the rest from sixteen named colors, given here for dark and
//! light.

use gpui_kit::{Pixels, Rgba, px};

use crate::ui::runtime::{self, Appearance};

/// Black, red, green, yellow, blue, magenta, cyan, white, then their bright
/// forms.
const DARK: [u32; 16] = [
    0x3b3f46, 0xe86c72, 0x8cc57a, 0xe0b76b, 0x6ca8f0, 0xc28ce8, 0x5fc4cc, 0xc9cdd4,
    0x737984, 0xf48b90, 0xa8db98, 0xf0cd8c, 0x92c1f7, 0xd6acf3, 0x86dce2, 0xf1f3f6,
];

const LIGHT: [u32; 16] = [
    0x2b2e34, 0xc0303a, 0x2f7d32, 0x946600, 0x1f5fc4, 0x8b3bb5, 0x0b7784, 0x6b707a,
    0x555a64, 0xd2454e, 0x3c9040, 0xa8780a, 0x3275db, 0xa050cb, 0x188b99, 0x3f434b,
];

/// The named color `index`, from 0 to 15.
pub fn ansi(index: u8) -> Rgba {
    let palette = match runtime::palette().appearance {
        Appearance::Dark => &DARK,
        Appearance::Light => &LIGHT,
    };
    gpui_kit::rgb(palette[usize::from(index) % palette.len()])
}

/// How much of a faint character's color is left.
pub const FAINT: f32 = 0.6;

/// The room around the text.
pub fn padding() -> Pixels {
    px(8.)
}

/// The room around the preview in settings.
pub fn preview_padding() -> Pixels {
    px(16.)
}

/// How thick a line cursor and an underline are.
pub fn stroke() -> Pixels {
    px(1.5)
}

/// How thick the outlined arrows of a prompt are.
pub fn shape_line() -> Pixels {
    px(1.)
}
