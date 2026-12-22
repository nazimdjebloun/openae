//! What Settings pages are built from: titled groups of rows, and the
//! controls in them. The controls themselves are shared `ui` components;
//! these helpers only bind them to the settings store and lay out rows.

use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Div, FontWeight, Rgba, Stateful, Window, div};
use settings::Settings;

use std::cell::RefCell;

use super::SettingsWindow;

use crate::ui::icon_button;

thread_local! {
    /// Lower-cased "Search settings" query for the page being built.
    static SEARCH_QUERY: RefCell<String> = const { RefCell::new(String::new()) };
    /// Per-row visibility of the group currently being built, in build
    /// order; `row` pushes, `group` drains its own rows.
    static ROW_VISIBLE: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static ANY_VISIBLE: RefCell<bool> = const { RefCell::new(false) };
}

/// Sets the query rows should filter by, and resets the bookkeeping. Called
/// at the top of every page build.
pub(super) fn set_search_query(query: &str) {
    SEARCH_QUERY.with(|current| *current.borrow_mut() = query.to_lowercase());
    ROW_VISIBLE.with(|visible| visible.borrow_mut().clear());
    ANY_VISIBLE.with(|any| *any.borrow_mut() = false);
}

/// Whether any row matched while the current page was being built.
pub(super) fn any_row_visible() -> bool {
    ANY_VISIBLE.with(|any| *any.borrow())
}

/// Whether the page shows only what a search found.
pub(super) fn searching() -> bool {
    SEARCH_QUERY.with(|query| !query.borrow().is_empty())
}

fn row_matches(title: &str, description: &str) -> bool {
    SEARCH_QUERY.with(|query| {
        let query = query.borrow();
        query.is_empty()
            || title.to_lowercase().contains(query.as_str())
            || description.to_lowercase().contains(query.as_str())
    })
}
use crate::ui::tokens::radius;
use crate::ui::{self, color, size, space, text};

/// A titled block of rows, separated by hairlines. Rows the search query
/// filtered out are dropped (with the group, when none survive).
pub(super) fn group(label: &'static str, rows: Vec<Div>) -> Div {
    group_any(
        label,
        rows.into_iter()
            .map(IntoElement::into_any_element)
            .collect(),
    )
}

/// [`group`] for stateful rows (clickable rows carry an element id).
pub(super) fn group_any(label: &'static str, rows: Vec<AnyElement>) -> Div {
    let flags: Vec<bool> = ROW_VISIBLE.with(|visible| {
        let mut flags = visible.borrow_mut();
        let take = rows.len().min(flags.len());
        flags.drain(..take).collect()
    });
    let rows: Vec<AnyElement> = rows
        .into_iter()
        .zip(flags.iter().copied().chain(std::iter::repeat(true)))
        .filter(|(_, visible)| *visible)
        .map(|(row, _)| row)
        .collect();
    if rows.is_empty() {
        return div().hidden();
    }
    v_flex()
        .gap(space::s2())
        .child(
            div()
                .px(space::s1())
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_tertiary())
                .child(label.to_uppercase()),
        )
        .child(
            v_flex()
                .rounded(radius::LG)
                .bg(color::group())
                .border_1()
                .border_color(color::separator())
                .children(rows.into_iter().enumerate().map(|(ix, row)| {
                    // AnyElement rows can't take the hairline themselves;
                    // a plain wrapper carries it instead.
                    div()
                        .when(ix > 0, |row| {
                            row.border_t_1().border_color(color::separator())
                        })
                        .child(row)
                })),
        )
}

pub(super) fn row_label(title: &'static str, description: &'static str) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(size::row_gap())
        .child(
            div()
                .text_size(text::base())
                .text_color(color::text())
                .child(title),
        )
        .when(!description.is_empty(), |label| {
            label.child(
                div()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(description),
            )
        })
}

/// A setting with its control on the right.
pub(super) fn row(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
) -> Div {
    let visible = row_matches(title, description);
    ROW_VISIBLE.with(|flags| flags.borrow_mut().push(visible));
    if visible {
        ANY_VISIBLE.with(|any| *any.borrow_mut() = true);
    } else {
        return div().hidden();
    }
    h_flex()
        .min_h(size::settings_row())
        .px(space::s4())
        .py(space::s3())
        .gap(space::s6())
        .items_center()
        .child(row_label(title, description))
        .child(div().flex_shrink_0().child(control))
}

/// A setting with its control below the label, for wide controls, with an
/// optional reset beside the label.
pub(super) fn stacked_row(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
    reset: Option<AnyElement>,
) -> Div {
    let visible = row_matches(title, description);
    ROW_VISIBLE.with(|flags| flags.borrow_mut().push(visible));
    if !visible {
        return div().hidden();
    }
    ANY_VISIBLE.with(|any| *any.borrow_mut() = true);
    v_flex()
        .px(space::s4())
        .py(space::s4())
        .gap(space::s3())
        .child(
            h_flex()
                .gap(space::s2())
                .items_center()
                .child(row_label(title, description))
                .children(reset),
        )
        .child(control)
}

/// The reset affordance for a row whose value differs from its default: a
/// small RotateCcw icon button. `None` while the value already is the
/// default, so the row stays clean. `on_reset` goes through the same update
/// path the row's control uses.
pub(super) fn row_reset(
    id: &'static str,
    changed: bool,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    if !changed {
        return None;
    }
    Some(
        icon_button(id, IconName::RotateCcw, "Reset to default")
            .on_click(on_reset)
            .into_any_element(),
    )
}

/// Builds the click handler for a store-backed reset: it applies `reset`
/// through the settings store, like the row's own control does.
fn store_reset_listener(
    reset: impl Fn(&mut Settings) + Copy + 'static,
    cx: &mut Context<SettingsWindow>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, _, cx| {
        this.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| reset(settings));
        });
        cx.notify();
    })
}

/// A control and its optional reset button, laid out in one line. The reset
/// sits to the left of the control so a row's control keeps its position
/// when the reset appears or disappears.
fn with_reset_in(control: impl IntoElement, reset: Option<AnyElement>) -> Div {
    h_flex()
        .gap(space::s2())
        .items_center()
        .children(reset)
        .child(div().flex_shrink_0().child(control))
}

impl SettingsWindow {
    /// [`row_reset`] with a store-backed `reset`, for rows laid out other
    /// than by [`Self::with_reset`].
    pub(super) fn store_reset(
        &self,
        id: &'static str,
        changed: bool,
        reset: impl Fn(&mut Settings) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        row_reset(id, changed, store_reset_listener(reset, cx))
    }

    /// A row's control with its reset beside it, shown only while the value
    /// differs from the default. `changed` is true when the value is not its
    /// default. `reset` applies the field's default through the settings
    /// store.
    pub(super) fn with_reset(
        &self,
        id: &'static str,
        changed: bool,
        control: impl IntoElement,
        reset: impl Fn(&mut Settings) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        self.with_reset_listener(id, changed, control, store_reset_listener(reset, cx))
    }

    /// [`Self::with_reset`] for a reset that does more than set one field,
    /// such as one that also syncs this window's own control states.
    pub(super) fn with_reset_listener(
        &self,
        id: &'static str,
        changed: bool,
        control: impl IntoElement,
        on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        with_reset_in(control, row_reset(id, changed, on_reset))
    }

    /// A row of mutually exclusive options; picking one applies `change`.
    pub(super) fn segmented(
        &self,
        id: &'static str,
        options: &'static [&'static str],
        selected: usize,
        change: impl Fn(&mut Settings, usize) + Copy + 'static,
        _cx: &mut Context<Self>,
    ) -> ui::SegmentedControl {
        let settings = self.settings.clone();
        ui::segmented_control(
            options
                .iter()
                .enumerate()
                .map(|(ix, label)| ui::SegmentItem::new((id, ix), *label)),
            selected,
            false,
            move |ix, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| change(settings, ix));
                });
            },
        )
    }

    /// The accent the page's controls wear.
    pub(super) fn accent_color(&self, cx: &App) -> Rgba {
        if self
            .settings
            .read(cx)
            .settings()
            .custom_colors
            .accent
            .is_some()
        {
            return color::accent();
        }
        let accent = usize::from(self.settings.read(cx).settings().accent);
        color::accent_choices()[accent.min(color::accent_choices().len() - 1)]
    }

    /// An on/off switch bound to a setting; `change` applies the new value.
    pub(super) fn switch(
        &self,
        id: &'static str,
        on: bool,
        change: impl Fn(&mut Settings, bool) + Copy + 'static,
        _cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let settings = self.settings.clone();
        ui::switch(id, on, id).on_click(move |_, _, cx| {
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| change(settings, !on));
            });
        })
    }

    /// A number with a button either side to step it through [`FONT_SIZES`].
    pub(super) fn stepper(
        &self,
        id: &'static str,
        value: u8,
        range: std::ops::RangeInclusive<u8>,
        suffix: &'static str,
        change: impl Fn(&mut Settings, u8) + Copy + 'static,
        _cx: &mut Context<Self>,
    ) -> Div {
        let settings = self.settings.clone();
        ui::stepper(id, value, range, suffix, move |next, _, cx| {
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| change(settings, next));
            });
        })
    }

    pub(super) fn swatches(&self, cx: &mut Context<Self>) -> Div {
        let current = self.settings.read(cx).settings().clone();
        let has_custom_accent = current.custom_colors.accent.is_some();
        let selected = usize::from(current.accent);
        let settings = self.settings.clone();
        let colors = color::accent_choices();
        ui::swatches(
            &colors,
            (!has_custom_accent).then_some(selected),
            move |ix, _, cx| {
                let picked = colors[ix];
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.accent = ix as u8;
                        if settings.active_user_theme().is_some() {
                            // The accent belongs to the active theme now:
                            // editing it edits (and saves) that theme.
                            let hex = crate::ui::runtime::format_hex(picked, false);
                            settings.edit_color(settings::ColorRole::Accent, Some(&hex));
                        } else {
                            settings.custom_colors.accent = None;
                        }
                    });
                });
            },
        )
    }
}
