//! What stands in for a read that is still out, in the shape of what will
//! land, so nothing moves when it does.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Pixels, div, px, relative};

use super::framed;
use crate::github::tools;
use crate::ui::tokens;
use crate::ui::{color, radius, size, skeleton, space, text, tight};

/// One line of text to come, `share` of the width there is.
pub(crate) fn bar(share: f32, height: Pixels) -> Div {
    div()
        .h(height)
        .w(relative(share))
        .rounded_full()
        .bg(color::pressed())
}

fn round(size: f32) -> Div {
    div()
        .flex_shrink_0()
        .size(px(size))
        .rounded_full()
        .bg(color::pressed())
}

/// How wide the lines of neighbouring rows are, so they don't line up.
const WIDTHS: [f32; 6] = [0.72, 0.54, 0.83, 0.61, 0.76, 0.48];

fn width(ix: usize) -> f32 {
    WIDTHS[ix % WIDTHS.len()]
}

/// Rows of a sidebar list to come.
pub(crate) fn skeleton_list(rows: usize) -> AnyElement {
    v_flex()
        .w_full()
        .gap(space::s1())
        .children((0..rows).map(|ix| {
            let line = |share: f32, thick: f32, height: Pixels| {
                h_flex()
                    .h(height)
                    .items_center()
                    .child(bar(share, px(thick)))
            };
            let row = h_flex()
                .w_full()
                .items_start()
                .px(space::s2() + space::s1())
                .py(space::s1() * 1.5)
                .gap(space::s2())
                .child(round(15.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(line(width(ix), 9., text::sm() * 1.45))
                        .child(line(width(ix) * 0.6, 7., text::xs() * 1.5)),
                );
            skeleton(("skeleton-list", ix), ix, row)
        }))
        .into_any_element()
}

/// Folded cards to come: files, jobs, checks.
pub(crate) fn skeleton_cards(cards: usize) -> AnyElement {
    v_flex()
        .w_full()
        .gap(space::s2())
        .children((0..cards).map(|ix| {
            let head = h_flex()
                .h(tokens::github::JOB_HEAD)
                .px(space::s3())
                .gap(space::s3())
                .items_center()
                .child(round(14.))
                .child(div().flex_1().child(bar(width(ix) * 0.5, skeleton::TITLE)))
                .child(
                    div()
                        .w(tokens::github::JOB_TIME)
                        .child(bar(1., skeleton::META)),
                );
            skeleton(("skeleton-card", ix), ix, framed().child(head))
        }))
        .into_any_element()
}

/// Comments to come.
pub(crate) fn skeleton_comments(comments: usize) -> AnyElement {
    v_flex()
        .w_full()
        .gap(space::s4())
        .children((0..comments).map(|ix| {
            let comment = h_flex()
                .w_full()
                .items_start()
                .gap(space::s3())
                .child(round(24.))
                .child(
                    framed()
                        .flex_1()
                        .p(space::s3())
                        .gap(space::s3())
                        .child(bar(0.28, skeleton::LINE))
                        .child(bar(width(ix), skeleton::LINE))
                        .child(bar(width(ix + 1), skeleton::LINE)),
                );
            skeleton(("skeleton-comment", ix), ix * 2, comment)
        }))
        .into_any_element()
}

/// A commit's detail to come: its title and facts, then its files.
pub(crate) fn skeleton_detail() -> AnyElement {
    let title = v_flex()
        .w_full()
        .gap(space::s3())
        .child(bar(0.46, skeleton::HEADING))
        .child(bar(0.3, skeleton::LINE));
    v_flex()
        .w_full()
        .p(space::s4())
        .gap(space::s6())
        .child(skeleton("skeleton-title", 0, title))
        .child(skeleton_cards(5))
        .into_any_element()
}

/// The details card beside, or over, a conversation to come.
pub(crate) fn skeleton_details(wide: bool) -> AnyElement {
    let part = |ix: usize| {
        v_flex()
            .p(space::s3())
            .gap(space::s3())
            .when(!wide, |part| part.flex_1())
            .child(bar(0.4, skeleton::META))
            .child(bar(width(ix) * 0.8, skeleton::TITLE))
    };
    let parts = (0..3).map(part);
    let card = framed().child(if wide {
        v_flex().w_full().children(parts)
    } else {
        h_flex().w_full().children(parts)
    });
    let card = if wide {
        card.w(px(tools::DETAILS_WIDTH))
    } else {
        card.w_full()
    };
    div()
        .flex_shrink_0()
        .child(skeleton("skeleton-details", 1, card))
        .into_any_element()
}

/// A whole tab to come: the header, `tabs` under it if it has any, then
/// `body` in the column its content will take, `width` at most.
pub(crate) fn skeleton_page(tabs: usize, width: f32, body: AnyElement) -> AnyElement {
    let line = |height: Pixels, content: Div| h_flex().w_full().h(height).child(content);
    let header = v_flex()
        .w_full()
        .px(space::s4())
        .py(space::s3())
        .gap(space::s2())
        .child(line(
            text::lg() * 1.5,
            h_flex()
                .w_full()
                .gap(space::s3())
                .child(
                    bar(1., size::control_xs())
                        .w(tokens::github::STATE_PILL)
                        .flex_shrink_0()
                        .rounded(radius::MD),
                )
                .child(div().flex_1().child(bar(0.44, skeleton::PAGE_TITLE))),
        ))
        .child(line(
            tokens::github::FACTS_LINE,
            h_flex().w_full().child(bar(0.3, skeleton::LINE)),
        ));
    let tabs = (tabs > 0).then(|| {
        h_flex()
            .w_full()
            .h(size::toolbar() + tight::SM)
            .px(space::s4())
            .gap(space::s4())
            .children((0..tabs).map(|_| {
                bar(1., skeleton::TITLE)
                    .w(tokens::github::TAB)
                    .flex_shrink_1()
            }))
    });
    v_flex()
        .size_full()
        .min_w_0()
        .child(skeleton(
            "skeleton-header",
            0,
            v_flex()
                .w_full()
                .flex_shrink_0()
                .border_b_1()
                .border_color(color::border_subtle())
                .child(header)
                .children(tabs),
        ))
        .child(
            v_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .items_center()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .max_w(px(width))
                        // The same room as a page's own column.
                        .pl(space::s4())
                        .pr(space::s4().max(size::scrollbar_lane()))
                        .py(space::s4())
                        .child(body),
                ),
        )
        .into_any_element()
}
