//! File and folder icons: Material Icon Theme's full-color SVGs, bundled from
//! `assets/icons/material`. `crate::ui::file_icons` decides which icon a name
//! gets; regenerate the set with `tools/icons/generate.mjs`.
//!
//! An SVG given to `img()` is rasterized once at a size of its own and then
//! scaled into the box it sits in, which at 16 px reads as a blur. These
//! icons are rasterized here, once per icon and drawn size, so their pixels
//! land one to one and stay sharp.
//!
//! The set is drawn for dark surfaces: its palest colors vanish on light
//! glass, so those are deepened before rasterizing there.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use crate::ui::file_icons::{self, Icon};
use crate::ui::runtime::{self, Appearance};
use gpui_kit::prelude::*;
use gpui_kit::{
    AssetSource, DevicePixels, ImageSource, Img, Pixels, RenderImage, SharedString, Size,
    SvgRenderer, SvgSize, img,
};
use parking_lot::Mutex;

use crate::ui::tokens::size;

/// The interface scale factor, as a hundredth (`100` at 100 %).
static SCALE: AtomicU32 = AtomicU32::new(100);

/// Records the window's scale factor, so icons rasterize at device pixels.
/// [`crate::ui::theme`] calls this whenever the look is applied.
pub fn set_scale(scale_factor: f32) {
    let hundredths = (scale_factor * 100.).round().clamp(50., 400.) as u32;
    SCALE.store(hundredths, Ordering::Relaxed);
}

/// The icon for a file named `file_name`.
pub fn file_icon(file_name: &str) -> Img {
    icon(file_icons::file_icon(file_name))
}

/// The icon for a folder named `folder_name`, open or closed.
pub fn folder_icon(folder_name: &str, open: bool) -> Img {
    icon(file_icons::folder_icon(folder_name, open))
}

/// Any bundled SVG asset, e.g. an official brand mark, rasterized once at
/// the interface scale so it stays crisp in small boxes. Its own colors are
/// preserved.
pub fn svg_image(path: &str, target: Pixels) -> Img {
    let scale = f32::from(SCALE.load(Ordering::Relaxed) as u16) / 100.;
    let target_px: f32 = target.into();
    let side = DevicePixels((target_px * scale * 2.).round().max(1.) as i32);
    match raster_path(path, side) {
        Some(image) => img(ImageSource::Render(image)).size(target).flex_shrink_0(),
        None => img(SharedString::from(path.to_owned()))
            .size(target)
            .flex_shrink_0(),
    }
}

fn icon(icon: Icon) -> Img {
    let target = size::icon();
    let scale = f32::from(SCALE.load(Ordering::Relaxed) as u16) / 100.;
    let target_px: f32 = target.into();
    // Twice the drawn size: a little supersampling keeps the strokes smooth
    // when GPUI scales the texture down into the icon's box.
    let side = DevicePixels((target_px * scale * 2.).round().max(1.) as i32);
    match raster(icon, side) {
        Some(image) => img(ImageSource::Render(image)).size(target).flex_shrink_0(),
        // The asset pipeline's own path: softer, but it always draws.
        None => img(SharedString::from(format!("icons/material/{icon}.svg")))
            .size(target)
            .flex_shrink_0(),
    }
}

/// The icon drawn at `side` pixels square, from the cache when it is there.
fn raster(icon: Icon, side: DevicePixels) -> Option<Arc<RenderImage>> {
    raster_path(&format!("icons/material/{icon}.svg"), side)
}

/// The SVG asset at `path` drawn at `side` pixels square, from the cache
/// when it is there.
fn raster_path(path: &str, side: DevicePixels) -> Option<Arc<RenderImage>> {
    let cache = CACHE.get_or_init(Default::default);
    let light = runtime::with(|r| r.palette.appearance == Appearance::Light);
    let key = (path.to_owned(), side.0, light);
    if let Some(hit) = cache.lock().get(&key) {
        return hit.clone();
    }
    let image = render_path(path, side, light);
    cache.lock().insert(key, image.clone());
    image
}

/// Parses and rasterizes one SVG asset. `None` when its asset is missing or
/// the SVG does not parse; the caller draws the asset path instead.
fn render_path(path: &str, side: DevicePixels, light: bool) -> Option<Arc<RenderImage>> {
    let mut bytes = crate::assets::Assets.load(path).ok().flatten()?;
    if light
        && let Some(svg) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|svg| deepen_for_light(path, svg))
    {
        bytes = svg.into_bytes().into();
    }
    let renderer = RENDERER.get_or_init(|| {
        let assets: Arc<dyn AssetSource> = Arc::new(crate::assets::Assets);
        SvgRenderer::new(assets)
    });
    let tree = renderer.parse_svg(&bytes).ok()?;
    renderer
        .render_parsed(&tree, SvgSize::Size(Size::new(side, side)))
        .ok()
}

/// One rasterizer for the whole process; it holds the SVG font database.
static RENDERER: OnceLock<SvgRenderer> = OnceLock::new();

/// Rendered icons (`None` when one can't be drawn), by name, pixel size and
/// whether they were made for a light surface.
type Rendered = HashMap<(String, i32, bool), Option<Arc<RenderImage>>>;

static CACHE: OnceLock<Mutex<Rendered>> = OnceLock::new();

/// Relative luminance of the light theme's panels, which file rows sit on.
const LIGHT_SURFACE: f32 = 0.86;

/// Icons with a pale part on bare background beside darker ones: it vanishes
/// on light glass although the icon is not pale all over. Elsewhere a pale
/// color in a mixed icon sits on a darker shape and must stay as drawn.
const PALE_PARTS: [&str; 11] = [
    "auto",
    "bun",
    "netlify",
    "opencode",
    "san",
    "scons",
    "toml",
    "turborepo",
    "unocss",
    "xmake",
    "zeabur",
];

/// A file icon with its pale colors deepened until they show on a light
/// surface, keeping their hue. `None` when it needs no change.
fn deepen_for_light(path: &str, svg: &str) -> Option<String> {
    let name = path.strip_prefix("icons/material/")?.strip_suffix(".svg")?;
    let colors = paint_colors(svg);
    let pale = colors
        .iter()
        .filter(|(_, rgb)| (LIGHT_SURFACE + 0.05) / (luminance(*rgb) + 0.05) < 1.8)
        .count();
    if pale == 0 || (pale < colors.len() && !PALE_PARTS.contains(&name)) {
        return None;
    }
    let mut out = String::with_capacity(svg.len());
    let mut copied = 0;
    for (at, rgb) in colors {
        let lum = luminance(rgb);
        if (LIGHT_SURFACE + 0.05) / (lum + 0.05) >= 1.8 {
            continue;
        }
        // Vivid colors read at a lower contrast than greys and washed-out
        // tints, and darkening them further turns yellow into mud.
        let max = rgb.into_iter().fold(0.0_f32, f32::max);
        let min = rgb.into_iter().fold(1.0_f32, f32::min);
        let target = if max - min > 0.5 * max { 1.7 } else { 2.4 };
        let scale = (((LIGHT_SURFACE + 0.05) / target - 0.05) / lum).min(1.0);
        let [r, g, b] = rgb.map(|linear| {
            let v = linear * scale;
            let srgb = if v <= 0.003_130_8 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
        });
        out.push_str(&svg[copied..at.start]);
        out.push_str(&format!("#{r:02x}{g:02x}{b:02x}"));
        // An eight-digit color keeps its alpha pair.
        copied = if at.len() == 9 { at.end - 2 } else { at.end };
    }
    out.push_str(&svg[copied..]);
    Some(out)
}

/// The hex colors `svg` paints with: where each sits and its linear RGB.
fn paint_colors(svg: &str) -> Vec<(Range<usize>, [f32; 3])> {
    const PAINTS: [&str; 6] = [
        "fill=\"",
        "stroke=\"",
        "stop-color=\"",
        "fill:",
        "stroke:",
        "stop-color:",
    ];
    svg.match_indices('#')
        .filter_map(|(at, _)| {
            // Not every `#` is a color: `url(#id)` points at a gradient.
            if !PAINTS.iter().any(|paint| svg[..at].ends_with(paint)) {
                return None;
            }
            let digits = svg[at + 1..]
                .bytes()
                .take_while(u8::is_ascii_hexdigit)
                .count();
            let hex = &svg[at + 1..at + 1 + digits];
            let byte = |from: usize, len: usize| {
                let value = u8::from_str_radix(&hex[from..from + len], 16).ok()?;
                Some(if len == 1 { value * 17 } else { value })
            };
            let rgb = match digits {
                3 => [byte(0, 1)?, byte(1, 1)?, byte(2, 1)?],
                6 | 8 => [byte(0, 2)?, byte(2, 2)?, byte(4, 2)?],
                _ => return None,
            };
            let linear = rgb.map(|channel| {
                let v = f32::from(channel) / 255.0;
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            Some((at..at + 1 + digits, linear))
        })
        .collect()
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
