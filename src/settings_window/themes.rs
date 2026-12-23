//! The themes, each offered as a tile with a scale drawing of the window
//! wearing it.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Pixels, Rgba, Stateful, div, relative};
use settings::ThemePref;

use super::SettingsWindow;
use crate::ui::{color, size, space, text};

fn theme_label(theme: ThemePref) -> &'static str {
    match theme {
        ThemePref::Dark => "Dark",
        ThemePref::Light => "Light",
        ThemePref::System => "Match system",
    }
}

/// The miniature window on a theme tile is drawn to scale: these are its
/// measurements, not the app's.
mod mini {
    use gpui_kit::{Pixels, px};

    pub const PAD: Pixels = px(8.);
    pub const GAP: Pixels = px(5.);
    pub const PILL: Pixels = px(8.);
    pub const LINE: Pixels = px(6.);
    pub const DOT: Pixels = px(4.);
    pub const RADIUS: Pixels = px(5.);
    pub const COMPOSER: Pixels = px(18.);
    pub const SEND: Pixels = px(10.);
    /// The preview's inset inside its tile, and the preview's own corners:
    /// the tile's corners less that inset.
    pub const INSET: Pixels = px(6.);
    pub const CORNER: Pixels = px(8.);
    /// The preview's hairline, and the tile's ring around it.
    pub const BORDER: Pixels = px(1.);
    pub const RING: Pixels = px(2.);
}

/// A tiny openAE window in `[backdrop, fill, hairline, popover]` colors, for a
/// theme tile: a sidebar of rows, a page with a title and lines, a menu
/// floating at the top right and a text box along the bottom.
fn mini_window([backdrop, fill, hairline, popover]: [Rgba; 4], accent: Rgba) -> impl IntoElement {
    let pill = |width: f32, height: Pixels| {
        div()
            .w(relative(width))
            .h(height)
            .flex_shrink_0()
            .rounded_full()
            .bg(fill)
    };
    let sidebar = v_flex()
        .w(relative(0.3))
        .h_full()
        .flex_shrink_0()
        .p(mini::PAD)
        .gap(mini::GAP)
        .border_r_1()
        .border_color(hairline)
        .child(
            div()
                .w_full()
                .h(mini::PILL)
                .rounded_full()
                .border_1()
                .border_color(hairline),
        )
        .child(pill(1., mini::PILL))
        .child(pill(0.8, mini::PILL))
        .child(pill(1., mini::PILL));
    let menu = v_flex()
        .absolute()
        .top(mini::PAD)
        .right(mini::PAD)
        .w(relative(0.24))
        .p(mini::GAP)
        .gap(mini::GAP)
        .rounded(mini::RADIUS)
        .bg(popover)
        .border_1()
        .border_color(hairline)
        .children(color::preview_dots().map(|dot| {
            h_flex()
                .gap(mini::GAP)
                .items_center()
                .child(div().size(mini::DOT).flex_shrink_0().rounded_full().bg(dot))
                .child(div().flex_1().h(mini::DOT).rounded_full().bg(fill))
        }));
    let composer = h_flex()
        .w_full()
        .h(mini::COMPOSER)
        .px(mini::GAP)
        .gap(mini::GAP)
        .items_center()
        .rounded(mini::RADIUS)
        .border_1()
        .border_color(hairline)
        .child(pill(0.4, mini::DOT))
        .child(div().flex_1())
        .child(div().size(mini::SEND).rounded_full().bg(accent));
    let page = v_flex()
        .relative()
        .flex_1()
        .h_full()
        .p(mini::PAD)
        .gap(mini::GAP)
        .child(
            h_flex()
                .w_full()
                .child(div().flex_1())
                .child(pill(0.3, mini::PILL))
                .child(div().w(relative(0.34))),
        )
        .child(pill(0.5, mini::LINE))
        .child(pill(0.36, mini::LINE))
        .child(div().flex_1())
        .child(composer)
        .child(menu);
    // Rounded itself: GPUI clips children to a rectangle, so the preview's
    // rounded border alone would leave this fill's square corners showing.
    h_flex()
        .size_full()
        .rounded(mini::CORNER - mini::BORDER)
        .bg(backdrop)
        .child(sidebar)
        .child(page)
}

impl SettingsWindow {
    /// A theme's choice: a card holding a miniature window and its name,
    /// ringed in the accent while chosen.
    pub(super) fn theme_tile(&self, theme: ThemePref, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.current(cx).theme == theme;
        let accent = self.accent_color(cx);
        let preview = match theme {
            ThemePref::Dark => mini_window(color::preview_dark(), accent).into_any_element(),
            ThemePref::Light => mini_window(color::preview_light(), accent).into_any_element(),
            // Light on the left, dark on the right, split down the middle of
            // one picture.
            ThemePref::System => div()
                .relative()
                .size_full()
                .child(mini_window(color::preview_light(), accent))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(0.5))
                        .right_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(relative(-1.))
                                .w(relative(2.))
                                .child(mini_window(color::preview_dark(), accent)),
                        ),
                )
                .into_any_element(),
        };
        v_flex()
            .id(("theme", theme as usize))
            .role(gpui_kit::Role::Button)
            .aria_label(theme_label(theme))
            .aria_selected(on)
            .tab_index(0)
            .flex_1()
            .min_w_0()
            .p(mini::INSET)
            // Concentric with the preview: its corner plus the inset and ring.
            .rounded(mini::CORNER + mini::INSET + mini::RING)
            .bg(color::group())
            .border_2()
            .border_color(if on { accent } else { color::border_subtle() })
            .cursor_pointer()
            .when(!on, |tile| {
                tile.hover(|tile| tile.border_color(color::border()))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        // A saved theme is one appearance only: picking one
                        // here goes back to the built-in theme, which has both.
                        settings.detach_theme();
                        settings.theme = theme;
                    });
                });
                cx.notify();
            }))
            .child(
                div()
                    .w_full()
                    .h(size::theme_preview())
                    .rounded(mini::CORNER)
                    .overflow_hidden()
                    .border_1()
                    .border_color(color::border_subtle())
                    .child(preview),
            )
            .child(
                div()
                    .pt(space::s2())
                    .pb(space::s1())
                    .text_center()
                    .text_size(text::sm())
                    .font_weight(if on {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if on {
                        color::text()
                    } else {
                        color::text_secondary()
                    })
                    .child(theme_label(theme)),
            )
    }
}
