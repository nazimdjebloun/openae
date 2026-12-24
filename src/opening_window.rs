//! The small window openAE starts with when its chats take a while to open,
//! which only an update of their database makes them do, or when they can't be
//! opened at all. It then offers what helps: another try, the copy made
//! before the last update, or a look at the files.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, AnyWindowHandle, App, Bounds, Context, Div, Entity,
    EventEmitter, FontWeight, Render, SharedString, Task, Window, WindowBounds, WindowControlArea,
    WindowOptions, div, relative,
};
use sessions::{Backup, OpenStep};
use settings::Settings;

use crate::ui::components::{dialog_primary_button, dialog_secondary_button};
use crate::ui::glyph::still;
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

/// What was chosen after a failure.
#[derive(Clone)]
pub(crate) enum Choice {
    TryAgain,
    Restore(Backup),
}

pub(crate) struct OpeningWindow {
    showing: Showing,
}

impl EventEmitter<Choice> for OpeningWindow {}

/// Opens the window in the middle of the main screen. Closing it quits.
pub(crate) fn open(
    showing: Showing,
    settings: Settings,
    cx: &mut App,
) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<OpeningWindow>)>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            extent(&showing),
            cx,
        ))),
        is_resizable: false,
        window_background: crate::ui::theme::backdrop(),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("openAE");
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
        v_flex()
            .gap(space::s3())
            .child(heading(title))
            .child(moving_bar())
            .child(line(doing))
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
        part.with_animation(
            "opening-bar",
            Animation::new(motion::pulse()).repeat(),
            |part, along| {
                part.left(relative(
                    along * (1. + tokens::MOVING_PART) - tokens::MOVING_PART,
                ))
            },
        )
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.showing {
            Showing::Working(step) => Self::working(*step),
            Showing::Failed(failure) => Self::failed(&failure.clone(), cx),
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
                    .pl(space::s6())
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
                    .child(
                        ui::icon_button("opening-close", IconName::Close, "Quit")
                            .on_click(|_, _, cx| cx.quit()),
                    ),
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
