//! One cold operation per invocation, or a persistent manual transport.
use anyhow::{ensure, Context, Result};
use philoop_music::{Output, Playback, Registry, Session, Stop};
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
            let output = match cmd["output"].as_str().unwrap_or("manual") {
                "manual" => Output::Manual,
                "paced" => Output::Paced,
                "device" => Output::Device,
                _ => anyhow::bail!("unknown output"),
            };
            // With a pattern, Play loops that MIDI clip on its own.
            match cmd.get("pattern") {
                Some(p) => {
                    s.prepare_pattern(p.as_str().context("pattern")?, 128, output, registry)?
                }
                None => s.prepare(128, output, registry)?,
            }
            Ok(s.status())
        }
        "pull" => {
            let frames = cmd["frames"]
                .as_u64()
                .filter(|n| (1..=1_000_000).contains(n))
                .context("pull requires 1..1000000 frames")?;
            Ok(json!({"audio":s.pull(frames as usize)?,"status":s.status()}))
        }
        "capture" => Ok(json!({"audio":s.capture(),"status":s.status()})),
        "timing" => Ok(json!(s.timing())),
        "object" => Ok(s.object(
            cmd["kind"].as_str().context("kind")?,
            cmd["id"].as_str().context("id")?,
        )),
        "prepare_audition" => {
            s.prepare_audition(128, Output::Manual)?;
            Ok(s.status())
        }
        "audition_wav" => {
            s.audition_wav(
                cmd["epoch"].as_u64().context("epoch")?,
                Path::new(cmd["path"].as_str().context("path")?),
            )?;
            Ok(s.status())
        }
        "audition_note" => {
            let note = serde_json::from_value(cmd["note"].clone()).context("note")?;
            let sounded = s.audition_note(
                cmd["epoch"].as_u64().context("epoch")?,
                cmd["track"].as_str().context("track")?,
                &note,
                &Registry::default(),
            )?;
            Ok(json!({"sounded":sounded,"status":s.status()}))
        }
        "operation_id" => Ok(json!({"operation":s.operation_id(gesture(&cmd)?)})),
        "receipt" if cmd.get("gesture").is_some() => {
            ensure!(cmd.get("id").is_none(), "use either id or gesture");
            s.receipt(&s.operation_id(gesture(&cmd)?))
        }
        "receipt" => s.receipt(cmd["id"].as_str().context("operation id")?),
        _ => s.command(cmd),
    }
}
fn gesture(cmd: &Value) -> Result<&str> {
    cmd["gesture"]
        .as_str()
        .filter(|g| !g.trim().is_empty())
        .context("gesture")
}
fn follower(path: &Path, cmd: &Value) -> Result<Playback> {
    let mut registry = Registry::default();
    if let Some(ids) = cmd.get("authorized") {
        for id in ids.as_array().context("authorized")? {
            registry.authorize(id.as_str().context("identity")?);
        }
    }
    let expected = cmd["expected"].as_str().context("expected token")?;
    let range = serde_json::from_value(cmd["range"].clone())?;
    let quantum = cmd["quantum"].as_u64().unwrap_or(128);
    let fade = cmd["fade"].as_u64().unwrap_or(128).try_into()?;
    if let Some(size) = cmd.get("bounded") {
        Playback::open_bounded(
            path,
            expected,
            range,
            quantum,
            fade,
            registry,
            size.as_u64().context("bounded block frames")?.try_into()?,
        )
    } else {
        Playback::open(path, expected, range, quantum, fade, registry)
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .context("usage: philoop-score PATH [--session|--follow|--pcm]")?;
    if path == "--help" || path == "describe" {
        println!(
            "{}",
            philoop_music::project(Path::new("."), json!({"op":"describe"}))?
        );
        return Ok(());
    }
    let path = Path::new(&path);
    let stdin = std::io::stdin().lock();
    if let Some(flag) = args.next() {
        ensure!(args.next().is_none(), "unexpected arguments");
        if flag == "--pcm" {
            let plan: Value = serde_json::from_reader(stdin)?;
            let mut listener = follower(path, &plan)?;
            listener.play(plan["repeat"] == true);
            let mut output = std::io::stdout().lock();
            loop {
                let block = listener.read(1024);
                if block.is_empty() {
                    let status = listener.status();
                    ensure!(status["error"].is_null(), "{}", status["error"]);
                    break;
                }
                let bytes: Vec<_> = block
                    .into_iter()
                    .flatten()
                    .flat_map(f32::to_le_bytes)
                    .collect();
                output.write_all(&bytes)?;
                for e in listener.events() {
                    if e["kind"] == "error" {
                        eprintln!("{e}");
                    }
                }
            }
            return Ok(());
        }
        if flag == "--follow" {
            let mut listener = None;
            let mut stdout = std::io::stdout().lock();
            for line in stdin.lines() {
                let line = line?;
                let result = (|| -> Result<Value> {
                    let cmd: Value = serde_json::from_str(&line)?;
                    if cmd["op"] == "open" {
                        ensure!(listener.is_none(), "already open");
                        listener = Some(follower(path, &cmd)?);
                        return Ok(listener.as_mut().unwrap().status());
                    }
                    listener.as_mut().context("open first")?.command(&cmd)
                })();
                writeln!(stdout, "{}", answer(result))?;
                stdout.flush()?;
            }
            return Ok(());
        }
        ensure!(flag == "--session", "expected --session");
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
            philoop_music::project(path, serde_json::from_reader(stdin)?)?
        );
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        if std::env::args_os().nth(2).is_some_and(|v| v == "--pcm") {
            eprintln!("{e:#}");
        } else {
            println!("{}", answer(Err(e)));
        }
        std::process::exit(1);
    }
}
