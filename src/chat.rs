//! Chat: openAE drives Claude Code, Codex, OpenCode and Grok Build through one
//! provider-neutral harness interface.
//!
//! [`store::ChatStore`] owns the connected providers for one project window,
//! turns their event streams into per-conversation state, and persists
//! openAE-owned conversations, provider participations, canonical messages,
//! executions and versioned handoffs in SQLite (`crates/sessions`).
//! [`sessions::SessionList`] is the sidebar's grouped, filterable session
//! list; [`panel::ChatPanel`] is one openAE conversation's chat tab.
//!
//! A conversation keeps one stable openAE id while it switches providers in
//! place: each provider gets its own native session, and the next user
//! message after a switch carries a compacted handoff summary. Closing a
//! tab drops nothing: the session list reopens the conversation from local
//! state, [`drafts`] keeps what was typed (an empty chat goes with its tab), and [`pool`] keeps a project's
//! agents working while its window shows another. [`at_work`] says, for every
//! project, whether its agents work or wait for the user, and
//! [`unsent_projects`] whether something typed in it was not sent.
//!
//! The universal shapes come from `agent`; this module only renders
//! them and forwards user actions back.

pub(crate) mod at_work;
pub(crate) mod drafts;
pub mod panel;
pub(crate) mod pool;
pub mod sessions;
pub mod store;
pub mod ui;
pub(crate) mod unsent_projects;

pub use panel::ChatPanel;
pub use sessions::SessionList;
pub use store::{ChatEvent, ChatStore, Database, Folders, PutAway};
