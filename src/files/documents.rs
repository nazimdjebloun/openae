//! The app's open documents: wraps [`DocumentStore`], runs loads on the
//! background executor, and tells views when a document changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use files_core::documents::{Document, DocumentId, DocumentStore};
use files_core::file_content::{self, MAX_PREVIEW_BYTES};
use gpui_kit::prelude::*;
use gpui_kit::{EventEmitter, Task};

use crate::perf;

/// Something about an open document changed; views showing it should redraw.
pub enum DocumentEvent {
    /// A load finished, so the state or text is new.
    Changed(DocumentId),
    /// These files changed on disk, open or not: a preview may show more than
    /// its own. `None` when any may have.
    OnDisk(Option<Arc<[PathBuf]>>),
}

impl DocumentEvent {
    /// Whether a file for which `shown` is true may have changed on disk.
    pub fn on_disk(&self, shown: impl Fn(&Path) -> bool) -> bool {
        match self {
            Self::Changed(_) => false,
            Self::OnDisk(None) => true,
            Self::OnDisk(Some(paths)) => paths.iter().any(|path| shown(path)),
        }
    }
}

/// Every open document, shared by all tabs.
#[derive(Default)]
pub struct Documents {
    store: DocumentStore,
    /// The newest load of each document. Replacing one cancels the older load.
    loads: HashMap<DocumentId, Task<()>>,
}

impl EventEmitter<DocumentEvent> for Documents {}

impl Documents {
    /// No documents open.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens `path` for one more tab, loading it if it wasn't open yet.
    pub fn open(&mut self, path: &Path, cx: &mut Context<Self>) -> DocumentId {
        let (id, needs_load) = self.store.open(path);
        if needs_load {
            self.load(id, cx);
        }
        id
    }

    /// One tab showing `id` closed.
    pub fn release(&mut self, id: DocumentId) {
        if self.store.release(id) {
            self.loads.remove(&id);
        }
    }

    /// The open document for `path`, if any.
    pub fn id_for_path(&self, path: &Path) -> Option<DocumentId> {
        self.store.id_for_path(path)
    }

    /// The document `id`, if it is still open.
    pub fn document(&self, id: DocumentId) -> Option<&Document> {
        self.store.get(id)
    }

    /// Reloads the open documents among `paths`.
    pub fn reload_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for id in self.store.ids_for_paths(paths) {
            self.load(id, cx);
        }
        cx.emit(DocumentEvent::OnDisk(Some(paths.into())));
    }

    /// Reloads every open document.
    pub fn reload_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<DocumentId> = self.store.iter().map(|(id, _)| id).collect();
        for id in ids {
            self.load(id, cx);
        }
        cx.emit(DocumentEvent::OnDisk(None));
    }

    fn load(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(path) = self.store.get(id).map(|doc| doc.path().to_path_buf()) else {
            return;
        };
        let read = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let result = file_content::load_text(&path, MAX_PREVIEW_BYTES);
            perf::background(|| format!("load {}", path.display()), started);
            result
        });
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                if this.store.finish_load(id, result) {
                    cx.emit(DocumentEvent::Changed(id));
                }
            })
            .ok();
        });
        self.loads.insert(id, task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_disk_events_match_the_files_a_view_shows() {
        let a = PathBuf::from("/p/a.txt");
        let b = PathBuf::from("/p/b.txt");
        let changed = DocumentEvent::OnDisk(Some(vec![a.clone(), b.clone()].into()));
        assert!(changed.on_disk(|path| path == b.as_path()));
        assert!(!changed.on_disk(|path| path == Path::new("/p/other.txt")));

        let all = DocumentEvent::OnDisk(None);
        assert!(all.on_disk(|_| false));

        let empty = DocumentEvent::OnDisk(Some(Vec::new().into()));
        assert!(!empty.on_disk(|_| true));
    }
}
