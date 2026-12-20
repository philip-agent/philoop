//! A channel's settings window, FL Studio's Sampler or instrument window,
//! opened from the channel's button in the Channel rack. Its title is the
//! channel and the insert it plays through, as "Sampler (Master)". Its top
//! row has FL's ON light (with mute lock and solo-by-muting), pan and
//! volume knobs (78% default with FL's right-click value menu) and mixer
//! track, and Ctrl+L routes the channel to the current Mixer insert. A
//! Sampler shows its sample with Load…, Reverse/Normalize/Swap stereo/
//! Reverse polarity toggles, Start/Length trim and Pitch/Range controls,
//! a drawn waveform with trim overlays and reversed direction, and takes a
//! dropped WAV. Both Samplers and instruments share Cut / Cut by / Cut
//! itself and Swing mix controls. An instrument shows its controls, the
//! pinned ones first, its signal flow on the Graph tab, and Sound source
//! and controls….
use super::*;
use crate::controls::{Knob, Light, Number, GREEN, ORANGE};
use egui_phosphor::regular as ph;
use philoop::RackRow;
use philoop_music::mixer::default_channel_volume;
use philoop_music::playlist::{Panel, Sampler};

/// The height of the window's top row.
const STRIP: f32 = 46.;

// FL Studio's channel window colors.
const BACK: Color32 = rgb(0x272d31);
const HEAD: Color32 = rgb(0x21272b);
const BOX: Color32 = rgb(0x363c40);
const WELL: Color32 = rgb(0x2a3034);
const INK: Color32 = rgb(0xdde3e6);
const CAPTION: Color32 = rgb(0x99a3a9);
const LIT: Color32 = rgb(0x8dff7d);
const WAVE_ACTIVE: Color32 = rgb(0xa8d4e6);
const WAVE_TRIMMED: Color32 = rgb(0x52616a);

/// What the channel settings windows keep between frames, for all of them.
#[derive(Default)]
pub(crate) struct State {
    /// The root pass each channel's window last drew in. The Channel rack
    /// opens or closes a window by whether it showed.
    pub(super) drawn: HashMap<String, u64>,
    /// Each instrument window's tab.
    tabs: HashMap<String, Tab>,
    /// Each window's node search on its Graph tab.
    search: HashMap<String, String>,
}

/// An instrument window's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Controls,
    Graph,
}

/// The names in a mixer track's list, as its instruments or effects.
fn names(row: &Value, kind: &str) -> Vec<String> {
    row[kind]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

/// A block of the signal flow: a name, and what it is in a color.
fn node_block(p: &Painter, r: Rect, name: &str, description: &str, tint: Color32) {
    p.block(r, 7, blend(PANEL, tint, 0.09));
    p.outline(r, 7, blend(LINE, tint, 0.56));
    let ink = p.with_clip_rect(r.shrink(4.).intersect(p.clip_rect()));
    ink.bold(
        r.min + vec2(10., 18.),
        Align2::LEFT_CENTER,
        name,
        15.,
        WHITE,
    );
    ink.label(
        r.min + vec2(10., 40.),
        Align2::LEFT_CENTER,
        description,
        12.,
        tint,
    );
}

/// A dragged value is one edit when it lets go, and Esc drops it. A typed
/// value or a click is an edit of its own. The score stays as it is for
/// the frame, so keep the last value the widget changed until release.
fn released<T: Clone + Send + Sync + 'static>(r: &Response, value: T) -> Option<T> {
    let key = r.id.with("widget-gesture");
    let cancel = r.ctx.input(|i| i.key_pressed(Key::Escape));
    let moved = r.drag_delta() != Vec2::ZERO;
    r.ctx.data_mut(|d| {
        if cancel {
            d.remove::<Option<T>>(key);
            return None;
        }
        if r.drag_started() {
            d.insert_temp(key, None::<T>);
        }
        if r.dragged() && (r.changed() || moved) {
            // A move back to the saved value clears an earlier pending edit.
            if d.get_temp::<Option<T>>(key).is_some() {
                d.insert_temp(key, r.changed().then(|| value.clone()));
            }
        }
        if r.drag_stopped() {
            let entry = d.get_temp::<Option<T>>(key);
            d.remove::<Option<T>>(key);
            return entry.and_then(|saved| if r.changed() { Some(value) } else { saved });
        }
        (r.changed() && !r.dragged()).then_some(value)
    })
}

/// A Sampler's one tab, FL Studio's sample settings, lit.
fn sampler_tab(ui: &Ui, head: Rect) {
    let r = Rect::from_min_size(head.min + vec2(8., 6.), vec2(36., 34.));
    let p = ui.painter();
    p.block(r, 3, rgb(0x2f363b));
    p.label(r.center(), Align2::CENTER_CENTER, ph::WAVEFORM, 22., LIT);
}

/// What a channel's window calls its insert: Master or the insert's name.
fn insert_name(d: &Pages, key: &str) -> String {
    if key == "backing" {
        return "Master".into();
    }
    d.view
        .mixer
        .iter()
        .find(|m| m.key == key)
        .map_or_else(|| format!("Insert {key}"), |m| m.name.clone())
}

impl Studio {
    /// Draws one channel's settings window: its title, top row and body.
    pub(super) fn channel(
        &mut self,
        ui: &mut Ui,
        bar: &mut TitleBar,
        s: &Song,
        d: &Pages,
        id: &str,
    ) {
        let Some(c) = d.view.rack.iter().find(|c| c.id == id) else {
            return;
        };
        let pass = ui.ctx().cumulative_pass_nr_for(ViewportId::ROOT);
        self.fl.channels.drawn.insert(id.into(), pass);
        // As FL Studio's "Sampler (Master)".
        bar.title(format!("{} ({})", c.name, insert_name(d, &c.insert)));
        // Ctrl+L while focused routes this channel to the current Mixer insert.
        if bar.focused()
            && !self.editing_paused()
            && !ui.ctx().wants_keyboard_input()
            && ui.input_mut(|i| rack::consume_exact(i, Modifiers::COMMAND, Key::L))
        {
            let target = self.fl.insert.clone();
            if c.insert != target {
                let insert = if target == "backing" {
                    json!("master")
                } else {
                    json!(target)
                };
                self.fl_edit(json!({"op":"channel","channel":id,"insert":insert}));
            }
        }
        let body = ui.max_rect();
        let p = ui.painter().clone();
        p.block(body, 0, BACK);
        let head = Rect::from_min_size(body.min, vec2(body.width(), STRIP));
        p.block(head, 0, HEAD);
        let rest = Rect::from_min_max(pos2(body.left(), head.bottom()), body.max);
        let tab = if c.sampler {
            sampler_tab(ui, head);
            Tab::Controls
        } else {
            self.channel_tabs(ui, head, id)
        };
        self.channel_controls(ui, d, c, head);
        let mut inner = ui.new_child(
            UiBuilder::new()
                .id_salt(("channel-body", id))
                .max_rect(rest.shrink2(vec2(10., 8.)))
                .layout(Layout::top_down(Align::Min)),
        );
        inner.set_clip_rect(rest.intersect(ui.clip_rect()));
        match (c.sampler, tab) {
            (true, _) => self.sampler_body(&mut inner, s, d, c),
            (false, Tab::Controls) => self.instrument_body(&mut inner, s, d, c),
            (false, Tab::Graph) => self.graph_tab(&mut inner, s, d, c),
        }
    }

    /// An instrument's tabs: its controls and its signal flow. Leaving the
    /// controls drops a sound inspection asked for there.
    fn channel_tabs(&mut self, ui: &Ui, head: Rect, id: &str) -> Tab {
        let now = self.fl.channels.tabs.get(id).copied().unwrap_or_default();
        for (i, (tab, glyph, tip, key)) in [
            (
                Tab::Controls,
                ph::SLIDERS_HORIZONTAL,
                "Controls",
                "controls",
            ),
            (Tab::Graph, ph::GRAPH, "Signal flow", "graph"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_size(head.min + vec2(8. + 40. * i as f32, 6.), vec2(36., 34.));
            let response = target(ui, r, ("channel-tab", id, key)).on_hover_text(tip);
            self.pages.probe(&format!("tab-{key}-{id}"), r.center());
            let p = ui.painter();
            if tab == now {
                p.block(r, 3, rgb(0x2f363b));
            } else if response.hovered() {
                p.block(r, 3, rgb(0x2a3136));
            }
            p.label(
                r.center(),
                Align2::CENTER_CENTER,
                glyph,
                20.,
                if tab == now { LIT } else { rgb(0xc0c7cc) },
            );
            if response.hovered() {
                self.hint(tip);
            }
            if response.clicked() && tab != now {
                if self.pages.inspecting() {
                    self.cancel_inspection();
                }
                self.fl.channels.tabs.insert(id.into(), tab);
            }
        }
        now
    }

    /// FL Studio's ON light, PAN and VOL knobs and TRACK, at the right of
    /// the top row, each as in the Channel rack.
    fn channel_controls(&mut self, ui: &mut Ui, d: &Pages, c: &RackRow, head: Rect) {
        let id = c.id.as_str();
        let y = head.top() + 18.;
        let right = head.right() - 12.;
        let track = Rect::from_min_size(pos2(right - 40., y - 10.), vec2(40., 20.));
        let volume = Rect::from_center_size(pos2(track.left() - 26., y), vec2(22., 22.));
        let pan = Rect::from_center_size(pos2(volume.center().x - 32., y), vec2(22., 22.));
        let light = Rect::from_center_size(pos2(pan.center().x - 30., y), vec2(11., 11.));
        let p = ui.painter().clone();
        for (r, caption) in [
            (light, "ON"),
            (pan, "PAN"),
            (volume, "VOL"),
            (track, "TRACK"),
        ] {
            p.text(
                pos2(r.center().x, head.top() + 37.),
                Align2::CENTER_CENTER,
                caption,
                FontId::proportional(8.),
                CAPTION,
            );
        }
        let soloing = d.view.rack.iter().any(|c| c.solo);
        let on = !c.mute && (!soloing || c.solo);
        let key = format!("channel-light-{id}");
        let lit = Light::new(on).locked(c.locked).probe(&key).show(
            ui,
            Id::new(("channel-light", id)),
            light,
        );
        if lit.response.hovered() {
            self.hint(format!(
                "{}   Click mutes, right-click or Ctrl+click solos, Shift+click locks",
                c.name
            ));
        }
        if lit.toggle || lit.solo || lit.lock {
            self.channel_light(d, id, lit.solo, lit.lock);
        }
        let (name, key) = (format!("{} pan", c.name), format!("channel-pan-{id}"));
        let live = Knob::pan(&name, c.pan)
            .probe(&key)
            .show(ui, Id::new(("channel-pan", id)), pan);
        self.fl_control_menu(
            ui,
            &["playlist", "channels", id, "pan"],
            &name,
            &live,
            0.0,
            -1.0,
            1.0,
            true,
        );
        let (name, key) = (format!("{} volume", c.name), format!("channel-volume-{id}"));
        let live = Knob::fl_volume(&name, c.volume).probe(&key).show(
            ui,
            Id::new(("channel-volume", id)),
            volume,
        );
        self.fl_control_menu(
            ui,
            &["playlist", "channels", id, "volume"],
            &name,
            &live,
            default_channel_volume(),
            0.0,
            1.0,
            true,
        );
        self.track_selector(ui, c, track, &format!("channel-track-{id}"));
    }

    /// A Sampler: its sample's name and length with Load…, precomputed
    /// toggles, trim/pitch controls, Cut & Swing strip and drawn waveform.
    fn sampler_body(&mut self, ui: &mut Ui, s: &Song, d: &Pages, c: &RackRow) {
        let id = c.id.as_str();
        let sampler = d.playlist.samplers.get(id).cloned().unwrap_or_default();
        let frames = sampler.frames;
        let width = ui.available_width();
        let (file, _) = ui.allocate_exact_size(vec2(width, 34.), Sense::hover());
        let p = ui.painter().clone();
        p.block(file, 3, BOX);
        p.label(
            file.left_center() + vec2(10., 0.),
            Align2::LEFT_CENTER,
            "File",
            14.,
            INK,
        );
        let load = Rect::from_min_size(pos2(file.right() - 38., file.top() + 5.), vec2(30., 24.));
        p.with_clip_rect(Rect::from_min_max(
            file.min,
            pos2(load.left() - 6., file.bottom()),
        ))
        .label(
            file.left_center() + vec2(46., 0.),
            Align2::LEFT_CENTER,
            c.sample.as_deref().unwrap_or("(none)"),
            14.,
            if c.sample.is_some() { WHITE } else { CAPTION },
        );
        let response = target(ui, load, ("load-sample", id)).on_hover_text("Load a sample");
        self.pages
            .probe(&format!("load-sample-{id}"), load.center());
        p.block(
            load,
            3,
            if response.hovered() {
                rgb(0x3a4247)
            } else {
                rgb(0x272c30)
            },
        );
        p.label(
            load.center(),
            Align2::CENTER_CENTER,
            ph::FOLDER_OPEN,
            16.,
            INK,
        );
        if response.hovered() {
            self.hint("Load a WAV into this Sampler");
        }
        if response.clicked() {
            // Rehearsals choose the file themselves, never through a system
            // picker.
            #[cfg(not(test))]
            let picked = rfd::FileDialog::new()
                .set_title(format!("Load a sample into {}", c.name))
                .add_filter("Audio files", &["wav", "aif", "aiff"])
                .pick_file();
            #[cfg(test)]
            let picked = self.probes.wav_path.take();
            if let Some(file) = picked {
                self.fl_edit_later(json!({"op":"load_sample","channel":id,"file":file}));
            }
        }
        ui.add_space(5.);
        let length = if frames == 0 {
            "No sample. Load one or drop a WAV or AIFF here.".to_owned()
        } else {
            let sr = sampler.sample_rate(s.rate as u32);
            let seconds = frames as f64 / sr.max(1) as f64;
            if sr as u64 == s.rate {
                format!("Length {seconds:.3} s · {frames} frames")
            } else {
                format!(
                    "Length {seconds:.3} s · {frames} frames · {:.1} kHz",
                    sr as f64 / 1000.
                )
            }
        };
        ui.label(RichText::new(length).size(13.).color(INK));
        ui.add_space(1.);
        ui.label(
            RichText::new("C5 plays the sample at its own pitch.")
                .size(12.5)
                .color(CAPTION),
        );
        ui.add_space(6.);

        // Precomputed DSP switches (all routed via fl_edit_later since `sampler` is FILED).
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            let mut reverse = sampler.reverse;
            let r_resp = ui.checkbox(&mut reverse, "Reverse");
            self.pages
                .probe(&format!("sampler-reverse-{id}"), r_resp.rect.center());
            if r_resp.changed() {
                self.fl_edit_later(json!({"op":"sampler","channel":id,"reverse":reverse}));
            }
            let mut normalize = sampler.normalize;
            let n_resp = ui.checkbox(&mut normalize, "Normalize");
            self.pages
                .probe(&format!("sampler-normalize-{id}"), n_resp.rect.center());
            if n_resp.changed() {
                self.fl_edit_later(json!({"op":"sampler","channel":id,"normalize":normalize}));
            }
            let mut swap = sampler.swap_stereo;
            let s_resp = ui.checkbox(&mut swap, "Swap stereo");
            self.pages
                .probe(&format!("sampler-swap-{id}"), s_resp.rect.center());
            if s_resp.changed() {
                self.fl_edit_later(json!({"op":"sampler","channel":id,"swap_stereo":swap}));
            }
            let mut invert = sampler.invert_phase;
            let i_resp = ui.checkbox(&mut invert, "Reverse polarity");
            self.pages
                .probe(&format!("sampler-invert-{id}"), i_resp.rect.center());
            if i_resp.changed() {
                self.fl_edit_later(json!({"op":"sampler","channel":id,"invert_phase":invert}));
            }
        });
        ui.add_space(6.);

        // Trim (Start / Length) and Pitch / Range controls.
        let (preview_start, preview_len) = self.sampler_knobs_strip(ui, &sampler, id);
        ui.add_space(6.);

        // Miscellaneous: Cut / Cut by / Cut itself / Swing mix.
        self.misc_row(ui, d, c);
        ui.add_space(6.);

        // Drawn waveform well with trim shading, markers and reversed visual direction.
        self.sampler_waveform(ui, d, c, &sampler, preview_start, preview_len);
    }

    /// Start offset, Length trim, Pitch cents and Pitch range strip for a Sampler.
    /// Returns live `(preview_start, preview_length)` in frames for the waveform well.
    fn sampler_knobs_strip(&mut self, ui: &mut Ui, sampler: &Sampler, id: &str) -> (u64, u64) {
        let frames = sampler.frames;
        let max_start = frames.saturating_sub(1);
        let cur_start = sampler.start.min(max_start);
        let avail_len = frames.saturating_sub(cur_start).max(1);
        let cur_len = sampler.length.unwrap_or(avail_len).clamp(1, avail_len);

        let width = ui.available_width();
        let (strip, _) = ui.allocate_exact_size(vec2(width, 44.), Sense::hover());
        let p = ui.painter().clone();
        p.block(strip, 3, BOX);

        let y = strip.top() + 17.;
        let cap_y = strip.top() + 36.;
        let step_x = (strip.width() / 4.).max(54.);
        let cx = |col: usize| strip.left() + step_x * (col as f32 + 0.5);

        // Start offset knob.
        let start_rect = Rect::from_center_size(pos2(cx(0), y), vec2(22., 22.));
        let start_key = format!("sampler-start-{id}");
        let start_live = Knob::level(
            "Sample start",
            cur_start as f64,
            0.0..=(max_start.max(1) as f64),
            0.0,
        )
        .enabled(frames > 1)
        .format(|v| {
            let f = v.round() as u64;
            if frames > 0 {
                format!("{f} frames ({:.0}%)", f as f64 / frames as f64 * 100.)
            } else {
                "0 frames".into()
            }
        })
        .probe(&start_key)
        .show(ui, Id::new(("sampler-start", id)), start_rect);
        if let Some(h) = start_live.hint {
            self.hint(h);
        }
        let preview_start = (start_live.value.round() as u64).min(max_start);
        if start_live.commit && frames > 1 && preview_start != sampler.start {
            let mut cmd = json!({"op":"sampler","channel":id,"start":preview_start});
            if let Some(len) = sampler.length {
                let max_l = frames.saturating_sub(preview_start).max(1);
                if len > max_l {
                    cmd["length"] = json!(max_l);
                }
            }
            self.fl_edit_later(cmd);
        }

        // Length trim knob (right-click or double-click resets to full).
        let len_rect = Rect::from_center_size(pos2(cx(1), y), vec2(22., 22.));
        let len_key = format!("sampler-length-{id}");
        let len_live = Knob::level(
            "Sample length",
            cur_len as f64,
            1.0..=(avail_len.max(2) as f64),
            avail_len as f64,
        )
        .enabled(avail_len > 1)
        .format(|v| {
            let f = v.round() as u64;
            format!("{f} frames ({:.0}%)", f as f64 / avail_len as f64 * 100.)
        })
        .probe(&len_key)
        .show(ui, Id::new(("sampler-length", id)), len_rect);
        if let Some(h) = len_live.hint {
            self.hint(h);
        }
        let preview_len = (len_live.value.round() as u64).clamp(1, avail_len);
        if len_live.menu && sampler.length.is_some() {
            self.fl_edit_later(json!({"op":"sampler","channel":id,"length":null}));
        } else if len_live.commit && avail_len > 1 {
            let next_opt = (preview_len < avail_len).then_some(preview_len);
            if next_opt != sampler.length {
                self.fl_edit_later(json!({"op":"sampler","channel":id,"length":next_opt}));
            }
        }

        // Pitch knob (-range*100..=+range*100 cents, default 0).
        let range_st = sampler.pitch_range.clamp(1, 48);
        let max_cents = f64::from(range_st) * 100.0;
        let pitch_norm = (f64::from(sampler.pitch_cents) / max_cents).clamp(-1.0, 1.0);
        let pitch_rect = Rect::from_center_size(pos2(cx(2), y), vec2(22., 22.));
        let pitch_key = format!("sampler-pitch-{id}");
        let pitch_live = Knob::pan("Pitch", pitch_norm)
            .format(move |v| format!("{:+.0} cents", v * max_cents))
            .probe(&pitch_key)
            .show(ui, Id::new(("sampler-pitch", id)), pitch_rect);
        if let Some(h) = pitch_live.hint {
            self.hint(h);
        }
        if pitch_live.commit {
            let cents = (pitch_live.value * max_cents)
                .round()
                .clamp(-4800.0, 4800.0) as i32;
            if cents != sampler.pitch_cents {
                self.fl_edit_later(json!({"op":"sampler","channel":id,"pitch_cents":cents}));
            }
        }

        // Pitch range selector (1..=48 semitones, default 2).
        let range_rect = Rect::from_center_size(pos2(cx(3), y), vec2(38., 20.));
        let range_key = format!("sampler-pitch-range-{id}");
        let range_live = Number::new("Pitch range", f64::from(range_st), 1.0..=48.0)
            .format(|v| format!("{:.0}", v.round()))
            .probe(&range_key)
            .show(ui, Id::new(("sampler-pitch-range", id)), range_rect);
        if let Some(h) = range_live.hint {
            self.hint(h);
        }
        if range_live.commit {
            let next_range = (range_live.value.round() as u8).clamp(1, 48);
            if next_range != sampler.pitch_range {
                let limit = i32::from(next_range) * 100;
                let mut cmd = json!({"op":"sampler","channel":id,"pitch_range":next_range});
                if sampler.pitch_cents.abs() > limit {
                    cmd["pitch_cents"] = json!(sampler.pitch_cents.clamp(-limit, limit));
                }
                self.fl_edit_later(cmd);
            }
        }

        for (col, caption) in [(0, "START"), (1, "LENGTH"), (2, "PITCH"), (3, "RANGE")] {
            p.text(
                pos2(cx(col), cap_y),
                Align2::CENTER_CENTER,
                caption,
                FontId::proportional(8.),
                CAPTION,
            );
        }
        (
            preview_start,
            preview_len.min(frames.saturating_sub(preview_start)),
        )
    }

    /// Drawn waveform well for a Sampler: mirrored peak bars, darkened
    /// trimmed-out regions outside `[start, start + length]`, vertical trim
    /// markers and reversed visual direction when `sampler.reverse` is true.
    fn sampler_waveform(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        c: &RackRow,
        sampler: &Sampler,
        start: u64,
        len: u64,
    ) {
        let rest = ui.available_rect_before_wrap();
        if rest.height() <= 24. {
            return;
        }
        let p = ui.painter().clone();
        p.block(rest, 3, WELL);
        p.outline(rest, 3, rgb(0x1b2024));
        self.pages
            .probe(&format!("sampler-wave-{}", c.id), rest.center());
        let bins = d
            .view
            .sampler_waves
            .get(&c.id)
            .filter(|w| !w.is_empty() && sampler.frames > 0);
        let Some(bins) = bins else {
            p.label(
                rest.center(),
                Align2::CENTER_CENTER,
                &match &c.sample {
                    Some(sample) => format!("{sample} · drop a WAV to replace it"),
                    None => "Drop a WAV here".to_owned(),
                },
                13.,
                CAPTION,
            );
            return;
        };

        let inner = rest.shrink2(vec2(3., 4.));
        let cy = inner.center().y;
        let half = (inner.height() / 2. - 1.).max(1.);
        p.rule(
            pos2(inner.left(), cy),
            pos2(inner.right(), cy),
            rgb(0x3a4247),
        );

        let frames = sampler.frames as f32;
        let f_start = (start as f32 / frames).clamp(0., 1.);
        let f_end = ((start.saturating_add(len)) as f32 / frames).clamp(f_start, 1.);
        let (vis_start, vis_end) = if sampler.reverse {
            (1.0 - f_end, 1.0 - f_start)
        } else {
            (f_start, f_end)
        };

        let cols = (inner.width().round() as usize).clamp(1, 512);
        let n = bins.len();
        let clipped = p.with_clip_rect(inner.intersect(ui.clip_rect()));
        for col in 0..cols {
            let u0 = col as f32 / cols as f32;
            let u1 = (col + 1) as f32 / cols as f32;
            let (s0, s1) = if sampler.reverse {
                (1.0 - u1, 1.0 - u0)
            } else {
                (u0, u1)
            };
            let b0 = ((s0 * n as f32).floor() as usize).min(n - 1);
            let b1 = ((s1 * n as f32).ceil() as usize).clamp(b0 + 1, n);
            let pk = bins[b0..b1]
                .iter()
                .copied()
                .fold(0.0f32, f32::max)
                .clamp(0.0, 1.0);
            let mid_u = (u0 + u1) * 0.5;
            let active = mid_u >= vis_start && mid_u <= vis_end;
            let color = if active { WAVE_ACTIVE } else { WAVE_TRIMMED };
            let x = inner.left() + mid_u * inner.width();
            let dy = (pk * half).max(0.5);
            clipped.line_segment(
                [pos2(x, cy - dy), pos2(x, cy + dy)],
                Stroke::new(1_f32, color),
            );
        }

        // Darken trimmed-out regions outside the active window.
        let x_start = inner.left() + vis_start * inner.width();
        let x_end = inner.left() + vis_end * inner.width();
        let shade_col = Color32::from_black_alpha(115);
        if vis_start > 0.001 {
            p.block(
                Rect::from_min_max(rest.min, pos2(x_start, rest.bottom())),
                0,
                shade_col,
            );
        }
        if vis_end < 0.999 {
            p.block(
                Rect::from_min_max(pos2(x_end, rest.top()), rest.max),
                0,
                shade_col,
            );
        }
        // Vertical start and end trim markers.
        for x in [x_start, x_end] {
            p.line_segment(
                [pos2(x, rest.top() + 1.), pos2(x, rest.bottom() - 1.)],
                Stroke::new(1.5_f32, ORANGE),
            );
        }

        // Compact active DSP badges in the bottom-right corner.
        let mut tags = vec![];
        if sampler.reverse {
            tags.push("REV");
        }
        if sampler.normalize {
            tags.push("NORM");
        }
        if sampler.swap_stereo {
            tags.push("SWAP");
        }
        if sampler.invert_phase {
            tags.push("POL");
        }
        if !tags.is_empty() {
            p.text(
                pos2(rest.right() - 6., rest.bottom() - 5.),
                Align2::RIGHT_BOTTOM,
                tags.join(" · "),
                FontId::proportional(9.5),
                ORANGE,
            );
        }
    }

    /// Compact Miscellaneous strip shared by both Samplers and instruments:
    /// Cut (`--` or `1..=99`), Cut by (`--` or `1..=99`), Cut itself button
    /// and channel Swing mix knob (`0..=100%`, default `100%`).
    fn misc_row(&mut self, ui: &mut Ui, d: &Pages, c: &RackRow) {
        let id = c.id.as_str();
        let width = ui.available_width();
        let (strip, _) = ui.allocate_exact_size(vec2(width, 32.), Sense::hover());
        let p = ui.painter().clone();
        p.block(strip, 3, BOX);
        let cy = strip.center().y;

        let mut x = strip.left() + 8.;
        p.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            "Cut",
            FontId::proportional(11.),
            CAPTION,
        );
        x += 24.;
        let cut_r = Rect::from_center_size(pos2(x + 17., cy), vec2(34., 20.));
        let cut_key = format!("channel-cut-{id}");
        let cut_live = Number::new("Cut group", f64::from(c.cut_self.unwrap_or(0)), 0.0..=99.0)
            .format(|v| match v.round() as u8 {
                0 => "--".into(),
                n => n.to_string(),
            })
            .parse(|t| match t.trim() {
                "" | "--" | "-" => Some(0.),
                t => t.parse().ok().filter(|v: &f64| v.is_finite()),
            })
            .probe(&cut_key)
            .show(ui, Id::new(("channel-cut", id)), cut_r);
        if let Some(h) = cut_live.hint {
            self.hint(h);
        }
        if cut_live.commit {
            let n = cut_live.value.round() as u8;
            let next = (n > 0).then_some(n);
            if next != c.cut_self {
                self.fl_edit(json!({"op":"channel","channel":id,"cut_self":next}));
            }
        }
        x = cut_r.right() + 8.;

        p.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            "By",
            FontId::proportional(11.),
            CAPTION,
        );
        x += 18.;
        let by_r = Rect::from_center_size(pos2(x + 17., cy), vec2(34., 20.));
        let by_key = format!("channel-cut-by-{id}");
        let by_live = Number::new("Cut by group", f64::from(c.cut_by.unwrap_or(0)), 0.0..=99.0)
            .format(|v| match v.round() as u8 {
                0 => "--".into(),
                n => n.to_string(),
            })
            .parse(|t| match t.trim() {
                "" | "--" | "-" => Some(0.),
                t => t.parse().ok().filter(|v: &f64| v.is_finite()),
            })
            .probe(&by_key)
            .show(ui, Id::new(("channel-cut-by", id)), by_r);
        if let Some(h) = by_live.hint {
            self.hint(h);
        }
        if by_live.commit {
            let n = by_live.value.round() as u8;
            let next = (n > 0).then_some(n);
            if next != c.cut_by {
                self.fl_edit(json!({"op":"channel","channel":id,"cut_by":next}));
            }
        }
        x = by_r.right() + 8.;

        let cut_itself_on = c.cut_self.is_some() && c.cut_self == c.cut_by;
        let btn_r = Rect::from_center_size(pos2(x + 32., cy), vec2(64., 20.));
        let btn = target(ui, btn_r, ("channel-cut-itself", id));
        self.pages
            .probe(&format!("channel-cut-itself-{id}"), btn_r.center());
        let bg = if cut_itself_on {
            rgb(0x415238)
        } else if btn.hovered() {
            rgb(0x464e54)
        } else {
            rgb(0x2a3034)
        };
        p.block(btn_r, 3, bg);
        p.outline(btn_r, 3, if cut_itself_on { GREEN } else { rgb(0x4a5258) });
        p.text(
            btn_r.center(),
            Align2::CENTER_CENTER,
            "Cut itself",
            FontId::proportional(11.),
            if cut_itself_on { LIT } else { INK },
        );
        if btn.hovered() {
            self.hint("Toggle Cut itself group for this channel");
        }
        if btn.clicked() {
            if cut_itself_on {
                self.fl_edit(json!({"op":"channel","channel":id,"cut_self":null,"cut_by":null}));
            } else {
                let g = rack::free_cut_group(d);
                self.fl_edit(json!({"op":"channel","channel":id,"cut_self":g,"cut_by":g}));
            }
        }

        // Swing mix knob anchored on the right of the strip.
        let swing_r = Rect::from_center_size(pos2(strip.right() - 18., cy), vec2(20., 20.));
        if swing_r.left() > btn_r.right() + 36. {
            p.text(
                pos2(swing_r.left() - 6., cy),
                Align2::RIGHT_CENTER,
                "Swing",
                FontId::proportional(11.),
                CAPTION,
            );
        }
        let swing_key = format!("channel-swing-{id}");
        let swing_live = Knob::level("Swing mix", c.swing_mix, 0.0..=1.0, 1.0)
            .probe(&swing_key)
            .show(ui, Id::new(("channel-swing", id)), swing_r);
        if let Some(h) = swing_live.hint {
            self.hint(h);
        }
        if swing_live.commit && (swing_live.value - c.swing_mix).abs() > 1e-9 {
            self.fl_edit(json!({"op":"channel","channel":id,"swing_mix":swing_live.value}));
        }
    }

    /// An instrument: its controls, the pinned ones first, then Sound
    /// source and controls… and Cut & Swing controls.
    fn instrument_body(&mut self, ui: &mut Ui, s: &Song, d: &Pages, c: &RackRow) {
        ScrollArea::vertical()
            .id_salt(("channel-controls", &c.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let sp = ui.spacing_mut();
                sp.item_spacing.y = 6.;
                sp.interact_size.y = 22.;
                self.instrument_panel(ui, d, &c.id);
                ui.add_space(8.);
                self.inspect_button(ui, s, &c.id);
                ui.add_space(8.);
                self.misc_row(ui, d, c);
            });
    }

    /// The instrument's parameters, as the earlier Controls page showed
    /// them: each pinned one, then More parameters. Pinning one changes no
    /// sound, and a drag of its value is one edit.
    fn instrument_panel(&mut self, ui: &mut Ui, d: &Pages, id: &str) {
        let spec = &d.score["instruments"][id];
        let panel = d.playlist.panels.get(id);
        let params = &philoop_music::playlist::instrument_controls(spec);
        if params.is_empty() {
            ui.label(RichText::new("This instrument has no controls.").color(CAPTION));
            return;
        }
        let mut settings = panel.cloned().unwrap_or_else(|| Panel {
            name: id.into(),
            pins: Default::default(),
        });
        if panel.is_some() {
            ui.strong(&settings.name);
        }
        for (key, v) in params {
            if panel.is_some_and(|p| p.pins.contains(key)) {
                self.param_row(ui, spec, &mut settings, id, key, v);
            }
        }
        // Without a tailored panel, every parameter shows at once, as a
        // plugin window shows its controls.
        let more = CollapsingHeader::new("More parameters")
            .id_salt(("more-parameters", id))
            .default_open(panel.is_none())
            .show(ui, |ui| {
                for (key, v) in params {
                    if panel.is_none_or(|p| !p.pins.contains(key)) {
                        self.param_row(ui, spec, &mut settings, id, key, v);
                    }
                }
            });
        self.pages
            .probe("more-parameters", more.header_response.rect.center());
        self.pages
            .probe(&format!("more-{id}"), more.header_response.rect.center());
    }

    fn param_row(
        &mut self,
        ui: &mut Ui,
        spec: &Value,
        settings: &mut Panel,
        id: &str,
        key: &str,
        value: &Value,
    ) {
        ui.horizontal_wrapped(|ui| {
            let mut pinned = settings.pins.contains(key);
            let pin = ui.checkbox(&mut pinned, "Pin");
            self.pages.probe(&format!("pin-{key}"), pin.rect.center());
            self.pages
                .probe(&format!("pin-{id}-{key}"), pin.rect.center());
            if pin.changed() {
                if pinned {
                    settings.pins.insert(key.into());
                } else {
                    settings.pins.remove(key);
                }
                self.fl_edit(json!({"op":"arrange","edits":[
                    {"path":["playlist","panels",id],"value":settings}
                ]}));
            }
            ui.label(key);
            let integral = key == "seed" || spec["op"] == "native";
            let next = if let Some(mut number) = value.as_u64().filter(|_| integral) {
                let response = ui.add(DragValue::new(&mut number));
                released(&response, number).map(Value::from)
            } else if let Some(mut number) = value.as_f64() {
                let mut control = DragValue::new(&mut number).speed(0.005);
                if let Some(c) = spec["spec"]["controls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|c| c["name"] == key)
                {
                    if let (Some(min), Some(max)) = (c["min"].as_f64(), c["max"].as_f64()) {
                        control = control.range(min..=max);
                    }
                }
                let response = ui.add(control);
                self.pages
                    .probe(&format!("param-{key}"), response.rect.center());
                self.pages
                    .probe(&format!("param-{id}-{key}"), response.rect.center());
                released(&response, number).map(Value::from)
            } else if key == "wave" && spec["op"] == "stock" {
                let mut next = None;
                for wave in ["sine", "triangle", "saw", "square", "noise"] {
                    if ui.selectable_label(value == wave, wave).clicked() {
                        next = Some(json!(wave))
                    }
                }
                next
            } else {
                ui.monospace(value.to_string());
                None
            };
            if let Some(new) = next.filter(|n| n != value) {
                let edit = if spec["params"].is_object() {
                    json!({"path":["instruments",id,"params",key],"value":new})
                } else {
                    json!({"path":["instruments",id,"params"],"value":{(key):new}})
                };
                self.fl_edit(json!({"op":"arrange","edits":[edit]}));
            }
        });
    }

    /// OPTIONS › Sound source and controls… for this channel: it selects
    /// the channel and its insert, waits for edits to save, then opens the
    /// sound's source. A click while it waits cancels it.
    fn inspect_button(&mut self, ui: &mut Ui, s: &Song, id: &str) {
        let queued = self.pages.inspecting();
        let can_read = !self.pending() && !self.reloading && !self.pages.needs_refresh;
        let inspect = ui
            .add_enabled(
                queued || self.pages.saves.active() || can_read,
                Button::new("Sound source and controls…").selected(queued),
            )
            .on_hover_text(if queued {
                "Waiting for the saved sound. Click again to cancel."
            } else if self.pages.saves.active() {
                "Open this sound after the pending edits are saved."
            } else {
                "Inspect the saved instrument and effects."
            });
        self.pages.probe("inspect-sound", inspect.rect.center());
        if inspect.clicked() {
            if queued {
                self.cancel_inspection();
            } else {
                self.select_channel(id);
                self.inspect_sound(s);
            }
        }
    }

    /// The Graph tab: the channel's signal flow through its insert to
    /// Master, as the earlier Graph page drew it, and each effect's patch
    /// with its controls.
    fn graph_tab(&mut self, ui: &mut Ui, s: &Song, d: &Pages, c: &RackRow) {
        let key = c.insert.as_str();
        let master = key == "backing";
        let row = &d.score["tracks"][key];
        let effects = names(row, "effects");
        let named = |id: &str| {
            d.view
                .rack
                .iter()
                .find(|r| r.id == id)
                .map_or(id.to_owned(), |r| r.name.clone())
        };
        let mut sources: Vec<(String, String)> = names(row, "instruments")
            .into_iter()
            .map(|id| {
                let op = d.score["instruments"][&id]["op"]
                    .as_str()
                    .unwrap_or("Instrument");
                (named(&id), op.to_owned())
            })
            .collect();
        sources.extend(
            d.playlist
                .samplers
                .iter()
                .filter(|(_, sampler)| sampler.track == key)
                .map(|(id, _)| (named(id), "Sampler".to_owned())),
        );
        let strip = s.tracks.iter().find(|t| t.id == key);
        sources.extend(
            strip
                .into_iter()
                .flat_map(|t| &t.clips)
                .map(|clip| (clip.name.clone(), "Audio clip".to_owned())),
        );
        let mut search = self.fl.channels.search.remove(&c.id).unwrap_or_default();
        ui.add(
            TextEdit::singleline(&mut search)
                .hint_text("Find a node…")
                .desired_width(160.),
        );
        ScrollArea::both()
            .id_salt(("channel-graph", &c.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let columns = 1 + effects.len() + if master { 1 } else { 2 };
                let height = sources.len().max(1) as f32 * 68. + 16.;
                let (r, _) = ui.allocate_exact_size(
                    vec2((columns as f32 * 168.).max(ui.available_width()), height),
                    Sense::hover(),
                );
                let p = ui.painter().clone();
                let block = |col: usize, y: f32| {
                    rect(r.left() + col as f32 * 168. + 2., y - 28., 141., 56.)
                };
                let middle = r.center().y;
                let link = |a: Rect, b: Rect| {
                    p.line_segment(
                        [a.right_center(), b.left_center()],
                        Stroke::new(1.6_f32, COLORS[2]),
                    );
                    p.circle_filled(a.right_center(), 3., WHITE);
                    p.circle_filled(b.left_center(), 3., COLORS[2]);
                };
                for (i, (name, op)) in sources.iter().enumerate() {
                    let r = block(0, r.top() + 39. + 68. * i as f32);
                    node_block(&p, r, name, op, COLORS[0]);
                    link(r, block(1, middle));
                }
                for (i, id) in effects.iter().enumerate() {
                    let r = block(i + 1, middle);
                    let op = d.score["effects"][id]["op"].as_str().unwrap_or("Effect");
                    node_block(&p, r, id, op, COLORS[1]);
                    link(r, block(i + 2, middle));
                }
                let gain = strip.map_or(1., |t| t.gain);
                let fader = block(columns - if master { 1 } else { 2 }, middle);
                node_block(&p, fader, &insert_name(d, key), &db(gain), COLORS[2]);
                if !master {
                    link(fader, block(columns - 1, middle));
                    node_block(
                        &p,
                        block(columns - 1, middle),
                        "Master",
                        "Stereo out",
                        WHITE,
                    );
                }
                for id in &effects {
                    if let Some(nodes) = d.score["effects"][id]["graph"]["nodes"].as_object() {
                        CollapsingHeader::new(format!("{}  /  {id}", insert_name(d, key)))
                            .id_salt(("channel-patch", &c.id, id))
                            .default_open(true)
                            .show(ui, |ui| self.patch_group(ui, d, id, nodes, "", &search));
                    }
                }
            });
        self.fl.channels.search.insert(c.id.clone(), search);
    }

    /// A patch's nodes, grouped by their path: each control's value, each
    /// shaper's curve and each input's source.
    fn patch_group(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        id: &str,
        nodes: &serde_json::Map<String, Value>,
        prefix: &str,
        search: &str,
    ) {
        let mut groups = std::collections::BTreeSet::new();
        for (key, node) in nodes {
            let Some(rest) = key.strip_prefix(prefix) else {
                continue;
            };
            if let Some((part, _)) = rest.split_once('/') {
                groups.insert(part);
                continue;
            }
            if !format!("{key} {node}")
                .to_lowercase()
                .contains(&search.to_lowercase())
            {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{rest} · {}", node["op"].as_str().unwrap_or("")));
                if node["op"] == "control" {
                    let mut value = node["value"].as_f64().unwrap_or_default();
                    let response = ui.add(DragValue::new(&mut value).speed(0.01));
                    self.pages
                        .probe(&format!("node-{id}-{key}"), response.rect.center());
                    if let Some(value) = released(&response, value) {
                        self.fl_edit(json!({"op":"arrange","edits":[
                            {"path":["effects",id,"graph","nodes",key,"value"],"value":value}
                        ]}));
                    }
                }
                if matches!(node["op"].as_str(), Some("tanh" | "sin" | "abs")) {
                    for op in ["tanh", "sin", "abs"] {
                        if ui.selectable_label(node["op"] == op, op).clicked() && node["op"] != op {
                            let mut graph = d.score["effects"][id]["graph"].clone();
                            graph["nodes"][key]["op"] = json!(op);
                            self.fl_edit(json!({"op":"edit_patch","id":id,"graph":graph}));
                        }
                    }
                }
                for (pin, value) in node.as_object().into_iter().flatten() {
                    let Some(input) = value
                        .as_str()
                        .filter(|v| pin != "op" && nodes.contains_key(*v))
                    else {
                        continue;
                    };
                    ui.label(RichText::new(format!("{pin} ←")).color(CAPTION));
                    ComboBox::from_id_salt((id, key, pin))
                        .selected_text(input)
                        .show_ui(ui, |ui| {
                            for option in nodes.keys().filter(|n| *n != key) {
                                if ui.selectable_label(option == input, option).clicked()
                                    && option != input
                                {
                                    let mut graph = d.score["effects"][id]["graph"].clone();
                                    graph["nodes"][key][pin] = json!(option);
                                    self.fl_edit(json!({"op":"edit_patch","id":id,"graph":graph}));
                                }
                            }
                        });
                }
            });
        }
        for part in groups {
            let path = format!("{prefix}{part}/");
            CollapsingHeader::new(part)
                .id_salt((id, &path))
                .show(ui, |ui| self.patch_group(ui, d, id, nodes, &path, search));
        }
    }

    /// WAVs dropped on a Sampler's window: the first becomes its sample.
    pub(super) fn channel_drop(&mut self, _s: &Song, d: &Pages, id: &str, files: Vec<PathBuf>) {
        let sampler = d.view.rack.iter().any(|c| c.id == id && c.sampler);
        if let (true, Some(file)) = (sampler, files.into_iter().next()) {
            self.fl_edit_later(json!({"op":"load_sample","channel":id,"file":file}));
        }
    }
}
