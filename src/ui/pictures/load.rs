//! Reading pictures, and forgetting the ones not shown for a while.

use std::collections::VecDeque;
use std::future::Future;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, Asset, Global, Pixels, RenderImage, Size, Window, px};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::{
    AnimationDecoder as _, Delay, DynamicImage, Frame, Frames, ImageDecoder as _, ImageFormat,
    ImageReader, RgbaImage,
};

use super::svg::Drawing;

/// The largest file read.
pub const MAX_FILE: u64 = 64 * 1024 * 1024;
/// How many previews are kept decoded.
const KEPT: usize = 120;
/// The most memory they take. A screen full of them is far below it.
const KEPT_BYTES: usize = 96 * 1024 * 1024;
/// The previews kept whatever they take: they may be on screen.
const ALWAYS_KEPT: usize = 8;
/// The longest side a drawing made of shapes is drawn with.
const LONGEST_DRAWN: f32 = 4096.;
/// The largest frame that is played.
const LARGEST_FRAME: u64 = 32_000_000;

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
    /// What is under it can be seen through it.
    pub(super) clear: bool,
    bytes: u64,
}

impl Loaded {
    /// The room the decoded pixels take, one to one, on a screen that shows
    /// `scale` of them for each of ours.
    pub(super) fn drawn(&self, scale: f32) -> Size<Pixels> {
        self.image.size(0).map(|side| px(side.0 as f32 / scale))
    }

    /// The memory the decoded pixels take.
    pub(super) fn weight(&self) -> usize {
        weight(&self.image)
    }

    /// It has more than one frame.
    pub(super) fn moves(&self) -> bool {
        self.image.frame_count() > 1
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

pub(super) fn weight(image: &RenderImage) -> usize {
    let size = image.size(0);
    let pixels = i64::from(size.width.0) * i64::from(size.height.0);
    usize::try_from(pixels * 4).unwrap_or(0) * image.frame_count()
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

    // An `async fn` would hold on to the `App`.
    #[expect(clippy::manual_async_fn)]
    fn load(
        wanted: Self::Source,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            std::iter::once(&wanted.path)
                .chain(wanted.instead.as_ref())
                .filter_map(|path| read(path))
                .find_map(|bytes| decode(&bytes, &wanted))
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

/// A picture shrunk to the size wanted. Of one that moves, its first frame.
pub(super) fn decode(bytes: &[u8], wanted: &Wanted) -> Option<Loaded> {
    if image::guess_format(bytes).is_err() {
        return draw(bytes, wanted);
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
    let clear = sees_through(&pixels);
    blue_first(&mut pixels);
    Some(Loaded {
        image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
        width: width as f32,
        height: height as f32,
        vector: false,
        clear,
        bytes: bytes.len() as u64,
    })
}

/// Every frame of a picture that moves, shrunk to the size wanted. `None`
/// when it stands still, or would take more than `most` bytes of memory.
pub(super) fn decode_moving(bytes: &[u8], wanted: &Wanted, most: usize) -> Option<Loaded> {
    let from = Cursor::new(bytes);
    let (size, frames): ((u32, u32), Frames<'_>) = match image::guess_format(bytes).ok()? {
        ImageFormat::Gif => {
            let gif = GifDecoder::new(from).ok()?;
            (gif.dimensions(), gif.into_frames())
        }
        ImageFormat::WebP => {
            let webp = WebPDecoder::new(from).ok()?;
            if !webp.has_animation() {
                return None;
            }
            (webp.dimensions(), webp.into_frames())
        }
        ImageFormat::Png => {
            let png = PngDecoder::new(from).ok()?;
            if !png.is_apng().ok()? {
                return None;
            }
            (png.dimensions(), png.apng().ok()?.into_frames())
        }
        _ => return None,
    };
    let (width, height) = size;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > LARGEST_FRAME {
        return None;
    }
    let scale = wanted.scale(width as f32, height as f32);
    let (mut shown, mut taken, mut clear) = (Vec::new(), 0, false);
    // A file cut short plays as far as it goes.
    for frame in frames.map_while(Result::ok) {
        let delay = paced(frame.delay());
        let mut pixels = frame.into_buffer();
        if scale < 1. {
            let side = |side: u32| ((side as f32 * scale).round() as u32).max(1);
            pixels = imageops::thumbnail(&pixels, side(width), side(height));
        }
        taken += pixels.len();
        if taken > most {
            return None;
        }
        clear |= sees_through(&pixels);
        blue_first(&mut pixels);
        shown.push(Frame::from_parts(pixels, 0, 0, delay));
    }
    (shown.len() > 1).then(|| Loaded {
        image: Arc::new(RenderImage::new(shown)),
        width: width as f32,
        height: height as f32,
        vector: false,
        clear,
        bytes: bytes.len() as u64,
    })
}

/// How long a frame shows. Many files say no time at all, which every
/// browser takes for a tenth of a second.
fn paced(delay: Delay) -> Delay {
    let (over, under) = delay.numer_denom_ms();
    if over < under.saturating_mul(20) {
        Delay::from_numer_denom_ms(100, 1)
    } else {
        delay
    }
}

fn sees_through(pixels: &RgbaImage) -> bool {
    pixels.pixels().any(|pixel| pixel.0[3] < 255)
}

/// The renderer takes blue first.
pub(super) fn blue_first(pixels: &mut RgbaImage) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

/// Draws an SVG at the size wanted.
fn draw(bytes: &[u8], wanted: &Wanted) -> Option<Loaded> {
    let drawing = Drawing::read(bytes)?;
    let (width, height) = drawing.size();
    let scale = wanted
        .scale(width, height)
        .min(LONGEST_DRAWN / width.max(height));
    let mut pixels = drawing.draw(scale)?;
    blue_first(&mut pixels);
    Some(Loaded {
        image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
        width: width.round().max(1.),
        height: height.round().max(1.),
        vector: true,
        clear: true,
        bytes: bytes.len() as u64,
    })
}

/// The pictures of one kind kept, the one shown last at the back.
pub(super) struct Shelf<K> {
    kept: VecDeque<Kept<K>>,
    /// What they take together.
    bytes: usize,
}

struct Kept<K> {
    wanted: K,
    /// Nothing until it is read.
    bytes: usize,
}

impl<K> Default for Shelf<K> {
    fn default() -> Self {
        Self {
            kept: VecDeque::new(),
            bytes: 0,
        }
    }
}

impl<K: 'static> Global for Shelf<K> {}

impl<K: Clone + PartialEq> Shelf<K> {
    /// Puts `wanted` at the back, and gives what there is no more room for.
    pub(super) fn show(&mut self, wanted: &K, bytes: usize) -> Vec<K> {
        let same = |kept: &Kept<K>| kept.wanted == *wanted;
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
    for old in cx.default_global::<Shelf<Wanted>>().show(wanted, bytes) {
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
