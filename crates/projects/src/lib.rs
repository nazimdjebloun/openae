//! openAE's project registry and saved layouts: the folders openAE remembers in
//! `projects.json`, each project's saved window in `projects/<id>.json`, and
//! the legacy `state.json` model they migrated from.

mod projects;
pub mod state;

pub use projects::*;
