//! The head of a pull request's, an issue's or a run's tab: how it stands,
//! its title and tools, then its facts with what can be done about it. It
//! stays put while the body under it scrolls.

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, HighlightStyle, SharedString, StyledText, div};

use crate::ui::glyph::{Glyph, glyph};
use crate::ui::tokens;
use crate::ui::{color, size, space, text};

/// What a [`tab_header`] shows.
pub(crate) struct Head {
    pub(crate) id: &'static str,
    /// How the thing stands.
    pub(crate) state: AnyElement,
    pub(crate) title: SharedString,
    /// Its number, after the title.
    pub(crate) number: String,
    /// A read is out.
    pub(crate) updating: bool,
    /// Icon buttons after the title.
    pub(crate) tools: Vec<AnyElement>,
    /// Who, from where, since when.
    pub(crate) facts: Vec<AnyElement>,
    /// What can be done about it.
    pub(crate) actions: Vec<AnyElement>,
}

pub(crate) fn tab_header(head: Head) -> AnyElement {
    let Head {
        id,
        state,
        title,
        number,
        updating,
        tools,
        facts,
        actions,
    } = head;
    // The number runs on after the title, onto a second line if it must.
    let after = title.len()..title.len() + 1 + number.len();
    let full: SharedString = format!("{title} {number}").into();
    let words = StyledText::new(full.clone()).with_highlights([(
        after,
        HighlightStyle {
            color: Some(color::text_tertiary().into()),
            font_weight: Some(FontWeight::NORMAL),
            ..HighlightStyle::default()
        },
    )]);
    let line = text::lg() * 1.5;
    let on_first_line = || h_flex().flex_shrink_0().h(line).items_center();
    let title = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap_x(space::s3())
        .items_start()
        .child(on_first_line().child(state))
        .child(
            div()
                .id(SharedString::from(format!("{id}-title")))
                .flex_1()
                // In a narrow pane the buttons go under the title rather
                // than squeeze it to a word a line.
                .min_w(tokens::github::TAB_TITLE)
                .line_clamp(3)
                .text_size(text::lg())
                .line_height(line)
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(words)
                .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx)),
        )
        .child(
            on_first_line()
                .ml_auto()
                .gap(space::s1())
                // A slot that keeps its width, so nothing beside it moves
                // as reads come and go.
                .child(
                    div()
                        .size(size::icon_md())
                        .flex_shrink_0()
                        .children(updating.then(|| {
                            glyph(
                                SharedString::from(format!("{id}-updating")),
                                Glyph::Spin,
                                14.,
                                color::text_tertiary(),
                            )
                        })),
                )
                .children(tools),
        );
    let facts = h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s4())
        .items_center()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap_x(space::s3())
                .gap_y(space::s1())
                .items_center()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .children(facts),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(space::s1())
                .items_center()
                .children(actions),
        );
    v_flex()
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .px(space::s4())
        .py(space::s3())
        .gap(space::s2())
        .child(title)
        .child(facts)
        .into_any_element()
}
