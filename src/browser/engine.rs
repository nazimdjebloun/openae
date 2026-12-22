//! The one Chromium all pages run in: getting it, starting it when the first
//! page needs it, and keeping projects and agents apart in it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use browser::{Engine, Jar, Page, Signals, Viewport, install};
use futures::FutureExt as _;
use futures::future::Shared;
use gpui_kit::prelude::*;
use gpui_kit::{App, AsyncApp, Entity, Global, SharedString, Task};

/// How often a download's progress is shown.
const SHOW_EVERY: Duration = Duration::from_millis(100);

/// Whether there is a Chromium to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Setup {
    /// It was never downloaded. The user is asked first.
    Missing,
    /// This many bytes have come.
    Downloading(u64),
    /// The download went wrong.
    Failed(SharedString),
    /// Its program.
    Ready(PathBuf),
}

/// How long Chromium stays when its last page is closed.
const REST: Duration = Duration::from_secs(5 * 60);

type Starting = Shared<Task<Result<Arc<Engine>, SharedString>>>;

/// See the module's docs.
pub(crate) struct Browser {
    setup: Setup,
    engine: Option<Starting>,
    /// Sign-ins, apart for each project, and for its user and its agents.
    jars: HashMap<(PathBuf, bool), Jar>,
    download: Option<Task<()>>,
    resting: Option<Task<()>>,
    stop: Arc<AtomicBool>,
}

struct Shown(Entity<Browser>);

impl Global for Shown {}

/// The app's browser.
pub(crate) fn browser(cx: &mut App) -> Entity<Browser> {
    if let Some(shown) = cx.try_global::<Shown>() {
        return shown.0.clone();
    }
    let program = folder().as_deref().and_then(install::installed);
    let browser = cx.new(|_| Browser {
        setup: program.map_or(Setup::Missing, Setup::Ready),
        engine: None,
        jars: HashMap::new(),
        download: None,
        resting: None,
        stop: Arc::default(),
    });
    cx.set_global(Shown(browser.clone()));
    browser
}

/// Ends Chromium, and any download: openAE is closing.
pub(crate) fn end(cx: &mut App) {
    if let Some(shown) = cx.try_global::<Shown>() {
        let browser = shown.0.clone();
        browser.update(cx, |browser, _| {
            browser.stop.store(true, Ordering::Relaxed);
            browser.download = None;
            browser.engine = None;
            browser.jars.clear();
        });
    }
}

/// Ends Chromium in a while, unless a page needs it by then. Someone who
/// closes a page and opens it again is still signed in.
pub(super) fn rest(cx: &mut App) {
    let Some(shown) = cx.try_global::<Shown>() else {
        return;
    };
    shown.0.clone().update(cx, |browser, cx| {
        browser.resting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            this.update(cx, |this, cx| {
                if !super::list::any(cx) {
                    this.engine = None;
                    this.jars.clear();
                }
            })
            .ok();
        }));
    });
}

/// Where Chromium is kept, beside the pictures openAE keeps. A trial run
/// with a state folder of its own keeps it there.
fn folder() -> Option<PathBuf> {
    // Tests never touch the user's.
    if cfg!(test) {
        return None;
    }
    let own = std::env::var_os(projects::state::STATE_DIR_VAR).filter(|dir| !dir.is_empty());
    match own {
        Some(dir) => Some(PathBuf::from(dir).join("browser")),
        None => Some(dirs::cache_dir()?.join("openAE").join("browser")),
    }
}

impl Browser {
    pub(crate) fn setup(&self) -> &Setup {
        &self.setup
    }

    /// Runs `program` instead of a downloaded one.
    #[cfg(test)]
    pub(crate) fn use_for_test(&mut self, program: PathBuf) {
        self.setup = Setup::Ready(program);
    }

    /// Downloads Chromium: the user asked for it.
    pub(crate) fn download(&mut self, cx: &mut Context<Self>) {
        if matches!(self.setup, Setup::Downloading(_) | Setup::Ready(_)) {
            return;
        }
        let Some(folder) = folder() else {
            return;
        };
        self.setup = Setup::Downloading(0);
        self.stop = Arc::default();
        let stop = self.stop.clone();
        let came = Arc::new(AtomicU64::new(0));
        let counted = came.clone();
        let mut done = cx
            .background_executor()
            .spawn(smol::unblock(move || {
                install::install(&folder, &stop, |bytes| {
                    counted.store(bytes, Ordering::Relaxed);
                })
            }))
            .fuse();
        self.download = Some(cx.spawn(async move |this, cx| {
            let result = loop {
                let mut tick = cx.background_executor().timer(SHOW_EVERY).fuse();
                futures::select_biased! {
                    result = done => break result,
                    _ = tick => {}
                }
                let bytes = came.load(Ordering::Relaxed);
                this.update(cx, |this, cx| {
                    if matches!(this.setup, Setup::Downloading(_)) {
                        this.setup = Setup::Downloading(bytes);
                        cx.notify();
                    }
                })
                .ok();
            };
            this.update(cx, |this, cx| {
                this.download = None;
                this.setup = match result {
                    Ok(program) => Setup::Ready(program),
                    // The user stopped it.
                    Err(_) if this.stop.load(Ordering::Relaxed) => Setup::Missing,
                    Err(error) => {
                        host::log::warn("browser", format_args!("{error}"));
                        Setup::Failed(error.into())
                    }
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Throws the downloaded Chromium away. No page may be open.
    pub(crate) fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = folder().filter(|_| !super::list::any(cx)) else {
            return;
        };
        self.engine = None;
        self.jars.clear();
        self.setup = Setup::Missing;
        cx.background_executor()
            .spawn(smol::unblock(move || {
                if let Err(error) = install::remove(&folder) {
                    host::log::warn("browser", format_args!("{error}"));
                }
            }))
            .detach();
        cx.notify();
    }

    pub(crate) fn stop_download(&mut self, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        cx.notify();
    }

    /// Chromium, started now unless it runs already.
    fn engine(&mut self, cx: &mut Context<Self>) -> Result<Starting, SharedString> {
        let Setup::Ready(program) = &self.setup else {
            return Err("The browser hasn't been downloaded.".into());
        };
        // One that stopped, or never started, is replaced.
        let over = self
            .engine
            .as_ref()
            .and_then(|engine| engine.peek())
            .is_some_and(|engine| engine.as_ref().map_or(true, |engine| engine.ended()));
        if over {
            self.engine = None;
            self.jars.clear();
        }
        if let Some(engine) = &self.engine {
            return Ok(engine.clone());
        }
        let program = program.clone();
        let running = std::env::temp_dir().join(format!("openae-browser-{}", std::process::id()));
        let starting = cx
            .spawn(async move |_, cx| {
                let scale = cx.update(largest_scale);
                smol::unblock(move || Engine::start(&program, &running, scale))
                    .await
                    .map_err(|error| {
                        host::log::error("browser", format_args!("{error}"));
                        SharedString::from(error)
                    })
            })
            .shared();
        self.engine = Some(starting.clone());
        Ok(starting)
    }

    /// Opens an empty page for the project at `root`. Agents have sign-ins
    /// of their own, so what the user signs in to stays theirs.
    pub(super) fn open(
        &mut self,
        root: &Path,
        agents: bool,
        viewport: Viewport,
        cx: &mut Context<Self>,
    ) -> Task<Result<(Arc<Page>, Signals), SharedString>> {
        let engine = match self.engine(cx) {
            Ok(engine) => engine,
            Err(error) => return Task::ready(Err(error)),
        };
        let key = (root.to_path_buf(), agents);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let failed = |error: browser::Trouble| SharedString::from(error.to_string());
            let engine = engine.await?;
            let kept = this
                .read_with(cx, |this, _| this.jars.get(&key).cloned())
                .ok()
                .flatten();
            let jar = match kept {
                Some(jar) => jar,
                None => {
                    let jar = engine.jar().await.map_err(failed)?;
                    // Two pages may have asked at once: the first jar stays.
                    this.update(cx, |this, _| this.jars.entry(key).or_insert(jar).clone())
                        .map_err(|_| SharedString::from("openAE is closing."))?
                }
            };
            engine.open(&jar, viewport).await.map_err(failed)
        })
    }
}

/// The scale of the sharpest screen a window is on.
fn largest_scale(cx: &mut App) -> f64 {
    let mut largest = 1_f32;
    for window in cx.windows() {
        if let Ok(scale) = window.update(cx, |_, window, _| window.scale_factor()) {
            largest = largest.max(scale);
        }
    }
    f64::from(largest)
}
