//! Handing the model's rows to the `Tree` widget, and drawing it.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use files_core::file_tree::FileTreeModel;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::tree::{TreeItem, tree};
use gpui_kit::component::{Icon, IconName, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, DismissEvent, EmptyView, MouseButton, ScrollStrategy, SharedString,
    TextRun, Window, div,
};

use super::{FileTree, FileTreeEvent};
use crate::perf;
use crate::ui::{self, color, size, space, tight};

/// The widget's items for everything loaded, made straight from the model.
fn tree_items(model: &FileTreeModel) -> Vec<TreeItem> {
    model.build(&mut |entry, expanded, children| {
        // From `&str`: a short name is stored inline, with no allocation.
        let item = TreeItem::new(tree_id(&entry.path), entry.name.as_str());
        if entry.is_dir {
            item.folder(true).expanded(expanded).children(children)
        } else {
            item
        }
    })
}

/// A tree item's id is its path.
fn tree_id(path: &Path) -> SharedString {
    // Borrowed when the path is valid Unicode: copied once, not twice.
    path.to_string_lossy().into()
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loading_root = self.model.is_loading_root();
        let this = cx.entity().downgrade();
        let git = self.git.clone();
        let menu_git = self.git.clone();
        let menu_tree = this.clone();
        let row_tree = this.clone();
        let open_click = self.open_click;
        let pan_scroll = self.state.read(cx).scroll_handle().clone();
        let menu_open = self.menu_open.clone();
        let tooltip_menu_open = self.menu_open.clone();
        let root = self.model.root().to_path_buf();
        let menu_root = root.clone();

        // A loaded-but-empty folder says so; a blank tree reads as broken.
        let empty = !loading_root && self.model.is_empty();
        div()
            .size_full()
            .when(loading_root, |el| el.child(ui::note("Loading…")))
            .when(empty, |el| {
                el.child(ui::empty_state(
                    IconName::FolderOpen,
                    "This folder is empty",
                    "Files you add here will show up in this list.",
                ))
            })
            .children(self.shown.element())
            .when(!empty, |el| {
                el.child(
                    tree(&self.state, move |ix, entry, selected, _, cx| {
                        let item = entry.item();
                        let name = item.label.clone();
                        let (chevron, icon) = if entry.is_folder() {
                            let open = entry.is_expanded();
                            let chevron = if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            };
                            (Some(chevron), ui::folder_icon(&name, open))
                        } else {
                            (None, ui::file_icon(&name))
                        };
                        let path = PathBuf::from(item.id.as_ref());
                        let in_project = path.strip_prefix(&root).unwrap_or(&path);
                        let in_project = in_project.display().to_string();
                        let menu_open = tooltip_menu_open.clone();
                        let mark = git
                            .as_ref()
                            .and_then(|git| git.of(&path, entry.is_folder()));
                        let label_color = match mark {
                            // A folder's dot carries its status; its name stays plain.
                            Some(status) if !entry.is_folder() => ui::git_color(status),
                            _ if row_tree
                                .upgrade()
                                .is_some_and(|tree| tree.read(cx).is_ignored(&path)) =>
                            {
                                color::text_tertiary()
                            }
                            _ if name.starts_with('.') => color::text_secondary(),
                            _ => color::text(),
                        };

                        let row = h_flex()
                            .gap(tight::LG)
                            .items_center()
                            .text_color(label_color)
                            .child(match chevron {
                                Some(chevron) => Icon::new(chevron)
                                    .size(size::icon_xs())
                                    .text_color(color::text_tertiary())
                                    .into_any_element(),
                                None => div().w(size::icon_xs()).flex_shrink_0().into_any_element(),
                            })
                            .child(icon)
                            .child(name_cell(ix, name.clone(), in_project, menu_open))
                            .children(mark.map(|status| ui::git_mark(status, entry.is_folder())));

                        ui::list_item(ix, selected)
                            .pl(space::s2() + size::indent() * entry.depth() as f32)
                            // End before the tree's scrollbar, so its thumb never
                            // sits on a row's background.
                            .mr(size::scrollbar_lane())
                            .child(row)
                            .when(!entry.is_folder(), |list_item| {
                                let open = {
                                    let this = this.clone();
                                    let path = path.clone();
                                    move |cx: &mut App| {
                                        this.update(cx, |_, cx| {
                                            cx.emit(FileTreeEvent::OpenFile(path.clone()))
                                        })
                                        .ok();
                                    }
                                };
                                let open_beside = {
                                    let this = this.clone();
                                    move |cx: &mut App| {
                                        this.update(cx, |_, cx| {
                                            cx.emit(FileTreeEvent::OpenBeside(path.clone()))
                                        })
                                        .ok();
                                    }
                                };
                                let list_item = match open_click {
                                    settings::OpenClick::Single => {
                                        list_item.on_click(move |_, _, cx| open(cx))
                                    }
                                    // One click only selects (the tree widget
                                    // handles that); the second opens.
                                    settings::OpenClick::Double => list_item.on_mouse_down(
                                        MouseButton::Left,
                                        move |event: &gpui_kit::MouseDownEvent, _, cx| {
                                            if event.click_count >= 2 {
                                                open(cx);
                                            }
                                        },
                                    ),
                                };
                                list_item
                                    // A middle-click (wheel press) opens the file
                                    // beside the active pane, like a file link.
                                    .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
                                        cx.stop_propagation();
                                        open_beside(cx);
                                    })
                            })
                    })
                    // Files get their ways to open and inspect; folders get
                    // paths and their place on disk.
                    .context_menu(move |_, entry, menu, _, cx| {
                        menu_open.set(true);
                        let closed = menu_open.clone();
                        cx.subscribe_self(move |_, _: &DismissEvent, _| closed.set(false))
                            .detach();
                        let path = PathBuf::from(entry.item().id.as_ref());
                        let copied = path.display().to_string();
                        let relative = path
                            .strip_prefix(&menu_root)
                            .unwrap_or(&path)
                            .display()
                            .to_string();
                        let name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| copied.clone());
                        let copy_item = |label: &'static str, text: String| {
                            PopupMenuItem::new(label)
                                .icon(Icon::new(Lucide::Copy))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                })
                        };
                        let item =
                            |label: &'static str,
                             icon: Lucide,
                             event: fn(PathBuf) -> FileTreeEvent| {
                                let tree = menu_tree.clone();
                                let path = path.clone();
                                PopupMenuItem::new(label).icon(Icon::new(icon)).on_click(
                                    move |_, _, cx| {
                                        tree.update(cx, |_, cx| cx.emit(event(path.clone()))).ok();
                                    },
                                )
                            };
                        if entry.is_folder() {
                            return menu
                                .item(copy_item("Copy path", copied))
                                .item(copy_item("Copy relative path", relative))
                                .separator()
                                .item(item(
                                    "Reveal in file manager",
                                    Lucide::FolderSymlink,
                                    FileTreeEvent::RevealInFileManager,
                                ));
                        }
                        let changed = menu_git
                            .as_ref()
                            .is_some_and(|git| git.of(&path, false).is_some());
                        let mut menu = menu
                            .item(item("Open", Lucide::FileText, FileTreeEvent::OpenFile))
                            .item(item(
                                "Open to the side",
                                Lucide::Columns2,
                                FileTreeEvent::OpenBeside,
                            ));
                        if changed {
                            menu = menu.item(item(
                                "Open diff",
                                Lucide::GitCompare,
                                FileTreeEvent::OpenDiff,
                            ));
                        }
                        // Marks are there only in a repo.
                        if menu_git.is_some() {
                            menu = menu.item(item(
                                "File history",
                                Lucide::GitCommitHorizontal,
                                FileTreeEvent::FileHistory,
                            ));
                        }
                        menu.separator()
                            .item(item(
                                "Open with system app",
                                Lucide::ExternalLink,
                                FileTreeEvent::OpenWithSystem,
                            ))
                            .item(item(
                                "Reveal in file manager",
                                Lucide::FolderSymlink,
                                FileTreeEvent::RevealInFileManager,
                            ))
                            .separator()
                            .item(copy_item("Copy path", copied))
                            .item(copy_item("Copy relative path", relative))
                            .item(copy_item("Copy file name", name))
                    })
                    .size_full(),
                )
            })
            .on_mouse_down(
                MouseButton::Middle,
                move |event: &gpui_kit::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    ui::scroll_pan::begin(event, &pan_scroll, window);
                },
            )
    }
}

/// A row's name. It gets a tooltip with the project path only when the
/// name is cut off, and never while a context menu is open over the tree.
fn name_cell(
    ix: usize,
    name: SharedString,
    in_project: String,
    menu_open: Rc<Cell<bool>>,
) -> impl IntoElement {
    let cut = Rc::new(Cell::new(false));
    let measured = cut.clone();
    let label = name.clone();
    div()
        .id(("tree-row-name", ix))
        .flex_1()
        .min_w_0()
        .truncate()
        .on_prepaint(move |bounds, window, _| {
            measured.set(text_width(label, window) > bounds.size.width);
        })
        .tooltip(move |window, cx| {
            if cut.get() && !menu_open.get() {
                Tooltip::new(in_project.clone()).build(window, cx)
            } else {
                cx.new(|_| EmptyView).into()
            }
        })
        .child(name)
}

/// The width `text` takes in the text style in effect.
fn text_width(text: SharedString, window: &mut Window) -> gpui_kit::Pixels {
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let run: TextRun = style.to_run(text.len());
    window
        .text_system()
        .shape_line(text, size, &[run], None)
        .width
}

impl FileTree {
    /// Whether git ignores the entry the tree has for `path`.
    fn is_ignored(&self, path: &Path) -> bool {
        self.model
            .id(path)
            .and_then(|id| self.model.entry(id))
            .is_some_and(|entry| entry.ignored)
    }

    /// Hand the loaded model to the widget, keeping its selection.
    pub(super) fn sync_tree(&mut self, cx: &mut Context<Self>) {
        self.sync_due = false;
        self.last_sync = Some(Instant::now());
        let items = perf::span(|| "tree items".into(), || tree_items(&self.model));
        perf::span(
            || "tree set_items".into(),
            || {
                self.state.update(cx, |state, cx| {
                    let selected = state.selected_item().map(|item| item.id.clone());
                    state.set_items(items, cx);
                    if let Some(id) = selected {
                        let ix = state.index_of(&id);
                        state.set_selected_index(ix, cx);
                    }
                    // A file waiting to be revealed, once its row is there.
                    if let Some(ix) = self
                        .reveal
                        .as_deref()
                        .and_then(|path| state.index_of(&tree_id(path)))
                    {
                        self.reveal = None;
                        state.set_selected_index(Some(ix), cx);
                        state.scroll_to_item(ix, ScrollStrategy::Center);
                    }
                })
            },
        );
        cx.notify();
    }
}
