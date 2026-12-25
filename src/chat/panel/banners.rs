//! What the composer's drawer says of a switch: a staged one, and a handoff
//! that is running or waiting to be delivered; and of the chat's folder.

use std::rc::Rc;

use super::*;
use crate::chat::store::Making;
use crate::chat::ui::place::{self, OnPlace, PlaceAction};
use crate::chat::ui::switching::{self, OnSwitch, SwitchAction};

impl ChatPanel {
    /// The staged provider/model choice for the next message, with an Undo
    /// action that reverts it before anything runs.
    pub(super) fn staged_banner(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        switching::staged(
            snapshot.harness,
            snapshot.pending_provider,
            snapshot
                .pending_model
                .as_ref()
                .map(|model| model.name.as_str()),
            &Self::on_switch(cx),
        )
    }

    /// How the switch under way stands.
    pub(super) fn handoff_banner(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        switching::card(
            snapshot.handoff.as_ref()?,
            snapshot.summary_writer,
            self.handoff_error_expanded,
            &Self::on_switch(cx),
        )
    }

    /// The pick of a folder, until the first message is sent.
    pub(super) fn place_choice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let choice = self
            .store
            .read(cx)
            .place_choice(&self.conversation_id, cx)?;
        Some(place::choice(&choice, &Self::on_place(cx)))
    }

    /// A worktree being made for the chat, or that its folder is gone.
    pub(super) fn place_banner(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let on = Self::on_place(cx);
        let store = self.store.read(cx);
        match store.making(&self.conversation_id) {
            Some(Making::Worktree { slow: false }) => return None,
            Some(making) => return Some(place::making(making, &on)),
            None => {}
        }
        // Moving out of it is under way, or failed and says so itself.
        let moving = snapshot.handoff.as_ref().is_some_and(|handoff| {
            matches!(
                handoff.state,
                HandoffState::Preparing | HandoffState::Failed
            )
        });
        let lost = store.lost(&self.conversation_id, cx).filter(|_| !moving)?;
        Some(place::lost(&lost, &on))
    }

    fn on_place(cx: &mut Context<Self>) -> OnPlace {
        let panel = cx.weak_entity();
        Rc::new(move |action, window, cx| {
            panel
                .update(cx, |this, cx| {
                    // The next thing is to write, wherever it goes.
                    this.focus_composer(window, cx);
                    let id = this.conversation_id.clone();
                    this.store.update(cx, |store, cx| match action {
                        PlaceAction::Pick { new_worktree } => {
                            store.want_worktree(&id, new_worktree, cx);
                        }
                        PlaceAction::Folder(checkout) => store.work_in(&id, checkout, cx),
                        PlaceAction::SkipSetup => store.skip_setup(&id, cx),
                        PlaceAction::GoOn(way) => {
                            store.go_on_in(&id, way, None, cx);
                        }
                    });
                })
                .ok();
        })
    }

    fn on_switch(cx: &mut Context<Self>) -> OnSwitch {
        let panel = cx.weak_entity();
        Rc::new(move |action, cx| {
            panel.update(cx, |this, cx| this.act(action, cx)).ok();
        })
    }

    fn act(&mut self, action: SwitchAction, cx: &mut Context<Self>) {
        if action == SwitchAction::Details {
            self.handoff_error_expanded = !self.handoff_error_expanded;
            cx.notify();
            return;
        }
        let id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| match action {
            SwitchAction::Undo => store.clear_pending_switch(&id, cx),
            SwitchAction::Skip => store.skip_summary(&id, cx),
            SwitchAction::Cancel => store.cancel_handoff(&id, cx),
            SwitchAction::Retry => store.retry_handoff(&id, cx),
            SwitchAction::Dismiss => store.dismiss_handoff(&id, cx),
            SwitchAction::Details => {}
        });
    }
}
