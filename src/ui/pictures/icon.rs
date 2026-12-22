//! A project's own icon in a small square.
//!
//! Favicons come in every shape: 16 pixels or 1024, inside a wide empty
//! margin, or black on nothing. Each is drawn once for the exact pixels it
//! takes on the screen: trimmed to what is visible, centered, and set on a
//! plate when it would vanish into the glass.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Asset, DevicePixels, ImageSource, IntoElement, ObjectFit, Pixels, RenderImage,
    Rgba, SvgRenderer, SvgSize, Window, div, img,
};
use image::imageops::{self, FilterType};
use image::{DynamicImage, Frame, Rgba as Pixel, RgbaImage};

use super::load::read;
use crate::ui::runtime::{self, Appearance};
use crate::ui::tokens::color;

/// Fainter than this is margin.
const VISIBLE: u8 = 12;
/// How much of a plate its icon covers.
const PLATED: f32 = 0.7;
/// An icon this close to the room it has keeps its own pixels: enlarging it
/// by a fraction would only smudge it.
const CLOSE_ENOUGH: f32 = 0.7;
/// How wide a drawing is made to learn an icon's shape.
const PROBE: i32 = 64;
/// An icon is lost on the glass when less than this share of it stands out.
const STANDS_OUT: f32 = 0.08;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Wanted {
    path: PathBuf,
    /// In the screen's own pixels.
    side: u32,
    /// Whether it is drawn on dark glass.
    dark: bool,
    /// What an icon that would vanish is set on.
    plate: [u8; 3],
}

struct Draw;

impl Asset for Draw {
    type Source = Wanted;
    type Output = Option<Arc<RenderImage>>;

    fn load(
        wanted: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move {
            let picture = decode(&read(&wanted.path)?, wanted.side, &svg)?;
            let mut pixels = compose(picture, &wanted)?;
            swap_red_and_blue(&mut pixels);
            Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
        }
    }
}

/// The renderer takes and gives blue first.
fn swap_red_and_blue(pixels: &mut RgbaImage) {
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
}

fn decode(bytes: &[u8], side: u32, svg: &SvgRenderer) -> Option<RgbaImage> {
    if image::guess_format(bytes).is_ok() {
        return image::load_from_memory(bytes)
            .ok()
            .map(DynamicImage::into_rgba8);
    }
    // Its shape, from a small drawing: at its own size, an icon that calls
    // itself thousands of pixels wide takes long to draw.
    let parsed = svg.parse_svg(bytes).ok()?;
    let across = |width: i32| SvgSize::Size(gpui_kit::size(DevicePixels(width), DevicePixels(0)));
    let small = svg.render_parsed(&parsed, across(PROBE)).ok()?.size(0);
    // Drawn larger than needed, so trimming its margin leaves enough.
    let longest = side as f32 * 4.;
    let taller = (small.height.0 as f32 / small.width.0.max(1) as f32).max(1.);
    let width = (longest / taller).round().max(1.) as i32;
    let drawn = svg.render_parsed(&parsed, across(width)).ok()?;
    let size = drawn.size(0);
    let mut pixels = RgbaImage::from_raw(
        size.width.0 as u32,
        size.height.0 as u32,
        drawn.as_bytes(0)?.to_vec(),
    )?;
    swap_red_and_blue(&mut pixels);
    Some(pixels)
}

/// `picture` in the middle of a square of `wanted.side` pixels.
fn compose(picture: RgbaImage, wanted: &Wanted) -> Option<RgbaImage> {
    let picture = trim(picture)?;
    let plated = !stands_out(&picture, wanted.dark);
    let room = if plated {
        (wanted.side as f32 * PLATED).round()
    } else {
        wanted.side as f32
    };
    let picture = fit(picture, room, wanted.side);
    let [r, g, b] = wanted.plate;
    let ground = Pixel([r, g, b, if plated { 255 } else { 0 }]);
    let mut square = RgbaImage::from_pixel(wanted.side, wanted.side, ground);
    let left = i64::from((wanted.side - picture.width()) / 2);
    let top = i64::from((wanted.side - picture.height()) / 2);
    if plated {
        imageops::overlay(&mut square, &picture, left, top);
    } else {
        imageops::replace(&mut square, &picture, left, top);
    }
    Some(square)
}

/// `picture` without the empty margin around it; `None` when it is all
/// margin.
fn trim(picture: RgbaImage) -> Option<RgbaImage> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in picture.enumerate_pixels() {
        if pixel.0[3] > VISIBLE {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    (left != u32::MAX).then(|| {
        imageops::crop_imm(&picture, left, top, right - left + 1, bottom - top + 1).to_image()
    })
}

/// Whether enough of `picture` can be told from the glass it is drawn on.
fn stands_out(picture: &RgbaImage, dark: bool) -> bool {
    /// How light the glass is, and how much contrast counts as seen.
    const DARK_GLASS: f32 = 0.01;
    const LIGHT_GLASS: f32 = 0.88;
    const SEEN: f32 = 1.7;
    let glass = if dark { DARK_GLASS } else { LIGHT_GLASS };
    let linear = |channel: u8| (f32::from(channel) / 255.).powf(2.2);
    let (mut all, mut seen) = (0., 0.);
    for Pixel([r, g, b, a]) in picture.pixels() {
        let weight = f32::from(*a) / 255.;
        let light = 0.2126 * linear(*r) + 0.7152 * linear(*g) + 0.0722 * linear(*b);
        let (low, high) = (light.min(glass), light.max(glass));
        all += weight;
        if (high + 0.05) / (low + 0.05) >= SEEN {
            seen += weight;
        }
    }
    seen >= all * STANDS_OUT
}

/// `picture` scaled to fit `room`, each side an even number of pixels away
/// from `side`, so that it can sit exactly in the middle.
fn fit(picture: RgbaImage, room: f32, side: u32) -> RgbaImage {
    let (width, height) = picture.dimensions();
    let longest = width.max(height) as f32;
    if longest <= room && longest >= room * CLOSE_ENOUGH {
        return picture;
    }
    let scaled = |length: u32| {
        let length = ((length as f32 * room / longest).round() as u32).clamp(1, side);
        if (side - length).is_multiple_of(2) {
            length
        } else {
            length + 1
        }
    };
    let (across, down) = (scaled(width), scaled(height));
    // Weighed by how solid each pixel is, or the color hidden in clear ones
    // would bleed into the edges.
    let mut picture = picture;
    for Pixel([r, g, b, a]) in picture.pixels_mut() {
        for channel in [r, g, b] {
            *channel = (u16::from(*channel) * u16::from(*a) / 255) as u8;
        }
    }
    let mut picture = imageops::resize(&picture, across, down, FilterType::Lanczos3);
    for Pixel([r, g, b, a]) in picture.pixels_mut() {
        for channel in [r, g, b] {
            *channel = (u32::from(*channel) * 255 / u32::from(*a).max(1)).min(255) as u8;
        }
    }
    picture
}

/// See [`icon`].
#[derive(IntoElement)]
pub struct ProjectIcon {
    path: PathBuf,
    side: Pixels,
    round: Pixels,
    fallback: Box<dyn FnOnce() -> AnyElement>,
}

/// The icon at `path` in a square of `side`, or `fallback` when it can't be
/// read as a picture.
pub fn icon(
    path: &Path,
    side: Pixels,
    round: Pixels,
    fallback: impl FnOnce() -> AnyElement + 'static,
) -> ProjectIcon {
    ProjectIcon {
        path: path.to_path_buf(),
        side,
        round,
        fallback: Box::new(fallback),
    }
}

impl RenderOnce for ProjectIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Rgba { r, g, b, .. } = color::text();
        let wanted = Wanted {
            path: self.path,
            side: (f32::from(self.side) * window.scale_factor())
                .round()
                .max(1.) as u32,
            dark: runtime::with(|r| r.palette.appearance == Appearance::Dark),
            plate: [r, g, b].map(|channel| (channel * 255.).round() as u8),
        };
        match window.use_asset::<Draw>(&wanted, cx) {
            Some(Some(image)) => img(ImageSource::Render(image))
                .size(self.side)
                .flex_shrink_0()
                .rounded(self.round)
                .object_fit(ObjectFit::Fill)
                .into_any_element(),
            Some(None) => (self.fallback)(),
            // Still reading it.
            None => div().size(self.side).flex_shrink_0().into_any_element(),
        }
    }
}
