//! What the composer's drawer says of a switch: a staged one, and a handoff
//! that is running or waiting to be delivered.

use std::rc::Rc;

use super::*;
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
