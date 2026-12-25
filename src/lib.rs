//! openAE's window: GPUI views over the state in the headless crates.

// Bootstrap and the shell.
mod app;
mod commands;
mod menu_bar;
mod one_window;
mod opening_window;
mod settings_window;
mod tab;
mod windows;
mod workspace;

// App-wide stores, shared by every window.
mod background_write;
mod project_store;
mod provider_store;
mod provider_updates;
mod settings_store;

// Features shown in the window.
mod agent_tools;
mod browser;
mod chat;
mod editor;
mod files;
mod gallery;
mod git;
mod github;
mod terminals;
mod usage;
mod worktrees;

// Look and feel, and small platform helpers.
mod assets;
mod perf;
mod ui;
mod when;

pub use app::run;
