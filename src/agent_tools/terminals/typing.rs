//! What an agent types: read from its call, shown to the user, and sent as
//! the bytes a terminal takes.

use serde_json::Value;
use terminal::keys::{self, Held};

/// What `terminal_write` types.
#[derive(Debug)]
pub(super) struct Typing {
    pub(super) text: Option<String>,
    /// Keys pressed after it, Enter first when it is wanted.
    keys: Vec<(String, Held)>,
}

impl Typing {
    pub(super) fn read(arguments: &Value) -> Result<Self, String> {
        let text = super::text(arguments, "text")
            .filter(|text| !text.is_empty())
            .map(typeable)
            .transpose()?;
        let mut keys = Vec::new();
        let enter = arguments.get("enter").and_then(Value::as_bool);
        if enter.unwrap_or(text.is_some()) {
            keys.push(("enter".to_owned(), Held::default()));
        }
        let named = arguments.get("keys").and_then(Value::as_array);
        for key in named.into_iter().flatten() {
            keys.push(key_named(key.as_str().unwrap_or_default())?);
        }
        if text.is_none() && keys.is_empty() {
            return Err("Give the text to type, or the keys to press.".to_owned());
        }
        Ok(Self { text, keys })
    }

    /// Whether all it does is press Ctrl+C.
    pub(super) fn only_interrupts(&self) -> bool {
        let interrupt =
            |(key, held): &(String, Held)| key == "c" && held.control && !held.alt && !held.shift;
        self.text.is_none() && self.keys.iter().all(interrupt)
    }

    /// The text and keys as the user is asked about them.
    pub(super) fn shown(&self) -> Vec<String> {
        let mut shown: Vec<String> = self.text.as_deref().map(visible).into_iter().collect();
        if !self.keys.is_empty() {
            let keys: Vec<String> = self
                .keys
                .iter()
                .map(|(key, held)| spell(key, *held))
                .collect();
            shown.push(format!("then press {}", keys.join(", ")));
        }
        shown
    }

    /// The keys as bytes.
    pub(super) fn pressed(&self, app_cursor: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (key, held) in &self.keys {
            match keys::encode(key, *held, app_cursor) {
                Some(code) => bytes.extend(code),
                None if key == "space" => bytes.push(b' '),
                None => bytes.extend(key.as_bytes()),
            }
        }
        bytes
    }
}

/// Reads a key such as `ctrl-shift-up`.
fn key_named(name: &str) -> Result<(String, Held), String> {
    let mut held = Held::default();
    let mut key = name.trim();
    while let Some((modifier, rest)) = key.split_once(['-', '+'])
        && !modifier.is_empty()
        && !rest.is_empty()
    {
        match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => held.control = true,
            "alt" | "option" => held.alt = true,
            "shift" => held.shift = true,
            _ => return Err(format!("\"{name}\" is not a key.")),
        }
        key = rest;
    }
    // A character typed alone keeps its case.
    let single = key.chars().count() == 1 && !key.contains(char::is_control);
    let bare = !held.control && !held.alt;
    let key = if single && bare {
        key.to_owned()
    } else {
        match key.to_ascii_lowercase().as_str() {
            "esc" => "escape",
            "return" => "enter",
            "del" => "delete",
            "pgup" => "pageup",
            "pgdn" | "pgdown" => "pagedown",
            key => key,
        }
        .to_owned()
    };
    let types = bare && (single || key == "space");
    if types || keys::encode(&key, held, false).is_some() {
        Ok((key, held))
    } else {
        Err(format!("\"{name}\" is not a key a terminal knows."))
    }
}

/// A key as the user reads it, such as `Ctrl+Shift+Up`.
fn spell(key: &str, held: Held) -> String {
    let mut words = String::new();
    for (on, word) in [
        (held.control, "Ctrl+"),
        (held.alt, "Alt+"),
        (held.shift, "Shift+"),
    ] {
        if on {
            words.push_str(word);
        }
    }
    let named = key.chars().count() > 1 || !words.is_empty();
    let shown = visible(key);
    let mut letters = shown.chars();
    match letters.next() {
        Some(first) if named => {
            words.extend(first.to_uppercase());
            words.push_str(letters.as_str());
        }
        _ => words.push_str(&shown),
    }
    words
}

/// Text to type, with plain line breaks. It holds no control codes: they
/// would do things the user can't see.
pub(super) fn typeable(text: &str) -> Result<String, String> {
    let text = text.replace("\r\n", "\n");
    if text.contains(|ch: char| ch.is_control() && !matches!(ch, '\n' | '\t')) {
        return Err("The text has control characters in it. Press keys with \"keys\".".to_owned());
    }
    Ok(text)
}

/// `text` with whatever can't be seen, or changes the order the rest is read
/// in, spelled out.
pub(in crate::agent_tools) fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for ch in text.chars() {
        let hidden = matches!(
            ch,
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
        );
        if hidden || (ch.is_control() && !matches!(ch, '\n' | '\t')) {
            shown.extend(ch.escape_unicode());
        } else {
            shown.push(ch);
        }
    }
    shown
}

/// A name that fits a tab: one short line.
pub(super) fn tidy_name(name: &str) -> String {
    const LONGEST: usize = 40;
    let line = visible(&name.split_whitespace().collect::<Vec<_>>().join(" "));
    if line.chars().count() <= LONGEST {
        return line;
    }
    let mut short: String = line.chars().take(LONGEST - 1).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keys_are_read_by_name() {
        let bytes = |name: &str| {
            let typing = Typing::read(&json!({ "keys": [name] })).expect(name);
            typing.pressed(false)
        };
        assert_eq!(bytes("ctrl-c"), [3]);
        assert_eq!(bytes("Ctrl+C"), [3]);
        assert_eq!(bytes("esc"), [0x1b]);
        assert_eq!(bytes("up"), b"\x1b[A");
        assert_eq!(bytes("y"), b"y");
        assert_eq!(bytes("Y"), b"Y");
        assert_eq!(bytes("space"), b" ");
        assert_eq!(bytes("-"), b"-");
        assert!(Typing::read(&json!({ "keys": ["hyper-x"] })).is_err());
        assert!(Typing::read(&json!({ "keys": ["nonsense"] })).is_err());
    }

    #[test]
    fn the_user_is_shown_all_that_is_typed() {
        let typing = Typing::read(&json!({ "text": "rm a\u{202e}b", "keys": ["ctrl-d"] }));
        assert_eq!(
            typing.expect("typing").shown(),
            ["rm a\\u{202e}b", "then press Enter, Ctrl+D"]
        );
        // A bare carriage return would press Enter unseen.
        assert!(Typing::read(&json!({ "text": "safe\rnot" })).is_err());
        assert!(Typing::read(&json!({ "text": "a\u{1b}[31m" })).is_err());
        assert!(Typing::read(&json!({})).is_err());
    }

    #[test]
    fn stopping_a_program_is_told_from_typing() {
        let stops = |arguments| Typing::read(&arguments).expect("typing").only_interrupts();
        assert!(stops(json!({ "keys": ["ctrl-c", "ctrl-c"] })));
        assert!(!stops(json!({ "keys": ["ctrl-c", "enter"] })));
        assert!(!stops(json!({ "text": "ls", "keys": ["ctrl-c"] })));
    }
}
