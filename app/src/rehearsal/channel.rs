//! The channel settings windows' rehearsals: a Sampler's sample, Load…
//! and drops, the top row's light, knobs and mixer track, and the
//! Sampler's switches, knobs and waveform. An instrument's window and its
//! tests return with the first new instrument type.
use super::pages::{self, at, click, motion, saved, settle, token};
use super::rack::texts;
use super::*;
use crate::windows::Win;

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

fn row<'a>(d: &'a Desktop, id: &str) -> &'a philoop::RackRow {
    data(d).view.rack.iter().find(|c| c.id == id).unwrap()
}

fn open_window(d: &mut Desktop, id: &str) {
    d.app.open_window(Win::Channel(id.into()));
    for _ in 0..3 {
        d.frame(vec![]);
    }
}

fn drag(d: &mut Desktop, key: &str, by: Vec2) {
    d.frame(vec![]);
    let from = at(d, key);
    d.motion(from);
    d.button(from, true);
    d.motion(from + by);
    d.button(from + by, false);
    d.frame(vec![]);
    d.check();
}

/// A short stereo WAV at the song's rate.
fn wav(path: &std::path::Path, frames: usize) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[0.5, 0.5]; frames], false).unwrap(),
    )
    .unwrap();
}

#[test]
fn a_samplers_window_names_its_insert_and_takes_a_dropped_sample() {
    let mut d = super::untitled::launch();
    // FL Studio's empty project's Sampler, as FL titles it.
    open_window(&mut d, "sampler");
    let shown = texts(&mut d);
    for text in [
        "Sampler (Master)",
        "File",
        "(none)",
        "ON",
        "PAN",
        "VOL",
        "TRACK",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    let mut d = pages::open();
    let hat = Win::Channel("hat".into());
    open_window(&mut d, "hat");
    // The fixture song names each insert after its channel.
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Hat (Hat)"), "{shown:?}");
    // A WAV dropped on it becomes the Sampler's sample.
    let wav_path = d.dir.path().join("Ride.wav");
    wav(&wav_path, 2400);
    let r = d.app.fl.windows.rect(&hat).unwrap();
    let t = token(&d);
    d.files(Some(r.center()), &[wav_path], true);
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.song.as_ref().unwrap().token != t
            && sample_of(a) == Some("Ride".into())
    });
    // One edit, which Undo takes back.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(sample_of(&d.app).as_deref(), Some("Hat"));
}

fn sample_of(a: &Studio) -> Option<String> {
    let d = a.song.as_ref().unwrap().pages.as_ref().unwrap();
    d.view
        .rack
        .iter()
        .find(|c| c.id == "hat")
        .unwrap()
        .sample
        .clone()
}

#[test]
fn a_samplers_window_loads_a_sample_and_shows_its_length() {
    let mut d = pages::open();
    open_window(&mut d, "kick");
    let shown = texts(&mut d);
    for text in [
        "Kick (Kick)",
        "Kick",
        "Length 0.400 s · 19200 frames",
        "C5 plays the sample at its own pitch.",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    // Load… asks for a WAV, here the test's, as one edit.
    let clap = d.dir.path().join("Clap.wav");
    wav(&clap, 12000);
    d.app.probes.wav_path = Some(clap);
    let t = token(&d);
    click(&mut d, "load-sample-kick");
    settle(&mut d, &t);
    saved(&mut d);
    assert_eq!(row(&d, "kick").sample.as_deref(), Some("Clap"));
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Length 0.250 s · 12000 frames"));
    // Its notes now play the clap, as a fresh render does.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").sample.as_deref(), Some("Kick"));
}

#[test]
fn the_top_row_mutes_rides_and_routes_like_the_rack() {
    use philoop_music::mixer::{
        default_channel_volume, fl_volume_gain, DEFAULT_CHANNEL_VOLUME_NORM,
    };
    let mut d = pages::open();
    open_window(&mut d, "snare");
    // The ON light mutes, as one edit.
    let t = token(&d);
    click(&mut d, "channel-light-snare");
    settle(&mut d, &t);
    assert!(row(&d, "snare").mute);
    // The volume knob rides live along FL's volume taper and saves on release.
    let t = token(&d);
    let knob = at(&d, "channel-volume-snare");
    d.motion(knob);
    d.button(knob, true);
    d.motion(knob + vec2(0., 20.));
    d.motion(knob + vec2(0., 40.));
    assert_eq!(token(&d), t);
    d.button(knob + vec2(0., 40.), false);
    settle(&mut d, &t);
    let expected = fl_volume_gain(DEFAULT_CHANNEL_VOLUME_NORM - 40. / 200.);
    assert!(
        (row(&d, "snare").volume - expected).abs() < 0.01,
        "{} vs {expected}",
        row(&d, "snare").volume
    );
    // TRACK drags to an insert, and the title follows it.
    let t = token(&d);
    let track = at(&d, "channel-track-snare") - vec2(8., 0.);
    d.motion(track);
    d.button(track, true);
    d.motion(track - vec2(0., 4.));
    d.motion(track - vec2(0., 12.));
    d.button(track - vec2(0., 12.), false);
    settle(&mut d, &t);
    assert_eq!(row(&d, "snare").insert, "5");
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Snare (Pad)"), "{shown:?}");
    for _ in 0..3 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }
    let snare = row(&d, "snare");
    assert_eq!((snare.mute, snare.insert.as_str()), (false, "2"));
    assert!((snare.volume - default_channel_volume()).abs() < 1e-9);
}

#[test]
fn sampler_waveform_dsp_toggles_trim_pitch_and_cut_itself() {
    let mut d = pages::open();
    open_window(&mut d, "kick");
    assert!(data(&d)
        .view
        .sampler_waves
        .get("kick")
        .is_some_and(|w| !w.is_empty()));
    let wave_center = at(&d, "sampler-wave-kick");
    let wave_balance = |d: &mut Desktop| -> (usize, f32, f32) {
        let mut count = 0usize;
        let (mut left_sum, mut right_sum) = (0.0f32, 0.0f32);
        let mut visit = |shape: &Shape| {
            if let Shape::LineSegment {
                points: [a, b],
                stroke,
            } = shape
            {
                if stroke.color == rgb(0xa8d4e6) && (a.x - b.x).abs() < 0.5 {
                    let h = (b.y - a.y).abs();
                    count += 1;
                    if a.x < wave_center.x {
                        left_sum += h;
                    } else {
                        right_sum += h;
                    }
                }
            }
        };
        for clipped in &d.frame_output(vec![], false).shapes {
            if let Shape::Vec(items) = &clipped.shape {
                for item in items {
                    visit(item);
                }
            } else {
                visit(&clipped.shape);
            }
        }
        (count, left_sum, right_sum)
    };
    // Kick's transient sits at the start, so forward waveform is taller on the left.
    let (bars, left_h, right_h) = wave_balance(&mut d);
    assert!(bars >= 50, "expected drawn waveform bars, got {bars}");
    assert!(left_h > right_h * 1.5, "forward {left_h} vs {right_h}");
    // Reverse flips both Sampler state and the drawn waveform direction.
    let t = token(&d);
    click(&mut d, "sampler-reverse-kick");
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].reverse);
    let shown = texts(&mut d);
    assert!(shown.iter().any(|s| s.contains("REV")), "{shown:?}");
    let (_, rev_left, rev_right) = wave_balance(&mut d);
    assert!(
        rev_right > rev_left * 1.5,
        "reversed {rev_left} vs {rev_right}"
    );
    // Normalize, Swap stereo and Reverse polarity each persist via `sampler`.
    let t = token(&d);
    click(&mut d, "sampler-normalize-kick");
    settle(&mut d, &t);
    let s = &data(&d).playlist.samplers["kick"];
    assert!(s.normalize && s.normalize_gain > 1.1, "{s:?}");
    let t = token(&d);
    click(&mut d, "sampler-swap-kick");
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].swap_stereo);
    let t = token(&d);
    click(&mut d, "sampler-invert-kick");
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].invert_phase);
    // Start offset and Length trim knobs commit on release; right-click resets Length.
    let t = token(&d);
    drag(&mut d, "sampler-start-kick", vec2(0., -50.));
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].start > 4000);
    let t = token(&d);
    drag(&mut d, "sampler-length-kick", vec2(0., 50.));
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].length.is_some());
    let len_pos = at(&d, "sampler-length-kick");
    let t = token(&d);
    d.motion(len_pos);
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(len_pos),
            Input::PointerButton {
                pos: len_pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.samplers["kick"].length, None);
    // Pitch knob shifts cents within the Pitch range; Range selector adjusts semitones.
    let t = token(&d);
    drag(&mut d, "sampler-pitch-kick", vec2(0., -50.));
    settle(&mut d, &t);
    let cents = data(&d).playlist.samplers["kick"].pitch_cents;
    assert!((90..=110).contains(&cents), "pitch_cents={cents}");
    let range_pos = at(&d, "sampler-pitch-range-kick") - vec2(8., 0.);
    let t = token(&d);
    d.motion(range_pos);
    d.button(range_pos, true);
    d.motion(range_pos - vec2(0., 4.));
    d.motion(range_pos - vec2(0., 8.));
    d.button(range_pos - vec2(0., 8.), false);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.samplers["kick"].pitch_range, 4);
    // Cut itself assigns a free cut group and toggles back off.
    let t = token(&d);
    click(&mut d, "channel-cut-itself-kick");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "kick").cut_self, row(&d, "kick").cut_by),
        (Some(1), Some(1))
    );
    let t = token(&d);
    click(&mut d, "channel-cut-itself-kick");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "kick").cut_self, row(&d, "kick").cut_by),
        (None, None)
    );
    // Shift+click on ON light locks mute state.
    let light = at(&d, "channel-light-kick");
    let t = token(&d);
    d.app.probes.modifiers = Modifiers::SHIFT;
    d.motion(light);
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(light),
            Input::PointerButton {
                pos: light,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::SHIFT,
            },
        ]);
    }
    d.app.probes.modifiers = Modifiers::NONE;
    settle(&mut d, &t);
    assert!(row(&d, "kick").locked);
    // Ctrl+L while Channel settings is focused routes the channel to the current Mixer insert.
    d.app.select_insert("11");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").insert, "11");
}

#[test]
fn film_the_channel_windows() {
    // Two Samplers' windows side by side, Kick's and Keys', for review with
    // PHILOOP_TRACE_DIR.
    let mut d = pages::open();
    d.app.select_pattern("pocket");
    open_window(&mut d, "kick");
    open_window(&mut d, "keys");
    let r = d.app.fl.windows.rect(&Win::Channel("keys".into())).unwrap();
    let bar = pos2(r.center().x, r.top() + 13.);
    d.motion(bar);
    d.button(bar, true);
    d.motion(bar + vec2(20., 0.));
    d.motion(bar + vec2(420., -18.));
    d.button(bar + vec2(420., -18.), false);
    d.frame(vec![Input::PointerGone]);
    d.frame(vec![]);
    let moved = d.app.fl.windows.rect(&Win::Channel("keys".into())).unwrap();
    assert!(moved.left() > r.left() + 300., "{moved:?}");
    motion::Film("fl-channel", 0).snap(&mut d, "");
}
