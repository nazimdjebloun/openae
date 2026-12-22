//! What openAE's crates need from the machine they run on, in one place:
//!
//! - [`process`]: launching command-line programs the way the user's shell
//!   would find them, without a console window flashing up;
//! - [`log`]: the log file every crate writes its failures to;
//! - [`owner`]: telling whether another running openAE uses the same data.

pub mod log;
pub mod owner;
pub mod process;
