//! One trusted local caller per invocation. No TCP server and no audio device.
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
fn main() -> anyhow::Result<()> {
    if let Some(folder) = std::env::args_os().nth(1) {
        if folder == "--inspect-native" {
            return philoop_engine::plugin::catalog::inspect_worker();
        }
        if folder == "--mcp" {
            return philoop_agent::mcp::serve(io::stdin().lock(), io::stdout().lock());
        }
        if folder == "--help" || folder == "-h" {
            println!("Send one JSON object per line on stdin. Keep the process open between requests.\nUse --mcp for the trusted local philoop tool over stdio.");
            println!(
                r#"Send {{"op":"describe"}} for the full guide or {{"op":"describe","operation":"listen"}} for one command."#
            );
            println!("Use new or open with an approved .phlp path. Inspect the token and digest before editing. Use playlist:false with new for a plain score.");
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
