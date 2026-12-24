//! What openAE's chats are called in the agents' own lists: their title with
//! [`MARK`] in front, so the user can tell them from the ones started there.
//! In openAE they go without it.

/// Stands before the title of a chat openAE started.
pub const MARK: &str = "openAE · ";

/// How many characters of a title are read and given, the mark aside.
const LONGEST: usize = 80;

/// `title` as the agent gets it.
#[must_use]
pub fn marked(title: &str) -> String {
    format!("{MARK}{}", short(unmarked(title)))
}

/// `title` as openAE shows it.
#[must_use]
pub fn unmarked(title: &str) -> &str {
    let title = title.trim();
    title.strip_prefix(MARK).map_or(title, str::trim_start)
}

/// Whether an agent's title still says it is openAE's.
#[must_use]
pub fn is_marked(title: &str) -> bool {
    title.trim_start().starts_with(MARK)
}

/// A title of at most [`LONGEST`] characters; the mark doesn't count, so a
/// title comes back from the agent as it was given.
#[must_use]
pub fn short(title: &str) -> String {
    let title = title.trim();
    let mark = if is_marked(title) { MARK } else { "" };
    let rest = &title[mark.len()..];
    if rest.chars().count() <= LONGEST {
        return title.to_owned();
    }
    let kept: String = rest.chars().take(LONGEST - 1).collect();
    format!("{mark}{}…", kept.trim_end())
}
