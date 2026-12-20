//! A session's conversation. Each run starts the harness fresh, so every
//! request carries the session's earlier messages and replies. The
//! conversation lasts until another song opens or Philoop quits and never
//! enters the song.
use super::*;
use std::borrow::Cow;

/// Earlier turns a request carries, and the characters kept from each.
const TURNS: usize = 24;
const CHARS: usize = 4000;

pub(super) enum Turn {
    Musician(Sent),
    Agent(Reply),
}

pub(super) struct Sent {
    text: String,
    // The attachments as sent, in order, still playable here.
    notes: Vec<AudioNote>,
    seconds: Vec<f64>,
    context: String,
}

pub(super) struct Reply {
    harness: String,
    // The checked launch: program, arguments, working folder and the exact
    // standard input. Details shows it with the log.
    sent: Value,
    // Grows while the harness runs.
    text: String,
    log: String,
    // What the agent is doing now, when its harness says.
    step: String,
    listening: Option<String>,
    // None while the harness runs.
    outcome: Option<Outcome>,
    started: bool,
    stopped: bool,
}

enum Outcome {
    Answered,
    Exited(String),
    Failed(String),
}

/// The end of a long text, which holds the agent's conclusion.
fn tail(text: &str, chars: usize) -> String {
    let n = text.chars().count();
    if n <= chars {
        return text.to_owned();
    }
    format!("…{}", text.chars().skip(n - chars).collect::<String>())
}

impl Reply {
    fn summary(&self) -> Option<String> {
        match self.outcome.as_ref()? {
            Outcome::Answered => None,
            _ if self.stopped => Some("Stopped before finishing.".into()),
            Outcome::Exited(status) => Some(status.clone()),
            Outcome::Failed(error) => Some(error.clone()),
        }
    }

    fn has_details(&self) -> bool {
        self.sent["stdin"].is_string() || !self.log.is_empty()
    }

    /// What Philoop ran and sent, then what the harness reported.
    fn details(&self) -> Vec<(&'static str, Cow<'_, str>)> {
        let sent = &self.sent;
        let listening = &sent["listening"];
        let settings: Vec<String> = [
            listening.get("environment"),
            listening.get("mcp_config"),
            listening.get("settings"),
        ]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_null())
        .map(ToString::to_string)
        .collect();
        let settings = (!settings.is_empty()).then(|| settings.join("\n").into());
        let log = Some(Cow::from(self.log.as_str())).filter(|l| !l.is_empty());
        [
            (
                "Program and arguments",
                sent.get("argv").map(|a| a.to_string().into()),
            ),
            ("Working folder", sent["cwd"].as_str().map(Cow::from)),
            ("Temporary listening configuration", settings),
            (
                "Standard input",
                sent["stdin"].as_str().map(|s| s.trim_end().into()),
            ),
            ("Activity", log),
        ]
        .into_iter()
        .filter_map(|(title, text)| Some((title, text?)))
        .collect()
    }
}

impl Session {
    /// What the browser calls it: its optional name, else the first line of
    /// its first message, else its chosen harness and model.
    pub(crate) fn title(&self) -> String {
        let custom = self.name.trim();
        if !custom.is_empty() {
            return custom.to_owned();
        }
        let first = self.turns.iter().find_map(|turn| match turn {
            Turn::Musician(s) => Some(s),
            Turn::Agent(_) => None,
        });
        match first {
            Some(s) => s
                .text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("Audio note")
                .to_owned(),
            None => match &self.provider {
                Some(p) => format!("{} · {}", p.name, p.model_name),
                None => "Offline session".into(),
            },
        }
    }

    /// Whether its messages or replies mention the words, ignoring case.
    pub(crate) fn mentions(&self, words: &str) -> bool {
        let words = words.to_lowercase();
        self.title().to_lowercase().contains(&words)
            || self.turns.iter().any(|turn| match turn {
                Turn::Musician(s) => s.text.to_lowercase().contains(&words),
                Turn::Agent(r) => r.text.to_lowercase().contains(&words),
            })
    }

    /// Earlier messages for the next request, oldest first.
    fn conversation(&self) -> Option<Value> {
        let earlier: Vec<Value> = self
            .turns
            .iter()
            .filter_map(|turn| match turn {
                Turn::Musician(s) => {
                    let mut m = json!({"from":"musician","text":tail(&s.text, CHARS)});
                    if !s.seconds.is_empty() {
                        m["audio_notes"] = json!(s.seconds);
                    }
                    Some(m)
                }
                Turn::Agent(r) => r.outcome.as_ref().map(|_| {
                    let mut m = json!({"from":"agent","text":tail(&r.text, CHARS)});
                    if let Some(status) = r.summary() {
                        m["status"] = json!(status);
                    }
                    m
                }),
            })
            .collect();
        let earlier = &earlier[earlier.len().saturating_sub(TURNS)..];
        (!earlier.is_empty()).then(|| json!(earlier))
    }

    /// Move the checked message into the conversation and clear what was
    /// sent from the composer, as a message app does.
    fn post(&mut self, review: &Value) {
        let sent: Value =
            serde_json::from_str(review["stdin"].as_str().unwrap_or_default()).unwrap_or_default();
        let text = sent["request"].as_str().unwrap_or_default().to_owned();
        // Text typed after Send stays in the composer.
        if self.request.trim() == text.trim() {
            self.request.clear();
        }
        let seconds: Vec<f64> = review["listening"]["audio_notes"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        // The sent notes are the first finished ones. A note recorded
        // after Send stays in the composer.
        let (mut notes, mut rest) = (vec![], vec![]);
        for n in std::mem::take(&mut self.notes) {
            if notes.len() < seconds.len() && !n.recording() && !n.note.samples.is_empty() {
                notes.push(n);
            } else {
                rest.push(n);
            }
        }
        self.notes = rest;
        self.turns.push(Turn::Musician(Sent {
            text,
            notes,
            seconds,
            context: self.context.take().unwrap_or_default(),
        }));
        self.turns.push(Turn::Agent(Reply {
            harness: format!(
                "{}   ·   {}",
                review["harness"].as_str().unwrap_or_default(),
                review["model"].as_str().unwrap_or_default()
            ),
            sent: review.clone(),
            text: String::new(),
            log: String::new(),
            step: String::new(),
            listening: None,
            outcome: None,
            started: false,
            stopped: false,
        }));
    }

    // At most one run is active.
    fn current(&mut self) -> Option<&mut Reply> {
        self.turns.iter_mut().find_map(|turn| match turn {
            Turn::Agent(r) if r.outcome.is_none() => Some(r),
            _ => None,
        })
    }

    /// Record how the run ended. A request that never started returns to
    /// the composer, so it can be sent again.
    fn finished(&mut self, end: Finished) {
        let Some(r) = self.current() else { return };
        r.text = end.reply.unwrap_or_default().trim().to_owned();
        r.log = end.log.unwrap_or_default().trim().to_owned();
        if end.listening.is_some() {
            r.listening = end.listening;
        }
        r.outcome = Some(match (end.error, end.success) {
            (Some(error), _) => Outcome::Failed(error),
            (None, Some(false)) => Outcome::Exited(end.status.unwrap_or_default()),
            _ => Outcome::Answered,
        });
        let unsent = !r.started && matches!(r.outcome, Some(Outcome::Failed(_)));
        if unsent && matches!(self.turns.last(), Some(Turn::Agent(r)) if !r.started) {
            self.turns.pop();
            if let Some(Turn::Musician(s)) = self.turns.pop() {
                if self.request.trim().is_empty() {
                    self.request = s.text;
                }
                self.notes.splice(0..0, s.notes);
            }
        }
    }
}

/// What a run reports goes to the session that sent it, whichever the
/// browser shows.
impl Agent {
    /// The shown session's earlier messages for its next request.
    pub(super) fn conversation(&self) -> Option<Value> {
        self.shown().and_then(Session::conversation)
    }

    /// Move the checked message into the session that sent it.
    pub fn post(&mut self, review: &Value) {
        if let Some(s) = self.sender() {
            s.post(review);
        }
        self.running = true;
    }

    pub fn started(&mut self) {
        if let Some(r) = self.sender().and_then(Session::current) {
            r.started = true;
        }
    }

    pub fn progress(&mut self, listening: String) {
        if let Some(r) = self.sender().and_then(Session::current) {
            r.listening = Some(listening);
        }
    }

    /// Show the reply, log and step so far. Only the parts that changed arrive.
    pub fn streamed(&mut self, reply: Option<String>, log: Option<String>, step: Option<String>) {
        let Some(r) = self.sender().and_then(Session::current) else {
            return;
        };
        if let Some(reply) = reply {
            r.text = reply.trim().to_owned();
        }
        if let Some(log) = log {
            r.log = log.trim().to_owned();
        }
        if let Some(step) = step {
            r.step = step;
        }
    }

    pub fn stopping(&mut self) {
        if let Some(r) = self.sender().and_then(Session::current) {
            r.stopped = true;
        }
    }

    /// Record how the run ended in the session that sent it.
    pub fn finished(&mut self, end: Finished) {
        self.running = false;
        if let Some(s) = self.sender() {
            s.finished(end);
        }
        if !self.sending {
            self.busy = None;
        }
    }
}

/// How one harness run ended, from the authoring worker.
#[derive(Default)]
pub struct Finished {
    pub reply: Option<String>,
    pub log: Option<String>,
    pub listening: Option<String>,
    pub status: Option<String>,
    pub success: Option<bool>,
    pub error: Option<String>,
}

// A sent note keeps its play button and waveform in the conversation.
fn chip(ui: &mut Ui, note: &AudioNote, played: Option<f32>) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(170., 28.), Sense::hover());
    let p = ui.painter();
    let playing = played.is_some();
    let clicked = tool(
        ui,
        pos2(r.left() + 14., r.center().y),
        if playing { ph::STOP } else { ph::PLAY },
        if playing {
            "Stop"
        } else {
            "Play the audio note"
        },
        playing,
    );
    let wave = Rect::from_min_max(
        pos2(r.left() + 32., r.top() + 5.),
        pos2(r.right() - 44., r.bottom() - 5.),
    );
    bars(p, wave, &note.bars(), false, played);
    p.label(
        pos2(r.right(), r.center().y),
        Align2::RIGHT_CENTER,
        &recorder::clock(note.note.seconds()),
        13.,
        WHITE,
    );
    clicked
}

impl Studio {
    /// Messages on the right, the agent's replies on the left, newest last.
    pub(super) fn thread(&mut self, ui: &mut Ui, w: f32) {
        let Some(shown) = self.agent.shown() else {
            return;
        };
        let mut play = None;
        let playing = self.agent.playing.clone();
        for (i, turn) in shown.turns.iter().enumerate() {
            match turn {
                Turn::Musician(s) => {
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        Frame::NONE
                            .fill(blend(PANEL, ACCENT, 0.18))
                            .corner_radius(12)
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_max_width(w * 0.82);
                                if !s.text.is_empty() {
                                    ui.label(RichText::new(&s.text).color(WHITE));
                                }
                                for (j, n) in s.notes.iter().enumerate() {
                                    if let Some(name) = &n.name {
                                        ui.label(RichText::new(name).size(12.).color(QUIET));
                                    }
                                    let played = playing
                                        .as_ref()
                                        .filter(|(f, _)| *f == n.file)
                                        .map(|(_, t)| {
                                            t.elapsed().as_secs_f32()
                                                / n.note.seconds().max(0.001) as f32
                                        });
                                    if chip(ui, n, played) {
                                        play = Some((i, j, played.is_some()));
                                    }
                                }
                                // Notes that could not stay playable still show their length.
                                for seconds in s.seconds.iter().skip(s.notes.len()) {
                                    ui.label(format!(
                                        "{}   Audio note   {}",
                                        ph::MICROPHONE,
                                        recorder::clock(*seconds)
                                    ));
                                }
                            });
                        if !s.context.is_empty() {
                            ui.label(RichText::new(&s.context).size(12.).color(QUIET));
                        }
                    });
                }
                Turn::Agent(r) => {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        if let Some(id) = brand::id_for_name(&r.harness) {
                            brand::widget(ui, 13., Some(id), false);
                        }
                        ui.label(RichText::new(&r.harness).size(12.).color(QUIET));
                    });
                    Frame::NONE
                        .fill(BG)
                        .stroke(Stroke::new(1_f32, LINE))
                        .corner_radius(12)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(w * 0.9);
                            if !r.text.is_empty() {
                                markdown::show(ui, &r.text, ("reply", i));
                            } else if r.outcome.is_some() && r.summary().is_none() {
                                ui.label(
                                    RichText::new("The harness finished without a reply.")
                                        .color(QUIET),
                                );
                            }
                            // The reply grows above this line while the harness works.
                            if r.outcome.is_none() {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(match (r.stopped, r.step.as_str()) {
                                        (true, _) => "Stopping…".into(),
                                        (false, "") => "Working…".into(),
                                        (false, step) => format!("{step}…"),
                                    });
                                });
                            }
                            if let Some(listening) = &r.listening {
                                ui.label(RichText::new(listening).size(12.).color(QUIET));
                            }
                            if let Some(summary) = r.summary() {
                                ui.label(RichText::new(summary).size(12.).color(ACCENT));
                            }
                            if r.has_details() {
                                CollapsingHeader::new(
                                    RichText::new("Details").size(12.).color(QUIET),
                                )
                                .id_salt(("reply-log", i))
                                .show(ui, |ui| {
                                    ScrollArea::vertical()
                                        .id_salt(("reply-log-scroll", i))
                                        .max_height(240.)
                                        .show(ui, |ui| {
                                            for (title, text) in r.details() {
                                                ui.label(RichText::new(title).size(12.).strong());
                                                ui.label(RichText::new(text).monospace().size(11.));
                                            }
                                        });
                                });
                            }
                        });
                }
            }
            ui.add_space(10.);
        }
        if let Some((i, j, stop)) = play {
            if stop {
                self.send(json!({"op":"stop"}));
            } else if let Some(Turn::Musician(s)) =
                self.agent.shown().and_then(|shown| shown.turns.get(i))
            {
                if let Some(n) = s.notes.get(j) {
                    let file = n.file.clone();
                    self.play_note(file);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(text: &str, notes: &[f64]) -> Value {
        let mut r = json!({"harness":"Codex","model":"GPT-6.3 Astra",
            "stdin":json!({"request":text}).to_string(),"listening":{}});
        if !notes.is_empty() {
            r["listening"]["audio_notes"] = json!(notes);
        }
        r
    }

    fn recorded() -> AudioNote {
        let mut note = AudioNote::new().unwrap();
        note.note = philoop::note::Note {
            rate: 8000,
            samples: vec![9; 80],
        };
        std::fs::write(&note.file, note.note.wav().unwrap()).unwrap();
        note
    }

    fn files(notes: &[AudioNote]) -> Vec<PathBuf> {
        notes.iter().map(|n| n.file.clone()).collect()
    }

    #[test]
    fn sending_clears_the_composer_and_the_next_message_carries_the_conversation() {
        let mut agent = Agent::new();
        agent.new_session();
        let s = agent.shown_mut().unwrap();
        s.request = "Make the bass rounder".into();
        s.notes = vec![recorded(), recorded()];
        let sent = files(&s.notes);
        s.context = Some("Whole song".into());
        agent.post(&review("Make the bass rounder", &[0.01, 0.01]));
        let s = agent.shown().unwrap();
        assert!(s.request.is_empty() && s.notes.is_empty() && agent.running);
        // Both notes stay playable in the conversation, in order.
        assert!(matches!(&s.turns[0], Turn::Musician(s)
            if files(&s.notes) == sent && s.context == "Whole song"));
        // A reply in progress is not yet context for the agent.
        let first =
            json!({"from":"musician","text":"Make the bass rounder","audio_notes":[0.01,0.01]});
        assert_eq!(agent.conversation(), Some(json!([first])));
        agent.started();
        agent.progress("Returned 1 excerpts.".into());
        agent.finished(Finished {
            reply: Some("I lowered the cutoff.\n".into()),
            log: Some("listen\n".into()),
            success: Some(true),
            ..Default::default()
        });
        assert!(!agent.running);
        assert_eq!(
            agent.conversation(),
            Some(json!([first, {"from":"agent","text":"I lowered the cutoff."}]))
        );
        // Words and a note added after Review stay in the composer.
        let s = agent.shown_mut().unwrap();
        s.request = "And brighter, please".into();
        s.notes = vec![recorded(), recorded()];
        let later = s.notes[1].file.clone();
        agent.post(&review("And brighter", &[0.01]));
        let s = agent.shown().unwrap();
        assert_eq!(s.request, "And brighter, please");
        assert_eq!(files(&s.notes), [later]);
        assert_eq!(s.turns.len(), 4);
        agent.finished(Finished {
            reply: Some("Done".into()),
            success: Some(true),
            ..Default::default()
        });
        // A new session starts over. The agent no longer sees the earlier
        // messages there, and the first session keeps them.
        let first_session = agent.shown().unwrap().id;
        agent.new_session();
        assert!(agent.shown().unwrap().turns.is_empty() && agent.conversation().is_none());
        assert_eq!(agent.sessions().len(), 2);
        assert_eq!(agent.sessions()[0].id, first_session);
        assert_eq!(agent.sessions()[0].title(), "Make the bass rounder");
        assert_eq!(agent.shown().unwrap().title(), "Offline session");
    }

    #[test]
    fn a_reply_grows_while_the_harness_runs_and_joins_the_conversation_when_done() {
        let mut agent = Agent::new();
        agent.new_session();
        agent.post(&review("Widen the chorus", &[]));
        agent.started();
        let step = Some("Listening to the song".to_owned());
        agent.streamed(Some("I'll listen first.\n".into()), None, step);
        agent.streamed(None, Some("listen: success\n".into()), None);
        let Some(Turn::Agent(r)) = agent.shown().unwrap().turns.last() else {
            panic!("expected a reply")
        };
        assert_eq!(
            [&r.text, &r.log, &r.step],
            [
                "I'll listen first.",
                "listen: success",
                "Listening to the song"
            ]
        );
        // A partial reply is not yet context for the agent.
        assert_eq!(agent.conversation().unwrap().as_array().unwrap().len(), 1);
        agent.finished(Finished {
            reply: Some("I'll listen first.\n\nIt is wider.".into()),
            success: Some(true),
            ..Default::default()
        });
        assert_eq!(
            agent.conversation().unwrap()[1]["text"],
            "I'll listen first.\n\nIt is wider."
        );
    }

    #[test]
    fn a_message_that_never_started_returns_to_the_composer() {
        let mut agent = Agent::new();
        agent.new_session();
        let s = agent.shown_mut().unwrap();
        s.request = "Try this".into();
        s.notes = vec![recorded(), recorded()];
        let sent = files(&s.notes);
        agent.post(&review("Try this", &[0.01, 0.01]));
        // A note recorded while the run was refused keeps its place after them.
        agent.shown_mut().unwrap().notes.push(recorded());
        let newer = agent.shown().unwrap().notes[0].file.clone();
        agent.finished(Finished {
            error: Some("Review the changed request".into()),
            ..Default::default()
        });
        let s = agent.shown().unwrap();
        assert_eq!(s.request, "Try this");
        assert_eq!(files(&s.notes), [sent[0].clone(), sent[1].clone(), newer]);
        assert!(s.turns.is_empty() && !agent.running);
    }

    #[test]
    fn a_run_reports_to_the_session_that_sent_it() {
        let mut agent = Agent::new();
        assert!(agent.sessions().is_empty() && agent.shown().is_none());
        let drums = agent.new_session();
        agent.write("Rework the drums");
        // Send in the first session, then show a second one while it runs.
        agent.sending = true;
        agent.busy = Some(drums);
        agent.sending = false;
        agent.post(&review("Rework the drums", &[]));
        let bass = agent.create_session("Bass mix".into(), None);
        assert_eq!(agent.shown().unwrap().title(), "Bass mix");
        agent.write("Round the bass");
        assert_eq!(agent.busy(), Some(drums));
        // The running session can't be deleted. The other can.
        assert!(!agent.delete_session(drums));
        agent.started();
        agent.streamed(Some("Listening first.".into()), None, None);
        agent.finished(Finished {
            reply: Some("The kick is tighter.".into()),
            success: Some(true),
            ..Default::default()
        });
        assert_eq!(agent.busy(), None);
        // The reply joined the drums session. The shown bass session kept
        // its draft and has no messages.
        assert_eq!(agent.draft(), ("Round the bass", 0));
        assert_eq!(agent.shown().unwrap().id, bass);
        let drums_session = &agent.sessions()[0];
        assert_eq!(drums_session.title(), "Rework the drums");
        assert!(matches!(drums_session.turns.last(),
            Some(Turn::Agent(r)) if r.text == "The kick is tighter."));
        assert!(drums_session.mentions("KICK") && !agent.shown().unwrap().mentions("kick"));
        // Deleting the shown session shows its neighbor. Deleting the last
        // leaves no sessions until one is created again.
        assert!(agent.delete_session(bass));
        assert_eq!(agent.shown().unwrap().id, drums);
        assert!(agent.delete_session(drums));
        assert!(agent.sessions().is_empty());
        assert!(agent.shown().is_none());
        // Another song starts with no sessions.
        agent.new_session();
        assert!(agent.switch().is_none());
        assert!(agent.sessions().is_empty());
        assert!(agent.shown().is_none());
        assert_eq!(agent.draft(), ("", 0));
    }

    #[test]
    fn a_stopped_run_stays_with_its_reason_and_long_replies_keep_their_ending() {
        let mut agent = Agent::new();
        agent.new_session();
        agent.post(&review("Rework the drums", &[]));
        agent.started();
        agent.stopping();
        agent.finished(Finished {
            reply: Some(format!("{}the end", "x".repeat(CHARS))),
            success: Some(false),
            status: Some("Harness exited with exit code: 1".into()),
            ..Default::default()
        });
        let earlier = agent.conversation().unwrap();
        assert_eq!(earlier[1]["status"], "Stopped before finishing.");
        let text = earlier[1]["text"].as_str().unwrap();
        assert!(text.starts_with('…') && text.ends_with("the end"));
        assert_eq!(text.chars().count(), CHARS + 1);
    }
}
