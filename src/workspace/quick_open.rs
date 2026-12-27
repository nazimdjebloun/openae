//! Go to file: a quick-open palette over the project's files. The index is
//! walked off the UI thread, respecting .gitignore, and filtered as you type.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, ScrollHandle,
    Subscription, WeakEntity, Window, div,
};

use crate::ui::{self, color, radius, size, space, text};

use super::Workspace;

const MAX_FILES: usize = 20_000;
const MAX_RESULTS: usize = 80;

/// A file picker over the project folder.
pub struct QuickOpen {
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    input: Entity<InputState>,
    files: Rc<Vec<PathBuf>>,
    results: Vec<PathBuf>,
    selected: usize,
    scroll: ScrollHandle,
    loading: bool,
    _input: Subscription,
}

impl Focusable for QuickOpen {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl QuickOpen {
    pub fn new(
        root: PathBuf,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search files by name"));
        let input_changed = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.refilter(cx);
                }
                InputEvent::PressEnter { .. } => this.open_selected(window, cx),
                _ => {}
            },
        );
        let walk_root = root.clone();
        let walked = cx.background_spawn(async move { list_files(walk_root) });
        let this = Self {
            workspace,
            root,
            input,
            files: Rc::new(Vec::new()),
            results: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            loading: true,
            _input: input_changed,
        };
        cx.spawn(async move |this, cx| {
            let files = walked.await;
            this.update(cx, |this, cx| {
                this.files = Rc::new(files);
                this.loading = false;
                this.refilter(cx);
            })
            .ok();
        })
        .detach();
        this
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        self.results = rank(&self.files, &self.root, &query, MAX_RESULTS);
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            return;
        }
        let last = self.results.len() - 1;
        self.selected = if down {
            (self.selected + 1).min(last)
        } else {
            self.selected.saturating_sub(1)
        };
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.results.get(self.selected).cloned() else {
            return;
        };
        self.open_path(path, window, cx);
    }

    fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| {
                workspace.close_quick_open(window, cx);
                workspace.open_file(&path, window, cx);
            })
            .ok();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.close_quick_open(window, cx))
            .ok();
    }

    fn row(&self, ix: usize, path: &Path, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = ix == self.selected;
        let relative = path
            .strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let path = path.to_path_buf();
        h_flex()
            .id(("quick-open-row", ix))
            .role(gpui_kit::Role::MenuItem)
            .aria_label(relative.clone())
            .aria_selected(selected)
            .test_support()
            .h(size::row())
            .mx(space::s1())
            .px(space::s2())
            .gap(space::s2())
            .items_center()
            .rounded(radius::MD)
            .text_size(text::sm())
            .text_color(if selected {
                color::text()
            } else {
                color::text_secondary()
            })
            .when(selected, |row| row.bg(color::selected()))
            .cursor_pointer()
            .hover(|row| row.bg(color::hover()))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_path(path.clone(), window, cx);
            }))
            .child(
                Icon::new(Lucide::FileText)
                    .size(size::icon_sm())
                    .text_color(color::text_tertiary()),
            )
            .child(div().min_w_0().flex_1().truncate().child(relative))
    }
}

impl Render for QuickOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .results
            .iter()
            .enumerate()
            .map(|(ix, path)| self.row(ix, path, cx).into_any_element())
            .collect();
        let empty = self.results.is_empty().then(|| {
            div()
                .px(space::s3())
                .py(space::s6())
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child(if self.loading {
                    "Looking for files…"
                } else {
                    "No matching files"
                })
        });
        h_flex()
            .absolute()
            .inset_0()
            .occlude()
            .items_start()
            .justify_center()
            .pt(size::palette_top())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close(window, cx)),
            )
            .child(
                div()
                    .w(size::palette_width())
                    .max_w_full()
                    .p(space::s1())
                    .bg(color::dialog())
                    .border_1()
                    .border_color(color::border())
                    .rounded(radius::LG)
                    .shadow_lg()
                    .occlude()
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                cx.stop_propagation();
                                this.close(window, cx);
                            }
                            "down" => {
                                cx.stop_propagation();
                                this.move_selection(true, cx);
                            }
                            "up" => {
                                cx.stop_propagation();
                                this.move_selection(false, cx);
                            }
                            _ => {}
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .child(div().px(space::s1()).pt(space::s1()).pb(space::s1()).child(
                                ui::field_with(&self.input, cx, |input| {
                                    input.large().cleanable(true).prefix(
                                        Icon::new(Lucide::Search)
                                            .size(size::icon_sm())
                                            .text_color(color::text_tertiary()),
                                    )
                                }),
                            ))
                            .child(
                                div()
                                    .id("quick-open-results")
                                    .w_full()
                                    .max_h(size::palette_list())
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .child(v_flex().w_full().children(rows).children(empty)),
                            ),
                    ),
            )
    }
}

impl Workspace {
    pub(super) fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((view, _)) = &self.quick_open {
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        let previous = window.focused(cx);
        let this = cx.weak_entity();
        let root = self.root.clone();
        let view = cx.new(|cx| QuickOpen::new(root, this, window, cx));
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.quick_open = Some((view, previous));
        cx.notify();
    }

    pub(super) fn close_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_view, previous)) = self.quick_open.take() else {
            return;
        };
        match previous {
            Some(previous) => window.focus(&previous, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }
}

/// All regular files under `root`, respecting .gitignore, hidden files hidden.
fn list_files(root: PathBuf) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut builder = ignore::WalkBuilder::new(&root);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .filter_entry(|entry| entry.file_name() != ".git");
    for entry in builder.build().flatten() {
        if entry.file_type().is_some_and(|kind| kind.is_file()) {
            files.push(entry.into_path());
            if files.len() >= MAX_FILES {
                break;
            }
        }
    }
    files.sort();
    files
}

/// Files matching `query`, best matches first. Empty query lists files in
/// order.
pub(super) fn rank(files: &[PathBuf], root: &Path, query: &str, limit: usize) -> Vec<PathBuf> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return files.iter().take(limit).cloned().collect();
    }
    let needles: Vec<char> = query.chars().collect();
    let mut scored: Vec<(i32, &PathBuf)> = Vec::new();
    for path in files {
        let relative = path.strip_prefix(root).unwrap_or(path);
        let relative_text = relative.to_string_lossy().replace('\\', "/").to_lowercase();
        let name = relative
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let score = if name == query {
            4000
        } else if name.starts_with(&query) {
            3000 - name.len() as i32
        } else if name.contains(&query) {
            2000 - name.len() as i32
        } else if relative_text.contains(&query) {
            1000 - relative_text.find(&query).unwrap_or(0) as i32
        } else if let Some(position) = subsequence(&relative_text, &needles) {
            100 - position as i32
        } else {
            continue;
        };
        scored.push((score, path));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, path)| path.clone())
        .collect()
}

fn subsequence(text: &str, needles: &[char]) -> Option<usize> {
    let mut at = 0;
    let mut first = None;
    for (ix, ch) in text.chars().enumerate() {
        if ch == needles[at] {
            first.get_or_insert(ix);
            at += 1;
            if at == needles.len() {
                return first;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_prefers_file_names_and_falls_back_to_paths() {
        let root = Path::new("C:/project");
        let files = vec![
            root.join("src/main.rs"),
            root.join("README.md"),
            root.join("src/chat/main_view.rs"),
        ];
        let top = rank(&files, root, "main", 10);
        assert_eq!(top[0], root.join("src/main.rs"));
        let all = rank(&files, root, "readme", 10);
        assert_eq!(all, vec![root.join("README.md")]);
        assert!(rank(&files, root, "zzz", 10).is_empty());
    }
}
