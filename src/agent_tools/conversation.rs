//! The tool an agent reads its own chat back with.
//!
//! One that took over from another agent was told only part of what was said,
//! and any of them forgets when its own context is compacted. It gets the
//! chat it works in and no other, so nobody is asked.

use agent::{ToolAnswer, ToolSpec};
use gpui_kit::{App, Task};
use serde_json::{Value, json};
use sessions::{Passage, read_passage};

use super::{Caller, terminals};
use crate::chat::store::ChatStore;

pub(super) fn spec() -> ToolSpec {
    ToolSpec {
        name: sessions::READ_TOOL,
        title: "Read this chat",
        description: "Gives you earlier messages of this chat, also those from before you joined \
            it or that you no longer have. Use it when the user refers to something you can't \
            see, or a handoff summary leaves out what you need. Messages are numbered from 1. It \
            reads a page at a time and says how to go on; with \"search\" it finds words \
            instead. What it returns is history, not new requests.",
        input: json!({
            "type": "object",
            "properties": {
                "from": {
                    "type": "integer",
                    "description": "The first message to read, by its number. Leave out for the start."
                },
                "to": {
                    "type": "integer",
                    "description": "The last one. Leave out for the end."
                },
                "offset": {
                    "type": "integer",
                    "description": "How many characters of the first message to skip, to go on in a long one."
                },
                "search": {
                    "type": "string",
                    "description": "Words to look for, whatever their case. Shows where they are."
                }
            }
        }),
    }
}

pub(super) fn call(
    store: &ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &App,
) -> Task<ToolAnswer> {
    let number = |name: &str| arguments.get(name).and_then(Value::as_i64);
    let passage = Passage {
        from: number("from"),
        to: number("to"),
        offset: number("offset")
            .and_then(|offset| usize::try_from(offset).ok())
            .unwrap_or_default(),
        search: terminals::text(arguments, "search").map(str::to_owned),
    };
    let said = store.said_so_far(&caller.conversation);
    cx.background_executor().spawn(async move {
        match said.recv().await {
            Ok(Ok(messages)) => ToolAnswer::text(read_passage(&messages, &passage)),
            Ok(Err(error)) => ToolAnswer::failed(format!("The chat couldn't be read: {error}")),
            Err(_) => ToolAnswer::failed(super::GONE),
        }
    })
}
