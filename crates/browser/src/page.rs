//! One page: where it is, what it looks like and what it said.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use parking_lot::Mutex;
use serde_json::{Value, json};
use url::Url;

use crate::cdp::{Connection, Trouble};
use crate::engine::Engine;
use crate::picture::{Picture, Pictures};

/// How many console lines and requests are kept.
const MOST_LINES: usize = 500;

/// The longest console line kept.
const MOST_TEXT: usize = 4_000;

/// Something a page wants its owner to know.
pub enum Signal {
    /// There is a new picture. Sent once until [`Page::picture`] takes it.
    Picture,
    /// [`Page::state`] changed.
    Changed,
    /// The console has a new line.
    Console,
    /// The page opened another one.
    Opened(Arc<Page>, Signals),
    /// The page asks something and waits, or no longer does.
    Dialog(Option<Dialog>),
    /// The page is gone: it was closed, or the browser ended.
    Gone,
}

/// The signals of one page.
pub type Signals = UnboundedReceiver<Signal>;

/// The time between pictures of a page that moves by itself.
const ON_ITS_OWN: Duration = Duration::from_millis(33);
/// How long after a key or the mouse a page is shown as fast as it can be, so
/// scrolling and typing stay smooth.
const IN_USE: Duration = Duration::from_secs(1);

/// When pictures are asked for.
#[derive(Default)]
struct Pace {
    /// When the last one was, or will be.
    asked: Option<Instant>,
    /// When the mouse or a key last did something.
    used: Option<Instant>,
}

/// The room a page has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Across, in the page's own points.
    pub width: u32,
    /// Down, in the page's own points.
    pub height: u32,
    /// Pixels for each point.
    pub scale: f64,
    /// Behaves like a phone: touch, and a mobile layout.
    pub mobile: bool,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            scale: 1.,
            mobile: false,
        }
    }
}

/// Where a page is and what it does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// The address.
    pub url: String,
    /// The title it gave itself.
    pub title: String,
    /// It is loading.
    pub loading: bool,
    /// There is a page to go back to.
    pub can_go_back: bool,
    /// There is a page to go forward to.
    pub can_go_forward: bool,
    /// Why the last address didn't open.
    pub problem: Option<String>,
    /// Its program crashed; reloading starts it again.
    pub crashed: bool,
}

/// A box the page put up. It does nothing else until that is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    /// What it says.
    pub message: String,
    /// What answers it takes.
    pub kind: DialogKind,
}

/// The kinds of [`Dialog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogKind {
    /// It only wants to be seen.
    Alert,
    /// Yes or no.
    Confirm,
    /// Text, with this to start from.
    Prompt(String),
    /// Whether to leave the page and lose what was entered.
    Leave,
}

/// How serious a console line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// An error, or an exception nobody caught.
    Error,
    /// A warning.
    Warning,
    /// Anything else.
    Info,
}

/// A line of the page's console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Its number, counting from the page's start.
    pub number: usize,
    /// How serious it is.
    pub level: Level,
    /// What it says.
    pub text: String,
    /// Where it comes from, as `file:line`.
    pub source: Option<String>,
}

/// A request the page made.
#[derive(Debug, Clone)]
pub struct Request {
    id: String,
    started: Instant,
    /// `GET`, `POST`.
    pub method: String,
    /// The address.
    pub url: String,
    /// What it is for, such as `Document`, `Fetch` or `Script`.
    pub kind: String,
    /// The answer's status, once it came.
    pub status: Option<u16>,
    /// Why it failed.
    pub failed: Option<String>,
    /// How long it took, once it was over.
    pub took: Option<Duration>,
}

/// One page.
pub struct Page {
    /// Pages keep their browser running.
    engine: Arc<Engine>,
    pub(crate) connection: Arc<Connection>,
    target: String,
    session: String,
    signals: UnboundedSender<Signal>,
    state: Mutex<State>,
    viewport: Mutex<Viewport>,
    pictures: Pictures,
    pace: Mutex<Pace>,
    /// Held while pictures are started or stopped: a new size and someone
    /// looking may come at once.
    switching: smol::lock::Mutex<()>,
    dialog: Mutex<Option<Dialog>>,
    /// How many pages it is opening right now.
    pub(crate) opening: AtomicUsize,
    lines: Mutex<(usize, VecDeque<Line>)>,
    requests: Mutex<VecDeque<Request>>,
    /// The frame that is the page itself, not one inside it.
    main_frame: Mutex<String>,
    /// What an agent calls the elements it was shown.
    pub(crate) refs: Mutex<Vec<i64>>,
}

impl Page {
    pub(crate) async fn attach(
        engine: &Arc<Engine>,
        target: &str,
        viewport: Viewport,
    ) -> Result<(Arc<Self>, Signals), Trouble> {
        let connection = engine.connection.clone();
        let attached = engine
            .ask(
                "Target.attachToTarget",
                json!({ "targetId": target, "flatten": true }),
            )
            .await?;
        let session = attached["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let (tx, rx) = unbounded();
        let page = Arc::new(Self {
            engine: engine.clone(),
            connection: connection.clone(),
            target: target.to_owned(),
            session: session.clone(),
            signals: tx,
            state: Mutex::default(),
            viewport: Mutex::new(viewport),
            pictures: Pictures::default(),
            pace: Mutex::default(),
            switching: smol::lock::Mutex::default(),
            dialog: Mutex::default(),
            opening: AtomicUsize::new(0),
            lines: Mutex::default(),
            requests: Mutex::default(),
            main_frame: Mutex::default(),
            refs: Mutex::default(),
        });
        engine.remember(&page);
        let hears: Weak<Self> = Arc::downgrade(&page);
        connection.listen(
            &session,
            Arc::new(move |event, about| {
                if let Some(page) = hears.upgrade() {
                    page.hear(event, about);
                }
            }),
        );
        for domain in ["Page", "Runtime", "Log", "Network", "DOM"] {
            page.ask(&format!("{domain}.enable"), json!({})).await?;
        }
        page.apply_viewport().await?;
        let tree = page.ask("Page.getFrameTree", json!({})).await?;
        let frame = &tree["frameTree"]["frame"];
        *page.main_frame.lock() = frame["id"].as_str().unwrap_or_default().to_owned();
        page.state.lock().url = frame["url"].as_str().unwrap_or_default().to_owned();
        Ok((page, rx))
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    pub(crate) async fn ask(&self, method: &str, params: Value) -> Result<Value, Trouble> {
        self.connection.ask(&self.session, method, params).await
    }

    pub(crate) fn tell(&self, method: &str, params: Value) {
        if method.starts_with("Input.") {
            self.pace.lock().used = Some(Instant::now());
        }
        self.connection.tell(&self.session, method, params);
    }

    fn signal(&self, signal: Signal) {
        let _ = self.signals.unbounded_send(signal);
    }

    /// Where it is and what it does.
    pub fn state(&self) -> State {
        self.state.lock().clone()
    }

    /// Its address, when it is a whole one.
    pub fn url(&self) -> Option<Url> {
        Url::parse(&self.state.lock().url).ok()
    }

    /// What it asks and waits for.
    pub fn dialog(&self) -> Option<Dialog> {
        self.dialog.lock().clone()
    }

    /// The console since it last went somewhere, oldest first.
    pub fn console(&self) -> Vec<Line> {
        self.lines.lock().1.iter().cloned().collect()
    }

    /// The requests since it last went somewhere, oldest first.
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().iter().cloned().collect()
    }

    /// The newest picture, unless it was taken already.
    pub fn picture(&self) -> Option<Picture> {
        self.pictures.take()
    }

    /// Goes to `url`. It says when it is there through its state.
    pub async fn go(&self, url: &Url) -> Result<(), Trouble> {
        self.change(|state| {
            state.loading = true;
            state.problem = None;
            url.as_str().clone_into(&mut state.url);
        });
        let went = self
            .ask("Page.navigate", json!({ "url": url.as_str() }))
            .await;
        let problem = match &went {
            Ok(answer) => answer["errorText"].as_str().map(why_not),
            Err(error) => Some(error.to_string()),
        };
        if let Some(problem) = problem {
            self.change(|state| {
                state.loading = false;
                state.problem = Some(problem);
            });
        }
        self.look_at_history().await;
        went.map(drop)
    }

    /// Loads it again, also what it keeps.
    pub async fn reload(&self) -> Result<(), Trouble> {
        let state = self.state();
        // A page that never opened has nothing to load again.
        if (state.problem.is_some() || state.crashed)
            && let Ok(url) = Url::parse(&state.url)
        {
            self.change(|state| state.crashed = false);
            return self.go(&url).await;
        }
        self.ask("Page.reload", json!({ "ignoreCache": true }))
            .await
            .map(drop)
    }

    /// Stops loading.
    pub fn stop(&self) {
        self.tell("Page.stopLoading", json!({}));
        self.change(|state| state.loading = false);
    }

    /// Goes back, or forward.
    pub async fn step(&self, forward: bool) -> Result<(), Trouble> {
        let history = self.ask("Page.getNavigationHistory", json!({})).await?;
        let at = history["currentIndex"].as_i64().unwrap_or(0);
        let next = at + if forward { 1 } else { -1 };
        let entry = usize::try_from(next)
            .ok()
            .and_then(|next| history["entries"].get(next));
        let Some(entry) = entry else {
            return Ok(());
        };
        self.change(|state| state.problem = None);
        self.ask(
            "Page.navigateToHistoryEntry",
            json!({ "entryId": entry["id"] }),
        )
        .await
        .map(drop)
    }

    /// Gives the page this much room.
    pub async fn fit(&self, viewport: Viewport) -> Result<(), Trouble> {
        if std::mem::replace(&mut *self.viewport.lock(), viewport) == viewport {
            return Ok(());
        }
        self.apply_viewport().await?;
        if self.pictures.watched() {
            self.start_pictures().await?;
        }
        Ok(())
    }

    /// The room it has.
    pub fn viewport(&self) -> Viewport {
        *self.viewport.lock()
    }

    /// How many pixels its pictures have for each of its points.
    pub fn scale(&self) -> f64 {
        self.viewport().scale.min(self.engine.scale())
    }

    /// Whether the browser it was in stopped, and not only the page.
    pub fn stranded(&self) -> bool {
        self.engine.ended()
    }

    async fn apply_viewport(&self) -> Result<(), Trouble> {
        let room = self.viewport();
        self.ask(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": room.width,
                "height": room.height,
                "deviceScaleFactor": self.scale(),
                "mobile": room.mobile,
            }),
        )
        .await?;
        self.ask(
            "Emulation.setTouchEmulationEnabled",
            json!({ "enabled": room.mobile, "maxTouchPoints": 1 }),
        )
        .await
        .map(drop)
    }

    /// Whether someone looks at it. Only then are pictures made.
    pub async fn watch(&self, watched: bool) -> Result<(), Trouble> {
        if self.pictures.set_watched(watched) == watched {
            return Ok(());
        }
        if watched {
            self.start_pictures().await
        } else {
            let _switching = self.switching.lock().await;
            self.ask("Page.stopScreencast", json!({})).await.map(drop)
        }
    }

    async fn start_pictures(&self) -> Result<(), Trouble> {
        let _switching = self.switching.lock().await;
        if !self.pictures.watched() {
            return Ok(());
        }
        let room = self.viewport();
        let scale = self.scale();
        let pixels = |points: u32| (f64::from(points) * scale).ceil() as u32;
        let params = json!({
            // Without loss: text in a JPEG is blurred, and Chromium makes these
            // as fast.
            "format": "png",
            "maxWidth": pixels(room.width),
            "maxHeight": pixels(room.height),
        });
        self.ask("Page.stopScreencast", json!({})).await?;
        // A page that is just going somewhere can't be watched yet.
        let mut tries = 30;
        loop {
            match self.ask("Page.startScreencast", params.clone()).await {
                Err(Trouble::Refused(_)) if tries > 0 => {
                    tries -= 1;
                    smol::Timer::after(Duration::from_millis(100)).await;
                }
                other => return other.map(drop),
            }
        }
    }

    /// Answers the box the page put up.
    pub async fn answer(&self, accept: bool, text: Option<&str>) -> Result<(), Trouble> {
        let mut params = json!({ "accept": accept });
        if let Some(text) = text {
            params["promptText"] = text.into();
        }
        self.ask("Page.handleJavaScriptDialog", params)
            .await
            .map(drop)
    }

    /// Closes it.
    pub fn close(&self) {
        self.connection
            .tell("", "Target.closeTarget", json!({ "targetId": self.target }));
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock();
        let before = state.clone();
        change(&mut state);
        let changed = *state != before;
        drop(state);
        if changed {
            self.signal(Signal::Changed);
        }
    }

    async fn look_at_history(&self) {
        if let Ok(history) = self.ask("Page.getNavigationHistory", json!({})).await {
            let at = history["currentIndex"].as_u64().unwrap_or(0);
            let count = history["entries"].as_array().map_or(0, Vec::len) as u64;
            // The empty page every tab starts on is no place to go back to.
            let first = history.pointer("/entries/0/url").and_then(Value::as_str);
            let blank_first = u64::from(first == Some(crate::address::BLANK));
            let title = usize::try_from(at)
                .ok()
                .and_then(|at| history["entries"][at]["title"].as_str())
                .filter(|title| !title.is_empty());
            self.change(|state| {
                if let Some(title) = title {
                    title.clone_into(&mut state.title);
                }
                state.can_go_back = at > blank_first;
                state.can_go_forward = at + 1 < count;
            });
        }
    }

    pub(crate) fn titled(&self, title: &str) {
        self.change(|state| title.clone_into(&mut state.title));
    }

    pub(crate) fn gone(&self) {
        self.connection.forget(&self.session);
        self.signal(Signal::Gone);
    }

    /// This page opened `target`. Whoever calls it counted it in `opening`.
    pub(crate) async fn opened(&self, engine: &Arc<Engine>, target: &str) {
        let viewport = self.viewport();
        match Self::attach(engine, target, viewport).await {
            Ok((page, signals)) => {
                page.look_at_history().await;
                self.signal(Signal::Opened(page, signals));
            }
            Err(error) => host::log::warn("browser", format_args!("a new tab was lost: {error}")),
        }
        self.opening.fetch_sub(1, Ordering::AcqRel);
    }

    /// Lets Chromium make another picture. It waits for this after each one,
    /// so an animation nobody touches is slowed here: every picture is
    /// packed, sent, unpacked and put on the graphics card.
    fn ask_for_next(self: &Arc<Self>, session: Value) {
        let now = Instant::now();
        let wait = {
            let mut pace = self.pace.lock();
            let in_use = pace.used.is_some_and(|used| now - used < IN_USE);
            let next = match pace.asked {
                Some(asked) if !in_use => now.max(asked + ON_ITS_OWN),
                _ => now,
            };
            pace.asked = Some(next);
            next - now
        };
        let done = json!({ "sessionId": session });
        if wait.is_zero() {
            self.tell("Page.screencastFrameAck", done);
            return;
        }
        let page = self.clone();
        smol::spawn(async move {
            smol::Timer::after(wait).await;
            page.tell("Page.screencastFrameAck", done);
        })
        .detach();
    }

    /// What the page says, on the thread that reads the pipe.
    fn hear(self: &Arc<Self>, event: &str, about: &Value) {
        let main = |frame: &Value| frame.as_str() == Some(self.main_frame.lock().as_str());
        match event {
            "Page.screencastFrame" => {
                let page = self.clone();
                self.pictures.came(about, move || {
                    page.signal(Signal::Picture);
                });
                self.ask_for_next(about["sessionId"].clone());
            }
            "Page.frameStartedLoading" if main(&about["frameId"]) => {
                self.change(|state| state.loading = true);
            }
            "Page.frameStoppedLoading" if main(&about["frameId"]) => {
                self.change(|state| state.loading = false);
                self.soon_look_at_history();
            }
            "Page.frameNavigated" if about["frame"]["parentId"].is_null() => {
                let frame = &about["frame"];
                *self.main_frame.lock() = frame["id"].as_str().unwrap_or_default().to_owned();
                self.refs.lock().clear();
                let failed = frame["unreachableUrl"].as_str();
                let url = failed.or(frame["url"].as_str()).unwrap_or_default();
                self.change(|state| {
                    url.clone_into(&mut state.url);
                    state.crashed = false;
                    if failed.is_none() {
                        state.problem = None;
                    }
                });
                self.soon_look_at_history();
            }
            "Page.navigatedWithinDocument" if main(&about["frameId"]) => {
                let url = about["url"].as_str().unwrap_or_default();
                self.change(|state| url.clone_into(&mut state.url));
                self.soon_look_at_history();
            }
            "Page.javascriptDialogOpening" => {
                let kind = match about["type"].as_str().unwrap_or_default() {
                    "confirm" => DialogKind::Confirm,
                    "prompt" => DialogKind::Prompt(
                        about["defaultPrompt"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                    "beforeunload" => DialogKind::Leave,
                    _ => DialogKind::Alert,
                };
                let message = about["message"].as_str().unwrap_or_default().to_owned();
                self.set_dialog(Some(Dialog { message, kind }));
            }
            "Page.javascriptDialogClosed" => self.set_dialog(None),
            "Inspector.targetCrashed" => self.change(|state| {
                state.crashed = true;
                state.loading = false;
            }),
            "Runtime.consoleAPICalled" => self.said(about),
            "Runtime.exceptionThrown" => {
                let details = &about["exceptionDetails"];
                let text = details["exception"]["description"]
                    .as_str()
                    .or(details["text"].as_str())
                    .unwrap_or("An error nobody caught");
                self.line(Level::Error, text, place(details));
            }
            "Log.entryAdded" => {
                let entry = &about["entry"];
                let level = match entry["level"].as_str().unwrap_or_default() {
                    "error" => Level::Error,
                    "warning" => Level::Warning,
                    _ => Level::Info,
                };
                let text = entry["text"].as_str().unwrap_or_default();
                self.line(level, text, place(entry));
            }
            _ if event.starts_with("Network.") => self.traffic(event, about),
            _ => {}
        }
    }

    fn soon_look_at_history(self: &Arc<Self>) {
        let page = self.clone();
        smol::spawn(async move { page.look_at_history().await }).detach();
    }

    fn set_dialog(&self, dialog: Option<Dialog>) {
        self.dialog.lock().clone_from(&dialog);
        self.signal(Signal::Dialog(dialog));
    }

    /// The page wrote to its console.
    fn said(&self, about: &Value) {
        let level = match about["type"].as_str().unwrap_or_default() {
            "error" | "assert" => Level::Error,
            "warning" => Level::Warning,
            _ => Level::Info,
        };
        let words: Vec<String> = about["args"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| match (&value["value"], &value["description"]) {
                (Value::String(text), _) | (_, Value::String(text)) => text.clone(),
                (Value::Null, _) => value["type"].as_str().unwrap_or("null").to_owned(),
                (value, _) => value.to_string(),
            })
            .collect();
        let from = about.pointer("/stackTrace/callFrames/0");
        self.line(level, &words.join(" "), from.and_then(place));
    }

    fn line(&self, level: Level, text: &str, source: Option<String>) {
        let mut text = text.to_owned();
        if text.len() > MOST_TEXT {
            text.truncate(text.floor_char_boundary(MOST_TEXT));
            text.push('…');
        }
        let mut lines = self.lines.lock();
        lines.0 += 1;
        let number = lines.0;
        if lines.1.len() == MOST_LINES {
            lines.1.pop_front();
        }
        lines.1.push_back(Line {
            number,
            level,
            text,
            source,
        });
        drop(lines);
        self.signal(Signal::Console);
    }

    fn traffic(&self, event: &str, about: &Value) {
        let id = about["requestId"].as_str().unwrap_or_default();
        let mut requests = self.requests.lock();
        if event == "Network.requestWillBeSent" {
            let request = &about["request"];
            let kind = about["type"].as_str().unwrap_or("Other").to_owned();
            // The page itself goes somewhere: what it asked for is past.
            if kind == "Document" && about["frameId"].as_str() == Some(&*self.main_frame.lock()) {
                requests.clear();
                self.lines.lock().1.clear();
                self.signal(Signal::Console);
            }
            if requests.len() == MOST_LINES {
                requests.pop_front();
            }
            requests.push_back(Request {
                id: id.to_owned(),
                started: Instant::now(),
                method: request["method"].as_str().unwrap_or_default().to_owned(),
                url: request["url"].as_str().unwrap_or_default().to_owned(),
                kind,
                status: None,
                failed: None,
                took: None,
            });
            return;
        }
        let Some(request) = requests.iter_mut().rev().find(|request| request.id == id) else {
            return;
        };
        match event {
            "Network.responseReceived" => {
                let status = about["response"]["status"].as_u64();
                request.status = status.and_then(|status| u16::try_from(status).ok());
            }
            "Network.loadingFinished" => request.took = Some(request.started.elapsed()),
            "Network.loadingFailed" => {
                request.took = Some(request.started.elapsed());
                let why = about["errorText"].as_str().unwrap_or("failed");
                request.failed = Some(why.to_owned());
            }
            _ => {}
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.connection.forget(&self.session);
        self.close();
    }
}

/// `file:line` of a console line, counted from 1.
fn place(about: &Value) -> Option<String> {
    let url = about["url"].as_str().filter(|url| !url.is_empty())?;
    let line = about["lineNumber"].as_u64().map_or(1, |line| line + 1);
    Some(format!("{url}:{line}"))
}

/// Chromium's name for why an address didn't open, in words.
fn why_not(error: &str) -> String {
    match error {
        "net::ERR_CONNECTION_REFUSED" => {
            "Nothing answers at this address. Is the server running?".to_owned()
        }
        "net::ERR_NAME_NOT_RESOLVED" => "There is no such site.".to_owned(),
        "net::ERR_INTERNET_DISCONNECTED" => "This computer is offline.".to_owned(),
        "net::ERR_CONNECTION_TIMED_OUT" => "The site took too long to answer.".to_owned(),
        "net::ERR_EMPTY_RESPONSE" => "The server answered with nothing.".to_owned(),
        "net::ERR_ABORTED" => "It was stopped, or is a download.".to_owned(),
        error if error.starts_with("net::ERR_CERT") => {
            format!("The site's certificate can't be trusted ({error}).")
        }
        error => format!("It didn't open ({error})."),
    }
}
