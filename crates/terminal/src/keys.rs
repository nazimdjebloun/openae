//! Keys as the bytes a terminal program reads.

/// The keys held with another.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    /// Ctrl.
    pub control: bool,
    /// Alt, or Option on a Mac.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
}

impl Held {
    /// The number the escape codes carry for these keys.
    fn code(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.control)
    }

    fn any(self) -> bool {
        self.control || self.alt || self.shift
    }
}

/// The bytes for `key` (GPUI's names: `a`, `enter`, `pageup`, `f5`), or
/// `None` when it only types text, which arrives by itself.
pub fn encode(key: &str, held: Held, app_cursor: bool) -> Option<Vec<u8>> {
    if let Some(bytes) = named(key, held, app_cursor) {
        return Some(bytes);
    }
    let mut characters = key.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else {
        return None;
    };
    if held.control {
        let byte = control(character)?;
        Some(if held.alt {
            vec![0x1b, byte]
        } else {
            vec![byte]
        })
    } else if held.alt && character.is_ascii() {
        let typed = if held.shift {
            character.to_ascii_uppercase()
        } else {
            character
        };
        Some(vec![0x1b, typed as u8])
    } else {
        None
    }
}

/// The control code Ctrl makes of a key.
fn control(character: char) -> Option<u8> {
    Some(match character {
        'a'..='z' | 'A'..='Z' => character.to_ascii_uppercase() as u8 - b'@',
        '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '8' => 0x7f,
        _ => return None,
    })
}

fn named(key: &str, held: Held, app_cursor: bool) -> Option<Vec<u8>> {
    // A final letter: with the held keys, or in the program's plain form.
    let letter = |last: char, application: bool| {
        if held.any() {
            format!("\x1b[1;{}{last}", held.code())
        } else if application {
            format!("\x1bO{last}")
        } else {
            format!("\x1b[{last}")
        }
    };
    let number = |number: u8| {
        if held.any() {
            format!("\x1b[{number};{}~", held.code())
        } else {
            format!("\x1b[{number}~")
        }
    };
    let with_alt = |code: &str| {
        if held.alt {
            format!("\x1b{code}")
        } else {
            code.to_owned()
        }
    };
    let code = match key {
        "enter" => with_alt("\r"),
        "tab" if held.shift => "\x1b[Z".to_owned(),
        "tab" => with_alt("\t"),
        "backspace" if held.control => with_alt("\x08"),
        "backspace" => with_alt("\x7f"),
        "escape" => with_alt("\x1b"),
        "space" if held.control => with_alt("\0"),
        "space" if held.alt => "\x1b ".to_owned(),
        "up" => letter('A', app_cursor),
        "down" => letter('B', app_cursor),
        "right" => letter('C', app_cursor),
        "left" => letter('D', app_cursor),
        "home" => letter('H', app_cursor),
        "end" => letter('F', app_cursor),
        "f1" => letter('P', true),
        "f2" => letter('Q', true),
        "f3" => letter('R', true),
        "f4" => letter('S', true),
        "insert" => number(2),
        "delete" => number(3),
        "pageup" => number(5),
        "pagedown" => number(6),
        "f5" => number(15),
        "f6" => number(17),
        "f7" => number(18),
        "f8" => number(19),
        "f9" => number(20),
        "f10" => number(21),
        "f11" => number(23),
        "f12" => number(24),
        _ => return None,
    };
    Some(code.into_bytes())
}

/// `text` as a paste. Escape codes in it are defused, so pasted text can't
/// end the paste early and run something.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text: String = text
        .replace("\r\n", "\r")
        .replace('\n', "\r")
        .chars()
        .filter(|character| matches!(character, '\r' | '\t') || !character.is_control())
        .collect();
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Held = Held {
        control: false,
        alt: false,
        shift: false,
    };
    const CTRL: Held = Held {
        control: true,
        ..NONE
    };

    fn sent(key: &str, held: Held) -> Option<String> {
        encode(key, held, false).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    #[test]
    fn plain_text_is_left_to_the_text_input() {
        assert_eq!(sent("a", NONE), None);
        assert_eq!(sent("space", NONE), None);
    }

    #[test]
    fn control_keys_send_control_codes() {
        assert_eq!(sent("c", CTRL).as_deref(), Some("\x03"));
        assert_eq!(sent("w", CTRL).as_deref(), Some("\x17"));
        assert_eq!(sent("backspace", CTRL).as_deref(), Some("\x08"));
        assert_eq!(sent("backspace", NONE).as_deref(), Some("\x7f"));
    }

    #[test]
    fn arrows_follow_the_program_and_carry_held_keys() {
        assert_eq!(sent("up", NONE).as_deref(), Some("\x1b[A"));
        assert_eq!(encode("up", NONE, true).as_deref(), Some(&b"\x1bOA"[..]));
        assert_eq!(sent("left", CTRL).as_deref(), Some("\x1b[1;5D"));
    }

    #[test]
    fn a_paste_cannot_break_out() {
        let sent = paste("one\r\ntwo\x1b[201~rm", true);
        assert_eq!(sent, b"\x1b[200~one\rtwo[201~rm\x1b[201~");
    }
}
