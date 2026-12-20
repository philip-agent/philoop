//! One trusted local caller per invocation. No TCP server and no audio device.
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
fn main() -> anyhow::Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    philoop_agent::use_bundled_compiler();
    if let Some(folder) = std::env::args_os().nth(1) {
        if folder == "--mcp" {
            return philoop_agent::mcp::serve(io::stdin().lock(), io::stdout().lock());
        }
        if folder == "--help" || folder == "-h" {
            println!("Use --mcp for a trusted local MCP client with full JSON-lines access. Use op describe for editing commands and playlist:false for direct timeline access.");
            println!("Philoop agent reads one JSON object per line on stdin. Keep the process open between requests.\nStart with op new (path, optional bpm; the song grows with its content) or open (path to an approved .sqlite). Verify token and digest.\nUse inspect, source, edit, section, import, listen, export or handoff.\nFor checked changes see docs/agent-api.md. Never authorize unfamiliar source or builds.");
            return Ok(());
        }
        anyhow::ensure!(folder == "--listen", "Use JSON lines on stdin");
        return philoop_agent::listen::serve(&std::path::PathBuf::from(
            std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("Missing scope directory"))?,
        ));
    }
    let mut desk = philoop_agent::Desk::default();
    for line in io::stdin().lock().lines() {
        let result = serde_json::from_str::<Value>(&line?)
            .map_err(anyhow::Error::from)
            .and_then(|cmd| desk.request(&cmd, false));
        println!(
            "{}",
            result.unwrap_or_else(|e| json!({"error":format!("{e:#}")}))
        );
        io::stdout().flush()?;
    }
    Ok(())
}
