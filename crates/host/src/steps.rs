//! What is kept of an agent's step, as one text: what the step was about on a
//! line of its own, when it says so, and what came of it.
//!
//! ```text
//! [about: src/main.rs]
//! 1  fn main() {
//! ```

const MARK: &str = "[about: ";

/// The name of the step in which an agent shortens its own session. It is no
/// tool: openAE shows it as a line of its own where it happened.
pub const COMPACTION: &str = "context_compaction";

/// The most of a step's result that is kept, in characters. Its start and its
/// end stay when there is more: a file begins with what it is, and a command
/// ends with how it went.
const START: usize = 2_400;
const END: usize = 1_600;

/// The line that says what a step was about.
pub fn about(words: &str) -> String {
    format!("{MARK}{words}]")
}

/// Splits a step's text into what it was about, when it says so, and the
/// rest.
pub fn split_about(text: &str) -> (Option<&str>, &str) {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    match first
        .strip_prefix(MARK)
        .and_then(|line| line.strip_suffix(']'))
    {
        Some(about) => (Some(about), rest),
        None => (None, text),
    }
}

/// `text` as it is kept: whole, or without the lines in its middle.
pub fn kept(text: &str) -> String {
    without_middle(text, START, END)
}

/// The same for a sub-agent's step. There can be hundreds of those, and they
/// are stored together.
pub fn kept_short(text: &str) -> String {
    without_middle(text, START / 3, END / 3)
}

fn without_middle(text: &str, most_start: usize, most_end: usize) -> String {
    let text = text.trim_end();
    // Every letter is a byte at least.
    let most = most_start + most_end;
    if text.len() <= most || text.chars().count() <= most {
        return text.to_owned();
    }
    let at = |count: usize| {
        text.char_indices()
            .nth(count)
            .map_or(text.len(), |(at, _)| at)
    };
    let (start, end) = (at(most_start), at(text.chars().count() - most_end));
    // Whole lines, unless one alone is too long.
    let start = text[..start].rfind('\n').unwrap_or(start);
    let end = text[end..].find('\n').map_or(end, |line| end + line + 1);
    let lines = text[start..end].matches('\n').count().saturating_sub(1);
    let left_out = match lines {
        0 | 1 => "…".to_owned(),
        lines => format!("… {lines} lines left out …"),
    };
    format!("{}\n{left_out}\n{}", &text[..start], &text[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_about_mark_round_trips() {
        let text = format!("{}\nfn main() {{\n}}", about("src/main.rs"));
        assert_eq!(split_about(&text), (Some("src/main.rs"), "fn main() {\n}"));
    }

    #[test]
    fn text_without_an_about_mark_is_left_whole() {
        assert_eq!(split_about("just the result"), (None, "just the result"));
        assert_eq!(
            split_about("first line\nsecond"),
            (None, "first line\nsecond")
        );
        assert_eq!(
            split_about("[not about] result"),
            (None, "[not about] result")
        );
    }

    #[test]
    fn an_about_mark_alone_has_an_empty_result() {
        assert_eq!(split_about("[about: src/a.rs]"), (Some("src/a.rs"), ""));
    }

    #[test]
    fn short_text_is_kept_whole() {
        assert_eq!(kept("hello\n"), "hello");
        assert_eq!(kept("short result"), "short result");
        assert_eq!(kept_short("short result"), "short result");
    }

    #[test]
    fn long_text_keeps_its_start_and_end_with_a_note() {
        let lines: Vec<String> = (0..1000).map(|number| format!("line {number}")).collect();
        let text = lines.join("\n");
        let kept = kept(&text);
        assert!(kept.starts_with("line 0\n"), "{kept:.80}");
        assert!(kept.ends_with("line 999"), "{kept:.80}");
        assert!(kept.contains("lines left out"), "{kept:.200}");
        assert!(kept.len() < text.len());
    }

    #[test]
    fn long_text_without_line_breaks_is_cut_on_character_boundaries() {
        let text = "é".repeat(5000);
        let kept = kept(&text);
        assert!(kept.contains("…"), "{kept:.80}");
        assert!(kept.starts_with('é'));
        assert!(kept.ends_with('é'));

        let short = kept_short(&"ab".repeat(2000));
        assert!(short.contains('…'));
        assert!(short.len() < 4000);
    }
}
