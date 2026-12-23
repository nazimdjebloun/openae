//! The merge editor: a conflicted file's conflicts one under another, each
//! showing our side, the base (when git wrote it) and their side, with
//! buttons to take one, both, the base, or to write the result by hand.
//!
//! The file on disk is the source: it is read and split at git's markers
//! ([`parse_conflicts`]). Saving writes the lines outside conflicts as they
//! were, each resolved conflict as chosen, and each unresolved one with its
//! markers, byte for byte. "Save and mark resolved" also stages it, once
//! every conflict has a choice. "Show base" writes the markers again in the
//! diff3 style, after asking, since that throws away edits to the file.
//!
//! A conflict where one side deleted the file has no markers: the tab
//! offers keeping the file or deleting it.

use std::path::{Path, PathBuf};

use crate::tab::TabPanel;
use crate::ui::Button;
use git::git_status::repo_base;
use git::{Chunk, Conflict, ConflictFile, ConflictHunk, parse_conflicts};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Rgba,
    SharedString, Subscription, Task, Window, div,
};

use crate::git::repo_store::{GitWrite, RepoChanged, RepoStore, WriteFinished};
use crate::git::source_control::is_delete_conflict;
use crate::tab::TabActivated;
use crate::ui::tokens;
use crate::ui::tokens::radius;
use crate::ui::{self, color, size, space, text, tight};

/// How one conflict is settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Unresolved,
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
    Base,
    /// Written by hand, in the conflict's box.
    Edited,
}

/// What the tab shows.
enum State {
    Loading,
    Failed(SharedString),
    Ready(ConflictFile),
}

pub struct MergePanel {
    repo: Entity<RepoStore>,
    /// The file on disk.
    path: PathBuf,
    /// The folder the window opened, which the repo-relative path is
    /// worked out against.
    root: PathBuf,
    state: State,
    /// The file's text the conflicts were read from. A save is refused when
    /// the file holds something else by then.
    text: String,
    /// One per conflict, in file order.
    choices: Vec<Choice>,
    /// The hand-written results, one box per conflict once it is edited.
    edits: Vec<Option<Entity<TextareaState>>>,
    /// How the last save went.
    outcome: Option<(bool, SharedString)>,
    focus: FocusHandle,
    read: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for MergePanel {}
impl EventEmitter<TabActivated> for MergePanel {}

impl Focusable for MergePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for MergePanel {
    /// Never restored: a conflict is over by the next start, as often as not.
    fn panel_name(&self) -> &'static str {
        "git-merge"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl MergePanel {
    pub fn new(
        repo: Entity<RepoStore>,
        root: PathBuf,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&repo, |this, _, _: &RepoChanged, cx| {
                // Follow the file while nothing would be lost by it.
                if !this.has_choices() {
                    this.reload(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&repo, |this, _, finished: &WriteFinished, cx| {
                this.written(finished, cx);
            }),
        ];
        let mut this = Self {
            repo,
            path,
            root,
            state: State::Loading,
            text: String::new(),
            choices: Vec::new(),
            edits: Vec::new(),
            outcome: None,
            focus,
            read: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// The file it resolves, on disk.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn title(&self) -> SharedString {
        let name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{name} · Merge").into()
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The file's path in the repo, with `/`.
    fn repo_path(&self, cx: &App) -> Option<String> {
        let workdir = self.repo.read(cx).info()?.workdir.clone()?;
        let base = repo_base(&workdir, &self.root);
        let relative = self
            .path
            .strip_prefix(&base)
            .or_else(|_| self.path.strip_prefix(&workdir))
            .ok()?;
        let parts: Vec<String> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        Some(parts.join("/"))
    }

    /// What kind of conflict the status says the file has; `None` once it
    /// is resolved (staged).
    fn conflict(&self, cx: &App) -> Option<Conflict> {
        let path = self.repo_path(cx)?;
        let store = self.repo.read(cx);
        store
            .status()?
            .files
            .iter()
            .find(|entry| entry.path == path)
            .and_then(|entry| entry.conflict)
    }

    /// Reads the file again; choices start over.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let read = cx.background_spawn(async move { std::fs::read(&path) });
        self.read = Some(cx.spawn(async move |this, cx| {
            let bytes = read.await;
            this.update(cx, |this, cx| {
                this.state = match bytes {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(text) if text == this.text && matches!(this.state, State::Ready(_)) => {
                            this.clear_choices();
                            cx.notify();
                            return;
                        }
                        Ok(text) => {
                            let file = parse_conflicts(&text);
                            let count = file.conflict_count();
                            this.choices = vec![Choice::Unresolved; count];
                            this.edits = vec![None; count];
                            this.text = text;
                            State::Ready(file)
                        }
                        Err(_) => State::Failed(
                            "This file isn't UTF-8 text: resolve it in another editor, then mark it resolved."
                                .into(),
                        ),
                    },
                    // A side deleted it: the status row says which.
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        this.choices.clear();
                        this.edits.clear();
                        State::Ready(ConflictFile::default())
                    }
                    Err(err) => State::Failed(format!("Couldn't read the file: {err}").into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn clear_choices(&mut self) {
        self.choices.fill(Choice::Unresolved);
        self.edits.fill(None);
    }

    fn written(&mut self, finished: &WriteFinished, cx: &mut Context<Self>) {
        let repo_path = self.repo_path(cx);
        let done: SharedString = match &finished.write {
            GitWrite::SaveResolved { path, stage, .. } if *path == self.path => {
                if *stage {
                    "Saved and marked as resolved.".into()
                } else {
                    "Saved.".into()
                }
            }
            GitWrite::RestoreConflict { path, .. } if Some(path) == repo_path.as_ref() => {
                "The conflicts were written again, with the base.".into()
            }
            GitWrite::ResolveByFile { path, keep, .. } if Some(path) == repo_path.as_ref() => {
                if *keep {
                    "Kept the file and marked it resolved.".into()
                } else {
                    "Deleted the file and marked it resolved.".into()
                }
            }
            _ => return,
        };
        if let Some(error) = &finished.error {
            // What was chosen is still wanted: keep it for another try.
            self.outcome = Some((false, error.clone()));
            cx.notify();
            return;
        }
        self.outcome = Some((true, done));
        self.reload(cx);
    }

    /// The text a conflict resolves to, or `None` while it's unresolved.
    fn resolved(&self, ix: usize, hunk: &ConflictHunk, cx: &App) -> Option<String> {
        Some(match self.choices.get(ix).copied()? {
            Choice::Unresolved => return None,
            Choice::Ours => hunk.ours.clone(),
            Choice::Theirs => hunk.theirs.clone(),
            Choice::OursThenTheirs => joined(&hunk.ours, &hunk.theirs),
            Choice::TheirsThenOurs => joined(&hunk.theirs, &hunk.ours),
            Choice::Base => hunk.base.clone().unwrap_or_default(),
            Choice::Edited => {
                let text = self.edits.get(ix)?.as_ref()?.read(cx).value().to_string();
                // The box shows lines without a final newline; the file
                // needs one between the hunk and what follows.
                if text.is_empty() || text.ends_with('\n') {
                    text
                } else {
                    format!("{text}{}", line_ending(&hunk.raw))
                }
            }
        })
    }

    /// The whole file as it would be saved now.
    fn result(&self, cx: &App) -> Option<String> {
        let State::Ready(file) = &self.state else {
            return None;
        };
        let mut out = String::new();
        let mut ix = 0;
        for chunk in &file.chunks {
            match chunk {
                Chunk::Same(text) => out.push_str(text),
                Chunk::Conflict(hunk) => {
                    match self.resolved(ix, hunk, cx) {
                        Some(text) => out.push_str(&text),
                        None => out.push_str(&hunk.raw),
                    }
                    ix += 1;
                }
            }
        }
        Some(out)
    }

    /// Whether any conflict has been settled since the file was read.
    fn has_choices(&self) -> bool {
        self.unresolved() < self.choices.len()
    }

    fn unresolved(&self) -> usize {
        self.choices
            .iter()
            .filter(|choice| **choice == Choice::Unresolved)
            .count()
    }

    fn choose(&mut self, ix: usize, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if choice == Choice::Edited
            && self.edits.get(ix).is_some_and(Option::is_none)
            && let State::Ready(file) = &self.state
        {
            // The box starts from what is chosen now, or from both sides.
            let hunk = file.conflicts().nth(ix).cloned().unwrap_or_default();
            let start = self
                .resolved(ix, &hunk, cx)
                .unwrap_or_else(|| joined(&hunk.ours, &hunk.theirs));
            let start = start.strip_suffix('\n').unwrap_or(&start);
            let start = start.strip_suffix('\r').unwrap_or(start).to_owned();
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 24)
                    .default_value(start)
            });
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            self.edits[ix] = Some(input);
        }
        if let Some(slot) = self.choices.get_mut(ix) {
            *slot = choice;
        }
        cx.notify();
    }

    fn save(&mut self, stage: bool, cx: &mut Context<Self>) {
        let (Some(text), Some(repo_path)) = (self.result(cx), self.repo_path(cx)) else {
            return;
        };
        let write = GitWrite::SaveResolved {
            path: self.path.clone(),
            repo_path,
            expected: self.text.clone(),
            text,
            stage,
        };
        self.outcome = None;
        self.repo.update(cx, |repo, cx| repo.write(write, cx));
    }

    /// Writes the markers again with the base between the sides, asking
    /// first.
    fn show_base(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.repo_path(cx) else {
            return;
        };
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Show the base?",
            "Git writes the conflicts into the file again, with the lines both sides started \
             from between them. Edits made to the file since the conflict are lost.",
            "Rewrite the file",
            true,
            move |_, cx| {
                let write = GitWrite::RestoreConflict {
                    path: path.clone(),
                    with_base: true,
                };
                this.update(cx, |this, cx| {
                    this.repo.update(cx, |repo, cx| repo.write(write, cx))
                })
                .ok();
            },
        );
    }

    fn resolve_by_file(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(path) = self.repo_path(cx) else {
            return;
        };
        self.repo.update(cx, |repo, cx| {
            repo.write(GitWrite::ResolveByFile { path, keep }, cx);
        });
    }

    fn hunk_view(&self, ix: usize, hunk: &ConflictHunk, cx: &mut Context<Self>) -> AnyElement {
        let choice = self.choices.get(ix).copied().unwrap_or(Choice::Unresolved);
        let this = cx.weak_entity();
        let pick = |id: &'static str, label: &'static str, value: Choice| {
            let this = this.clone();
            Button::new((id, ix))
                .label(label)
                .xsmall()
                .ghost()
                .selected(choice == value)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.choose(ix, value, window, cx))
                        .ok();
                })
        };
        let side = |title: String, body: &str, tone: Rgba| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(tight::XXS)
                .child(
                    div()
                        .text_size(text::xs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tone)
                        .truncate()
                        .child(title),
                )
                .child(code(body))
        };
        let label = |label: &str, fallback: &str| {
            // After a rewrite git labels the sides `ours` and `theirs`.
            if label.trim().is_empty() || label.trim().eq_ignore_ascii_case(fallback) {
                fallback.to_owned()
            } else {
                format!("{fallback} · {}", label.trim())
            }
        };
        let result: AnyElement = match choice {
            Choice::Edited => self
                .edits
                .get(ix)
                .and_then(Option::as_ref)
                .map(|input| crate::ui::text_area(input, cx).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            Choice::Unresolved => div()
                .text_size(text::xs())
                .text_color(color::warning())
                .child("Unresolved: pick a side, both, or edit.")
                .into_any_element(),
            _ => code(&self.resolved(ix, hunk, cx).unwrap_or_default()).into_any_element(),
        };
        v_flex()
            .mx(space::s3())
            .my(space::s2())
            .p(space::s2())
            .gap(space::s2())
            .rounded(radius::MD)
            .border_1()
            .border_color(if choice == Choice::Unresolved {
                color::git_conflicted()
            } else {
                color::border()
            })
            .child(
                div()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(format!("Conflict {} · line {}", ix + 1, hunk.line + 1)),
            )
            .child(
                h_flex()
                    .gap(space::s2())
                    .items_start()
                    .child(side(
                        label(&hunk.ours_label, "Ours"),
                        &hunk.ours,
                        color::git_added(),
                    ))
                    .children(
                        hunk.base
                            .as_deref()
                            .map(|base| side("Base".to_owned(), base, color::text_tertiary())),
                    )
                    .child(side(
                        label(&hunk.theirs_label, "Theirs"),
                        &hunk.theirs,
                        color::git_modified(),
                    )),
            )
            .child(
                h_flex()
                    .gap(tight::XXS)
                    .flex_wrap()
                    .child(pick("merge-ours", "Take ours", Choice::Ours))
                    .child(pick("merge-theirs", "Take theirs", Choice::Theirs))
                    .child(pick(
                        "merge-both",
                        "Both, ours first",
                        Choice::OursThenTheirs,
                    ))
                    .child(pick(
                        "merge-both-rev",
                        "Both, theirs first",
                        Choice::TheirsThenOurs,
                    ))
                    .when(hunk.base.is_some(), |row| {
                        row.child(pick("merge-base", "Take base", Choice::Base))
                    })
                    .child(pick("merge-edit", "Edit…", Choice::Edited))
                    .child(pick("merge-undo", "Unresolved", Choice::Unresolved)),
            )
            .child(
                v_flex()
                    .gap(tight::XXS)
                    .child(
                        div()
                            .text_size(text::xs())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text_secondary())
                            .child("Result"),
                    )
                    .child(result),
            )
            .into_any_element()
    }
}

/// `a` then `b`, with a line break between them if `a` lacks one.
fn joined(a: &str, b: &str) -> String {
    if a.is_empty() || a.ends_with('\n') {
        format!("{a}{b}")
    } else {
        format!("{a}\n{b}")
    }
}

/// The line ending the hunk uses.
fn line_ending(raw: &str) -> &'static str {
    if raw.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Lines of code, as they are.
fn code(body: &str) -> Div {
    let shown = body.strip_suffix('\n').unwrap_or(body);
    let shown = shown
        .strip_suffix('\r')
        .unwrap_or(shown)
        .replace("\r\n", "\n");
    div()
        .px(space::s2())
        .py(space::s1())
        .rounded(radius::SM)
        .bg(color::sunken())
        .font_family(crate::ui::fonts::code())
        .text_size(text::sm())
        .text_color(color::text())
        .whitespace_normal()
        .children(if shown.is_empty() {
            vec![
                div()
                    .text_color(color::text_tertiary())
                    .child("(nothing)")
                    .into_any_element(),
            ]
        } else {
            shown
                .lines()
                .map(|line| {
                    div()
                        .min_h(tokens::git::MERGE_LINE)
                        .child(line.to_owned())
                        .into_any_element()
                })
                .collect()
        })
}

/// Unchanged lines between conflicts: a few shown, the rest counted.
fn same_view(text: &str) -> Div {
    const EDGE: usize = 3;
    let lines: Vec<&str> = text.lines().collect();
    let line = |line: &str| {
        div()
            .min_h(tokens::git::MERGE_LINE)
            .child(line.to_owned())
            .into_any_element()
    };
    let mut shown: Vec<AnyElement> = Vec::new();
    if lines.len() <= EDGE * 2 + 1 {
        shown.extend(lines.iter().map(|text| line(text)));
    } else {
        shown.extend(lines[..EDGE].iter().map(|text| line(text)));
        shown.push(
            div()
                .text_color(color::text_tertiary())
                .child(format!("… {} unchanged lines …", lines.len() - EDGE * 2))
                .into_any_element(),
        );
        shown.extend(lines[lines.len() - EDGE..].iter().map(|text| line(text)));
    }
    div()
        .px(space::s3() + space::s2())
        .font_family(crate::ui::fonts::code())
        .text_size(text::sm())
        .text_color(color::text_tertiary())
        .children(shown)
}

impl Render for MergePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let conflict = self.conflict(cx);
        let total = self.choices.len();
        let open = self.unresolved();
        let has_base = matches!(&self.state, State::Ready(file) if file.has_base());
        let ready = matches!(self.state, State::Ready(_)) && total > 0;
        let toolbar = h_flex()
            .h(size::toolbar())
            .flex_shrink_0()
            .px(space::s3())
            .gap(space::s2())
            .items_center()
            .border_b_1()
            .border_color(color::border_subtle())
            .child(ui::file_icon(&self.file_name()))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(self.file_name()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(if open > 0 {
                        color::warning()
                    } else {
                        color::text_tertiary()
                    })
                    .child(match (conflict, total) {
                        (None, _) => "Not conflicted (resolved, or never was)".to_owned(),
                        (Some(_), 0) => "No conflict markers in the file".to_owned(),
                        (Some(_), total) => format!("{} of {total} resolved", total - open),
                    }),
            )
            .child(
                ui::icon_button("merge-reload", Lucide::RefreshCw, "Read the file again").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.outcome = None;
                        this.reload(cx);
                    }),
                ),
            )
            .when(ready && !has_base && conflict.is_some(), |bar| {
                bar.child(
                    Button::new("merge-show-base")
                        .label("Show base")
                        .xsmall()
                        .ghost()
                        .tooltip("Write the conflicts again with the lines both sides started from")
                        .on_click(cx.listener(|this, _, window, cx| this.show_base(window, cx))),
                )
            })
            .when(ready, |bar| {
                bar.child(
                    Button::new("merge-save")
                        .label("Save")
                        .small()
                        .ghost()
                        .disabled(open == total)
                        .on_click(cx.listener(|this, _, _, cx| this.save(false, cx))),
                )
                .child(
                    Button::new("merge-resolve")
                        .label("Save and mark resolved")
                        .small()
                        .primary()
                        .disabled(open > 0)
                        .on_click(cx.listener(|this, _, _, cx| this.save(true, cx))),
                )
            });
        let outcome = self.outcome.clone().map(|(good, message)| {
            div()
                .px(space::s3())
                .py(space::s1())
                .text_size(text::xs())
                .text_color(if good {
                    color::success()
                } else {
                    color::danger()
                })
                .child(message)
        });
        let body: AnyElement = match &self.state {
            State::Loading => ui::note("Loading…").into_any_element(),
            State::Failed(error) => ui::note(error.clone()).into_any_element(),
            State::Ready(_) if conflict.is_some_and(is_delete_conflict) => {
                let words = match conflict {
                    Some(Conflict::DeletedByUs) => {
                        "Our side deleted this file; their side changed it."
                    }
                    Some(Conflict::DeletedByThem) => {
                        "Their side deleted this file; our side changed it."
                    }
                    _ => "Both sides deleted or renamed this file.",
                };
                v_flex()
                    .p(space::s3())
                    .gap(space::s2())
                    .child(div().text_size(text::sm()).child(words))
                    .child(
                        h_flex()
                            .gap(space::s2())
                            .child(
                                Button::new("merge-keep-file")
                                    .label("Keep the file")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_by_file(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("merge-delete-file")
                                    .label("Delete the file")
                                    .small()
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_by_file(false, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            State::Ready(file) if file.chunks.is_empty() => {
                ui::note("The file is gone.").into_any_element()
            }
            State::Ready(file) => {
                let chunks = file.chunks.clone();
                let mut ix = 0;
                let mut items: Vec<AnyElement> = Vec::with_capacity(chunks.len());
                for chunk in &chunks {
                    match chunk {
                        Chunk::Same(text) => items.push(same_view(text).into_any_element()),
                        Chunk::Conflict(hunk) => {
                            items.push(self.hunk_view(ix, hunk, cx));
                            ix += 1;
                        }
                    }
                }
                v_flex()
                    .id("merge-chunks")
                    .flex_1()
                    .min_h_0()
                    .py(space::s2())
                    .overflow_y_scroll()
                    .children(items)
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(toolbar)
            .children(outcome)
            .child(body)
    }
}

impl TabPanel for MergePanel {
    fn unsaved(&self, _: &App) -> Option<SharedString> {
        self.has_choices()
            .then(|| "How you resolved these conflicts hasn't been saved. It will be lost.".into())
    }

    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::ui::file_icon(&self.file_name()).into_any_element();
        (self.title(), icon)
    }
}
