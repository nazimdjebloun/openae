//! What is typed in a chat's composer and not sent yet, by conversation.
//!
//! Kept for the whole app rather than in the tab, so closing the tab or
//! switching project and coming back finds the message where it was left.

use std::collections::HashMap;

use gpui_kit::{App, Global};

use super::panel::Attached;

/// An unsent message.
#[derive(Clone, Default)]
pub(super) struct Draft {
    pub(super) text: String,
    pub(super) attachments: Vec<Attached>,
}

#[derive(Default)]
struct Drafts(HashMap<String, Draft>);

impl Global for Drafts {}

/// The draft left in `conversation_id`, if there is one.
pub(super) fn get(conversation_id: &str, cx: &App) -> Option<Draft> {
    cx.try_global::<Drafts>()?.0.get(conversation_id).cloned()
}

/// Remembers `draft`, or forgets the conversation's when it is empty.
pub(super) fn keep(conversation_id: &str, draft: Draft, cx: &mut App) {
    let drafts = &mut cx.default_global::<Drafts>().0;
    if draft.text.trim().is_empty() && draft.attachments.is_empty() {
        drafts.remove(conversation_id);
    } else {
        drafts.insert(conversation_id.to_owned(), draft);
    }
}

/// Puts back a message that could not be sent, unless something new was
/// typed since.
pub(super) fn give_back(conversation_id: &str, text: &str, cx: &mut App) {
    let drafts = &mut cx.default_global::<Drafts>().0;
    let draft = drafts.entry(conversation_id.to_owned()).or_default();
    if draft.text.trim().is_empty() {
        draft.text = text.to_owned();
    }
}
