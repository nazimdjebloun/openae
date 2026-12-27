//! Lazy, live-updating file tree, shown with gpui-component's `Tree`.
//!
//! The decisions live in [`FileTreeModel`]; this view does the I/O around it.
//! Folders are read on a background thread the first time they open, along
//! with their `.gitignore`. Batches of disk changes from the watcher
//! ([`FileTree::apply_disk_changes`]) re-read the loaded folders they touch;
//! a changed `.gitignore` re-reads them all.
//! The `Tree` widget owns display, selection and keyboard navigation; it is
//! handed the model's nodes as `TreeItem`s whenever they change. While loads
//! stream in (restoring a dozen open folders, a disk change touching many),
//! that rebuild waits for the last of them, or [`SYNC_INTERVAL`] at most,
//! rather than running once per folder.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use files_core::file_tree::{FileTreeModel, ListOptions, SortOrder};
use git::git_status::GitStatus;
use gpui_kit::component::tree::{TreeEvent, TreeState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Task};

use crate::perf;

mod load;
mod view;

pub use load::Listing;

/// While folder loads are still arriving, the rows are rebuilt at most this
/// often, so a long cascade still shows progress.
const SYNC_INTERVAL: Duration = Duration::from_millis(50);

pub enum FileTreeEvent {
    OpenFile(PathBuf),
    /// Open a file in a pane split beside the active one.
    OpenBeside(PathBuf),
    /// A folder opened or closed.
    ExpandedChanged,
    /// "Open diff" on a changed file's row.
    OpenDiff(PathBuf),
    /// "File history" on a file's row, in a repo.
    FileHistory(PathBuf),
    /// Open a file with the operating system's default program.
    OpenWithSystem(PathBuf),
    /// Show a file or folder in the system file manager.
    RevealInFileManager(PathBuf),
}

/// What the settings have the tree list.
pub fn list_options(settings: &settings::Settings) -> ListOptions {
    ListOptions {
        sort: match settings.explorer_sort {
            settings::ExplorerSort::Name => SortOrder::Name,
            settings::ExplorerSort::RecentlyModified => SortOrder::RecentlyModified,
            settings::ExplorerSort::Extension => SortOrder::Extension,
        },
        build_folders: settings.show_build_folders,
        ignored: settings.show_ignored,
    }
}

pub struct FileTree {
    model: FileTreeModel,
    /// One click or two to open a file row.
    open_click: settings::OpenClick,
    state: Entity<TreeState>,
    /// Marks for changed files and the folders holding them.
    git: Option<Arc<GitStatus>>,
    /// A file to select once the folders above it have loaded.
    reveal: Option<PathBuf>,
    /// Folder loads running, by folder. Dropping the tree (a project
    /// switch) cancels those that haven't started.
    loads: HashMap<PathBuf, Task<()>>,
    /// Folders read before this tree was made.
    listing: Listing,
    /// The model changed since the rows were last built.
    sync_due: bool,
    last_sync: Option<Instant>,
    /// Times folder listings from the click or disk change to the screen
    /// (`--features perf`).
    loading: perf::Pending,
    shown: perf::Shown,
    /// A row's context menu is open, so no name tooltip is drawn over it.
    menu_open: Rc<Cell<bool>>,
    _tree_events: Subscription,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl Focusable for FileTree {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle(cx)
    }
}

impl FileTree {
    /// A tree of `root`, opening `expanded` folders as they load. What is in
    /// `listing` shows at once.
    pub fn new(
        root: PathBuf,
        expanded: Vec<PathBuf>,
        options: ListOptions,
        open_click: settings::OpenClick,
        listing: Listing,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| TreeState::new(cx));
        // The widget expands and collapses folders itself; mirror that here
        // so rebuilds keep it, and load a folder the first time it opens.
        let tree_events = cx.subscribe(&state, |this, _, event: &TreeEvent, cx| match event {
            TreeEvent::Expanded(id) => {
                let dir = PathBuf::from(id.as_ref());
                if this.model.expand(dir.clone()) {
                    this.loading
                        .start(&dir, || format!("expand {}", dir.display()));
                    this.load_dir(dir, cx);
                }
                cx.emit(FileTreeEvent::ExpandedChanged);
            }
            TreeEvent::Collapsed(id) => {
                this.model.collapse(Path::new(id.as_ref()));
                cx.emit(FileTreeEvent::ExpandedChanged);
            }
        });

        let mut model = FileTreeModel::new(root.clone());
        model.set_options(options);
        model.expand_when_loaded(expanded);
        let mut this = Self {
            model,
            open_click,
            state,
            git: None,
            reveal: None,
            loads: HashMap::new(),
            listing,
            sync_due: false,
            last_sync: None,
            loading: perf::Pending::default(),
            shown: perf::Shown::default(),
            menu_open: Rc::default(),
            _tree_events: tree_events,
        };
        this.load_parent_rules(cx);
        this.load_dir(root, cx);
        this.finish_listing(cx);
        this
    }

    /// Applies the listing settings and click behavior. A change to what is
    /// listed re-reads every loaded folder; a click change only affects the
    /// next rows drawn.
    pub fn set_listing_options(
        &mut self,
        options: ListOptions,
        open_click: settings::OpenClick,
        cx: &mut Context<Self>,
    ) {
        self.open_click = open_click;
        if options != self.model.options() {
            self.model.set_options(options);
            self.reload_all(cx);
        }
        cx.notify();
    }

    /// Shows `status`'s marks on the rows, or none outside a repo.
    pub fn set_git_status(&mut self, status: Option<Arc<GitStatus>>, cx: &mut Context<Self>) {
        self.git = status;
        cx.notify();
    }

    /// The selected row's path, for tests.
    #[cfg(test)]
    pub fn selected(&self, cx: &App) -> Option<PathBuf> {
        let item = self.state.read(cx).selected_item()?;
        Some(PathBuf::from(item.id.as_ref()))
    }

    /// Whether the tree has a row for `path` (shown or in a closed folder
    /// it has loaded), for tests.
    #[cfg(test)]
    pub fn knows(&self, path: &Path) -> bool {
        self.model.id(path).is_some()
    }

    #[cfg(test)]
    pub fn git_status(&self) -> Option<&Arc<GitStatus>> {
        self.git.as_ref()
    }

    /// Opens the folders above `path` (loading them as needed) and selects
    /// its row, scrolled into view.
    pub fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // One separator throughout, as the tree's own paths have.
        let path: PathBuf = path.components().collect();
        let root = self.model.root().to_path_buf();
        let Some(folders) = path.strip_prefix(&root).ok().and_then(Path::parent) else {
            return;
        };
        let mut dir = root;
        let mut waiting = Vec::new();
        for part in folders.components() {
            dir.push(part);
            if self.model.id(&dir).is_some() {
                if self.model.expand(dir.clone()) {
                    self.load_dir(dir.clone(), cx);
                }
            } else {
                waiting.push(dir.clone());
            }
        }
        self.model.expand_when_loaded(waiting);
        self.reveal = Some(path);
        self.sync_tree(cx);
        cx.emit(FileTreeEvent::ExpandedChanged);
    }

    /// Close every expanded folder.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.model.collapse_all();
        self.sync_tree(cx);
        cx.emit(FileTreeEvent::ExpandedChanged);
    }

    /// The open folders that can be seen, parents first.
    pub fn expanded_dirs(&self) -> Vec<PathBuf> {
        self.model.expanded_dirs()
    }
}
