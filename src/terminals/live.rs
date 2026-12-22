//! One running terminal: its shell, and what a tab or an agent wants to know
//! about it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{ClipboardItem, EventEmitter, SharedString, Task};
use parking_lot::Mutex;
use terminal::{GridSize, Launch, Reader, Session, Signal, Signals};

use crate::agent_tools::{Given, Owner, Place};

/// How long after output the running program is looked up. Also how often a
/// terminal that isn't on show hears about output.
const LOOK_AFTER: Duration = Duration::from_millis(500);

/// The size of a terminal nobody has looked at yet.
const UNSEEN: (u16, u16) = (120, 30);

/// The shell ended.
pub(crate) struct Ended;

/// See the module's docs. It starts its shell when it is first shown or
/// written to, so restored tabs cost nothing until they are looked at.
pub(crate) struct Terminal {
    id: SharedString,
    /// The project it belongs to.
    root: PathBuf,
    launch: Launch,
    owner: Owner,
    /// What the agent that opened it calls it.
    name: Option<SharedString>,
    /// Whether agents may use this one, when the user said so for it alone.
    shared: Option<bool>,
    /// The chats the user sent it to.
    given: Given,
    /// Where an agent wants its tab, and the conversation that is for.
    place: Option<(String, Place)>,
    /// How far each chat's agent has read.
    readers: HashMap<String, Arc<Mutex<Reader>>>,
    /// How far each had read when it last typed, until it reads on.
    typed_at: HashMap<String, Reader>,
    /// It was closed, so its tab goes too.
    closed: bool,
    session: Option<Arc<Session>>,
    starting: Option<Task<()>>,
    /// Why the shell couldn't be started.
    problem: Option<SharedString>,
    /// Typed before the shell was ready.
    waiting: Vec<u8>,
    size: GridSize,
    title: Option<SharedString>,
    running: Option<SharedString>,
    /// The shell ended, with its exit code when known.
    exit: Option<Option<i32>>,
    /// The bell rang since the user last looked.
    rang: bool,
    signals: Option<Task<()>>,
    look: Option<Task<()>>,
}

impl EventEmitter<Ended> for Terminal {}

impl Terminal {
    pub(super) fn new(id: SharedString, root: PathBuf, launch: Launch, owner: Owner) -> Self {
        Self {
            id,
            root,
            launch,
            owner,
            name: None,
            shared: None,
            given: Given::default(),
            place: None,
            readers: HashMap::new(),
            typed_at: HashMap::new(),
            closed: false,
            session: None,
            starting: None,
            problem: None,
            waiting: Vec::new(),
            size: GridSize::new(UNSEEN.0, UNSEEN.1),
            title: None,
            running: None,
            exit: None,
            rang: false,
            signals: None,
            look: None,
        }
    }

    pub(crate) fn id(&self) -> &SharedString {
        &self.id
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// What it was started with.
    pub(crate) fn launch(&self) -> &Launch {
        &self.launch
    }

    pub(crate) fn owner(&self) -> &Owner {
        &self.owner
    }

    /// The short name agents know it by, such as `t3`.
    pub(crate) fn handle(&self) -> String {
        let number = self.id.rsplit('-').next().unwrap_or_default();
        format!("t{number}")
    }

    pub(crate) fn set_name(&mut self, name: Option<SharedString>) {
        self.name = name;
    }

    /// The user's say on whether agents may use this terminal, if they gave
    /// one for it alone.
    pub(crate) fn shared(&self) -> Option<bool> {
        self.shared
    }

    /// Where an agent wants its tab, and the conversation that is for.
    pub(crate) fn place(&self) -> Option<&(String, Place)> {
        self.place.as_ref()
    }

    pub(crate) fn set_place(&mut self, conversation: &str, place: Place) {
        self.place = Some((conversation.to_owned(), place));
    }

    /// The chats the user sent it to.
    pub(crate) fn given(&self) -> &Given {
        &self.given
    }

    /// The user sent it to the agent of `conversation`, called `chat`.
    pub(crate) fn give(&mut self, conversation: &str, chat: &SharedString, cx: &mut Context<Self>) {
        self.given.to(conversation, chat);
        cx.notify();
    }

    pub(crate) fn share(&mut self, shared: bool, cx: &mut Context<Self>) {
        self.shared = Some(shared);
        if !shared {
            self.given.clear();
        }
        cx.notify();
    }

    /// How far the agent of `conversation` has read.
    pub(crate) fn reader(&mut self, conversation: &str) -> Arc<Mutex<Reader>> {
        self.readers
            .entry(conversation.to_owned())
            .or_default()
            .clone()
    }

    /// The same, as that agent types.
    pub(crate) fn typing(&mut self, conversation: &str) -> Arc<Mutex<Reader>> {
        let reader = self.reader(conversation);
        self.typed_at
            .insert(conversation.to_owned(), reader.lock().clone());
        reader
    }

    /// How far that agent had read when it last typed, if it hasn't read or
    /// waited since.
    pub(crate) fn typed_at(&mut self, conversation: &str) -> Option<Reader> {
        self.typed_at.remove(conversation)
    }

    /// Whether its tab has nothing left to show: it was closed, or the user
    /// ended its shell. What an agent ran stays, so it can be read.
    pub(super) fn done_with(&self) -> bool {
        self.closed || (self.owner == Owner::User && self.exit == Some(Some(0)))
    }

    /// Stops the shell and has its tab close.
    pub(super) fn end(&mut self, cx: &mut Context<Self>) {
        self.closed = true;
        self.session = None;
        self.starting = None;
        self.signals = None;
        self.look = None;
        self.running = None;
        cx.emit(Ended);
        cx.notify();
    }

    /// The shell, once it has started.
    pub(crate) fn session(&self) -> Option<&Arc<Session>> {
        self.session.as_ref()
    }

    pub(crate) fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    /// The program running in the shell, as of the last look.
    pub(crate) fn running(&self) -> Option<&SharedString> {
        self.running.as_ref()
    }

    /// Whether the shell ended, and with which code when that is known.
    pub(crate) fn exit(&self) -> Option<Option<i32>> {
        self.exit
    }

    pub(crate) fn rang(&self) -> bool {
        self.rang
    }

    /// The user is looking at it.
    pub(super) fn seen(&mut self, cx: &mut Context<Self>) {
        if self.rang {
            self.rang = false;
            cx.notify();
        }
    }

    /// Its tab's label: the name an agent gave it, the title its program
    /// set, or the shell's name.
    pub(crate) fn label(&self) -> SharedString {
        self.name
            .clone()
            .or_else(|| self.title.clone())
            .unwrap_or_else(|| self.launch.shell_name().into())
    }

    /// A name for it that nothing printed in it chose.
    pub(crate) fn plain_name(&self) -> String {
        self.name
            .as_ref()
            .or(self.running.as_ref())
            .map_or_else(|| self.launch.shell_name(), ToString::to_string)
    }

    /// Makes the screen this big, starting the shell if it hasn't been.
    pub(super) fn fit(&mut self, size: GridSize, cx: &mut Context<Self>) {
        self.size = size;
        match &self.session {
            Some(session) => session.resize(size),
            None => self.start(cx),
        }
    }

    /// Starts the shell, unless it has been already.
    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        if self.session.is_some()
            || self.starting.is_some()
            || self.problem.is_some()
            || self.closed
        {
            return;
        }
        let (launch, size) = (self.launch.clone(), self.size);
        let started = cx
            .background_executor()
            .spawn(async move { Session::start(&launch, size) });
        self.starting = Some(cx.spawn(async move |this, cx| {
            let started = started.await;
            this.update(cx, |this, cx| {
                this.starting = None;
                match started {
                    Ok((session, signals)) => this.adopt(session, signals, cx),
                    Err(error) => {
                        host::log::error("terminal", format_args!("couldn't start: {error}"));
                        this.problem = Some(format!("Couldn't start the shell: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Starts a new shell in the place of one that ended or never started.
    pub(super) fn restart(&mut self, cx: &mut Context<Self>) {
        self.session = None;
        self.signals = None;
        self.look = None;
        self.problem = None;
        self.exit = None;
        self.title = None;
        self.running = None;
        self.start(cx);
        cx.notify();
    }

    fn adopt(&mut self, session: Session, mut signals: Signals, cx: &mut Context<Self>) {
        // The tab may have been resized while the shell was starting.
        session.resize(self.size);
        if !self.waiting.is_empty() {
            session.write(std::mem::take(&mut self.waiting));
        }
        self.session = Some(Arc::new(session));
        self.signals = Some(cx.spawn(async move |this, cx| {
            while let Some(signal) = signals.next().await {
                if this.update(cx, |this, cx| this.hear(signal, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn hear(&mut self, signal: Signal, cx: &mut Context<Self>) {
        match signal {
            Signal::Output => self.look_soon(cx),
            Signal::Title(title) => {
                self.title = title.as_deref().and_then(tidy_title).map(Into::into);
            }
            Signal::Bell => self.rang = true,
            Signal::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Signal::Exited(code) => {
                self.exit = Some(code);
                self.running = None;
                self.look = None;
                cx.emit(Ended);
            }
        }
        cx.notify();
    }

    /// Looks up what runs in the shell shortly: a program that starts or
    /// ends prints something, if only the prompt.
    fn look_soon(&mut self, cx: &mut Context<Self>) {
        if self.look.is_some() || self.exit.is_some() {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        self.look = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOK_AFTER).await;
            let running = cx
                .background_executor()
                .spawn(async move {
                    session.keep_telling();
                    session.running()
                })
                .await;
            this.update(cx, |this, cx| {
                this.look = None;
                let running = running.map(SharedString::from);
                if this.running != running && this.exit.is_none() {
                    this.running = running;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Sends `bytes` as if typed. Waits for the shell when it is still
    /// starting, and starts it when it isn't.
    pub(crate) fn write(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        match &self.session {
            Some(session) => session.write(bytes),
            None => {
                self.waiting.extend(bytes);
                self.start(cx);
            }
        }
        cx.notify();
    }

    /// Pastes `text`.
    pub(crate) fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        match &self.session {
            Some(session) => session.paste(text),
            None => {
                self.waiting.extend(terminal::keys::paste(text, false));
                self.start(cx);
            }
        }
        cx.notify();
    }
}

/// A title as a tab can show it. Windows titles a console with its program's
/// whole path; the name is enough.
fn tidy_title(title: &str) -> Option<String> {
    let title = title.trim();
    let program = title
        .get(title.len().saturating_sub(4)..)
        .is_some_and(|end| end.eq_ignore_ascii_case(".exe"))
        && title.contains(['\\', '/']);
    let shown = if program {
        let name = title.rsplit(['\\', '/']).next().unwrap_or(title);
        &name[..name.len() - 4]
    } else {
        title
    };
    (!shown.is_empty()).then(|| shown.to_owned())
}

#[cfg(test)]
mod tests {
    use super::tidy_title;

    #[test]
    fn a_program_path_is_shortened_to_its_name() {
        let title = r"C:\Program Files\PowerShell\7\pwsh.exe";
        assert_eq!(tidy_title(title).as_deref(), Some("pwsh"));
        assert_eq!(tidy_title("vim notes.md").as_deref(), Some("vim notes.md"));
        assert_eq!(tidy_title("  "), None);
    }
}
