//! A terminal's colors and room. Text and background are the app's own;
//! programs pick the rest from sixteen named colors, given here for dark and
//! light.

use gpui_kit::{Pixels, Rgba, px};

use crate::ui::runtime::{self, Appearance};

/// Black, red, green, yellow, blue, magenta, cyan, white, then their bright
/// forms.
const DARK: [u32; 16] = [
    0x3b_3f_46, 0xe8_6c_72, 0x8c_c5_7a, 0xe0_b7_6b, 0x6c_a8_f0, 0xc2_8c_e8, 0x5f_c4_cc, 0xc9_cd_d4,
    0x73_79_84, 0xf4_8b_90, 0xa8_db_98, 0xf0_cd_8c, 0x92_c1_f7, 0xd6_ac_f3, 0x86_dc_e2, 0xf1_f3_f6,
];

const LIGHT: [u32; 16] = [
    0x2b_2e_34, 0xc0_30_3a, 0x2f_7d_32, 0x94_66_00, 0x1f_5f_c4, 0x8b_3b_b5, 0x0b_77_84, 0x6b_70_7a,
    0x55_5a_64, 0xd2_45_4e, 0x3c_90_40, 0xa8_78_0a, 0x32_75_db, 0xa0_50_cb, 0x18_8b_99, 0x3f_43_4b,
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

/// How thick a line cursor and an underline are.
pub fn stroke() -> Pixels {
    px(1.5)
}
