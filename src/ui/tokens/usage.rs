//! The usage overlay.

use gpui_kit::{Pixels, Rgba, px};

/// A provider's logo, and the ones shown where there is no usage yet.
pub const LOGO: Pixels = px(15.);
pub const EMPTY_LOGO: Pixels = px(22.);
pub const EMPTY_WIDTH: Pixels = px(300.);

/// A limit's name, and how much of it is used.
pub const LABEL: Pixels = px(150.);
pub const VALUE: Pixels = px(104.);

/// The height of a usage meter.
pub const BAR_HEIGHT: Pixels = px(14.);

/// The meter colors of each provider. Claude is the orange of its logo
/// (hsl(14.8, 63.1%, 59.6%)); Codex fades from white to grey; OpenCode is
/// light blue.
pub const CLAUDE_BAR: Rgba = Rgba {
    r: 0.851,
    g: 0.467,
    b: 0.341,
    a: 1.,
};
pub const CODEX_BAR_FROM: Rgba = Rgba {
    r: 0.96,
    g: 0.96,
    b: 0.96,
    a: 1.,
};
pub const CODEX_BAR_TO: Rgba = Rgba {
    r: 0.62,
    g: 0.64,
    b: 0.67,
    a: 1.,
};
pub const CODEX_BAR: Rgba = Rgba {
    r: 0.82,
    g: 0.84,
    b: 0.86,
    a: 1.,
};
pub const OPENCODE_BAR: Rgba = Rgba {
    r: 0.498,
    g: 0.784,
    b: 1.,
    a: 1.,
};
/// Grok's warm neutral, close to the ink of its cube mark.
pub const GROK_BAR: Rgba = Rgba {
    r: 0.72,
    g: 0.70,
    b: 0.64,
    a: 1.,
};

/// Antigravity's blue-violet, close to its spark mark.
pub const ANTIGRAVITY_BAR: Rgba = Rgba {
    r: 0.56,
    g: 0.55,
    b: 0.98,
    a: 1.,
};
