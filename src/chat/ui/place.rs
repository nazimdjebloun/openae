//! The folder a chat works in: the pick before its first message, and what
//! the composer's drawer says while a worktree is made or once the folder is
//! gone. They only draw; a click comes back as a [`PlaceAction`].

use std::rc::Rc;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, SharedString, div};

use crate::chat::store::{Making, PlaceChoice};
use crate::ui::glyph::{Glyph, glyph, shimmer};
use crate::ui::{self, Button, SegmentItem, color, space, text, tight};

/// What the user can say about a chat's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAction {
    /// Where it works from its first message on.
    Pick { new_worktree: bool },
    /// Doesn't wait for the project's setup command.
    SkipSetup,
    /// Goes on somewhere else than in the folder that is gone.
    GoOn { new_worktree: bool },
}

/// Where a click goes.
pub type OnPlace = Rc<dyn Fn(PlaceAction, &mut App)>;

/// The pick in the composer's toolbar: the folder there is, or a new one.
pub fn choice(choice: &PlaceChoice, on: &OnPlace) -> AnyElement {
    let on = on.clone();
    div()
        .id("chat-place")
        .flex_shrink_0()
        .tooltip(|window, cx| {
            Tooltip::new(
                "A new worktree is a separate copy of the project on a branch of its own. It \
                 starts from the last commit, without your uncommitted changes.",
            )
            .build(window, cx)
        })
        .child(ui::segmented_control(
            [
                SegmentItem::new("chat-place-here", choice.here.clone()).compact(),
                SegmentItem::new("chat-place-new", "New worktree").compact(),
            ],
            usize::from(choice.new_worktree),
            false,
            move |ix, _, cx| {
                let new_worktree = ix == 1;
                on(PlaceAction::Pick { new_worktree }, cx);
            },
        ))
        .into_any_element()
}

/// What the first message waits for.
pub fn making(making: &Making, on: &OnPlace) -> AnyElement {
    let (words, about) = match making {
        Making::Worktree => (
            SharedString::from("Making a worktree"),
            "Your message goes out once it's ready.",
        ),
        Making::Setup { command, .. } => (
            format!("Running {command}").into(),
            "Your message goes out once it's done. Skip to stop it and start right away.",
        ),
    };
    let skip = matches!(making, Making::Setup { .. }).then(|| {
        let on = on.clone();
        Button::new("place-skip")
            .label("Skip")
            .secondary()
            .small()
            .on_click(move |_, _, cx| on(PlaceAction::SkipSetup, cx))
    });
    h_flex()
        .w_full()
        .gap(space::s2())
        .items_center()
        .child(glyph("place-making", Glyph::Compact, 18., color::accent()))
        .child(two_lines(
            div().child(shimmer(
                "place-words",
                words,
                color::text_secondary(),
                color::text(),
                0.,
            )),
            about,
        ))
        .children(skip)
        .into_any_element()
}

/// The chat's folder is gone. It can still be read, and go on somewhere else.
pub fn lost(name: &str, can_have_worktrees: bool, on: &OnPlace) -> AnyElement {
    let button = |id: &'static str, label: &'static str, new_worktree: bool| {
        let on = on.clone();
        Button::new(id)
            .label(label)
            .secondary()
            .small()
            .on_click(move |_, _, cx| on(PlaceAction::GoOn { new_worktree }, cx))
    };
    h_flex()
        .w_full()
        .gap(space::s2())
        .items_center()
        .child(glyph("place-lost", Glyph::Paused, 16., color::warning()))
        .child(two_lines(
            div()
                .text_color(color::text())
                .child(format!("{name} is gone")),
            "This chat worked there. Pick where it goes on.",
        ))
        .child(button("place-main", "Project folder", false))
        .children(can_have_worktrees.then(|| button("place-worktree", "New worktree", true)))
        .into_any_element()
}

/// A headline and the quiet line under it.
fn two_lines(headline: Div, about: &'static str) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(tight::HAIR)
        .child(
            headline
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            div()
                .text_size(text::xs())
                .text_color(color::text_secondary())
                .child(about),
        )
}
