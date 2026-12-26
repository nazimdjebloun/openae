//! A blurred copy of the desktop wallpaper for Glass on Linux desktops whose
//! compositor can't blur what is behind a window (GNOME Wayland, X11).
//!
//! The window itself stays opaque: the blurred wallpaper, tinted by the window
//! color, is painted behind the app's cards. The wallpaper comes from GNOME's
//! background settings (`gsettings`), is decoded and blurred off the UI thread,
//! and kept once per appearance.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui_kit::{
    AnyElement, App, AppContext as _, ImageSource, IntoElement, ObjectFit, ParentElement as _,
    RenderImage, Styled as _, StyledImage as _, div, img,
};
use image::imageops::FilterType;
use parking_lot::Mutex;

use super::runtime::{self, Appearance};
use super::tokens::color;

/// The size of the blurred image kept. It is blurred, and the window scales it
/// to fit, so a small picture is plenty.
const KEPT_WIDTH: u32 = 512;
const KEPT_HEIGHT: u32 = 288;
/// How soft the wallpaper is. At this size a wide blur leaves only its colors.
const BLUR: f32 = 14.0;

/// The wallpaper loaded or being loaded for one appearance.
struct Cache {
    /// The app appearance whose wallpaper was last asked for; `None` before
    /// the first load.
    appearance: Option<Appearance>,
    image: Option<Arc<RenderImage>>,
    loading: bool,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| {
        Mutex::new(Cache {
            appearance: None,
            image: None,
            loading: false,
        })
    })
}

/// Whether Glass is painted here as a blurred wallpaper behind the cards:
/// Linux without a compositor that blurs behind windows, with a glass backdrop
/// chosen. `OPENAE_BLUR` or `OPENAE_BACKDROP=blur|mica|mica-alt|transparent`
/// ask for the real translucent window and turn this off.
pub fn active() -> bool {
    cfg!(target_os = "linux")
        && !super::window_effects::blur_available()
        && runtime::with(|runtime| runtime.backdrop != settings::BackdropPref::Solid)
}

/// The blurred wallpaper, once loaded.
pub fn image() -> Option<Arc<RenderImage>> {
    cache().lock().image.clone()
}

/// The blurred wallpaper and the window tint over it, behind the app. `None`
/// where the compositor blurs behind the window instead.
pub fn layer() -> Option<AnyElement> {
    if !active() {
        return None;
    }
    let base = div().absolute().inset_0();
    let base = match image() {
        Some(image) => base.child(
            div().absolute().inset_0().child(
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            ),
        ),
        // Until the wallpaper is ready, or when there is none to read, the
        // window stays solid.
        None => base.bg(color::window_opaque()),
    };
    Some(
        base.child(div().absolute().inset_0().bg(color::window()))
            .into_any_element(),
    )
}

/// Starts reading and blurring the wallpaper for the current appearance if it
/// isn't here yet. Safe to call often; the work happens off the UI thread.
pub fn ensure_loaded(cx: &mut App) {
    if !active() {
        return;
    }
    let appearance = runtime::palette().appearance;
    {
        let mut cache = cache().lock();
        if cache.loading || cache.appearance == Some(appearance) {
            return;
        }
        cache.loading = true;
    }
    let read = cx.background_spawn(async move { load(appearance) });
    cx.spawn(async move |cx| {
        let image = read.await;
        let mut cache = cache().lock();
        cache.loading = false;
        cache.appearance = Some(appearance);
        cache.image = image;
        drop(cache);
        cx.refresh();
    })
    .detach();
}

/// Reads, crops, shrinks and blurs the wallpaper for `appearance`.
fn load(appearance: Appearance) -> Option<Arc<RenderImage>> {
    let path = wallpaper_file(appearance == Appearance::Dark)?;
    let bytes = std::fs::read(&path).ok()?;
    let picture = image::load_from_memory(&bytes).ok()?;
    let pixels = blurred(&picture);
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// `picture` cropped to cover 16:9, shrunk, blurred and turned to the pixel
/// order the renderer expects.
fn blurred(picture: &image::DynamicImage) -> image::RgbaImage {
    let (width, height) = (picture.width().max(1), picture.height().max(1));
    let target = KEPT_WIDTH as f32 / KEPT_HEIGHT as f32;
    let source = width as f32 / height as f32;
    let cropped;
    let cover = if (source - target).abs() > 0.01 {
        if source > target {
            let crop_width = ((height as f32) * target).round().max(1.) as u32;
            let left = (width - crop_width) / 2;
            cropped = picture.crop_imm(left, 0, crop_width, height);
            &cropped
        } else {
            let crop_height = ((width as f32) / target).round().max(1.) as u32;
            let top = (height - crop_height) / 2;
            cropped = picture.crop_imm(0, top, width, crop_height);
            &cropped
        }
    } else {
        picture
    };
    let mut pixels = cover
        .resize_exact(KEPT_WIDTH, KEPT_HEIGHT, FilterType::Triangle)
        .blur(BLUR)
        .to_rgba8();
    blue_first(&mut pixels);
    pixels
}

/// The renderer takes blue first.
fn blue_first(pixels: &mut image::RgbaImage) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

/// The wallpaper GNOME has set for `dark`: its dark variant first, then the
/// plain one.
#[cfg(target_os = "linux")]
fn wallpaper_file(dark: bool) -> Option<PathBuf> {
    let keys: &[&str] = if dark {
        &["picture-uri-dark", "picture-uri"]
    } else {
        &["picture-uri"]
    };
    keys.iter()
        .filter_map(|key| gsettings(key))
        .filter_map(|value| parse_uri(&value))
        .find(|path| path.is_file())
}

#[cfg(target_os = "linux")]
fn gsettings(key: &str) -> Option<String> {
    let output = host::process::command("gsettings")
        .args(["get", "org.gnome.desktop.background", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(not(target_os = "linux"))]
fn wallpaper_file(_dark: bool) -> Option<PathBuf> {
    None
}

/// Reads a `file://` URI or a plain path as `gsettings` prints it, with or
/// without its surrounding single quotes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_uri(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    let value = raw
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .unwrap_or(raw);
    if value.is_empty() || value == "none" {
        return None;
    }
    if let Some(rest) = value.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let decoded = percent_encoding::percent_decode_str(rest)
            .decode_utf8()
            .ok()?;
        return Some(PathBuf::from(decoded.as_ref()));
    }
    value.starts_with('/').then(|| PathBuf::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn reads_the_wallpaper_uri_gsettings_prints() {
        assert_eq!(
            parse_uri("'file:///usr/share/backgrounds/ubuntu.png'\n"),
            Some(PathBuf::from("/usr/share/backgrounds/ubuntu.png"))
        );
        assert_eq!(
            parse_uri("file:///home/a%20b/wall.jpg"),
            Some(PathBuf::from("/home/a b/wall.jpg"))
        );
        assert_eq!(
            parse_uri("file://localhost/tmp/wall.png"),
            Some(PathBuf::from("/tmp/wall.png"))
        );
        assert_eq!(
            parse_uri("/tmp/wall.png"),
            Some(PathBuf::from("/tmp/wall.png"))
        );
        assert_eq!(parse_uri("'none'"), None);
        assert_eq!(parse_uri(""), None);
    }

    #[test]
    fn blurring_crops_to_cover_and_takes_blue_first() {
        // A wide picture: red on the left and blue on the right. The centered
        // 16:9 crop keeps the middle, where the two meet.
        let mut wide = RgbaImage::new(400, 100);
        for (x, _, pixel) in wide.enumerate_pixels_mut() {
            *pixel = if x < 200 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 255])
            };
        }
        let blurred = blurred(&DynamicImage::ImageRgba8(wide));
        assert_eq!(blurred.dimensions(), (KEPT_WIDTH, KEPT_HEIGHT));
        // Renderer order: blue first. The left stays red (blue last) and the
        // right blue (blue first).
        let left = blurred.get_pixel(16, KEPT_HEIGHT / 2).0;
        let right = blurred.get_pixel(KEPT_WIDTH - 17, KEPT_HEIGHT / 2).0;
        assert!(left[2] > left[0], "left should be red: {left:?}");
        assert!(right[0] > right[2], "right should be blue: {right:?}");
        // The blur blends the seam.
        let seam = blurred.get_pixel(KEPT_WIDTH / 2, KEPT_HEIGHT / 2).0;
        assert!(seam[0] > 10 && seam[2] > 10, "seam should blend: {seam:?}");
    }
}
