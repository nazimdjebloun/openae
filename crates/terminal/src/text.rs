//! A terminal as plain text, for an agent to read.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

use crate::Session;

/// Every line of the scrollback and the screen, wrapped ones joined.
pub(crate) fn lines<T>(term: &Term<T>) -> Vec<String> {
    let grid = term.grid();
    let last_column = term.last_column();
    let mut lines = Vec::new();
    let mut line = String::new();
    for index in term.topmost_line().0..=term.bottommost_line().0 {
        let row = &grid[Line(index)];
        for column in 0..term.columns() {
            let cell = &row[Column(column)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            line.push(if cell.c.is_control() { ' ' } else { cell.c });
            line.extend(cell.zerowidth().unwrap_or_default());
        }
        if row[last_column].flags.contains(Flags::WRAPLINE) {
            continue;
        }
        line.truncate(line.trim_end().len());
        lines.push(std::mem::take(&mut line));
    }
    if !line.trim_end().is_empty() {
        lines.push(line.trim_end().to_owned());
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// Reads a session bit by bit: each read gives what came since the last.
#[derive(Debug, Clone, Default)]
pub struct Reader {
    /// The last lines seen, to find the place again.
    seen: Vec<String>,
    /// How many lines there were then.
    count: usize,
}

/// How many lines a [`Reader`] keeps to find its place.
const ANCHOR: usize = 8;

impl Reader {
    /// The lines since the last read. The line being written then comes
    /// again when it has changed; after a clear, everything does.
    pub fn read(&mut self, session: &Session) -> Vec<String> {
        self.advance(session.lines())
    }

    fn advance(&mut self, lines: Vec<String>) -> Vec<String> {
        let start = self.place(&lines);
        self.count = lines.len();
        self.seen = lines[lines.len().saturating_sub(ANCHOR)..].to_vec();
        lines[start..].to_vec()
    }

    /// Where the unread lines start.
    fn place(&self, lines: &[String]) -> usize {
        let Some((last, before)) = self.seen.split_last() else {
            return 0;
        };
        // The lines before the last one don't change once written. The last
        // may be anything by now: a prompt has parts on its right, so what is
        // typed lands in the middle of it.
        let follows = |end: usize| {
            end >= before.len() && end < lines.len() && lines[end - before.len()..end] == *before
        };
        // Where it was, or further up because old lines fell off the top.
        let from = self.count.saturating_sub(1);
        match (0..=from).rev().find(|end| follows(*end)) {
            Some(end) if lines[end] == *last => end + 1,
            Some(end) => end,
            None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Reader;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn a_reader_gives_only_what_is_new() {
        let mut reader = Reader::default();
        assert_eq!(reader.advance(lines(&["a", "b", "> "])).len(), 3);
        assert!(reader.advance(lines(&["a", "b", "> "])).is_empty());
        // The prompt grew, and output followed it.
        assert_eq!(
            reader.advance(lines(&["a", "b", "> ls", "file"])),
            lines(&["> ls", "file"])
        );
    }

    #[test]
    fn a_reader_keeps_its_place_when_a_prompt_has_a_right_side() {
        let mut reader = Reader::default();
        reader.advance(lines(&["out", "~ >        12:00"]));
        assert_eq!(
            reader.advance(lines(&[
                "out",
                "~ > ls     12:00",
                "file",
                "~ >        12:01"
            ])),
            lines(&["~ > ls     12:00", "file", "~ >        12:01"])
        );
    }

    #[test]
    fn a_reader_finds_its_place_when_old_lines_fall_off() {
        // Lines fall off only when the scrollback is full, so there are
        // always more of them than a reader keeps.
        let numbers = |range: std::ops::Range<u32>| range.map(|n| n.to_string()).collect();
        let mut reader = Reader::default();
        reader.advance(numbers(0..50));
        assert_eq!(reader.advance(numbers(3..52)), lines(&["50", "51"]));
    }

    #[test]
    fn a_reader_starts_over_after_a_clear() {
        let mut reader = Reader::default();
        reader.advance(lines(&["1", "2", "3"]));
        assert_eq!(reader.advance(lines(&["new"])), lines(&["new"]));
    }
}
