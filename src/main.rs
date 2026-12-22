//! openAE's entry point: everything else is in the library (`lib.rs`).

// Release builds are GUI apps: no console window behind them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    app::run();
}
