//! What openAE's crates need from the machine they run on, in one place:
//!
//! - [`process`]: launching command-line programs the way the user's shell
//!   would find them, without a console window flashing up;
//! - [`user_env`]: the variables the user's shell sets, for an openAE that was
//!   opened from the desktop;
//! - [`holders`]: which programs use a folder that is to be deleted;
//! - [`log`]: the log file every crate writes its failures to;
//! - [`no_project`]: an empty folder for programs that want one when no
//!   project is meant;
//! - [`owner`]: telling whether another running openAE uses the same data;
//! - [`running`]: one openAE per data folder, and what a second one says to it;
//! - [`steps`]: how what an agent did is kept as text;
//! - [`pictures`]: the folder of pictures agents looked at, and how the text
//!   of a message names them.

pub mod holders;
pub mod log;
pub mod no_project;
pub mod owner;
pub mod pictures;
pub mod process;
pub mod running;
pub mod steps;
pub mod user_env;
