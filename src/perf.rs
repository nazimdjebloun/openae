//! Timings for the performance check. Built
//! only with `--features perf`; without it every function here does nothing
//! and costs nothing.
//!
//! Each line goes to stderr, starting with `perf` and the milliseconds since
//! launch:
//! - `span <label> <ms>`: openAE code that ran on the UI thread; `slow-span`
//!   instead when it took longer than `SLOW_SPAN_MS` (8 ms), half a 60 Hz frame,
//!   so the blocks worth looking at stand out;
//! - `bg <label> <ms>`: work on the background executor;
//! - `shown <label> <ms>`: from a start (a click, a disk change) to the paint
//!   of the frame that first shows the result;
//! - `frames`: once a second while frames are drawn, gpui's own profile of
//!   them: count, draw time (p50, p99, max), and the presented frames that
//!   missed their refresh (late), with how many refreshes they missed.

use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Window};
#[cfg(feature = "perf")]
use gpui_kit::{RefreshIntervalFrames, canvas};

/// UI-thread work longer than this is logged as `slow-span`.
#[cfg(feature = "perf")]
pub const SLOW_SPAN_MS: f64 = 8.0;

/// Starts the clock the log lines count from. Call it first thing.
pub fn launched() {
    #[cfg(feature = "perf")]
    since_launch();
}

/// Runs `f`, logging how long it took on the UI thread.
pub fn span<R>(label: impl FnOnce() -> String, f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "perf")]
    {
        let started = Instant::now();
        let result = f();
        let slow = started.elapsed().as_secs_f64() * 1e3 > SLOW_SPAN_MS;
        log(if slow { "slow-span" } else { "span" }, &label(), started);
        result
    }
    #[cfg(not(feature = "perf"))]
    {
        let _ = label;
        f()
    }
}

/// Logs `label` as background work that began at `started`.
pub fn background(label: impl FnOnce() -> String, started: Instant) {
    #[cfg(feature = "perf")]
    log("bg", &label(), started);
    #[cfg(not(feature = "perf"))]
    let _ = (label, started);
}

/// Things started but not yet on screen. [`Shown::element`] logs them all
/// when it is painted, so put it in the view that shows the result, and only
/// once the result is there.
#[derive(Clone, Default)]
pub struct Shown {
    #[cfg(feature = "perf")]
    waiting: std::rc::Rc<std::cell::RefCell<Vec<(String, Instant)>>>,
}

impl Shown {
    /// Waits for the next paint of [`Self::element`] to log `label`.
    pub fn start(&self, label: impl FnOnce() -> String, started: Instant) {
        #[cfg(feature = "perf")]
        self.waiting.borrow_mut().push((label(), started));
        #[cfg(not(feature = "perf"))]
        let _ = (label, started);
    }

    /// An invisible element that logs what is waiting when painted.
    pub fn element(&self) -> Option<AnyElement> {
        #[cfg(feature = "perf")]
        {
            if self.waiting.borrow().is_empty() {
                return None;
            }
            let waiting = self.waiting.clone();
            Some(
                canvas(
                    |_, _, _| (),
                    move |_, _, _, _| {
                        for (label, started) in waiting.borrow_mut().drain(..) {
                            log("shown", &label, started);
                        }
                    },
                )
                .absolute()
                .size_0()
                .into_any_element(),
            )
        }
        #[cfg(not(feature = "perf"))]
        None
    }
}

/// Starts waiting on work for a path (a folder's listing) before they wait
/// on a paint. The first start for a path counts.
#[derive(Default)]
pub struct Pending {
    #[cfg(feature = "perf")]
    started: std::collections::HashMap<std::path::PathBuf, (String, Instant)>,
}

impl Pending {
    /// Work for `path` began now.
    pub fn start(&mut self, path: &std::path::Path, label: impl FnOnce() -> String) {
        #[cfg(feature = "perf")]
        self.started
            .entry(path.to_path_buf())
            .or_insert_with(|| (label(), Instant::now()));
        #[cfg(not(feature = "perf"))]
        let _ = (path, label);
    }

    /// The work for `path` is done; its result waits on `shown`'s paint, or,
    /// with `None`, there is nothing new to show.
    pub fn finish(&mut self, path: &std::path::Path, shown: Option<&Shown>) {
        #[cfg(feature = "perf")]
        if let (Some((label, started)), Some(shown)) = (self.started.remove(path), shown) {
            shown.start(|| label, started);
        }
        #[cfg(not(feature = "perf"))]
        let _ = (path, shown);
    }
}

/// Logs gpui's frame profile of `window` once a second, while it draws.
pub fn watch_frames<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
    #[cfg(feature = "perf")]
    cx.spawn_in(window, async move |this, cx| {
        let mut last = Vec::new();
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let Ok(now) = this.update_in(cx, |_, window, _| {
                window.frame_duration_snapshot().by_refresh_interval
            }) else {
                break;
            };
            for frames in &now {
                let delta = match last
                    .iter()
                    .find(|old: &&RefreshIntervalFrames| {
                        old.refresh_interval == frames.refresh_interval
                    }) {
                    Some(old) => frames.since(old),
                    None => frames.clone(),
                };
                if delta.frames_drawn == 0 {
                    continue;
                }
                let ms = |ns: u64| ns as f64 / 1e6;
                let draw = &delta.draw_duration;
                write(format!(
                    "perf {:>7} frames n={} draw p50={:.2} p99={:.2} max={:.2} late={} missed={} refresh={:.1}",
                    since_launch(),
                    delta.frames_drawn,
                    ms(draw.value_at_quantile(0.5)),
                    ms(draw.value_at_quantile(0.99)),
                    ms(draw.max()),
                    delta.frames_late,
                    delta.missed_refreshes,
                    frames
                        .refresh_interval
                        .map_or(0., |interval| interval.as_secs_f64() * 1e3),
                ));
            }
            last = now;
        }
    })
    .detach();
    #[cfg(not(feature = "perf"))]
    let _ = (window, cx);
}

#[cfg(feature = "perf")]
fn log(kind: &str, label: &str, started: Instant) {
    let ms = started.elapsed().as_secs_f64() * 1e3;
    write(format!("perf {:>7} {kind} {label} {ms:.2}", since_launch()));
}

/// Hands `line` to a thread that writes stderr, so a slow write (a file
/// being scanned, a full pipe) never shows up in the UI thread's timings.
#[cfg(feature = "perf")]
fn write(line: String) {
    static LINES: std::sync::OnceLock<smol::channel::Sender<String>> = std::sync::OnceLock::new();
    let lines = LINES.get_or_init(|| {
        let (send, receive) = smol::channel::unbounded::<String>();
        std::thread::spawn(move || {
            while let Ok(line) = receive.recv_blocking() {
                eprintln!("{line}");
            }
        });
        send
    });
    // Unbounded, so this never waits.
    lines.try_send(line).ok();
}

/// Milliseconds since the first timing call, close enough to launch.
#[cfg(feature = "perf")]
fn since_launch() -> u128 {
    static LAUNCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    LAUNCH.get_or_init(Instant::now).elapsed().as_millis()
}
