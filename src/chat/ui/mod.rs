//! The chat interface's components, kept apart from the chat's logic.
//!
//! [`crate::chat::store`] owns the harness and the sessions; everything here
//! only draws them, and the picker sends its choices back through the store.
//! One file per piece:
//!
//! - [`brand`]: the harnesses the picker offers and their brand marks.
//! - [`activity`]: the compact activity model that folds consecutive tool
//!   calls into one section without exposing reasoning text.
//! - [`composer`]: the multiline message composer anchored to the bottom of a
//!   chat tab, its model and permission selectors and its send/stop action.
//! - [`harness_picker`]: the popup that picks a harness and a model.
//! - [`mode_picker`]: the popup that picks what the agent may do unasked.
//! - [`place`]: the folder a chat works in, in the composer and its drawer.
//! - [`seen`]: the pictures a tool call looked at.
//! - [`sent`]: the files sent along with a message.
//! - [`steps`]: the line a step of work is on.
//! - [`switching`]: a chat moving to another agent, in the composer's drawer
//!   and in the conversation.
//! - [`transcript`]: the conversation's row model and markdown, notice and
//!   error components.
//! - [`transcript_view`]: the stateful, virtualized transcript with
//!   expandable activity groups, tool details, tail following and
//!   "Jump to latest".
//!
//! The harness and model picks are wired to the store.

pub mod activity;
pub mod activity_monitor;
pub mod brand;
pub mod composer;
pub mod from_chat;
pub mod harness_picker;
pub mod mode_picker;
pub mod place;
pub mod seen;
pub mod sent;
pub mod steps;
pub mod switching;
pub mod transcript;
pub mod transcript_view;

use gpui_kit::{Pixels, px};

pub use harness_picker::HarnessPicker;
pub use mode_picker::ModePicker;
pub use transcript_view::{ActivityPage, TranscriptEvent, TranscriptView};

/// The widest the conversation column (header contents, transcript and
/// composer) grows. Narrower panes use their full width.
pub const COLUMN_WIDTH: Pixels = px(900.);

/// The width of the harness/model/effort popup: provider rail, searchable
/// model list and effort rail, staying inside the content card beside
/// the composer's model pill.
pub const PICKER_WIDTH: Pixels = px(420.);
