//! openAE's identity with the desktop: the application id matching the
//! installed `.desktop` file, and the window icon on X11.

use std::sync::{Arc, LazyLock};

use gpui_kit::{App, WindowOptions};
use image::RgbaImage;

/// The application id. It matches `dev.openae.OpenAE.desktop` in the Linux
/// installer (`build-linux.sh --install`).
pub const APP_ID: &str = "dev.openae.OpenAE";

/// The window icon for X11, decoded once from the brand mark.
static ICON: LazyLock<Option<Arc<RgbaImage>>> = LazyLock::new(|| {
    image::load_from_memory(include_bytes!("../../brand/icon-256.png"))
        .ok()
        .map(|icon| Arc::new(icon.to_rgba8()))
});

/// Gives `options` openAE's app id and window icon.
pub fn identify(mut options: WindowOptions) -> WindowOptions {
    options.app_id = Some(APP_ID.to_owned());
    options.icon = ICON.clone();
    options
}

/// Tells the app platform who openAE is, for desktop integration and
/// notifications. Call once at startup.
pub fn install(cx: &mut App) {
    cx.set_app_identity(APP_ID, "openAE");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_window_carries_the_app_id_and_icon() {
        let options = identify(WindowOptions::default());
        assert_eq!(options.app_id.as_deref(), Some(APP_ID));
        assert!(options.icon.is_some(), "the brand icon decodes");
    }
}
