//! A tiny executable wrapper around [`agent::grok::run_mcp_bridge`], used by
//! live tests (set `OPENAE_GROK_MCP_BRIDGE` to its path). The app itself uses
//! `openae.exe --mcp-bridge ...` directly.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let endpoint = args
        .iter()
        .position(|arg| arg == "--mcp-bridge")
        .and_then(|index| args.get(index + 1));
    let token = args
        .iter()
        .position(|arg| arg == "--mcp-bridge")
        .and_then(|index| args.get(index + 2));
    if let (Some(endpoint), Some(token)) = (endpoint, token) {
        let _ = agent::grok::run_mcp_bridge(endpoint, token);
    }
}
