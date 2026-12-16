//! A private, device-free transport for trusted JSON and MCP clients.
//! Like the page editor it auditions on a Session and saves via Desk.
use super::*;

pub(crate) struct Monitor {
    session: ep::Session,
    gesture: Option<(String, Vec<Value>)>,
    last_token: String,
}

impl Desk {
    pub(super) fn monitor(&mut self, cmd: &Value) -> Result<Value> {
        let token = field(cmd, "token")?;
        let op = field(cmd, "op")?;
        if op == "start_monitor" {
            let mut session = ep::Session::open_native(self.path()?, "agent", ep::Stop::default())?;
            let state = session.status();
            ensure!(state["token"] == token, "stale workspace token");
            session.prepare(128, ep::Output::Manual, self.grants.registry())?;
            session.command(json!({"op":"play","context":true,"version":state["version"],"expected":token,"epoch":state["epoch"],"visits":cmd["visits"],"repeat":cmd["repeat"]==true}))?;
            self.monitor = Some(Monitor {
                session,
                gesture: None,
                last_token: token.to_owned(),
            });
        }
        let m = self
            .monitor
            .as_mut()
            .context("Start a private monitor first")?;
        if op == "stop_monitor" {
            m.session.stop_handle().stop();
            self.monitor = None;
            return Ok(json!({"stopped":true}));
        }
        ensure!(
            token == m.last_token,
            "Use the token from the last monitor response"
        );
        let receipts = m.session.poll();
        if let Some(event) = receipts.iter().find(|e| e["kind"] != "saved") {
            self.monitor = None;
            bail!("Monitor changed. Inspect before restarting. {event}");
        }
        let mut state = m.session.status();
        ensure!(state["blocked"] != true, "Monitor unavailable");
        m.last_token = field(&state, "token")?.into();
        state["receipts"] = json!(receipts);

        let version = &state["version"];
        match op {
            "start_monitor" | "monitor_status" => return Ok(state),
            "pull" => {
                let count = cmd["frames"]
                    .as_u64()
                    .filter(|n| (1..=65536).contains(n))
                    .context("Request 1 to 65536 frames")?;
                let audio = m.session.pull(count as usize)?;
                return Ok(json!({"audio":audio,"state":m.session.status()}));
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
                m.gesture = None;
                if op == "release" {
                    return Ok(
                        json!({"operation":receipt["operation"],"state":m.session.status(),"receipts":receipts}),
                    );
                }
                while m.session.status()["pending"] != 0 {
                    for event in m.session.poll() {
                        if event["kind"] != "saved" {
                            self.monitor = None;
                            bail!("Check the workspace and pending edits. {event}");
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                m.last_token = field(&m.session.status(), "token")?.into();
                let saved = m.last_token.clone();
                return snapshot(self.path()?, Some(&saved));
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
        Ok(m.session.status())
    }
}
