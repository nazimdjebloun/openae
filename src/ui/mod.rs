//! The design system.
//!
//! - `tokens`: color, type, spacing, radii, sizes and motion values.
//! - `theme`: points gpui-component's theme at those tokens, which is how
//!   every gpui-component widget gets our look.
//! - `components`: the widgets the views use, one per file. Each is a
//!   gpui-component widget configured for openAE where one exists.
//! - `glyph`: the animated status glyphs, and the springs components move on.
//! - `pictures`: previews of pictures on the disk, and the viewer they open in.
//! - `window_effects`: what the OS draws around a window, such as its open
//!   animation.
//! - `wallpaper`: a blurred copy of the desktop wallpaper painted behind Glass
//!   on Linux desktops whose compositor can't blur behind a window.
//!
//! Views take their styling from here, never from raw hex values or pixel
//! counts.

pub mod components;
pub mod curves;
pub mod file_icons;
pub mod fonts;
pub mod glyph;
pub mod pictures;
pub mod runtime;
pub mod scroll_pan;
pub mod theme;
pub mod tokens;
pub mod wallpaper;
pub mod window_buttons;
pub mod window_effects;
pub mod window_identity;

pub use components::*;
pub use tokens::{color, motion, radius, size, skeleton, space, text, tight};
