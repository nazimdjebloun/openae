//! The browser: web pages in tabs, opened by the user or by an agent, to
//! look at and test what they build.
//!
//! A [`WebPage`] lives in the app's list ([`list`]), not in its tab, so it
//! keeps running while its window shows another project. A [`BrowserPanel`]
//! is the tab that draws one and passes on the mouse and keyboard. The
//! pages run in one Chromium without a window ([`engine`]), which is
//! downloaded when the user asks for it; the `browser` crate drives it.
//!
//! There is no history, and nothing a page keeps outlives openAE. A layout
//! saves a tab's address only when it is on this computer.

mod body;
pub(crate) mod engine;
mod input;
pub(crate) mod list;
pub(crate) mod live;
mod panel;
#[cfg(test)]
mod tests;

pub(crate) use live::WebPage;
pub(crate) use panel::{BrowserAsks, BrowserPanel};
