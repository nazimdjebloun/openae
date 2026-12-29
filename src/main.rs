//! openAE's entry point: everything else is in the library (`lib.rs`).

// A GUI app in every build: Windows opens a console window, or a terminal
// tab, beside any other. What is logged is in openAE's log file.
#![windows_subsystem = "windows"]

fn main() {
    // Agents launch this same program as their MCP bridge for openAE's own
    // tools. That runs before any GUI or data-folder setup.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--mcp-bridge")
        && let (Some(endpoint), Some(token)) = (args.get(2), args.get(3))
    {
        let _ = agent::grok::run_mcp_bridge(endpoint, token);
        return;
    }
    app::run();
}
