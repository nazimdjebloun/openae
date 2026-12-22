//! Web addresses in a terminal: those a program marked as links, and those
//! that are just text.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

/// The address at `point`.
pub(crate) fn at<T>(term: &Term<T>, point: Point) -> Option<String> {
    let grid = term.grid();
    if let Some(link) = grid[point].hyperlink() {
        return is_web(link.uri()).then(|| link.uri().to_owned());
    }
    let last = term.last_column();
    let wraps = |line: Line| grid[line][last].flags.contains(Flags::WRAPLINE);
    // The whole line, however many rows it wraps over.
    let mut line = point.line;
    while line > term.topmost_line() && wraps(line - 1) {
        line -= 1;
    }
    let mut text = Vec::new();
    let mut hit = 0;
    loop {
        for column in 0..term.columns() {
            if line == point.line && column == point.column.0 {
                hit = text.len();
            }
            text.push(grid[line][Column(column)].c);
        }
        if !wraps(line) || line >= term.bottommost_line() {
            break;
        }
        line += 1;
    }
    address_at(&text, hit)
}

fn is_web(address: &str) -> bool {
    address.starts_with("http://") || address.starts_with("https://")
}

/// The address covering position `hit` of `text`.
fn address_at(text: &[char], hit: usize) -> Option<String> {
    let ends = |character: char| {
        character.is_whitespace()
            || character.is_control()
            || matches!(character, '"' | '\'' | '`' | '<' | '>' | '│' | '|')
    };
    if ends(*text.get(hit)?) {
        return None;
    }
    let start = text[..hit]
        .iter()
        .rposition(|character| ends(*character))
        .map_or(0, |before| before + 1);
    let end = text[hit..]
        .iter()
        .position(|character| ends(*character))
        .map_or(text.len(), |length| hit + length);
    let word: String = text[start..end].iter().collect();
    let from = word.find("https://").or_else(|| word.find("http://"))?;
    if hit - start < word[..from].chars().count() {
        return None;
    }
    let mut address = &word[from..];
    // Punctuation after an address, and a bracket that closes around it,
    // belong to the sentence.
    loop {
        let shorter = address.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let shorter = match shorter.chars().last() {
            Some(')') if !shorter.contains('(') => &shorter[..shorter.len() - 1],
            Some(']') if !shorter.contains('[') => &shorter[..shorter.len() - 1],
            _ => shorter,
        };
        if shorter == address {
            break;
        }
        address = shorter;
    }
    (address.len() > "https://".len()).then(|| address.to_owned())
}

#[cfg(test)]
mod tests {
    use super::address_at;

    fn at(text: &str, hit: usize) -> Option<String> {
        address_at(&text.chars().collect::<Vec<_>>(), hit)
    }

    #[test]
    fn finds_the_address_under_the_pointer() {
        let text = "  Local:   http://localhost:5173/  (ready)";
        assert_eq!(at(text, 15).as_deref(), Some("http://localhost:5173/"));
        assert_eq!(at(text, 4), None);
    }

    #[test]
    fn leaves_the_sentence_out() {
        let text = "see (https://a.dev/x).";
        assert_eq!(at(text, 10).as_deref(), Some("https://a.dev/x"));
        assert_eq!(at(text, 4), None);
    }
}
