//! One cold operation per invocation, or a persistent manual transport.
use anyhow::{ensure, Context, Result};
use endpin_session::{Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::{
    io::{BufRead, Write},
    path::Path,
};

fn answer(result: Result<Value>) -> Value {
    result.unwrap_or_else(|e| json!({"error":format!("{e:#}")}))
}

fn control(path: &Path, session: &mut Option<Session>, cmd: Value) -> Result<Value> {
    let op = cmd["op"].as_str().context("expected op")?;
    if op == "open" {
        ensure!(session.is_none(), "already open");
        let s = Session::open_native(
            path,
            cmd["actor"].as_str().context("actor")?,
            Stop::default(),
        )?;
        ensure!(
            s.status()["token"] == cmd["expected"],
            "stale workspace token"
        );
        let snap = s.snapshot();
        *session = Some(s);
        return Ok(snap);
    }
    let s = session.as_mut().context("open first")?;
    match op {
        "snapshot" => Ok(s.snapshot()),
        "status" => Ok(s.status()),
        "poll" => Ok(json!({"events":s.poll(),"status":s.status()})),
        "prepare" => {
            let mut registry = Registry::default();
            if let Some(ids) = cmd.get("authorized") {
                for id in ids.as_array().context("expected identities")? {
                    registry.authorize(id.as_str().context("identity")?);
                }
            }
            s.prepare(128, Output::Manual, registry)?;
            Ok(s.status())
        }
        "pull" => {
            let frames = cmd["frames"]
                .as_u64()
                .filter(|n| (1..=1_000_000).contains(n))
                .context("pull requires 1..1000000 frames")?;
            Ok(json!({"audio":s.pull(frames as usize)?,"status":s.status()}))
        }
        "preflight" => s.preflight(),
        "authorize_upgrade" => {
            s.authorize_upgrade(&cmd["preflight"])?;
            Ok(s.status())
        }
        "receipt" => s.receipt(cmd["id"].as_str().context("operation id")?),
        _ => s.command(cmd),
    }
}
fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .context("usage: endpin-native PATH [--session]")?;
    let path = Path::new(&path);
    let stdin = std::io::stdin().lock();
    if let Some(flag) = args.next() {
        ensure!(
            flag == "--session" && args.next().is_none(),
            "expected --session"
        );
        let mut session = None;
        let mut stdout = std::io::stdout().lock();
        for line in stdin.lines() {
            let line = line?;
            let result = serde_json::from_str(&line)
                .map_err(anyhow::Error::from)
                .and_then(|v| control(path, &mut session, v));
            writeln!(stdout, "{}", answer(result))?;
            stdout.flush()?;
        }
    } else {
        println!(
            "{}",
            endpin_session::project(path, serde_json::from_reader(stdin)?)?
        );
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        println!("{}", answer(Err(e)));
        std::process::exit(1);
    }
}
