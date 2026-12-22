//! The sidebar's session list.
//!
//! The list draws its own header (workspace identity, search, new
//! conversation and the persistent openAE/All Provider Sessions filter) and
//! groups threads into accordion sections. The scrolling list runs
//! Inactive openAE threads (open by default), Snoozed, Archived. Pinned to
//! the very bottom of the sidebar, below the scroll list: Working threads
//! (also open by default), Trash, Done (right above the provider
//! sessions), and last the provider sessions that are not openAE sessions.
//! Sections open and close with the same animation, mirrored. Collapsed,
//! a pinned section is just its header;
//! opening it grows the section upward from the bottom with its own
//! scrolling rows (four visible at a time). In "All Provider Sessions"
//! mode those discovered external sessions appear in the pinned provider
//! section; in "openAE Sessions" mode it is hidden entirely.
//!
//! Each thread is a two-line row: a glyph for its state beside the title
//! and time, then what it is doing or needs, its working sub-agents and its
//! provider marks. Only threads that want something are colored. Under the
//! pointer the time becomes a "…" button for the actions menu (right-click
//! opens it too), and the row offers the next thing one does with it: allow
//! or deny, try again, stop, resume. The sub-agent count unfolds the
//! sub-agents. The list keeps a clear lane at its right edge so the
//! scrollbar never draws over a row.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use agent::events::SessionLiveStatus;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, DismissEvent, Entity, FocusHandle, Focusable,
    FontWeight, ListAlignment, ListState, Pixels, Point, Rgba, Role, SharedString, Subscription,
    TestSupportExt as _, WeakEntity, Window, div, list, px,
};
use sessions::{
    DiscoveredSessionRecord, ExecutionRecord, ExecutionState, ModelSpec, ProviderParticipation,
    SessionFilter,
};

use crate::chat::store::{ChatEvent, ChatStore, ConversationRow, HarnessKind};
use crate::chat::ui::brand::{Harness, display_model_name};
use crate::ui::glyph::{Glyph, glyph, resting, shimmer};
use crate::ui::{self, ActionMenu, PromptField, color, radius, size, space, text};
use crate::when;

mod cards;
mod data;
mod list;
mod menu;
mod render;
#[cfg(test)]
mod tests;
mod widgets;

use cards::{RowContext, row_gap};
use data::{RowData, State, face, section_of};
use list::entry_row;
use menu::RowMenu;
use widgets::{Fold, Insets, Reveal, SessionEntry, pinned_section_shell, reveal_wrap};

/// How long one section's rows take to reveal when it opens.
const REVEAL_DURATION: Duration = Duration::from_millis(240);

/// How long after a section opens its rows may still play the reveal
/// animation (the open animation plus the stagger). After this, rows
/// mount plainly, so scrolling a revealed row out and back in does not
/// replay the fade.
const REVEAL_WINDOW: Duration = Duration::from_millis(700);

/// How long rows that fold away stay drawn: until the fold has settled.
const FOLD_SETTLE: Duration = Duration::from_millis(450);

/// One accordion section of the list, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    /// openAE threads that are not working, snoozed, archived or trashed.
    Inactive,
    /// openAE threads with an active execution or a live provider status.
    Working,
    /// Snoozed openAE threads.
    Snoozed,
    /// Archived openAE threads.
    Archived,
    /// Soft-deleted openAE threads.
    Trash,
    /// openAE threads the user marked done (work accepted, undoable).
    Done,
    /// Discovered provider sessions that are not openAE sessions.
    Provider,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Inactive => "Inactive",
            Self::Working => "Working",
            Self::Snoozed => "Paused",
            Self::Archived => "Archived",
            Self::Trash => "Trash",
            Self::Done => "Done",
            Self::Provider => "Provider sessions",
        }
    }

    /// Stable key for element ids.
    fn key(self) -> &'static str {
        match self {
            Self::Inactive => "inactive",
            Self::Working => "working",
            Self::Snoozed => "snoozed",
            Self::Archived => "archived",
            Self::Trash => "trash",
            Self::Done => "done",
            Self::Provider => "provider",
        }
    }

    /// Index into the reveal bookkeeping arrays.
    fn index(self) -> usize {
        match self {
            Self::Inactive => 0,
            Self::Working => 1,
            Self::Snoozed => 2,
            Self::Archived => 3,
            Self::Trash => 4,
            Self::Provider => 5,
            Self::Done => 6,
        }
    }

    /// The pinned bottom sections (Trash, Done and Provider) open
    /// bottom-up; the scrolling sections open top-down.
    fn reverse_reveal(self) -> bool {
        matches!(self, Self::Provider | Self::Trash | Self::Done)
    }
}

pub struct SessionList {
    store: Entity<ChatStore>,
    search: Entity<InputState>,
    query: String,
    focus: FocusHandle,
    /// Virtualized rows: headers, cards, external sessions and empty states.
    list_state: ListState,
    entry_keys: Vec<String>,
    /// Sections currently expanded. Inactive and Working start open; the
    /// rest start collapsed and open like accordions when clicked.
    open_sections: HashSet<Section>,
    /// Per-section reveal generations, bumped each time a section opens so
    /// its rows replay the reveal animation.
    reveal_generations: [u64; 7],
    /// When each section last opened, for retiring its reveal animation.
    reveal_starts: [Option<Instant>; 7],
    /// Per-section close generations, bumped each time a section closes
    /// so its rows play the same reveal in reverse while they fold away.
    close_generations: [u64; 7],
    /// When each section last started closing.
    close_starts: [Option<Instant>; 7],
    /// Sections mid-close: their rows stay listed (animating out) until
    /// the close animation retires them.
    closing_sections: HashSet<Section>,
    /// The conversation last opened from the list (or created), drawn as
    /// the selected row.
    active_id: Option<String>,
    /// The pinned bottom sections' own virtualized rows (Working, Trash
    /// and Provider live at the bottom of the sidebar, outside the main
    /// scroll list).
    working_list_state: ListState,
    working_entry_keys: Vec<String>,
    trash_list_state: ListState,
    trash_entry_keys: Vec<String>,
    done_list_state: ListState,
    done_entry_keys: Vec<String>,
    provider_list_state: ListState,
    provider_entry_keys: Vec<String>,
    /// The row under the pointer.
    hovered: Option<String>,
    /// Rows whose sub-agents show, and rows folding them away.
    open_agents: HashSet<String>,
    folding: HashSet<String>,
    /// The open actions menu, where it opened, and its dismissal.
    menu: Option<(Point<Pixels>, Entity<ActionMenu>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

/// The model's display name, without a redundant provider prefix.
fn model_label(model: &ModelSpec) -> String {
    if model.name.trim().is_empty() {
        model.model_id.clone()
    } else {
        display_model_name(&model.name)
    }
}

/// A thread's time at the row's right edge: `now` inside the first minute,
/// then the compact unit (`5m`, `2h`, `3d`).
fn thread_time(seconds: i64) -> String {
    if seconds < 60 {
        "now".to_owned()
    } else {
        when::compact_ago(seconds)
    }
}

/// Space reserved at the rows' right edge for the scrollbar: its lane
/// less 3px, leaving the thin thumb (12px in from the edge when active)
/// a 1px gap from a row's background.
fn row_inset_right() -> gpui_kit::Pixels {
    size::scrollbar_lane() - px(3.)
}

/// How far one row's reveal has progressed at `delta` of the section's
/// reveal: its own slice of the timeline, eased out. Rows stagger from the
/// top, except the provider section, which staggers from the bottom up.
fn reveal_progress(delta: f32, index: usize, count: usize, reverse: bool) -> f32 {
    let order = if reverse {
        count.saturating_sub(index + 1)
    } else {
        index
    };
    // At most twelve stagger steps share the first half of the timeline;
    // later rows simply join the last step.
    let start = (order.min(11) as f32 / 12.) * 0.55;
    let local = ((delta - start) / (1. - start).max(0.01)).clamp(0., 1.);
    1. - (1. - local).powi(3)
}

/// Keeps a virtual list's measurements in step with its row keys,
/// replacing only from the first changed row onward, so a change low in
/// the list keeps the measurements (and scroll) above it.
fn sync_list_keys(list_state: &ListState, stored: &mut Vec<String>, keys: Vec<String>) {
    if keys == *stored {
        return;
    }
    let old_len = stored.len();
    let new_len = keys.len();
    let common = old_len.min(new_len);
    let first_diff = (0..common)
        .find(|&ix| keys[ix] != stored[ix])
        .unwrap_or(common);
    if old_len != new_len {
        list_state.splice(first_diff..old_len, new_len - first_diff);
    } else if new_len > 0 {
        list_state.remeasure_items(first_diff..new_len);
    }
    *stored = keys;
}

/// A section's accordion header: turning chevron, label and count, and how
/// many of its threads are `asking`. Clicking toggles the section.
fn section_header(
    list: WeakEntity<SessionList>,
    section: Section,
    count: usize,
    asking: usize,
    open: bool,
) -> AnyElement {
    let label = section.label();
    h_flex()
        .id(format!("section-toggle-{}", section.key()))
        .role(Role::Button)
        .aria_label(if open {
            format!("Collapse {label}")
        } else {
            format!("Expand {label}")
        })
        .test_support()
        .w_full()
        .min_w_0()
        .h(px(28.))
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .rounded(radius::MD)
        .cursor_pointer()
        .hover(|header| header.bg(color::hover()))
        .active(|header| header.bg(color::pressed()))
        .on_click(move |_, _, cx| {
            list.update(cx, |this, cx| this.toggle_section(section, cx))
                .ok();
        })
        .child(ui::chevron(
            SharedString::from(format!("section-chevron-{}", section.key())),
            open,
        ))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(if open {
                    color::text_secondary()
                } else {
                    color::text_tertiary()
                })
                .child(label),
        )
        .child(ui::count_pill(count, color::text_tertiary()))
        .children((asking > 0).then(|| {
            let need = if asking == 1 { "needs" } else { "need" };
            h_flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .gap(px(5.))
                .items_center()
                .text_size(text::xs())
                .text_color(color::info())
                .child(glyph("section-asking", Glyph::Ask, 12., color::info()))
                .child(format!("{asking} {need} you"))
        }))
        .into_any_element()
}

/// The provider marks for a row, deduped by provider: oldest first, the
/// active provider last (on top of the stack). Each mark is labelled
/// on hover.
fn avatar_providers(
    participations: &[ProviderParticipation],
    active: HarnessKind,
) -> Vec<(Harness, bool)> {
    let mut seen: Vec<String> = Vec::new();
    let mut providers: Vec<(String, bool)> = Vec::new();
    for participation in participations {
        if seen.iter().any(|id| id == &participation.provider_id) {
            continue;
        }
        seen.push(participation.provider_id.clone());
        let current = participation.provider_id == active.id();
        providers.push((participation.provider_id.clone(), current));
    }
    if !seen.iter().any(|id| id == active.id()) {
        providers.push((active.id().to_owned(), true));
    }
    // Older providers first so the current one paints on top.
    providers.sort_by_key(|(_, current)| *current);
    providers
        .into_iter()
        .filter_map(|(provider_id, current)| {
            HarnessKind::from_id(&provider_id).map(|kind| (Harness::from(kind), current))
        })
        .collect()
}

/// The provider avatar stack for a row: bare brand marks overlapping
/// like profile pictures, oldest at the back, the active provider on
/// top (painted last). Past three providers the stack ends in `+N`.
fn avatar_cluster(
    participations: &[ProviderParticipation],
    active: HarnessKind,
    row_id: &str,
) -> AnyElement {
    let known = avatar_providers(participations, active);
    let (shown, overflow) = if known.len() > 3 {
        (known[..2].to_vec(), Some(known.len() - 2))
    } else {
        (known, None)
    };
    let shown_count = shown.len();
    let mut stack = h_flex().flex_shrink_0().items_center();
    for (index, (harness, current)) in shown.into_iter().enumerate() {
        let tooltip = if current {
            format!(
                "{} · {} · current provider",
                harness.name(),
                harness.maker()
            )
        } else {
            format!(
                "{} · {} · earlier provider",
                harness.name(),
                harness.maker()
            )
        };
        stack = stack.child(
            div()
                .id(format!("avatar-{row_id}-{index}"))
                .when(index > 0, |avatar| avatar.ml(px(-5.)))
                .size(px(13.))
                .flex()
                .items_center()
                .justify_center()
                .child(harness.logo(px(12.)))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
        );
    }
    if let Some(overflow) = overflow {
        stack = stack.child(
            div()
                .id(format!("avatar-{row_id}-overflow"))
                .when(shown_count > 0, |avatar| avatar.ml(px(1.)))
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_secondary())
                .child(format!("+{overflow}")),
        );
    }
    stack.into_any_element()
}

/// One compact status note under the list: what went wrong.
fn status_note(
    id: impl Into<gpui_kit::ElementId>,
    message: String,
    tooltip: String,
    tint: Rgba,
) -> AnyElement {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap(space::s2())
        .items_center()
        .px(space::s3())
        .py(px(3.))
        .text_size(text::xs())
        .child(resting(Glyph::Error, 13., tint))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color::text_secondary())
                .child(message),
        )
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}
