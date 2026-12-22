//! Small persistence building blocks shared by openAE's stores.
//!
//! - [`store`]: JSON written atomically, unreadable files set aside as
//!   `<path>.bak`, and a clock for timestamps.
//! - [`Queue`]: a write-behind queue that writes the newest content of each
//!   file, one write at a time.
//! - [`LoadProblem`]: why a state file was set aside or left alone.

pub mod queue;
pub mod store;

pub use queue::Queue;
pub use store::{backup_path, set_aside, unix_now, write_atomic};

/// Why a state file was set aside or left untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadProblem {
    /// It isn't valid state JSON.
    Corrupt(String),
    /// These values in it couldn't be used; the rest was.
    Partial(Vec<String>),
    /// It was saved by a version this build doesn't know.
    UnknownVersion(u32),
}
