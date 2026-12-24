//! What the composer's drawer says of a switch: a staged one, and a handoff
//! that is running or waiting to be delivered; and of the chat's folder.

use std::rc::Rc;

use super::*;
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
        let choice = self.store.read(cx).place_choice(&self.conversation_id)?;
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
        if let Some(making) = store.making(&self.conversation_id) {
            return Some(place::making(making, &on));
        }
        // Moving out of it is under way, or failed and says so itself.
        let moving = snapshot.handoff.as_ref().is_some_and(|handoff| {
            matches!(
                handoff.state,
                HandoffState::Preparing | HandoffState::Failed
            )
        });
        let lost = store
            .lost_folder(&self.conversation_id)
            .filter(|_| !moving)?;
        Some(place::lost(&lost, store.can_have_worktrees(), &on))
    }

    fn on_place(cx: &mut Context<Self>) -> OnPlace {
        let panel = cx.weak_entity();
        Rc::new(move |action, cx| {
            panel
                .update(cx, |this, cx| {
                    let id = this.conversation_id.clone();
                    this.store.update(cx, |store, cx| match action {
                        PlaceAction::Pick { new_worktree } => {
                            store.want_worktree(&id, new_worktree, cx);
                        }
                        PlaceAction::SkipSetup => store.skip_setup(&id, cx),
                        PlaceAction::GoOn { new_worktree } => {
                            store.go_on_in(&id, new_worktree, cx);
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
