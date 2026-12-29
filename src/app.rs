//! Launch: settings, projects and the last project reopened, gpui-kit set up,
//! and one window on the project given on the command line, the last one, or
//! the empty project prompt.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::{TitleBar, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, DisplayId, Pixels, QuitMode, Task, WindowBounds, WindowOptions,
    point, px, size,
};
use host::log::LogErr as _;
use projects::state::{Folders, WindowBoundsState};
use sessions::{OpenStep, SavedProjects, SessionError, SessionStore};
use settings::SETTINGS_FILE;

use crate::chat::Database;
use crate::one_window::{self, Blocked, Stage, Start};
use crate::opening_window::{Choice, Failure, Showing, SmallWindow};
use crate::project_store::ProjectStore;
use crate::settings_store::SettingsStore;
use crate::ui::{size, window_effects};

/// The app's SQLite file, in the data folder.
pub const DATABASE_FILE: &str = "openae.db";

/// How long the database may take to be brought up to date before a window
/// says so.
const UNSEEN_UPDATE: Duration = Duration::from_millis(330);

/// How long after the start the database is put in order, when nothing waits
/// for the first chats anymore.
const TIDY_AFTER: Duration = Duration::from_secs(20);

/// The folder of the pictures agents looked at, beside the database.
const PICTURES: &str = "images";

/// The empty folder agents are asked in when no project is meant.
const NO_PROJECT: &str = "no-project";

/// How long agents get to stop before openAE quits anyway.
const LONGEST_END: Duration = Duration::from_secs(5);

/// `openae [folder]`. Without a folder, openAE reopens the last project when
/// "Reopen last project" is on, or shows the project prompt.
pub fn run() {
    // The user's shell was asked for its variables, and started this to say
    // them.
    if host::user_env::said() {
        return;
    }
    crate::perf::launched();
    let folders = Folders::find();
    if let Some(data) = &folders.data {
        host::log::init(data);
        host::pictures::keep_in(data.join(PICTURES));
        host::no_project::keep_in(data.join(NO_PROJECT));
    }
    log_panics();
    host::process::raise_file_limit();
    host::user_env::begin();
    let cli_folder = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .map(|path| std::path::absolute(&path).unwrap_or(path))
        .filter(|path| path.is_dir());

    // Before anything is read or written that another one may be using.
    let start = match &folders.data {
        Some(data) => one_window::start(data, cli_folder.as_deref()),
        None => Start::Alone(None),
    };
    if matches!(start, Start::HandedOver) {
        return;
    }

    folders
        .start_like_release(SETTINGS_FILE)
        .log_err("app", "start with the settings of the installed openAE");
    let settings_file = folders
        .settings
        .as_ref()
        .map(|folder| folder.join(SETTINGS_FILE));
    let beginning = Beginning {
        data: folders.data,
        settings_file,
        cli_folder,
    };
    let settings = beginning.settings();
    // The database is opened once and shared by all windows and project
    // switches. That goes on beside the rest of the launch, with the chats of
    // the project about to open: a long history on a disk that has not read it
    // yet takes longer than everything else together.
    let start = match start {
        Start::Alone(seat) => {
            let opening = beginning.opening(&settings);
            let progress = opening.start();
            Ok((seat, opening, progress))
        }
        Start::HandedOver => return,
        Start::Blocked(blocked) => Err(blocked),
    };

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
            crate::ui::window_identity::install(cx);
            let snapshot = settings.settings().clone();
            crate::ui::runtime::apply(&snapshot, false);
            crate::perf::span(|| "theme".into(), || crate::ui::theme::install(cx));
            crate::editor::highlight::warm_up(cx);
            crate::commands::init(cx);
            crate::menu_bar::install(cx);

            // Quitting on the last window closing is ours to call (below),
            // not GPUI's automatic quit: that one fires on any moment with
            // no window, even one a pending open is about to fill.
            cx.set_quit_mode(QuitMode::Explicit);

            let (seat, opening, progress) = match start {
                Ok(start) => start,
                Err(blocked) => return open_after(blocked, beginning, snapshot, cx),
            };
            if let Some(seat) = seat {
                one_window::listen(seat, cx);
            }
            let launch = Launch::new(settings, beginning.cli_folder, cx);
            match wait_unseen(&progress) {
                Progress::Done(Ok(opened)) => {
                    let window = launch.open(opened, cx);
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
                slow => {
                    let showing = match &slow {
                        Progress::Step(step) => Showing::Working(Some(*step)),
                        Progress::Done(Ok(_)) => Showing::Working(None),
                        Progress::Done(Err(error)) => opening.failure(error),
                    };
                    cx.spawn(async move |cx| {
                        match SmallWindow::open(showing, snapshot, cx).await {
                            Some(small) => {
                                open_in_sight(&small, launch, opening, progress, Some(slow), cx)
                                    .await;
                            }
                            None => cx.update(|cx| cx.quit()),
                        }
                    })
                    .detach();
                }
            }
        });
}

/// Opens openAE once the other one that is open is gone, or quits when the
/// user goes on with that one.
fn open_after(blocked: Blocked, beginning: Beginning, settings: settings::Settings, cx: &mut App) {
    let showing = match &blocked {
        Blocked::OtherBuild(ends) => Showing::OtherBuild(ends.clone().into()),
        Blocked::Ending => Showing::Closing,
        Blocked::Silent => Showing::NotAnswering,
        Blocked::Older(_) => Showing::OlderOpen,
    };
    cx.spawn(async move |cx| {
        let quit = |cx: &mut gpui_kit::AsyncApp| cx.update(|cx| cx.quit());
        let Some(small) = SmallWindow::open(showing, settings, cx).await else {
            return quit(cx);
        };
        // Only a folder to keep things in can be taken.
        let Some(data) = beginning.data.clone() else {
            return quit(cx);
        };
        let folder = beginning.cli_folder.clone();
        let turn = one_window::wait_for_turn(&small, blocked, &data, folder.as_deref(), cx).await;
        if turn.is_none() {
            return quit(cx);
        }
        small.show(Showing::Working(None), cx);
        // The other one may have changed them since.
        let settings = beginning.settings();
        let opening = beginning.opening(&settings);
        let progress = opening.start();
        let launch = cx.update(|cx| {
            crate::ui::runtime::apply(settings.settings(), false);
            crate::ui::theme::install(cx);
            Launch::new(settings, beginning.cli_folder, cx)
        });
        open_in_sight(&small, launch, opening, progress, None, cx).await;
    })
    .detach();
}

/// What openAE starts from.
struct Beginning {
    data: Option<PathBuf>,
    settings_file: Option<PathBuf>,
    /// The folder it was started with.
    cli_folder: Option<PathBuf>,
}

impl Beginning {
    /// Reads the settings. From then on memory holds them, written by their
    /// store.
    fn settings(&self) -> SettingsStore {
        crate::perf::span(
            || "load settings".into(),
            || SettingsStore::load(self.settings_file.clone()),
        )
    }

    /// The database to open, and the project whose chats are read first.
    fn opening(&self, settings: &SettingsStore) -> Opening {
        let first = match &self.cli_folder {
            Some(folder) => FirstProject::At(folder.clone()),
            None if settings.settings().reopen_last => FirstProject::Last,
            None => FirstProject::None,
        };
        Opening::new(self.data.clone(), first)
    }
}

/// The project openAE opens with.
#[derive(Clone)]
enum FirstProject {
    /// The one in this folder.
    At(PathBuf),
    /// The one opened last.
    Last,
    None,
}

/// The database file, and how to open it.
struct Opening {
    /// None when this system has no place for it.
    file: Option<PathBuf>,
    /// The project whose chats are read right away.
    first: FirstProject,
}

/// The open database, and the projects in it.
struct Opened {
    database: Database,
    projects: SavedProjects,
    /// The folders of the repo that the folder openAE was started with is a
    /// worktree of.
    repo: Vec<PathBuf>,
}

/// How opening the database goes.
enum Progress {
    Step(OpenStep),
    Done(Result<Box<Opened>, SessionError>),
}

impl Opening {
    fn new(folder: Option<PathBuf>, first: FirstProject) -> Self {
        Self {
            file: folder.map(|folder| folder.join(DATABASE_FILE)),
            first,
        }
    }

    /// Opens the database on a thread of its own.
    fn start(&self) -> smol::channel::Receiver<Progress> {
        let (tell, progress) = smol::channel::unbounded();
        let (file, first) = (self.file.clone(), self.first.clone());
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
                    let projects = store.projects()?;
                    let database = Database::new(store);
                    // Git is asked here, where no window waits for it.
                    let repo = match &first {
                        FirstProject::At(folder) => git::folders_of_worktree(folder),
                        FirstProject::Last | FirstProject::None => Vec::new(),
                    };
                    let first = match first {
                        FirstProject::At(folder) => projects.registry.find_by_path(&folder),
                        FirstProject::Last => projects.registry.last_opened(),
                        FirstProject::None => None,
                    };
                    if let Some(project) = first {
                        let _ = database
                            .read_ahead(project.id.clone(), Vec::new())
                            .recv_blocking();
                    }
                    Ok(Box::new(Opened {
                        database,
                        projects,
                        repo,
                    }))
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

/// Goes on opening the database behind the small window, up to the first
/// project window. `first` is what is known of it already.
async fn open_in_sight(
    small: &SmallWindow,
    launch: Launch,
    opening: Opening,
    mut progress: smol::channel::Receiver<Progress>,
    first: Option<Progress>,
    cx: &mut gpui_kit::AsyncApp,
) {
    let mut next = first.filter(|first| matches!(first, Progress::Done(_)));
    loop {
        let done = match next.take() {
            Some(done) => done,
            None => progress.recv().await.unwrap_or_else(|_| stopped()),
        };
        let error = match done {
            Progress::Step(step) => {
                small.show(Showing::Working(Some(step)), cx);
                continue;
            }
            Progress::Done(Ok(opened)) => {
                let first = cx.update(|cx| launch.open(opened, cx)).await;
                if first.log_err("app", "open the first window").is_none() {
                    return cx.update(|cx| cx.quit());
                }
                small.close(cx);
                return;
            }
            Progress::Done(Err(error)) => error,
        };
        log_failure(&error);
        small.show(opening.failure(&error), cx);
        // One that fails too is said in its place.
        loop {
            let Some(choice) = small.choice().await else {
                return;
            };
            small.show(Showing::Working(None), cx);
            let (Choice::Restore(backup), Some(file)) = (choice, opening.file.clone()) else {
                break;
            };
            let restored = smol::unblock(move || sessions::restore_backup(&file, &backup)).await;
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
                    small.show(opening.failure(&error), cx);
                }
            }
        }
        progress = opening.start();
    }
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

/// Closes every window and with that openAE. The user is asked first when that
/// loses something.
pub(crate) fn quit(cx: &mut App) {
    match cx.try_global::<Stage>() {
        Some(Stage::Open) => {}
        Some(Stage::Ending) => return,
        // Nothing is open yet that would end.
        None => return cx.quit(),
    }
    let ends = crate::workspace::ends_with_openae(cx);
    let front = crate::windows::last(cx).filter(|_| !ends.is_empty());
    let Some(front) = front else {
        return one_window::close_all(cx);
    };
    front
        .update(cx, |_, window, cx| {
            window.activate_window();
            if window.has_active_dialog(cx) {
                return;
            }
            let title = "Quit openAE?";
            // This window closes too, so not from inside it.
            crate::ui::confirm(window, cx, title, ends, "Quit", true, |_, cx| {
                cx.defer(one_window::close_all);
            });
        })
        .log_err("app", "ask whether openAE quits");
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
    /// The folder openAE was started with.
    cli_folder: Option<PathBuf>,
    /// Whether to reopen the last project when no folder is given.
    reopen_last: bool,
}

impl Launch {
    /// Starts what goes on for as long as openAE runs, whatever it opens.
    fn new(settings: SettingsStore, cli_folder: Option<PathBuf>, cx: &mut App) -> Self {
        let snapshot = settings.settings().clone();
        let settings = cx.new(|_| settings);
        crate::terminals::list::apply(&snapshot, cx);
        crate::browser::list::apply(&snapshot, cx);
        crate::provider_updates::ProviderUpdates::shared(&settings, cx)
            .update(cx, |updates, cx| updates.start(cx));
        Self {
            settings,
            cli_folder,
            reopen_last: snapshot.reopen_last,
        }
    }

    /// Opens the first project window.
    fn open(self, opened: Box<Opened>, cx: &mut App) -> WindowTask {
        let Opened {
            database,
            projects,
            repo,
        } = *opened;
        let projects = cx.new(|_| ProjectStore::new(database.clone(), projects));
        // Folders are looked at and favicons found off the main thread; tiles
        // show initials until they arrive.
        projects.update(cx, |store, cx| store.look_at_folders(cx));
        self.end_with_last_window(&database, &projects, cx);
        cx.set_global(Stage::Open);
        crate::worktrees::removal::finish_when_free(&projects, cx);
        let project_id = projects.update(cx, |store, cx| {
            let added = self.cli_folder.as_ref().and_then(|folder| {
                let checkout = store
                    .open_folder(folder, &repo, cx)
                    .log_err("projects", "open the folder openAE was started with")?;
                store.show_next(&checkout, cx);
                store.touch_opened(&checkout.project, cx);
                Some(checkout.project)
            });
            if added.is_some() || !self.reopen_last {
                return added;
            }
            // A missing folder still counts, so the window can offer to relink
            // or remove it.
            let last = store.last_opened()?.id;
            store.touch_opened(&last, cx);
            Some(last)
        });
        cx.background_spawn({
            let wait = cx.background_executor().timer(TIDY_AFTER);
            async move {
                wait.await;
                database.tidy();
            }
        })
        .detach();
        let window = open_project_window(self.settings, projects, project_id, cx);
        cx.activate(true);
        window
    }

    /// Saves and quits once the last window is closed, or when the system ends
    /// openAE.
    fn end_with_last_window(
        &self,
        sessions: &Database,
        projects: &gpui_kit::Entity<ProjectStore>,
        cx: &mut App,
    ) {
        let settings = self.settings.clone();
        let projects = projects.clone();
        let sessions = sessions.clone();
        let end = {
            let (projects, sessions) = (projects.clone(), sessions.clone());
            Rc::new(move |cx: &mut App| {
                cx.set_global(Stage::Ending);
                projects.update(cx, |store, _| store.stop_setups());
                crate::chat::at_work::end_all(cx);
                crate::chat::pool::clear(cx);
                crate::terminals::list::clear(cx);
                crate::browser::list::clear(cx);
                crate::chat::drafts::save_now(cx);
                sessions.finish();
                settings.update(cx, |store, _| store.flush_blocking());
            })
        };
        // Quit in the Dock, or the user signs out: openAE goes with its
        // windows open, and nobody is asked.
        cx.on_app_quit({
            let (end, sessions) = (end.clone(), sessions.clone());
            move |cx| {
                let open = cx.try_global::<Stage>() == Some(&Stage::Open);
                if open {
                    end(cx);
                }
                let sessions = sessions.clone();
                async move {
                    if open {
                        // The windows have gone and saved by now. This holds
                        // openAE up on purpose: it is gone right after.
                        smol::block_on(smol::future::or(
                            smol::unblock(crate::chat::store::wait_for_ends),
                            async {
                                smol::Timer::after(LONGEST_END).await;
                            },
                        ));
                        sessions.finish();
                    }
                }
            }
        })
        .detach();
        cx.on_window_closed(move |cx, window_id| {
            if let Some((project, root)) = crate::windows::closed(window_id, cx) {
                let folders = project.as_ref().map_or_else(
                    || vec![root.clone()],
                    |project| projects.read(cx).folders_of(project),
                );
                crate::terminals::list::close_of(&folders, cx);
                crate::browser::list::close_of(&folders, cx);
                crate::chat::at_work::end_of(&root, cx);
                if let Some(project) = project {
                    projects.update(cx, |store, cx| store.stop_setups_of(&project, cx));
                }
            }
            if cx.windows().is_empty() {
                end(cx);
                quit_when_ended(sessions.clone(), cx);
            }
        })
        .detach();
    }
}

/// A project window on its way.
pub(crate) type WindowTask = Task<
    gpui_kit::Result<(
        AnyWindowHandle,
        gpui_kit::Entity<crate::workspace::Workspace>,
    )>,
>;

/// Opens a window on the folder `checkout` of a project that may be on show in
/// another one already.
pub(crate) fn open_checkout_window(
    settings: gpui_kit::Entity<SettingsStore>,
    projects: gpui_kit::Entity<ProjectStore>,
    checkout: &crate::project_store::Checkout,
    cx: &mut App,
) -> WindowTask {
    let mut saved = projects.read(cx).load_checkout(checkout);
    let project = Some(checkout.project.clone());
    // Not right over the one the project is in.
    if let Some(bounds) = saved
        .as_mut()
        .and_then(|saved| saved.view.window_bounds.as_mut())
    {
        let step = f32::from(size::window_step());
        bounds.maximized = false;
        bounds.x += step;
        bounds.y += step;
    }
    open_window_on(settings, projects, project, saved, cx)
}

/// Opens a window on `project_id` (or the empty project prompt), restoring
/// its saved layout and window bounds when there are some.
pub(crate) fn open_project_window(
    settings: gpui_kit::Entity<SettingsStore>,
    projects: gpui_kit::Entity<ProjectStore>,
    project_id: Option<projects::ProjectId>,
    cx: &mut App,
) -> WindowTask {
    let saved = project_id
        .as_ref()
        .and_then(|id| projects.read(cx).load_state(id));
    open_window_on(settings, projects, project_id, saved, cx)
}

fn open_window_on(
    settings: gpui_kit::Entity<SettingsStore>,
    projects: gpui_kit::Entity<ProjectStore>,
    project_id: Option<projects::ProjectId>,
    saved: Option<projects::state::WorkspaceState>,
    cx: &mut App,
) -> WindowTask {
    // openAE starts where it was closed, whichever project it opens. One more
    // window goes where its project was.
    let last = projects
        .read(cx)
        .last_window()
        .filter(|_| crate::windows::none(cx));
    let place = last
        .or_else(|| saved.as_ref().and_then(|saved| saved.view.window_bounds))
        .and_then(|bounds| Place::of(bounds, cx));
    let over = place.as_ref().and_then(|place| place.over);
    let options = crate::ui::window_identity::identify(WindowOptions {
        window_bounds: Some(place.as_ref().map_or_else(
            || WindowBounds::Windowed(Bounds::centered(None, size::app_window(), cx)),
            |place| place.bounds,
        )),
        display_id: place.map(|place| place.display),
        window_min_size: Some(size::app_window_least()),
        window_background: crate::ui::theme::backdrop(),
        ..TitleBar::window_options()
    });
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("openAE");
        crate::ui::window_effects::keep_glass_active(window);
        if let Some(over) = over {
            window_effects::maximize_over(window, over, cx);
        }
        cx.new(|cx| {
            crate::perf::span(
                || "workspace new".into(),
                || {
                    crate::workspace::Workspace::new(
                        settings, projects, project_id, saved, window, cx,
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
