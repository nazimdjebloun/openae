//! Code blocks and tables in a reply. Each keeps its own wrap choice: wrapped
//! to the card width, or scrolling sideways so no column or line is cut off.

use gpui_kit::base::ScrollableMask;
use gpui_kit::component::h_flex;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, TextView, markdown_ast};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Axis, Empty, Entity, Pixels, ScrollHandle, SharedString, TestSupportExt as _,
    TextRun, Window, div, px, relative,
};

use super::{Follow, code_size, table_bar, table_bar_height};
use crate::ui::runtime;
use crate::ui::tokens::chat::CODE_PADDING;
use crate::ui::tokens::{color, radius, size, space, text, tight};
use crate::ui::{copy_button, fonts, toggle_button};

pub(super) const CODE: &str = "chat-code";
pub(super) const TABLE: &str = "chat-table";

/// The text and language of a fenced code block.
pub(super) struct CodeSource {
    pub(super) code: SharedString,
    pub(super) lang: Option<SharedString>,
}

/// The Markdown source of a table, rendered on its own so its columns can
/// reflow as its wrap button asks.
pub(super) struct TableSource {
    pub(super) markdown: SharedString,
}

/// Reads fenced code blocks and tables that are not charts or drawings.
pub(super) fn read(
    node: &markdown_ast::Node,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    let source = cx.node_source(node)?;
    match node {
        markdown_ast::Node::Code(code) => Some(
            MarkdownNode::new(
                CODE,
                CodeSource {
                    code: code.value.clone().into(),
                    lang: code.lang.clone().map(Into::into),
                },
            )
            .text(code.value.clone())
            .markdown(source.to_owned()),
        ),
        markdown_ast::Node::Table(_) => Some(
            MarkdownNode::new(
                TABLE,
                TableSource {
                    markdown: source.to_owned().into(),
                },
            )
            .text(source.to_owned())
            .markdown(source.to_owned()),
        ),
        _ => None,
    }
}

/// A code block card with its language and actions in a fixed header and the
/// code scrolling below it.
pub(super) fn render_code(
    node: &MarkdownNode,
    key: &str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(source) = node.data::<CodeSource>() else {
        return div().into_any_element();
    };
    let place = node.source_range().map_or(0, |range| range.start);
    let wrapped = wrap_state(window, cx, key, place);
    let is_wrap = wrapped
        .read(cx)
        .unwrap_or_else(|| runtime::with(|runtime| runtime.wrap_code_blocks));
    let prefix = SharedString::from(format!("chat-code-{key}-{place}"));
    let actions = block_actions(
        SharedString::from(format!("{prefix}-actions")),
        "Copy code",
        source.code.to_string(),
        wrapped,
        is_wrap,
    );

    let inner = TextView::markdown(
        SharedString::from(format!("{prefix}-text")),
        node.as_markdown().to_owned(),
    )
    .style(super::code_text_style(is_wrap))
    .selectable(true)
    .code_block_actions(|_, _, _| Empty)
    .image_source(crate::ui::pictures::in_text)
    .text_size(text::base())
    .line_height(relative(super::CODE_LINE))
    .text_color(color::text());

    let content_width = if is_wrap {
        None
    } else {
        Some(widest_line(&source.code, window) + space::s4() * 2. + px(2.))
    };
    let content = div()
        .id(SharedString::from(format!("{prefix}-content")))
        .test_support()
        .relative()
        .when(is_wrap, |content| content.w_full())
        .when_some(content_width, |content, width| {
            content.min_w_full().w(width)
        })
        .px(space::s4())
        .pt(space::s1())
        .pb(CODE_PADDING)
        .child(inner);

    let scroll_id = SharedString::from(format!("{prefix}-scroll"));
    let scroll = window
        .use_keyed_state(scroll_id.clone(), cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone();
    let body_height = size::chat_code_height() - size::control();
    let viewport = div()
        .id(SharedString::from(format!("{prefix}-viewport")))
        .test_support()
        .w_full()
        .min_w_0()
        .max_h(body_height)
        .overflow_x_scroll()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .child(content);

    let mut body = div().relative().w_full().min_w_0().child(viewport).child(
        ScrollableMask::new(Axis::Vertical, &scroll)
            .id(SharedString::from(format!("{prefix}-mask-v"))),
    );
    if !is_wrap {
        body = body
            .child(
                ScrollableMask::new(Axis::Horizontal, &scroll)
                    .id(SharedString::from(format!("{prefix}-mask-h"))),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::horizontal(&scroll)
                        .viewport_from_layout()
                        .mode(ScrollbarMode::Always),
                ),
            );
    }
    let body = body.child(
        div().absolute().inset_0().child(
            Scrollbar::vertical(&scroll)
                .viewport_from_layout()
                .mode(ScrollbarMode::Always),
        ),
    );

    let label = div()
        .flex_1()
        .min_w_0()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .font_family(fonts::ui())
        .children(source.lang.clone().map(|lang| lang.to_string()));
    let header = h_flex()
        .w_full()
        .h(size::control())
        .flex_shrink_0()
        .items_center()
        .gap(space::s2())
        .pl(space::s4())
        .pr(space::s2())
        .child(label)
        .child(actions);

    let frame = div()
        .id(SharedString::from(format!("{prefix}-frame")))
        .test_support()
        .relative()
        .w_full()
        .min_w_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::block_surface())
        .text_size(text::base())
        .line_height(relative(super::CODE_LINE))
        .text_color(color::text())
        .child(header)
        .child(body);

    div().w_full().min_w_0().child(frame).into_any_element()
}

/// A table on its own, with its copy and wrap buttons over its first row and
/// a scrollbar below it while it scrolls sideways.
pub(super) fn render_table(
    node: &MarkdownNode,
    key: &str,
    follow: Option<Follow>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(source) = node.data::<TableSource>() else {
        return div().into_any_element();
    };
    let place = node.source_range().map_or(0, |range| range.start);
    let wrapped = wrap_state(window, cx, key, place);
    let is_wrap = wrapped
        .read(cx)
        .unwrap_or_else(|| runtime::with(|runtime| runtime.wrap_tables));
    let prefix = SharedString::from(format!("chat-table-{key}-{place}"));
    let actions = block_actions(
        SharedString::from(format!("{prefix}-actions")),
        "Copy table",
        source.markdown.to_string(),
        wrapped,
        is_wrap,
    );

    let inner = TextView::markdown(
        SharedString::from(format!("{prefix}-text")),
        source.markdown.clone(),
    )
    .style(super::table_text_style(is_wrap))
    .selectable(true)
    .image_source(crate::ui::pictures::in_text)
    .text_size(text::base())
    .line_height(relative(1.7))
    .text_color(color::text());
    let inner = super::with_follow(inner, follow);
    let inner = if is_wrap {
        inner
    } else {
        inner.table_actions(|table, window, cx| {
            let place = table.span.as_ref().map(|span| span.start);
            div()
                .relative()
                .w_full()
                .h(table_bar_height())
                .children(place.map(|place| table_bar(place, window, cx)))
        })
    };

    let toolbar = h_flex()
        .w_full()
        .h(size::control())
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .pr(space::s2())
        .child(actions);

    div()
        .id(SharedString::from(format!("{prefix}-frame")))
        .test_support()
        .relative()
        .w_full()
        .min_w_0()
        .child(toolbar)
        .child(inner)
        .into_any_element()
}

fn wrap_state(window: &mut Window, cx: &mut App, key: &str, place: usize) -> Entity<Option<bool>> {
    window.use_keyed_state(
        SharedString::from(format!("chat-block-wrap-{key}-{place}")),
        cx,
        |_, _| None,
    )
}

fn block_actions(
    id: SharedString,
    copy_tip: &'static str,
    source: String,
    wrapped: Entity<Option<bool>>,
    wrap: bool,
) -> AnyElement {
    let copy = copy_button(
        SharedString::from(format!("{id}-copy")),
        copy_tip,
        move |_| source.clone(),
    );
    let tip = if wrap {
        "Turn off word wrap"
    } else {
        "Word wrap"
    };
    let next = !wrap;
    let toggle = toggle_button(
        SharedString::from(format!("{id}-wrap")),
        gpui_kit::assets::IconName::TextWrap,
        tip,
        wrap,
    )
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        wrapped.update(cx, |wrapped, cx| {
            *wrapped = Some(next);
            cx.notify();
        });
    });
    h_flex()
        .gap(tight::XXS)
        .items_center()
        .child(copy)
        .child(toggle)
        .into_any_element()
}

/// The width of the widest line of `code` in the code font.
fn widest_line(code: &str, window: &Window) -> Pixels {
    let font = gpui_kit::font(fonts::code());
    let size = code_size();
    let color = color::text().into();
    let text_system = window.text_system();
    let mut widest = px(0.);
    for line in code.lines() {
        if line.is_empty() {
            continue;
        }
        let text: SharedString = line.to_owned().into();
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = text_system.shape_line(text, size, &[run], None);
        widest = widest.max(shaped.width());
    }
    widest
}
