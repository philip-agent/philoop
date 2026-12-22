use super::*;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) mod check;
pub(super) mod session;

const SAMPLE_PREVIEW: Duration = Duration::from_secs(5);

enum Playback {
    Stopped,
    Paused {
        origin: u64,
    },
    ChangingTempo {
        origin: u64,
    },
    Song {
        origin: u64,
        start: u64,
        pending: Option<Value>,
    },
    SamplePreview {
        until: Instant,
    },
    AudioNote {
        file: PathBuf,
        started: Instant,
    },
}

pub(super) struct Transport {
    playback: Playback,
    repeat: bool,
    dropouts_before: Option<u64>,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playback: Playback::Stopped,
            repeat: true,
            dropouts_before: None,
        }
    }
}

impl Transport {
    fn follow(&mut self, at: impl Fn(u64) -> u64) {
        match &mut self.playback {
            Playback::Song { origin, start, .. } => {
                *origin = at(*origin);
                *start = at(*start);
            }
            Playback::Paused { origin } | Playback::ChangingTempo { origin } => {
                *origin = at(*origin)
            }
            _ => {}
        }
    }
}

impl Studio {
    pub(super) fn follow_tempo(&mut self, song: &Song) {
        let Some(old) = &self.song else { return };
        if old.grid.tempo() != song.grid.tempo() {
            let at = |frame: u64| old.grid.follow(frame, &song.grid).min(song.horizon - 1);
            self.position = at(self.position);
            self.transport.follow(at);
            self.range = self
                .range
                .map(|[a, b]| [at(a), at(b)])
                .filter(|[a, b]| a < b);
        }
    }

    pub(super) fn playing(&self) -> bool {
        self.playing_song() || self.playing_file()
    }

    pub(super) fn playing_song(&self) -> bool {
        matches!(self.transport.playback, Playback::Song { .. })
    }

    pub(super) fn playing_file(&self) -> bool {
        matches!(
            self.transport.playback,
            Playback::SamplePreview { .. } | Playback::AudioNote { .. }
        )
    }

    pub(super) fn audio_note(&self) -> Option<(&Path, Instant)> {
        if let Playback::AudioNote { file, started } = &self.transport.playback {
            Some((file, *started))
        } else {
            None
        }
    }

    pub(super) fn stop_audio_note(&mut self) {
        if self.audio_note().is_some() {
            self.stop();
        }
    }

    pub(super) fn play_audio_note(&mut self, file: PathBuf) {
        let cmd = json!({"op":"play_file","path":file});
        self.start_file(
            Playback::AudioNote {
                file,
                started: Instant::now(),
            },
            cmd,
        );
    }

    pub(super) fn preview_sample(&mut self, path: &Path) {
        let wav = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("wave"));
        if wav && !self.playing_song() {
            self.start_file(
                Playback::SamplePreview {
                    until: Instant::now() + SAMPLE_PREVIEW,
                },
                json!({"op":"play_file","path":path}),
            );
        }
    }

    fn start_file(&mut self, playback: Playback, cmd: Value) {
        if self.opening() {
            return;
        }
        if self.playing() {
            self.stop();
        }
        self.transport.playback = playback;
        self.transport.dropouts_before = None;
        self.submit(cmd);
    }

    pub(super) fn tick_preview(&mut self, now: Instant) {
        if let Playback::SamplePreview { until } = self.transport.playback {
            if now >= until {
                self.stop();
            } else {
                self.ctx.request_repaint_after(until - now);
            }
        }
    }

    pub(super) fn stop_transport(&mut self) {
        if let Some(control) = &self.control {
            control.stop();
        }
        if let (Some(song), Playback::Song { start, .. }) = (&self.song, &self.transport.playback) {
            self.position = (*start).min(song.horizon - 1);
        }
        self.transport.playback = Playback::Stopped;
        self.visit = 0;
    }

    pub(super) fn stop(&mut self) {
        self.stop_transport();
        self.status = "Stopped".into();
    }

    pub(super) fn stop_or_rewind(&mut self) {
        if self.playing() {
            self.stop();
        } else {
            self.transport.playback = Playback::Stopped;
            self.position = self.range.map_or(0, |r| r[0]);
        }
    }

    pub(super) fn pause_transport(&mut self) {
        if let Playback::Song { origin, .. } = self.transport.playback {
            self.pause_song(Playback::Paused { origin });
            self.status = "Paused".into();
        } else if self.playing_file() {
            self.stop();
        }
    }

    fn pause_song(&mut self, paused: Playback) {
        let here = self.position;
        self.stop_transport();
        self.position = here;
        self.transport.playback = paused;
    }

    pub(super) fn suspend_for_tempo(&mut self) {
        if let Playback::Song { start, .. } = self.transport.playback {
            self.pause_song(Playback::ChangingTempo { origin: start });
        }
    }

    pub(super) fn resume_after_tempo(&mut self) {
        if matches!(self.transport.playback, Playback::ChangingTempo { .. }) {
            self.play();
        }
    }

    pub(super) fn play(&mut self) {
        if self.playing() {
            self.stop();
            return;
        }
        if self.opening() {
            return;
        }
        let origin = match self.transport.playback {
            Playback::Paused { origin } | Playback::ChangingTempo { origin } => origin,
            _ => self.position,
        };
        self.transport.playback = Playback::Song {
            origin,
            start: origin,
            pending: None,
        };
        self.transport.dropouts_before = None;
        self.status = "Starting…".into();
        let mut cmd = json!({"op":"play","frame":self.position,"repeat":self.repeat()});
        if self.range.is_some() || !self.order.is_empty() {
            cmd["visits"] = self.visits()
        }
        self.play_or_defer(cmd);
    }

    pub(super) fn repeat(&self) -> bool {
        self.transport.repeat
    }

    pub(super) fn set_repeat(&mut self, repeat: bool) {
        self.transport.repeat = repeat;
        if let Playback::Song { pending, .. } = &mut self.transport.playback {
            if let Some(cmd) = pending {
                cmd["repeat"] = json!(repeat);
            } else {
                self.submit(json!({"op":"repeat","repeat":repeat}));
            }
        }
    }

    pub(super) fn play_pending(&self) -> bool {
        matches!(
            self.transport.playback,
            Playback::Song {
                pending: Some(_),
                ..
            }
        )
    }

    fn play_or_defer(&mut self, cmd: Value) {
        if let Playback::Song { pending, .. } = &mut self.transport.playback {
            if self.pages.saves.active() && !self.pages.saves.mixer_only() {
                *pending = Some(cmd);
            } else {
                self.submit(cmd);
            }
        }
    }

    pub(super) fn resume_pending_play(&mut self) {
        if let Playback::Song { pending, .. } = &mut self.transport.playback {
            if let Some(cmd) = pending.take() {
                self.submit(cmd);
            }
        }
    }

    pub(super) fn reverse_history(&mut self, undo: bool) {
        if self.gesture.is_some() {
            self.abort();
            return;
        }
        let cmd = json!({"op": if undo { "undo" } else { "redo" }});
        if self.song.as_ref().is_some_and(|s| s.pages.is_some()) {
            self.edit(cmd);
        } else {
            self.submit(cmd);
        }
    }

    pub(super) fn send_ride(&mut self, ride: editor::Ride) {
        self.submit(ride.into_value());
    }

    fn submit(&mut self, cmd: Value) {
        if self.opening() && cmd["op"] != "ride" {
            self.status = "Opening song…".into();
            return;
        }
        if (self.reloading || self.pages.needs_refresh)
            && cmd["op"] != "ride"
            && cmd["jump"] != true
        {
            self.stop();
            self.dialog = Dialog::Error(
                "The arrangement changed. Review the refreshed song before editing or playing."
                    .into(),
            );
            return;
        }
        if let Some(control) = &mut self.control {
            if control.send(cmd).is_ok() {
                return;
            }
        }
        self.stop();
        self.dialog =
            Dialog::Error("The editor session is unavailable. Reopen this workspace.".into());
    }

    pub(crate) fn audition_note(&mut self, track: &str, note: philoop_music::playlist::Note) {
        let Some(epoch) = self.note_epoch() else {
            return;
        };
        if self.reloading || self.pages.needs_refresh {
            return;
        }
        self.submit(json!({"op":"play_note","track":track,"note":note,"reference_epoch":epoch}));
    }

    fn cue(&self, s: &Song) -> u64 {
        self.bounds(s).map_or(0, |b| b[0])
    }

    pub(super) fn jump(&mut self, frame: u64, clear_range: bool) {
        if self.playing_file() {
            return;
        }
        let frame = self
            .song
            .as_ref()
            .map_or(frame, |s| frame.min(s.horizon - 1));
        if !self.playing() {
            self.position = frame;
            return;
        }
        if let Playback::Song { start, .. } = &mut self.transport.playback {
            *start = frame;
        }
        if clear_range || (self.range.is_none() && self.order.is_empty()) {
            self.play_or_defer(
                json!({"op":"play","frame":frame,"repeat":self.repeat(),"jump":true}),
            );
            return;
        }
        let visit = self
            .song
            .as_ref()
            .and_then(|s| {
                let contains = |name: &String| {
                    s.regions
                        .iter()
                        .any(|r| &r.name == name && (r.start..r.end).contains(&frame))
                };
                if self.order.get(self.visit).is_some_and(contains) {
                    Some(self.visit)
                } else {
                    self.order.iter().position(contains)
                }
            })
            .unwrap_or(0);
        let mut cmd =
            json!({"op":"seek","visit":visit,"frame":frame,"repeat":self.repeat(),"jump":true});
        cmd["visits"] = self.visits();
        self.play_or_defer(cmd);
    }

    pub(super) fn seek_to(&mut self, s: &Song, frame: u64) {
        if self.playing_file() {
            return;
        }
        let frame = frame.min(s.horizon - 1);
        let inside = self.range.is_some_and(|[a, b]| (a..b).contains(&frame))
            || s.regions
                .iter()
                .any(|r| self.order.contains(&r.name) && (r.start..r.end).contains(&frame));
        let clear =
            (!self.playing() || !inside) && (self.range.is_some() || !self.order.is_empty());
        if clear {
            self.range = None;
            self.order.clear();
        }
        self.jump(frame, clear);
    }

    pub(super) fn bounds(&self, s: &Song) -> Option<[u64; 2]> {
        self.range.or_else(|| {
            self.order
                .first()
                .and_then(|name| s.regions.iter().find(|r| &r.name == name))
                .map(|r| [r.start, r.end])
        })
    }

    pub(super) fn visits(&self) -> Value {
        self.range
            .map_or_else(|| json!(self.order), |range| json!([range]))
    }

    pub(super) fn set_range(&mut self, range: Option<[u64; 2]>) {
        let changed = self.range != range || !self.order.is_empty();
        if changed && self.playing_file() {
            self.stop();
        }
        let release = self.playing() && range.is_none() && changed;
        self.order.clear();
        self.range = range;
        if release {
            self.jump(self.position, true);
        }
        if let Some([a, _]) = range {
            if !self.playing() {
                self.position = a;
            } else if changed {
                self.jump(a, false);
            }
        }
    }

    pub(super) fn restart(&mut self, s: &Song) {
        self.visit = 0;
        self.jump(self.cue(s), false);
    }

    pub(super) fn standby(&mut self) {
        if self.playing() || self.opening() || self.reloading || self.pages.needs_refresh {
            return;
        }
        if let Some(control) = &mut self.control {
            control.standby();
        }
    }

    pub(super) fn update_playback(&mut self, state: &Value, moved: bool) {
        if self.playing() && !self.play_pending() {
            let missed = state["missed"].as_u64().unwrap_or_default();
            let before = *self.transport.dropouts_before.get_or_insert(missed);
            if state["starting"] == true {
                if state["playing"] != true {
                    self.status = "Starting…".into();
                }
            } else if state["playing"] == true {
                self.status = playing_status(
                    state["version"] != state["applied"] && !self.playing_file(),
                    missed.saturating_sub(before),
                    state["realtime"] == true,
                );
                if !self.playing_file() && moved {
                    self.position = state["frame"].as_u64().unwrap_or(self.position);
                    self.visit = state["visit"].as_u64().unwrap_or_default() as usize;
                }
            } else {
                self.stop()
            }
        }
    }
}

fn playing_status(queued: bool, dropouts: u64, realtime: bool) -> String {
    let mut status = String::from(if queued {
        "Playing · change queued"
    } else {
        "Playing"
    });
    if dropouts > 0 {
        let plural = if dropouts == 1 { "" } else { "s" };
        status += &format!(" · {dropouts} dropout{plural}");
        if !realtime {
            status += " (no real-time priority)";
        }
    }
    status
}

#[test]
fn playing_status_counts_dropouts_heard_in_this_playback() {
    assert_eq!(playing_status(false, 0, true), "Playing");
    assert_eq!(playing_status(true, 0, false), "Playing · change queued");
    assert_eq!(playing_status(false, 1, true), "Playing · 1 dropout");
    assert_eq!(
        playing_status(true, 3, false),
        "Playing · change queued · 3 dropouts (no real-time priority)"
    );
}
