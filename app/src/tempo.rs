use super::*;

const SETTLE: f64 = 0.4;

#[derive(Default)]
pub struct Tempo {
    value: Option<u64>,
    ready: bool,
    sent: Option<u64>,
    drag: bool,
    cancelled: bool,
    wheel: Option<f64>,
    resume: Option<u64>,
}

impl Tempo {
    pub fn dragging(&self) -> bool {
        self.drag
    }
    pub fn follow(&mut self, at: impl Fn(u64) -> u64) {
        self.resume = self.resume.map(at);
    }
    pub fn cancel(&mut self) {
        self.drag = false;
        self.value = None;
        self.cancelled = true;
    }
}

pub fn milli(bpm: &str) -> Option<u64> {
    let value = match bpm.split_once('/') {
        Some((a, b)) => a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?,
        None => bpm.trim().parse::<f64>().ok()?,
    };
    (value.is_finite() && value > 0.).then(|| (value * 1000.).round() as u64)
}

pub fn shown(milli: u64) -> String {
    format!("{}.{:03}", milli / 1000, milli % 1000)
}

fn typed(text: &str) -> Option<u64> {
    let bpm = text.trim().replace(',', ".").parse::<f64>().ok()?;
    bpm.is_finite().then(|| clamp((bpm * 1000.).round() as i64))
}

fn clamp(milli: i64) -> u64 {
    milli.clamp(*philoop::TEMPO.start() as i64, *philoop::TEMPO.end() as i64) as u64
}

impl Studio {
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
                t.wheel = Some(now);
            } else {
                t.ready = true;
            }
        } else if live.changed {
            t.value = Some(clamp(value as i64));
        }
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

    fn resume_playback(&mut self) {
        if let Some(started) = self.tempo.resume.take() {
            if !self.playing {
                self.play();
                self.started = started;
            }
        }
    }
}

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
