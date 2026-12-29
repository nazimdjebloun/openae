//! The controls: buttons, inputs, tabs, icon buttons and chips.

use forge::CheckState;
use git::git_status::FileStatus;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::{IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Rgba, Window, div, px};

use super::{Gallery, columns, exhibit};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::{
    self, Button, check_state_icon, chip, color, git_color, git_mark, icon_button, icon_tray,
    radius, size, space, status_chip, text, toggle_button,
};

/// A check state and the word a status chip shows for it.
const CHECK_STATES: &[(CheckState, &str)] = &[
    (CheckState::Success, "successful"),
    (CheckState::Pending, "pending"),
    (CheckState::Failure, "failed"),
    (CheckState::None, "none"),
];

/// Every git status, for the mark row.
const FILE_STATUSES: &[FileStatus] = &[
    FileStatus::Modified,
    FileStatus::Added,
    FileStatus::Deleted,
    FileStatus::Renamed,
    FileStatus::Untracked,
    FileStatus::Conflicted,
];

type Tint = fn() -> Rgba;

/// The states a chip with a moving mark shows.
const CHIP_STATES: &[(Glyph, Tint, &str)] = &[
    (Glyph::Spin, color::accent, "Working"),
    (Glyph::Permission, color::permission, "Needs permission"),
    (Glyph::Ask, color::info, "Has a question"),
    (Glyph::Limit(0.35), color::warning, "Limit hit"),
    (Glyph::Error, color::danger, "Failed"),
    (Glyph::Done, color::success, "Done"),
];

impl Gallery {
    /// openAE's action buttons: variants, sizes, and disabled and loading states.
    pub(super) fn buttons(&self) -> Div {
        let row = || h_flex().flex_wrap().gap(space::s3()).items_center();
        v_flex()
            .gap(space::s4())
            .child(exhibit(
                "Variants",
                row()
                    .child(
                        Button::new("gallery-button-primary")
                            .label("Primary")
                            .primary(),
                    )
                    .child(
                        Button::new("gallery-button-secondary")
                            .label("Secondary")
                            .secondary(),
                    )
                    .child(Button::new("gallery-button-ghost").label("Ghost").ghost())
                    .child(
                        Button::new("gallery-button-danger")
                            .label("Danger")
                            .danger(),
                    ),
            ))
            .child(exhibit(
                "Sizes and loading",
                row()
                    .child(
                        Button::new("gallery-button-xsmall")
                            .label("Xsmall")
                            .primary()
                            .xsmall(),
                    )
                    .child(
                        Button::new("gallery-button-small")
                            .label("Small")
                            .secondary()
                            .small(),
                    )
                    .child(
                        Button::new("gallery-button-loading")
                            .label("Loading")
                            .primary()
                            .icon(Lucide::GitMerge)
                            .loading(true),
                    ),
            ))
            .child(exhibit(
                "Disabled",
                row()
                    .child(
                        Button::new("gallery-button-disabled-primary")
                            .label("Primary")
                            .primary()
                            .disabled(true),
                    )
                    .child(
                        Button::new("gallery-button-disabled-secondary")
                            .label("Secondary")
                            .secondary()
                            .disabled(true),
                    )
                    .child(
                        Button::new("gallery-button-disabled-ghost")
                            .label("Ghost")
                            .ghost()
                            .disabled(true),
                    )
                    .child(
                        Button::new("gallery-button-disabled-danger")
                            .label("Delete")
                            .danger()
                            .disabled(true),
                    ),
            ))
    }

    /// A live text input, and the switch, slider and stepper bound to the
    /// demo state.
    pub(super) fn controls(&mut self, cx: &mut Context<Self>) -> Div {
        let weak = cx.entity().downgrade();
        let input = div()
            .w(px(280.))
            .max_w_full()
            .child(ui::field(&self.name_input, cx));
        let switch = h_flex()
            .gap(space::s3())
            .items_center()
            .child(
                ui::switch("gallery-switch", self.on, "Demo switch").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.on = !this.on;
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(if self.on { "On" } else { "Off" }),
            );
        let slider = h_flex()
            .gap(space::s3())
            .items_center()
            .child(
                div()
                    .w(px(240.))
                    .child(Slider::new(&self.slider).bg(color::accent())),
            )
            .child(
                div()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(format!("{:.0}", self.slider_value)),
            );
        // In a row, so the track hugs its buttons at its natural width
        // instead of stretching across the card.
        let stepper = h_flex().child(ui::stepper(
            "gallery-steps",
            self.steps,
            0..=10,
            "",
            move |value, _, cx| {
                weak.update(cx, |this, cx| {
                    this.steps = value;
                    cx.notify();
                })
                .ok();
            },
        ));
        let segmented = h_flex().child(self.segmented(cx));
        v_flex()
            .gap(space::s4())
            .child(columns(vec![
                exhibit("Text input", input),
                exhibit("Switch", switch),
            ]))
            .child(columns(vec![
                exhibit("Slider", slider),
                exhibit("Stepper", stepper),
            ]))
            .child(exhibit("Segmented control", segmented))
    }

    /// The segmented choice from the settings controls, bound to the
    /// gallery's `segment` demo state.
    pub(super) fn segmented(&mut self, cx: &mut Context<Self>) -> ui::SegmentedControl {
        let options = ["One", "Two", "Three"];
        let weak = cx.entity().downgrade();
        ui::segmented_control(
            options
                .iter()
                .enumerate()
                .map(|(ix, label)| ui::SegmentItem::new(("gallery-segment", ix), *label)),
            self.segment,
            false,
            move |ix, _, cx| {
                weak.update(cx, |this, cx| {
                    this.segment = ix;
                    cx.notify();
                })
                .ok();
            },
        )
    }

    /// The editor tab strip, framed at a pane-like width so the tabs sit
    /// together instead of spreading over the section card.
    pub(super) fn tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let faces: [(Lucide, &str); 4] = [
            (Lucide::FileText, "gallery.rs"),
            (Lucide::Bell, "notifications.md"),
            (Lucide::GitBranch, "main"),
            (Lucide::FileText, "a-very-long-file-name-that-truncates.rs"),
        ];
        let tabs: Vec<AnyElement> = faces
            .iter()
            .enumerate()
            .map(|(ix, (icon, label))| {
                let close = icon_button(("gallery-tab-close", ix), IconName::Close, "Close")
                    .no_occlude()
                    .into_any_element();
                // The branch tab stands in for a chat tab: its state sits where
                // the close button comes in.
                let mark =
                    (ix == 2).then(|| glyph("gallery-tab-mark", Glyph::Spin, 14., color::accent()));
                ui::tab(
                    ("gallery-tab", ix),
                    *label,
                    self.tab == ix,
                    crate::tab::tab_icon(*icon),
                    ui::TabEnd {
                        mark,
                        close: Some(close),
                        always: false,
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = ix;
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        exhibit(
            "Tab strip: click a tab to select it",
            div()
                .w(px(560.))
                .max_w_full()
                .rounded(radius::LG)
                .border_1()
                .border_color(color::separator())
                .bg(color::panel())
                .overflow_hidden()
                .child(ui::tab_strip(
                    "gallery-tabs",
                    &self.tab_scroll,
                    tabs,
                    Vec::new(),
                    window,
                    cx,
                )),
        )
    }

    /// Inline icon buttons, a toggle wired to the `on` demo state, and a
    /// tray grouping three of them.
    pub(super) fn icon_buttons(&mut self, cx: &mut Context<Self>) -> Div {
        let buttons = h_flex()
            .flex_wrap()
            .gap(space::s3())
            .items_center()
            .child(icon_button("gallery-icon-copy", IconName::Copy, "Copy"))
            .child(icon_button("gallery-icon-plus", IconName::Plus, "Add"))
            .child(icon_button("gallery-icon-pencil", Lucide::Pencil, "Edit"))
            .child(icon_button("gallery-icon-trash", Lucide::Trash, "Delete"))
            .child(icon_button(
                "gallery-icon-refresh",
                IconName::RotateCw,
                "Refresh",
            ));
        let toggle = h_flex().child(
            toggle_button("gallery-icon-toggle", IconName::Eye, "Demo toggle", self.on).on_click(
                cx.listener(|this, _, _, cx| {
                    this.on = !this.on;
                    cx.notify();
                }),
            ),
        );
        let tray = h_flex().child(icon_tray(
            "gallery-icon-tray",
            vec![
                icon_button("gallery-tray-check", IconName::Check, "Keep").into_any_element(),
                icon_button("gallery-tray-copy", IconName::Copy, "Copy").into_any_element(),
                icon_button("gallery-tray-trash", Lucide::Trash, "Delete").into_any_element(),
            ],
        ));
        v_flex()
            .gap(space::s4())
            .child(exhibit("Buttons", buttons))
            .child(columns(vec![
                exhibit("Toggle", toggle),
                exhibit("Tray", tray),
            ]))
    }

    /// Chips, the check-state pill and icon in every state, and the git
    /// marks for every file status.
    pub(super) fn chips(&self) -> Div {
        let row = || h_flex().flex_wrap().gap(space::s3()).items_center();
        let chips = row()
            .child(chip("Accent", color::accent()))
            .child(chip("Success", color::success()))
            .child(chip("Warning", color::warning()))
            .child(chip("Danger", color::danger()))
            .child(chip("Info", color::info()))
            .child(chip("Muted", color::text_tertiary()));
        let states = row().children(CHIP_STATES.iter().enumerate().map(
            |(ix, (kind, tint, label))| {
                ui::state_chip(("gallery-state", ix), *label, *kind, tint())
            },
        ));
        let checks = row()
            .gap(space::s6())
            .children(CHECK_STATES.iter().map(|(state, label)| {
                h_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(check_state_icon(*state, size::icon()))
                    .child(status_chip(label, *state))
            }));
        let marks = row()
            .gap(space::s6())
            .children(FILE_STATUSES.iter().map(|status| {
                h_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(git_mark(*status, false))
                    .child(git_mark(*status, true))
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(git_color(*status))
                            .child(format!("{:?}", status).to_lowercase()),
                    )
            }));
        v_flex()
            .gap(space::s4())
            .child(exhibit("Chips", chips))
            .child(exhibit("States that change", states))
            .child(exhibit("Check states", checks))
            .child(exhibit("Git marks", marks))
    }
}
