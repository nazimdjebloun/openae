//! Syntax colors for file tabs: syntect, parsed off the UI thread a slice at
//! a time, so a big file is readable at once and its colors fill in from the
//! top while it is on screen.
//!
//! gpui-component's own syntect highlighter parses a whole document in one
//! go: up to 64 KB on the UI thread, anything larger in one background job
//! whose colors arrive all at once (seconds for a 50k-line file). This one
//! also:
//!
//! - colors by our own rules over syntect's scopes ([`rules`]) instead of
//!   the theme's 25 or so names, in the theme's code colors as they are when
//!   the code is drawn. Diffs take the same colors ([`color_diff`]);
//! - parses small documents (up to [`SYNC_PARSE_MAX_BYTES`]) in place, where
//!   that is cheaper than a frame;
//! - parses everything else from the top in jobs of about
//!   [`SLICE_BUDGET`], handing each slice's colors to the editor as it lands;
//! - when the view is further down than the parse has reached (a jump to the
//!   end), parses a window around it first, starting from a fresh state. Those
//!   colors can be wrong inside a long comment or string, and are replaced as
//!   the exact parse passes;
//! - skips lines over [`LONG_LINE_BYTES`], which the editor draws without
//!   styles anyway: a 5 MB one-line JSON file costs nothing to "color".
//!
//! Syntect is line-oriented with no incremental mode: an edit keeps the
//! colors above it and reparses from there.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui_kit::component::Theme;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope, RopeExt as _,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, HighlightStyle, SharedString, Task, Window};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use crate::editor::highlight::parse::{look_ahead, parse_slice};
use crate::editor::highlight::rules::Paint;
use crate::editor::highlight::styles::{Inks, brace_fold_ranges, resolve_styles};
use crate::perf;

mod parse;
mod rules;
mod styles;
#[cfg(test)]
mod tests;

/// The syntaxes bat ships (via `two-face`), loaded on the first highlight.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Documents up to this size are parsed in place: well under a frame.
const SYNC_PARSE_MAX_BYTES: usize = 8 * 1024;
/// How long one background parse job runs before handing its colors over.
const SLICE_BUDGET: Duration = Duration::from_millis(12);
/// Lines longer than this aren't parsed. The editor draws lines over 10,000
/// bytes unstyled (`MAX_HIGHLIGHT_LINE_LENGTH` in gpui-base), so their
/// colors would never show.
const LONG_LINE_BYTES: usize = 10_000;
/// How far before the view a look-ahead parse starts, so a construct opened
/// just above it (a doc comment) is usually caught.
const LOOK_AHEAD_LEAD_BYTES: usize = 8 * 1024;
/// How much a look-ahead parse covers: a screenful or two past its start.
const LOOK_AHEAD_BYTES: usize = 64 * 1024;

/// What the code is, in order and non-overlapping.
type Highlights = Vec<(Range<usize>, Paint)>;

/// Loads the syntax set on a background thread, so the first file opened
/// doesn't wait for it on the UI thread (it takes tens of milliseconds).
pub fn warm_up(cx: &App) {
    cx.background_spawn(async {
        let started = Instant::now();
        LazyLock::force(&SYNTAXES);
        perf::background(|| "syntax set loaded".into(), started);
    })
    .detach();
}

/// The editor's highlighter for a language: ours, for every language syntect
/// knows, and none (plain text) for the rest.
pub fn factory() -> InputHighlighterFactory {
    Rc::new(|language| {
        find_syntax(language).map(|syntax| Box::new(Progressive::new(language, syntax)) as _)
    })
}

/// Colors a diff the way file tabs are, now and whenever the theme's code
/// colors change.
///
/// The diff parses on a background thread, one side of one hunk at a time,
/// and skips the same overlong lines file tabs do.
pub fn color_diff(diff: DiffState, cx: &mut Context<DiffState>) -> DiffState {
    let mut worn = Inks::now();
    // The diff keeps styles rather than what the code is, so new colors mean
    // coloring it again.
    cx.observe_global::<Theme>(move |diff, cx| {
        let inks = Inks::now();
        if worn != inks {
            worn = inks;
            diff.set_syntax_highlighter(move |language, code| styled(language, code, &inks), cx);
        }
    })
    .detach();
    diff.with_syntax_highlighter(move |language, code| styled(language, code, &worn))
}

/// The styles of a whole piece of code, parsed in place.
fn styled(language: &str, code: &str, inks: &Inks) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(syntax) = find_syntax(language) else {
        return Vec::new();
    };
    parse_slice(code, &mut Resume::start(syntax), None)
        .into_iter()
        .map(|(range, paint)| (range, inks.style(paint)))
        .collect()
}

/// The syntax for a language token (a file extension, mostly, as
/// `files_core::file_content::language_for` gives them).
fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    let syntaxes = &*SYNTAXES;
    let alias = match language {
        "text" => return None,
        "makefile" | "make" => "Makefile",
        "dockerfile" => "Dockerfile",
        "csharp" => "cs",
        // JSX reads best as TypeScriptReact, and the ESM/CJS module
        // extensions are plain JavaScript.
        "jsx" | "javascriptreact" => "tsx",
        "mjs" | "cjs" => "js",
        // Common files with no dedicated syntax in the set.
        "mdx" => "md",
        "jsonc" | "json5" => "json",
        "csproj" | "vbproj" | "fsproj" => "xml",
        other => other,
    };
    // The alias first: the set has a syntax of its own for some of these,
    // which colors them worse.
    [alias, language]
        .into_iter()
        .find_map(|token| syntaxes.find_syntax_by_token(token))
        .filter(|syntax| syntax.name != "Plain Text")
}

/// What the parse has produced so far, shared with the editor's reads.
#[derive(Default)]
struct Colors {
    /// Exact colors for `0..exact_end`.
    exact: Highlights,
    /// Where the exact parse has got to.
    exact_end: usize,
    /// Colors from a look-ahead parse, for `ahead_range`.
    ahead: Highlights,
    ahead_range: Range<usize>,
}

/// Where the exact parse stopped: enough to carry on from there.
#[derive(Clone)]
struct Resume {
    offset: usize,
    parser: ParseState,
    scopes: ScopeStack,
}

// SAFETY: only `ParseState` isn't `Send` by itself, for the raw pointers in
// the regex captures it keeps (`onig::Region`). Each is plain heap memory
// that one `Region` owns, copies on clone and frees on drop, with nothing
// tied to a thread; a `Resume` moves between jobs and is never shared.
unsafe impl Send for Resume {}

impl Resume {
    fn start(syntax: &SyntaxReference) -> Self {
        Self {
            offset: 0,
            parser: ParseState::new(syntax),
            scopes: ScopeStack::new(),
        }
    }
}

struct Progressive {
    language: SharedString,
    syntax: &'static SyntaxReference,
    colors: Rc<RefCell<Colors>>,
    folds: Rc<RefCell<Vec<FoldRange>>>,
    /// The first byte the editor last asked colors for: where the view is.
    viewed: Rc<Cell<usize>>,
    /// The running parse; replacing it cancels the older one.
    parse: Option<Task<()>>,
}

impl Progressive {
    fn new(language: &str, syntax: &'static SyntaxReference) -> Self {
        Self {
            language: language.to_owned().into(),
            syntax,
            colors: Rc::default(),
            folds: Rc::default(),
            viewed: Rc::default(),
            parse: None,
        }
    }
}

impl InputHighlighter for Progressive {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if text.len() <= SYNC_PARSE_MAX_BYTES {
            self.parse = None;
            let text = text.to_string();
            let mut resume = Resume::start(self.syntax);
            let exact = parse_slice(&text, &mut resume, None);
            *self.colors.borrow_mut() = Colors {
                exact,
                exact_end: text.len(),
                ..Colors::default()
            };
            *self.folds.borrow_mut() = if folding {
                brace_fold_ranges(&text)
            } else {
                Vec::new()
            };
            return;
        }

        // Keep the colors above the edit; everything from its line on is
        // parsed again. Without an edit the whole text is new.
        {
            let mut colors = self.colors.borrow_mut();
            colors.ahead.clear();
            colors.ahead_range = 0..0;
            match edit {
                Some(edit) => {
                    let line_start =
                        text.line_start_offset(text.offset_to_point(edit.start_byte).row);
                    let keep = line_start.min(colors.exact_end);
                    colors.exact.retain_mut(|(range, _)| {
                        range.end = range.end.min(keep);
                        range.start < range.end
                    });
                    colors.exact_end = keep;
                }
                None => *colors = Colors::default(),
            }
        }
        let syntax = self.syntax;
        let (colors, folds, viewed) =
            (self.colors.clone(), self.folds.clone(), self.viewed.clone());
        let rope = text.clone();
        self.parse = Some(cx.spawn_in(window, async move |editor, cx| {
            let started = Instant::now();
            let background = cx.background_executor().clone();
            // The text as one string, made off the UI thread; with the folds,
            // which are one quick scan over it.
            let (text, folded) = background
                .spawn(async move {
                    let text: Arc<str> = rope.to_string().into();
                    let folded = folding.then(|| brace_fold_ranges(&text));
                    (text, folded)
                })
                .await;
            if let Some(folded) = folded {
                *folds.borrow_mut() = folded.clone();
                editor
                    .update(cx, |editor, cx| {
                        editor.apply_highlighter_fold_candidates(folded, cx)
                    })
                    .ok();
            }
            // Parsing from a kept point needs the parser's state there, which
            // only a parse from the top has. Kept colors stay on show while
            // the parse catches up to them.
            let mut resume = Resume::start(syntax);
            let mut first = true;
            while resume.offset < text.len() {
                let view = viewed.get();
                let ahead_wanted = {
                    let colors = colors.borrow();
                    view > colors.exact_end.max(resume.offset) + LOOK_AHEAD_LEAD_BYTES
                        && !colors.ahead_range.contains(&view)
                };
                if ahead_wanted {
                    let (text, start) = (text.clone(), view);
                    let (range, ahead) = background
                        .spawn(async move { look_ahead(syntax, &text, start) })
                        .await;
                    {
                        let mut colors = colors.borrow_mut();
                        colors.ahead = ahead;
                        colors.ahead_range = range;
                    }
                    if editor.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }

                let (job_text, mut job) = (text.clone(), resume.clone());
                let (slice, job) = background
                    .spawn(async move {
                        let deadline = Instant::now() + SLICE_BUDGET;
                        let slice = parse_slice(&job_text, &mut job, Some(deadline));
                        (slice, job)
                    })
                    .await;
                resume = job;
                {
                    let mut colors = colors.borrow_mut();
                    if resume.offset > colors.exact_end {
                        // Past what was kept: these colors are new.
                        let from = colors.exact_end;
                        colors.exact.retain(|(range, _)| range.end <= from);
                        colors.exact.extend(
                            slice
                                .into_iter()
                                .filter(|(range, _)| range.end > from)
                                .map(|(range, paint)| (range.start.max(from)..range.end, paint)),
                        );
                        colors.exact_end = resume.offset;
                    }
                    if colors.ahead_range.end <= colors.exact_end {
                        colors.ahead.clear();
                        colors.ahead_range = 0..0;
                    }
                }
                if first {
                    first = false;
                    perf::background(|| "first syntax colors".into(), started);
                }
                if editor.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            perf::background(
                || format!("syntax colors done ({} KB)", text.len() / 1024),
                started,
            );
        }));
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.viewed.set(range.start);
        let colors = self.colors.borrow();
        let split = colors.exact_end.clamp(range.start, range.end);
        let inks = Inks::now();
        let mut runs = Vec::new();
        if range.start < split {
            runs.extend(resolve_styles(&colors.exact, &(range.start..split), &inks));
        }
        if split < range.end {
            runs.extend(resolve_styles(&colors.ahead, &(split..range.end), &inks));
        }
        runs
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.folds.borrow().clone()
    }
}
