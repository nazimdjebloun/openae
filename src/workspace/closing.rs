//! What closing the window ends, and asking about it first.
//!
//! Agents stop with the window, all of them: nothing goes on that the user
//! can't see. The app itself waits for that before it quits (`app.rs`).

use gpui_kit::prelude::*;
use gpui_kit::{App, Window};

use crate::chat::pool;
use crate::chat::store::HarnessKind;
use crate::{terminals, windows};

use super::Workspace;

/// Everything that closing the window ends.
#[derive(Default)]
struct Stakes {
    /// Agents at work in the window's project.
    here: Vec<HarnessKind>,
    /// Agents at work in projects no window shows, when they end too.
    elsewhere: Vec<HarnessKind>,
    /// Tabs that hold something.
    unsaved: usize,
    /// A program runs in the terminal of a folder that isn't on show.
    terminal_elsewhere: bool,
    /// An agent is being updated.
    updating: bool,
}

impl Stakes {
    /// What to tell the user, or `None` when nothing is lost.
    fn warning(&self) -> Option<String> {
        let mut lost = Vec::new();
        if self.updating {
            lost.push(
                "An agent is being updated. Closing openAE now can leave the update half done."
                    .to_owned(),
            );
        }
        lost.extend(still_working(&self.here, ""));
        lost.extend(still_working(&self.elsewhere, " in another project"));
        if self.unsaved > 0 {
            lost.push(
                "Some tabs hold something unsent, unsaved or still running. It will be lost."
                    .to_owned(),
            );
        }
        if self.terminal_elsewhere {
            lost.push(
                "A program is still running in another folder's terminal. Closing stops it."
                    .to_owned(),
            );
        }
        (!lost.is_empty()).then(|| lost.join(" "))
    }
}

/// Which of `agents` closing stops, each named once.
fn still_working(agents: &[HarnessKind], place: &str) -> Option<String> {
    let names: Vec<&str> = HarnessKind::ALL
        .into_iter()
        .filter(|kind| agents.contains(kind))
        .map(HarnessKind::label)
        .collect();
    let (last, others) = names.split_last()?;
    Some(if others.is_empty() {
        format!("{last} is still working{place}. Closing stops it.")
    } else {
        let others = others.join(", ");
        format!("{others} and {last} are still working{place}. Closing stops them.")
    })
}

impl Workspace {
    /// Whether the window can close now. When that would lose something it
    /// can't yet: the user is asked, and the window closes if they agree.
    pub(super) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closing {
            return true;
        }
        let Some(warning) = self.stakes(window, cx).warning() else {
            return true;
        };
        let this = cx.weak_entity();
        crate::ui::confirm(
            window,
            cx,
            "Close this window?",
            warning,
            "Close window",
            true,
            move |window, cx| {
                this.update(cx, |this, _| this.closing = true).ok();
                window.remove_window();
            },
        );
        false
    }

    fn stakes(&self, window: &Window, cx: &App) -> Stakes {
        let mut stakes = Stakes {
            unsaved: self.unsaved_tabs(cx) + self.kept_tabs(),
            ..Stakes::default()
        };
        // What runs in the project goes on in another window on it.
        let here = window.window_handle().window_id();
        let goes_on = self
            .project_id
            .as_ref()
            .is_some_and(|id| windows::window_showing(id, Some(here), cx).is_some());
        if goes_on {
            return stakes;
        }
        stakes.here = self.chats.read(cx).working_agents();
        let mine = self
            .project_id
            .as_ref()
            .map_or_else(Vec::new, |id| self.projects.read(cx).folders_of(id));
        // openAE ends with its last window, and what other projects run
        // with it.
        if windows::only_one(cx) {
            stakes.elsewhere = pool::working_agents(cx);
            stakes.updating = self.updates.read(cx).installing();
        }
        let ends = |folder: &std::path::Path| {
            folder != self.root && (windows::only_one(cx) || mine.iter().any(|root| root == folder))
        };
        stakes.terminal_elsewhere = terminals::list::busy_in(ends, cx) > 0;
        stakes
    }
}
