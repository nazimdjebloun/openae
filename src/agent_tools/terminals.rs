//! The terminal tools.
//!
//! An agent has its own terminals, and the user's only when they share them.
//! It opens, reads and closes its own freely; whatever runs something is
//! asked first, with the exact text.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent::{Consent, ToolAnswer, ToolSpec};
use gpui_kit::prelude::*;
use gpui_kit::{App, AsyncApp, Entity, SharedString, Task, WeakEntity};
use parking_lot::Mutex;
use serde_json::{Value, json};
use terminal::{Reader, Session, keys};

use super::{Caller, TabLink};
use crate::agent_tools::Owner;
use crate::chat::store::{ChatEvent, ChatStore};
use crate::terminals::{Terminal, list};

mod typing;

pub(super) use typing::visible;
use typing::{Typing, tidy_name, typeable};

/// How many terminals one chat may have open at a time.
const MOST: usize = 10;

/// How much text one answer holds. The end of it is kept.
const MOST_TEXT: usize = 24_000;

/// How often a terminal is looked at while waiting for it.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// How long output has to stand still to count as done.
const QUIET: Duration = Duration::from_millis(600);

/// How long opening and typing wait for output before they answer.
const SETTLE: Duration = Duration::from_secs(5);

/// How many seconds `terminal_wait` waits unless told, and at most.
const WAIT: u64 = 30;
const MOST_WAIT: u64 = 600;

pub(super) fn specs() -> Vec<ToolSpec> {
    let terminal = json!({
        "type": "string",
        "description": "The terminal's id, such as \"t3\", from terminal_open or terminal_list."
    });
    vec![
        ToolSpec {
            name: "terminal_list",
            title: "List terminals",
            description: "Lists the terminals you can use in this project: the ones you opened, \
                and those of the user they share with you. Says what runs in each.",
            input: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: "terminal_open",
            title: "Open a terminal",
            description: "Opens a terminal in a tab the user can see and type in. Use it for what \
                keeps running or needs answers, such as a dev server, a watcher, a REPL or an \
                interactive program; use your usual shell tool for commands that just finish. \
                It stays open until you close it. Returns its id, its shell and the first output.",
            input: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "What to run in it, in the user's shell. Leave out for a bare shell."
                    },
                    "folder": {
                        "type": "string",
                        "description": "Where it starts: absolute, or relative to the project's folder, which is the default."
                    },
                    "name": {
                        "type": "string",
                        "description": "A short name for its tab, such as \"dev server\"."
                    },
                    "beside": {
                        "type": "boolean",
                        "description": "Show it next to this chat, so the user sees both. Use it when they want to watch. Otherwise it is a tab in the background."
                    }
                }
            }),
        },
        ToolSpec {
            name: "terminal_read",
            title: "Read a terminal",
            description: "Reads what a terminal printed since you last read it, or its last lines.",
            input: json!({
                "type": "object",
                "properties": {
                    "terminal": terminal,
                    "last": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Read this many lines from the end instead, also those you read before."
                    }
                },
                "required": ["terminal"]
            }),
        },
        ToolSpec {
            name: "terminal_write",
            title: "Type in a terminal",
            description: "Types text in a terminal, then presses Enter unless told not to, and \
                returns what it printed. Presses keys such as ctrl-c with \"keys\". The user is \
                shown the exact text first.",
            input: json!({
                "type": "object",
                "properties": {
                    "terminal": terminal,
                    "text": { "type": "string", "description": "What to type." },
                    "enter": {
                        "type": "boolean",
                        "description": "Press Enter after the text. True unless given."
                    },
                    "keys": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Keys to press after the text, such as \"ctrl-c\", \"escape\", \"up\", \"tab\", \"enter\" or \"y\"."
                    }
                },
                "required": ["terminal"]
            }),
        },
        ToolSpec {
            name: "terminal_wait",
            title: "Wait for a terminal",
            description: "Waits until a terminal prints some text, or without one until the \
                program in it ends. Returns what it printed meanwhile.",
            input: json!({
                "type": "object",
                "properties": {
                    "terminal": terminal,
                    "for": {
                        "type": "string",
                        "description": "The text to wait for, such as \"Listening on\". It may already be in what you haven't read."
                    },
                    "seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MOST_WAIT,
                        "description": "How long to wait at most. 30 unless given."
                    }
                },
                "required": ["terminal"]
            }),
        },
        ToolSpec {
            name: "terminal_show",
            title: "Show a terminal",
            description: "Moves the tab of a terminal that is open: next to this chat, so the \
                user sees both, or back to a tab like the others.",
            input: json!({
                "type": "object",
                "properties": {
                    "terminal": terminal,
                    "where": {
                        "type": "string",
                        "enum": super::PLACES,
                        "description": "\"beside\" this chat, or a \"tab\" in the background."
                    }
                },
                "required": ["terminal", "where"]
            }),
        },
        ToolSpec {
            name: "terminal_close",
            title: "Close a terminal",
            description: "Closes a terminal, which stops what runs in it. Close the ones you \
                opened when you no longer need them.",
            input: json!({
                "type": "object",
                "properties": { "terminal": terminal },
                "required": ["terminal"]
            }),
        },
    ]
}

/// Whether the user has to agree first, and to what exactly.
pub(super) fn consent(caller: &Caller, tool: &str, arguments: &Value, cx: &App) -> Consent {
    asks(caller, tool, arguments, cx).unwrap_or_else(Consent::Refused)
}

fn asks(caller: &Caller, tool: &str, arguments: &Value, cx: &App) -> Result<Consent, String> {
    Ok(match tool {
        "terminal_open" => {
            let folder = folder(caller, arguments)?;
            let Some(command) = command(arguments)? else {
                return Ok(Consent::Free);
            };
            let mut detail = vec![visible(&command)];
            if folder != caller.root {
                detail.push(format!("in {}", visible(&folder.to_string_lossy())));
            }
            Consent::Ask {
                title: "Run this in a new terminal?".to_owned(),
                detail,
            }
        }
        "terminal_write" => {
            let (terminal, own) = find(caller, arguments, cx)?;
            let typing = Typing::read(arguments)?;
            // Stopping its own program is no more than closing it.
            if own && typing.only_interrupts() {
                return Ok(Consent::Free);
            }
            let label = terminal.read(cx).label();
            Consent::Ask {
                title: if own {
                    format!("Type this in the terminal \u{201c}{label}\u{201d}?")
                } else {
                    format!("Type this in your terminal \u{201c}{label}\u{201d}?")
                },
                detail: typing.shown(),
            }
        }
        "terminal_close" => {
            let (terminal, own) = find(caller, arguments, cx)?;
            if own {
                return Ok(Consent::Free);
            }
            let terminal = terminal.read(cx);
            Consent::Ask {
                title: format!("Close your terminal \u{201c}{}\u{201d}?", terminal.label()),
                detail: terminal
                    .running()
                    .map(|running| format!("Stops {running}, which is running in it."))
                    .into_iter()
                    .collect(),
            }
        }
        "terminal_list" | "terminal_read" | "terminal_wait" | "terminal_show" => Consent::Free,
        _ => return Err(no_such(tool)),
    })
}

fn no_such(tool: &str) -> String {
    format!("openAE has no tool called {tool}.")
}

/// Does what was asked. Everything is checked again: the user may have
/// changed their mind since they were asked, or never have been asked, when
/// they let their agent do anything.
pub(super) fn call(
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let done = match tool {
        "terminal_list" => Ok(Task::ready(listed(caller, cx))),
        "terminal_open" => open(caller, arguments, cx),
        "terminal_read" => read(caller, arguments, cx),
        "terminal_write" => write(caller, arguments, cx),
        "terminal_wait" => wait(caller, arguments, cx),
        "terminal_show" => show(caller, arguments, cx),
        "terminal_close" => find(caller, arguments, cx).map(|(terminal, _)| {
            list::end(&terminal, cx);
            Task::ready(ToolAnswer::text("Closed."))
        }),
        _ => Err(no_such(tool)),
    };
    done.unwrap_or_else(|why| Task::ready(ToolAnswer::failed(why)))
}

fn listed(caller: &Caller, cx: &App) -> ToolAnswer {
    let mut lines = Vec::new();
    let mut hidden = false;
    for terminal in list::of(&caller.root, cx) {
        let terminal = terminal.read(cx);
        if !list::open_to(terminal, &caller.conversation, cx) {
            hidden |= *terminal.owner() == Owner::User;
            continue;
        }
        let whose = terminal.owner().whose(&caller.conversation);
        lines.push(format!(
            "{}, {whose}, in {}",
            described(terminal, terminal.running()),
            terminal.launch().folder.display()
        ));
    }
    if lines.is_empty() {
        lines.push("No terminals.".to_owned());
    }
    if hidden {
        lines.push(
            "The user has terminals they don't share with you. They can: with a right-click on \
             one's tab, \"Add to chat\"."
                .to_owned(),
        );
    }
    ToolAnswer::text(lines.join("\n"))
}

fn show(
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Result<Task<ToolAnswer>, String> {
    let (terminal, _) = find(caller, arguments, cx)?;
    let beside = super::to_beside(arguments)?;
    let id = terminal.update(cx, |terminal, _| {
        terminal.set_beside(beside.then(|| caller.conversation.clone()));
        terminal.id().clone()
    });
    cx.emit(ChatEvent::TabMoved {
        conversation_id: caller.conversation.clone(),
        tab: TabLink::Terminal(id),
        beside,
    });
    Ok(Task::ready(super::moved(beside)))
}

fn open(
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Result<Task<ToolAnswer>, String> {
    let folder = folder(caller, arguments)?;
    let command = command(arguments)?;
    let mine = list::of(&caller.root, cx)
        .iter()
        .filter(|terminal| owned(terminal.read(cx), caller))
        .count();
    if mine >= MOST {
        return Err(format!(
            "This chat has {MOST} terminals open. Close one with terminal_close first."
        ));
    }
    let name = text(arguments, "name")
        .map(tidy_name)
        .filter(|name| !name.is_empty())
        .or_else(|| command.as_deref().map(tidy_name));
    let owner = Owner::Agent {
        conversation: caller.conversation.clone(),
        chat: caller.chat.clone(),
    };
    let launch = list::launch_in(folder, cx);
    let terminal = list::open(caller.root.clone(), launch, owner, cx);
    let reader = terminal.update(cx, |terminal, cx| {
        let reader = terminal.typing(&caller.conversation);
        terminal.set_beside(super::beside(caller, arguments));
        terminal.set_name(name.map(SharedString::from));
        match &command {
            Some(command) => {
                let mut typed = keys::paste(command, false);
                typed.push(b'\r');
                terminal.write(typed, cx);
            }
            None => terminal.start(cx),
        }
        reader
    });
    let beside = terminal.read(cx).beside().is_some();
    cx.emit(ChatEvent::TerminalOpened);
    let settled = settle(&terminal, reader, cx);
    Ok(cx.spawn(async move |_, _| super::placed(settled.await, beside, "terminal_show")))
}

fn read(caller: &Caller, arguments: &Value, cx: &mut App) -> Result<Task<ToolAnswer>, String> {
    let (terminal, _) = find(caller, arguments, cx)?;
    let last = arguments
        .get("last")
        .and_then(Value::as_u64)
        .map(|last| usize::try_from(last).unwrap_or(usize::MAX));
    let reader = terminal.update(cx, |terminal, _| {
        terminal.typed_at(&caller.conversation);
        terminal.reader(&caller.conversation)
    });
    let terminal = terminal.downgrade();
    Ok(cx.spawn(async move |cx| report(&terminal, &reader, last, None, cx).await))
}

fn write(caller: &Caller, arguments: &Value, cx: &mut App) -> Result<Task<ToolAnswer>, String> {
    let (terminal, _) = find(caller, arguments, cx)?;
    let typing = Typing::read(arguments)?;
    if terminal.read(cx).exit().is_some() || terminal.read(cx).problem().is_some() {
        return Err("Its shell has ended. Open a new terminal instead.".to_owned());
    }
    let reader = terminal.update(cx, |terminal, cx| {
        let reader = terminal.typing(&caller.conversation);
        if let Some(text) = &typing.text {
            terminal.paste(text, cx);
        }
        let app_cursor = terminal
            .session()
            .is_some_and(|session| session.modes().app_cursor());
        let pressed = typing.pressed(app_cursor);
        if !pressed.is_empty() {
            terminal.write(pressed, cx);
        }
        reader
    });
    Ok(settle(&terminal, reader, cx))
}

fn wait(caller: &Caller, arguments: &Value, cx: &mut App) -> Result<Task<ToolAnswer>, String> {
    let (terminal, _) = find(caller, arguments, cx)?;
    let text = text(arguments, "for")
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let seconds = arguments
        .get("seconds")
        .and_then(Value::as_u64)
        .unwrap_or(WAIT)
        .clamp(1, MOST_WAIT);
    // The text may have come with the answer to what was typed.
    let (reader, typed_at) = terminal.update(cx, |terminal, _| {
        (
            terminal.reader(&caller.conversation),
            terminal.typed_at(&caller.conversation),
        )
    });
    let terminal = terminal.downgrade();
    Ok(cx.spawn(async move |cx| {
        let started = Instant::now();
        let note = loop {
            cx.background_executor().timer(LOOK_EVERY).await;
            let state = State::of(&terminal, cx).filter(|state| !state.ended);
            let Some(state) = state else {
                break None;
            };
            if let Some(session) = state.session {
                // Read on copies, so what came is still unread.
                let unread = reader.lock().clone();
                let (typed_at, wanted) = (typed_at.clone(), text.clone());
                let (came, before) = cx
                    .background_executor()
                    .spawn(async move {
                        let wanted = wanted.as_deref();
                        let came = has_come(&session, unread, wanted);
                        let before = |place| has_come(&session, place, wanted);
                        (came, !came && typed_at.is_some_and(before))
                    })
                    .await;
                // A program just typed takes a moment to start.
                if came && (text.is_some() || started.elapsed() >= QUIET) {
                    break None;
                }
                if let Some(text) = text.as_ref().filter(|_| before) {
                    break Some(format!("\"{text}\" came before, in what you have read."));
                }
            }
            if started.elapsed() >= Duration::from_secs(seconds) {
                break Some(match &text {
                    Some(text) => format!("\"{text}\" did not come in {seconds} seconds."),
                    None => format!("Still running after {seconds} seconds."),
                });
            }
        };
        report(&terminal, &reader, None, note, cx).await
    }))
}

/// Whether what `terminal_wait` waits for is there: `text` in what came after
/// `place`, or without one, the end of the program.
fn has_come(session: &Session, mut place: Reader, text: Option<&str>) -> bool {
    let Some(text) = text else {
        return session.running().is_none();
    };
    place.read(session).iter().any(|line| line.contains(text))
}

/// What waiting looks at.
struct State {
    session: Option<Arc<Session>>,
    ended: bool,
}

impl State {
    /// `None` once the terminal was closed.
    fn of(terminal: &WeakEntity<Terminal>, cx: &AsyncApp) -> Option<Self> {
        terminal
            .read_with(cx, |terminal, _| Self {
                session: terminal.session().cloned(),
                ended: terminal.exit().is_some() || terminal.problem().is_some(),
            })
            .ok()
    }
}

/// Answers once the terminal has printed something and gone quiet, or after
/// a moment.
fn settle(
    terminal: &Entity<Terminal>,
    reader: Arc<Mutex<Reader>>,
    cx: &mut App,
) -> Task<ToolAnswer> {
    let terminal = terminal.downgrade();
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut before = Vec::new();
        let mut changed = started;
        while started.elapsed() < SETTLE {
            cx.background_executor().timer(LOOK_EVERY).await;
            let state = State::of(&terminal, cx).filter(|state| !state.ended);
            let Some(state) = state else {
                break;
            };
            let Some(session) = state.session else {
                continue;
            };
            let lines = cx
                .background_executor()
                .spawn(async move { session.lines() })
                .await;
            if lines != before {
                before = lines;
                changed = Instant::now();
            } else if !before.is_empty() && changed.elapsed() >= QUIET {
                break;
            }
        }
        report(&terminal, &reader, None, None, cx).await
    })
}

/// What the terminal does now, and what it printed: its last lines, or what
/// the agent hasn't read.
async fn report(
    terminal: &WeakEntity<Terminal>,
    reader: &Arc<Mutex<Reader>>,
    last: Option<usize>,
    note: Option<String>,
    cx: &mut AsyncApp,
) -> ToolAnswer {
    const CLOSED: &str = "The terminal was closed.";
    let Some(state) = State::of(terminal, cx) else {
        return ToolAnswer::failed(CLOSED);
    };
    let (lines, running) = match state.session {
        Some(session) => {
            let reader = reader.clone();
            cx.background_executor()
                .spawn(async move {
                    let mut lines = reader.lock().read(&session);
                    if let Some(last) = last {
                        lines = session.lines();
                        lines.drain(..lines.len().saturating_sub(last));
                    }
                    (lines, session.running().map(SharedString::from))
                })
                .await
        }
        None => (Vec::new(), None),
    };
    let about = terminal.read_with(cx, |terminal, _| described(terminal, running.as_ref()));
    let Ok(about) = about else {
        return ToolAnswer::failed(CLOSED);
    };
    let mut words = vec![about];
    words.extend(note);
    words.push(if lines.is_empty() {
        "Nothing new was printed.".to_owned()
    } else {
        format!("---\n{}", ending(&lines))
    });
    ToolAnswer::text(words.join("\n"))
}

/// A line on a terminal and what it is doing.
fn described(terminal: &Terminal, running: Option<&SharedString>) -> String {
    let doing = match (terminal.problem(), terminal.exit(), running) {
        (Some(problem), ..) => problem.to_string(),
        (None, Some(Some(code)), _) => format!("its shell ended with code {code}"),
        (None, Some(None), _) => "its shell ended".to_owned(),
        (None, None, Some(running)) => format!("running {running}"),
        (None, None, None) if terminal.session().is_none() => "starting".to_owned(),
        (None, None, None) => "at its prompt".to_owned(),
    };
    format!(
        "{} \"{}\" ({}): {doing}",
        terminal.handle(),
        terminal.label(),
        terminal.launch().shell_name()
    )
}

/// The end of `lines`, saying what was left out.
pub(super) fn ending(lines: &[String]) -> String {
    let mut room = MOST_TEXT;
    let mut from = lines.len();
    while from > 0 {
        let size = lines[from - 1].len() + 1;
        if size > room {
            break;
        }
        room -= size;
        from -= 1;
    }
    if from == 0 {
        return lines.join("\n");
    }
    if from == lines.len() {
        // One line longer than an answer.
        let line = &lines[from - 1];
        let start = line.ceil_char_boundary(line.len().saturating_sub(MOST_TEXT));
        return format!("(the start is left out)\n{}", &line[start..]);
    }
    format!(
        "({from} earlier lines are left out)\n{}",
        lines[from..].join("\n")
    )
}

/// The terminal a call names, and whether it is the chat's own.
fn find(caller: &Caller, arguments: &Value, cx: &App) -> Result<(Entity<Terminal>, bool), String> {
    let id = text(arguments, "terminal").unwrap_or_default().trim();
    list::of(&caller.root, cx)
        .into_iter()
        .filter(|terminal| list::open_to(terminal.read(cx), &caller.conversation, cx))
        .find(|terminal| terminal.read(cx).handle() == id)
        .map(|terminal| {
            let own = owned(terminal.read(cx), caller);
            (terminal, own)
        })
        .ok_or_else(|| {
            format!(
                "There is no terminal \"{id}\" you can use. terminal_list says which there are."
            )
        })
}

fn owned(terminal: &Terminal, caller: &Caller) -> bool {
    matches!(
        terminal.owner(),
        Owner::Agent { conversation, .. } if *conversation == caller.conversation
    )
}

fn folder(caller: &Caller, arguments: &Value) -> Result<PathBuf, String> {
    let Some(folder) = text(arguments, "folder").filter(|folder| !folder.trim().is_empty()) else {
        return Ok(caller.root.clone());
    };
    let folder = folder.trim();
    // Only looking at a network path already signs in to that computer.
    if cfg!(windows) && folder.starts_with(['\\', '/']) {
        return Err("Give the folder with its drive, or relative to the project.".to_owned());
    }
    let folder = caller.root.join(folder);
    if folder.is_dir() {
        Ok(folder)
    } else {
        Err(format!("{} is not a folder.", folder.display()))
    }
}

fn command(arguments: &Value) -> Result<Option<String>, String> {
    let Some(command) = text(arguments, "command") else {
        return Ok(None);
    };
    let command = typeable(command.trim())?;
    Ok((!command.is_empty()).then_some(command))
}

pub(super) fn text<'a>(arguments: &'a Value, name: &str) -> Option<&'a str> {
    arguments.get(name).and_then(Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_output_keeps_its_end() {
        let lines: Vec<String> = (0..10_000).map(|n| format!("line {n}")).collect();
        let text = ending(&lines);
        assert!(text.len() < MOST_TEXT + 100);
        assert!(text.ends_with("line 9999"));
        assert!(text.contains("earlier lines are left out"));
        let one = ending(&["é".repeat(MOST_TEXT)]);
        assert!(one.len() < MOST_TEXT + 100);
    }
}
