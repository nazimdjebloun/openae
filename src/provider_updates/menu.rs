//! The rail's icon for agent updates, and the list it opens.

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Div, Entity, FontWeight, IntoElement, Pixels, SharedString,
    TestSupportExt as _, Window, div, px,
};
use settings::SidebarSide;

use super::{Note, ProviderUpdates, Step};
use crate::chat::store::HarnessKind;
use crate::chat::ui::brand::Harness;
use crate::ui::tokens;
use crate::ui::tokens::{color, radius, size, space, text};
use crate::ui::{self, Button};

const WIDTH: Pixels = px(320.);
/// How tall the agents' rows grow before they scroll: five and a half, so
/// the cut one shows that there are more.
const ROWS_HEIGHT: Pixels = px(280.);
/// A row, for what appears while the pointer is over it.
const ROW: &str = "agent-update";

/// The icon, with how many agents have an update. Nothing when none has.
pub(crate) fn rail(
    updates: &Entity<ProviderUpdates>,
    tooltip_key: usize,
    cx: &App,
) -> Option<AnyElement> {
    let count = updates.read(cx).on_rail(cx).len();
    if count == 0 {
        return None;
    }
    let on_right = ui::runtime::with(|runtime| runtime.sidebar_side == SidebarSide::Right);
    let updates = updates.clone();
    let list = Popover::new("rail-updates-list")
        .anchor(if on_right {
            Anchor::BottomRight
        } else {
            Anchor::BottomLeft
        })
        .p_0()
        .rounded(radius::LG)
        .trigger(RailIcon {
            count,
            tooltip_key,
            open: false,
        })
        .content(move |_, _, cx| list(&updates, cx));
    Some(list.into_any_element())
}

#[derive(IntoElement)]
struct RailIcon {
    count: usize,
    tooltip_key: usize,
    open: bool,
}

impl Selectable for RailIcon {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for RailIcon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let label = match self.count {
            1 => "1 agent update".to_owned(),
            count => format!("{count} agent updates"),
        };
        ui::rail_slot(
            "rail-updates",
            ui::RailTip::new(label, self.tooltip_key).hidden(self.open),
            if self.open {
                ui::RailState::Open
            } else {
                ui::RailState::Rest
            },
            Icon::empty()
                .path("icons/rail-update.svg")
                .size(size::rail_icon()),
        )
        .child(ui::rail_count(self.count, color::accent()))
        .test_support()
    }
}

/// A title, with "Update all" when there are several, over a row per agent.
fn list(updates: &Entity<ProviderUpdates>, cx: &App) -> Div {
    let store = updates.read(cx);
    let kinds = store.on_rail(cx);
    let offered = kinds
        .iter()
        .filter(|kind| store.program(**kind).step == Step::Idle)
        .count();
    let all = (offered > 1).then(|| {
        let updates = updates.clone();
        Button::new("updates-all")
            .label("Update all")
            .small()
            .ghost()
            .on_click(move |_, _, cx| updates.update(cx, |store, cx| store.update_all(cx)))
    });
    v_flex()
        .w(WIDTH)
        .child(
            h_flex()
                .h(tokens::settings::UPDATE_ROW)
                .pl(space::s4())
                .pr(space::s2())
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(color::separator())
                .child(
                    div()
                        .text_size(text::sm())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child("Updates"),
                )
                .children(all),
        )
        .child(
            v_flex()
                .id("updates-rows")
                .max_h(ROWS_HEIGHT)
                .overflow_y_scroll()
                .py(space::s2())
                .children(kinds.into_iter().map(|kind| row(updates, kind, cx))),
        )
}

fn row(updates: &Entity<ProviderUpdates>, kind: HarnessKind, cx: &App) -> Div {
    let store = updates.read(cx);
    let program = store.program(kind);
    let detail: SharedString = match (program.step, &program.installed, program.newer()) {
        (Step::Waiting, ..) => store.waiting_for().into(),
        (_, Some(installed), Some(newer)) => format!("{} → {newer}", installed.version).into(),
        (_, Some(installed), None) => installed.version.to_string().into(),
        _ => SharedString::default(),
    };
    let skip = (program.step == Step::Idle).then(|| {
        let updates = updates.clone();
        div()
            .opacity(0.)
            .group_hover(ROW, |skip| skip.opacity(1.))
            .child(
                ui::icon_button(
                    SharedString::from(format!("update-skip-{}", kind.id())),
                    IconName::X,
                    "Skip this version",
                )
                .on_click(move |_, _, cx| updates.update(cx, |store, cx| store.skip(kind, cx))),
            )
    });
    v_flex()
        .flex_shrink_0()
        .group(ROW)
        .px(space::s4())
        .py(space::s2())
        .gap(space::s1())
        .child(
            h_flex()
                .gap(space::s3())
                .items_center()
                .child(Harness::from(kind).mark())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(text::sm())
                                .text_color(color::text())
                                .child(kind.label()),
                        )
                        .child(
                            div()
                                .text_size(text::xs())
                                .text_color(color::text_tertiary())
                                .truncate()
                                .child(detail),
                        ),
                )
                .children(skip)
                .children(action(updates, kind, "Update", cx)),
        )
        .children(problem(updates, kind, cx))
}

/// The button an agent's update has now, or what it is doing instead.
/// `update` is what the button says when there is a newer version.
pub(crate) fn action(
    updates: &Entity<ProviderUpdates>,
    kind: HarnessKind,
    update: impl Into<SharedString>,
    cx: &App,
) -> Option<AnyElement> {
    let program = updates.read(cx).program(kind);
    let id = |what: &str| SharedString::from(format!("update-{what}-{}", kind.id()));
    let busy = |label: &'static str| {
        h_flex()
            .h(size::control())
            .gap(space::s2())
            .items_center()
            .text_size(text::sm())
            .text_color(color::text_secondary())
            .child(Spinner::new().xsmall())
            .child(label)
            .into_any_element()
    };
    let store = updates.clone();
    let button = match program.step {
        // The settings page's own button shows this.
        Step::Reading | Step::Checking => return None,
        Step::Updating => return Some(busy("Updating")),
        Step::Restarting => return Some(busy("Restarting")),
        Step::Stopping => return Some(busy("Stopping")),
        Step::Waiting => Button::new(id("cancel"))
            .label("Cancel")
            .ghost()
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.cancel(kind, cx))),
        Step::Idle if program.newer().is_some() => Button::new(id("install"))
            .label(update)
            .primary()
            .when(kind == HarnessKind::OpenCode, |button| {
                button.tooltip("Also restarts OpenCode's background service, if it is idle")
            })
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.update(kind, cx))),
        Step::Idle if program.service_left => Button::new(id("restart"))
            .label("Restart service")
            .primary()
            .tooltip("Moves OpenCode's background service to the new version, if it is idle")
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.restart_service(cx))),
        Step::Idle => return None,
    };
    Some(button.small().into_any_element())
}

/// Why the last check or update of an agent went wrong.
pub(crate) fn problem(
    updates: &Entity<ProviderUpdates>,
    kind: HarnessKind,
    cx: &App,
) -> Option<Div> {
    match &updates.read(cx).program(kind).note {
        Some(Note::Bad(words)) => Some(
            div()
                .text_size(text::xs())
                .text_color(color::danger())
                .child(words.clone()),
        ),
        _ => None,
    }
}
