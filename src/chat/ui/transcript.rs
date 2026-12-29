//! The conversation's presentation model and the small pieces a transcript
//! is built from.
//!
//! [`build_rows`] turns one [`LiveSession`] into the rows the transcript
//! draws: user messages, markdown replies, compact activity groups, notices
//! and live working states. It does not keep state of its own - the session
//! stays the single source of truth - and it never copies reasoning text into
//! a row. [`TranscriptView`](super::TranscriptView) renders the rows with
//! expandable activity sections and tail-following scrolling.

mod blocks;
mod cards;
mod charts;
mod pinned;
mod rows;
#[cfg(test)]
mod tests;

use std::hash::{Hash as _, Hasher as _};

pub use self::cards::*;
use self::pinned::Pinned;
pub use self::rows::*;

use agent::events::{LimitWarning, NoticeLevel};
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Overflow, Pixels, Rgba, ScrollHandle,
    SharedString, Window, div, px, relative, rems,
};

use crate::chat::store::{HarnessKind, NoticeLine};
use crate::chat::ui::activity::ToolState;
use crate::chat::ui::sent::{ChatChips, sent_files, split_files};
use crate::ui::glyph::{Glyph, glyph, ongoing, resting};
use crate::ui::pictures;
use crate::ui::runtime;
use crate::ui::tokens::{color, radius, size, space, text};
use crate::ui::{CopyButton, copy_button, icon_button};
use crate::when;

/// A stable element id for a message's text.
fn message_id(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The line height of code in a reply.
const CODE_LINE: f32 = 1.7;
/// The line height of drawings, whose lines meet the ones above and below
/// only when nothing is between them.
const DRAWING_LINE: f32 = 1.17;
/// The line height of a table's cells, and the room over and under it.
const CELL_LINE: f32 = 1.65;
const CELL_PADDING: Pixels = px(9.);

fn code_size() -> Pixels {
    px(runtime::with(|runtime| runtime.code_font_size))
}

/// How tall the renderer draws the card of `code`: its lines, never folded,
/// with its padding and border, up to the cap.
fn code_card_height(code: &str, line: f32) -> Pixels {
    let lines = code.lines().count().max(1) as f32;
    ((code_size() * line).round() * lines + px(30.)).min(size::chat_code_height())
}

/// The markdown style shared by every agent response.
fn markdown_style(code_line: f32) -> TextViewStyle {
    let block_surface = color::block_surface();
    let header_surface = color::block_surface_header();
    // Code blocks and tables wear the same rounded frame. Code scrolls
    // both ways: vertically under a height cap (the renderer draws that
    // scrollbar) and horizontally on unwrapped lines instead of folding a
    // long line mid-token. Tables scroll horizontally under their frame.
    let mut code_block = gpui_kit::StyleRefinement::default()
        .bg(block_surface)
        .rounded(radius::LG)
        .border_color(color::border_subtle())
        .whitespace_nowrap()
        .text_size(code_size())
        .line_height(relative(code_line))
        .max_h(size::chat_code_height());
    code_block.overflow.y = Some(Overflow::Scroll);
    code_block.overflow.x = Some(Overflow::Scroll);
    let mut table = gpui_kit::StyleRefinement::default()
        .bg(block_surface)
        .rounded(radius::LG)
        .border_color(color::border_subtle())
        .text_color(color::text());
    table.overflow.x = Some(Overflow::Scroll);
    // Cells never wrap: columns size to their content and the frame
    // scrolls horizontally past the reading width instead of squeezing
    // or clipping wide cell text.
    let table_cell = gpui_kit::StyleRefinement::default()
        .py(CELL_PADDING)
        .whitespace_nowrap()
        .line_height(relative(CELL_LINE))
        .text_color(color::text());
    // Table body frames otherwise fall back to the theme's opaque popover
    // surface; the header row gets its own readable lift on the same
    // translucent glass so it never inherits a mismatched solid fill or ink.
    let table_head = gpui_kit::StyleRefinement::default()
        .bg(header_surface)
        .whitespace_nowrap()
        .line_height(relative(CELL_LINE))
        .text_color(color::text());
    TextViewStyle {
        paragraph_gap: rems(0.85),
        code_block,
        table,
        table_head,
        table_cell,
        ..Default::default()
    }
}

/// The link handler a reply and its table cells share.
pub type Follow = std::sync::Arc<dyn Fn(&str, &mut Window, &mut App) + Send + Sync>;

/// The bare code text inside a code card. The card draws the frame, padding
/// and actions; this only keeps the code's typography and wrapping.
fn code_text_style(wrap: bool) -> TextViewStyle {
    let mut code_block = gpui_kit::StyleRefinement::default()
        .bg(gpui_kit::transparent_black())
        .border_0()
        .p_0()
        .rounded(px(0.))
        .text_size(code_size())
        .line_height(relative(CODE_LINE))
        .text_color(color::text());
    code_block = if wrap {
        code_block.whitespace_normal()
    } else {
        code_block.whitespace_nowrap()
    };
    let mut style = markdown_style(CODE_LINE);
    style.paragraph_gap = rems(0.);
    style.code_block = code_block;
    style
}

/// The table layout for its mode: wrapped cells inside the card width, or a
/// single line per cell with the frame scrolling sideways.
fn table_text_style(wrap: bool) -> TextViewStyle {
    let block_surface = color::block_surface();
    let header_surface = color::block_surface_header();
    let mut table = gpui_kit::StyleRefinement::default()
        .bg(block_surface)
        .rounded(radius::LG)
        .border_color(color::border_subtle())
        .text_color(color::text());
    if !wrap {
        table.overflow.x = Some(Overflow::Scroll);
    }
    let mut table_cell = gpui_kit::StyleRefinement::default()
        .py(CELL_PADDING)
        .line_height(relative(CELL_LINE))
        .text_color(color::text());
    let mut table_head = gpui_kit::StyleRefinement::default()
        .bg(header_surface)
        .line_height(relative(CELL_LINE))
        .text_color(color::text());
    if wrap {
        table_cell = table_cell.whitespace_normal();
        table_head = table_head.whitespace_normal();
    } else {
        table_cell = table_cell.whitespace_nowrap();
        table_head = table_head.whitespace_nowrap();
    }
    let mut style = markdown_style(CODE_LINE);
    style.paragraph_gap = rems(0.);
    style.table = table;
    style.table_head = table_head;
    style.table_cell = table_cell;
    style
}

/// Inline code styling: a quiet raised pill inside prose.
fn inline_code_style() -> gpui_kit::StyleRefinement {
    gpui_kit::StyleRefinement::default()
        .bg(color::raised())
        .rounded(radius::SM)
        .px(px(4.))
        .py(px(1.))
        .text_color(color::text())
}

/// The conversation with nothing in it yet.
pub fn empty_chat() -> AnyElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .justify_center()
        .gap(space::s2())
        .child(
            Icon::new(IconName::MessageSquarePlus)
                .size(size::chat_empty_icon())
                .text_color(color::text_tertiary()),
        )
        .child(
            div()
                .text_size(text::base())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child("What should we work on?"),
        )
        .child(
            div()
                .max_w(px(360.))
                .text_center()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child("Ask the agent to inspect, explain, or change this project."),
        )
        .into_any_element()
}

/// A streaming reply long enough that re-parsing markdown every delta costs
/// more than it is worth: drawn as plain selectable text until complete.
pub fn streaming_plain_text(text: &str) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .text_size(text::base())
        .line_height(relative(1.7))
        .text_color(color::text())
        .child(text.to_owned())
        .into_any_element()
}

/// What the person said: a compact, right-aligned message on a restrained
/// raised surface, under the files sent with it. `on_open` gets the index of
/// a clicked picture among the message's.
pub fn user_message(
    id: impl Into<SharedString>,
    text: &str,
    on_open: impl Fn(usize, &mut Window, &mut App) + 'static,
    chats: &ChatChips,
    link: Option<CopyButton>,
) -> AnyElement {
    let id = id.into();
    let (words, files) = split_files(text);
    let bubble =
        (!words.trim().is_empty() || files.is_empty()).then(|| user_bubble(&id, words, link));
    v_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .when(!files.is_empty(), |message| {
            message.child(sent_files(id, &files, on_open, chats))
        })
        .children(bubble)
        .into_any_element()
}

/// The group a sent message's copy button shows with.
const SENT: &str = "sent";

/// The words can be selected like a reply's, or copied whole with the button
/// that shows beside them.
fn user_bubble(id: &SharedString, text: &str, link: Option<CopyButton>) -> AnyElement {
    let whole = text.to_owned();
    h_flex()
        .group(SENT)
        .w_full()
        .min_w_0()
        .gap(space::s1())
        .items_end()
        .justify_end()
        .child(
            h_flex()
                .flex_shrink_0()
                .pb(space::s2())
                .opacity(0.)
                .group_hover(SENT, |copy| copy.opacity(1.))
                .children(link)
                .child(copy_button(
                    SharedString::from(format!("{id}-copy")),
                    "Copy message",
                    move |_| whole.clone(),
                )),
        )
        .child(
            div()
                .max_w(relative(0.78))
                .min_w_0()
                .bg(color::chat_card())
                // On glass its fill is close to the card's: the line is what
                // sets it off.
                .border_1()
                .border_color(color::border_subtle())
                .rounded(radius::LG)
                .px(space::s3())
                .py(space::s2() + px(2.))
                .text_size(text::base())
                .line_height(relative(1.65))
                .text_color(color::text())
                .child(
                    SelectableText::new(SharedString::from(format!("{id}-words")), text.to_owned())
                        .selection_color(color::selection().into()),
                ),
        )
        .into_any_element()
}

/// What the agent said, as GPUI's markdown view renders it: prose, headings,
/// lists, tables, inline code and fenced code all keep their shape. The
/// response sits directly on the conversation surface, never in a card.
pub fn agent_message(text: &str) -> AnyElement {
    agent_message_with_id(("agent-message", message_id(text)), text)
}

/// The same markdown response under a caller-supplied stable element id, so
/// a streaming response keeps its layout state across deltas.
pub fn agent_message_with_id(id: impl Into<ElementId>, text: &str) -> AnyElement {
    let id = id.into();
    let key = format!("{id:?}");
    message(markdown_view(id, text.to_owned(), CODE_LINE, &key, None))
}

/// The same, with `follow` given the address of a link that is clicked.
pub fn agent_reply(
    id: impl Into<ElementId>,
    text: &str,
    follow: impl Fn(&str, &mut App) + Send + Sync + 'static,
) -> AnyElement {
    let id = id.into();
    let key = format!("{id:?}");
    let follow = std::sync::Arc::new(follow);
    let handler: Follow = std::sync::Arc::new(move |link, _window, cx| follow(link, cx));
    message(markdown_view(
        id,
        text.to_owned(),
        CODE_LINE,
        &key,
        Some(handler),
    ))
}

/// A whole Markdown document in the reply's style, for a file's preview.
pub fn document(view: TextView, key: &str, follow: Option<Follow>) -> TextView {
    let view = charts::drawn(dressed(view, CODE_LINE), key, follow.clone());
    let view = with_follow(view, follow);
    view.text_size(text::base())
        .line_height(relative(1.7))
        .text_color(color::text())
}

fn message(view: TextView) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .text_size(text::base())
        .line_height(relative(1.7))
        .text_color(color::text())
        .child(
            view.text_size(text::base())
                .line_height(relative(1.7))
                .text_color(color::text()),
        )
        .into_any_element()
}

fn with_follow(view: TextView, follow: Option<Follow>) -> TextView {
    match follow {
        Some(follow) => view.on_link_click(move |link, _, window, cx| {
            let link: &str = link.as_ref();
            follow(link, window, cx)
        }),
        None => view,
    }
}

/// Markdown in the reply's style, every fenced block and table switchable
/// between scrolling and wrapping.
fn markdown_view(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    code_line: f32,
    key: &str,
    follow: Option<Follow>,
) -> TextView {
    let view = plain_markdown_view(id, text, code_line);
    let drawn = charts::drawn(view, key, follow.clone());
    with_follow(drawn, follow)
}

/// Markdown in the reply's style without the chat's custom block renderers.
fn plain_markdown_view(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    code_line: f32,
) -> TextView {
    dressed(TextView::markdown(id, text), code_line).image_source(pictures::in_text)
}

fn dressed(view: TextView, code_line: f32) -> TextView {
    view.selectable(true)
        .style(markdown_style(code_line))
        .inline_code_style(inline_code_style())
        .code_block_actions(move |code_block, _, _| {
            let code = code_block.code();
            let height = code_card_height(code.as_ref(), code_line);
            Pinned::in_corner(
                copy_button(
                    ("copy-markdown-code", message_id(code.as_ref())),
                    "Copy code",
                    move |_| code.to_string(),
                ),
                height,
            )
        })
        .table_actions(|table, window, cx| {
            let markdown = table.markdown.to_string();
            let copy = Pinned::over_table(
                copy_button(
                    ("copy-markdown-table", message_id(&markdown)),
                    "Copy table",
                    move |_| markdown.clone(),
                ),
                table_height(table.rows.len()),
            );
            let place = table.span.as_ref().map(|span| span.start);
            div()
                .relative()
                .w_full()
                .h(table_bar_height())
                .child(copy)
                .children(place.map(|place| table_bar(place, window, cx)))
        })
}

/// The room under a table for its scrollbar, which would cover the last row
/// inside the frame. Every table has it: which ones are too wide is only known
/// once they are drawn, and the chat must not jump then.
fn table_bar_height() -> Pixels {
    size::scrollbar_thumb() + size::scrollbar_thumb_inset() * 2.
}

/// The scrollbar of the table that starts at `place` in its message. It shows
/// while the table is wider than the chat. The renderer only scrolls one by
/// swipes and draws no bar, but keeps how far under this key, in the element
/// that is being built here.
fn table_bar(place: usize, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let scroll = window
        .use_keyed_state(("table-scroll", place), cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone();
    div().absolute().inset_0().child(
        Scrollbar::horizontal(&scroll)
            .viewport_from_layout()
            .mode(ScrollbarMode::Always)
            .styles(|styles| styles.track(|track| track.width(table_bar_height()))),
    )
}

/// How tall a table with this many rows under its header is drawn: every row
/// is one line of text in its cell's padding, with a line under all but the
/// last, inside the frame.
fn table_height(rows: usize) -> Pixels {
    // The renderer sets tables a fifteenth smaller than the text around them.
    let row = (text::base() * (14. / 15.) * CELL_LINE).round() + CELL_PADDING * 2.;
    let rows = rows as f32 + 1.;
    row * rows + px(rows - 1.) + px(2.)
}

/// One notice: a quiet line with a severity mark.
pub fn notice_line(notice: &NoticeLine) -> AnyElement {
    let (icon, mark, words) = if notice.level == NoticeLevel::Warning {
        (IconName::TriangleAlert, color::warning(), color::warning())
    } else {
        (
            IconName::Info,
            color::text_tertiary(),
            color::text_secondary(),
        )
    };
    let mark = Icon::new(icon)
        .size(px(13.))
        .flex_shrink_0()
        .text_color(mark);
    marked_line(mark, words, notice.text.clone())
}

/// Where the agent shortened its own session: one line that says so while it
/// does, and what came of it from then on.
pub fn compacted_line(id: &str, state: ToolState, why: &str) -> AnyElement {
    let quiet = color::text_tertiary();
    if state.is_running() {
        let mark = glyph(
            SharedString::from(format!("compacting-{id}")),
            Glyph::Compact,
            14.,
            color::accent(),
        );
        let words = ongoing("Compacting the conversation…", color::text_secondary());
        return marked_line(mark, color::text_secondary(), words);
    }
    let (tint, words) = match state {
        ToolState::Failed if why.is_empty() => (
            color::warning(),
            "The conversation couldn't be compacted".to_owned(),
        ),
        ToolState::Failed => (
            color::warning(),
            format!("The conversation couldn't be compacted: {why}"),
        ),
        ToolState::Stopped => (quiet, "Compacting was stopped".to_owned()),
        ToolState::Done | ToolState::Running => (quiet, "Conversation compacted".to_owned()),
    };
    marked_line(resting(Glyph::Compact, 14., tint), tint, words)
}

/// Says that a long turn has more steps than are loaded.
pub fn earlier_line() -> AnyElement {
    h_flex()
        .w_full()
        .justify_center()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child("Earlier steps load as you scroll up")
        .into_any_element()
}

fn marked_line(mark: impl IntoElement, tint: Rgba, words: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .px(space::s2())
        .gap(space::s2())
        .items_start()
        .py(px(2.))
        // Nudged down half the leading difference so the mark sits on the
        // text's first line instead of above it.
        .child(
            div()
                .w(px(15.))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .pt(px(3.))
                .child(mark),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text::sm())
                .line_height(relative(1.55))
                .text_color(tint)
                .child(words),
        )
        .into_any_element()
}

/// A usage limit that is nearly used up, in the middle of the chat, with a
/// button that takes it away.
pub fn limit_line(
    kind: HarnessKind,
    warning: &LimitWarning,
    on_hide: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let mut words = format!("{} {} limit", kind.label(), warning.limit);
    if let Some(used) = warning.used_percent {
        words.push_str(&format!(" · {used}% used"));
    }
    if let Some(left) = warning.resets_at.map(|at| at - when::unix_now()) {
        words.push_str(&format!(" · resets {}", in_words(left)));
    }
    let id = SharedString::from(format!("hide-limit-{}-{}", kind.id(), warning.limit));
    h_flex()
        .w_full()
        .justify_center()
        .child(
            h_flex()
                .min_w_0()
                .max_w_full()
                .items_center()
                .gap(space::s2())
                .pl(space::s3())
                .pr(space::s1())
                .py(space::s1())
                .rounded_full()
                .border_1()
                .border_color(color::border_subtle())
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(size::icon_sm())
                        .flex_shrink_0()
                        .text_color(color::warning()),
                )
                .child(div().min_w_0().child(words))
                .child(
                    icon_button(id, IconName::X, "Hide until it resets")
                        .compact()
                        .on_click(on_hide),
                ),
        )
        .into_any_element()
}

/// How long a limit still lasts: `in 4d 14h`.
fn in_words(seconds: i64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match seconds {
        ..60 => "soon".to_owned(),
        60..3600 => format!("in {minutes}m"),
        3600..86_400 => format!("in {hours}h {minutes}m"),
        _ => format!("in {days}d {hours}h"),
    }
}
