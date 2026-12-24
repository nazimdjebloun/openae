//! Drawing SVGs that can't reach anything but themselves.
//!
//! An SVG may name other files as pictures inside it, and the renderer GPUI
//! brings reads whatever path it finds there. A file from a repository, or
//! from an agent, could so put any picture of this computer on the screen, or
//! have Windows sign in to someone's server. Here such a link draws nothing.
//! Pictures written into the SVG itself still show.

use std::sync::{Arc, LazyLock};

use image::RgbaImage;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, fontdb};

/// The longest side drawn, whatever is asked for.
const LONGEST: f32 = 8192.;

/// How a gzipped file starts. A small one can unpack to gigabytes, so none is
/// read.
const GZIPPED: &[u8] = &[0x1f, 0x8b];

/// From here on characters are most likely emoji.
const EMOJI: char = '\u{1f000}';
const EMOJI_FONTS: &[&str] = &["Segoe UI Emoji", "Apple Color Emoji", "Noto Color Emoji"];

/// The fonts of this computer, found when the first text is drawn.
static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

static OPTIONS: LazyLock<usvg::Options<'static>> = LazyLock::new(|| usvg::Options {
    image_href_resolver: links(),
    font_resolver: fonts(),
    ..Default::default()
});

fn links() -> usvg::ImageHrefResolver<'static> {
    let inline = usvg::ImageHrefResolver::default_data_resolver();
    usvg::ImageHrefResolver {
        resolve_data: Box::new(move |kind, bytes, options| {
            if bytes.starts_with(GZIPPED) {
                return None;
            }
            inline(kind, bytes, options)
        }),
        resolve_string: Box::new(|_, _| None),
    }
}

fn fonts() -> usvg::FontResolver<'static> {
    let named = usvg::FontResolver::default_font_selector();
    let having = usvg::FontResolver::default_fallback_selector();
    usvg::FontResolver {
        select_font: Box::new(move |font, fonts| {
            if fonts.is_empty() {
                *fonts = FONTS.clone();
            }
            named(font, fonts).or_else(|| {
                // Names such as `system-ui` belong to no font.
                let plain = fontdb::Query {
                    families: &[fontdb::Family::SansSerif],
                    ..Default::default()
                };
                fonts
                    .query(&plain)
                    .or_else(|| fonts.faces().next().map(|face| face.id))
            })
        }),
        select_fallback: Box::new(move |ch, tried, fonts| {
            let emoji = (ch >= EMOJI)
                .then(|| {
                    let families = EMOJI_FONTS.iter().copied().map(fontdb::Family::Name);
                    families.into_iter().find_map(|family| {
                        fonts.query(&fontdb::Query {
                            families: &[family],
                            ..Default::default()
                        })
                    })
                })
                .flatten()
                .filter(|font| !tried.contains(font));
            emoji.or_else(|| having(ch, tried, fonts))
        }),
    }
}

/// An SVG, read and ready to be drawn at any size.
pub(super) struct Drawing(usvg::Tree);

impl Drawing {
    pub(super) fn read(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(GZIPPED) {
            return None;
        }
        usvg::Tree::from_data(bytes, &OPTIONS).ok().map(Self)
    }

    /// The size it gives itself.
    pub(super) fn size(&self) -> (f32, f32) {
        let size = self.0.size();
        (size.width(), size.height())
    }

    /// Its pixels, red first, at `scale` times its own size.
    pub(super) fn draw(&self, scale: f32) -> Option<RgbaImage> {
        let (width, height) = self.size();
        let scale = scale.min(LONGEST / width.max(height));
        let side = |side: f32| (side * scale).round().max(1.);
        let (across, down) = (side(width), side(height));
        let mut pixels = Pixmap::new(across as u32, down as u32)?;
        let fill = Transform::from_scale(across / width, down / height);
        resvg::render(&self.0, fill, &mut pixels.as_mut());
        let mut picture = RgbaImage::from_raw(pixels.width(), pixels.height(), pixels.take())?;
        // Drawn with its colors already dimmed by how clear each pixel is.
        for pixel in picture.pixels_mut() {
            let [r, g, b, clear] = &mut pixel.0;
            if !matches!(clear, 0 | 255) {
                for channel in [r, g, b] {
                    let full = u32::from(*channel) * 255 / u32::from(*clear);
                    *channel = full.min(255) as u8;
                }
            }
        }
        Some(picture)
    }
}
