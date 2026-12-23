//! What Settings pages are built from: titled groups of rows, and the
//! controls in them. The controls themselves are shared `ui` components;
//! these helpers only bind them to the settings store and lay out rows.

use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Rgba, SharedString, Stateful, Window,
    div,
};
use settings::Settings;

use std::cell::RefCell;
use std::sync::LazyLock;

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
/// default, so the row stays clean.
fn row_reset(
    id: impl Into<ElementId>,
    changed: bool,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    changed.then(|| {
        icon_button(id, IconName::RotateCcw, "Reset to default")
            .on_click(on_reset)
            .into_any_element()
    })
}

/// A control and its optional reset button, laid out in one line. The reset
/// sits to the left of the control so a row's control keeps its position
/// when the reset appears or disappears.
fn beside_reset(control: impl IntoElement, reset: Option<AnyElement>) -> Div {
    h_flex()
        .gap(space::s2())
        .items_center()
        .children(reset)
        .child(div().flex_shrink_0().child(control))
}

/// One setting with a value of its own: what its row says, and how the value
/// is read and written. Its default is the one in `Settings::default()`.
pub(super) struct Setting<T: 'static> {
    /// The control's element id. The reset button's is `reset-<id>`.
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    pub(super) about: &'static str,
    pub(super) get: fn(&Settings) -> T,
    pub(super) set: fn(&mut Settings, T),
}

/// The options of a choice, as they are named and what each stands for.
pub(super) type Choices<T> = &'static [(&'static str, T)];

/// The position of `chosen` in `choices`.
pub(super) fn position_of<T: PartialEq>(choices: Choices<T>, chosen: &T) -> usize {
    choices
        .iter()
        .position(|(_, value)| value == chosen)
        .unwrap_or(0)
}

/// What every setting starts as.
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

impl SettingsWindow {
    /// A setting shown by `control`.
    pub(super) fn setting_row<T: PartialEq>(
        &self,
        setting: &Setting<T>,
        control: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let reset = self.reset_setting(setting, cx);
        row(setting.title, setting.about, beside_reset(control, reset))
    }

    /// An on/off setting.
    pub(super) fn switch_row(&self, setting: Setting<bool>, cx: &mut Context<Self>) -> Div {
        let on = (setting.get)(self.settings.read(cx).settings());
        let control = self.switch(setting.id, on, setting.set);
        self.setting_row(&setting, control, cx)
    }

    /// A setting that is one of a few named options, all of them on show.
    pub(super) fn choice_row<T: Copy + PartialEq>(
        &self,
        setting: Setting<T>,
        choices: Choices<T>,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = self.choice(&setting, choices, cx);
        self.setting_row(&setting, control, cx)
    }

    /// A font size, stepped through the ones the store allows.
    pub(super) fn font_size_row(&self, setting: Setting<u8>, cx: &mut Context<Self>) -> Div {
        let size = (setting.get)(self.settings.read(cx).settings());
        let set = setting.set;
        let settings = self.settings.clone();
        let control = ui::stepper(
            setting.id,
            size,
            settings::FONT_SIZE_RANGE,
            " pt",
            move |size, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| set(settings, size));
                });
            },
        );
        self.setting_row(&setting, control, cx)
    }

    /// The button that puts `setting` back to its default, while it is not.
    pub(super) fn reset_setting<T: PartialEq>(
        &self,
        setting: &Setting<T>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Setting { id, get, set, .. } = *setting;
        self.reset_button(
            id,
            get(self.settings.read(cx).settings()) != get(&DEFAULTS),
            move |settings| set(settings, get(&DEFAULTS)),
            cx,
        )
    }

    /// The reset for something in the settings that is more than one value of
    /// its own. `changed` says whether it is not at its default, and `reset`
    /// puts it there.
    pub(super) fn reset_button(
        &self,
        id: &'static str,
        changed: bool,
        reset: impl Fn(&mut Settings) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        row_reset(
            SharedString::from(format!("reset-{id}")),
            changed,
            cx.listener(move |this, _, window, cx| {
                this.settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| reset(settings));
                });
                this.sync_controls(window, cx);
            }),
        )
    }

    /// `control` with [`Self::reset_button`] beside it.
    pub(super) fn with_reset(
        &self,
        id: &'static str,
        changed: bool,
        control: impl IntoElement,
        reset: impl Fn(&mut Settings) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        beside_reset(control, self.reset_button(id, changed, reset, cx))
    }

    /// The options of `setting` side by side; picking one applies it.
    pub(super) fn choice<T: Copy + PartialEq>(
        &self,
        setting: &Setting<T>,
        choices: Choices<T>,
        cx: &App,
    ) -> ui::SegmentedControl {
        let Setting { id, get, set, .. } = *setting;
        let settings = self.settings.clone();
        ui::segmented_control(
            choices
                .iter()
                .enumerate()
                .map(|(ix, (label, _))| ui::SegmentItem::new((id, ix), *label)),
            position_of(choices, &get(self.settings.read(cx).settings())),
            false,
            move |ix, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| set(settings, choices[ix].1));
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
        change: fn(&mut Settings, bool),
    ) -> Stateful<Div> {
        let settings = self.settings.clone();
        ui::switch(id, on, id).on_click(move |_, _, cx| {
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| change(settings, !on));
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
