//! A picture's diff: both versions beside each other, or the only one there
//! is when it was added or deleted. Zooming or moving one does the same to
//! the other.

use std::path::Path;
use std::sync::Arc;

use files_core::file_content::{self, LoadError};
use git::read_file_bytes;
use gpui_kit::component::dock::PanelEvent;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, SharedString, Window, div};

use super::{DiffPanel, Shown};
use crate::editor::preview::Kind;
use crate::ui::pictures::{MAX_FILE, Moved, PictureStage};
use crate::ui::{self, color, space, text};

/// The pictures on show; `None` for a version that has no such file.
#[derive(Default)]
pub(super) struct Pictures {
    old: Option<Face>,
    new: Option<Face>,
}

/// One version of the picture.
enum Face {
    Picture {
        stage: Entity<PictureStage>,
        /// Its file, to tell whether another read found the same.
        bytes: Arc<Vec<u8>>,
    },
    /// Why it can't be shown.
    Note(SharedString),
}

impl Face {
    fn stage(&self) -> Option<&Entity<PictureStage>> {
        match self {
            Self::Picture { stage, .. } => Some(stage),
            Self::Note(_) => None,
        }
    }

    fn bytes(&self) -> Option<Arc<Vec<u8>>> {
        match self {
            Self::Picture { bytes, .. } => Some(bytes.clone()),
            Self::Note(_) => None,
        }
    }
}

/// A version as it was read: `Ok(None)` when it has no such file.
type Version = Result<Option<Arc<Vec<u8>>>, SharedString>;

/// `read`, as the bytes there `were` if it found the same.
fn version(read: Result<Option<Vec<u8>>, LoadError>, were: Option<Arc<Vec<u8>>>) -> Version {
    match read {
        Ok(bytes) => Ok(bytes.map(|bytes| match were {
            Some(were) if *were == bytes => were,
            _ => Arc::new(bytes),
        })),
        Err(err) => Err(err.to_string().into()),
    }
}

fn on_disk(path: &Path) -> Result<Option<Vec<u8>>, LoadError> {
    match file_content::load_bytes(path, MAX_FILE) {
        Err(LoadError::Deleted) => Ok(None),
        read => read.map(Some),
    }
}

impl DiffPanel {
    /// The file is a picture written as text, which can be compared as
    /// either.
    pub(super) fn has_two_faces(&self) -> bool {
        Kind::of(&self.path) == Some(Kind::Drawing)
    }

    /// Whether the pictures are on show, for a file that also has lines.
    pub(super) fn is_pictured(&self) -> bool {
        self.pictured
    }

    /// Compares the pictures, or the lines, when the file has both.
    pub fn show_pictures(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.pictured == on || !self.has_two_faces() {
            return;
        }
        self.pictured = on;
        // What is on show stays until the other face is read.
        self.patch_build = None;
        self.patch = None;
        self.read_git(cx);
        cx.emit(PanelEvent::LayoutChanged);
        cx.notify();
    }

    /// Turns between the pictures and the lines.
    pub fn toggle_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.contains_focused(window, cx);
        self.show_pictures(!self.pictured, cx);
        if focused {
            // What had the keyboard is about to go.
            window.focus(&self.focus, cx);
        }
    }

    /// Reads both versions of the picture, then shows them.
    pub(super) fn read_pictures(&mut self, cx: &mut Context<Self>) {
        let (path, source) = (self.path.clone(), self.source);
        let old_path = self.old_path.clone().unwrap_or_else(|| path.clone());
        let were = [&self.pictures.old, &self.pictures.new]
            .map(|face| face.as_ref().and_then(Face::bytes));
        let read = cx.background_spawn(async move {
            let [old_was, new_was] = were;
            let old = source.old_version().map_or(Ok(None), |version| {
                read_file_bytes(&old_path, version, MAX_FILE)
            });
            let new = match source.new_version() {
                Some(version) => read_file_bytes(&path, version, MAX_FILE),
                None => on_disk(&path),
            };
            let same = matches!((&old, &new), (Ok(old), Ok(new)) if old == new);
            (version(old, old_was), version(new, new_was), same)
        });
        self.git_read = Some(cx.spawn(async move |this, cx| {
            let (old, new, same) = read.await;
            this.update(cx, |this, cx| {
                this.counts = None;
                if same {
                    return this.show(Shown::NoChanges, None, cx);
                }
                let were = std::mem::take(&mut this.pictures);
                this.pictures = Pictures {
                    old: Self::face(were.old, old, cx),
                    new: Self::face(were.new, new, cx),
                };
                this.show(Shown::Pictures, None, cx);
            })
            .ok();
        }));
    }

    /// What shows `version`: the stage there `was`, which keeps its zoom, or
    /// a new one.
    fn face(was: Option<Face>, version: Version, cx: &mut Context<Self>) -> Option<Face> {
        let bytes = match version {
            Ok(bytes) => bytes?,
            Err(note) => return Some(Face::Note(note)),
        };
        let stage = match was {
            Some(Face::Picture { stage, bytes: were }) => {
                if !Arc::ptr_eq(&were, &bytes) {
                    stage.update(cx, |stage, cx| stage.set_bytes(bytes.clone(), cx));
                }
                stage
            }
            _ => {
                let stage = cx.new(|cx| PictureStage::of_bytes(bytes.clone(), cx));
                // The bars show its size and zoom.
                cx.observe(&stage, |_, _, cx| cx.notify()).detach();
                cx.subscribe(&stage, |this, stage, moved: &Moved, cx| {
                    for other in this.stages() {
                        if other != stage {
                            other.update(cx, |other, cx| other.follow(*moved, cx));
                        }
                    }
                })
                .detach();
                stage
            }
        };
        Some(Face::Picture { stage, bytes })
    }

    /// The pictures that can be shown, the new one first.
    fn stages(&self) -> Vec<Entity<PictureStage>> {
        [&self.pictures.new, &self.pictures.old]
            .into_iter()
            .filter_map(|face| face.as_ref()?.stage().cloned())
            .collect()
    }

    /// The buttons that zoom both pictures.
    pub(super) fn picture_controls(&self, window: &Window, cx: &App) -> Vec<AnyElement> {
        self.stages()
            .iter()
            .map(|stage| PictureStage::controls(stage, window, cx))
            .find(|controls| !controls.is_empty())
            .unwrap_or_default()
    }

    /// The pictures, each under the version it is.
    pub(super) fn picture_body(&self, cx: &App) -> AnyElement {
        let (old_name, new_name) = self.source.sides();
        let columns = match (&self.pictures.old, &self.pictures.new) {
            (Some(old), Some(new)) => vec![column(old_name, old, cx), column(new_name, new, cx)],
            (Some(old), None) => vec![column("Deleted".into(), old, cx)],
            (None, Some(new)) => vec![column("Added".into(), new, cx)],
            (None, None) => Vec::new(),
        };
        h_flex()
            .size_full()
            .items_stretch()
            .children(columns.into_iter().enumerate().map(|(ix, column)| {
                column.when(ix > 0, |column| {
                    column.border_l_1().border_color(color::border_subtle())
                })
            }))
            .into_any_element()
    }
}

/// One version: its name, its size, and the picture.
fn column(name: SharedString, face: &Face, cx: &App) -> gpui_kit::Div {
    let about = face.stage().and_then(|stage| stage.read(cx).about());
    let body = match face {
        Face::Picture { stage, .. } => stage.clone().into_any_element(),
        Face::Note(note) => ui::note(note.clone()).into_any_element(),
    };
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(
            h_flex()
                .flex_shrink_0()
                .px(space::s3())
                .py(space::s1())
                .gap(space::s2())
                .border_b_1()
                .border_color(color::border_subtle())
                .text_size(text::xs())
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color::text_secondary())
                        .child(name),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(color::text_tertiary())
                        .children(about),
                ),
        )
        .child(div().flex_1().min_h_0().child(body))
}
