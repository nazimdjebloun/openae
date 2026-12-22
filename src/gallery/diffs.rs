//! The changed-file cards, over a small sample change.

use git::diff::patch_between;
use git::git_status::FileStatus;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Window, px};

use crate::ui::{self, Button, DiffBody, DiffCard, DiffCards, PatchRead, space};

struct Sample {
    path: &'static str,
    mark: (char, FileStatus, &'static str),
    old: Option<&'static str>,
    new: Option<&'static str>,
    counts: (usize, usize),
}

const SAMPLES: [Sample; 4] = [
    Sample {
        path: "src/workspace/sidebar.rs",
        mark: ('M', FileStatus::Modified, "Modified"),
        old: Some(SIDEBAR_OLD),
        new: Some(SIDEBAR_NEW),
        counts: (8, 6),
    },
    Sample {
        path: "src/workspace/scroll_anchor.rs",
        mark: ('A', FileStatus::Added, "Added"),
        old: None,
        new: Some(ANCHOR_NEW),
        counts: (23, 0),
    },
    Sample {
        path: "src/workspace/scroll_jump.rs",
        mark: ('D', FileStatus::Deleted, "Deleted"),
        old: Some(JUMP_OLD),
        new: None,
        counts: (0, 7),
    },
    Sample {
        path: "docs/scrolling.md",
        mark: ('M', FileStatus::Modified, "Modified"),
        old: Some(DOCS_OLD),
        new: Some(DOCS_NEW),
        counts: (3, 2),
    },
];

/// The cards and which of them are open.
pub(super) struct Diffs {
    cards: DiffCards,
}

impl Diffs {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            cards: DiffCards::default(),
        };
        this.open(0, cx);
        this
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let sample = &SAMPLES[ix];
        if !self.cards.open(sample.path) {
            return;
        }
        // Short sample texts, so they are read right here.
        let patch = patch_between(sample.old, sample.new, sample.path, sample.path);
        let language: SharedString = if sample.path.ends_with(".md") {
            "markdown"
        } else {
            "rust"
        }
        .into();
        let body = DiffBody::new(PatchRead::parse(&patch), language, cx);
        self.cards.set(sample.path, body);
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.cards.is_open(SAMPLES[ix].path) {
            self.cards.fold(SAMPLES[ix].path);
        } else {
            self.open(ix, cx);
        }
        cx.notify();
    }
}

impl Render for Diffs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (added, removed) = SAMPLES.iter().fold((0, 0), |(added, removed), sample| {
            (added + sample.counts.0, removed + sample.counts.1)
        });
        let any_open = self.cards.any_open();
        let cards = v_flex()
            .w_full()
            .max_w(px(760.))
            .gap(space::s2())
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(ui::change_totals(
                        "gallery-diffs",
                        SAMPLES.len(),
                        added,
                        removed,
                    ))
                    .child(
                        Button::new("gallery-diffs-expand")
                            .label(ui::expand_label(any_open, SAMPLES.len()))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if any_open {
                                    this.cards.fold_all();
                                } else {
                                    (0..SAMPLES.len()).for_each(|ix| this.open(ix, cx));
                                }
                                cx.notify();
                            })),
                    ),
            )
            .children(SAMPLES.iter().enumerate().map(|(ix, sample)| {
                let toggled = cx.weak_entity();
                DiffCard::new(
                    format!("gallery-diff-{ix}"),
                    sample.path,
                    sample.mark,
                    &self.cards,
                    move |_, cx| {
                        toggled.update(cx, |this, cx| this.toggle(ix, cx)).ok();
                    },
                )
                .counts(sample.counts.0, sample.counts.1)
            }));
        super::exhibit("Changed files", cards)
    }
}

const SIDEBAR_OLD: &str = "\
use std::collections::HashMap;

use crate::ui::{color, size};
use crate::workspace::scroll_jump;

/// The sidebar's rows and where they are scrolled.
pub struct Sidebar {
    rows: Vec<Row>,
    offset: f32,
    heights: HashMap<RowId, f32>,
}

impl Sidebar {
    pub fn new(rows: Vec<Row>) -> Self {
        Self {
            rows,
            offset: 0.,
            heights: HashMap::new(),
        }
    }

    pub fn row(&self, id: RowId) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }

    /// Replaces the rows after a refresh.
    pub fn refresh(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.offset = 0.;
        scroll_jump::to_top(self);
    }

    pub fn height(&self) -> f32 {
        self.rows.iter().map(|row| self.row_height(row)).sum()
    }

    fn row_height(&self, row: &Row) -> f32 {
        self.heights.get(&row.id).copied().unwrap_or(28.)
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.heights.clear();
    }

    /// Scrolls by `delta` pixels.
    pub fn scroll(&mut self, delta: f32) {
        self.offset += delta;
    }
}
";

const SIDEBAR_NEW: &str = "\
use std::collections::HashMap;

use crate::ui::{color, size};
use crate::workspace::scroll_anchor::Anchor;

/// The sidebar's rows and where they are scrolled.
pub struct Sidebar {
    rows: Vec<Row>,
    offset: f32,
    heights: HashMap<RowId, f32>,
}

impl Sidebar {
    pub fn new(rows: Vec<Row>) -> Self {
        Self {
            rows,
            offset: 0.,
            heights: HashMap::new(),
        }
    }

    pub fn row(&self, id: RowId) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }

    /// Replaces the rows after a refresh, keeping the row at the top of
    /// the view where it was.
    pub fn refresh(&mut self, rows: Vec<Row>) {
        let anchor = Anchor::at_top(self);
        self.rows = rows;
        self.offset = anchor.restore(self);
    }

    pub fn height(&self) -> f32 {
        self.rows.iter().map(|row| self.row_height(row)).sum()
    }

    fn row_height(&self, row: &Row) -> f32 {
        self.heights.get(&row.id).copied().unwrap_or(28.)
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.heights.clear();
    }

    /// Scrolls by `delta` pixels, stopping at either end.
    pub fn scroll(&mut self, delta: f32) {
        let end = (self.height() - size::view()).max(0.);
        self.offset = (self.offset + delta).clamp(0., end);
    }
}
";

const ANCHOR_NEW: &str = "\
//! Keeps a row in place while the list around it changes.

use super::sidebar::{RowId, Sidebar};

/// The row at the top of the view, and how far into it the view starts.
pub struct Anchor {
    row: Option<RowId>,
    into: f32,
}

impl Anchor {
    pub fn at_top(sidebar: &Sidebar) -> Self {
        let (row, into) = sidebar.row_at(0.);
        Self { row, into }
    }

    /// The offset that puts the row back, or the top if it is gone.
    pub fn restore(&self, sidebar: &Sidebar) -> f32 {
        self.row
            .and_then(|row| sidebar.top_of(row))
            .map_or(0., |top| top + self.into)
    }
}
";

const JUMP_OLD: &str = "\
//! Scrolls a list back to its first row.

use super::sidebar::Sidebar;

pub fn to_top(sidebar: &mut Sidebar) {
    sidebar.scroll(f32::MIN);
}
";

const DOCS_OLD: &str = "\
# Scrolling

The sidebar scrolls by pixels.

A refresh returns to the top of the list.

Rows are measured as they are drawn.
";

const DOCS_NEW: &str = "\
# Scrolling

The sidebar scrolls by pixels, and stops at either end.

A refresh keeps the first visible row where it is.
If that row is gone, the list returns to the top.

Rows are measured as they are drawn.
";
