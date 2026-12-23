use crate::{performance, statistics};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

struct Desktop {
    child: Child,
    results: Receiver<String>,
}

impl Desktop {
    fn start(binary: &Path) -> Result<Self> {
        let mut child = Command::new(binary)
            .args([
                "confirmation::desktop_edit_confirmation",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env_remove("PHILOOP_TRACE_DIR")
            .env("PHILOOP_PAIRED_EDITS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = BufReader::new(child.stdout.take().unwrap());
        let (send, results) = mpsc::channel();
        thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if line.starts_with("confirmed ") && send.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, results })
    }

    fn measure(&mut self, events: usize) -> Result<f64> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{events}")?;
        let line = self
            .results
            .recv_timeout(Duration::from_secs(360))
            .context("Desktop did not return a confirmed edit")?;
        let elapsed = seconds(&line, events)?;
        println!("Confirmed one edit in {elapsed:.3} s");
        Ok(elapsed)
    }

    fn finish(&mut self) -> Result<()> {
        drop(self.child.stdin.take());
        ensure!(self.child.wait()?.success(), "Desktop benchmark failed");
        Ok(())
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn seconds(line: &str, events: usize) -> Result<f64> {
    let millis: f64 = line
        .strip_prefix(&format!("confirmed {events} "))
        .context("Unexpected desktop confirmation")?
        .parse()?;
    ensure!(
        millis.is_finite() && millis > 0.,
        "Invalid confirmation time"
    );
    Ok(millis / 1000.)
}

pub fn compare(base: &Path, head: &Path) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    for size in [1, 10, 50] {
        let name = format!("{size}k · Edit confirmation");
        rows.extend(performance::with_confirmation(&name, || {
            let mut apps = [Desktop::start(base)?, Desktop::start(head)?];
            let pairs = performance::paired(&name, |side| apps[side].measure(size * 1000))?;
            for app in &mut apps {
                app.finish()?;
            }
            let mut row = statistics::summarize(&name, "s", &pairs)?;
            row["samples"] = json!({"base":pairs.len(),"head":pairs.len()});
            Ok(vec![row])
        })?);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confirms_only_the_requested_project_and_duration() {
        assert_eq!(seconds("confirmed 50000 32934.5", 50000).unwrap(), 32.9345);
        for line in [
            "confirmed 1000 2",
            "confirmed 50000 NaN",
            "confirmed 50000 -1",
            "confirmed 50000 0",
            "ignored",
        ] {
            assert!(seconds(line, 50000).is_err());
        }
    }
}
