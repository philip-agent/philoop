//! Manual transport for JSON and MCP. Playback, an active audition and
//! the lifetime of released writes are independent. Only successful replies
//! advance the client's cursor. All fallible work precedes delivery.
use super::*;
use std::collections::VecDeque;

pub(crate) fn describe() -> Value {
    json!({
        "start_monitor": {
            "summary": "Start a private Manual session with the current workspace token. Supply 1 to 65536 visits in playback order, each a section name or [start, stop) in frames. Optional repeat loops the route. Only pull advances audio.",
            "example": {"op":"start_monitor","token":"T","visits":[[0,2400]],"repeat":true}
        },
        "audition": {
            "summary": "Try temporary edits. Give each gesture a fresh ID and resend its complete edits on each update. Pull to compare, then cancel, commit or release that gesture. Use preview for structural changes.",
            "example": {"op":"audition","token":"T","gesture":"trim-1","edits":[{"path":["tracks","backing","gain"],"value":0.6}]}
        },
        "pull": {
            "summary": "Read 1 to 65536 frames as audio (stereo float pairs), heard and state. heard records the base token, verified_before_pull, gesture and pending operations. private marks draft or unconfirmed audio. state.applied and applied_at identify the applied revision and output frame.",
            "example": {"op":"pull","token":"T","frames":2400}
        },
        "cancel": {
            "summary": "Discard the active audition and leave earlier queued writes intact.",
            "example": {"op":"cancel","token":"T","gesture":"trim-1"}
        },
        "commit": {
            "summary": "Save the active audition and wait for writes. Returns a snapshot with monitor state, changed and edit_token (null if unchanged). On failure check monitor_status before retrying.",
            "example": {"op":"commit","token":"T","gesture":"trim-1"}
        },
        "release": {
            "summary": "Queue the active audition for saving. Returns operation (null if unchanged) and state. Use a new gesture while writes are pending. Poll monitor_status until pending is zero.",
            "example": {"op":"release","token":"T","gesture":"trim-1"}
        },
        "monitor_status": {
            "summary": "Use the last monitor token. Read token and receipts on every response, under state for pull and release, under monitor for commit. Match operation IDs to saved tokens or rejected edits. On error or head_unverified, check outcomes, inspect the latest score and restart before continuing.",
            "example": {"op":"monitor_status","token":"T"}
        },
        "stop_monitor": {
            "summary": "Stop immediately and cancel the held audition. Poll monitor_status for outstanding writes even after stopping. A replacement monitor returns the old state in previous_monitor.",
            "example": {"op":"stop_monitor","token":"T"}
        }
    })
}

pub(crate) struct Monitor {
    session: music::Session,
    gesture: Option<(String, Vec<Value>)>,
    pending: VecDeque<Value>,
    receipts: Vec<Value>,
    last_token: String,
    stopped: bool,
    problem: Option<String>,
}
impl Monitor {
    fn interrupt(&mut self) {
        self.session.stop_handle().stop();
        self.stopped = true;
        if let Some((gesture, edits)) = self.gesture.take() {
            self.receipts
                .push(json!({"kind":"cancelled","gesture":gesture,"edits":edits}));
        }
    }

    fn collect(&mut self) {
        for event in self.session.poll() {
            if event["kind"] == "saved" {
                let mut event = event;
                if let Some(row) = self.pending.pop_front() {
                    debug_assert_eq!(row["operation"], event["operation"]);
                    event["gesture"] = row["gesture"].clone();
                }
                self.receipts.push(event);
            } else {
                let message = event["error"]
                    .as_str()
                    .unwrap_or("Workspace changed. Inspect before restarting the monitor.");
                self.problem.get_or_insert_with(|| message.to_owned());
                for mut draft in self.pending.drain(..) {
                    draft["kind"] = json!("rejected");
                    draft["reason"] = json!(message);
                    self.receipts.push(draft);
                }
                self.interrupt();
            }
        }
    }
    fn response(&mut self) -> Value {
        let mut state = self.session.status();
        self.last_token = state["token"].as_str().unwrap().to_owned();
        state["receipts"] = Value::Array(std::mem::take(&mut self.receipts));
        state["pending_operations"] = json!(self.pending);
        state["pending"] = json!(self.pending.len());
        state["gesture"] = json!(self.gesture.as_ref().map(|g| &g.0));
        state["stopped"] = json!(self.stopped);
        // The meters on the track headers and Mixer strips: each side's
        // loudest sample since the last response, by track and Master.
        state["levels"] = json!(self.session.levels());
        if self.stopped {
            state["playing"] = json!(false);
            state["starting"] = json!(false);
        }
        if let Some(message) = &self.problem {
            state["error"] = json!(message);
        }
        state
    }
}
impl Desk {
    pub(super) fn check_monitor_replacement(&mut self) -> Result<()> {
        if let Some(m) = &mut self.monitor {
            m.collect();
            ensure!(
                m.pending.is_empty(),
                "Read monitor_status for outstanding operations before replacing this monitor"
            );
            ensure!(
                m.gesture.is_none(),
                "Cancel the current audition or stop_monitor before switching"
            );
        }
        Ok(())
    }

    pub(super) fn retire_monitor(&mut self, out: &mut Value) {
        if let Some(mut old) = self.monitor.take() {
            old.interrupt();
            out["previous_monitor"] = old.response();
        }
    }
    pub(super) fn monitor(&mut self, cmd: &Value) -> Result<Value> {
        let token = field(cmd, "token")?;
        let op = field(cmd, "op")?;
        let path = self.path()?.to_owned();
        if op == "start_monitor" {
            for k in cmd.as_object().into_iter().flat_map(|m| m.keys()) {
                ensure!(
                    matches!(k.as_str(), "op" | "token" | "visits" | "repeat"),
                    "Unexpected field {k} for start_monitor. It takes visits and optional repeat."
                );
            }
            self.check_monitor_replacement()?;
            let mut session = music::Session::open_native(&path, "agent", music::Stop::default())?;
            let state = session.status();
            ensure!(state["token"] == token, "stale workspace token");
            // Play starts at the first visit at once, like a DAW: effects
            // start fresh and instruments strike the notes sounding there.
            let mut play = json!({"op":"play","epoch":state["epoch"]});
            session.prepare(128, music::Output::Manual, music::Registry::default())?;
            play["visits"] = cmd["visits"].clone();
            play["repeat"] = json!(cmd["repeat"] == true);
            session.command(play)?;
            session.monitor_head()?;
            let mut result = json!({});
            self.retire_monitor(&mut result);
            self.monitor = Some(Monitor {
                session,
                gesture: None,
                pending: VecDeque::new(),
                receipts: Vec::new(),
                stopped: false,
                problem: None,
                last_token: token.to_owned(),
            });
            let mut current = self.monitor.as_mut().unwrap().response();
            if let Some(previous) = result.get("previous_monitor") {
                current["previous_monitor"] = previous.clone();
            }
            return Ok(current);
        }
        let m = self
            .monitor
            .as_mut()
            .context("Start a private monitor first")?;
        ensure!(
            token == m.last_token
                || (matches!(op, "stop_monitor" | "monitor_status")
                    && token.split_once('.').is_some_and(|(id, s)| m
                        .last_token
                        .split_once('.')
                        .is_some_and(|(a, _)| a == id)
                        && s.parse::<u64>().is_ok())),
            "Use the token from the last monitor response"
        );
        if op == "stop_monitor" {
            // Do not drop Session here. The writer may still be waiting on
            // SQLite. Preserve its operation identities and recovery channel.
            m.interrupt();
            return Ok(m.response());
        }
        m.collect();
        if op == "monitor_status" {
            let mut status = m.response();
            if !m.stopped && m.session.monitor_head().is_err() {
                status["playing"] = json!(false);
                status["head_unverified"] = json!(true);
            }
            return Ok(status);
        }
        ensure!(
            !m.stopped,
            "Monitor stopped. Read monitor_status before restarting."
        );
        let state = m.session.status();
        let version = &state["version"];
        // Pin a manual request before producing samples or changing a
        // gesture. No database access in Session::pull or the audio thread.
        let verified = m
            .session
            .monitor_head()
            .context("Monitor head unavailable or changed. Inspect and check monitor_status")?;
        match op {
            "pull" => {
                let count = cmd["frames"]
                    .as_u64()
                    .filter(|n| (1..=65536).contains(n))
                    .context("Request 1 to 65536 frames")?;
                let audio = m.session.pull(count as usize)?;
                let heard = json!({"base":state["token"],"verified_before_pull":verified,"version":version,
                    "private":m.gesture.is_some() || !m.pending.is_empty(),"gesture":m.gesture.as_ref().map(|g|&g.0),
                    "operations":m.pending.iter().map(|r|&r["operation"]).collect::<Vec<_>>()});
                let state = m.response();
                return Ok(json!({"audio":audio,"heard":heard,"state":state}));
            }
            "audition" => {
                let edits = cmd["edits"].as_array().context("Expected edits")?;
                let id = field(cmd, "gesture")?;
                m.session.command(
                    json!({"op":"audition","version":version,"gesture":id,"edits":edits}),
                )?;
                m.gesture = Some((id.into(), edits.clone()));
            }
            "release" | "commit" => {
                let (id, edits) = m.gesture.as_ref().context("No audition")?;
                ensure!(id == field(cmd, "gesture")?, "Wrong gesture");
                let receipt = m
                    .session
                    .command(json!({"op":"commit","gesture":id,"version":version,"edits":edits}))?;
                if receipt["operation"].is_string() {
                    m.pending.push_back(json!({"operation":receipt["operation"],"gesture":id,"edits":edits,"base":state["token"]}));
                }
                m.gesture = None;
                if op == "release" {
                    let state = m.response();
                    return Ok(
                        json!({"operation":receipt["operation"],"receipts":state["receipts"],"state":state}),
                    );
                }
                while !m.pending.is_empty() {
                    m.collect();
                    if !m.pending.is_empty() {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
                ensure!(
                    m.problem.is_none(),
                    "Check monitor_status for pending edits and rejection details"
                );
                let mut saved = snapshot(&path, Some(field(&m.session.status(), "token")?))?;
                saved["changed"] = json!(receipt["operation"].is_string());
                saved["edit_token"] = if receipt["operation"].is_string() {
                    saved["token"].clone()
                } else {
                    Value::Null
                };
                saved["monitor"] = m.response();
                return Ok(saved);
            }
            "cancel" => {
                let (id, _) = m.gesture.as_ref().context("No audition")?;
                ensure!(id == field(cmd, "gesture")?, "Wrong gesture");
                m.session
                    .command(json!({"op":"cancel","version":version}))?;
                m.gesture = None;
            }
            _ => bail!("Unknown monitor action"),
        }
        Ok(m.response())
    }
}
