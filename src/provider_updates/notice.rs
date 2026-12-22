//! How each update ended, said in the window on show.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, Window};

use super::{Finished, Note};

/// Says how an update ended, unless the user is in another of openAE's
/// windows, which shows it or says it itself.
pub(crate) fn outcome(finished: &Finished, window: &mut Window, cx: &mut App) {
    let here = window.window_handle().window_id();
    if cx
        .active_window()
        .is_some_and(|active| active.window_id() != here)
    {
        return;
    }
    let name = finished.kind.label();
    let note = match &finished.note {
        Note::Good(words) => Notification::success(words.clone()).title(name),
        Note::Bad(words) => Notification::error(words.clone())
            .title(name)
            .autohide(false),
    };
    window.push_notification(note, cx);
}
