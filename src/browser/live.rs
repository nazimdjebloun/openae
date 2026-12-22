//! One open page, as its tab and agents see it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use browser::{Dialog, Level, Page, Signal, Signals, State, Url, Viewport};
use futures::StreamExt as _;
use futures::channel::oneshot;
use gpui_kit::prelude::*;
use gpui_kit::{Entity, EventEmitter, RenderImage, SharedString, Task};
use image::{Frame, RgbaImage};

use super::engine::{Setup, browser as the_browser};
use super::list;
use crate::agent_tools::{Given, Owner, Place};
use crate::ui::tokens::browser as look;

/// How long a new size has to last before the page takes it.
const SETTLE: Duration = Duration::from_millis(60);

/// How many pictures may go unseen before no more are made.
const UNSEEN: u8 = 3;

/// The room a page gets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Room {
    /// All its tab has.
    #[default]
    Fill,
    /// A phone's.
    Phone,
    /// A tablet's.
    Tablet,
    /// A laptop's.
    Desktop,
}

impl Room {
    pub(crate) const ALL: [Self; 4] = [Self::Fill, Self::Phone, Self::Tablet, Self::Desktop];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill the tab",
            Self::Phone => "Phone (390 × 844)",
            Self::Tablet => "Tablet (820 × 1180)",
            Self::Desktop => "Desktop (1440 × 900)",
        }
    }

    /// The name agents give it.
    pub(crate) fn named(name: &str) -> Option<Self> {
        match name {
            "fill" => Some(Self::Fill),
            "phone" => Some(Self::Phone),
            "tablet" => Some(Self::Tablet),
            "desktop" => Some(Self::Desktop),
            _ => None,
        }
    }

    fn size(self) -> Option<(u32, u32)> {
        match self {
            Self::Fill => None,
            Self::Phone => Some((390, 844)),
            Self::Tablet => Some((820, 1180)),
            Self::Desktop => Some((1440, 900)),
        }
    }

    /// How much smaller than it is a page of `points` is shown in a tab with
    /// `room`. Never enlarged.
    pub(super) fn factor(self, room: (f32, f32), points: (f32, f32)) -> f32 {
        if self == Self::Fill {
            return 1.;
        }
        let margin = f32::from(look::margin());
        let fits = |room: f32, needs: f32| (room.floor() - margin * 2.).max(1.) / needs.max(1.);
        fits(room.0, points.0).min(fits(room.1, points.1)).min(1.)
    }
}

/// What a page tells its tab.
pub(crate) enum PageEvent {
    /// It is gone, and its tab goes too.
    Ended,
    /// It opened another page, which needs a tab.
    Opened(Entity<WebPage>),
}

/// See the module's docs. It starts when it is first shown or an agent uses
/// it, so restored tabs cost nothing until they are looked at.
pub(crate) struct WebPage {
    id: SharedString,
    /// The project it belongs to.
    root: PathBuf,
    owner: Owner,
    /// Whether agents may use this one, when the user said so for it alone.
    shared: Option<bool>,
    /// The chats the user sent it to.
    given: Given,
    /// Where an agent wants its tab, and the conversation that is for.
    place: Option<(String, Place)>,
    /// Where to go first.
    address: Option<Url>,
    page: Option<Arc<Page>>,
    opening: Option<Task<()>>,
    /// Who waits for it to be open.
    waiting: Vec<oneshot::Sender<Result<Arc<Page>, SharedString>>>,
    /// Why it couldn't be opened at all.
    problem: Option<SharedString>,
    state: State,
    dialog: Option<Dialog>,
    /// In the console.
    errors: usize,
    picture: Option<Arc<RenderImage>>,
    /// Pictures that came since its tab last drew one.
    unseen: u8,
    watched: bool,
    room: Room,
    /// What its tab has room for, and the screen's scale.
    tab_room: Option<(u32, u32, f64)>,
    fitting: Option<Task<()>>,
    signals: Option<Task<()>>,
}

impl EventEmitter<PageEvent> for WebPage {}

impl WebPage {
    pub(super) fn new(id: SharedString, root: PathBuf, address: Option<Url>, owner: Owner) -> Self {
        Self {
            id,
            root,
            owner,
            shared: None,
            given: Given::default(),
            place: None,
            address,
            page: None,
            opening: None,
            waiting: Vec::new(),
            problem: None,
            state: State::default(),
            dialog: None,
            errors: 0,
            picture: None,
            unseen: 0,
            watched: false,
            room: Room::default(),
            tab_room: None,
            fitting: None,
            signals: None,
        }
    }

    pub(crate) fn id(&self) -> &SharedString {
        &self.id
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn owner(&self) -> &Owner {
        &self.owner
    }

    /// The short name agents know it by, such as `p3`.
    pub(crate) fn handle(&self) -> String {
        let number = self.id.rsplit('-').next().unwrap_or_default();
        format!("p{number}")
    }

    /// The user's say on whether agents may use this page, if they gave one
    /// for it alone.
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

    /// The page itself, once it is open.
    pub(crate) fn page(&self) -> Option<&Arc<Page>> {
        self.page.as_ref()
    }

    pub(crate) fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    pub(crate) fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    pub(crate) fn room(&self) -> Room {
        self.room
    }

    pub(super) fn picture(&self) -> Option<&Arc<RenderImage>> {
        self.picture.as_ref()
    }

    /// Where it is, or is about to go. `None` on an empty page.
    pub(crate) fn url(&self) -> Option<Url> {
        let shown = Url::parse(&self.state.url).ok();
        shown
            .filter(|url| url.as_str() != browser::address::BLANK)
            .or_else(|| self.address.clone())
    }

    /// Its tab's label.
    pub(crate) fn label(&self) -> SharedString {
        let title = self.state.title.trim();
        if !title.is_empty() && title != browser::address::BLANK {
            return title.to_owned().into();
        }
        match self.url() {
            Some(url) => browser::address::site(&url).into(),
            None => "New page".into(),
        }
    }

    /// Errors in the console since the page went where it is.
    pub(crate) fn errors(&self) -> usize {
        self.errors
    }

    /// The page, opened now unless it is open already.
    pub(crate) fn opened(
        &mut self,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Arc<Page>, SharedString>> {
        let (tx, rx) = oneshot::channel();
        match &self.page {
            Some(page) => {
                let _ = tx.send(Ok(page.clone()));
            }
            None => {
                self.waiting.push(tx);
                self.start(cx);
            }
        }
        rx
    }

    /// Opens the page, unless it is open.
    pub(super) fn start(&mut self, cx: &mut Context<Self>) {
        if self.page.is_some() || self.opening.is_some() {
            return;
        }
        self.problem = None;
        // The tab offers to download it.
        if !matches!(the_browser(cx).read(cx).setup(), Setup::Ready(_)) {
            for waiting in self.waiting.drain(..) {
                let _ = waiting.send(Err("The browser hasn't been downloaded yet.".into()));
            }
            return;
        }
        let agents = self.owner != Owner::User;
        let (root, viewport) = (self.root.clone(), self.viewport());
        let opened =
            the_browser(cx).update(cx, |browser, cx| browser.open(&root, agents, viewport, cx));
        self.opening = Some(cx.spawn(async move |this, cx| {
            let opened = opened.await;
            this.update(cx, |this, cx| {
                this.opening = None;
                match opened {
                    Ok((page, signals)) => {
                        this.adopt(page, signals, cx);
                        if let Some(url) = this.address.take() {
                            this.go(url, cx);
                        }
                    }
                    Err(problem) => {
                        for waiting in this.waiting.drain(..) {
                            let _ = waiting.send(Err(problem.clone()));
                        }
                        this.problem = Some(problem);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Takes over an open page.
    fn adopt(&mut self, page: Arc<Page>, mut signals: Signals, cx: &mut Context<Self>) {
        self.state = page.state();
        self.watched = false;
        self.signals = Some(cx.spawn(async move |this, cx| {
            while let Some(signal) = signals.next().await {
                if this.update(cx, |this, cx| this.hear(signal, cx)).is_err() {
                    break;
                }
            }
        }));
        for waiting in self.waiting.drain(..) {
            let _ = waiting.send(Ok(page.clone()));
        }
        self.page = Some(page);
        // Its tab may have been resized while it was opening.
        self.fit_soon(cx);
    }

    fn hear(&mut self, signal: Signal, cx: &mut Context<Self>) {
        let Some(page) = self.page.clone() else {
            return;
        };
        match signal {
            Signal::Picture => {
                let Some(picture) = page.picture() else {
                    return;
                };
                self.unseen = self.unseen.saturating_add(1);
                if self.unseen > UNSEEN {
                    self.watch(false, cx);
                }
                let pixels = RgbaImage::from_raw(picture.width, picture.height, picture.bgra);
                let Some(pixels) = pixels else {
                    return;
                };
                let image = Arc::new(RenderImage::new(vec![Frame::new(pixels)]));
                if let Some(old) = self.picture.replace(image) {
                    cx.drop_image(old, None);
                }
            }
            Signal::Changed => self.state = page.state(),
            Signal::Console => {
                let lines = page.console();
                let errors = lines.iter().filter(|line| line.level == Level::Error);
                self.errors = errors.count();
            }
            Signal::Dialog(dialog) => self.dialog = dialog,
            Signal::Opened(page, signals) => {
                let id = list::new_id(cx);
                let (root, owner) = (self.root.clone(), self.owner.clone());
                let (shared, given) = (self.shared, self.given.clone());
                let new = cx.new(|cx| {
                    let mut new = Self::new(id, root, None, owner);
                    new.shared = shared;
                    new.given = given;
                    new.adopt(page, signals, cx);
                    new
                });
                list::keep(&new, cx);
                cx.emit(PageEvent::Opened(new));
            }
            Signal::Gone => {
                // A page that closes itself takes its tab along. When the
                // whole browser stopped, the tab stays to start over.
                if page.stranded() {
                    self.forget_page(cx);
                    self.problem = Some("The browser stopped.".into());
                } else {
                    self.end(cx);
                }
            }
        }
        cx.notify();
    }

    fn forget_page(&mut self, cx: &mut Context<Self>) {
        self.address = self.url();
        self.page = None;
        self.dialog = None;
        self.errors = 0;
        self.watched = false;
        self.fitting = None;
        self.state.loading = false;
        if let Some(old) = self.picture.take() {
            cx.drop_image(old, None);
        }
    }

    /// Goes to `url`, opening the page first when it has to.
    pub(crate) fn go(&mut self, url: Url, cx: &mut Context<Self>) {
        match self.page.clone() {
            Some(page) => run(cx, async move { page.go(&url).await }),
            None => {
                self.address = Some(url);
                self.start(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        match self.page.clone() {
            Some(page) => run(cx, async move { page.reload().await }),
            None => self.start(cx),
        }
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = &self.page {
            page.stop();
        }
        cx.notify();
    }

    pub(super) fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(page) = self.page.clone() {
            run(cx, async move { page.step(forward).await });
        }
    }

    pub(super) fn answer(&mut self, accept: bool, text: Option<String>, cx: &mut Context<Self>) {
        if let Some(page) = self.page.clone() {
            run(
                cx,
                async move { page.answer(accept, text.as_deref()).await },
            );
        }
    }

    /// Closes the page and has its tab close.
    pub(super) fn end(&mut self, cx: &mut Context<Self>) {
        self.signals = None;
        self.opening = None;
        self.forget_page(cx);
        let id = self.id.clone();
        cx.defer(move |cx| list::close(&id, cx));
        cx.emit(PageEvent::Ended);
        cx.notify();
    }

    /// Its tab draws it, with this much room.
    pub(super) fn drawn(&mut self, room: (u32, u32, f64), cx: &mut Context<Self>) {
        self.unseen = 0;
        if self.tab_room != Some(room) {
            self.tab_room = Some(room);
            self.fit_soon(cx);
        }
        if self.page.is_some() {
            self.watch(true, cx);
        } else if self.problem.is_none() && self.address.is_some() {
            self.start(cx);
        }
    }

    fn watch(&mut self, watched: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.watched, watched) == watched {
            return;
        }
        if let Some(page) = self.page.clone() {
            run(cx, async move { page.watch(watched).await });
        }
    }

    pub(crate) fn set_room(&mut self, room: Room, cx: &mut Context<Self>) {
        self.room = room;
        self.fit_soon(cx);
        cx.notify();
    }

    /// The size the page has, or is about to.
    pub(crate) fn viewport(&self) -> Viewport {
        let (mut width, mut height, mut scale) = self.tab_room.unwrap_or((1280, 800, 1.));
        if let Some(device) = self.room.size() {
            // Drawn at the size it is shown: shrinking a picture of it blurs
            // the text.
            let points = |(across, down): (u32, u32)| (across as f32, down as f32);
            scale *= f64::from(self.room.factor(points((width, height)), points(device)));
            (width, height) = device;
        }
        Viewport {
            width: width.max(1),
            height: height.max(1),
            scale,
            mobile: self.room == Room::Phone,
        }
    }

    /// Resizes the page once its tab has stopped changing size.
    fn fit_soon(&mut self, cx: &mut Context<Self>) {
        self.fitting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.fitting = None;
                let viewport = this.viewport();
                if let Some(page) = this.page.clone() {
                    run(cx, async move { page.fit(viewport).await });
                }
            })
            .ok();
        }));
    }
}

/// Has a page do something in the background. What goes wrong shows on the
/// page itself, or was about one that is gone.
fn run(
    cx: &mut Context<WebPage>,
    work: impl Future<Output = Result<(), browser::Trouble>> + Send + 'static,
) {
    cx.background_executor()
        .spawn(async move {
            if let Err(error) = work.await {
                host::log::warn("browser", format_args!("{error}"));
            }
        })
        .detach();
}
