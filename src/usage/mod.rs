//! Agent usage meter: a standalone OS window showing the percentage limits
//! Claude Code, Codex and OpenCode report.
//!
//! The readings live in the headless `agent-usage` crate; [`window`] renders
//! them, refreshes on request, and only reads providers whose usage access is
//! turned on in Settings > Providers.

mod window;

pub use window::open;
