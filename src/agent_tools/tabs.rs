//! The tools for the tabs around a chat: showing the user a file, a diff, a
//! commit, a pull request, and arranging what is open.
//!
//! An agent finds things out with its own tools. These are for when the user
//! wants to look at something, so nothing here gives the agent what is in a
//! tab, and opening one never takes the user from what they are doing.
//!
//! Tabs belong to the project's window, which this side doesn't know: what
//! is asked goes there as a [`TabAsk`] and is answered from
//! `workspace::agent_tabs`.

use std::path::{Component, Path, PathBuf};

use agent::{ToolAnswer, ToolSpec};
use git::CommitId;
use gpui_kit::Task;
use gpui_kit::prelude::*;
use serde_json::{Map, Value, json};
use smol::channel::{Receiver, Sender};

use super::terminals::{text, visible};
use super::{Caller, PLAINLY, Place};
use crate::chat::store::{ChatEvent, ChatStore};
use crate::git::diff_panel::DiffSource;

/// How many notes one call can leave in a file, and how long each can be.
const MOST_NOTES: usize = 40;
const LONGEST_NOTE: usize = 600;

/// Something about the tabs, for the window of the chat's project.
#[derive(Debug, Clone)]
pub(crate) struct TabAsk {
    /// The openAE conversation that asks.
    pub(crate) conversation: String,
    pub(crate) work: TabWork,
    reply: Sender<Result<String, String>>,
}

impl TabAsk {
    /// One for the agent of `conversation`, and where its answer arrives.
    pub(crate) fn new(
        conversation: &str,
        work: TabWork,
    ) -> (Self, Receiver<Result<String, String>>) {
        let (reply, answered) = smol::channel::bounded(1);
        let ask = Self {
            conversation: conversation.to_owned(),
            work,
            reply,
        };
        (ask, answered)
    }

    /// What came of it, or why nothing did, in words for the agent.
    pub(crate) fn answer(&self, given: Result<String, String>) {
        let _ = self.reply.try_send(given);
    }
}

/// What can be asked about the tabs. A tab goes by its id, such as `f2`.
#[derive(Debug, Clone)]
pub(crate) enum TabWork {
    Open(Opening),
    Move { tab: String, to: Placing },
    Close(String),
    List,
}

/// A tab to open, or to turn to when it is open.
#[derive(Debug, Clone)]
pub(crate) struct Opening {
    pub(crate) target: Target,
    pub(crate) to: Placing,
}

/// What a tab shows.
#[derive(Debug, Clone)]
pub(crate) enum Target {
    File {
        path: PathBuf,
        /// The lines to show selected, from 1.
        lines: Option<(u32, u32)>,
        /// What the agent has to say about some of them.
        notes: Vec<FileNote>,
    },
    Diff {
        path: PathBuf,
        source: DiffSource,
    },
    /// The log, at a commit if given.
    History(Option<CommitId>),
    FileHistory(PathBuf),
    Pull(u64),
    Issue(u64),
    Run(u64),
    /// The form for a new pull request, filled in.
    NewPull(PullDraft),
    /// Another chat.
    Chat {
        conversation: String,
        title: String,
    },
}

/// A note on a line of a file, from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileNote {
    pub(crate) line: u32,
    pub(crate) text: String,
}

/// A pull request as an agent would open it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PullDraft {
    pub(crate) head: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) base: Option<String>,
    pub(crate) draft: bool,
}

/// Where a tab goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placing {
    pub(crate) place: Option<Place>,
    /// The tab `place` is meant from, instead of the chat's own.
    pub(crate) of: Option<String>,
}

impl Placing {
    /// The arguments a tool takes one with.
    pub(super) fn input(properties: &mut Map<String, Value>) {
        properties.insert("where".to_owned(), Place::input());
        properties.insert("of".to_owned(), Self::of_input());
    }

    pub(super) fn of_input() -> Value {
        json!({
            "type": "string",
            "description": "The id of an open tab, such as \"f2\", to place it from instead of \
                this chat: \"below\" or \"beside\" it, each in a part of the window of its own. \
                Stacks as many as the user wants. tab_list gives the ids."
        })
    }

    pub(super) fn read(arguments: &Value) -> Result<Self, String> {
        let of = text(arguments, "of")
            .map(str::trim)
            .filter(|of| !of.is_empty())
            .map(str::to_owned);
        Ok(Self {
            place: Place::read(arguments)?,
            of,
        })
    }

    /// Where a terminal or a page opens, before [`place`] moves it next to
    /// another tab.
    pub(super) fn at_first(&self) -> Place {
        match self.of {
            Some(_) => Place::Tab,
            None => self.place.unwrap_or_default(),
        }
    }

    pub(super) fn is_given(&self) -> bool {
        self.place.is_some() || self.of.is_some()
    }
}

/// The schema of a tool that opens a tab: `properties`, and where it goes.
pub(super) fn placed_input(properties: Value, required: &[&str]) -> Value {
    let mut properties = match properties {
        Value::Object(properties) => properties,
        _ => Map::new(),
    };
    Placing::input(&mut properties);
    json!({ "type": "object", "properties": properties, "required": required })
}

pub(super) fn specs() -> Vec<ToolSpec> {
    let file = json!({
        "type": "string",
        "description": "Its path, relative to the project's folder."
    });
    let tab = json!({
        "type": "string",
        "description": "The tab's id, such as \"f2\", \"t1\" or \"p3\". tab_list gives them."
    });
    vec![
        ToolSpec {
            name: "file_open",
            title: "Open a file",
            description: "Shows the user a file of the project in a tab beside the chat, at some \
                lines if given. Only when the user asks to see or open something. To find \
                something out yourself, use your usual tools and answer in the chat.",
            input: placed_input(
                json!({
                    "file": file,
                    "line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "The line to show."
                    },
                    "to_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "The last line, to select several."
                    }
                }),
                &["file"],
            ),
        },
        ToolSpec {
            name: "file_note",
            title: "Point out lines",
            description: "Opens a file beside the chat with your notes on its lines, which the \
                user steps through one by one. For walking them through code, or showing where \
                something is. Changes nothing in the file. Only when the user asks to be shown \
                or walked through something; otherwise answer in the chat.",
            input: placed_input(
                json!({
                    "file": file,
                    "notes": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MOST_NOTES,
                        "description": "The notes, in the order to read them. They replace those there were.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "line": { "type": "integer", "minimum": 1 },
                                "text": {
                                    "type": "string",
                                    "description": "A sentence or two, in plain text."
                                }
                            },
                            "required": ["line", "text"]
                        }
                    }
                }),
                &["file", "notes"],
            ),
        },
        ToolSpec {
            name: "diff_open",
            title: "Open what changed",
            description: "Shows the user what changed in a file, in a tab beside the chat. Only \
                when the user asks to see or open something. To find something out yourself, use \
                your usual tools and answer in the chat.",
            input: placed_input(
                json!({
                    "file": file,
                    "changes": {
                        "type": "string",
                        "description": "\"all\" for everything not committed, which is the default, \"staged\", \"unstaged\", or a commit for what it changed."
                    }
                }),
                &["file"],
            ),
        },
        ToolSpec {
            name: "history_open",
            title: "Open the history",
            description: "Shows the user the project's commits in a tab, at one commit if given, \
                or the history of one file. Only when the user asks to see or open something. To \
                find something out yourself, use your usual tools and answer in the chat.",
            input: placed_input(
                json!({
                    "commit": {
                        "type": "string",
                        "description": "The commit to show: a hash, a tag or a branch."
                    },
                    "file": {
                        "type": "string",
                        "description": "A file, for its own history. Not together with \"commit\"."
                    }
                }),
                &[],
            ),
        },
        ToolSpec {
            name: "tab_list",
            title: "List tabs",
            description: "Says which tabs are open in the user's window, how they are arranged, \
                which are on show, and which lines the user has selected. Use it when the user \
                means something they are looking at, or before arranging tabs.",
            input: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: "tab_show",
            title: "Move a tab",
            description: "Moves an open tab, terminals and pages too: beside the chat, below \
                another, or behind the chat. Only when the user asks for it.",
            input: placed_input(json!({ "tab": tab }), &["tab"]),
        },
        ToolSpec {
            name: "tab_close",
            title: "Close a tab",
            description: "Closes a tab you opened. The user's own tabs are theirs to close. \
                Terminals and pages have tools of their own for it.",
            input: json!({
                "type": "object",
                "properties": { "tab": tab },
                "required": ["tab"]
            }),
        },
    ]
}

/// Does what was asked. None of it touches anything but the window, so the
/// user isn't asked.
pub(super) fn call(
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let work = match tool {
        "tab_list" => Ok(TabWork::List),
        "tab_show" => moving(arguments),
        "tab_close" => named(arguments).map(TabWork::Close),
        _ => return find_and_open(caller, tool, arguments, cx),
    };
    match work {
        Ok(work) => tell(&caller.conversation, work, cx),
        Err(why) => Task::ready(ToolAnswer::failed(why)),
    }
}

fn moving(arguments: &Value) -> Result<TabWork, String> {
    let to = Placing::read(arguments)?;
    if !to.is_given() {
        return Err("Give \"where\".".to_owned());
    }
    Ok(TabWork::Move {
        tab: named(arguments)?,
        to,
    })
}

fn named(arguments: &Value) -> Result<String, String> {
    text(arguments, "tab")
        .map(str::trim)
        .filter(|tab| !tab.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Give \"tab\", its id. tab_list says which there are.".to_owned())
}

/// Opens what `tool` names once the disk and git have been looked at.
fn find_and_open(
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let look = {
        let (root, tool, arguments) = (caller.root.clone(), tool.to_owned(), arguments.clone());
        cx.background_executor().spawn(async move {
            Ok::<_, String>(Opening {
                target: target(&root, &tool, &arguments)?,
                to: Placing::read(&arguments)?,
            })
        })
    };
    let conversation = caller.conversation.clone();
    cx.spawn(async move |this, cx| match look.await {
        Ok(opening) => {
            let opened = this.update(cx, |_, cx| open(&conversation, opening, cx));
            match opened {
                Ok(opened) => opened.await,
                Err(_) => ToolAnswer::failed(super::GONE),
            }
        }
        Err(why) => ToolAnswer::failed(why),
    })
}

/// What a call wants to be shown. Blocking.
fn target(root: &Path, tool: &str, arguments: &Value) -> Result<Target, String> {
    match tool {
        "file_open" => Ok(Target::File {
            path: file(root, arguments)?,
            lines: lines(arguments),
            notes: Vec::new(),
        }),
        "file_note" => Ok(Target::File {
            path: file(root, arguments)?,
            lines: None,
            notes: notes(arguments)?,
        }),
        "diff_open" => {
            let given = given_file(arguments)?;
            // One that was deleted has a diff too.
            let path = file(root, arguments).or_else(|why| inside(root, given).ok_or(why))?;
            let source = changes(root, &path, text(arguments, "changes"))?;
            Ok(Target::Diff { path, source })
        }
        "history_open" => {
            if given_file(arguments).is_ok() {
                return file(root, arguments).map(Target::FileHistory);
            }
            let commit = text(arguments, "commit")
                .map(str::trim)
                .filter(|commit| !commit.is_empty())
                .map(|commit| commit_named(root, commit))
                .transpose()?;
            if commit.is_none() && !git::in_repo(root) {
                return Err("The project is in no Git repository.".to_owned());
            }
            Ok(Target::History(commit))
        }
        _ => Err(format!("openAE has no tool called {tool}.")),
    }
}

fn given_file(arguments: &Value) -> Result<&str, String> {
    let file = text(arguments, "file").unwrap_or_default().trim();
    if file.is_empty() {
        return Err("Give \"file\", its path in the project.".to_owned());
    }
    Ok(file)
}

/// The project's file a call names, as the file tree spells it.
fn file(root: &Path, arguments: &Value) -> Result<PathBuf, String> {
    let given = given_file(arguments)?;
    let missing = || {
        format!(
            "There is no file \"{}\" in the project. Only files of the project can be opened.",
            visible(given)
        )
    };
    // Only looking at a network path already signs in to that computer.
    if cfg!(windows) && given.starts_with(['\\', '/']) {
        return Err(missing());
    }
    let real = |path: &Path| path.canonicalize().map_err(|_| missing());
    let found = real(&root.join(given))?;
    let path = found.strip_prefix(real(root)?).map_err(|_| missing())?;
    if found.is_file() {
        Ok(root.join(path))
    } else {
        Err(format!("\"{}\" is not a file.", visible(given)))
    }
}

/// Where a file that isn't there would be, if that is inside the project.
fn inside(root: &Path, given: &str) -> Option<PathBuf> {
    let given = Path::new(given);
    let given = given.strip_prefix(root).unwrap_or(given);
    given
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        .then(|| root.join(given))
}

fn number(arguments: &Value, name: &str) -> Option<u32> {
    let number = arguments.get(name).and_then(Value::as_u64)?;
    u32::try_from(number).ok().filter(|number| *number > 0)
}

fn lines(arguments: &Value) -> Option<(u32, u32)> {
    let from = number(arguments, "line")?;
    let to = number(arguments, "to_line").unwrap_or(from);
    Some((from.min(to), from.max(to)))
}

fn notes(arguments: &Value) -> Result<Vec<FileNote>, String> {
    let given = arguments.get("notes").and_then(Value::as_array);
    let notes: Vec<FileNote> = given
        .into_iter()
        .flatten()
        .filter_map(|note| {
            let line = number(note, "line")?;
            let words = text(note, "text")?.split_whitespace().collect::<Vec<_>>();
            let words = words.join(" ");
            (!words.is_empty()).then(|| FileNote {
                line,
                text: words.chars().take(LONGEST_NOTE).collect(),
            })
        })
        .take(MOST_NOTES)
        .collect();
    if notes.is_empty() {
        return Err("Give \"notes\": each with its \"line\" and \"text\".".to_owned());
    }
    Ok(notes)
}

/// Which diff of `path` is asked for. Blocking.
fn changes(root: &Path, path: &Path, wanted: Option<&str>) -> Result<DiffSource, String> {
    // The repo is the file's: a project can hold several.
    let folder = path.parent().filter(|folder| folder.is_dir());
    let folder = folder.unwrap_or(root);
    if !git::in_repo(folder) {
        return Err("The file is in no Git repository.".to_owned());
    }
    match wanted.map(str::trim).filter(|wanted| !wanted.is_empty()) {
        None => crate::workspace::changed_since(path)
            .ok_or_else(|| "Nothing in this file has changed since the last commit.".to_owned()),
        Some("all") => Ok(DiffSource::Head),
        Some("staged") => Ok(DiffSource::Staged),
        Some("unstaged") => Ok(DiffSource::Unstaged),
        Some(commit) => {
            let id = commit_named(folder, commit)?;
            Ok(DiffSource::Commit {
                id,
                parent: commit_named(folder, &format!("{}^", id.hex())).ok(),
            })
        }
    }
}

/// The commit `name` leads to in the repo at `folder`. Blocking.
fn commit_named(folder: &Path, name: &str) -> Result<CommitId, String> {
    let wanted = format!("{name}^{{commit}}");
    let args = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &wanted,
    ];
    git::cli::run_git(folder, &args, None)
        .ok()
        .and_then(|id| CommitId::from_hex(id.trim()))
        .ok_or_else(|| format!("There is no commit \"{}\" here.", visible(name)))
}

/// Opens a tab in the window of the chat's project. While that shows another
/// project, the tab waits for this one to come back.
pub(super) fn open(
    conversation: &str,
    opening: Opening,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let conversation = conversation.to_owned();
    let opened = ask(&conversation, TabWork::Open(opening.clone()), cx);
    cx.spawn(async move |this, cx| match opened.recv().await {
        Ok(given) => answer(given),
        Err(_) => {
            let kept = this.update(cx, |store, _| store.keep_tab(conversation, opening));
            match kept {
                Ok(()) => ToolAnswer::text(format!(
                    "The user is looking at another project or worktree now. The tab opens \
                     when they come back to this one.\n{PLAINLY}"
                )),
                Err(_) => ToolAnswer::failed(super::GONE),
            }
        }
    })
}

/// Has the window do `work`, and gives its answer.
fn tell(conversation: &str, work: TabWork, cx: &mut Context<ChatStore>) -> Task<ToolAnswer> {
    let done = ask(conversation, work, cx);
    cx.background_executor().spawn(async move {
        match done.recv().await {
            Ok(given) => answer(given),
            Err(_) => ToolAnswer::failed(
                "The user is looking at another project or worktree now, so this one's tabs can't be \
                 seen or moved.",
            ),
        }
    })
}

/// Moves the tab of a terminal or page that was just opened next to the tab
/// `to` names. Says where it went, or why it stayed where it was.
pub(super) fn place(
    conversation: &str,
    tab: String,
    to: Placing,
    cx: &mut Context<ChatStore>,
) -> Task<Option<String>> {
    if to.of.is_none() {
        return Task::ready(None);
    }
    let moved = ask(conversation, TabWork::Move { tab, to }, cx);
    cx.background_executor().spawn(async move {
        Some(match moved.recv().await {
            Ok(Ok(words)) => words,
            Ok(Err(why)) => format!("It is behind the chat: {why}"),
            Err(_) => return None,
        })
    })
}

fn answer(given: Result<String, String>) -> ToolAnswer {
    match given {
        Ok(words) => ToolAnswer::text(format!("{words}\n{PLAINLY}")),
        Err(why) => ToolAnswer::failed(why),
    }
}

/// Sends `work` to the window. Nothing comes back when no window shows the
/// project: the event goes unheard, and the way back is dropped with it.
fn ask(
    conversation: &str,
    work: TabWork,
    cx: &mut Context<ChatStore>,
) -> Receiver<Result<String, String>> {
    let (ask, answered) = TabAsk::new(conversation, work);
    cx.emit(ChatEvent::TabAsked(ask));
    answered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_the_project_are_opened() {
        let dir = assert_fs::TempDir::new().expect("a folder");
        let root = dir.path().join("app");
        std::fs::create_dir_all(root.join("src")).expect("made");
        std::fs::write(root.join("src/a.rs"), "a").expect("written");
        std::fs::write(dir.path().join("secret"), "s").expect("written");
        let found = |given: &str| file(&root, &json!({ "file": given })).ok();
        assert_eq!(found("src/a.rs"), Some(root.join("src/a.rs")));
        assert_eq!(found("src/../src/a.rs"), Some(root.join("src/a.rs")));
        for other in ["../secret", "src", "src/b.rs", "", "//server/share/a"] {
            assert_eq!(found(other), None, "{other}");
        }
        // One that was deleted still has a place, never one outside.
        assert_eq!(inside(&root, "src/b.rs"), Some(root.join("src/b.rs")));
        assert_eq!(inside(&root, "../secret"), None);
    }

    #[test]
    fn lines_and_notes_are_read() {
        assert_eq!(lines(&json!({ "line": 9, "to_line": 4 })), Some((4, 9)));
        assert_eq!(lines(&json!({ "line": 0 })), None);
        let given = json!({ "notes": [
            { "line": 3, "text": " two\n words " },
            { "line": 0, "text": "nowhere" },
            { "line": 4, "text": "  " },
        ]});
        let read = notes(&given).expect("one");
        assert_eq!(
            read,
            [FileNote {
                line: 3,
                text: "two words".to_owned()
            }]
        );
        assert!(notes(&json!({})).is_err());
    }
}
