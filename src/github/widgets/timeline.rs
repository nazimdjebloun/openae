//! A conversation as a line of events: who or what on the rail at the left,
//! what they said or did beside it.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ElementId, FontWeight, Rgba, SharedString, div, px};

use super::framed;
use crate::github::images::{Images, prepare_markdown};
use crate::ui::glyph::{Glyph, resting};
use crate::ui::runtime::{self, Appearance};
use crate::ui::{color, size, space, text, tight};

/// How wide the rail is: a node, or the avatar in its place.
const RAIL: f32 = 24.;

/// One event. The rail runs on to the next unless it is the `last`.
pub(crate) fn timeline_item(node: AnyElement, content: AnyElement, last: bool) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_stretch()
        .gap(space::s3())
        .child(
            v_flex()
                .w(px(RAIL))
                .flex_shrink_0()
                .items_center()
                .child(node)
                .when(!last, |rail| {
                    rail.child(
                        div()
                            .flex_1()
                            .w(size::hairline())
                            .my(space::s1())
                            .bg(color::border()),
                    )
                }),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .when(!last, |content| content.pb(space::s4()))
                .child(content),
        )
        .into_any_element()
}

fn node(tint: Rgba, mark: impl IntoElement) -> AnyElement {
    div()
        .flex_shrink_0()
        .size(px(RAIL))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tint.opacity(0.14))
        .child(mark)
        .into_any_element()
}

/// A node for something that happened, such as an approval.
pub(crate) fn glyph_node(kind: Glyph, tint: Rgba) -> AnyElement {
    node(tint, resting(kind, 14., tint))
}

/// A node with an icon.
pub(crate) fn icon_node(icon: Lucide, tint: Rgba) -> AnyElement {
    node(tint, Icon::new(icon).size(size::icon_sm()).text_color(tint))
}

/// Something someone said: who and when on the head with its `tools`, the
/// words, then whatever goes under them.
pub(crate) fn comment_card(
    author: &str,
    did: impl Into<SharedString>,
    ago: String,
    tools: Vec<AnyElement>,
    body: AnyElement,
    foot: Option<AnyElement>,
) -> AnyElement {
    framed()
        .child(
            h_flex()
                .h(size::control_lg())
                .pl(space::s3())
                .pr(space::s1())
                .gap(tight::LG)
                .items_center()
                .border_b_1()
                .border_color(color::border_subtle())
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child(author.to_owned()),
                )
                .child(div().min_w_0().truncate().child(did.into()))
                .child(div().flex_shrink_0().child(ago))
                .child(div().flex_1())
                .children(tools),
        )
        .child(div().w_full().min_w_0().p(space::s3()).child(body))
        .children(foot.map(|foot| div().px(space::s3()).pb(space::s3()).child(foot)))
        .into_any_element()
}

/// Markdown someone wrote, as running text.
pub(crate) fn prose(id: impl Into<ElementId>, body: String, images: &Images) -> AnyElement {
    let dark = runtime::palette().appearance == Appearance::Dark;
    let body = prepare_markdown(&body, dark);
    let images = images.clone();
    div()
        .w_full()
        .min_w_0()
        .text_size(text::sm())
        .text_color(color::text())
        .child(TextView::markdown(id, body).image_source(move |address| images.source(address)))
        .into_any_element()
}
