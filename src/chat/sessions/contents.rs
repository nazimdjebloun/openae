//! What the session list shows, read from the store before anything is
//! drawn: which threads are in which section and in what order, and what is
//! wrong with the providers.

use super::data::{RowData, section_of};
use super::*;

/// Everything one drawing of the list needs from the store.
pub(super) struct Contents {
    pub(super) filter: SessionFilter,
    pub(super) project: String,
    pub(super) root: String,
    /// The search text is not empty.
    pub(super) searching: bool,
    /// A provider is still being asked for its sessions.
    pub(super) connecting: bool,
    pub(super) problems: Vec<Problem>,
    /// openAE's threads by [`Section::index`], each in display order.
    threads: [Vec<RowData>; Section::COUNT],
    /// Provider sessions that are not openAE sessions.
    pub(super) external: Vec<DiscoveredSessionRecord>,
}

/// One line under the list about a provider.
pub(super) struct Problem {
    pub(super) id: String,
    pub(super) words: String,
    pub(super) detail: String,
    /// It failed, rather than not offering sessions at all.
    pub(super) failed: bool,
}

impl Contents {
    /// Reads the threads and sessions with `query` in their title.
    pub(super) fn read(store: &ChatStore, query: &str, now: i64, cx: &App) -> Self {
        let query = query.trim().to_lowercase();
        let matches = |title: &str| query.is_empty() || title.to_lowercase().contains(&query);
        let filter = store.filter();
        let mut threads: [Vec<RowData>; Section::COUNT] = Default::default();
        for row in store.conversations() {
            // A delegated sub-agent has no row of its own; it lives under
            // its parent chat and the activity panel.
            if store.is_delegated(&row.record.id) {
                continue;
            }
            let row = RowData::from_row(store, row, now, cx);
            if matches(&row.title) {
                threads[section_of(&row).index()].push(row);
            }
        }
        for section in Section::THREADS {
            sort(section, &mut threads[section.index()]);
        }
        let external = match filter {
            SessionFilter::AllProviderSessions => store
                .external_sessions()
                .iter()
                .filter(|session| matches(&session.title))
                .cloned()
                .collect(),
            SessionFilter::OpenAeSessions => Vec::new(),
        };
        Self {
            filter,
            project: store.project_name(),
            root: store.root().display().to_string(),
            searching: !query.is_empty(),
            connecting: HarnessKind::ALL
                .into_iter()
                .any(|kind| store.connecting_provider(kind)),
            problems: problems(store, filter),
            threads,
            external,
        }
    }

    /// Whether there is nothing to list in any section.
    pub(super) fn is_empty(&self) -> bool {
        self.external.is_empty() && self.threads.iter().all(Vec::is_empty)
    }

    /// Hands over a section's threads to draw.
    pub(super) fn take(&mut self, section: Section) -> Vec<RowData> {
        std::mem::take(&mut self.threads[section.index()])
    }

    /// What an empty list says, and what to do about it.
    pub(super) fn nothing_here(&self) -> (&'static str, &'static str) {
        if self.searching {
            return (
                "No conversations match your search",
                "Try a different title or clear the search.",
            );
        }
        match self.filter {
            SessionFilter::AllProviderSessions if self.connecting => (
                "Looking for provider sessions…",
                "Checking the providers connected to this project.",
            ),
            SessionFilter::AllProviderSessions => (
                "No provider sessions found",
                "Start a session in a provider for this project, or refresh discovery.",
            ),
            SessionFilter::OpenAeSessions => (
                "No conversations yet",
                "Start a new conversation with the + button above.",
            ),
        }
    }
}

/// Puts a section's threads newest first: by when the turn started while they
/// work, by when they were put away once they are, else by their last activity.
fn sort(section: Section, rows: &mut [RowData]) {
    if section == Section::Working {
        rows.sort_by(|a, b| started(b).cmp(&started(a)).then_with(|| a.id.cmp(&b.id)));
        return;
    }
    let put_away = |row: &RowData| match section {
        Section::Archived => row.archived_at,
        Section::Trash => row.deleted_at,
        Section::Done => row.done_at,
        Section::Inactive | Section::Working | Section::Snoozed | Section::Provider => None,
    };
    rows.sort_by(|a, b| {
        put_away(b)
            .cmp(&put_away(a))
            .then_with(|| b.last_activity.cmp(&a.last_activity))
            .then_with(|| b.id.cmp(&a.id))
    });
}

/// When a working thread's turn started.
fn started(row: &RowData) -> i64 {
    row.execution
        .as_ref()
        .map_or(row.last_activity, |execution| {
            execution.started_at.unwrap_or(execution.created_at)
        })
}

/// What is wrong with the providers the list shows.
fn problems(store: &ChatStore, filter: SessionFilter) -> Vec<Problem> {
    let failed = |id: String, kind: HarnessKind, error: &str| {
        let category = agent::events::classify_error(error, None);
        let title = crate::chat::ui::transcript::error_copy(category).0;
        Problem {
            id,
            words: format!("{}: {title}", kind.label()),
            detail: error.to_owned(),
            failed: true,
        }
    };
    if filter == SessionFilter::OpenAeSessions {
        return store
            .connect_error()
            .map(|error| failed("chat-error".to_owned(), store.default_provider(), &error))
            .into_iter()
            .collect();
    }
    let unsupported = store.unsupported_discovery().map(|kind| {
        let words = format!("{} doesn't support session discovery", kind.label());
        Problem {
            id: format!("discovery-unsupported-{}", kind.id()),
            detail: words.clone(),
            words,
            failed: false,
        }
    });
    let errors = store
        .errors()
        .into_iter()
        .map(|(kind, error)| failed(format!("discovery-error-{}", kind.id()), kind, &error));
    unsupported.chain(errors).collect()
}
