//! Launch: settings, projects and the last project reopened, gpui-kit set up,
//! and one window on the project given on the command line, the last one, or
//! the empty project prompt.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, DisplayId, Pixels, QuitMode, WindowBounds, WindowOptions, point, px, size,
};
use projects::migrate_legacy_state;
use projects::state::{self, WindowBoundsState};
use sessions::{SessionError, SessionStore};
use settings::SETTINGS_FILE;

use crate::chat::Database;
use crate::project_store::ProjectStore;
use crate::settings_store::SettingsStore;
use crate::ui::{size, window_effects};

/// The app's SQLite file for openAE-owned conversations, executions, handoffs
/// and session discovery, beside `state.json`.
pub const SESSIONS_FILE: &str = "sessions.db";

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
    let database_file = state_dir.as_ref().map(|dir| dir.join(SESSIONS_FILE));
    let opening = std::thread::spawn(move || open_database(database_file, first_project));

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

            let Ok(opened) = opening.join() else {
                // Why is in the log.
                return cx.quit();
            };
            let sessions = match opened {
                Ok((sessions, problem)) => {
                    if let Some(problem) = problem {
                        projects.update(cx, |store, cx| store.add_note(&problem, cx));
                    }
                    sessions
                }
                Err(error) => {
                    host::log::error("sessions", format_args!("no database at all: {error}"));
                    return cx.quit();
                }
            };

            let settings_exit = settings.clone();
            let projects_exit = projects.clone();
            let sessions_exit = sessions.clone();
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
                    sessions_exit.finish();
                    settings_exit.update(cx, |store, _| store.flush_blocking());
                    projects_exit.update(cx, |store, _| store.flush_blocking());
                    quit_when_ended(sessions_exit.clone(), cx);
                }
            })
            .detach();

            let launch = Launch {
                settings,
                projects,
                sessions,
                reopen_last: snapshot.reopen_last,
            };
            let project_id = match cli_folder {
                Some(folder) => match launch
                    .projects
                    .update(cx, |store, cx| store.add_path(&folder, cx))
                {
                    Ok(id) => Some(id),
                    Err(err) => {
                        host::log::error(
                            "projects",
                            format_args!("couldn't open {}: {err}", folder.display()),
                        );
                        launch.last_project(cx)
                    }
                },
                None => launch.last_project(cx),
            };
            launch.open(project_id, cx);
            cx.activate(true);
        });
}

/// Opens the session database, and reads the chats of `first_project` ahead.
/// When the file can't be opened the database is only in memory, and comes
/// with what to tell the user.
fn open_database(
    file: Option<PathBuf>,
    first_project: Option<PathBuf>,
) -> Result<(Database, Option<String>), SessionError> {
    crate::perf::span(
        || "load sessions".into(),
        || {
            let opened = match file {
                Some(file) => SessionStore::open(file),
                None => SessionStore::open_in_memory(),
            };
            let (store, problem) = match opened {
                Ok(store) => (store, None),
                Err(error) => {
                    host::log::error(
                        "sessions",
                        format_args!("couldn't open the database: {error}"),
                    );
                    let problem = format!(
                        "openAE couldn't open its session database, so your chats aren't shown and \
                         new ones won't be kept: {error}"
                    );
                    (SessionStore::open_in_memory()?, Some(problem))
                }
            };
            let database = Database::new(store);
            if let Some(root) = first_project {
                let _ = database.read_ahead(&root, Vec::new()).recv_blocking();
            }
            Ok((database, problem))
        },
    )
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

/// What the first window opens with: the shared stores.
struct Launch {
    /// App-wide settings, shared with the settings window.
    settings: gpui_kit::Entity<SettingsStore>,
    /// App-wide projects and their saved layouts.
    projects: gpui_kit::Entity<ProjectStore>,
    /// App-wide conversation session database.
    sessions: Database,
    /// Whether to reopen the last project when no folder is given.
    reopen_last: bool,
}

impl Launch {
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

    /// Opens a window on `project_id` (or the empty project prompt).
    fn open(&self, project_id: Option<projects::ProjectId>, cx: &mut App) {
        open_project_window(
            self.settings.clone(),
            self.projects.clone(),
            self.sessions.clone(),
            project_id,
            cx,
        );
    }
}

/// Opens a window on `project_id` (or the empty project prompt), restoring
/// its saved layout and window bounds when there are some.
pub(crate) fn open_project_window(
    settings: gpui_kit::Entity<SettingsStore>,
    projects: gpui_kit::Entity<ProjectStore>,
    sessions: Database,
    project_id: Option<projects::ProjectId>,
    cx: &mut App,
) {
    let saved = project_id
        .as_ref()
        .and_then(|id| projects.update(cx, |store, cx| store.load_state(id, cx)));
    // openAE starts where it was closed, whichever project it opens. One more
    // window goes where its project was.
    let last = projects
        .read(cx)
        .last_window()
        .filter(|_| cx.windows().is_empty());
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
    .detach_and_log_err(cx);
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
