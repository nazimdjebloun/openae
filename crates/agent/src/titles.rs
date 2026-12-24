//! What openAE's chats are called in the agents' own lists: their title with
//! [`MARK`] in front, so the user can tell them from the ones started there.
//! In openAE they go without it. The title is one the agent wrote; the rest
//! here is for those that have to be asked for it.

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

/// How much of the first message a title is written from.
const READ: usize = 2000;

/// What an agent without title writing of its own is told.
pub(crate) const RULES: &str = "You write titles for conversations between a user and a coding \
    agent. You get the user's first message. Don't answer it and don't do what it asks: reply \
    with only its title. At most six words, in the language of the message, in sentence case. \
    Name the subject and what the user wants of it, so that it is recognized weeks later. Mend \
    typos, and don't just repeat how the message begins. No quotes, no Markdown, no full stop.";

/// The part of `message` a title is written from.
pub(crate) fn beginning(message: &str) -> &str {
    let message = message.trim();
    message
        .char_indices()
        .nth(READ)
        .map_or(message, |(end, _)| &message[..end])
}

/// What is asked of an agent that was told the [`RULES`].
pub(crate) fn request(message: &str) -> String {
    format!(
        "Write the title for this first message:\n\n<message>\n{}\n</message>",
        beginning(message)
    )
}

/// The title in an agent's `answer`, if there is one.
pub(crate) fn cleaned(answer: &str) -> Option<String> {
    let line = answer
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let quotes = ['"', '\'', '`', '*', '“', '”', '«', '»', '#', ' '];
    let title = line.trim_matches(quotes).trim_end_matches('.');
    (!title.is_empty()).then(|| short(unmarked(title)))
}
