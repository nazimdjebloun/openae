//! The folder a chat works in: the pick before its first message, and what
//! the composer's drawer says while a worktree is made or once the folder is
//! gone. They only draw; a click comes back as a [`PlaceAction`].

use std::rc::Rc;

use git::BranchLeft;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, SharedString, Window, div};

use crate::chat::store::{GoOn, Lost, Making, PlaceChoice};
use crate::ui::glyph::{Glyph, glyph, shimmer};
use crate::ui::{self, Button, SegmentItem, color, space, text, tight};

/// What the user can say about a chat's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAction {
    /// Where it works from its first message on.
    Pick { new_worktree: bool },
    /// Another folder of the project, by its checkout.
    Folder(i64),
    /// Doesn't wait for the project's setup command.
    SkipSetup,
    /// Goes on, now that its folder is gone.
    GoOn(GoOn),
}

/// Where a click goes.
pub type OnPlace = Rc<dyn Fn(PlaceAction, &mut Window, &mut App)>;

/// The pick in the composer's toolbar: the folder there is, or a new one, and
/// a list of the project's other folders if it has any.
pub fn choice(choice: &PlaceChoice, on: &OnPlace) -> AnyElement {
    let (on, on_other) = (on.clone(), on.clone());
    let others = choice.others.clone();
    let list = (!others.is_empty()).then(|| {
        Button::new("chat-place-others")
            .icon(IconName::ChevronDown)
            .ghost()
            .xsmall()
            .tooltip("Another folder of the project")
            .dropdown_menu(move |menu, _, _| {
                others.iter().fold(menu, |menu, (checkout, name)| {
                    let (on, checkout) = (on_other.clone(), *checkout);
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .icon(IconName::FolderGit2)
                            .on_click(move |_, window, cx| {
                                on(PlaceAction::Folder(checkout), window, cx);
                            }),
                    )
                })
            })
    });
    let pick = div()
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
            move |ix, window, cx| {
                let new_worktree = ix == 1;
                on(PlaceAction::Pick { new_worktree }, window, cx);
            },
        ));
    h_flex()
        .flex_shrink_0()
        .items_center()
        .child(pick)
        .children(list)
        .into_any_element()
}

/// What the first message waits for.
pub fn making(making: &Making, on: &OnPlace) -> AnyElement {
    let (words, about) = match making {
        Making::Worktree { .. } => (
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
            .on_click(move |_, window, cx| on(PlaceAction::SkipSetup, window, cx))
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

/// The chat's folder is gone. Says what became of its work and where the next
/// message goes; the buttons go there without one, or somewhere else.
pub fn lost(lost: &Lost, on: &OnPlace) -> AnyElement {
    let branch = &lost.branch;
    let button = |ix: usize, way: GoOn| {
        let on = on.clone();
        let (id, label) = match way {
            GoOn::Back if lost.again => ("place-back", format!("Continue in {branch}")),
            GoOn::Back => ("place-back", format!("Bring back {branch}")),
            GoOn::Main if ix == 0 => ("place-main", "Continue in project folder".to_owned()),
            GoOn::Main => ("place-main", "Project folder".to_owned()),
            GoOn::New => ("place-worktree", "New worktree".to_owned()),
        };
        let button = Button::new(id).label(label).small();
        let button = if ix == 0 {
            button.secondary()
        } else {
            button.ghost()
        };
        button.on_click(move |_, window, cx| on(PlaceAction::GoOn(way), window, cx))
    };
    h_flex()
        .w_full()
        .gap(space::s2())
        .items_center()
        .child(glyph("place-lost", Glyph::Paused, 16., color::warning()))
        .child(two_lines(
            div()
                .truncate()
                .text_color(color::text())
                .child(format!("{} was removed", lost.name)),
            what_became_of(lost),
        ))
        .child(
            h_flex().flex_shrink_0().gap(space::s1()).children(
                lost.ways
                    .iter()
                    .enumerate()
                    .map(|(ix, way)| button(ix, *way)),
            ),
        )
        .into_any_element()
}

fn what_became_of(lost: &Lost) -> String {
    let base = lost.base.as_deref().unwrap_or("the project's branch");
    let next = match lost.ways.first() {
        Some(GoOn::Back) if lost.again => "Your next message goes on there.",
        Some(GoOn::Back) => "Your next message brings it back.",
        _ => "Your next message goes on in the project folder.",
    };
    let work = match lost.left {
        _ if lost.again => format!("{} is open again in another folder.", lost.branch),
        Some(BranchLeft::Ahead(1)) => format!("Its branch has 1 commit that isn't in {base}."),
        Some(BranchLeft::Ahead(many)) => {
            format!("Its branch has {many} commits that aren't in {base}.")
        }
        Some(BranchLeft::Merged) => format!("All of its commits are in {base}."),
        Some(BranchLeft::Gone) => "Its branch was deleted too.".to_owned(),
        None => return next.to_owned(),
    };
    format!("{work} {next}")
}

/// A headline and the quiet line under it.
fn two_lines(headline: Div, about: impl Into<SharedString>) -> Div {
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
                .child(about.into()),
        )
}
