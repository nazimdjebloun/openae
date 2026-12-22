//! Keys, text and the mouse, on their way to a terminal.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, ClipboardItem, EntityInputHandler, KeyDownEvent, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent, UTF16Selection, Window,
};
use terminal::SelectBy;
use terminal::keys::{self, Held};
use terminal::mouse::{Action, Button, Event};

use super::panel::TerminalPanel;

/// What a held mouse button is doing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dragging {
    /// Selecting text.
    Text,
    /// Something in the program, which takes the mouse itself.
    Program(Button),
}

fn held(modifiers: &Modifiers) -> Held {
    Held {
        control: modifiers.control,
        alt: modifiers.alt,
        shift: modifiers.shift,
    }
}

fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Navigate(_) => None,
    }
}

/// `path` as it can be typed into a shell, quoted unless it is plain: a name
/// may hold what a shell would run.
fn shell_word(path: &Path) -> String {
    let path = path.to_string_lossy();
    let plain = |ch: char| ch.is_alphanumeric() || r"/\:._-~+@%,".contains(ch);
    if path.chars().all(plain) {
        path.into_owned()
    } else if cfg!(windows) && !path.contains(['$', '`']) {
        format!("\"{path}\"")
    } else if cfg!(windows) {
        // PowerShell reads `$` inside double quotes.
        format!("'{}'", path.replace('\'', "''"))
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

impl TerminalPanel {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        // AltGr on many keyboards is Ctrl+Alt to Windows, and types a
        // character; so does Option on a Mac.
        let types = event.prefer_character_input
            || (cfg!(target_os = "macos")
                && modifiers.alt
                && !modifiers.control
                && keystroke.key.chars().count() == 1);
        if modifiers.platform || modifiers.function || types || !self.composing.is_empty() {
            return;
        }
        let terminal = self.terminal.read(cx);
        if terminal.exit().is_some() || terminal.problem().is_some() {
            if keystroke.key == "enter" {
                self.terminal
                    .update(cx, |terminal, cx| terminal.restart(cx));
                cx.stop_propagation();
            }
            return;
        }
        let app_cursor = terminal
            .session()
            .is_some_and(|session| session.modes().app_cursor());
        let Some(bytes) = keys::encode(&keystroke.key, held(modifiers), app_cursor) else {
            return;
        };
        self.type_bytes(bytes, cx);
        window.prevent_default();
        cx.stop_propagation();
    }

    fn type_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| {
            if let Some(session) = terminal.session() {
                session.clear_selection();
            }
            terminal.write(bytes, cx);
        });
    }

    /// Copies what is selected. `false` when nothing is.
    pub(super) fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let selected = self
            .terminal
            .read(cx)
            .session()
            .and_then(|session| session.selected());
        let Some(selected) = selected else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(selected));
        true
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.terminal
                .update(cx, |terminal, cx| terminal.paste(&text, cx));
        }
    }

    /// Types the paths of files dropped on the terminal.
    pub(super) fn drop_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let words: Vec<String> = paths.iter().map(|path| shell_word(path)).collect();
        self.terminal
            .update(cx, |terminal, cx| terminal.paste(&words.join(" "), cx));
    }

    /// The cell at `position`, and whether its right half was hit.
    fn cell_at(&self, position: Point<Pixels>, cx: &Context<Self>) -> (usize, usize, bool) {
        let grid = self
            .terminal
            .read(cx)
            .session()
            .map(|session| session.size());
        match (&self.drawn, grid) {
            (Some(drawn), Some(grid)) => drawn.cell.at(position, drawn.area, grid),
            _ => (0, 0, false),
        }
    }

    pub(super) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some(session) = self.terminal.read(cx).session().cloned() else {
            return;
        };
        let (column, row, right) = self.cell_at(event.position, cx);
        // Shift takes the mouse back from a program.
        if session.modes().mouse() && !event.modifiers.shift {
            if let Some(button) = button(event.button) {
                self.dragging = Some(Dragging::Program(button));
                session.mouse(Event {
                    action: Action::Press(button),
                    column,
                    row,
                    held: held(&event.modifiers),
                });
            }
            return;
        }
        match event.button {
            MouseButton::Left => {
                if event.modifiers.secondary(cx)
                    && let Some(link) = session.link_at(column, row)
                {
                    cx.open_url(&link);
                    return;
                }
                if event.modifiers.shift && session.selected().is_some() {
                    session.select_to(column, row, right);
                } else {
                    let by = match event.click_count {
                        0 | 1 => SelectBy::Character,
                        2 => SelectBy::Word,
                        _ => SelectBy::Line,
                    };
                    session.select(by, column, row, right);
                }
                self.dragging = Some(Dragging::Text);
                cx.notify();
            }
            MouseButton::Right => self.open_menu(event.position, window, cx),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.paste(&text, cx));
                }
            }
            _ => {}
        }
    }

    /// The mouse moved, over the terminal or, while a button is held,
    /// anywhere.
    pub(super) fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(session) = self.terminal.read(cx).session().cloned() else {
            return;
        };
        let (column, row, right) = self.cell_at(event.position, cx);
        match self.dragging {
            Some(Dragging::Text) => {
                // Past an edge, the view follows.
                if let Some(drawn) = &self.drawn {
                    if event.position.y < drawn.area.top() {
                        session.scroll(1);
                    } else if event.position.y > drawn.area.bottom() {
                        session.scroll(-1);
                    }
                }
                session.select_to(column, row, right);
                cx.notify();
            }
            dragging => {
                // Programs hear about cells, not pixels.
                if self.pointed == Some((column, row)) {
                    return;
                }
                self.pointed = Some((column, row));
                if event.modifiers.shift {
                    return;
                }
                let button = match dragging {
                    Some(Dragging::Program(button)) => Some(button),
                    _ => None,
                };
                session.mouse(Event {
                    action: Action::Move(button),
                    column,
                    row,
                    held: held(&event.modifiers),
                });
            }
        }
    }

    /// The held button came up, wherever the mouse is.
    pub(super) fn mouse_up(
        &mut self,
        position: Point<Pixels>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let (column, row, _) = self.cell_at(position, cx);
        let session = self.terminal.read(cx).session().cloned();
        match (self.dragging.take(), session) {
            (Some(Dragging::Program(button)), Some(session)) => session.mouse(Event {
                action: Action::Release(button),
                column,
                row,
                held: held(modifiers),
            }),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            (Some(Dragging::Text), Some(session)) => {
                if let Some(text) = session.selected() {
                    cx.write_to_primary(ClipboardItem::new_string(text));
                }
            }
            _ => {}
        }
    }

    pub(super) fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let (Some(session), Some(drawn)) = (
            self.terminal.read(cx).session().cloned(),
            self.drawn.as_ref(),
        ) else {
            return;
        };
        let height = drawn.cell.height;
        // A touchpad moves by less than a line at a time.
        self.wheeled += event.delta.pixel_delta(height).y / height;
        let lines = self.wheeled.trunc();
        self.wheeled -= lines;
        let lines = lines as i32;
        if lines == 0 {
            return;
        }
        let modes = session.modes();
        let (column, row, _) = self.cell_at(event.position, cx);
        if modes.mouse() && !event.modifiers.shift {
            let action = if lines > 0 {
                Action::WheelUp
            } else {
                Action::WheelDown
            };
            for _ in 0..lines.unsigned_abs() {
                session.mouse(Event {
                    action,
                    column,
                    row,
                    held: held(&event.modifiers),
                });
            }
        } else if modes.wheel_as_arrows() {
            let key = if lines > 0 { "up" } else { "down" };
            if let Some(arrow) = keys::encode(key, Held::default(), modes.app_cursor()) {
                session.write(arrow.repeat(lines.unsigned_abs() as usize));
            }
        } else {
            session.scroll(lines);
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// Typed text, and text an input method composes. The terminal holds no text
/// of its own to edit: what is typed goes straight to the shell.
impl EntityInputHandler for TerminalPanel {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.terminal
                .update(cx, |terminal, cx| terminal.paste(&text, cx));
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        let terminal = self.terminal.read(cx);
        if text.is_empty() || terminal.exit().is_some() || terminal.problem().is_some() {
            cx.notify();
            return;
        }
        self.type_bytes(text.as_bytes().to_vec(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        text.clone_into(&mut self.composing);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.drawn.as_ref()?.cursor
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
