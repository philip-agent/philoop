//! The tempo in the toolbar, FL Studio's light display: drag it up or
//! down, turn the mouse wheel over it or double-click it to type. Each
//! gesture is one edit, which Ctrl+Z undoes like any Playlist edit.
use super::*;

/// A pause this long, in seconds, ends a turn of the wheel.
const SETTLE: f64 = 0.4;

/// A tempo gesture, in thousandths of a BPM.
#[derive(Default)]
pub struct Tempo {
    /// The value being set, shown in place of the song's.
    value: Option<u64>,
    /// The gesture is over and its value waits for the last edit to save.
    ready: bool,
    /// The value being saved, shown until its edit settles.
    sent: Option<u64>,
    /// The display is held, by a drag or a press.
    drag: bool,
    /// Esc or a lost pointer ended the gesture. Ignore it until the button
    /// comes up.
    cancelled: bool,
    /// When the wheel last moved the tempo.
    wheel: Option<f64>,
    /// Playback paused for the edit, and where it began, so it goes on
    /// once the new tempo is saved.
    resume: Option<u64>,
}

impl Tempo {
    pub fn dragging(&self) -> bool {
        self.drag
    }
    /// Where paused playback began, at the same beat after a tempo change.
    pub fn follow(&mut self, at: impl Fn(u64) -> u64) {
        self.resume = self.resume.map(at);
    }
    /// Esc during a drag keeps the tempo.
    pub fn cancel(&mut self) {
        self.drag = false;
        self.value = None;
        self.cancelled = true;
    }
}

/// The tempo at the start of a song, in thousandths of a BPM, from the
/// score's spelling: a whole or decimal number or a fraction such as 5625/8.
pub fn milli(bpm: &str) -> Option<u64> {
    let value = match bpm.split_once('/') {
        Some((a, b)) => a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?,
        None => bpm.trim().parse::<f64>().ok()?,
    };
    (value.is_finite() && value > 0.).then(|| (value * 1000.).round() as u64)
}

/// Three decimals, as FL Studio shows a tempo.
pub fn shown(milli: u64) -> String {
    format!("{}.{:03}", milli / 1000, milli % 1000)
}

/// A typed tempo, kept to FL Studio's range and three decimals.
fn typed(text: &str) -> Option<u64> {
    let bpm = text.trim().replace(',', ".").parse::<f64>().ok()?;
    bpm.is_finite().then(|| clamp((bpm * 1000.).round() as i64))
}

fn clamp(milli: i64) -> u64 {
    milli.clamp(*philoop::TEMPO.start() as i64, *philoop::TEMPO.end() as i64) as u64
}

impl Studio {
    /// Shows and changes the tempo in `r`, on FL Studio's light display.
    /// Only a Playlist song has one to change.
    pub(crate) fn tempo_control(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        let song = milli(&s.bpm);
        if self.tempo.sent.is_some() && !self.pages.saves.active() {
            self.tempo.sent = None;
            self.resume_playback();
        }
        let now = ui.input(|i| i.time);
        let over = ui.rect_contains_pointer(r);
        let wheel = over && ui.input(|i| i.raw_scroll_delta.y != 0.);
        let shown = self.tempo.value.or(self.tempo.sent).or(song);
        let bpm = shown.map_or(0., |m| m as f64 / 1000.);
        let mut ui = ui.new_child(UiBuilder::new().max_rect(r));
        if s.pages.is_none() {
            ui.disable();
        }
        let live = controls::Number::new("Tempo", bpm, 10.0..=522.0)
            .step(1.)
            .fine(0.001)
            .format(shown_bpm)
            .parse(|text| typed(text).map(|m| m as f64 / 1000.))
            .lcd()
            .probe("tempo")
            .show(&mut ui, Id::new("tempo"), r);
        self.pages.probe("tempo", r.center());
        if let Some(hint) = &live.hint {
            self.hint(format!("{hint} BPM"));
        }
        let held = live.response.is_pointer_button_down_on() || live.response.dragged();
        let t = &mut self.tempo;
        // A gesture Esc or a lost pointer ended stays over until the button
        // comes up, even if the display saw neither.
        let cancelled = t.cancelled;
        if !ui.input(|i| i.pointer.any_down()) {
            t.cancelled = false;
        }
        t.drag = held && !t.cancelled;
        let value = (live.value * 1000.).round() as u64;
        if live.cancel || cancelled {
            t.value = None;
        } else if live.commit {
            t.value = Some(clamp(value as i64));
            if wheel {
                // A turn of the wheel saves once it pauses.
                t.wheel = Some(now);
            } else {
                t.ready = true;
            }
        } else if live.changed {
            t.value = Some(clamp(value as i64));
        }
        // A pause, or leaving the tempo, ends a turn of the wheel.
        if let Some(at) = t.wheel {
            if now - at >= SETTLE || !over {
                t.wheel = None;
                t.ready = true;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(SETTLE));
            }
        }
        let busy = t.drag || t.wheel.is_some() || live.response.has_focus();
        if t.ready && !busy && !self.pages.saves.active() {
            t.ready = false;
            if let Some(value) = t.value.take() {
                if Some(value) != song {
                    // Philoop prepares playback afresh for a new tempo. Like
                    // FL Studio, the song plays on from the same beat once
                    // the new tempo is saved.
                    if self.playing && !self.playing_file {
                        let at = self.position;
                        self.tempo.resume = Some(self.started);
                        self.stop_transport();
                        self.position = at;
                    }
                    self.queue_page(json!({"op":"tempo","bpm":philoop::tempo_value(value)}));
                    if self.pages.saves.active() {
                        self.tempo.sent = Some(value);
                    } else {
                        self.resume_playback();
                    }
                }
            }
        }
        if self.tempo.ready || self.tempo.sent.is_some() {
            ui.ctx().request_repaint();
        }
    }

    /// Play on after a tempo edit, from the playhead, which kept its beat.
    /// Stop still returns to where playback began.
    fn resume_playback(&mut self) {
        if let Some(started) = self.tempo.resume.take() {
            if !self.playing {
                self.play();
                self.started = started;
            }
        }
    }
}

/// A tempo as the display shows it, with three decimals.
fn shown_bpm(bpm: f64) -> String {
    shown((bpm * 1000.).round().max(0.) as u64)
}

#[test]
fn tempos_read_and_show_like_fl_studio() {
    assert_eq!(milli("140"), Some(140_000));
    assert_eq!(milli("140.125"), Some(140_125));
    assert_eq!(milli("5625/8"), Some(703_125));
    assert_eq!(shown(140_000), "140.000");
    assert_eq!(shown(98_050), "98.050");
    assert_eq!(typed("90"), Some(90_000));
    assert_eq!(typed("90,5"), Some(90_500));
    assert_eq!(typed("600"), Some(522_000));
    assert_eq!(typed("1"), Some(10_000));
    assert_eq!(typed("fast"), None);
}
