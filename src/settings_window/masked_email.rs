//! A blurred stand-in for an email address.
//!
//! The address is never drawn while hidden. A small procedural bitmap is made
//! from its shape, blurred, and tinted like secondary text, so the result reads
//! as a blurred line of text without exposing the characters. Images are kept
//! per email and text color so repainting and toggling are instant.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use gpui_kit::{ImageSource, Img, Pixels, RenderImage, Styled as _, img, px};
use image::{DynamicImage, Frame, Rgba as Pixel, RgbaImage};
use parking_lot::Mutex;

use crate::ui::tokens::color;

/// The height the masked line occupies.
const HEIGHT: f32 = 18.;
/// Drawn at twice the logical size so the blur stays smooth.
const SCALE: f32 = 2.;

type Key = (u64, u32, [u8; 3], u32);

static CACHE: LazyLock<Mutex<HashMap<Key, Arc<RenderImage>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A blurred image roughly as wide as the address that was masked.
pub(super) fn masked_email(email: &str) -> Img {
    let chars = email.chars().count().clamp(6, 36) as f32;
    let width = px((chars * 6.2 + 8.).clamp(64., 220.));
    let tint = color::text_secondary();
    let rgb = [
        (tint.r.clamp(0., 1.) * 255.).round() as u8,
        (tint.g.clamp(0., 1.) * 255.).round() as u8,
        (tint.b.clamp(0., 1.) * 255.).round() as u8,
    ];
    let alpha = (tint.a.clamp(0., 1.) * 255.).round() as u32;
    let image = image_for(email, width, rgb, alpha);
    img(ImageSource::Render(image))
        .w(width)
        .h(px(HEIGHT))
        .flex_shrink_0()
}

fn image_for(email: &str, width: Pixels, rgb: [u8; 3], alpha: u32) -> Arc<RenderImage> {
    let width_px = (f32::from(width) * SCALE).round().max(1.) as u32;
    let height_px = (HEIGHT * SCALE).round().max(1.) as u32;
    let key = (hash(email), width_px, rgb, alpha);
    if let Some(hit) = CACHE.lock().get(&key) {
        return hit.clone();
    }

    let mut mask = RgbaImage::from_pixel(width_px, height_px, Pixel([0, 0, 0, 0]));
    let chars: Vec<char> = email.chars().collect();
    let count = chars.len().max(1);
    let pad = width_px as f32 * 0.07;
    let usable = width_px as f32 - 2. * pad;
    let step = usable / count as f32;

    for (index, ch) in chars.iter().enumerate() {
        let code = *ch as u32;
        let is_narrow = matches!(ch, '.' | ',' | '_' | '-' | '\'' | '`');
        let tall = if is_narrow {
            0.34
        } else if *ch == '@' {
            0.78
        } else if ch.is_ascii_uppercase() {
            0.76
        } else {
            0.58 + ((code.wrapping_mul(2_654_435_761) >> 24) as f32 / 255.) * 0.22
        };
        let glyph_height = (height_px as f32 * tall).max(2.);
        let glyph_width = if is_narrow {
            (step * 0.34).max(2.)
        } else {
            (step * (0.58 + ((code.wrapping_mul(40_503) >> 8 & 255) as f32 / 255.) * 0.28)).max(2.5)
        };
        let jitter =
            (((code.wrapping_mul(2_654_435_761) >> 16 & 255) as f32 / 255.) - 0.5) * step * 0.22;
        let center_x = pad + (index as f32 + 0.5) * step + jitter;
        let center_y = height_px as f32 * (0.5 + (((code >> 4) & 15) as f32 / 15. - 0.5) * 0.14);
        fill_ellipse(
            &mut mask,
            center_x,
            center_y,
            glyph_width,
            glyph_height,
            if is_narrow { 245 } else { 255 },
        );
    }

    let sigma = (height_px as f32 * 0.24).max(2.5);
    let blurred = DynamicImage::ImageRgba8(mask).blur(sigma).to_rgba8();
    let mut pixels = RgbaImage::from_pixel(width_px, height_px, Pixel([0, 0, 0, 0]));
    for (x, y, out) in pixels.enumerate_pixels_mut() {
        let coverage = f32::from(blurred.get_pixel(x, y)[3]) / 255.;
        let a = (coverage * alpha as f32 * 1.08).round().clamp(0., 255.) as u8;
        // The renderer expects BGRA.
        *out = Pixel([rgb[2], rgb[1], rgb[0], a]);
    }
    let image = Arc::new(RenderImage::new(vec![Frame::new(pixels)]));
    CACHE.lock().insert(key, image.clone());
    image
}

fn hash(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn fill_ellipse(mask: &mut RgbaImage, cx: f32, cy: f32, width: f32, height: f32, alpha: u8) {
    let (w, h) = (mask.width() as f32, mask.height() as f32);
    let left = ((cx - width / 2.).floor().max(0.)) as u32;
    let right = ((cx + width / 2.).ceil().min(w)) as u32;
    let top = ((cy - height / 2.).floor().max(0.)) as u32;
    let bottom = ((cy + height / 2.).ceil().min(h)) as u32;
    let (rx, ry) = ((width / 2.).max(0.5), (height / 2.).max(0.5));
    for y in top..bottom {
        for x in left..right {
            let dx = (x as f32 + 0.5 - cx) / rx;
            let dy = (y as f32 + 0.5 - cy) / ry;
            if dx * dx + dy * dy <= 1. {
                let pixel = mask.get_pixel_mut(x, y);
                pixel[3] = pixel[3].max(alpha);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_masked_email_is_a_blurred_line_of_the_right_shape() {
        let image = image_for("dev@example.com", px(120.), [128, 128, 128], 255);
        let frame = image.as_bytes(0).expect("pixels");
        assert_eq!(image.size(0).width.0, 240);
        assert_eq!(image.size(0).height.0, 36);
        assert!(frame.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
        // The middle carries the blur; the outer corners stay nearly clear.
        let center = ((18 * 240 + 120) * 4) + 3;
        assert!(frame[center] > 20);
        assert!(frame[3] < 20);
    }
}
