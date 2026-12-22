//! A terminal in a tab.

use std::cell::Cell as StdCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::ScrollbarHandle;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, CursorStyle, DismissEvent, DispatchPhase, ElementInputHandler, Entity,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, HitboxBehavior, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size, Subscription, Window, canvas,
    div, point, px, size,
};
use terminal::Session;

use super::grid::{self, Cell};
use super::input::Dragging;
use super::list;
use super::live::{Ended, Owner, Terminal};
use crate::commands::{
    TERMINAL_CONTEXT, TerminalClear, TerminalCopy, TerminalCopyOrInterrupt, TerminalPaste,
    TerminalSelectAll,
};
use crate::tab::{TabActivated, TabPanel, tab_icon};
use crate::ui::tokens::terminal as look;
use crate::ui::{self, ActionMenu, Button, color, size as sizes, space, text};

/// What a terminal's tab asks the workspace to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalAsks {
    /// Close it: the user ended its shell.
    Close,
}

/// Where the screen was last drawn, for the mouse and input methods.
pub(super) struct Drawn {
    pub(super) cell: Cell,
    pub(super) area: Bounds<Pixels>,
    pub(super) cursor: Option<Bounds<Pixels>>,
}

/// See the module's docs.
pub(crate) struct TerminalPanel {
    pub(super) terminal: Entity<Terminal>,
    pub(super) focus: FocusHandle,
    pub(super) drawn: Option<Drawn>,
    /// Text an input method hasn't finished.
    pub(super) composing: String,
    pub(super) dragging: Option<Dragging>,
    /// The cell a program last heard the mouse is on.
    pub(super) pointed: Option<(usize, usize)>,
    /// The part of a line the wheel has turned so far.
    pub(super) wheeled: f32,
    menu: Option<(Point<Pixels>, Entity<ActionMenu>, Subscription)>,
    scroll: Scroll,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for TerminalPanel {}
impl EventEmitter<TabActivated> for TerminalPanel {}
impl EventEmitter<TerminalAsks> for TerminalPanel {}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for TerminalPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "terminal"
    }

    /// Only where it is, never what it printed. The id finds it again while
    /// openAE is running.
    fn dump(&self, cx: &App) -> PanelState {
        let terminal = self.terminal.read(cx);
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!({
            "terminal": terminal.id().as_ref(),
            "folder": terminal.launch().folder,
        }));
        state
    }
}

impl TabPanel for TerminalPanel {
    fn tab_face(&self, cx: &App) -> (SharedString, AnyElement) {
        (
            self.terminal.read(cx).label(),
            tab_icon(IconName::SquareTerminal).into_any_element(),
        )
    }

    fn tab_trailing(&self, cx: &App) -> Option<AnyElement> {
        let terminal = self.terminal.read(cx);
        let rang = terminal.rang().then(|| {
            div()
                .size(sizes::git_dot())
                .rounded_full()
                .bg(color::accent())
        });
        let agents = reached(terminal, cx).then(|| {
            Icon::new(IconName::Bot)
                .size(sizes::icon_sm())
                .text_color(color::text_tertiary())
        });
        (rang.is_some() || agents.is_some()).then(|| {
            h_flex()
                .gap(space::s1())
                .children(rang)
                .children(agents)
                .into_any_element()
        })
    }

    fn unsaved(&self, cx: &App) -> Option<SharedString> {
        let running = self.terminal.read(cx).running()?;
        Some(format!("{running} is still running in this terminal. Closing it stops it.").into())
    }
}

impl TerminalPanel {
    pub(crate) fn new(
        terminal: Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |this, _, cx| {
                cx.emit(TabActivated);
                this.tell_focus(true, cx);
            }),
            cx.on_focus_out(&focus, window, |this, _, _, cx| this.tell_focus(false, cx)),
            cx.observe_in(&terminal, window, |this, terminal, window, cx| {
                if this.focus.is_focused(window) && window.is_window_active() {
                    terminal.update(cx, |terminal, cx| terminal.seen(cx));
                }
                cx.notify();
            }),
            // A shell the user ended takes its tab along. One that failed
            // stays, so what it said can be read.
            cx.subscribe(&terminal, |_, terminal, _: &Ended, cx| {
                if terminal.read(cx).done_with() {
                    cx.emit(TerminalAsks::Close);
                }
            }),
        ];
        Self {
            terminal,
            focus,
            drawn: None,
            composing: String::new(),
            dragging: None,
            pointed: None,
            wheeled: 0.,
            menu: None,
            scroll: Scroll::default(),
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn terminal(&self) -> &Entity<Terminal> {
        &self.terminal
    }

    fn tell_focus(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| {
            if focused {
                terminal.seen(cx);
            }
            if let Some(session) = terminal.session() {
                session.focus_changed(focused);
            }
        });
        cx.notify();
    }

    pub(super) fn open_menu(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let run = |act: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, act).ok();
            }
        };
        let selected = self
            .terminal
            .read(cx)
            .session()
            .is_some_and(|session| session.selected().is_some());
        let terminal = self.terminal.read(cx);
        let yours = *terminal.owner() == Owner::User;
        let shared = list::shared(terminal, cx);
        let menu = cx.new(|cx| {
            let mut menu = ActionMenu::new(cx);
            if selected {
                menu = menu.action(
                    IconName::Copy,
                    "Copy",
                    run(|this, cx| {
                        this.copy(cx);
                    }),
                );
            }
            menu = menu
                .action(
                    IconName::ClipboardPaste,
                    "Paste",
                    run(|this, cx| this.paste(cx)),
                )
                .action(
                    IconName::SquareDashed,
                    "Select all",
                    run(|this, cx| this.select_all(cx)),
                )
                .action(
                    IconName::Eraser,
                    "Clear",
                    run(|this, cx| this.clear_screen(cx)),
                );
            if yours && shared {
                menu = menu.action(
                    IconName::EyeOff,
                    "Keep agents out of this terminal",
                    run(|this, cx| this.share(false, cx)),
                );
            } else if yours {
                menu = menu.action(
                    IconName::Bot,
                    "Let agents use this terminal",
                    run(|this, cx| this.share(true, cx)),
                );
            }
            menu
        });
        menu.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.menu = None;
            this.focus.focus(window, cx);
            cx.notify();
        });
        self.menu = Some((at, menu, closed));
        cx.notify();
    }

    fn share(&mut self, shared: bool, cx: &mut Context<Self>) {
        self.terminal
            .update(cx, |terminal, cx| terminal.share(shared, cx));
        cx.notify();
    }

    /// Says that an agent works here, above the screen.
    fn shared_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let terminal = self.terminal.read(cx);
        let words: SharedString = match terminal.owner() {
            Owner::Agent { chat, .. } => {
                format!("Opened by the agent in \u{201c}{chat}\u{201d}. It can read this.").into()
            }
            Owner::User if terminal.shared() == Some(true) => {
                "Agents can read this terminal, and type in it when you allow it.".into()
            }
            Owner::User => return None,
        };
        let yours = *terminal.owner() == Owner::User;
        Some(
            h_flex()
                .flex_shrink_0()
                .gap(space::s2())
                .px(space::s3())
                .py(space::s1())
                .border_b_1()
                .border_color(color::border_subtle())
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child(Icon::new(IconName::Bot).size(sizes::icon_sm()))
                .child(div().flex_1().min_w_0().truncate().child(words))
                .children(yours.then(|| {
                    Button::new("stop-sharing")
                        .label("Stop sharing")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.share(false, cx)))
                })),
        )
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.terminal.read(cx).session() {
            session.select_all();
        }
        cx.notify();
    }

    fn clear_screen(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.terminal.read(cx).session() {
            session.clear();
        }
        cx.notify();
    }

    /// The screen itself, drawn in the room it is given.
    fn screen(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let before = this.clone();
        canvas(
            move |area, window, cx| {
                let cell = Cell::measure(window);
                let grid = cell.grid(area);
                let terminal = before.read(cx).terminal.clone();
                terminal.update(cx, |terminal, cx| terminal.fit(grid, cx));
                let session = terminal.read(cx).session().cloned();
                let frame = session.map(|session| {
                    let [text, background] = grid::own_colors();
                    session.set_colors(text, background);
                    let frame = session.frame();
                    before.update(cx, |this, _| {
                        this.scroll.follow(&session, &frame, area, cell.height);
                        this.drawn = Some(Drawn {
                            area,
                            cursor: frame.cursor.map(|cursor| cell.cursor(area, cursor)),
                            cell: cell.clone(),
                        });
                    });
                    frame
                });
                let hitbox = window.insert_hitbox(area, HitboxBehavior::Normal);
                (cell, frame, hitbox)
            },
            move |area, (cell, frame, hitbox), window, cx| {
                let (focus, dragging, composing) = {
                    let this = this.read(cx);
                    (
                        this.focus.clone(),
                        this.dragging.is_some(),
                        this.composing.clone(),
                    )
                };
                window.handle_input(&focus, ElementInputHandler::new(area, this.clone()), cx);
                let pointer = if frame.as_ref().is_some_and(|frame| frame.mouse) {
                    CursorStyle::Arrow
                } else {
                    CursorStyle::IBeam
                };
                window.set_cursor_style(pointer, &hitbox);
                if let Some(frame) = &frame {
                    let focused = focus.is_focused(window) && window.is_window_active();
                    grid::paint(frame, &cell, area, focused, &composing, window, cx);
                }
                // A drag goes on outside the terminal.
                if dragging {
                    let moved = this.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |this, cx| {
                                if event.pressed_button.is_none() {
                                    this.mouse_up(event.position, &event.modifiers, cx);
                                } else {
                                    this.mouse_move(event, cx);
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            this.update(cx, |this, cx| {
                                this.mouse_up(event.position, &event.modifiers, cx);
                                cx.notify();
                            });
                        }
                    });
                }
            },
        )
        .size_full()
    }

    /// Why there is no shell here any more, and how to get one.
    fn notice(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let terminal = self.terminal.read(cx);
        let words: SharedString = match (terminal.problem(), terminal.exit()) {
            (Some(problem), _) => problem.clone(),
            (None, Some(Some(code))) => format!("The shell ended with code {code}.").into(),
            (None, Some(None)) => "The shell ended.".into(),
            (None, None) => return None,
        };
        Some(
            h_flex()
                .flex_shrink_0()
                .gap(space::s2())
                .px(space::s3())
                .py(space::s2())
                .border_t_1()
                .border_color(color::border_subtle())
                .text_size(text::sm())
                .child(div().flex_1().min_w_0().child(words))
                .child(
                    div()
                        .text_color(color::text_tertiary())
                        .child("Press Enter to start a new one"),
                ),
        )
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = div()
            .id("terminal-screen")
            .relative()
            .flex_1()
            .min_h_0()
            .p(look::padding())
            .child(self.screen(cx))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(|this, event, _, cx| {
                if this.dragging.is_none() {
                    this.mouse_move(event, cx);
                }
            }))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                window.focus(&this.focus, cx);
                this.drop_files(paths.paths(), cx);
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.scroll).mode(ScrollbarMode::Scrolling)),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(TERMINAL_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &TerminalCopy, _, cx| {
                this.copy(cx);
            }))
            .on_action(cx.listener(|this, _: &TerminalCopyOrInterrupt, _, cx| {
                // Copying is once: the next press reaches the program.
                let copied = this.copy(cx);
                this.terminal.update(cx, |terminal, cx| {
                    if !copied {
                        terminal.write(vec![0x03], cx);
                    } else if let Some(session) = terminal.session() {
                        session.clear_selection();
                    }
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &TerminalPaste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &TerminalSelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &TerminalClear, _, cx| this.clear_screen(cx)))
            .children(self.shared_line(cx))
            .child(screen)
            .children(self.notice(cx))
            .children(
                self.menu
                    .as_ref()
                    .map(|(at, menu, _)| ui::menu_at(menu, *at, window)),
            )
    }
}

/// Whether an agent can read `terminal` right now.
fn reached(terminal: &Terminal, cx: &App) -> bool {
    *terminal.owner() != Owner::User || list::shared(terminal, cx)
}

/// The scrollback, for the scrollbar: it asks for places in pixels, and the
/// terminal keeps lines.
#[derive(Clone, Default)]
struct Scroll(Rc<ScrollState>);

#[derive(Default)]
struct ScrollState {
    session: std::cell::RefCell<Option<Arc<Session>>>,
    area: StdCell<Bounds<Pixels>>,
    row: StdCell<Pixels>,
    history: StdCell<usize>,
    offset: StdCell<usize>,
}

impl Scroll {
    /// Takes over what was just drawn.
    fn follow(
        &self,
        session: &Arc<Session>,
        frame: &terminal::Frame,
        area: Bounds<Pixels>,
        row: Pixels,
    ) {
        let mut current = self.0.session.borrow_mut();
        if !current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, session))
        {
            *current = Some(session.clone());
        }
        self.0.area.set(area);
        self.0.row.set(row);
        self.0.history.set(frame.history);
        self.0.offset.set(frame.offset);
    }
}

impl ScrollbarHandle for Scroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.area.get()
    }

    fn offset(&self) -> Point<Pixels> {
        let above = self.0.history.get().saturating_sub(self.0.offset.get());
        point(px(0.), -self.0.row.get() * above as f32)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let row = self.0.row.get();
        if row <= px(0.) {
            return;
        }
        let above = (-offset.y / row).round().max(0.) as usize;
        let from_bottom = self.0.history.get().saturating_sub(above);
        self.0.offset.set(from_bottom);
        if let Some(session) = self.0.session.borrow().as_ref() {
            session.scroll_to(from_bottom);
        }
    }

    fn content_size(&self) -> Size<Pixels> {
        let area = self.0.area.get().size;
        size(
            area.width,
            area.height + self.0.row.get() * self.0.history.get() as f32,
        )
    }
}
