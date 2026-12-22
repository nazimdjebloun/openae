//! Terminals with no UI.
//!
//! A [`Session`] is one shell in a pseudoterminal and the screen it draws.
//! The UI draws a [`Frame`] of it, sends it keys ([`keys`]) and mouse
//! ([`mouse`]) as escape codes, and listens to its [`Signal`]s. An agent
//! reads the same session as plain text ([`Session::lines`]).

mod frame;
pub mod keys;
mod links;
pub mod mouse;
mod running;
mod session;
mod shell;
mod text;

pub use frame::{Cursor, CursorShape, Frame, Ink, Segment, SelectedSpan, Style};
pub use session::{GridSize, Modes, SelectBy, Session, Signal, Signals};
pub use shell::Launch;
pub use text::Reader;
