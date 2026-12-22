//! The user's mouse and keyboard, as a page gets them.

use serde_json::{Value, json};

use crate::cdp::Trouble;
use crate::page::Page;

/// The keys held with another, or with the mouse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    /// Alt, or Option on a Mac.
    pub alt: bool,
    /// Ctrl.
    pub control: bool,
    /// Command on a Mac, the Windows key elsewhere.
    pub meta: bool,
    /// Shift.
    pub shift: bool,
}

impl Held {
    fn bits(self) -> u8 {
        u8::from(self.alt)
            | u8::from(self.control) << 1
            | u8::from(self.meta) << 2
            | u8::from(self.shift) << 3
    }

    /// Whether a key typed with these is a command and not text.
    fn commands(self) -> bool {
        // AltGr arrives as Ctrl and Alt, and types.
        self.meta || self.control != self.alt
    }
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// The left one.
    Left,
    /// The wheel.
    Middle,
    /// The right one.
    Right,
    /// The one that goes back.
    Back,
    /// The one that goes forward.
    Forward,
}

impl Button {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
            Self::Back => "back",
            Self::Forward => "forward",
        }
    }

    fn bit(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
            Self::Back => 8,
            Self::Forward => 16,
        }
    }
}

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mouse {
    /// It moved, with this button held.
    Moved(Option<Button>),
    /// A button went down, for the `n`th time in a row.
    Pressed(Button, usize),
    /// A button came up.
    Released(Button, usize),
    /// The wheel turned, in points.
    Wheel {
        /// Across.
        x: f64,
        /// Down.
        y: f64,
    },
    /// It left the page.
    Left,
}

impl Page {
    /// Moves the mouse to `(x, y)`, in the page's points, and does `what`.
    pub fn mouse(&self, x: f64, y: f64, what: Mouse, held: Held) {
        self.tell("Input.dispatchMouseEvent", mouse(x, y, what, held));
    }

    /// [`Page::mouse`], and waits until the page has dealt with it.
    pub(crate) async fn mouse_done(&self, x: f64, y: f64, what: Mouse) -> Result<(), Trouble> {
        self.ask(
            "Input.dispatchMouseEvent",
            mouse(x, y, what, Held::default()),
        )
        .await
        .map(drop)
    }

    /// Presses a key and lets go of it. `key` has GPUI's names (`a`,
    /// `enter`, `pageup`), and `text` is what it types.
    pub fn key(&self, key: &str, text: Option<&str>, held: Held) {
        for event in key_events(key, text, held) {
            self.tell("Input.dispatchKeyEvent", event);
        }
    }

    /// Holds a key down: the first half of [`Page::key`].
    pub fn key_down(&self, key: &str, text: Option<&str>, held: Held) {
        let [down, _] = key_events(key, text, held);
        self.tell("Input.dispatchKeyEvent", down);
    }

    /// Lets go of a key held with [`Page::key_down`].
    pub fn key_up(&self, key: &str, held: Held) {
        let [_, up] = key_events(key, None, held);
        self.tell("Input.dispatchKeyEvent", up);
    }

    /// Types `text` where the cursor is, all at once.
    pub fn insert(&self, text: &str) {
        self.tell("Input.insertText", json!({ "text": text }));
    }

    /// Shows `text` that an input method hasn't finished.
    pub fn compose(&self, text: &str) {
        let end = text.encode_utf16().count();
        self.tell(
            "Input.imeSetComposition",
            json!({ "text": text, "selectionStart": end, "selectionEnd": end }),
        );
    }
}

/// Reads a key as people write it: `enter`, `ctrl-a`, `Shift+Tab`. `None`
/// when there is no such key.
pub fn chord(written: &str) -> Option<(String, Held)> {
    let mut held = Held::default();
    let mut key = written.trim();
    while let Some((before, rest)) = key.split_once(['-', '+']) {
        // The sign itself, as in `ctrl--`.
        if before.is_empty() || rest.is_empty() {
            break;
        }
        match before.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => held.control = true,
            "alt" | "option" => held.alt = true,
            "shift" => held.shift = true,
            "cmd" | "command" | "meta" | "super" | "win" => held.meta = true,
            _ => return None,
        }
        key = rest;
    }
    if key.chars().count() == 1 {
        return Some((key.to_owned(), held));
    }
    let lower = key.to_ascii_lowercase();
    let name = match lower.as_str() {
        "esc" => "escape",
        "return" => "enter",
        "del" => "delete",
        "page_up" | "page-up" => "pageup",
        "page_down" | "page-down" => "pagedown",
        name => name.strip_prefix("arrow").unwrap_or(name),
    };
    named(name).map(|_| (name.to_owned(), held))
}

fn mouse(x: f64, y: f64, what: Mouse, held: Held) -> Value {
    let mut event = json!({ "x": x, "y": y, "modifiers": held.bits(), "pointerType": "mouse" });
    let kind = match what {
        Mouse::Moved(button) => {
            event["button"] = button.map_or("none", Button::name).into();
            event["buttons"] = button.map_or(0, Button::bit).into();
            "mouseMoved"
        }
        Mouse::Left => {
            (event["x"], event["y"]) = ((-1).into(), (-1).into());
            "mouseMoved"
        }
        Mouse::Pressed(button, count) => {
            event["button"] = button.name().into();
            event["buttons"] = button.bit().into();
            event["clickCount"] = count.into();
            "mousePressed"
        }
        Mouse::Released(button, count) => {
            event["button"] = button.name().into();
            event["clickCount"] = count.into();
            "mouseReleased"
        }
        Mouse::Wheel { x, y } => {
            event["deltaX"] = x.into();
            event["deltaY"] = y.into();
            "mouseWheel"
        }
    };
    event["type"] = kind.into();
    event
}

/// The events of one key press.
pub(crate) fn key_events(key: &str, text: Option<&str>, held: Held) -> [Value; 2] {
    let known = named(key);
    let (name, code, number) = match known {
        Some((name, code, number)) => (name.to_owned(), code.to_owned(), number),
        None => {
            let typed = text.filter(|text| !text.is_empty()).unwrap_or(key);
            let (code, number) = letter(key);
            (typed.to_owned(), code, number)
        }
    };
    let text = match key {
        "enter" => Some("\r"),
        "space" => Some(" "),
        _ if known.is_some() => None,
        _ => text,
    }
    .filter(|_| !held.commands());
    let mut down = json!({
        "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
        "key": name,
        "code": code,
        "windowsVirtualKeyCode": number,
        "nativeVirtualKeyCode": number,
        "modifiers": held.bits(),
    });
    let mut up = down.clone();
    up["type"] = "keyUp".into();
    if let Some(text) = text {
        down["text"] = text.into();
        down["unmodifiedText"] = text.into();
    }
    // A Mac's editing keys are the system's to handle, and there is none.
    if cfg!(target_os = "macos")
        && let Some(command) = mac_command(key, held)
    {
        down["commands"] = json!([command]);
    }
    [down, up]
}

/// The web's name, code and number for a key GPUI has a name for.
fn named(key: &str) -> Option<(&'static str, &'static str, u16)> {
    Some(match key {
        "enter" => ("Enter", "Enter", 13),
        "tab" => ("Tab", "Tab", 9),
        "backspace" => ("Backspace", "Backspace", 8),
        "escape" => ("Escape", "Escape", 27),
        "space" => (" ", "Space", 32),
        "delete" => ("Delete", "Delete", 46),
        "insert" => ("Insert", "Insert", 45),
        "left" => ("ArrowLeft", "ArrowLeft", 37),
        "up" => ("ArrowUp", "ArrowUp", 38),
        "right" => ("ArrowRight", "ArrowRight", 39),
        "down" => ("ArrowDown", "ArrowDown", 40),
        "home" => ("Home", "Home", 36),
        "end" => ("End", "End", 35),
        "pageup" => ("PageUp", "PageUp", 33),
        "pagedown" => ("PageDown", "PageDown", 34),
        "f1" => ("F1", "F1", 112),
        "f2" => ("F2", "F2", 113),
        "f3" => ("F3", "F3", 114),
        "f4" => ("F4", "F4", 115),
        "f5" => ("F5", "F5", 116),
        "f6" => ("F6", "F6", 117),
        "f7" => ("F7", "F7", 118),
        "f8" => ("F8", "F8", 119),
        "f9" => ("F9", "F9", 120),
        "f10" => ("F10", "F10", 121),
        "f11" => ("F11", "F11", 122),
        "f12" => ("F12", "F12", 123),
        _ => return None,
    })
}

/// The code and number of a key that types a character.
fn letter(key: &str) -> (String, u16) {
    let mut characters = key.chars();
    match (characters.next(), characters.next()) {
        (Some(ch), None) if ch.is_ascii_alphabetic() => {
            let upper = ch.to_ascii_uppercase();
            (format!("Key{upper}"), u16::from(upper as u8))
        }
        (Some(ch), None) if ch.is_ascii_digit() => (format!("Digit{ch}"), u16::from(ch as u8)),
        _ => (String::new(), 0),
    }
}

/// What a Mac does with an editing key, by Chromium's name for it.
fn mac_command(key: &str, held: Held) -> Option<&'static str> {
    Some(match (key, held.meta, held.alt, held.shift) {
        ("a", true, false, false) => "selectAll",
        ("z", true, false, false) => "undo",
        ("z", true, false, true) => "redo",
        ("left", true, false, false) => "moveToBeginningOfLine",
        ("right", true, false, false) => "moveToEndOfLine",
        ("left", true, false, true) => "moveToBeginningOfLineAndModifySelection",
        ("right", true, false, true) => "moveToEndOfLineAndModifySelection",
        ("up", true, false, false) => "moveToBeginningOfDocument",
        ("down", true, false, false) => "moveToEndOfDocument",
        ("left", false, true, false) => "moveWordLeft",
        ("right", false, true, false) => "moveWordRight",
        ("left", false, true, true) => "moveWordLeftAndModifySelection",
        ("right", false, true, true) => "moveWordRightAndModifySelection",
        ("backspace", false, true, _) => "deleteWordBackward",
        ("backspace", true, false, _) => "deleteToBeginningOfLine",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_as_people_write_them() {
        let read = |written| chord(written).map(|(key, held)| (key, held.bits()));
        assert_eq!(read("Enter"), Some(("enter".to_owned(), 0)));
        assert_eq!(read("ctrl-a"), Some(("a".to_owned(), 2)));
        assert_eq!(read("Control+Shift+Tab"), Some(("tab".to_owned(), 10)));
        assert_eq!(read("ArrowDown"), Some(("down".to_owned(), 0)));
        assert_eq!(read("-"), Some(("-".to_owned(), 0)));
        assert_eq!(read("ctrl--"), Some(("-".to_owned(), 2)));
        assert_eq!(read("anykey"), None);
        assert_eq!(read(""), None);
    }

    #[test]
    fn keys_type_unless_they_are_commands() {
        let control = Held {
            control: true,
            ..Held::default()
        };
        let [down, _] = key_events("a", Some("a"), Held::default());
        assert_eq!(
            (&down["text"], &down["code"]),
            (&"a".into(), &"KeyA".into())
        );
        let [down, up] = key_events("a", Some("a"), control);
        assert_eq!(down["type"], "rawKeyDown");
        assert!(down["text"].is_null());
        assert_eq!(
            (&up["type"], &up["modifiers"]),
            (&"keyUp".into(), &2.into())
        );
        let [down, _] = key_events("enter", None, Held::default());
        assert_eq!(
            (&down["key"], &down["text"]),
            (&"Enter".into(), &"\r".into())
        );
        // AltGr types.
        let altgr = Held {
            alt: true,
            ..control
        };
        assert_eq!(key_events("e", Some("€"), altgr)[0]["text"], "€");
    }
}
