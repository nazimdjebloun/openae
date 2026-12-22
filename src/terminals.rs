//! Terminals: shells in tabs, opened by the user or by an agent.
//!
//! A [`Terminal`] lives in the app's list ([`list`]), not in its tab, so it
//! keeps running while its window shows another project. A
//! [`TerminalPanel`] is the tab that draws one. The shell itself, its
//! screen and its escape codes are the `terminal` crate's.
//!
//! What a terminal prints is never saved: a layout keeps only the folder a
//! terminal was in, and opens a new shell there.

mod grid;
mod icons;
mod input;
pub(crate) mod list;
mod live;
mod panel;
mod preview;
#[cfg(test)]
mod tests;

pub(crate) use live::Terminal;
pub(crate) use panel::{TerminalAsks, TerminalPanel};
pub(crate) use preview::preview;
