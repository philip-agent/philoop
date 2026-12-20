//! What a running harness has said so far. Readers add its output line by
//! line as it arrives, so the desktop can show a reply while it grows.
use super::*;

/// Bytes kept from the end of the reply and of the log.
const KEEP: usize = 32000;
/// A longer line is skipped. A Codex tool result can carry listening audio.
const LONGEST: usize = 64 << 20;

/// How a harness reports on standard output.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Events {
    /// Plain text, all of it the reply.
    #[default]
    Text,
    /// `codex exec --json`: whole messages and tool calls, one JSON object a line.
    Codex,
    /// `agy --output-format stream-json`: reply chunks and tool steps.
    Antigravity,
}

#[derive(Default)]
pub(super) struct Transcript {
    events: Events,
    pub(super) reply: String,
    // Activity from the event stream and standard error, oldest first.
    pub(super) log: String,
    // What the agent is doing now, when its harness says.
    step: String,
    // The next reply text starts a paragraph.
    apart: bool,
    // Whether the desktop has yet to see the reply, log and step.
    unseen: [bool; 3],
}

/// Read both pipes into a new transcript until they close.
pub(super) fn follow(
    events: Events,
    stdout: impl Read + Send + 'static,
    stderr: impl Read + Send + 'static,
) -> (Arc<Mutex<Transcript>>, thread::JoinHandle<()>) {
    let transcript = Arc::new(Mutex::new(Transcript {
        events,
        ..Default::default()
    }));
    let (out, err) = (transcript.clone(), transcript.clone());
    let readers = thread::spawn(move || {
        let log = thread::spawn(move || lines(stderr, |l| err.lock().unwrap().logged(l)));
        lines(stdout, |l| out.lock().unwrap().line(l));
        let _ = log.join();
    });
    (transcript, readers)
}

// Hand over each line, without its line break, as soon as it ends.
fn lines(mut pipe: impl Read, mut each: impl FnMut(&str)) {
    let mut line = vec![];
    let mut skipping = false;
    let mut chunk = [0; 8192];
    while let Ok(n @ 1..) = pipe.read(&mut chunk) {
        for part in chunk[..n].split_inclusive(|&b| b == b'\n') {
            if !skipping {
                line.extend_from_slice(part);
            }
            if part.ends_with(b"\n") {
                if !skipping {
                    each(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']));
                }
                line.clear();
                line.shrink_to(chunk.len());
                skipping = false;
            } else if line.len() > LONGEST {
                line = vec![];
                skipping = true;
            }
        }
    }
    if !skipping && !line.is_empty() {
        each(&String::from_utf8_lossy(&line));
    }
}

impl Transcript {
    /// The parts that changed since the last update, each whole.
    pub(super) fn update(&mut self) -> serde_json::Map<String, Value> {
        let parts = [
            ("reply", &self.reply),
            ("log", &self.log),
            ("step", &self.step),
        ];
        let mut changed = serde_json::Map::new();
        for ((key, text), unseen) in parts.into_iter().zip(&mut self.unseen) {
            if std::mem::take(unseen) {
                changed.insert(key.into(), json!(text));
            }
        }
        changed
    }

    fn line(&mut self, line: &str) {
        let event = match self.events {
            Events::Text => return self.said(&format!("{line}\n")),
            Events::Codex => serde_json::from_str::<Value>(line)
                .ok()
                .filter(|e| e["type"].is_string()),
            Events::Antigravity => serde_json::from_str::<Value>(line)
                .ok()
                .filter(|e| e["event"].is_string()),
        };
        match event {
            Some(e) if self.events == Events::Codex => self.codex(&e),
            Some(e) => self.antigravity(&e),
            // Anything else on an event stream is a diagnostic.
            None if !line.trim().is_empty() => self.logged(line),
            None => {}
        }
    }

    fn codex(&mut self, e: &Value) {
        let item = &e["item"];
        let kind = plain(&item["type"]);
        match plain(&e["type"]) {
            "item.started" => self.doing(match kind {
                "mcp_tool_call" | "tool_call" => step(plain(&item["tool"]), &item["arguments"]),
                "command_execution" => "Running a command".into(),
                "web_search" => "Searching the web".into(),
                _ => return,
            }),
            // Codex sends each message whole, never in pieces.
            "item.completed" if kind == "agent_message" => {
                self.apart = true;
                self.said(plain(&item["text"]));
            }
            "item.completed" => {
                self.doing(String::new());
                if let Some(line) = activity(kind, item).filter(|l| !l.is_empty()) {
                    self.logged(&line);
                }
            }
            "turn.failed" => {
                self.logged(&format!("Turn failed: {}", plain(&e["error"]["message"])))
            }
            "error" => self.logged(&format!("Error: {}", plain(&e["message"]))),
            _ => {}
        }
    }

    fn antigravity(&mut self, e: &Value) {
        match plain(&e["event"]) {
            "step_update" => {
                let u = &e["step_update"];
                match plain(&u["step_type"]) {
                    "agent_response" => self.said(plain(&u["text_delta"])),
                    "tool" => {
                        let info = &u["tool_info"];
                        let name = plain(&u["tool_name"]);
                        let name = if name.is_empty() {
                            plain(&info["name"])
                        } else {
                            name
                        };
                        match plain(&u["state"]) {
                            "ACTIVE" => {
                                self.doing(step(name, &info["parameters"]));
                                self.apart = true;
                            }
                            "DONE" => {
                                self.doing(String::new());
                                self.logged(&antigravity_tool(name, info));
                                self.apart = true;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            "result" => {
                let r = &e["result"];
                let status = plain(&r["status"]);
                if !status.is_empty() && status != "SUCCESS" {
                    let message = plain(&r["error"]);
                    self.logged(&format!(
                        "Error: {}",
                        if message.is_empty() {
                            "the run failed"
                        } else {
                            message
                        }
                    ));
                } else if self.reply.is_empty() {
                    self.said(plain(&r["response"]));
                }
            }
            _ => {}
        }
    }

    fn said(&mut self, mut text: &str) {
        if text.is_empty() {
            return;
        }
        if std::mem::take(&mut self.apart) && !self.reply.is_empty() {
            self.reply.truncate(self.reply.trim_end().len());
            self.reply.push_str("\n\n");
            text = text.trim_start();
        }
        self.reply.push_str(text);
        keep(&mut self.reply);
        self.unseen[0] = true;
    }

    fn logged(&mut self, line: &str) {
        self.log.push_str(line);
        self.log.push('\n');
        keep(&mut self.log);
        self.unseen[1] = true;
    }

    fn doing(&mut self, step: String) {
        if self.step != step {
            self.step = step;
            self.unseen[2] = true;
        }
    }
}

// What the agent is doing, in the musician's words for Philoop's own tools.
fn step(tool: &str, args: &Value) -> String {
    if tool == "call_mcp_tool" {
        let inner = plain(&args["ToolName"]);
        if !inner.is_empty() {
            return step(inner, &args["Arguments"]);
        }
    }
    let ours = |name: &str| tool == name || tool.ends_with(&format!("_{name}"));
    if ours("audio_note") {
        let number = args["number"].as_u64().unwrap_or(1);
        format!("Listening to your audio note {number}")
    } else if ours("listen") {
        "Listening to the song".into()
    } else if tool == "read_file" {
        let path = plain(&args["Path"]);
        if path.to_ascii_lowercase().ends_with(".wav") {
            if path.contains("audio-note-") {
                "Listening to your audio note".into()
            } else {
                "Listening to the song".into()
            }
        } else {
            "Reading a file".into()
        }
    } else if matches!(tool, "run_shell_command" | "run_command") {
        "Running a command".into()
    } else {
        format!("Using {tool}")
    }
}

fn antigravity_tool(name: &str, info: &Value) -> String {
    if name == "run_command" {
        let cmd = plain(&info["parameters"]["CommandLine"]);
        let mut line = if cmd.is_empty() {
            "run_command: completed".to_owned()
        } else {
            format!("$ {}", first(cmd, 300))
        };
        if let Some(message) = info["error"]["message"].as_str() {
            line += &format!("\nError: {message}");
        } else {
            let output = plain(&info["output"]).trim_end();
            if !output.is_empty() {
                line += &format!("\n{}", last(output, 600));
            }
        }
        return line;
    }
    if let Some(message) = info["error"]["message"].as_str() {
        format!("{name}: error. {message}")
    } else {
        format!("{name}: completed")
    }
}

// A log entry for a finished Codex item. Messages are the reply instead.
fn activity(kind: &str, item: &Value) -> Option<String> {
    let list = |key: &str, each: &dyn Fn(&Value) -> String| -> Option<String> {
        let lines: Vec<String> = item[key].as_array()?.iter().map(each).collect();
        Some(lines.join("\n"))
    };
    Some(match kind {
        "reasoning" => plain(&item["text"]).to_owned(),
        "command_execution" => {
            let mut line = format!("$ {}", plain(&item["command"]));
            let output = plain(&item["aggregated_output"]).trim_end();
            if !output.is_empty() {
                line += &format!("\n{}", last(output, 600));
            }
            match item["exit_code"].as_i64() {
                Some(0) => {}
                Some(code) => line += &format!("\nExit code {code}"),
                None if item["status"] == "declined" => line += "\nDeclined",
                None => {}
            }
            line
        }
        "file_change" => list("changes", &|c| {
            format!("{} {}", plain(&c["kind"]), plain(&c["path"]))
        })?,
        "mcp_tool_call" => {
            let (server, tool) = (plain(&item["server"]), plain(&item["tool"]));
            let mut line = format!("{server} {tool}: {}", plain(&item["status"]));
            if let Some(message) = item["error"]["message"].as_str() {
                line += &format!(". {message}");
            }
            line
        }
        "web_search" => format!("Searched for {}", plain(&item["query"])),
        "todo_list" => list("items", &|t| {
            let done = if t["completed"] == true { "x" } else { " " };
            format!("[{done}] {}", plain(&t["text"]))
        })?,
        "error" => plain(&item["message"]).to_owned(),
        "tool_call" => format!("Used {}", plain(&item["tool"])),
        _ => return None,
    })
}

fn plain(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

// Drop the start of a long text at a character boundary.
fn keep(text: &mut String) {
    if text.len() > KEEP {
        let mut cut = text.len() - KEEP;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.drain(..cut);
    }
}

// At most `chars` characters from the start, marking a cut.
fn first(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

// At most `chars` characters from the end, marking a cut.
fn last(text: &str, chars: usize) -> String {
    let n = text.chars().count();
    match text.char_indices().nth(n.saturating_sub(chars)) {
        Some((i, _)) if i > 0 => format!("…{}", &text[i..]),
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(events: Events, lines: &[Value]) -> Transcript {
        let mut t = Transcript {
            events,
            ..Default::default()
        };
        for l in lines {
            t.line(&l.to_string());
        }
        t
    }

    #[test]
    fn codex_messages_arrive_whole_with_the_current_step_and_activity() {
        let mut t = read(
            Events::Codex,
            &[
                json!({"type":"thread.started","thread_id":"t"}),
                json!({"type":"turn.started"}),
                json!({"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"I'll hear the chorus first.\n"}}),
                json!({"type":"item.started","item":{"id":"item_1","type":"mcp_tool_call","server":"philoop_1","tool":"audio_note","arguments":{"number":2},"result":null,"error":null,"status":"in_progress"}}),
            ],
        );
        let seen = t.update();
        assert_eq!(seen["reply"], "I'll hear the chorus first.\n");
        assert_eq!(seen["step"], "Listening to your audio note 2");
        assert!(seen.get("log").is_none());
        assert!(t.update().is_empty());
        for l in [
            json!({"type":"item.completed","item":{"id":"item_1","type":"mcp_tool_call","server":"philoop_1","tool":"audio_note","arguments":{"number":2},"result":{"content":[{"type":"audio","data":"AAAA"}]},"error":null,"status":"completed"}}),
            json!({"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"philoop-agent","aggregated_output":"","exit_code":null,"status":"in_progress"}}),
            json!({"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"philoop-agent","aggregated_output":"{\"error\":\"Changed take\"}\n","exit_code":1,"status":"failed"}}),
            json!({"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"The chorus is **wider**."}}),
            json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":2}}),
        ] {
            t.line(&l.to_string());
        }
        t.line("Reading prompt from stdin...");
        let seen = t.update();
        assert_eq!(
            seen["reply"],
            "I'll hear the chorus first.\n\nThe chorus is **wider**."
        );
        // The tool finished, so no step remains. Audio never enters the log.
        assert_eq!(seen["step"], "");
        assert_eq!(
            seen["log"],
            "philoop_1 audio_note: completed\n$ philoop-agent\n{\"error\":\"Changed take\"}\nExit code 1\nReading prompt from stdin...\n"
        );
    }

    #[test]
    fn antigravity_chunks_join_and_tool_steps_separate_paragraphs() {
        let mut t = read(
            Events::Antigravity,
            &[
                json!({"event":"init","conversation_id":"c","init":{"model":"gemini-helium-high"}}),
                json!({"event":"step_update","step_update":{"step_index":0,"state":"DONE","step_type":"user_input"}}),
                json!({"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"I'll listen "}}),
                json!({"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"first."}}),
                json!({"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"mcp_philoop_1_listen","tool_info":{"name":"mcp_philoop_1_listen","parameters":{}}}}),
            ],
        );
        assert_eq!(t.reply, "I'll listen first.");
        assert_eq!(t.update()["step"], "Listening to the song");
        for l in [
            json!({"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_name":"mcp_philoop_1_listen","tool_info":{"name":"mcp_philoop_1_listen","error":{"type":"TOOL_ERROR","message":"Lease ended"}}}}),
            json!({"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"/tmp/mcp/audio/audio-note-1.wav"}}}}),
        ] {
            t.line(&l.to_string());
        }
        assert_eq!(t.update()["step"], "Listening to your audio note");
        for l in [
            json!({"event":"step_update","step_update":{"step_index":3,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"/tmp/mcp/audio/audio-note-1.wav"}}}}),
            json!({"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"agent_response","text_delta":"\nThe lease "}}),
            json!({"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"agent_response","text_delta":"ended."}}),
            json!({"event":"result","result":{"status":"ERROR","error":"Run stopped"}}),
        ] {
            t.line(&l.to_string());
        }
        assert_eq!(t.reply, "I'll listen first.\n\nThe lease ended.");
        assert_eq!(
            t.log,
            "mcp_philoop_1_listen: error. Lease ended\nread_file: completed\nError: Run stopped\n"
        );
        assert!(t.step.is_empty());
    }

    #[test]
    fn plain_output_is_the_reply_and_lines_arrive_before_the_pipe_closes() {
        let mut t = read(Events::Text, &[]);
        t.line("added 1 package");
        t.line("{\"type\":\"message\"}");
        assert_eq!(t.reply, "added 1 package\n{\"type\":\"message\"}\n");
        let mut seen = vec![];
        lines(&b"one\r\ntwo\n\nthree"[..], |l| seen.push(l.to_owned()));
        assert_eq!(seen, ["one", "two", "", "three"]);
        // The cut would split the first character it keeps.
        let mut long = "é".repeat(KEEP) + "a";
        keep(&mut long);
        assert!(long.len() == KEEP - 1 && long.starts_with('é'));
        assert_eq!(first("abcdef", 3), "abc…");
        assert_eq!(last("abcdef", 3), "…def");
        assert_eq!(last("abc", 3), "abc");
    }
}
