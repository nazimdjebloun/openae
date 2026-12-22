//! openAE's browser with no UI.
//!
//! An [`Engine`] is one Chromium without a window, driven over a private
//! pipe. It opens [`Page`]s, which send [`Picture`]s of themselves for the
//! UI to draw, take the user's mouse and keys, and are read and worked by
//! agents as an outline. Nothing a page keeps outlives the engine.

pub mod address;
mod cdp;
mod engine;
mod input;
pub mod install;
mod look;
mod page;
mod picture;
mod pipe;

pub use cdp::Trouble;
pub use engine::{Engine, Jar};
pub use input::{Button, Held, Mouse, chord};
pub use page::{Dialog, DialogKind, Level, Line, Page, Request, Signal, Signals, State, Viewport};
pub use picture::Picture;
pub use url::Url;
