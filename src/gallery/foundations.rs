//! What everything is made of: type, colors, spacing and icons.

use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Div, Pixels, Rgba, div, px};

use super::{Gallery, columns, exhibit};
use crate::ui::{color, radius, size, space, text};

/// The icon files the icon grid shows: the rail's set first, then a
/// selection of the ones views reach for most.
const ICONS: &[&str] = &[
    "rail-files",
    "rail-source-control",
    "rail-settings",
    "rail-gallery",
    "rail-sidebar-show",
    "rail-sidebar-hide",
    "github",
    "check",
    "chevron-down",
    "copy",
    "plus",
    "pencil",
    "trash",
    "refresh-cw",
    "git-branch",
    "git-commit-horizontal",
    "git-pull-request",
    "folder-git-2",
    "file-text",
    "bell",
    "inbox",
    "key",
    "lock",
    "info",
    "circle-alert",
    "loader-circle",
    "external-link",
];

/// A color token, read when it is drawn: themes change.
type Token = fn() -> Rgba;

/// The main color tokens, in surface order and then interaction and status.
const SWATCHES: &[(&str, Token)] = &[
    ("sunken", color::sunken),
    ("panel", color::panel),
    ("raised", color::raised),
    ("overlay", color::overlay),
    ("border", color::border),
    ("border_subtle", color::border_subtle),
    ("hover", color::hover),
    ("selected", color::selected),
    ("accent", color::accent),
    ("success", color::success),
    ("warning", color::warning),
    ("danger", color::danger),
    ("info", color::info),
    ("text", color::text),
];

impl Gallery {
    /// The text sizes and the text colors, each labeled with its token.
    pub(super) fn typography(&self) -> Div {
        let words = "The quick brown fox jumps over the lazy dog.";
        let row = |name: &'static str, words: &'static str, size: Pixels, tint: Rgba| {
            h_flex()
                .gap(space::s3())
                .items_baseline()
                .child(
                    // Wide enough for the longest token name on one line:
                    // at `s8` (32 px) "text_secondary" wrapped mid-word.
                    div()
                        .w(px(120.))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(name),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(size)
                        .text_color(tint)
                        .child(words),
                )
        };
        let sizes = v_flex()
            .gap(space::s4())
            .child(row("xs", words, text::xs(), color::text()))
            .child(row("sm", words, text::sm(), color::text()))
            .child(row("base", words, text::base(), color::text()))
            .child(row(
                "lg",
                "Page and dialog titles.",
                text::lg(),
                color::text(),
            ));
        let colors = v_flex()
            .gap(space::s4())
            .child(row("text", "Primary text.", text::base(), color::text()))
            .child(row(
                "text_secondary",
                "Secondary text.",
                text::base(),
                color::text_secondary(),
            ))
            .child(row(
                "text_tertiary",
                "Tertiary text.",
                text::base(),
                color::text_tertiary(),
            ))
            .child(row(
                "text_disabled",
                "Disabled text.",
                text::base(),
                color::text_disabled(),
            ));
        v_flex()
            .gap(space::s4())
            .child(exhibit("Sizes", sizes))
            .child(exhibit("Colors", colors))
    }

    /// A labeled swatch for each main color token, then a proposed palette
    /// shown for comparison only — nothing here changes the live tokens.
    pub(super) fn colors(&self) -> Div {
        // An elegant direction for the dark palette: the same neutral
        // glass identity, cooled a degree (blue-charcoal surfaces), with
        // softer status hues. Displayed, not applied.
        const PROPOSED: &[(&str, u32)] = &[
            ("window", 0x0b0d10),
            ("sunken", 0x0e1013),
            ("panel", 0x15181d),
            ("raised", 0x1e2229),
            ("overlay", 0x23272f),
            ("border", 0x2e3440),
            ("accent", 0xc9ceda),
            ("success", 0x4fb286),
            ("warning", 0xe8b558),
            ("danger", 0xff7070),
            ("info", 0x6db3e8),
            ("text", 0xf2f3f5),
            ("text_secondary", 0xaeb4bf),
            ("text_tertiary", 0x828a99),
        ];
        let rgb = |hex: u32| Rgba {
            r: ((hex >> 16) & 0xff) as f32 / 255.,
            g: ((hex >> 8) & 0xff) as f32 / 255.,
            b: (hex & 0xff) as f32 / 255.,
            a: 1.,
        };
        let proposed = h_flex()
            .flex_wrap()
            .gap(space::s3())
            .children(PROPOSED.iter().map(|(name, hex)| {
                v_flex()
                    .w(px(104.))
                    .gap(space::s1())
                    .items_center()
                    .child(
                        div()
                            .size(size::swatch())
                            .rounded(radius::SM)
                            .bg(rgb(*hex))
                            .border_1()
                            .border_color(color::text_tertiary()),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(*name),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(format!("#{hex:06x}")),
                    )
            }));
        let current = h_flex()
            .flex_wrap()
            .gap(space::s4())
            .children(SWATCHES.iter().map(|(name, fill)| {
                // Fixed cell width, so names don't crowd the swatches into a
                // ragged row.
                v_flex()
                    .w(px(104.))
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .size(size::swatch())
                            .rounded(radius::SM)
                            .bg(fill())
                            .border_1()
                            .border_color(color::text_tertiary()),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(*name),
                    )
            }));
        v_flex()
            .gap(space::s4())
            .child(exhibit("Current (live theme)", current))
            .child(exhibit("Proposed, not applied", proposed))
    }

    /// Bars for the spacing scale and squares for the corner radii.
    pub(super) fn spacing(&self) -> Div {
        let bars: Vec<(&str, Pixels)> = vec![
            ("s1", space::s1()),
            ("s2", space::s2()),
            ("s3", space::s3()),
            ("s4", space::s4()),
            ("s6", space::s6()),
            ("s8", space::s8()),
        ];
        let radii: Vec<(&str, Pixels)> = vec![
            ("SM", radius::SM),
            ("MD", radius::MD),
            ("LG", radius::LG),
            ("XL", radius::XL),
            ("CARD", radius::CARD),
        ];
        let scale = v_flex()
            .gap(space::s3())
            .children(bars.into_iter().map(|(name, width)| {
                h_flex()
                    .gap(space::s3())
                    .items_center()
                    .child(
                        div()
                            .w(space::s6())
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(name),
                    )
                    .child(
                        div()
                            .h(space::s2())
                            .w(width)
                            .rounded_full()
                            .bg(color::accent()),
                    )
            }));
        let corners = h_flex()
            .flex_wrap()
            .gap(space::s4())
            .children(radii.into_iter().map(|(name, corner)| {
                v_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .size(space::s8())
                            .rounded(corner)
                            .bg(color::raised())
                            .border_1()
                            .border_color(color::border()),
                    )
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(name),
                    )
            }));
        columns(vec![exhibit("Space", scale), exhibit("Radius", corners)])
    }

    /// The bundled icons at their file names.
    pub(super) fn icons(&self) -> Div {
        let grid = h_flex()
            .flex_wrap()
            .gap(space::s4())
            .children(ICONS.iter().map(|name| {
                // Fixed cells in a grid: at natural width the long file
                // names shoved the short ones together.
                v_flex()
                    .w(px(136.))
                    .py(space::s2())
                    .gap(space::s2())
                    .items_center()
                    .child(
                        Icon::empty()
                            .path(format!("icons/{name}.svg"))
                            .size(size::icon())
                            .text_color(color::text_secondary()),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(format!("{name}.svg")),
                    )
            }));
        exhibit("Bundled icons", grid)
    }
}
