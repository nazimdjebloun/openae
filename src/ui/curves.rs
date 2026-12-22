//! Animation curves. Each maps progress `t` (0 at the start, 1 at the end)
//! to how far along the motion is.

/// Ease-out that overshoots and settles back, so a motion lands with a small
/// bounce: it passes the target by about 10% near the end, then returns.
pub fn ease_out_back(t: f32) -> f32 {
    const OVERSHOOT: f32 = 1.701_58;
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + (OVERSHOOT + 1.0) * t * t * t + OVERSHOOT * t * t
}
