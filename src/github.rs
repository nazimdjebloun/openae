//! GitHub in the window: the signed-in account (one per app), each repo's
//! remote state, the sidebar's GitHub panel, and pull request, issue, CI
//! run and repo overview tabs. All reads go through `forge`'s `Forge` trait; nothing
//! here speaks HTTP.

pub(crate) mod account;
pub(crate) mod compose_panel;
pub(crate) mod dispatch_panel;
pub(crate) mod forge_store;
pub(crate) mod images;
pub(crate) mod issue_panel;
pub(crate) mod job_log;
pub(crate) mod panel;
pub(crate) mod pr_file_diff;
pub(crate) mod pr_panel;
pub(crate) mod reads;
pub(crate) mod repo_panel;
pub(crate) mod run_panel;
pub(crate) mod sample;
pub(crate) mod tools;
pub(crate) mod widgets;
pub(crate) mod write;
