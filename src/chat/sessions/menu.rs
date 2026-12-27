use gpui_kit::ClipboardItem;

use super::*;
use crate::agent_tools::TabLink;

/// Actions for one openAE conversation, shown by the row's right-click menu
/// and its "…" button.
#[derive(Clone)]
pub(super) struct RowMenu {
    store: Entity<ChatStore>,
    id: String,
    title: String,
    snoozed: bool,
    archived: bool,
    done: bool,
    deleted: bool,
    standing: Standing,
    stops_work: bool,
}

impl RowMenu {
    pub(super) fn new(store: &Entity<ChatStore>, row: &RowData) -> Self {
        Self {
            store: store.clone(),
            id: row.id.clone(),
            title: row.title.clone(),
            snoozed: row.snoozed_until.is_some(),
            archived: row.archived_at.is_some(),
            done: row.done_at.is_some(),
            deleted: row.deleted_at.is_some(),
            standing: row.standing,
            stops_work: row.stops_work,
        }
    }

    /// An action that only needs the store.
    fn act(
        &self,
        act: impl Fn(&mut ChatStore, &str, &mut Context<ChatStore>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let (store, id) = (self.store.clone(), self.id.clone());
        move |_, cx| store.update(cx, |store, cx| act(store, &id, cx))
    }

    pub(super) fn build(&self, menu: ActionMenu) -> ActionMenu {
        if self.deleted {
            return menu
                .action(
                    Lucide::RotateCcw,
                    "Restore from Trash",
                    self.act(|store, id, cx| store.restore_conversation(id, false, cx)),
                )
                .rule()
                .danger(Lucide::Trash, "Delete permanently…", self.purge());
        }
        let menu = menu
            .action(
                Lucide::MessageSquare,
                "Open",
                self.act(|store, id, cx| store.open_conversation(id, cx)),
            )
            .action(Lucide::Pencil, "Rename…", self.rename());
        let title = self.title.clone();
        let menu = menu.action(Lucide::Copy, "Copy title", move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(title.clone()));
        });
        // One nothing was sent in has nothing to see.
        let menu = if self.standing == Standing::Started {
            let link = TabLink::Chat {
                conversation: self.id.clone(),
                message: None,
            };
            menu.action(Lucide::Link, "Copy link for agent", move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()));
            })
        } else {
            menu
        }
        .rule();
        let menu = if self.snoozed {
            menu.action(
                Lucide::Play,
                "Resume",
                self.act(|store, id, cx| store.snooze_conversation(id, None, cx)),
            )
        } else {
            let (store, id) = (self.store.clone(), self.id.clone());
            menu.choices(
                Lucide::Clock,
                "Snooze",
                [
                    ("15m", "Snooze for 15 minutes", Some(15 * 60)),
                    ("30m", "Snooze for 30 minutes", Some(30 * 60)),
                    ("1h", "Snooze for 1 hour", Some(60 * 60)),
                    ("∞", "Snooze until you resume it", None),
                ],
                move |seconds: Option<i64>, _, cx| {
                    let until = seconds.map_or(0, |seconds| when::unix_now() + seconds);
                    store.update(cx, |store, cx| {
                        store.snooze_conversation(&id, Some(until), cx);
                    });
                },
            )
        };
        let (done, archived) = (self.done, self.archived);
        menu.action(
            if done {
                Lucide::RotateCcw
            } else {
                Lucide::CircleCheck
            },
            if done { "Mark not done" } else { "Mark done" },
            self.act(move |store, id, cx| store.set_done_conversation(id, !done, cx)),
        )
        .action(
            if archived {
                Lucide::ArchiveRestore
            } else {
                Lucide::Archive
            },
            if archived { "Unarchive" } else { "Archive" },
            self.act(move |store, id, cx| store.archive_conversation(id, !archived, cx)),
        )
        .rule()
        .danger(Lucide::Trash, self.removal(), self.remove())
    }

    /// What putting the thread away is called. One nothing was sent in has
    /// nothing to keep in the trash.
    fn removal(&self) -> &'static str {
        if self.standing != Standing::Started {
            "Discard"
        } else if self.stops_work {
            "Move to Trash…"
        } else {
            "Move to Trash"
        }
    }

    fn rename(&self) -> impl Fn(&mut Window, &mut App) + 'static {
        let (store, id, title) = (self.store.clone(), self.id.clone(), self.title.clone());
        move |window, cx| {
            let (store, id) = (store.clone(), id.clone());
            ui::text_prompt(
                window,
                cx,
                "Rename conversation",
                "Rename",
                vec![PromptField::new("Title").value(title.clone())],
                move |values, _, cx| {
                    let title = values.first().map(|title| title.trim()).unwrap_or_default();
                    if !title.is_empty() {
                        store.update(cx, |store, cx| store.rename_conversation(&id, title, cx));
                    }
                },
            );
        }
    }

    /// Puts the thread away. The window offers to undo that, so it only asks
    /// first when an agent would be stopped, which can't be undone.
    fn remove(&self) -> impl Fn(&mut Window, &mut App) + 'static {
        let (store, id) = (self.store.clone(), self.id.clone());
        move |window, cx| {
            if store.read(cx).standing(&id, cx) != Standing::Started {
                store.update(cx, |store, cx| store.discard_conversation(&id, cx));
                return;
            }
            if !store.read(cx).stops_work(&id) {
                store.update(cx, |store, cx| store.soft_delete_conversation(&id, cx));
                return;
            }
            let (store, id) = (store.clone(), id.clone());
            ui::confirm(
                window,
                cx,
                "Stop the agent and move to Trash?",
                "The agent is still working. The conversation can be restored, but not the work it stops.",
                "Stop and move to Trash",
                true,
                move |_, cx| {
                    store.update(cx, |store, cx| store.soft_delete_conversation(&id, cx));
                },
            );
        }
    }

    fn purge(&self) -> impl Fn(&mut Window, &mut App) + 'static {
        let (store, id) = (self.store.clone(), self.id.clone());
        move |window, cx| {
            let (store, id) = (store.clone(), id.clone());
            ui::confirm(
                window,
                cx,
                "Delete permanently?",
                "This removes the conversation and its saved messages from openAE. Provider-native sessions are never deleted.",
                "Delete permanently",
                true,
                move |_, cx| {
                    store.update(cx, |store, cx| store.purge_conversation(&id, cx));
                },
            );
        }
    }
}
