//! Agent usage meter: the percentage limits Claude Code, Codex, OpenCode and Grok Build
//! report, shown as an overlay page in the workspace window like Settings.
//!
//! The readings live in the headless `agent-usage` crate; [`view`] renders
//! them, refreshes on request, and only reads providers whose usage access is
//! turned on in Settings > Providers.

mod view;

pub use view::{UsageEvent, UsageView, embedded};
