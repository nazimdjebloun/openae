//! Launch: settings, projects and the last project reopened, gpui-kit set up,
//! and one window on the project given on the command line, the last one, or
//! the empty project prompt.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, DisplayId, Pixels, QuitMode, Task, WindowBounds, WindowOptions,
    point, px, size,
};
use host::log::LogErr as _;
use projects::migrate_legacy_state;
use projects::state::{self, WindowBoundsState};
use sessions::{OpenStep, SessionError, SessionStore};
use settings::SETTINGS_FILE;

use crate::chat::Database;
use crate::opening_window::{self, Choice, Failure, Showing};
use crate::project_store::ProjectStore;
use crate::settings_store::SettingsStore;
use crate::ui::{size, window_effects};

/// The app's SQLite file, in the state folder.
pub const DATABASE_FILE: &str = "openae.db";

/// How long the database may take to be brought up to date before a window
/// says so.
const UNSEEN_UPDATE: Duration = Duration::from_millis(330);

/// How long agents get to stop before openAE quits anyway.
const LONGEST_END: Duration = Duration::from_secs(5);

/// `openae [folder]`. Without a folder, openAE reopens the last project when
/// "Reopen last project" is on, or shows the project prompt.
pub fn run() {
    crate::perf::launched();
    let state_dir = state::state_dir();
    if let Some(dir) = &state_dir {
        host::log::init(dir);
    }
    log_panics();
    let cli_folder = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .map(|path| std::path::absolute(&path).unwrap_or(path))
        .filter(|path| path.is_dir());

    // Loaded once here; from now on memory holds them, written by their
    // stores.
    let settings_file = state_dir.as_ref().map(|dir| dir.join(SETTINGS_FILE));
    let settings = crate::perf::span(
        || "load settings".into(),
        || SettingsStore::load(settings_file),
    );
    let projects = crate::perf::span(
        || "load projects".into(),
        || {
            if let Some(dir) = &state_dir
                && let Err(err) = migrate_legacy_state(dir)
            {
                host::log::error(
                    "projects",
                    format_args!("couldn't migrate old state: {err}"),
                );
            }
            ProjectStore::load(state_dir.clone())
        },
    );
    // The session database is opened once and shared by all windows and
    // project switches. That goes on beside the rest of the launch, with the
    // chats of the project about to open: a long history on a disk that has
    // not read it yet takes longer than everything else together.
    let first_project = cli_folder.clone().or_else(|| {
        let last = projects.last_or_recent()?;
        settings.settings().reopen_last.then_some(last.path)
    });
    let opening = Opening::new(state_dir, first_project);
    let progress = opening.start();

    gpui_kit::application()
        .with_assets(crate::assets::Assets)
        .run(move |cx| {
            // The bundled fonts, and the list of installed families the
            // settings offer.
            crate::perf::span(|| "fonts".into(), || crate::ui::fonts::install(cx));
            // Before `init`, which looks for a code font unless the theme
            // names one. Looking asks for a font nobody has, and Windows then
            // reads every font on the machine again: half of a warm start.
            crate::ui::theme::name_code_font(cx);
            crate::perf::span(|| "gpui-kit init".into(), || gpui_kit::init(cx));
            let snapshot = settings.settings().clone();
            let settings = cx.new(|_| settings);
            let projects = cx.new(|_| projects);
            // Folders are looked at and favicons found off the main thread;
            // tiles show initials until they arrive.
            projects.update(cx, |store, cx| store.look_at_folders(cx));
            crate::ui::runtime::apply(&snapshot, false);
            crate::terminals::list::apply(&snapshot, cx);
            crate::browser::list::apply(&snapshot, cx);
            crate::perf::span(|| "theme".into(), || crate::ui::theme::install(cx));
            crate::editor::highlight::warm_up(cx);
            crate::commands::init(cx);
            crate::provider_updates::ProviderUpdates::shared(&settings, cx)
                .update(cx, |updates, cx| updates.start(cx));

            // Quitting on the last window closing is ours to call (below),
            // not GPUI's automatic quit: that one fires on any moment with
            // no window, even one a pending open is about to fill.
            cx.set_quit_mode(QuitMode::Explicit);

            let launch = Launch {
                settings,
                projects,
                cli_folder,
                reopen_last: snapshot.reopen_last,
            };
            match wait_unseen(&progress) {
                Progress::Done(Ok(sessions)) => {
                    let window = launch.open(sessions, cx);
                    cx.spawn(async move |cx| {
                        if window
                            .await
                            .log_err("app", "open the first window")
                            .is_none()
                        {
                            cx.update(|cx| cx.quit());
                        }
                    })
                    .detach();
                }
                slow => open_in_sight(launch, opening, progress, slow, snapshot, cx),
            }
        });
}

/// The database file, and how to open it.
struct Opening {
    /// None when this system has no place for it.
    file: Option<PathBuf>,
    /// The project whose chats are read right away.
    first_project: Option<PathBuf>,
}

/// How opening the database goes.
enum Progress {
    Step(OpenStep),
    Done(Result<Database, SessionError>),
}

impl Opening {
    fn new(folder: Option<PathBuf>, first_project: Option<PathBuf>) -> Self {
        Self {
            file: folder.map(|folder| folder.join(DATABASE_FILE)),
            first_project,
        }
    }

    /// Opens the database on a thread of its own.
    fn start(&self) -> smol::channel::Receiver<Progress> {
        let (tell, progress) = smol::channel::unbounded();
        let (file, first_project) = (self.file.clone(), self.first_project.clone());
        std::thread::spawn(move || {
            let opened = crate::perf::span(
                || "open database".into(),
                || {
                    let file = file.ok_or_else(|| {
                        std::io::Error::other("this system names no folder to keep them in")
                    })?;
                    let store = SessionStore::open_telling(file, |step| {
                        let _ = tell.try_send(Progress::Step(step));
                    })?;
                    let database = Database::new(store);
                    if let Some(root) = first_project {
                        let _ = database.read_ahead(&root, Vec::new()).recv_blocking();
                    }
                    Ok(database)
                },
            );
            let _ = tell.try_send(Progress::Done(opened));
        });
        progress
    }

    fn failure(&self, error: &SessionError) -> Showing {
        Showing::Failed(Failure {
            problem: format!("The reason: {error}.").into(),
            backup: self
                .file
                .as_ref()
                .and_then(|file| sessions::backups(file).into_iter().next()),
            folder: self
                .file
                .as_ref()
                .and_then(|file| Some(file.parent()?.to_owned())),
        })
    }
}

fn log_failure(error: &SessionError) {
    host::log::error(
        "sessions",
        format_args!("couldn't open the database: {error}"),
    );
}

/// Waits for the database, unless it is being updated and that takes long
/// enough to say so.
fn wait_unseen(progress: &smol::channel::Receiver<Progress>) -> Progress {
    smol::block_on(async {
        let mut last = match progress.recv().await {
            Ok(Progress::Step(step)) => step,
            Ok(done) => return done,
            Err(_) => return stopped(),
        };
        let mut patience = smol::Timer::after(UNSEEN_UPDATE);
        loop {
            let next = smol::future::or(async { Some(progress.recv().await) }, async {
                (&mut patience).await;
                None
            });
            match next.await {
                Some(Ok(Progress::Step(step))) => last = step,
                Some(Ok(done)) => return done,
                Some(Err(_)) => return stopped(),
                None => return Progress::Step(last),
            }
        }
    })
}

/// The thread that opens the database is gone without a word. The panic is in
/// the log.
fn stopped() -> Progress {
    Progress::Done(Err(std::io::Error::other(
        "opening them ran into a mistake in openAE",
    )
    .into()))
}

/// Goes on opening the database behind a small window, up to the first
/// project window.
fn open_in_sight(
    launch: Launch,
    opening: Opening,
    mut progress: smol::channel::Receiver<Progress>,
    first: Progress,
    settings: settings::Settings,
    cx: &mut App,
) {
    let showing = match &first {
        Progress::Step(step) => Showing::Working(Some(*step)),
        Progress::Done(Ok(_)) => Showing::Working(None),
        Progress::Done(Err(error)) => opening.failure(error),
    };
    let window = opening_window::open(showing, settings, cx);
    cx.spawn(async move |cx| {
        let Some((window, view)) = window.await.log_err("app", "open the first window") else {
            return cx.update(|cx| cx.quit());
        };
        let (choose, choices) = smol::channel::unbounded();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, choice: &Choice, _| {
                let _ = choose.try_send(choice.clone());
            })
            .detach();
            cx.activate(true);
        });
        let show = |showing: Showing, cx: &mut gpui_kit::AsyncApp| {
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.show(showing, window, cx));
                })
                .log_err("app", "show how opening the database goes");
        };
        let mut next = match first {
            Progress::Step(_) => None,
            done => Some(done),
        };
        loop {
            let done = match next.take() {
                Some(done) => done,
                None => progress.recv().await.unwrap_or_else(|_| stopped()),
            };
            let error = match done {
                Progress::Step(step) => {
                    show(Showing::Working(Some(step)), cx);
                    continue;
                }
                Progress::Done(Ok(database)) => {
                    let opened = cx.update(|cx| launch.open(database, cx)).await;
                    if opened.log_err("app", "open the first window").is_none() {
                        return cx.update(|cx| cx.quit());
                    }
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                    return;
                }
                Progress::Done(Err(error)) => error,
            };
            log_failure(&error);
            show(opening.failure(&error), cx);
            // One that fails too is said in its place.
            loop {
                let Ok(choice) = choices.recv().await else {
                    return;
                };
                show(Showing::Working(None), cx);
                let (Choice::Restore(backup), Some(file)) = (choice, opening.file.clone()) else {
                    break;
                };
                let restored =
                    smol::unblock(move || sessions::restore_backup(&file, &backup)).await;
                match restored {
                    Ok(aside) => {
                        host::log::info(
                            "sessions",
                            format_args!("restored a backup; the old one is {}", aside.display()),
                        );
                        break;
                    }
                    Err(error) => {
                        log_failure(&error);
                        show(opening.failure(&error), cx);
                    }
                }
            }
            progress = opening.start();
        }
    })
    .detach();
}

/// Quits once the agents have stopped, or when that takes too long.
fn quit_when_ended(sessions: Database, cx: &mut App) {
    let ended = cx
        .background_executor()
        .spawn(async { crate::chat::store::wait_for_ends() });
    let too_long = cx.background_executor().timer(LONGEST_END);
    cx.spawn(async move |cx| {
        smol::future::or(ended, too_long).await;
        // The last chats go only after their window, and store what their
        // agents were in the middle of.
        sessions.finish();
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Puts panics in the log too: a release build has no console to show them.
fn log_panics() {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        host::log::error("panic", panic);
        print(panic);
    }));
}

/// What the first window opens with, but for the database.
struct Launch {
    /// App-wide settings, shared with the settings window.
    settings: gpui_kit::Entity<SettingsStore>,
    /// App-wide projects and their saved layouts.
    projects: gpui_kit::Entity<ProjectStore>,
    /// The folder openAE was started with.
    cli_folder: Option<PathBuf>,
    /// Whether to reopen the last project when no folder is given.
    reopen_last: bool,
}

impl Launch {
    /// Opens the first project window.
    fn open(self, sessions: Database, cx: &mut App) -> WindowTask {
        self.end_with_last_window(&sessions, cx);
        let project_id = match &self.cli_folder {
            Some(folder) => match self
                .projects
                .update(cx, |store, cx| store.add_path(folder, cx))
            {
                Ok(id) => Some(id),
                Err(err) => {
                    host::log::error(
                        "projects",
                        format_args!("couldn't open {}: {err}", folder.display()),
                    );
                    self.last_project(cx)
                }
            },
            None => self.last_project(cx),
        };
        let window = open_project_window(self.settings, self.projects, sessions, project_id, cx);
        cx.activate(true);
        window
    }

    /// Saves and quits once the last window is closed.
    fn end_with_last_window(&self, sessions: &Database, cx: &mut App) {
        let (settings, projects) = (self.settings.clone(), self.projects.clone());
        let sessions = sessions.clone();
        cx.on_window_closed(move |cx, window_id| {
            if let Some(root) = crate::windows::closed(window_id, cx) {
                crate::terminals::list::close_of(&root, cx);
                crate::browser::list::close_of(&root, cx);
                crate::chat::at_work::end_of(&root, cx);
            }
            if cx.windows().is_empty() {
                crate::chat::at_work::end_all(cx);
                crate::chat::pool::clear(cx);
                crate::terminals::list::clear(cx);
                crate::browser::list::clear(cx);
                crate::chat::drafts::save_now(cx);
                sessions.finish();
                settings.update(cx, |store, _| store.flush_blocking());
                projects.update(cx, |store, _| store.flush_blocking());
                quit_when_ended(sessions.clone(), cx);
            }
        })
        .detach();
    }

    /// The project to open on launch, if any: the last one when reopening is
    /// on. A missing folder still counts, so the window can offer to relink
    /// or remove it.
    fn last_project(&self, cx: &mut App) -> Option<projects::ProjectId> {
        if !self.reopen_last {
            return None;
        }
        let id = self
            .projects
            .read(cx)
            .last_or_recent()
            .map(|project| project.id);
        if let Some(id) = &id {
            self.projects
                .update(cx, |store, cx| store.touch_opened(id, cx));
        }
        id
    }
}

/// A project window on its way.
pub(crate) type WindowTask = Task<
    gpui_kit::Result<(
        AnyWindowHandle,
        gpui_kit::Entity<crate::workspace::Workspace>,
    )>,
>;

/// Opens a window on `project_id` (or the empty project prompt), restoring
/// its saved layout and window bounds when there are some.
pub(crate) fn open_project_window(
    settings: gpui_kit::Entity<SettingsStore>,
    projects: gpui_kit::Entity<ProjectStore>,
    sessions: Database,
    project_id: Option<projects::ProjectId>,
    cx: &mut App,
) -> WindowTask {
    let saved = project_id
        .as_ref()
        .and_then(|id| projects.update(cx, |store, cx| store.load_state(id, cx)));
    // openAE starts where it was closed, whichever project it opens. One more
    // window goes where its project was.
    let last = projects
        .read(cx)
        .last_window()
        .filter(|_| crate::windows::none(cx));
    let place = last
        .or_else(|| saved.as_ref().and_then(|saved| saved.window_bounds))
        .and_then(|bounds| Place::of(bounds, cx));
    let over = place.as_ref().and_then(|place| place.over);
    let options = WindowOptions {
        window_bounds: Some(place.as_ref().map_or_else(
            || WindowBounds::Windowed(Bounds::centered(None, size::app_window(), cx)),
            |place| place.bounds,
        )),
        display_id: place.map(|place| place.display),
        window_min_size: Some(size::app_window_least()),
        window_background: crate::ui::theme::backdrop(),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("openAE");
        if let Some(over) = over {
            window_effects::maximize_over(window, over, cx);
        }
        cx.new(|cx| {
            crate::perf::span(
                || "workspace new".into(),
                || {
                    crate::workspace::Workspace::new_with_sessions(
                        settings, projects, project_id, saved, sessions, window, cx,
                    )
                },
            )
        })
    })
}

/// Where a window opens again.
struct Place {
    bounds: WindowBounds,
    display: DisplayId,
    /// The bounds it goes back to from maximized, where `bounds` can't say.
    over: Option<Bounds<Pixels>>,
}

impl Place {
    /// The place `saved` is, if that is still on a screen (a monitor may have
    /// been unplugged since).
    fn of(saved: WindowBoundsState, cx: &App) -> Option<Self> {
        let rect = Bounds::new(
            point(px(saved.x), px(saved.y)),
            size(px(saved.width), px(saved.height)),
        );
        let title_bar = Bounds::new(rect.origin, size(rect.size.width, size::toolbar()));
        let displays = cx.displays();
        if !displays
            .iter()
            .any(|display| display.bounds().intersects(&title_bar))
        {
            return None;
        }
        let display = displays
            .iter()
            .find(|display| display.bounds().contains(&rect.center()))?;
        let (bounds, over) = if !saved.maximized {
            (WindowBounds::Windowed(rect), None)
        } else if cfg!(target_os = "windows") {
            // GPUI shows a window at the bounds it goes back to first, and
            // maximizes it after that, for all to see. So it opens as large
            // as it will be.
            (WindowBounds::Windowed(display.visible_bounds()), Some(rect))
        } else {
            (WindowBounds::Maximized(rect), None)
        };
        Some(Self {
            bounds,
            display: display.id(),
            over,
        })
    }
}
