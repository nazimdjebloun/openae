use crate::ui::glyph::{snap, still};

use super::*;

/// A row's entrance when its section opens: which opening, where it sits
/// in the section, and whether the section staggers bottom-up.
#[derive(Clone, Copy)]
pub(super) struct Reveal {
    pub(super) generation: u64,
    pub(super) index: usize,
    pub(super) count: usize,
    pub(super) reverse: bool,
    /// Closing plays the opening reveal in reverse.
    pub(super) closing: bool,
}

/// One row of the virtualized session list.
#[derive(Clone)]
pub(super) enum SessionEntry {
    Group {
        section: Section,
        count: usize,
        open: bool,
    },
    Card {
        row: Box<RowData>,
        reveal: Option<Reveal>,
    },
    External {
        session: Box<DiscoveredSessionRecord>,
        project: String,
        reveal: Option<Reveal>,
    },
    Empty {
        title: String,
        detail: String,
    },
}

impl SessionEntry {
    pub(super) fn key(&self) -> String {
        match self {
            Self::Group {
                section,
                count,
                open,
            } => format!("g:{}:{count}:{open}", section.key()),
            Self::Card { row, .. } => {
                format!("c:{}:{}:{}", row.id, row.title, row.agents.len())
            }
            Self::External { session, .. } => format!(
                "e:{}:{}:{}",
                session.provider_id, session.native_session_id, session.title
            ),
            Self::Empty { title, detail } => format!("empty:{title}:{detail}"),
        }
    }
}

/// Wraps a list row in its reveal animation when its section just opened:
/// a fade with a short slide (down for ordinary sections, up for the pinned
/// ones), staggered by row. A row in the scrolling list also grows to
/// `height`, so what is under the section moves along instead of jumping;
/// a pinned section grows as a whole and passes `None`.
pub(super) fn reveal_wrap(
    row: gpui_kit::Div,
    reveal: Option<Reveal>,
    height: Option<f32>,
    animation_id: String,
) -> AnyElement {
    let Some(reveal) = reveal else {
        return row.into_any_element();
    };
    let row = if height.is_some() {
        row.overflow_hidden()
    } else {
        row
    };
    row.with_animation(
        SharedString::from(animation_id),
        Animation::new(if still() {
            Duration::from_millis(1)
        } else {
            REVEAL_DURATION
        }),
        move |row, delta| {
            let progress = reveal_progress(delta, reveal.index, reveal.count, reveal.reverse);
            let shown = if reveal.closing {
                1. - progress
            } else {
                progress
            };
            let slide = if reveal.reverse { px(10.) } else { px(-6.) } * (1. - shown);
            let row = row.relative().top(slide).opacity(shown);
            match height {
                // Grown, the row is as tall as what it holds.
                Some(height) if shown < 1. => row.h(px(height * shown)),
                _ => row,
            }
        },
    )
    .into_any_element()
}

/// How one pinned section stands: open, folding away or shut, and what is
/// in it.
#[derive(Clone, Copy)]
pub(super) struct Fold {
    pub(super) section: Section,
    pub(super) count: usize,
    pub(super) open: bool,
    pub(super) closing: bool,
    /// How many of its threads wait for an answer.
    pub(super) asking: usize,
    /// The height all of its rows take.
    pub(super) rows_height: f32,
}

impl Fold {
    /// Whether the section's rows are on screen at all.
    pub(super) fn shows_rows(self) -> bool {
        self.open || self.closing
    }
}

/// The room left and right of a section's rows.
#[derive(Clone, Copy)]
pub(super) struct Insets {
    pub(super) left: gpui_kit::Pixels,
    pub(super) right: gpui_kit::Pixels,
}

/// One section of the pinned bottom stack: its accordion header, and, while
/// open, its rows in their own scrolling list, as tall as four rows at most.
/// It grows upward from the bottom: the list above gives up the height. The
/// height is on a spring, so it also follows rows that come, go or unfold,
/// and a second click turns it around where it is.
pub(super) fn pinned_section_shell(
    list: WeakEntity<SessionList>,
    fold: Fold,
    insets: Insets,
    list_state: ListState,
    list_id: &'static str,
    rows: Option<gpui_kit::List>,
) -> AnyElement {
    let section = fold.section;
    let most = f32::from(size::chat_thread_row() + row_gap()) * 4.;
    let header_height = f32::from(space::s2() + px(28.) + space::s1());
    let height = if fold.open {
        header_height + fold.rows_height.min(most) + f32::from(space::s2())
    } else {
        header_height
    };
    v_flex()
        .id(format!("pinned-{}", section.key()))
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .overflow_hidden()
        .child(
            div()
                .flex_shrink_0()
                .pl(insets.left)
                .pr(insets.right)
                .pt(space::s2())
                .pb(space::s1())
                .child(section_header(
                    list,
                    section,
                    fold.count,
                    fold.asking,
                    fold.open,
                )),
        )
        .children(rows.filter(|_| fold.shows_rows()).map(|rows| {
            div().flex_1().min_h_0().min_w_0().w_full().child(
                div()
                    .id(list_id)
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .pb(space::s2())
                    .child(rows.size_full())
                    .vertical_scrollbar(&list_state),
            )
        }))
        .with_spring(
            SharedString::from(format!("pinned-height-{}", section.key())),
            snap(height).with_epsilon(0.05),
            |shell, height| shell.h(px(height.max(0.))),
        )
        .into_any_element()
}
