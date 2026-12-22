//! One shell in a pseudoterminal, and the screen it draws.

use std::borrow::Cow;
use std::io;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{ClipboardType, Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Processor, Rgb};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use parking_lot::Mutex;

use crate::frame::Frame;
use crate::running::ShellProcess;
use crate::{Launch, links, mouse, text};

/// Lines kept above the screen, unless the launch says otherwise. Each takes
/// some 24 bytes for every column.
const SCROLLBACK: usize = 5_000;

/// Something a session wants its owner to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// The screen changed. Sent once until the next [`Session::frame`] or
    /// [`Session::keep_telling`].
    Output,
    /// The program set the title, or took its own back.
    Title(Option<String>),
    /// The bell rang.
    Bell,
    /// The program copied this to the clipboard.
    Copy(String),
    /// The shell ended, with its exit code when it is known.
    Exited(Option<i32>),
}

/// The signals of one session.
pub type Signals = UnboundedReceiver<Signal>;

/// A terminal's size in cells, and a cell's in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    /// Cells across.
    pub columns: u16,
    /// Cells down.
    pub rows: u16,
    /// A cell's width in pixels, for programs that ask.
    pub cell_width: u16,
    /// A cell's height in pixels, for programs that ask.
    pub cell_height: u16,
}

impl GridSize {
    /// `columns` by `rows`, kept above the smallest size a shell can use.
    pub fn new(columns: u16, rows: u16) -> Self {
        Self {
            columns: columns.max(4),
            rows: rows.max(2),
            cell_width: 8,
            cell_height: 16,
        }
    }

    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.columns,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

/// What the running program asked of the keyboard and mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modes(pub(crate) TermMode);

impl Modes {
    /// Arrow keys send their application codes.
    pub fn app_cursor(self) -> bool {
        self.0.contains(TermMode::APP_CURSOR)
    }

    /// The program wants clicks and drags itself.
    pub fn mouse(self) -> bool {
        self.0.intersects(TermMode::MOUSE_MODE)
    }

    /// The wheel should send arrow keys: a full-screen program is showing
    /// and does not take the mouse.
    pub fn wheel_as_arrows(self) -> bool {
        self.0
            .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && !self.mouse()
    }
}

/// What a selection grows by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectBy {
    /// Characters: a drag.
    Character,
    /// Words: a double click.
    Word,
    /// Whole lines: a triple click.
    Line,
}

/// What the terminal answers programs with, and how it reaches its owner.
struct Shared {
    signals: UnboundedSender<Signal>,
    /// The way into the pseudoterminal; unset for an offline session.
    input: OnceLock<EventLoopSender>,
    /// A [`Signal::Output`] is on its way.
    dirty: AtomicBool,
    exited: AtomicBool,
    size: Mutex<GridSize>,
    /// The text and background colors, for programs that adapt to them.
    colors: Mutex<[Rgb; 2]>,
}

impl Shared {
    fn send(&self, signal: Signal) {
        let _ = self.signals.unbounded_send(signal);
    }

    fn write(&self, bytes: Cow<'static, [u8]>) {
        // An empty write would stall the pseudoterminal's thread.
        if !bytes.is_empty()
            && let Some(input) = self.input.get()
        {
            let _ = input.send(Msg::Input(bytes));
        }
    }

    fn end(&self, code: Option<i32>) {
        if !self.exited.swap(true, Ordering::AcqRel) {
            self.send(Signal::Exited(code));
        }
    }
}

#[derive(Clone)]
pub(crate) struct Proxy(Arc<Shared>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let shared = &self.0;
        match event {
            Event::Wakeup => {
                if !shared.dirty.swap(true, Ordering::AcqRel) {
                    shared.send(Signal::Output);
                }
            }
            Event::Title(title) => shared.send(Signal::Title(Some(title))),
            Event::ResetTitle => shared.send(Signal::Title(None)),
            Event::Bell => shared.send(Signal::Bell),
            Event::ClipboardStore(ClipboardType::Clipboard, text) => {
                shared.send(Signal::Copy(text));
            }
            Event::PtyWrite(text) => shared.write(text.into_bytes().into()),
            Event::TextAreaSizeRequest(answer) => {
                let size = shared.size.lock().window();
                shared.write(answer(size).into_bytes().into());
            }
            Event::ColorRequest(index, answer) => {
                // Only the text and background colors are known here; the
                // rest go unanswered, as in most terminals.
                let [foreground, background] = *shared.colors.lock();
                let color = match index {
                    256 | 258 => foreground,
                    257 => background,
                    _ => return,
                };
                shared.write(answer(color).into_bytes().into());
            }
            Event::ChildExit(status) => shared.end(status.code()),
            Event::Exit => shared.end(None),
            // Programs may set the clipboard, never read it.
            Event::ClipboardStore(..)
            | Event::ClipboardLoad(..)
            | Event::MouseCursorDirty
            | Event::CursorBlinkingChange => {}
        }
    }
}

/// One shell and its screen. Dropping it ends the shell and everything it
/// started.
pub struct Session {
    term: Arc<FairMutex<Term<Proxy>>>,
    shared: Arc<Shared>,
    process: Option<ShellProcess>,
}

impl Session {
    /// Starts the shell `launch` describes.
    ///
    /// # Errors
    ///
    /// When the pseudoterminal or the shell can't be started.
    pub fn start(launch: &Launch, size: GridSize) -> io::Result<(Self, Signals)> {
        let lines = launch.scrollback.unwrap_or(SCROLLBACK);
        let (mut session, signals) = Self::keeping(lines, size);
        crate::running::let_ctrl_c_through();
        let pty = tty::new(&launch.options(), size.window(), 0)?;
        session.process = ShellProcess::of(&pty);
        let proxy = Proxy(session.shared.clone());
        let events = EventLoop::new(session.term.clone(), proxy, pty, true, false)?;
        let _ = session.shared.input.set(events.channel());
        // The thread ends with the shell, or when the session is dropped.
        drop(events.spawn());
        Ok((session, signals))
    }

    /// A screen with no shell behind it, fed by [`Session::feed`].
    pub fn offline(size: GridSize) -> (Self, Signals) {
        Self::keeping(SCROLLBACK, size)
    }

    fn keeping(lines: usize, size: GridSize) -> (Self, Signals) {
        let (sender, signals) = unbounded();
        let grey = |level| Rgb {
            r: level,
            g: level,
            b: level,
        };
        let shared = Arc::new(Shared {
            signals: sender,
            input: OnceLock::new(),
            dirty: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            size: Mutex::new(size),
            colors: Mutex::new([grey(220), grey(20)]),
        });
        let config = Config {
            scrolling_history: lines,
            ..Config::default()
        };
        let term = Term::new(config, &size, Proxy(shared.clone()));
        let session = Self {
            term: Arc::new(FairMutex::new(term)),
            shared,
            process: None,
        };
        (session, signals)
    }

    /// Draws `output` as if a program had written it.
    pub fn feed(&self, output: &[u8]) {
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *self.term.lock(), output);
        Proxy(self.shared.clone()).send_event(Event::Wakeup);
    }

    /// Whether the shell has ended.
    pub fn has_exited(&self) -> bool {
        self.shared.exited.load(Ordering::Acquire)
    }

    /// The program running in the shell, or `None` when it waits at its
    /// prompt. Looks at the machine's processes: not for every frame.
    pub fn running(&self) -> Option<String> {
        if self.has_exited() {
            return None;
        }
        self.process.as_ref()?.running()
    }

    /// Sends `bytes` to the program, as if typed, and shows the bottom of
    /// the screen.
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.term.lock().scroll_display(Scroll::Bottom);
        self.shared.write(bytes.into());
    }

    /// Pastes `text`: marked as a paste for programs that ask, so a pasted
    /// line break doesn't run anything there.
    pub fn paste(&self, text: &str) {
        let bracketed = self.modes().0.contains(TermMode::BRACKETED_PASTE);
        self.write(crate::keys::paste(text, bracketed));
    }

    /// Tells the program the terminal gained or lost focus, if it asked.
    pub fn focus_changed(&self, focused: bool) {
        if self.modes().0.contains(TermMode::FOCUS_IN_OUT) {
            let code: &'static [u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
            self.shared.write(code.into());
        }
    }

    /// Sends a mouse event to the program, in the form it asked for.
    pub fn mouse(&self, event: mouse::Event) {
        if let Some(bytes) = mouse::encode(event, self.modes()) {
            self.shared.write(bytes.into());
        }
    }

    /// Changes the size of the screen, if it is a new one.
    pub fn resize(&self, size: GridSize) {
        {
            let mut current = self.shared.size.lock();
            if *current == size {
                return;
            }
            *current = size;
        }
        self.term.lock().resize(size);
        if let Some(input) = self.shared.input.get() {
            let _ = input.send(Msg::Resize(size.window()));
        }
    }

    /// The size now.
    pub fn size(&self) -> GridSize {
        *self.shared.size.lock()
    }

    /// The text and background colors, as red, green and blue, for programs
    /// that ask whether the terminal is dark.
    pub fn set_colors(&self, foreground: [u8; 3], background: [u8; 3]) {
        let rgb = |[r, g, b]: [u8; 3]| Rgb { r, g, b };
        *self.shared.colors.lock() = [rgb(foreground), rgb(background)];
    }

    /// What the program asked of the keyboard and mouse.
    pub fn modes(&self) -> Modes {
        Modes(*self.term.lock().mode())
    }

    /// The screen, ready to draw.
    pub fn frame(&self) -> Frame {
        // Before the lock: output after this frame must be told again.
        self.shared.dirty.store(false, Ordering::Release);
        Frame::of(&self.term.lock())
    }

    /// Asks for a [`Signal::Output`] again without drawing: for a terminal
    /// that isn't on show.
    pub fn keep_telling(&self) {
        self.shared.dirty.store(false, Ordering::Release);
    }

    /// Scrolls the view by `lines`, up when positive.
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// Shows the part of the scrollback starting `offset` lines above the
    /// bottom.
    pub fn scroll_to(&self, offset: usize) {
        let mut term = self.term.lock();
        let now = i32::try_from(term.grid().display_offset()).unwrap_or(0);
        let wanted = i32::try_from(offset).unwrap_or(i32::MAX);
        term.scroll_display(Scroll::Delta(wanted - now));
    }

    /// Starts a selection at a cell of the view. `right` is which half of
    /// the cell was hit.
    pub fn select(&self, by: SelectBy, column: usize, row: usize, right: bool) {
        let mut term = self.term.lock();
        let point = view_point(&term, column, row);
        let kind = match by {
            SelectBy::Character => SelectionType::Simple,
            SelectBy::Word => SelectionType::Semantic,
            SelectBy::Line => SelectionType::Lines,
        };
        term.selection = Some(Selection::new(kind, point, side(right)));
    }

    /// Extends the selection to a cell of the view.
    pub fn select_to(&self, column: usize, row: usize, right: bool) {
        let mut term = self.term.lock();
        let point = view_point(&term, column, row);
        if let Some(selection) = &mut term.selection {
            selection.update(point, side(right));
        }
    }

    /// Selects everything, scrollback included.
    pub fn select_all(&self) {
        let mut term = self.term.lock();
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        term.selection = Some(selection);
    }

    /// Selects nothing.
    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    /// The selected text, if any is.
    pub fn selected(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// The web address at a cell of the view.
    pub fn link_at(&self, column: usize, row: usize) -> Option<String> {
        let term = self.term.lock();
        let point = view_point(&term, column, row);
        links::at(&term, point)
    }

    /// Everything on the screen and above it as lines of plain text: long
    /// lines whole, nothing after the last one with text.
    pub fn lines(&self) -> Vec<String> {
        text::lines(&self.term.lock())
    }

    /// Clears the scrollback, and asks the shell to clear its screen.
    pub fn clear(&self) {
        self.term.lock().grid_mut().clear_history();
        self.write(&b"\x0c"[..]);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(input) = self.shared.input.get() {
            let _ = input.send(Msg::Shutdown);
        }
    }
}

fn side(right: bool) -> Side {
    if right { Side::Right } else { Side::Left }
}

fn view_point<T>(term: &Term<T>, column: usize, row: usize) -> Point {
    let row = row.min(term.screen_lines() - 1);
    let line = Line(i32::try_from(row).unwrap_or(0)) - term.grid().display_offset();
    Point::new(line, Column(column.min(term.columns() - 1)))
}
