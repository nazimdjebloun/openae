//! openAE's entry point: everything else is in the library (`lib.rs`).

// A GUI app in every build: Windows opens a console window, or a terminal
// tab, beside any other. What is logged is in openAE's log file.
#![windows_subsystem = "windows"]

fn main() {
    app::run();
}
