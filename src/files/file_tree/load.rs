//! Reading folders off the UI thread, and the disk changes that read them
//! again.

use std::path::{Path, PathBuf};

use files_core::file_tree;
use gpui_kit::prelude::*;

use super::{FileTree, SYNC_INTERVAL};
use crate::perf;

impl FileTree {
    /// Reads the `.gitignore` files above the root, which apply inside it
    /// too. The listing reads them itself; the model needs them to judge
    /// disk changes.
    pub(super) fn load_parent_rules(&mut self, cx: &mut Context<Self>) {
        let parents: Vec<PathBuf> = self
            .model
            .root()
            .ancestors()
            .skip(1)
            .map(Path::to_path_buf)
            .collect();
        let read = cx.background_spawn(async move {
            parents
                .into_iter()
                .filter_map(|dir| file_tree::read_ignore_file(&dir).map(|rules| (dir, rules)))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let rules = read.await;
            this.update(cx, |this, _| {
                for (dir, rules) in rules {
                    this.model.set_ignore(dir, Some(rules));
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn load_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if !self.model.start_load(&dir) {
            return;
        }
        let (sort, show_build_folders) = (self.sort, self.show_build_folders);
        let read = cx.background_spawn({
            let dir = dir.clone();
            async move {
                let started = std::time::Instant::now();
                let read = (
                    file_tree::read_ignore_file(&dir),
                    file_tree::read_dir_sorted_with(&dir, sort, show_build_folders),
                );
                perf::background(|| format!("list {}", dir.display()), started);
                read
            }
        });
        let task = cx.spawn({
            let dir = dir.clone();
            async move |this, cx| {
                let (rules, entries) = read.await;
                this.update(cx, |this, cx| {
                    this.loads.remove(&dir);
                    let changed = perf::span(
                        || format!("tree listed {}", dir.display()),
                        || {
                            this.model.set_ignore(dir.clone(), rules);
                            let changed = this.model.finish_load(dir.clone(), entries);
                            let pending = this.model.take_pending_children(&dir);
                            for child in &pending {
                                this.load_dir(child.clone(), cx);
                            }
                            // A folder read again after a change inside one
                            // of its files lists the same entries: nothing
                            // to redo.
                            changed || !pending.is_empty()
                        },
                    );
                    this.sync_due |= changed;
                    let synced = this.sync_due && this.sync_now_or_soon(cx);
                    this.loading.finish(&dir, synced.then_some(&this.shown));
                    if this.model.load_again(&dir) {
                        this.load_dir(dir, cx);
                    }
                })
                .ok();
            }
        });
        self.loads.insert(dir, task);
    }

    /// Rebuilds the rows if no other load is about to change them again, or
    /// if the last rebuild was a while ago. Says whether it rebuilt.
    fn sync_now_or_soon(&mut self, cx: &mut Context<Self>) -> bool {
        let quiet = self.loads.is_empty();
        let overdue = self
            .last_sync
            .is_none_or(|last| last.elapsed() >= SYNC_INTERVAL);
        if quiet || overdue {
            self.sync_tree(cx);
            return true;
        }
        false
    }

    /// Re-reads the loaded folders a batch of disk changes touches, and
    /// returns the changed paths the tree would show: hidden and ignored
    /// paths are left out.
    pub fn apply_disk_changes(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Vec<PathBuf> {
        let changes = self.model.disk_changes(paths);
        if changes.visible.is_empty() {
            return Vec::new();
        }
        // New rules can show or hide anything loaded, so read it all again;
        // each folder re-reads its own `.gitignore` as it loads.
        let reload = if changes.ignore_files.is_empty() {
            changes.reload
        } else {
            self.model.loaded_dirs()
        };
        for dir in reload {
            self.loading
                .start(&dir, || format!("disk change in {}", dir.display()));
            self.load_dir(dir, cx);
        }
        changes.visible
    }

    /// Reads every loaded folder again: the watcher may have missed
    /// changes. Each folder re-reads its own `.gitignore` as it loads.
    pub fn reload_all(&mut self, cx: &mut Context<Self>) {
        for dir in self.model.loaded_dirs() {
            self.loading
                .start(&dir, || format!("rescan of {}", dir.display()));
            self.load_dir(dir, cx);
        }
    }
}
