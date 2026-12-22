use super::*;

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
                    self.act(|store, id, cx| store.restore_conversation(id, cx)),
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
            .action(Lucide::Pencil, "Rename…", self.rename())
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
        .danger(Lucide::Trash, "Move to Trash…", self.trash())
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

    fn trash(&self) -> impl Fn(&mut Window, &mut App) + 'static {
        let (store, id) = (self.store.clone(), self.id.clone());
        move |window, cx| {
            let (store, id) = (store.clone(), id.clone());
            ui::confirm(
                window,
                cx,
                "Move conversation to Trash?",
                "It leaves the list but keeps its messages and provider associations until you delete it permanently.",
                "Move to Trash",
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
