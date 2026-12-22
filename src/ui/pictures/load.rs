//! Reading pictures, and forgetting the ones not shown for a while.

use std::collections::VecDeque;
use std::future::Future;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, Asset, Global, Pixels, RenderImage, Size, SvgRenderer, Window, px};
use image::imageops::FilterType;
use image::{DynamicImage, Frame, ImageDecoder as _, ImageReader};

/// The largest file read.
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// How many previews are kept decoded.
const KEPT: usize = 120;
/// The most memory they take. A screen full of them is far below it.
const KEPT_BYTES: usize = 96 * 1024 * 1024;
/// The previews kept whatever they take: they may be on screen.
const ALWAYS_KEPT: usize = 8;

/// A picture at the size it is drawn, in the screen's own pixels. Left to the
/// graphics card, a large picture in a small place comes out smudged.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Wanted {
    pub(super) path: PathBuf,
    /// Read when `path` is gone.
    pub(super) instead: Option<PathBuf>,
    pub(super) width: u32,
    pub(super) height: u32,
    /// Fills the whole box, cutting off what sticks out, rather than fitting
    /// into it.
    pub(super) fills: bool,
}

impl Wanted {
    /// How much smaller or larger than itself a picture is drawn.
    fn scale(&self, width: f32, height: f32) -> f32 {
        let (across, down) = (self.width as f32 / width, self.height as f32 / height);
        if self.fills {
            across.max(down)
        } else {
            across.min(down)
        }
    }
}

/// A decoded picture, and what is known of its file.
#[derive(Clone)]
pub(super) struct Loaded {
    pub(super) image: Arc<RenderImage>,
    /// The size of the picture itself, in its own pixels.
    pub(super) width: f32,
    pub(super) height: f32,
    /// Drawn from shapes, so it can be shown larger than it is.
    pub(super) vector: bool,
    bytes: u64,
}

impl Loaded {
    /// The room the decoded pixels take, one to one, on a screen that shows
    /// `scale` of them for each of ours.
    pub(super) fn drawn(&self, scale: f32) -> Size<Pixels> {
        self.image.size(0).map(|side| px(side.0 as f32 / scale))
    }

    /// The memory the decoded pixels take.
    fn weight(&self) -> usize {
        let size = self.image.size(0);
        usize::try_from(i64::from(size.width.0) * i64::from(size.height.0) * 4).unwrap_or(0)
    }

    /// `1280 × 720 · 240 KB`.
    pub(super) fn about(&self) -> String {
        let weight = match self.bytes {
            bytes if bytes < 1024 => format!("{bytes} B"),
            bytes if bytes < 1024 * 1024 => format!("{} KB", bytes / 1024),
            bytes => format!("{:.1} MB", bytes as f64 / (1024. * 1024.)),
        };
        format!("{:.0} × {:.0} · {weight}", self.width, self.height)
    }
}

/// How far a picture is.
pub(super) enum Look {
    Loading,
    /// Gone, or nothing that can be read as a picture.
    Missing,
    Ready(Loaded),
}

struct Decode;

impl Asset for Decode {
    type Source = Wanted;
    type Output = Option<Loaded>;

    fn load(
        wanted: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move {
            std::iter::once(&wanted.path)
                .chain(wanted.instead.as_ref())
                .filter_map(|path| read(path))
                .find_map(|bytes| decode(&bytes, &wanted, &svg))
        }
    }
}

pub(super) fn read(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    std::fs::read(path).ok()
}

fn decode(bytes: &[u8], wanted: &Wanted, svg: &SvgRenderer) -> Option<Loaded> {
    if image::guess_format(bytes).is_err() {
        return draw(bytes, wanted, svg);
    }
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let turned = decoder.orientation().ok()?;
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(turned);
    let (width, height) = (picture.width(), picture.height());
    if width == 0 || height == 0 {
        return None;
    }
    let scale = wanted.scale(width as f32, height as f32);
    if scale < 0.4 {
        // A rough cut first: the fine one takes long on a large picture.
        let rough = |side: u32| ((side as f32 * scale * 2.).ceil() as u32).max(1);
        picture = picture.thumbnail_exact(rough(width), rough(height));
    }
    if scale < 1. {
        let (across, down) = (wanted.width, wanted.height);
        picture = if wanted.fills {
            picture.resize_to_fill(across, down, FilterType::CatmullRom)
        } else {
            picture.resize(across, down, FilterType::CatmullRom)
        };
    }
    let mut pixels = picture.into_rgba8();
    // The renderer takes blue first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Loaded {
        image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
        width: width as f32,
        height: height as f32,
        vector: false,
        bytes: bytes.len() as u64,
    })
}

/// Draws an SVG at the size wanted.
fn draw(bytes: &[u8], wanted: &Wanted, svg: &SvgRenderer) -> Option<Loaded> {
    /// The renderer draws at twice the scale it is asked for.
    const DOUBLED: f32 = 2.;
    let first = svg.render_single_frame(bytes, 1.).ok()?;
    let size = first.size(0);
    let width = size.width.0 as f32 / DOUBLED;
    let height = size.height.0 as f32 / DOUBLED;
    if width <= 0. || height <= 0. {
        return None;
    }
    let most = 2048. / width.max(height);
    let scale = wanted.scale(width, height).min(most);
    let image = svg
        .render_single_frame(bytes, scale / DOUBLED)
        .unwrap_or(first);
    Some(Loaded {
        image,
        width: width.round(),
        height: height.round(),
        vector: true,
        bytes: bytes.len() as u64,
    })
}

/// The previews kept, the one shown last at the back.
#[derive(Default)]
struct Shelf {
    kept: VecDeque<Kept>,
    /// What they take together.
    bytes: usize,
}

struct Kept {
    wanted: Wanted,
    /// Nothing until it is read.
    bytes: usize,
}

impl Global for Shelf {}

impl Shelf {
    /// Puts `wanted` at the back, and gives what there is no more room for.
    fn show(&mut self, wanted: &Wanted, bytes: usize) -> Vec<Wanted> {
        let same = |kept: &Kept| kept.wanted == *wanted;
        match self.kept.back_mut().filter(|kept| same(kept)) {
            Some(last) => {
                self.bytes = self.bytes - last.bytes + bytes;
                last.bytes = bytes;
            }
            None => {
                let at = self.kept.iter().position(same);
                if let Some(old) = at.and_then(|at| self.kept.remove(at)) {
                    self.bytes -= old.bytes;
                }
                self.bytes += bytes;
                self.kept.push_back(Kept {
                    wanted: wanted.clone(),
                    bytes,
                });
            }
        }
        let mut gone = Vec::new();
        while self.kept.len() > KEPT || (self.bytes > KEPT_BYTES && self.kept.len() > ALWAYS_KEPT) {
            let Some(old) = self.kept.pop_front() else {
                break;
            };
            self.bytes -= old.bytes;
            gone.push(old.wanted);
        }
        gone
    }
}

/// The picture, for a preview. Starts reading it the first time, and draws
/// the asking view again once it is there.
pub(super) fn look(wanted: &Wanted, window: &mut Window, cx: &mut App) -> Look {
    let look = peek(wanted, window, cx);
    let bytes = match &look {
        Look::Ready(loaded) => loaded.weight(),
        Look::Loading | Look::Missing => 0,
    };
    for old in cx.default_global::<Shelf>().show(wanted, bytes) {
        forget(&old, Some(window), cx);
    }
    look
}

/// [`look`] without keeping count: the caller has to [`forget`] it.
pub(super) fn peek(wanted: &Wanted, window: &mut Window, cx: &mut App) -> Look {
    match window.use_asset::<Decode>(wanted, cx) {
        None => Look::Loading,
        Some(None) => Look::Missing,
        Some(Some(loaded)) => Look::Ready(loaded),
    }
}

/// Gives a picture's memory back, here and on the graphics card.
pub(super) fn forget(wanted: &Wanted, window: Option<&mut Window>, cx: &mut App) {
    let loaded = cx.fetch_asset::<Decode>(wanted).flatten();
    cx.remove_asset::<Decode>(wanted);
    if let Some(loaded) = loaded {
        cx.drop_image(loaded.image, window);
    }
}
