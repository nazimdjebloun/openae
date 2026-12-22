//! A changed file as a card that opens onto its diff: in a commit's files,
//! a compare's, a pull request's.
//!
//! The head names the file and counts its lines. Opening the card unfolds
//! the diff under it, in a box that scrolls on its own once it is tall,
//! with a bar that steps through the changes. Long lines wrap, so nothing
//! scrolls sideways and no scrollbar lies over the code. What a panel's
//! cards show, and which are open, is a [`DiffCards`]; a folded card keeps
//! its diff, so it opens again at once.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use git::diff::{PatchLine, patch_lines, shown_patch_rows, trim_patch_tail};
use git::git_status::FileStatus;
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Div, Entity, Font, FontWeight, IntoElement, Pixels, Role,
    SharedString, TextRun, Window, canvas, div, ease_out_quint, px,
};

use super::counts::line_counts;
use super::diff::diff_view;
use super::diff_steps::{DiffChange, DiffSteps, change_map};
use super::file_icon::file_icon;
use super::git_mark::git_color;
use super::lazy_rows::lazy_rows;
use super::moves::{chevron, copy_button, unfold};
use super::skeleton::skeleton_code;
use crate::editor::highlight::color_diff;
use crate::ui::glyph::{once, snap};
use crate::ui::tokens::{color, radius, size, space, text};

/// Unchanged lines kept around each change.
const CONTEXT: usize = 3;
/// One diff row, and the least and most of them a card shows before its
/// diff scrolls.
const LINE: f32 = 21.;
const MIN_DIFF: f32 = 64.;
const MAX_DIFF: f32 = 360.;
/// What the diff widget draws for a tab.
const TAB: &str = "    ";
/// The room kept for a diff still being read.
const READING: f32 = 104.;
/// A folded card, borders included.
const FOLDED: f32 = 40.;
/// "Expand all" opens at most this many cards, as each one is a diff.
pub const MAX_EXPANDED: usize = 40;

// What a card shows -----------------------------------------------------------

/// A patch, parsed for a card. Parsing is work for a background thread.
pub struct PatchRead {
    files: Vec<DiffFile>,
    lines: Vec<PatchLine>,
    /// The text of each row under the hunk heading; none for a fold.
    rows: Vec<Option<SharedString>>,
    tail: usize,
}

impl PatchRead {
    /// Reads `patch`; `None` when it changes no lines.
    pub fn parse(patch: &str) -> Result<Option<Self>, String> {
        if patch.is_empty() {
            return Ok(None);
        }
        let (patch, tail) = trim_patch_tail(patch, CONTEXT);
        let files = DiffFile::parse(&patch).map_err(|err| err.to_string())?;
        Ok((!files.is_empty()).then(|| Self {
            files,
            lines: patch_lines(&patch),
            rows: shown_patch_rows(&patch, CONTEXT)
                .into_iter()
                .map(|text| text.map(|text| text.replace('\t', TAB).into()))
                .collect(),
            tail,
        }))
    }
}

/// A card's diff, ready to draw.
#[derive(Clone)]
pub struct FileDiff {
    state: Entity<DiffState>,
    changes: Rc<[DiffChange]>,
    /// The rows it shows before any line wraps, the hunk heading included.
    rows: usize,
    /// The text of those rows, to tell which wrap; empty when the diff
    /// fills its box without that.
    texts: Rc<[SharedString]>,
    /// The highest line number, which sets how wide the numbers are.
    last_line: usize,
    /// Unchanged lines after the last change, left out of the diff.
    tail: usize,
    /// How wide it was last laid out, kept here so that a card that scrolls
    /// back into view has its height at once.
    width: Rc<Cell<Pixels>>,
}

/// What is under a card's head.
#[derive(Clone)]
pub enum DiffBody {
    Reading,
    Diff(FileDiff),
    /// Why there is no diff.
    Note(SharedString),
}

impl DiffBody {
    /// The diff of a parsed patch, colored as `language`, or the note that
    /// stands in for it.
    pub fn new(
        read: Result<Option<PatchRead>, String>,
        language: SharedString,
        cx: &mut App,
    ) -> Self {
        let read = match read {
            Ok(Some(read)) => read,
            Ok(None) => return Self::Note("No line changes (a mode or rename only).".into()),
            Err(err) => return Self::Note(format!("Can't show this diff: {err}").into()),
        };
        let rows = read.rows.len() + 1;
        let texts = if rows_height(rows) < MAX_DIFF {
            read.rows.into_iter().flatten().collect()
        } else {
            Rc::default()
        };
        let path = read
            .files
            .first()
            .map(|file| file.path().clone())
            .unwrap_or_default();
        let files = read
            .files
            .into_iter()
            .map(|file| file.with_language(language.clone()));
        let state = cx.new(|cx| {
            color_diff(DiffState::new(files, cx), cx)
                .with_mode(DiffMode::Unified)
                .with_context_lines(Some(CONTEXT))
        });
        Self::Diff(FileDiff {
            state,
            last_line: read
                .lines
                .iter()
                .flat_map(|line| [line.old, line.new])
                .flatten()
                .max()
                .unwrap_or(1),
            changes: DiffChange::all(path, &read.lines),
            rows,
            texts,
            tail: read.tail,
            width: Rc::default(),
        })
    }
}

/// How tall `rows` diff rows are.
fn rows_height(rows: usize) -> f32 {
    LINE * rows as f32 + 6.
}

impl FileDiff {
    /// The height of its box when the diff is `width` wide: room for every
    /// row, up to the most a card shows. Before the first layout the width
    /// is zero, and no line is taken to wrap.
    fn height(&self, width: Pixels, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let rem = window.rem_size();
        let size = rem * (f32::from(theme.mono_font_size) / 16.);
        // What the widget leaves a line: its width without the two columns
        // of line numbers, the sign and the row's own padding.
        let digits = self.last_line.max(1).ilog10() + 1;
        let numbers = size * 0.7 * digits as f32 + rem;
        let room = width - numbers * 2. - rem * 2.;
        let mut rows = self.rows;
        if room > px(0.) {
            let font = Font {
                family: theme.mono_font_family.clone(),
                ..Font::default()
            };
            for text in self.texts.iter().filter(|text| !text.is_empty()) {
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: theme.foreground,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped =
                    window
                        .text_system()
                        .shape_text(text.clone(), size, &[run], Some(room), None);
                rows += shaped.map_or(0, |lines| {
                    lines
                        .iter()
                        .map(|line| line.wrap_boundaries().len())
                        .sum::<usize>()
                });
            }
        }
        rows_height(rows).clamp(MIN_DIFF, MAX_DIFF)
    }
}

/// One card's diff and whether it is open.
struct Slot {
    open: bool,
    body: DiffBody,
}

/// A panel's cards, by the file's path. Files never opened have no entry.
#[derive(Default)]
pub struct DiffCards {
    slots: HashMap<String, Slot>,
}

impl DiffCards {
    pub fn any_open(&self) -> bool {
        self.slots.values().any(|slot| slot.open)
    }

    pub fn is_open(&self, path: &str) -> bool {
        self.slots.get(path).is_some_and(|slot| slot.open)
    }

    /// Whether there is anything for this file: its card has been opened
    /// since the last [`Self::clear`].
    pub fn holds(&self, path: &str) -> bool {
        self.slots.contains_key(path)
    }

    /// Opens a file's card and says whether its diff has to be read: it was
    /// never opened, or there was only a note to show.
    pub fn open(&mut self, path: &str) -> bool {
        match self.slots.get_mut(path) {
            Some(slot) if !matches!(slot.body, DiffBody::Note(_)) => {
                slot.open = true;
                false
            }
            _ => {
                self.set(path, DiffBody::Reading);
                true
            }
        }
    }

    pub fn fold(&mut self, path: &str) {
        if let Some(slot) = self.slots.get_mut(path) {
            slot.open = false;
        }
    }

    pub fn fold_all(&mut self) {
        for slot in self.slots.values_mut() {
            slot.open = false;
        }
    }

    /// What a file's card shows. A card that wasn't there, or starts being
    /// read, opens.
    pub fn set(&mut self, path: &str, body: DiffBody) {
        match self.slots.get_mut(path) {
            Some(slot) => {
                slot.open |= matches!(body, DiffBody::Reading);
                slot.body = body;
            }
            None => {
                self.slots
                    .insert(path.to_owned(), Slot { open: true, body });
            }
        }
    }

    /// The diff widget's state for a file, once there is one.
    pub fn state(&self, path: &str) -> Option<Entity<DiffState>> {
        match &self.slots.get(path)?.body {
            DiffBody::Diff(diff) => Some(diff.state.clone()),
            _ => None,
        }
    }

    /// Forgets the files `keep` turns down.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.slots.retain(|path, _| keep(path));
    }

    /// Forgets every file.
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

// The card --------------------------------------------------------------------

type Decorate = Box<dyn FnOnce(Diff) -> Diff>;
type OnToggle = Rc<dyn Fn(&mut Window, &mut App)>;

/// See the module's own words.
#[derive(IntoElement)]
pub struct DiffCard {
    id: SharedString,
    path: String,
    /// Where a renamed or copied file was.
    from: Option<String>,
    /// Its change: the letter, the status whose color it takes, the word.
    mark: (char, FileStatus, &'static str),
    /// Lines added and removed; none for a binary file.
    counts: Option<(usize, usize)>,
    open: bool,
    body: Option<DiffBody>,
    decorate: Option<Decorate>,
    actions: Vec<AnyElement>,
    below: Option<AnyElement>,
    on_toggle: OnToggle,
}

impl DiffCard {
    /// A card for the file at `path`, showing what `cards` holds for it.
    pub fn new(
        id: impl Into<SharedString>,
        path: &str,
        mark: (char, FileStatus, &'static str),
        cards: &DiffCards,
        on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let slot = cards.slots.get(path);
        Self {
            id: id.into(),
            path: path.to_owned(),
            from: None,
            mark,
            counts: None,
            open: slot.is_some_and(|slot| slot.open),
            body: slot.map(|slot| slot.body.clone()),
            decorate: None,
            actions: Vec::new(),
            below: None,
            on_toggle: Rc::new(on_toggle),
        }
    }

    pub fn renamed_from(mut self, from: Option<String>) -> Self {
        self.from = from;
        self
    }

    pub fn counts(mut self, added: usize, removed: usize) -> Self {
        self.counts = Some((added, removed));
        self
    }

    /// Adds to the diff widget, such as a way to comment on lines.
    pub fn decorate(mut self, decorate: impl FnOnce(Diff) -> Diff + 'static) -> Self {
        self.decorate = Some(Box::new(decorate));
        self
    }

    /// A button on the head, shown while the pointer is over it.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// What goes under an open card's diff.
    pub fn below(mut self, below: Option<AnyElement>) -> Self {
        self.below = below;
        self
    }
}

impl RenderOnce for DiffCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let key = move |part: &str| SharedString::from(format!("{id}-{part}"));
        let at = window.use_keyed_state(key("at"), cx, |_, _| 0usize);
        let over = window.use_keyed_state(key("over"), cx, |_, _| false);
        let corner = radius::LG - px(1.);
        let (letter, status, word) = self.mark;
        let gone = status == FileStatus::Deleted;
        let (folder, name) = match self.path.rsplit_once('/') {
            Some((folder, name)) => (folder.to_owned(), name.to_owned()),
            None => (String::new(), self.path.clone()),
        };
        let detail = self.from.map_or(folder, |from| format!("↳ {from}"));
        let changes = match &self.body {
            Some(DiffBody::Diff(diff)) if !diff.changes.is_empty() => Some(diff.changes.clone()),
            _ => None,
        };
        let current = *at.read(cx);
        let hovered = *over.read(cx);
        let open = self.open;
        let copied = self.path.clone();
        let actions = hovered.then(|| {
            h_flex()
                .id(key("actions"))
                .relative()
                .flex_shrink_0()
                .gap(px(2.))
                // A press here is a button's, not the card's.
                .on_click(|_, _, cx| cx.stop_propagation())
                .children(self.actions)
                .child(copy_button(key("copy"), "Copy path", move |_| {
                    copied.clone()
                }))
                .with_animation(
                    key("actions-in"),
                    once(140).with_easing(ease_out_quint()),
                    |actions, t| actions.left(px(6. * (1. - t))).opacity(t),
                )
        });
        let on_toggle = self.on_toggle;
        let head = h_flex()
            .id(key("head"))
            .role(Role::Button)
            .aria_label(self.path.clone())
            .aria_expanded(open)
            .h(px(38.))
            .px(space::s3())
            .gap(space::s2())
            .items_center()
            // Inside the card's border, so its corners follow the card's.
            .map(|head| {
                if open {
                    head.rounded_t(corner)
                } else {
                    head.rounded(corner)
                }
            })
            .cursor_pointer()
            .hover(|head| head.bg(color::hover()))
            .on_hover(move |inside, _, cx| {
                over.update(cx, |over, cx| {
                    *over = *inside;
                    cx.notify();
                });
            })
            .on_click(move |_, window, cx| on_toggle(window, cx))
            .child(chevron(key("chevron"), open))
            .child(file_icon(&name))
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if gone {
                        color::text_tertiary()
                    } else {
                        color::text()
                    })
                    .when(gone, |name| name.line_through())
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(detail),
            )
            .children(actions)
            .children(changes.filter(|changes| changes.len() > 1).map(|changes| {
                let marked = open;
                change_map(&changes, current.min(changes.len() - 1), marked)
            }))
            .child(match self.counts {
                Some((added, removed)) => line_counts(&key("lines"), added, removed),
                None => div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child("binary"),
            })
            .child(
                div()
                    .id(key("mark"))
                    .w(size::git_letter())
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_size(text::xs())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(git_color(status))
                    .child(letter.to_string())
                    .tooltip(move |window, cx| Tooltip::new(word).build(window, cx)),
            );
        let (body, decorate, below) = (self.body, self.decorate, self.below);
        let fold = unfold(key("fold"), open, window, cx, move |window, cx| {
            v_flex()
                .w_full()
                .border_t_1()
                .border_color(color::border_subtle())
                .rounded_b(corner)
                .bg(color::sunken())
                .overflow_hidden()
                .children(body.map(|body| card_body(body, &at, decorate, window, cx)))
                .children(below)
                .into_any_element()
        });
        v_flex()
            .id(self.id)
            .flex_shrink_0()
            .rounded(radius::LG)
            .border_1()
            .border_color(if open {
                color::border()
            } else {
                color::border_subtle()
            })
            .bg(color::panel())
            .overflow_hidden()
            .text_size(text::sm())
            .child(head)
            .child(fold)
    }
}

/// The diff in its box, over the bar that steps through it. The box grows
/// from the one that stood in for it while it was read.
fn card_body(
    body: DiffBody,
    at: &Entity<usize>,
    decorate: Option<Decorate>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (height, content, steps) = match body {
        DiffBody::Note(note) => return card_note(note),
        DiffBody::Reading => (READING, skeleton_code(), None),
        DiffBody::Diff(diff) => {
            let decorate = move |widget: Diff| {
                let widget = widget.border_0();
                match decorate {
                    Some(decorate) => decorate(widget),
                    None => widget,
                }
            };
            let width = diff.width.clone();
            let height = diff.height(width.get(), window, cx);
            let view = diff_view(&diff.state, false, true, decorate, window, cx);
            let content = div()
                .relative()
                .size_full()
                .child(view)
                .child(
                    canvas(
                        move |bounds, window, _| {
                            if width.replace(bounds.size.width) != bounds.size.width {
                                window.on_next_frame(|window, _| window.refresh());
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .into_any_element();
            let steps = DiffSteps::new(&diff.state, &diff.changes, at).tail(diff.tail);
            (height, content, Some(steps))
        }
    };
    v_flex()
        .w_full()
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .overflow_hidden()
                .child(content)
                .with_spring(
                    "diff-card-box",
                    snap(height).with_epsilon(0.05),
                    |slot, height| slot.h(px(height.max(0.))),
                ),
        )
        .children(steps)
        .into_any_element()
}

/// A column of `cards`, one for each of `paths`, of which only those in sight
/// are built: a commit can change thousands of files. `card` builds the one
/// at a place in `paths`. It goes inside whatever scrolls the cards.
pub fn diff_card_list<'a>(
    id: impl Into<SharedString>,
    paths: impl Iterator<Item = &'a str>,
    cards: &DiffCards,
    window: &mut Window,
    cx: &mut App,
    mut card: impl FnMut(usize) -> AnyElement,
) -> AnyElement {
    // An open card has another height than a folded one, so it is another
    // row: folding them all leaves no tall gaps out of sight.
    let keys: Vec<Cow<str>> = paths
        .map(|path| match cards.is_open(path) {
            true => Cow::Owned(format!("{path}/open")),
            false => Cow::Borrowed(path),
        })
        .collect();
    let keys: Vec<&str> = keys.iter().map(AsRef::as_ref).collect();
    lazy_rows(
        id,
        &keys,
        px(FOLDED),
        space::s2(),
        window,
        cx,
        |ix, _, _, _| card(ix),
    )
}

/// A line of quiet words inside a card, or where cards would be.
pub fn card_note(note: impl Into<SharedString>) -> AnyElement {
    div()
        .px(space::s3())
        .py(space::s2())
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child(note.into())
        .into_any_element()
}

/// `3 files changed  +10 −2`, over a list of cards.
pub fn change_totals(id: &str, files: usize, added: usize, removed: usize) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(space::s2())
        .items_center()
        .text_size(text::xs())
        .text_color(color::text_secondary())
        .child(div().font_weight(FontWeight::MEDIUM).child(match files {
            1 => "1 file changed".to_owned(),
            n => format!("{n} files changed"),
        }))
        .child(line_counts(id, added, removed))
}

/// The words of the button that opens or folds every card, honest about
/// how many it opens.
pub fn expand_label(any_open: bool, files: usize) -> SharedString {
    if any_open {
        "Collapse all".into()
    } else if files > MAX_EXPANDED {
        format!("Expand first {MAX_EXPANDED}").into()
    } else {
        "Expand all".into()
    }
}
