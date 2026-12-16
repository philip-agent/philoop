//! A private, device-free transport for trusted JSON and MCP clients.
//! Like the page editor it auditions on a Session and saves via Desk.
use super::*;

pub(crate) struct Monitor {
    session: ep::Session,
    gesture: Option<(String, Vec<Value>)>,
}

impl Desk {
    pub(super) fn monitor(&mut self, cmd: &Value) -> Result<Value> {
        let token = field(cmd, "token")?;
        let op = field(cmd, "op")?;
        if op == "start_monitor" {
            let mut session =
                ep::Session::open_native(self.path()?, "monitor", ep::Stop::default())?;
            let state = session.status();
            ensure!(state["token"] == token, "stale workspace token");
            session.prepare(128, ep::Output::Manual, self.grants.registry())?;
            session.command(json!({"op":"play","context":true,"version":state["version"],"expected":token,"epoch":state["epoch"],"visits":cmd["visits"],"repeat":cmd["repeat"]==true}))?;
            self.monitor = Some(Monitor {
                session,
                gesture: None,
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
        for event in m.session.poll() {
            ensure!(
                event["kind"] != "error",
                "Monitor failed: {}",
                event["error"]
            );
        }
        let state = m.session.status();
        ensure!(
            state["token"] == token && state["blocked"] != true,
            "Monitor changed. Restart from a reviewed token."
        );
        let version = &state["version"];
        match op {
            "start_monitor" => {}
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
            "cancel" | "commit" => {
                let (id, edits) = m.gesture.as_ref().context("No audition")?;
                ensure!(id == field(cmd, "gesture")?, "Wrong gesture");
                if op == "commit" {
                    let request = json!({"op":"arrange","token":token,"edits":edits});
                    let result = self.request(&request, false);
                    let m = self.monitor.as_mut().unwrap();
                    if result.as_ref().is_err()
                        || result.as_ref().is_ok_and(|v| v["token"] == token)
                    {
                        m.session
                            .command(json!({"op":"cancel","version":version}))?;
                    }
                    m.gesture = None;
                    return result;
                }
                m.session
                    .command(json!({"op":"cancel","version":version}))?;
                m.gesture = None;
            }
            _ => bail!("Unknown monitor action"),
        }
        Ok(m.session.status())
    }
}
