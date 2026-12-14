//! One trusted local caller per invocation. No TCP server and no audio device.
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    roomful::use_bundled_compiler();
    if let Some(folder) = std::env::args_os().nth(1) {
        if folder == "--help" || folder == "-h" {
            println!("Roomful agent reads one JSON object per line on stdin. Keep the process open between requests.\nStart with op new (path and seconds) or open (path to an approved .sqlite). Verify token and digest.\nUse inspect, source, edit, section, import, listen, export, handoff, publish, fork or bundle.\nFor checked changes see NATIVE.md. Never authorize unfamiliar source or builds.");
            return Ok(());
        }
        anyhow::ensure!(folder == "--listen", "Use JSON lines on stdin");
        return roomful::listen::serve(&std::path::PathBuf::from(
            std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("Missing scope directory"))?,
        ));
    }
    let mut desk = roomful::Desk::default();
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
