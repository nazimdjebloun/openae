//! Open documents: one per path, shared by every tab that shows it, and
//! dropped when the last of those tabs closes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::file_content::{Decoded, LineEnding, LoadError, TextEncoding};

/// Names one open document. Ids are never reused within a store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentId(u64);

/// Where a document's contents are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentState {
    /// The first load hasn't finished.
    Loading,
    /// The text is loaded.
    Ready {
        /// The text, with `\n` line endings.
        text: Arc<str>,
        /// How the file was encoded.
        encoding: TextEncoding,
        /// The line ending the file mostly used.
        line_ending: LineEnding,
        /// Bumped by every finished load, starting at 1.
        version: u64,
    },
    /// The last load failed; the message is shown in place of the text.
    Failed(String),
}

/// One open document.
#[derive(Clone, Debug)]
pub struct Document {
    path: PathBuf,
    state: DocumentState,
    tabs: usize,
    /// Finished loads, kept across failures so `Ready::version` only grows.
    loads: u64,
}

impl Document {
    /// The document's absolute path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The document's contents, or why there are none.
    pub fn state(&self) -> &DocumentState {
        &self.state
    }

    /// How many tabs have the document open.
    pub fn tabs(&self) -> usize {
        self.tabs
    }

    /// How many loads have finished, failed ones included.
    pub fn loads(&self) -> u64 {
        self.loads
    }
}

/// Every open document, keyed by id and by normalized path.
#[derive(Debug, Default)]
pub struct DocumentStore {
    next_id: u64,
    documents: HashMap<DocumentId, Document>,
    ids: HashMap<PathBuf, DocumentId>,
}

/// Makes a path absolute without touching the disk, so the same file always
/// maps to the same key. `canonicalize` is avoided: on Windows it adds `\\?\`.
pub fn normalize(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

impl DocumentStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens `path` for one more tab. Returns its id, and whether it is new and
    /// so needs loading.
    pub fn open(&mut self, path: &Path) -> (DocumentId, bool) {
        let path = normalize(path);
        if let Some(&id) = self.ids.get(&path) {
            let document = self.documents.get_mut(&id).expect("indexed ids are live");
            document.tabs += 1;
            return (id, false);
        }
        let id = DocumentId(self.next_id);
        self.next_id += 1;
        self.ids.insert(path.clone(), id);
        self.documents.insert(
            id,
            Document {
                path,
                state: DocumentState::Loading,
                tabs: 1,
                loads: 0,
            },
        );
        (id, true)
    }

    /// Stores the result of loading `id`. Returns false if the document was
    /// released while it loaded.
    pub fn finish_load(&mut self, id: DocumentId, result: Result<Decoded, LoadError>) -> bool {
        let Some(document) = self.documents.get_mut(&id) else {
            return false;
        };
        document.loads += 1;
        document.state = match result {
            Ok(decoded) => DocumentState::Ready {
                text: decoded.text.into(),
                encoding: decoded.encoding,
                line_ending: decoded.line_ending,
                version: document.loads,
            },
            Err(err) => DocumentState::Failed(err.to_string()),
        };
        true
    }

    /// One tab showing `id` closed. Returns true if that was the last one and
    /// the document is gone.
    pub fn release(&mut self, id: DocumentId) -> bool {
        let Some(document) = self.documents.get_mut(&id) else {
            return false;
        };
        document.tabs -= 1;
        if document.tabs > 0 {
            return false;
        }
        if let Some(document) = self.documents.remove(&id) {
            self.ids.remove(&document.path);
        }
        true
    }

    /// The open document for `path`, if any.
    pub fn id_for_path(&self, path: &Path) -> Option<DocumentId> {
        self.ids.get(&normalize(path)).copied()
    }

    /// The open documents at or under `paths`, each once, for reloading
    /// after disk changes. A folder counts for every document inside it: a
    /// renamed or deleted folder reports only its own path.
    pub fn ids_for_paths(&self, paths: &[PathBuf]) -> Vec<DocumentId> {
        let paths: Vec<PathBuf> = paths.iter().map(|path| normalize(path)).collect();
        let mut ids: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, document)| paths.iter().any(|path| document.path.starts_with(path)))
            .map(|(id, _)| *id)
            .collect();
        ids.sort();
        ids
    }

    /// The document `id`, if it is still open.
    pub fn get(&self, id: DocumentId) -> Option<&Document> {
        self.documents.get(&id)
    }

    /// How many documents are open.
    pub fn len(&self) -> usize {
        self.documents.len()
    }

    /// Whether no document is open.
    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    /// Every open document, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (DocumentId, &Document)> {
        self.documents.iter().map(|(&id, document)| (id, document))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn decoded(text: &str) -> Decoded {
        Decoded {
            text: text.to_owned(),
            encoding: TextEncoding::Utf8,
            line_ending: LineEnding::Lf,
        }
    }

    #[test]
    fn one_document_per_path() {
        let mut store = DocumentStore::new();
        let (a, new_a) = store.open(Path::new("src/main.rs"));
        let (b, new_b) = store.open(&normalize(Path::new("src/main.rs")));
        assert!(new_a);
        assert!(!new_b);
        assert_eq!(a, b);
        assert_eq!(store.get(a).unwrap().tabs(), 2);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn released_with_last_tab() {
        let mut store = DocumentStore::new();
        let (id, _) = store.open(Path::new("a.txt"));
        store.open(Path::new("a.txt"));
        assert!(!store.release(id));
        assert_eq!(store.len(), 1);
        assert!(store.release(id));
        assert!(store.is_empty());
        assert_eq!(store.id_for_path(Path::new("a.txt")), None);
        // Reopening makes a fresh document with a fresh id.
        let (again, needs_load) = store.open(Path::new("a.txt"));
        assert!(needs_load);
        assert_ne!(again, id);
    }

    #[test]
    fn loads_bump_the_version() {
        let mut store = DocumentStore::new();
        let (id, _) = store.open(Path::new("a.txt"));
        assert_eq!(store.get(id).unwrap().state(), &DocumentState::Loading);
        assert!(store.finish_load(id, Ok(decoded("one"))));
        assert!(store.finish_load(id, Err(LoadError::Binary)));
        assert_eq!(
            store.get(id).unwrap().state(),
            &DocumentState::Failed("Binary file — no preview".into())
        );
        assert!(store.finish_load(id, Ok(decoded("three"))));
        let DocumentState::Ready { text, version, .. } = store.get(id).unwrap().state() else {
            panic!("expected Ready");
        };
        assert_eq!(&**text, "three");
        assert_eq!(*version, 3);
    }

    #[test]
    fn late_load_after_release_is_dropped() {
        let mut store = DocumentStore::new();
        let (id, _) = store.open(Path::new("a.txt"));
        store.release(id);
        assert!(!store.finish_load(id, Ok(decoded("x"))));
        assert!(store.is_empty());
    }

    #[test]
    fn ids_for_paths_skips_closed_files() {
        let mut store = DocumentStore::new();
        let (a, _) = store.open(Path::new("a.txt"));
        let (b, _) = store.open(Path::new("b.txt"));
        let ids = store.ids_for_paths(&[
            PathBuf::from("b.txt"),
            PathBuf::from("c.txt"),
            normalize(Path::new("a.txt")),
            PathBuf::from("b.txt"),
        ]);
        assert_eq!(ids, vec![a, b], "each once, in id order");
    }

    #[test]
    fn ids_for_paths_includes_documents_in_a_changed_folder() {
        let mut store = DocumentStore::new();
        let (inner, _) = store.open(Path::new("dir/inner.txt"));
        let (deep, _) = store.open(Path::new("dir/sub/deep.txt"));
        store.open(Path::new("dirt.txt"));
        assert_eq!(
            store.ids_for_paths(&[PathBuf::from("dir")]),
            vec![inner, deep]
        );
    }

    #[derive(Clone, Debug)]
    enum Op {
        Open(usize),
        Release(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0..4usize).prop_map(Op::Open),
            (0..4usize).prop_map(Op::Release)
        ]
    }

    proptest! {
        #[test]
        fn live_ids_have_tabs_and_one_path(ops in proptest::collection::vec(op(), 0..64)) {
            let paths = ["a.rs", "b.rs", "dir/c.rs", "dir/../a.rs"].map(PathBuf::from);
            let mut store = DocumentStore::new();
            // Tabs the test believes are open per path slot.
            let mut opened: Vec<Vec<DocumentId>> = vec![Vec::new(); paths.len()];
            for op in ops {
                match op {
                    Op::Open(ix) => opened[ix].push(store.open(&paths[ix]).0),
                    Op::Release(ix) => {
                        if let Some(id) = opened[ix].pop() {
                            store.release(id);
                        }
                    }
                }
            }
            let mut paths_seen = std::collections::HashSet::new();
            for (id, document) in store.iter() {
                prop_assert!(document.tabs() >= 1);
                prop_assert_eq!(store.id_for_path(document.path()), Some(id));
                prop_assert!(paths_seen.insert(document.path().to_path_buf()));
            }
            let held: usize = opened.iter().map(Vec::len).sum();
            let counted: usize = store.iter().map(|(_, document)| document.tabs()).sum();
            prop_assert_eq!(held, counted);
        }
    }
}
