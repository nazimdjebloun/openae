//! The small window openAE starts with when its chats take a while to open,
//! which only an update of their database makes them do, or when they can't be
//! opened at all. It then offers what helps: another try, the copy made
//! before the last update, or a look at the files. It is also where a second
//! openAE waits for the first one to go (`one_window.rs`).

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, AnyWindowHandle, App, AsyncApp, Bounds, Context, Div, Entity,
    EventEmitter, FontWeight, Render, SharedString, Task, Window, WindowBounds, WindowControlArea,
    WindowOptions, div, relative,
};
use host::log::LogErr as _;
use sessions::{Backup, OpenStep};
use settings::Settings;

use crate::ui::components::{dialog_primary_button, dialog_secondary_button};
use crate::ui::glyph::{short_loop, still};
use crate::ui::tokens::opening as tokens;
use crate::ui::{self, color, motion, size, space, text, wordmark};

/// What the window is about.
#[derive(Clone)]
pub(crate) enum Showing {
    /// The database is being opened. Without a step, nobody knows yet whether
    /// that takes long.
    Working(Option<OpenStep>),
    /// It couldn't be opened.
    Failed(Failure),
    /// Another build is open. Closing it ends what is said here.
    OtherBuild(SharedString),
    /// The other openAE is closing.
    Closing,
    /// The other openAE doesn't answer.
    NotAnswering,
    /// The other openAE is too old to be asked to close.
    OlderOpen,
}

/// Why the database didn't open, and what can be done.
#[derive(Clone)]
pub(crate) struct Failure {
    /// What went wrong, as a sentence.
    pub(crate) problem: SharedString,
    /// The newest copy made before an update.
    pub(crate) backup: Option<Backup>,
    /// Where the files are.
    pub(crate) folder: Option<PathBuf>,
}

/// What was chosen.
#[derive(Clone)]
pub(crate) enum Choice {
    /// After a failure.
    TryAgain,
    /// After a failure.
    Restore(Backup),
    /// Close the other build and go on with this one.
    CloseOther,
    /// Go on with the other build.
    GoToOther,
}

/// The window, for code that waits for what happens in it.
pub(crate) struct SmallWindow {
    window: AnyWindowHandle,
    view: Entity<OpeningWindow>,
    choices: smol::channel::Receiver<Choice>,
}

impl SmallWindow {
    /// Opens it in front of everything. Closing it quits.
    pub(crate) async fn open(
        showing: Showing,
        settings: Settings,
        cx: &mut AsyncApp,
    ) -> Option<Self> {
        let opened = cx.update(|cx| open(showing, settings, cx)).await;
        let (window, view) = opened.log_err("app", "open the first window")?;
        let (choose, choices) = smol::channel::unbounded();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, choice: &Choice, _| {
                let _ = choose.try_send(choice.clone());
            })
            .detach();
            cx.activate(true);
        });
        Some(Self {
            window,
            view,
            choices,
        })
    }

    pub(crate) fn show(&self, showing: Showing, cx: &mut AsyncApp) {
        self.window
            .update(cx, |_, window, cx| {
                self.view
                    .update(cx, |view, cx| view.show(showing, window, cx));
            })
            .log_err("app", "show how openAE's start goes");
    }

    /// The next thing chosen in it. `None` once it is closed.
    pub(crate) async fn choice(&self) -> Option<Choice> {
        self.choices.recv().await.ok()
    }

    pub(crate) fn close(&self, cx: &mut AsyncApp) {
        let _ = self
            .window
            .update(cx, |_, window, _| window.remove_window());
    }
}

pub(crate) struct OpeningWindow {
    showing: Showing,
}

impl EventEmitter<Choice> for OpeningWindow {}

/// Opens the window in the middle of the main screen. Closing it quits.
fn open(
    showing: Showing,
    settings: Settings,
    cx: &mut App,
) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<OpeningWindow>)>> {
    let options = ui::window_identity::identify(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            extent(&showing),
            cx,
        ))),
        is_resizable: false,
        window_background: crate::ui::theme::backdrop(),
        ..ui::window_buttons::in_header()
    });
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("openAE");
        crate::ui::window_effects::keep_glass_active(window);
        crate::ui::theme::apply_live(&settings, window, cx);
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            true
        });
        cx.new(|_| OpeningWindow { showing })
    })
}

fn extent(showing: &Showing) -> gpui_kit::Size<gpui_kit::Pixels> {
    match showing {
        Showing::Working(_) => tokens::WORKING,
        Showing::Failed(_) => tokens::FAILED,
        Showing::OtherBuild(ends) if ends.is_empty() => tokens::QUESTION,
        Showing::OtherBuild(_) => tokens::QUESTION_AND_LOSS,
        Showing::Closing | Showing::NotAnswering | Showing::OlderOpen => tokens::WAITING,
    }
}

impl OpeningWindow {
    pub(crate) fn show(&mut self, showing: Showing, window: &mut Window, cx: &mut Context<Self>) {
        let extent = extent(&showing);
        if window.viewport_size() != extent {
            window.resize(extent);
        }
        self.showing = showing;
        cx.notify();
    }

    fn working(step: Option<OpenStep>) -> Div {
        let (title, doing) = match step {
            None => ("Opening your chats\u{2026}", ""),
            Some(OpenStep::Waiting) => (
                "Updating your chats\u{2026}",
                "Another openAE is at it. This one waits.",
            ),
            Some(OpenStep::BackingUp) => ("Updating your chats\u{2026}", "Backing up"),
            Some(OpenStep::Updating) => ("Updating your chats\u{2026}", "Updating"),
            Some(OpenStep::Checking) => ("Updating your chats\u{2026}", "Checking"),
        };
        waiting(title, doing)
    }

    /// Which of two builds goes on. `ends` is what closing the other costs.
    fn other_build(ends: &SharedString, cx: &mut Context<Self>) -> Div {
        let ends = (!ends.is_empty()).then(|| line(ends.clone()));
        v_flex()
            .flex_1()
            .min_h_0()
            .justify_between()
            .child(
                v_flex()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(space::s2())
                    .child(heading("Another build of openAE is already open"))
                    .child(line("Only one at a time can work with your chats."))
                    .children(ends),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .pt(space::s3())
                    .gap(space::s2())
                    .justify_end()
                    .child(dialog_secondary_button(
                        "opening-go-to-other",
                        "Go to the open one",
                        cx.listener(|_, _, _, cx| cx.emit(Choice::GoToOther)),
                    ))
                    .child(dialog_primary_button(
                        "opening-close-other",
                        "Close it and open this one",
                        cx.listener(|_, _, _, cx| cx.emit(Choice::CloseOther)),
                    )),
            )
    }

    fn failed(failure: &Failure, cx: &mut Context<Self>) -> Div {
        let copy = failure.backup.as_ref().map(|backup| {
            let made = crate::when::ago(crate::when::unix_now() - backup.made_at);
            line(format!(
                "There is a backup from {made}. Restoring it keeps the file that doesn't open, \
                 under another name."
            ))
        });
        let folder = failure.folder.clone().map(|folder| {
            dialog_secondary_button("opening-folder", "Open folder", move |_, _, cx| {
                cx.open_with_system(&folder);
            })
        });
        let restore = failure.backup.clone().map(|backup| {
            dialog_secondary_button(
                "opening-restore",
                "Restore backup",
                cx.listener(move |_, _, _, cx| cx.emit(Choice::Restore(backup.clone()))),
            )
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .justify_between()
            .child(
                v_flex()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(space::s2())
                    .child(heading("Your chats didn't open"))
                    .child(line(failure.problem.clone()))
                    .child(line("Nothing was deleted."))
                    .children(copy),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .pt(space::s3())
                    .gap(space::s2())
                    .justify_end()
                    .children(folder)
                    .children(restore)
                    .child(dialog_primary_button(
                        "opening-again",
                        "Try again",
                        cx.listener(|_, _, _, cx| cx.emit(Choice::TryAgain)),
                    )),
            )
    }
}

/// Something that goes on without the user, and what to know about it.
fn waiting(title: &'static str, words: &'static str) -> Div {
    v_flex()
        .gap(space::s3())
        .child(heading(title))
        .child(moving_bar())
        .child(line(words))
}

/// How the user ends a program that hangs.
const END_IT: &str = if cfg!(target_os = "windows") {
    "Wait for it, or end it in Task Manager. This one opens as soon as the other is gone."
} else if cfg!(target_os = "macos") {
    "Wait for it, or force it to quit. This one opens as soon as the other is gone."
} else {
    "Wait for it, or end it yourself. This one opens as soon as the other is gone."
};

fn heading(words: &'static str) -> Div {
    div()
        .text_size(text::lg())
        .font_weight(FontWeight::MEDIUM)
        .child(words)
}

fn line(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(words.into())
}

/// Says that something is going on, not how much of it is left: SQLite
/// doesn't tell.
fn moving_bar() -> Div {
    let part = div()
        .absolute()
        .h_full()
        .w(relative(tokens::MOVING_PART))
        .rounded_full()
        .bg(color::accent());
    let part: AnyElement = if still() {
        part.w_full().into_any_element()
    } else {
        part.with_animation("opening-bar", short_loop(motion::pulse()), |part, along| {
            part.left(relative(
                along * (1. + tokens::MOVING_PART) - tokens::MOVING_PART,
            ))
        })
        .into_any_element()
    };
    div()
        .relative()
        .w_full()
        .h(size::progress_height())
        .rounded_full()
        .overflow_hidden()
        .bg(color::pressed())
        .child(part)
}

impl Render for OpeningWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.showing {
            Showing::Working(step) => Self::working(*step),
            Showing::Failed(failure) => Self::failed(&failure.clone(), cx),
            Showing::OtherBuild(ends) => Self::other_build(&ends.clone(), cx),
            Showing::Closing => waiting(
                "Closing the other openAE\u{2026}",
                "Its agents stop, and your chats are saved.",
            ),
            Showing::NotAnswering => waiting("The open openAE doesn't answer", END_IT),
            Showing::OlderOpen => waiting(
                "Close the other openAE first",
                "It is an older build, which can't be closed from here. This one opens as \
                 soon as the other is gone.",
            ),
        };
        v_flex()
            .size_full()
            .text_color(color::text())
            .text_size(text::base())
            .bg(color::card())
            .child(
                h_flex()
                    .h(size::settings_header())
                    .flex_shrink_0()
                    .pl(ui::window_buttons::header_start(window))
                    .pr(space::s3())
                    .items_center()
                    .child(
                        h_flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .window_control_area(WindowControlArea::Drag)
                            .child(wordmark(tokens::WORDMARK)),
                    )
                    .when(!ui::window_buttons::BY_SYSTEM, |bar| {
                        bar.child(
                            ui::icon_button("opening-close", IconName::Close, "Quit")
                                .on_click(|_, _, cx| cx.quit()),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px(space::s6())
                    .pb(space::s4())
                    .child(body),
            )
    }
}
