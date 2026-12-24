//! The projects with a message that was typed and not sent, for their tiles on
//! the rail. Read from the database, for most projects are not open: after a
//! restart nothing else knows which chat was being written in.

use std::collections::HashSet;

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global};
use projects::ProjectId;

use super::drafts;
use super::store::Database;

#[derive(Default)]
pub(crate) struct UnsentProjects(HashSet<String>);

struct Shared(Entity<UnsentProjects>);

impl Global for Shared {}

impl UnsentProjects {
    /// The one for the whole app.
    pub(crate) fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(Shared(entity.clone()));
        entity
    }

    /// Whether something unsent is typed in a chat of `project`.
    pub(crate) fn contains(&self, project: &ProjectId) -> bool {
        self.0.contains(project.as_str())
    }
}

/// Looks again which projects those are, once what was asked of `db` so far
/// is done.
pub(crate) fn refresh(db: &Database, cx: &mut App) {
    let unsent = UnsentProjects::shared(cx);
    let read = db.read_unsent();
    unsent.update(cx, |_, cx| {
        cx.spawn(async move |this, cx| {
            let Ok(Some(chats)) = read.recv().await else {
                return;
            };
            this.update(cx, |this, cx| {
                let projects = chats
                    .into_iter()
                    .filter(|(chat, _)| !drafts::only_waits(chat, cx))
                    .map(|(_, project)| project)
                    .collect();
                if this.0 != projects {
                    this.0 = projects;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    });
}
