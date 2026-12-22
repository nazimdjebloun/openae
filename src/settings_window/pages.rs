//! The About page: what openAE is, its version, and whether the design
//! system shows in the sidebar.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, div, px};
use settings::Settings;

use super::SettingsWindow;
use super::controls::{group, row, row_label};
use crate::ui::{color, size, space, svg_image, text, wordmark};

/// A row of words only. It is a column so that long text wraps inside the
/// card.
fn words(title: &'static str, description: &'static str) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .min_h(size::settings_row())
        .px(space::s4())
        .py(space::s3())
        .justify_center()
        .child(row_label(title, description).flex_none().w_full())
}

impl SettingsWindow {
    pub(super) fn about_page(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.current(cx).show_design_system;
        let identity = h_flex()
            .w_full()
            .min_h(size::settings_row())
            .px(space::s4())
            .py(space::s3())
            .gap(space::s4())
            .items_center()
            .child(svg_image("brands/openae-icon.svg", px(56.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space::s1())
                    .child(wordmark(px(34.)))
                    .child(
                        div()
                            .text_size(text::sm())
                            .text_color(color::text_secondary())
                            .child("Open Agentic Environment"),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
            );
        v_flex()
            .w_full()
            .min_w_0()
            .gap(space::s6())
            .child(group(
                "About",
                vec![
                    identity,
                    words(
                        "Licenses",
                        "openAE is open source under the MIT license. Icons: Lucide (ISC) and \
                         Material Icon Theme (MIT). Fonts: Inter and JetBrains Mono (OFL).",
                    ),
                    words(
                        "Settings are stored locally",
                        "Everything on these pages lives in settings.json in openAE's config \
                         folder, including the themes you create.",
                    ),
                ],
            ))
            .child(group(
                "Developer",
                vec![row(
                    "Design system in the sidebar",
                    "Adds a button to the sidebar rail that opens openAE's components and tokens.",
                    self.with_reset(
                        "reset-design-system",
                        shown,
                        self.switch(
                            "show-design-system",
                            shown,
                            |settings: &mut Settings, on| settings.show_design_system = on,
                            cx,
                        ),
                        |settings: &mut Settings| settings.show_design_system = false,
                        cx,
                    ),
                )],
            ))
    }
}
