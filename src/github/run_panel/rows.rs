//! The run page's words and links: how something stands, how long it took,
//! how large it is, and the way to a file.

use std::path::PathBuf;
use std::time::SystemTime;

use forge::{RunConclusion, RunStatus};
use gpui_kit::MouseButton;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ElementId, SharedString};

use super::{RunEvent, RunPanel};
use crate::github::widgets::link;

/// A file link: a click splits the file into its own pane beside this tab,
/// a middle click (scroll click) opens it in a new tab in this pane.
pub(super) fn file_link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    path: PathBuf,
    line: Option<u32>,
    cx: &Context<RunPanel>,
) -> AnyElement {
    let tab_path = path.clone();
    link(
        id,
        Lucide::FileCode,
        label,
        cx.listener(move |_, _, _, cx| {
            cx.emit(RunEvent::OpenFileSplit(path.clone(), line));
        }),
    )
    .on_mouse_down(
        MouseButton::Middle,
        cx.listener(move |_, _, _, cx| {
            cx.stop_propagation();
            cx.emit(RunEvent::OpenFile(tab_path.clone(), line));
        }),
    )
    .into_any_element()
}

/// A status and conclusion in words: `success`, `running`, `queued`, ...
pub(crate) fn status_words(status: RunStatus, conclusion: Option<RunConclusion>) -> String {
    match (status, conclusion) {
        (RunStatus::Completed, Some(RunConclusion::TimedOut)) => "timed out".to_owned(),
        (RunStatus::Completed, Some(RunConclusion::ActionRequired)) => "action required".to_owned(),
        (RunStatus::Completed, Some(conclusion)) => format!("{conclusion:?}").to_lowercase(),
        (RunStatus::InProgress, _) => "running".to_owned(),
        (RunStatus::Queued, _) => "queued".to_owned(),
        (RunStatus::Waiting, _) => "waiting".to_owned(),
        _ => "unknown".to_owned(),
    }
}

/// How long from `start` to `end`: `42s`, `3m 05s`, `1h 02m`.
pub(crate) fn took(start: Option<SystemTime>, end: Option<SystemTime>) -> Option<String> {
    let seconds = end?.duration_since(start?).ok()?.as_secs();
    Some(match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
    })
}

/// A size: `812 B`, `14.2 KB`, `3.1 MB`.
pub(super) fn bytes(size: u64) -> String {
    const KB: f64 = 1024.;
    let size_f = size as f64;
    if size_f < KB {
        format!("{size} B")
    } else if size_f < KB * KB {
        format!("{:.1} KB", size_f / KB)
    } else if size_f < KB * KB * KB {
        format!("{:.1} MB", size_f / KB / KB)
    } else {
        format!("{:.1} GB", size_f / KB / KB / KB)
    }
}
