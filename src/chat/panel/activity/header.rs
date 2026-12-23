//! The bar across the panel, and the button in the chat's header that opens
//! and closes it.

use agent::activity::{ActivityInfo, ActivityKind};
use gpui_kit::{ClickEvent, Role};

use super::super::*;
use crate::chat::ui::activity_monitor::{kind_name, summarize};
use crate::ui::glyph::swap;
use crate::ui::tight;
use crate::ui::tokens;

/// Activities in the order the overview lists them: by kind while they run,
/// then what is over.
pub(super) fn in_order(activities: &[ActivityInfo]) -> Vec<&ActivityInfo> {
    let running = ActivityKind::ALL.into_iter().flat_map(|kind| {
        activities
            .iter()
            .filter(move |activity| activity.kind == kind && activity.status.is_active())
    });
    let over = activities
        .iter()
        .filter(|activity| activity.status.is_terminal());
    running.chain(over).collect()
}

impl ChatPanel {
    /// The chat header's button for the panel, with how many activities run.
    pub(in crate::chat::panel) fn activity_button(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.activity.side.open;
        if snapshot.activities.is_empty() && !open {
            return None;
        }
        let working = summarize(&snapshot.activities).active_total();
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_activity_panel(cx));
        let tip = if open {
            "Close activity"
        } else {
            "Agents, tasks and servers"
        };
        if working == 0 {
            return Some(
                ui::toggle_button("chat-activity", Lucide::PanelRight, tip, open)
                    .on_click(toggle)
                    .into_any_element(),
            );
        }
        let (ink, fill) = if open {
            (color::accent(), color::accent().opacity(0.16))
        } else {
            (color::text_secondary(), color::hover())
        };
        Some(
            h_flex()
                .id("chat-activity")
                .test_support()
                .role(Role::Button)
                .aria_label(tip)
                .tab_index(0)
                .flex_shrink_0()
                .h(size::icon_button())
                .px(tokens::chat::ACTIVITY_BUTTON_SIDES)
                .gap(tight::MD)
                .items_center()
                .rounded(radius::MD)
                .bg(fill)
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .cursor_pointer()
                .hover(|button| button.bg(color::pressed()))
                .active(|button| button.bg(color::selected()))
                .focus_visible(|button| button.bg(color::selected()))
                .on_click(toggle)
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .child(glyph(
                    "chat-activity-mark",
                    Glyph::Agents(working.min(6) as u8),
                    14.,
                    ink,
                ))
                .child(ui::rolling("chat-activity-count", working))
                .into_any_element(),
        )
    }

    /// The panel's bar: what it shows, the way back and on, and the way out.
    pub(super) fn activity_header(
        &self,
        in_detail: bool,
        selected: Option<&ActivityInfo>,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let bar = ui::side_panel_header();
        let bar = if in_detail {
            let words = selected.map_or("Activity", |info| kind_name(info.kind));
            bar.child(
                ui::icon_button("activity-detail-back", Lucide::ChevronLeft, "All activity")
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_activity_overview(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text_secondary())
                    .child(swap(
                        format!("activity-kind-{words}"),
                        div().truncate().child(words),
                    )),
            )
            .children(selected.and_then(|info| self.activity_stepper(info, snapshot, cx)))
        } else {
            let working = summarize(&snapshot.activities).active_total();
            let agents = Glyph::Agents(working.clamp(1, 6) as u8);
            let (mark, words) = if working > 0 {
                let words = shimmer(
                    "activity-working",
                    format!("{working} running"),
                    color::text_tertiary(),
                    color::text(),
                    0.,
                );
                (glyph("activity-orbit", agents, 16., color::accent()), words)
            } else {
                let words = if snapshot.activities.is_empty() {
                    ""
                } else {
                    "All finished"
                };
                (
                    resting(Glyph::Agents(3), 16., color::text_tertiary()).into_any_element(),
                    div()
                        .text_color(color::text_tertiary())
                        .child(words)
                        .into_any_element(),
                )
            };
            bar.pl(space::s4())
                .child(mark)
                .child(
                    div()
                        .text_size(text::sm())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child("Activity"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(text::xs())
                        .child(swap(format!("activity-words-{working}"), words)),
                )
        };
        bar.child(
            ui::icon_button("activity-panel-close", Lucide::Close, "Close")
                .on_click(cx.listener(|this, _, _, cx| this.close_activity_panel(cx))),
        )
    }

    /// Where the activity shown is among all of them, and the way to its
    /// neighbors, around the ends.
    fn activity_stepper(
        &self,
        info: &ActivityInfo,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let ordered = in_order(&snapshot.activities);
        let count = ordered.len();
        let at = ordered.iter().position(|other| other.id == info.id)?;
        if count < 2 {
            return None;
        }
        let hop = |id: &'static str, icon: Lucide, tip: &'static str, to: usize, forward: bool| {
            let to = ordered[to % count].id.clone();
            ui::icon_button(id, icon, tip).on_click(cx.listener(move |this, _, _, cx| {
                this.activity.turn_to(Some(to.clone()), forward);
                cx.notify();
            }))
        };
        let before = hop(
            "activity-previous",
            Lucide::ChevronUp,
            "Previous",
            at + count - 1,
            false,
        );
        let after = hop("activity-next", Lucide::ChevronDown, "Next", at + 1, true);
        Some(
            h_flex()
                .flex_shrink_0()
                .gap(tight::XXS)
                .items_center()
                .child(
                    div()
                        .pr(space::s1())
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(ui::rolling("activity-at", format!("{} of {count}", at + 1))),
                )
                .child(before)
                .child(after),
        )
    }
}
