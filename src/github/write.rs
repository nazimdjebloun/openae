//! Writes from GitHub tabs: a comment, a review, a merge, a re-run. One at
//! a time per tab; a strip under the tab's head shows it going, then what
//! came of it, and the repo's lists are read again after it lands.

use std::time::Duration;

use forge::{Forge, ForgeError, RemoteRepo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Entity, Focusable as _, IntoElement, Rgba, SharedString,
    Task, Window, div, relative,
};

use super::forge_store::ForgeStore;
use super::panel::{Need, explain_write};
use super::widgets::{fold, row_button};
use crate::ui::glyph::{Glyph, glyph, on, shimmer, snap, swap};
use crate::ui::runtime::mix;
use crate::ui::{color, radius, space, text, tight};

/// How far a write is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    /// Nothing to say.
    #[default]
    Idle,
    Busy,
    Failed,
    Done,
}

/// A tab's write: going, or how the last one ended.
#[derive(Default)]
pub(crate) struct Writes {
    stage: Stage,
    /// What is said about it. Kept once dismissed, so the strip still has
    /// its words while it folds away.
    words: SharedString,
    /// The stage those words belong to.
    said: Stage,
    /// Counts what was said, so a line is only cleared by its own timer.
    turn: usize,
    /// The turn a timer already runs for.
    timed: usize,
    _task: Option<Task<()>>,
}

/// How long the strip says that something was done.
const DONE_FOR: Duration = Duration::from_secs(6);

impl Writes {
    fn say(&mut self, stage: Stage, words: SharedString) {
        self.stage = stage;
        self.said = stage;
        self.words = words;
        self.turn += 1;
    }

    /// A write is going.
    pub(crate) fn busy(&self) -> bool {
        self.stage == Stage::Busy
    }

    /// The write going is the one that says `busy`.
    pub(crate) fn doing(&self, busy: &str) -> bool {
        self.busy() && self.words == busy
    }

    /// Says how the last write went.
    pub(crate) fn set_done(&mut self, done: impl Into<SharedString>) {
        self.say(Stage::Done, done.into());
    }

    /// Says the last write failed.
    pub(crate) fn set_error(&mut self, error: impl Into<SharedString>) {
        self.say(Stage::Failed, error.into());
    }

    fn tint(&self) -> Rgba {
        match self.said {
            Stage::Failed => color::danger(),
            Stage::Done => color::success(),
            Stage::Busy | Stage::Idle => color::text_tertiary(),
        }
    }

    /// The line saying what is going, what failed, or what was done.
    pub(crate) fn status(&self) -> Option<AnyElement> {
        (self.stage != Stage::Idle).then(|| self.line())
    }

    fn line(&self) -> AnyElement {
        let kind = match self.said {
            Stage::Failed => Glyph::Error,
            Stage::Done => Glyph::Done,
            Stage::Busy | Stage::Idle => Glyph::Spin,
        };
        let words = &self.words;
        let line = if self.said == Stage::Busy {
            shimmer(
                "write-words",
                words.trim_end_matches('…').to_owned(),
                color::text_tertiary(),
                color::text(),
                0.,
            )
        } else {
            swap(
                format!("write-words-{words}"),
                div()
                    .text_color(color::text_secondary())
                    .child(words.clone()),
            )
        };
        h_flex()
            .min_w_0()
            .gap(space::s2())
            .items_start()
            .text_size(text::sm())
            .child(div().flex_shrink_0().pt(tight::XXS).child(glyph(
                ("write-status", kind.key()),
                kind,
                15.,
                self.tint(),
            )))
            .child(div().flex_1().min_w_0().child(line))
            .into_any_element()
    }
}

/// The strip under a tab's head that says how its writes go. It folds in
/// when there is something to say; what was done goes by itself, a failure
/// stays until it is dismissed.
pub(crate) fn strip<V: 'static>(
    this: &mut V,
    writes: fn(&mut V) -> &mut Writes,
    window: &mut Window,
    cx: &mut Context<V>,
) -> AnyElement {
    let state = writes(this);
    let turn = state.turn;
    if state.stage == Stage::Done && state.timed != turn {
        state.timed = turn;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DONE_FOR).await;
            this.update(cx, |this, cx| {
                let state = writes(this);
                if state.turn == turn {
                    state.stage = Stage::Idle;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
    let showing = state.stage != Stage::Idle;
    let content = (state.said != Stage::Idle).then(|| {
        let dismiss = (state.said != Stage::Busy).then(|| {
            row_button("write-dismiss", "Dismiss", Lucide::X).on_click(cx.listener(
                move |this, _, _, cx| {
                    writes(this).stage = Stage::Idle;
                    cx.notify();
                },
            ))
        });
        h_flex()
            .w_full()
            .min_w_0()
            .px(space::s4())
            .py(space::s2())
            .gap(space::s2())
            .items_start()
            .bg(state.tint().opacity(0.08))
            .child(div().flex_1().min_w_0().child(state.line()))
            .children(dismiss)
            .into_any_element()
    });
    fold("write-strip", showing, content, window, cx)
}

/// Starts a write. `writes` finds the tab's [`Writes`]; `write` runs off
/// the UI thread; `after` runs on success, before the store rereads.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start<V: 'static, T: Send + 'static>(
    this: &mut V,
    writes: fn(&mut V) -> &mut Writes,
    store: &Entity<ForgeStore>,
    busy: &'static str,
    need: Need,
    window: &Window,
    cx: &mut Context<V>,
    write: impl FnOnce(&dyn Forge, &RemoteRepo) -> Result<T, ForgeError> + Send + 'static,
    after: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) {
    if writes(this).busy() {
        return;
    }
    let (remote, forge) = {
        let store = store.read(cx);
        (store.remote().cloned(), store.forge(cx))
    };
    let (Some((_, repo)), Some(forge)) = (remote, forge) else {
        writes(this).set_error("Not signed in to GitHub");
        cx.notify();
        return;
    };
    writes(this).say(Stage::Busy, busy.into());
    let store = store.clone();
    let task = cx.spawn_in(window, async move |this, cx| {
        let result = smol::unblock(move || write(&*forge, &repo)).await;
        this.update_in(cx, |this, window, cx| {
            writes(this).stage = Stage::Idle;
            match result {
                Ok(value) => {
                    after(this, value, window, cx);
                    store.update(cx, |store, cx| store.refresh(cx));
                }
                Err(error) => writes(this).set_error(explain_write(&error, need)),
            }
            cx.notify();
        })
        .ok();
    });
    writes(this)._task = Some(task);
    cx.notify();
}

/// A reply box: one card that holds the text and, under it, the buttons.
/// `buttons` come most wanted first and are laid out from the right.
pub(crate) fn composer(reply: &Entity<TextareaState>, buttons: Vec<AnyElement>) -> AnyElement {
    Composer {
        reply: reply.clone(),
        buttons,
    }
    .into_any_element()
}

/// See [`composer`].
#[derive(IntoElement)]
struct Composer {
    reply: Entity<TextareaState>,
    buttons: Vec<AnyElement>,
}

impl RenderOnce for Composer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { reply, buttons } = self;
        let focused = reply.focus_handle(cx).is_focused(window);
        v_flex()
            .w_full()
            .min_w_0()
            .rounded(radius::XL)
            .border_1()
            .bg(color::raised())
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(space::s2())
                    .pt(space::s2())
                    .text_color(color::text())
                    .child(
                        Textarea::new(&reply)
                            .appearance(false)
                            .bordered(false)
                            .small()
                            .text_size(text::base())
                            .line_height(relative(1.5)),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_row_reverse()
                    .flex_wrap()
                    .p(space::s2())
                    .gap(space::s2())
                    .items_center()
                    .children(buttons),
            )
            .with_spring(
                SharedString::from(format!("composer-{}", reply.entity_id())),
                snap(on(focused)),
                |card, v| {
                    card.border_color(mix(
                        color::border_subtle(),
                        color::accent(),
                        0.45 * v.clamp(0., 1.),
                    ))
                },
            )
    }
}

/// A reply box's state: grows from two lines to twelve.
pub(crate) fn reply_state(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<TextareaState> {
    cx.new(|cx| {
        let mut state = TextareaState::new(window, cx).auto_grow(2, 12);
        state.set_placeholder(placeholder, window, cx);
        state
    })
}

/// Whether something is written in a reply box.
pub(crate) fn has_text(reply: &Entity<TextareaState>, cx: &gpui_kit::App) -> bool {
    !reply.read(cx).value().trim().is_empty()
}

/// Reads the tab again a little after a write as well: GitHub can answer
/// the read right after a write with what was there before it.
pub(crate) fn again_soon<V: 'static>(cx: &mut Context<V>, reread: fn(&mut V, &mut Context<V>)) {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        this.update(cx, reread).ok();
    })
    .detach();
}
