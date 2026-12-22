//! A web page in a tab: its toolbar, and what is under it (`body`).

use browser::{Button as MouseKey, DialogKind, Url, address};
use gpui_kit::assets::IconName;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable,
    Pixels, Point, ScrollHandle, SharedString, Subscription, Task, Window, div,
};

use super::engine::browser as the_browser;
use super::input::Drawn;
use super::list;
use super::live::{PageEvent, Room, WebPage};
use crate::agent_tools::{Owner, sharing_line};
use crate::commands::{
    BROWSER_CONTEXT, BrowserAddress, BrowserBack, BrowserConsole, BrowserCopy, BrowserCut,
    BrowserForward, BrowserPaste, BrowserReload,
};
use crate::tab::{TabActivated, TabPanel, tab_icon};
use crate::terminals;
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::{self, color, size, space, text};

/// What a page's tab asks the workspace to do.
pub(crate) enum BrowserAsks {
    /// Close it: the page is gone.
    Close,
    /// Open a tab for a page this one opened.
    Open(Entity<WebPage>),
}

/// See the module's docs.
pub(crate) struct BrowserPanel {
    pub(super) page: Entity<WebPage>,
    /// Focused while the page itself has the keyboard.
    pub(super) focus: FocusHandle,
    pub(super) address: Entity<InputState>,
    /// What the address field said last, unless the user is typing in it.
    shown: String,
    /// What is wrong with the address that was typed.
    pub(super) complaint: Option<SharedString>,
    /// The user's answer to a page that asks for text.
    pub(super) answer: Entity<InputState>,
    pub(super) drawn: Option<Drawn>,
    /// Text an input method hasn't finished.
    pub(super) composing: String,
    /// Keys the page knows are down.
    pub(super) down: Vec<String>,
    /// The mouse button held on the page, and which click in a row it is.
    pub(super) pressed: Option<(MouseKey, usize)>,
    /// Where the user last clicked.
    pub(super) typed_at: Point<Pixels>,
    pub(super) pointer: CursorStyle,
    pub(super) wants_pointer: Option<(f64, f64)>,
    pub(super) asking_pointer: Option<Task<()>>,
    pub(super) console: bool,
    pub(super) console_scroll: ScrollHandle,
    /// How many lines the console had, to follow new ones.
    pub(super) console_seen: usize,
    /// Dev servers the project's terminals say are running.
    pub(super) servers: Vec<Url>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for BrowserPanel {}
impl EventEmitter<TabActivated> for BrowserPanel {}
impl EventEmitter<BrowserAsks> for BrowserPanel {}

impl Focusable for BrowserPanel {
    /// An empty tab starts in its address field.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.page.read(cx).url().is_none() {
            self.address.focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }
}

impl BasePanel for BrowserPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "browser"
    }

    /// The address only when it is on this computer: the sites the user
    /// visits are nobody's to read in a file. The id finds the page again
    /// while openAE is running.
    fn dump(&self, cx: &App) -> PanelState {
        let page = self.page.read(cx);
        let address = page
            .url()
            .filter(|_| *page.owner() == Owner::User)
            .filter(address::is_local);
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!({
            "page": page.id().as_ref(),
            "address": address.map(|url| url.to_string()),
        }));
        state
    }
}

impl TabPanel for BrowserPanel {
    fn tab_face(&self, cx: &App) -> (SharedString, AnyElement) {
        let page = self.page.read(cx);
        let icon = if page.state().loading {
            glyph("browser-loading", Glyph::Read, 14., color::accent()).into_any_element()
        } else {
            tab_icon(IconName::Globe).into_any_element()
        };
        (page.label(), icon)
    }

    fn tab_trailing(&self, cx: &App) -> Option<AnyElement> {
        let page = self.page.read(cx);
        let agents =
            *page.owner() != Owner::User || !page.given().is_empty() || list::shared(page, cx);
        agents.then(|| {
            Icon::new(IconName::Bot)
                .size(size::icon_sm())
                .text_color(color::text_tertiary())
                .into_any_element()
        })
    }
}

impl BrowserPanel {
    pub(crate) fn new(page: Entity<WebPage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("Address, such as localhost:3000"));
        let answer = cx.new(|cx| InputState::new(window, cx));
        let browser = the_browser(cx);
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.on_focus_out(&focus, window, |this, _, _, cx| this.let_go(cx)),
            cx.observe_in(&page, window, |this, _, window, cx| {
                this.page_changed(window, cx);
                cx.notify();
            }),
            cx.subscribe(&page, |_, _, event, cx| match event {
                PageEvent::Ended => cx.emit(BrowserAsks::Close),
                PageEvent::Opened(page) => cx.emit(BrowserAsks::Open(page.clone())),
            }),
            cx.observe(&browser, |_, _, cx| cx.notify()),
            cx.subscribe_in(&address, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.go(window, cx),
                InputEvent::Change => {
                    if this.complaint.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::Focus => {
                    this.address
                        .update(cx, |address, cx| address.select_all(window, cx));
                }
                // What was typed and not opened goes.
                InputEvent::Blur => {
                    this.complaint = None;
                    this.show_address(true, window, cx);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&answer, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.answer(true, cx);
                }
            }),
        ];
        let mut this = Self {
            page,
            focus,
            address,
            shown: String::new(),
            complaint: None,
            answer,
            drawn: None,
            composing: String::new(),
            down: Vec::new(),
            pressed: None,
            typed_at: Point::default(),
            pointer: CursorStyle::Arrow,
            wants_pointer: None,
            asking_pointer: None,
            console: false,
            console_scroll: ScrollHandle::new(),
            console_seen: 0,
            servers: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.page_changed(window, cx);
        this.find_servers(cx);
        this
    }

    pub(crate) fn page(&self) -> &Entity<WebPage> {
        &self.page
    }

    /// Follows the page: its address, and what it asks.
    fn page_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_address(false, window, cx);
        if let Some(dialog) = self.page.read(cx).dialog()
            && let DialogKind::Prompt(start) = &dialog.kind
            && !self.answer.focus_handle(cx).is_focused(window)
            && self.focus.is_focused(window)
        {
            let start = start.clone();
            self.answer.update(cx, |answer, cx| {
                answer.set_value(start, window, cx);
                answer.focus(window, cx);
            });
        }
    }

    /// Puts the page's address in the field, unless the user is typing
    /// there.
    fn show_address(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page.read(cx);
        let address = page
            .url()
            .map(|url| address::shown(&url, page.root()))
            .unwrap_or_default();
        if (self.shown == address && !again) || self.address.focus_handle(cx).is_focused(window) {
            return;
        }
        self.shown.clone_from(&address);
        self.address
            .update(cx, |field, cx| field.set_value(address, window, cx));
    }

    /// Goes where the address field says.
    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.address.read(cx).value();
        let root = self.page.read(cx).root().to_path_buf();
        match address::read(&typed, &root) {
            Ok(url) => self.open(url, window, cx),
            Err(complaint) => {
                self.complaint = Some(complaint.into());
                cx.notify();
            }
        }
    }

    pub(super) fn open(&mut self, url: Url, window: &mut Window, cx: &mut Context<Self>) {
        self.complaint = None;
        self.page.update(cx, |page, cx| page.go(url, cx));
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.page.update(cx, |page, cx| page.reload(cx));
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.page.update(cx, |page, cx| page.step(forward, cx));
    }

    /// Answers what the page asks.
    pub(super) fn answer(&mut self, accept: bool, cx: &mut Context<Self>) {
        let text = self.answer.read(cx).value().to_string();
        self.page.update(cx, |page, cx| {
            let asked = page.dialog().map(|dialog| &dialog.kind);
            let text = matches!(asked, Some(DialogKind::Prompt(_))).then_some(text);
            page.answer(accept, text, cx);
        });
    }

    /// Looks through the project's terminals for dev servers.
    pub(super) fn find_servers(&mut self, cx: &mut Context<Self>) {
        const MOST: usize = 4;
        self.servers.clear();
        for terminal in terminals::list::of(self.page.read(cx).root(), cx) {
            let terminal = terminal.read(cx);
            // One that ended serves nothing.
            if terminal.exit().is_some() {
                continue;
            }
            let Some(session) = terminal.session() else {
                continue;
            };
            for url in address::local_in(&session.lines()) {
                if !self.servers.contains(&url) && self.servers.len() < MOST {
                    self.servers.push(url);
                }
            }
        }
    }

    fn share(&mut self, shared: bool, cx: &mut Context<Self>) {
        self.page.update(cx, |page, cx| page.share(shared, cx));
        cx.notify();
    }

    fn toggle_console(&mut self, cx: &mut Context<Self>) {
        self.console = !self.console;
        self.console_seen = 0;
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.page.read(cx);
        let state = page.state();
        let (back, forward, loading) = (state.can_go_back, state.can_go_forward, state.loading);
        let empty = page.url().is_none();
        let errors = page.errors();
        let site = match page.url() {
            Some(url) if url.scheme() == "https" => IconName::Lock,
            Some(url) if url.scheme() == "file" => IconName::File,
            _ => IconName::Globe,
        };
        let away = |on: bool, button: ui::IconButton| {
            // A way that isn't there is still shown, but faint.
            div().when(!on, |way| way.opacity(0.35)).child(button)
        };
        let reload = if loading {
            ui::icon_button("browser-stop", IconName::X, "Stop loading").on_click(cx.listener(
                |this, _, _, cx| {
                    this.page.update(cx, |page, cx| page.stop(cx));
                },
            ))
        } else {
            ui::icon_button("browser-reload", IconName::RotateCw, "Reload")
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
        };
        let console = h_flex()
            .gap(space::s1())
            .child(
                ui::toggle_button(
                    "browser-console",
                    IconName::SquareTerminal,
                    "Console",
                    self.console,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_console(cx))),
            )
            .children((errors > 0).then(|| ui::count_pill(errors, color::danger())));
        h_flex()
            .flex_shrink_0()
            // As tall as a chat's header, so that the line under it carries on
            // from the chat beside it.
            .h(size::chat_header())
            .items_center()
            .px(space::s2())
            .gap(space::s1())
            .border_b_1()
            .border_color(color::border_subtle())
            .child(away(
                back,
                ui::icon_button("browser-back", IconName::ArrowLeft, "Back")
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            ))
            .child(away(
                forward,
                ui::icon_button("browser-forward", IconName::ArrowRight, "Forward")
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            ))
            .child(away(!empty, reload))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(space::s1())
                    .child(ui::field_with(&self.address, cx, |input| {
                        input.small().prefix(
                            Icon::new(site)
                                .size(size::chat_icon_xs())
                                .text_color(color::text_tertiary()),
                        )
                    })),
            )
            .child(self.room_menu(cx))
            .child(console)
            .child(self.more_menu(cx))
    }

    /// Which size the page has.
    fn room_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let room = self.page.read(cx).room();
        let icon = match room {
            Room::Fill => IconName::Maximize,
            Room::Phone => IconName::Smartphone,
            Room::Tablet => IconName::Tablet,
            Room::Desktop => IconName::Laptop,
        };
        let page = self.page.clone();
        ui::icon_menu_button("browser-size", icon, "Page size", cx).dropdown_menu(
            move |menu, _, _| {
                Room::ALL.into_iter().fold(menu, |menu, other| {
                    let page = page.clone();
                    menu.item(
                        PopupMenuItem::new(other.label())
                            .checked(other == room)
                            .on_click(move |_, _, cx| {
                                page.update(cx, |page, cx| page.set_room(other, cx));
                            }),
                    )
                })
            },
        )
    }

    fn more_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.page.read(cx);
        let yours = *page.owner() == Owner::User;
        let given = !page.given().is_empty();
        let shared = given || (yours && list::shared(page, cx));
        let url = page.url();
        let this = cx.weak_entity();
        ui::icon_menu_button("browser-more", IconName::Ellipsis, "More", cx).dropdown_menu(
            move |mut menu, _, _| {
                if let Some(url) = url.clone() {
                    let copied = url.to_string();
                    menu = menu.item(PopupMenuItem::new("Copy address").on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        },
                    ));
                    // Files are only opened here, inside the project.
                    if url.has_host() {
                        menu = menu.item(
                            PopupMenuItem::new("Open in your own browser")
                                .on_click(move |_, _, cx| cx.open_url(url.as_str())),
                        );
                    }
                }
                if yours || given {
                    let this = this.clone();
                    let words = if shared {
                        "Keep agents out of this page"
                    } else {
                        "Let agents use this page"
                    };
                    menu = menu.item(PopupMenuItem::new(words).on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.share(!shared, cx)).ok();
                    }));
                }
                menu
            },
        )
    }
}

impl Render for BrowserPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.read(cx);
        let sharing = sharing_line(
            page.owner(),
            page.shared(),
            page.given(),
            "Agents can see this page, and use it.",
            cx.listener(|this, _, _, cx| this.share(false, cx)),
        );
        let complaint = self.complaint.clone().map(|complaint| {
            div()
                .flex_shrink_0()
                .px(space::s3())
                .py(space::s1())
                .border_b_1()
                .border_color(color::border_subtle())
                .text_size(text::sm())
                .text_color(color::danger())
                .child(complaint)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(BROWSER_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_action(cx.listener(|this, _: &BrowserAddress, window, cx| {
                this.address
                    .update(cx, |address, cx| address.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &BrowserReload, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &BrowserBack, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &BrowserForward, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &BrowserConsole, _, cx| this.toggle_console(cx)))
            .on_action(cx.listener(|this, _: &BrowserCopy, _, cx| this.copy(false, cx)))
            .on_action(cx.listener(|this, _: &BrowserCut, _, cx| this.copy(true, cx)))
            .on_action(cx.listener(|this, _: &BrowserPaste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    this.paste_text(text, cx);
                }
            }))
            .child(self.toolbar(cx))
            .children(complaint)
            .children(sharing)
            .child(self.body(window, cx))
            .children(self.console_drawer(cx))
    }
}
