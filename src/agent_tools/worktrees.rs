//! The tool for a worktree that is done with: an agent can't delete the folder
//! it works in itself, as it is the one that keeps it in use.
//!
//! It only asks for it. The user gets the question they would get in the
//! Worktrees tab, once the agent's turn is over, and nothing goes without
//! their yes. A chat that may do anything without asking changes nothing about
//! that.

use std::path::{Path, PathBuf};
use std::time::Duration;

use agent::{ToolAnswer, ToolSpec};
use gpui_kit::Task;
use gpui_kit::prelude::*;
use projects::path_key;
use serde_json::{Value, json};

use super::terminals::text;
use super::{Caller, PLAINLY};
use crate::chat::store::ChatStore;
use crate::project_store::Checkout;
use crate::windows;
use crate::worktrees::removal;

/// How often it is looked at whether the agent is done.
const LOOK_EVERY: Duration = Duration::from_millis(300);

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "worktree_remove",
        title: "Ask to remove a worktree",
        description: "Asks the user whether a Git worktree that openAE made goes, once your turn \
            is over: this chat's own, or another of this project. Use it when the user wants a \
            worktree deleted. Don't delete its folder or run git worktree remove yourself: you \
            work in it, so that leaves half of it behind. openAE shows the user what would be \
            lost, stops what runs there and deletes the folder. Its branch, its commits and its \
            chats stay.",
        input: json!({
            "type": "object",
            "properties": {
                "folder": {
                    "type": "string",
                    "description": "The worktree's folder. The one this chat works in unless \
                        given."
                }
            }
        }),
    }]
}

/// The worktree a call means, once it is sure that it can go.
fn which(
    store: &ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &gpui_kit::App,
) -> Result<Checkout, String> {
    let given = text(arguments, "folder").map(str::trim).unwrap_or_default();
    let folder = if given.is_empty() {
        caller.root.clone()
    } else {
        caller.root.join(given)
    };
    if path_key(&folder) == path_key(&caller.project) {
        return Err(
            "That is the project's own folder, not a worktree, so openAE doesn't delete it."
                .to_owned(),
        );
    }
    let known = store.worktrees_here(cx);
    let found = known
        .iter()
        .find(|checkout| path_key(&checkout.path) == path_key(&folder))
        // Its folder may be named without the rest.
        .or_else(|| {
            known
                .iter()
                .find(|checkout| checkout.path.file_name() == Path::new(given).file_name())
                .filter(|_| !given.is_empty())
        });
    match found {
        Some(checkout) if checkout.ours => Ok(checkout.clone()),
        Some(_) => {
            Err("openAE didn't make that worktree, so removing it is left to the user.".to_owned())
        }
        None => Err(format!(
            "This project has no worktree in {}.",
            folder.display()
        )),
    }
}

/// Has the user asked once the agent's turn is over.
pub(super) fn call(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let checkout = match which(store, caller, arguments, cx) {
        Ok(checkout) => checkout,
        Err(why) => return Task::ready(ToolAnswer::failed(why)),
    };
    let name = checkout.name();
    if store.ask_to_remove_later(&checkout.path) {
        ask_after(caller.conversation.clone(), checkout, cx);
    }
    Task::ready(ToolAnswer::text(format!(
        "openAE asks the user about removing the worktree {name} once your turn is over. Nothing \
         is deleted yet.\n{PLAINLY}\nEnd your turn now, and don't say that it is deleted: the \
         user decides."
    )))
}

fn ask_after(conversation: String, checkout: Checkout, cx: &mut Context<ChatStore>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(LOOK_EVERY).await;
            let ready = this.update(cx, |store, cx| {
                let at_work = store.turn_active(&conversation);
                // Where the user looks at the project.
                let window = windows::window_showing(&checkout.project, None, cx)?;
                (!at_work).then(|| (window, store.asked_to_remove(&checkout.path)))
            });
            match ready {
                Ok(Some((window, projects))) => {
                    let path: PathBuf = checkout.path.clone();
                    if let Some(projects) = projects {
                        cx.update(|cx| removal::ask(&path, &projects, window, cx));
                    }
                    return;
                }
                Ok(None) => {}
                Err(_) => return,
            }
        }
    })
    .detach();
}
