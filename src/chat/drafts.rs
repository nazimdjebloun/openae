//! What is typed in a chat's composer and not sent yet, by conversation.
//!
//! Kept for the whole app rather than in the tab, so closing the tab or
//! switching project and coming back finds the message where it was left.
//! It is stored with the conversation as well, a moment after the last key,
//! so it is still there after a restart. Attached tabs are not: a terminal
//! or a page is gone by then. Linked chats are, by their links.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, Global, Task};
use host::log::LogErr as _;
use sessions::DraftRecord;

use super::panel::{Attached, settle};
use super::store::Database;
use super::unsent_projects;
use crate::agent_tools::TabLink;
use crate::when;

/// How long after a change it is stored, with what else is typed meanwhile.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// How much of the text names a draft.
const LABEL_CHARS: usize = 48;

/// An unsent message.
#[derive(Clone, Default)]
pub(super) struct Draft {
    pub(super) text: String,
    pub(super) attachments: Vec<Attached>,
}

impl Draft {
    /// Just words, with nothing attached.
    pub(super) fn of(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            attachments: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.attachments.is_empty()
    }

    /// Its first words, or what is attached when there are none.
    pub(super) fn label(&self) -> String {
        let line = self
            .text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty());
        match line {
            Some(line) => line.chars().take(LABEL_CHARS).collect(),
            None => {
                let names: Vec<&str> = self.attachments.iter().map(Attached::name).collect();
                names.join(", ")
            }
        }
    }

    fn record(&self, conversation_id: &str) -> DraftRecord {
        let files: Vec<_> = self
            .attachments
            .iter()
            // One that is still being written has no file to name yet.
            .filter(|attached| !attached.is_saving())
            .filter_map(|attached| {
                let chat = attached.chat_link().map(ToString::to_string);
                let file = || Some(attached.file()?.to_string_lossy().into_owned());
                chat.or_else(file)
            })
            .collect();
        DraftRecord {
            conversation_id: conversation_id.to_owned(),
            text: self.text.clone(),
            files_json: serde_json::to_string(&files).unwrap_or_else(|_| "[]".to_owned()),
        }
    }

    fn from_record(record: &DraftRecord) -> Self {
        let files: Vec<String> = serde_json::from_str(&record.files_json)
            .log_err("chat", "read a draft's attachments")
            .unwrap_or_default();
        Self {
            text: record.text.clone(),
            attachments: files
                .into_iter()
                .map(|file| match TabLink::read_all(&file).pop() {
                    Some(link @ TabLink::Chat { .. }) => Attached::unread_chat(link),
                    _ => Attached::named(PathBuf::from(file)),
                })
                .collect(),
        }
    }
}

#[derive(Default)]
struct Drafts {
    kept: HashMap<String, Draft>,
    /// Messages that were sent but still wait: for a provider to connect, or
    /// for the summary of a switch. They are stored as drafts until they are
    /// part of their conversation, and don't show in the composer.
    waiting: HashMap<String, String>,
    /// The projects whose stored drafts were read. From then on what is here
    /// is newer than what is stored.
    loaded: HashSet<String>,
    /// The conversations whose draft changed since it was stored, and where
    /// that goes.
    unsaved: HashMap<String, Database>,
    saving: Option<Task<()>>,
}

impl Global for Drafts {}

/// Reads what was left unsent in `project`, the first time it opens.
pub(super) fn load(project: &str, db: &Database, cx: &mut App) {
    let drafts = cx.default_global::<Drafts>();
    if !drafts.loaded.insert(project.to_owned()) {
        return;
    }
    for record in db.first_drafts(project) {
        let draft = Draft::from_record(&record);
        if !draft.is_empty() {
            drafts.kept.entry(record.conversation_id).or_insert(draft);
        }
    }
}

/// The draft left in `conversation_id`, if there is one.
pub(super) fn get<'a>(conversation_id: &str, cx: &'a App) -> Option<&'a Draft> {
    cx.try_global::<Drafts>()?.kept.get(conversation_id)
}

/// What an edit did to a draft, for the places that show there is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edited {
    /// It goes by the same name.
    Inside,
    /// It goes by another name.
    Renamed,
    /// There was none before, or there is none now.
    CameOrWent,
}

/// Remembers `draft`, or forgets the conversation's when it is empty.
pub(super) fn keep(conversation_id: &str, draft: Draft, db: &Database, cx: &mut App) -> Edited {
    let kept = &mut cx.default_global::<Drafts>().kept;
    let label = (!draft.is_empty()).then(|| draft.label());
    let before = if label.is_some() {
        kept.insert(conversation_id.to_owned(), draft)
    } else {
        kept.remove(conversation_id)
    };
    if before.is_none() && label.is_none() {
        return Edited::Inside;
    }
    save_soon(conversation_id, db, cx);
    match (before.map(|before| before.label()), label) {
        (Some(before), Some(label)) if before == label => Edited::Inside,
        (Some(_), Some(_)) => Edited::Renamed,
        _ => Edited::CameOrWent,
    }
}

/// A picture pasted into the draft of a closed tab is a file now, or
/// couldn't become one. See [`settle`].
pub(super) fn picture_saved(
    conversation_id: &str,
    path: &Path,
    saved: Option<Attached>,
    db: &Database,
    cx: &mut App,
) {
    let Some(mut draft) = get(conversation_id, cx).cloned() else {
        return;
    };
    if settle(&mut draft.attachments, path, saved.as_ref()) {
        keep(conversation_id, draft, db, cx);
    }
}

/// Takes a draft out, with its conversation: nothing of it is stored any
/// more.
pub(super) fn take(conversation_id: &str, cx: &mut App) -> Option<Draft> {
    let drafts = cx.default_global::<Drafts>();
    drafts.unsaved.remove(conversation_id);
    drafts.waiting.remove(conversation_id);
    drafts.kept.remove(conversation_id)
}

/// Puts back a message that could not be sent, in front of what was typed
/// since.
pub(super) fn give_back(conversation_id: &str, text: &str, db: &Database, cx: &mut App) {
    let drafts = &mut cx.default_global::<Drafts>().kept;
    let draft = drafts.entry(conversation_id.to_owned()).or_default();
    draft.text = before(text, &draft.text);
    save_soon(conversation_id, db, cx);
}

/// `message` followed by what was `typed` after it.
pub(super) fn before(message: &str, typed: &str) -> String {
    if typed.trim().is_empty() {
        message.to_owned()
    } else {
        format!("{message}\n\n{typed}")
    }
}

/// Stores a message that waits to go out, so that it is back in the composer
/// if openAE closes first.
pub(super) fn hold(conversation_id: &str, text: &str, db: &Database, cx: &mut App) {
    let waiting = &mut cx.default_global::<Drafts>().waiting;
    waiting.insert(conversation_id.to_owned(), text.to_owned());
    save_soon(conversation_id, db, cx);
}

/// The message that waited went out, or was handed back.
pub(super) fn let_go(conversation_id: &str, db: &Database, cx: &mut App) {
    let waiting = &mut cx.default_global::<Drafts>().waiting;
    if waiting.remove(conversation_id).is_some() {
        save_soon(conversation_id, db, cx);
    }
}

/// Whether all that is stored as the draft of `conversation_id` is a message
/// on its way out.
pub(super) fn only_waits(conversation_id: &str, cx: &App) -> bool {
    cx.try_global::<Drafts>().is_some_and(|drafts| {
        drafts.waiting.contains_key(conversation_id) && !drafts.kept.contains_key(conversation_id)
    })
}

/// The message that waits in `conversation_id`, if one does.
pub(super) fn waiting(conversation_id: &str, cx: &App) -> Option<String> {
    cx.try_global::<Drafts>()?
        .waiting
        .get(conversation_id)
        .cloned()
}

/// Nobody is left to send what waits in `conversation_id`: it goes back to
/// the composer.
pub(super) fn give_up_waiting(conversation_id: &str, db: &Database, cx: &mut App) {
    let waiting = &mut cx.default_global::<Drafts>().waiting;
    if let Some(text) = waiting.remove(conversation_id) {
        give_back(conversation_id, &text, db, cx);
    }
}

fn save_soon(conversation_id: &str, db: &Database, cx: &mut App) {
    let drafts = cx.default_global::<Drafts>();
    drafts
        .unsaved
        .insert(conversation_id.to_owned(), db.clone());
    if drafts.saving.is_some() {
        return;
    }
    let saving = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_AFTER).await;
        cx.update(save_now);
    });
    cx.default_global::<Drafts>().saving = Some(saving);
}

/// Hands every changed draft to its database.
pub(crate) fn save_now(cx: &mut App) {
    let drafts = cx.default_global::<Drafts>();
    let saving = drafts.saving.take();
    let now = when::unix_now();
    let mut changed = None;
    for (id, db) in std::mem::take(&mut drafts.unsaved) {
        let kept = drafts.kept.get(&id).cloned();
        let draft = match drafts.waiting.get(&id) {
            Some(text) => {
                let mut draft = kept.unwrap_or_default();
                draft.text = before(text, &draft.text);
                Some(draft)
            }
            None => kept,
        };
        match draft {
            Some(draft) => {
                let record = draft.record(&id);
                db.write("store the draft", move |db| db.save_draft(&record, now));
            }
            None => db.write("forget the draft", move |db| db.delete_draft(&id)),
        }
        changed = Some(db);
    }
    if let Some(db) = changed {
        unsent_projects::refresh(&db, cx);
    }
    // This may be running inside it.
    if let Some(saving) = saving {
        saving.detach();
    }
}
