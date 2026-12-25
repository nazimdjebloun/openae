//! One openAE per data folder. Two would each run agents in the same chats
//! and write over each other's tabs.
//!
//! The same build started again only brings the open one to the front. For
//! another build the user chooses which one goes on. The two talk through
//! [`host::running`].

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui_kit::{App, AsyncApp, Global};
use host::log::LogErr as _;
use host::owner::Claim;
use host::running::{self, Answer, Reply, Seat, Wish};
use notify::{RecursiveMode, Watcher as _};

use crate::opening_window::{Choice, Showing, SmallWindow};
use crate::ui::window_effects;
use crate::windows;

/// How long the open one may take to answer before a window says so.
const UNSEEN_ANSWER: Duration = Duration::from_secs(3);

/// How long it may take once a window is there.
const ANSWER: Duration = Duration::from_secs(5);

/// How long one that is ending may take before a window says so.
const UNSEEN_END: Duration = Duration::from_millis(700);

/// How long one that agreed to end may take. Its agents get five seconds, and
/// what they said last is saved after that.
const END: Duration = Duration::from_secs(20);

/// A process that ends lets go of its files one by one, so the database may
/// still look open for this long after the seat is free.
const LET_GO: Duration = Duration::from_millis(300);

/// How often a window that waits looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(500);

/// How often the question is brought up to date with what the open one does.
const ASK_AGAIN: Duration = Duration::from_secs(1);

/// How this openAE goes on.
pub(crate) enum Start {
    /// As the only one. Without a seat when the folder can't have one.
    Alone(Option<Seat>),
    /// Not at all: the open one came to the front.
    HandedOver,
    /// Only once another one is gone.
    Blocked(Blocked),
}

/// What keeps this openAE from starting.
pub(crate) enum Blocked {
    /// Another build is open. Closing it ends what is said here.
    OtherBuild(String),
    /// The open one is ending.
    Ending,
    /// The open one doesn't answer.
    Silent,
    /// One from before there was only one: it can't be asked anything. The
    /// seat is free, though.
    Older(Seat),
}

/// How far the openAE that runs is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// It has project windows.
    Open,
    /// The last one closed.
    Ending,
}

impl Global for Stage {}

/// What this build is, as it was when it started.
fn build() -> Option<&'static str> {
    static BUILD: OnceLock<Option<String>> = OnceLock::new();
    BUILD
        .get_or_init(|| running::build().log_err("app", "tell which build this is"))
        .as_deref()
}

/// Finds out whether this openAE can start on `data`. `folder` is what it was
/// asked to open.
pub(crate) fn start(data: &Path, folder: Option<&Path>) -> Start {
    // Now, before anybody puts another build in the place of this one.
    build();
    match Seat::take(data) {
        Ok(Some(seat)) => return seated(data, seat),
        Ok(None) => {}
        // Better two of them than none.
        Err(error) => return unknown(&error),
    }
    window_effects::let_others_to_front();
    match running::ask(data, &open(folder), UNSEEN_ANSWER) {
        Ok(Reply::Free(seat)) => seated(data, seat),
        Ok(Reply::Answer(Answer::Shown)) => Start::HandedOver,
        Ok(Reply::Answer(Answer::Ending)) => match running::wait(data, UNSEEN_END) {
            Ok(Some(seat)) => seated(data, seat),
            Ok(None) => Start::Blocked(Blocked::Ending),
            Err(error) => unknown(&error),
        },
        Ok(Reply::Answer(Answer::OtherBuild { ends })) => Start::Blocked(Blocked::OtherBuild(ends)),
        Ok(Reply::Silence) => Start::Blocked(Blocked::Silent),
        Err(error) => unknown(&error),
    }
}

fn unknown(error: &std::io::Error) -> Start {
    host::log::warn(
        "app",
        format_args!("couldn't tell whether another openAE is open: {error}"),
    );
    Start::Alone(None)
}

fn open(folder: Option<&Path>) -> Wish {
    Wish::Open {
        build: build().unwrap_or_default().to_owned(),
        folder: folder.map(Path::to_owned),
    }
}

fn seated(data: &Path, seat: Seat) -> Start {
    let until = Instant::now() + LET_GO;
    while older_runs(data) {
        if Instant::now() >= until {
            return Start::Blocked(Blocked::Older(seat));
        }
        std::thread::sleep(LET_GO / 10);
    }
    Start::Alone(Some(seat))
}

/// Whether an openAE without a seat has the database open.
fn older_runs(data: &Path) -> bool {
    let lock = data.join(crate::app::DATABASE_FILE).with_extension("lock");
    lock.exists() && Claim::take(&lock).is_ok_and(|claim| !claim.is_first())
}

/// Waits behind `small` until this openAE can start, asking the user where
/// they have to choose. From then on it answers others. `None` when the other
/// one goes on instead.
pub(crate) async fn wait_for_turn(
    small: &SmallWindow,
    mut blocked: Blocked,
    data: &Path,
    folder: Option<&Path>,
    cx: &mut AsyncApp,
) -> Option<()> {
    loop {
        let start = match blocked {
            Blocked::Older(seat) => {
                small.show(Showing::OlderOpen, cx);
                cx.update(|cx| listen(seat, cx));
                loop {
                    let data = data.to_owned();
                    if !smol::unblock(move || older_runs(&data)).await {
                        return Some(());
                    }
                    cx.background_executor().timer(LOOK_AGAIN).await;
                }
            }
            Blocked::OtherBuild(ends) => ask_which(small, ends, data, folder, cx).await,
            Blocked::Ending => {
                small.show(Showing::Closing, cx);
                wait_for_end(data).await
            }
            Blocked::Silent => {
                small.show(Showing::NotAnswering, cx);
                ask(data, open(folder)).await
            }
        };
        blocked = match start {
            Start::Alone(seat) => {
                if let Some(seat) = seat {
                    cx.update(|cx| listen(seat, cx));
                }
                return Some(());
            }
            Start::HandedOver => return None,
            Start::Blocked(blocked) => blocked,
        };
    }
}

/// Lets the user choose between the two builds. What closing the open one
/// ends changes while they think.
async fn ask_which(
    small: &SmallWindow,
    mut ends: String,
    data: &Path,
    folder: Option<&Path>,
    cx: &mut AsyncApp,
) -> Start {
    loop {
        small.show(Showing::OtherBuild(ends.clone().into()), cx);
        let look = async {
            cx.background_executor().timer(ASK_AGAIN).await;
            Err(ask(data, open(folder)).await)
        };
        match smol::future::or(async { Ok(small.choice().await) }, look).await {
            Ok(Some(Choice::CloseOther)) => {
                small.show(Showing::Closing, cx);
                return match ask(data, Wish::Close).await {
                    Start::Blocked(Blocked::Ending) => wait_for_end(data).await,
                    start => start,
                };
            }
            Ok(Some(Choice::GoToOther)) => {
                cx.update(|_| window_effects::let_others_to_front());
                let folder = folder.map(Path::to_owned);
                return ask(data, Wish::Show { folder }).await;
            }
            // These belong to a database that didn't open.
            Ok(Some(Choice::TryAgain | Choice::Restore(_))) => {}
            // The window is gone, and openAE with it.
            Ok(None) => return Start::HandedOver,
            Err(Start::Blocked(Blocked::OtherBuild(now))) => ends = now,
            Err(start) => return start,
        }
    }
}

/// Asks the open one, off the main thread.
async fn ask(data: &Path, wish: Wish) -> Start {
    let data = data.to_owned();
    smol::unblock(move || match running::ask(&data, &wish, ANSWER) {
        Ok(Reply::Free(seat)) => seated(&data, seat),
        Ok(Reply::Answer(Answer::Shown)) => Start::HandedOver,
        Ok(Reply::Answer(Answer::Ending)) => Start::Blocked(Blocked::Ending),
        Ok(Reply::Answer(Answer::OtherBuild { ends })) => Start::Blocked(Blocked::OtherBuild(ends)),
        Ok(Reply::Silence) => Start::Blocked(Blocked::Silent),
        Err(error) => unknown(&error),
    })
    .await
}

async fn wait_for_end(data: &Path) -> Start {
    let data = data.to_owned();
    smol::unblock(move || match running::wait(&data, END) {
        Ok(Some(seat)) => seated(&data, seat),
        Ok(None) => Start::Blocked(Blocked::Silent),
        Err(error) => unknown(&error),
    })
    .await
}

/// Answers every openAE that is started from now on, and keeps the seat until
/// this process ends.
pub(crate) fn listen(seat: Seat, cx: &mut App) {
    // Given back by the system, once everything is saved and this is over.
    let seat: &'static Seat = Box::leak(Box::new(seat));
    let (wake, woken) = smol::channel::bounded::<()>(1);
    let watcher = notify::recommended_watcher(move |_| {
        // One that waits already is enough.
        let _ = wake.try_send(());
    })
    .and_then(|mut watcher| {
        watcher.watch(seat.folder(), RecursiveMode::NonRecursive)?;
        Ok(watcher)
    })
    .log_err("app", "watch for another openAE");
    cx.spawn(async move |cx| {
        loop {
            for asked in smol::unblock(|| seat.wishes()).await {
                let answer = cx.update(|cx| answer(&asked.wish, cx));
                smol::unblock({
                    let answer = answer.clone();
                    move || {
                        asked
                            .answer(&answer)
                            .log_err("app", "answer another openAE");
                        asked
                    }
                })
                .await;
                if answer == Answer::Ending {
                    cx.update(close);
                }
            }
            if watcher.is_none() {
                cx.background_executor().timer(LOOK_AGAIN).await;
            } else if woken.recv().await.is_err() {
                return;
            }
        }
    })
    .detach();
}

/// Does what another openAE wants, and says so. Ending waits until it was
/// said.
fn answer(wish: &Wish, cx: &mut App) -> Answer {
    if cx.try_global::<Stage>() == Some(&Stage::Ending) {
        return Answer::Ending;
    }
    match wish {
        Wish::Open {
            build: theirs,
            folder,
        } if build() == Some(theirs) => show(folder.clone(), cx),
        Wish::Open { .. } => Answer::OtherBuild {
            ends: crate::workspace::ends_with_openae(cx),
        },
        Wish::Show { folder } => show(folder.clone(), cx),
        Wish::Close => Answer::Ending,
    }
}

/// Comes to the front, and opens `folder` there.
fn show(folder: Option<PathBuf>, cx: &mut App) -> Answer {
    let front = windows::last(cx).or_else(|| cx.windows().first().copied());
    if let Some(window) = front {
        windows::focus(window, cx);
    }
    cx.activate(true);
    if let Some(folder) = folder {
        cx.spawn(async move |cx| {
            // One that is still starting has no project window yet.
            while !cx.update(|cx| open_in_front(&folder, cx)) {
                cx.background_executor().timer(LOOK_AGAIN).await;
            }
        })
        .detach();
    }
    Answer::Shown
}

/// Opens `folder` in the window the user turned to last. `false` when there
/// is none.
fn open_in_front(folder: &Path, cx: &mut App) -> bool {
    let Some(window) = windows::last(cx) else {
        return false;
    };
    let Some(workspace) = windows::workspace_in(window, cx) else {
        return false;
    };
    window
        .update(cx, |_, window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.open_path(folder.to_owned(), window, cx);
                })
                .log_err("app", "open the folder another openAE was started with");
        })
        .log_err("app", "open the folder another openAE was started with");
    true
}

/// Closes for another build, in whose window the user was asked.
fn close(cx: &mut App) {
    match cx.try_global::<Stage>() {
        Some(Stage::Ending) => return,
        Some(Stage::Open) => {}
        // Nothing is open yet that would end with its window.
        None => return cx.quit(),
    }
    host::log::info("app", "closing for another build of openAE");
    close_all(cx);
}

/// Closes every window without asking, which saves and ends openAE.
pub(crate) fn close_all(cx: &mut App) {
    for window in cx.windows() {
        window
            .update(cx, |_, window, _| window.remove_window())
            .log_err("app", "close a window");
    }
}
