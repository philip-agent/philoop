//! Rehearse track instruments with Manual output and synthetic WAVs.
use super::pages::{self, at, click, motion, saved, settle, token};
use super::*;
use crate::windows::Win;

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

fn row<'a>(d: &'a Desktop, id: &str) -> &'a philoop::TrackView {
    data(d).view.tracks.iter().find(|c| c.id == id).unwrap()
}

fn open_window(d: &mut Desktop, id: &str) {
    d.app.open_window(Win::Instrument(id.into()));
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
fn a_sampler_takes_a_dropped_sample_and_undo_restores_its_instrument() {
    let mut d = super::untitled::launch();
    open_window(&mut d, "sampler");
    let shown = texts(&mut d);
    for expected in ["Sampler", "File", "(none)"] {
        assert!(
            shown.iter().any(|t| t == expected),
            "{expected} in {shown:?}"
        );
    }
    for removed in ["ON", "PAN", "VOL", "TRACK"] {
        assert!(
            !shown.iter().any(|t| t == removed),
            "{removed} in {shown:?}"
        );
    }
    let mut d = pages::open();
    let hat = Win::Instrument("hat".into());
    open_window(&mut d, "hat");
    let before = data(&d).score.clone();
    let original = super::mixer::hear(&mut d);
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Hat"), "{shown:?}");
    // A WAV dropped on it becomes the Sampler's sample.
    let wav_path = d.dir.path().join("Ride.wav");
    let ride = philoop::listen::wav(44_100, &[[0.25, -0.25]; 2205], false).unwrap();
    std::fs::write(&wav_path, ride).unwrap();
    let r = d.app.fl.windows.rect(&hat).unwrap();
    let t = token(&d);
    d.files(Some(r.center()), &[wav_path], true);
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.song.as_ref().unwrap().token != t
            && sample_of(a) == Some("Ride".into())
    });
    let sampler = &data(&d).playlist.samplers["hat"];
    assert_eq!((sampler.rate, sampler.frames), (Some(44_100), 2205));
    assert_ne!(super::mixer::hear(&mut d), original);
    // One edit, which Undo takes back.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(sample_of(&d.app).as_deref(), Some("Hat"));
    assert_eq!(data(&d).score, before);
    compare(&super::mixer::hear(&mut d), &original);
}

fn sample_of(a: &Studio) -> Option<String> {
    let d = a.song.as_ref().unwrap().pages.as_ref().unwrap();
    d.view
        .tracks
        .iter()
        .find(|c| c.id == "hat")?
        .instrument
        .as_ref()?
        .sample
        .clone()
}

#[test]
fn a_samplers_window_loads_a_sample_and_shows_its_length() {
    let mut d = pages::open();
    open_window(&mut d, "kick");
    let shown = texts(&mut d);
    for text in [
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
    assert_eq!(
        row(&d, "kick")
            .instrument
            .as_ref()
            .unwrap()
            .sample
            .as_deref(),
        Some("Clap")
    );
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Length 0.250 s · 12000 frames"));
    super::mixer::hear(&mut d);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(
        row(&d, "kick")
            .instrument
            .as_ref()
            .unwrap()
            .sample
            .as_deref(),
        Some("Kick")
    );
}

#[test]
fn sampler_waveform_dsp_toggles_trim_pitch_and_cut_itself() {
    let mut d = pages::open();
    open_window(&mut d, "kick");
    let before = data(&d).score.clone();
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
    click(&mut d, "instrument-cut-itself-kick");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "kick").cut_self, row(&d, "kick").cut_by),
        (Some(1), Some(1))
    );
    let t = token(&d);
    click(&mut d, "instrument-cut-itself-kick");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "kick").cut_self, row(&d, "kick").cut_by),
        (None, None)
    );
    let t = token(&d);
    drag(&mut d, "instrument-swing-kick", vec2(0., 40.));
    settle(&mut d, &t);
    assert!(row(&d, "kick").swing_mix < 1.);
    super::mixer::hear(&mut d);
    for _ in 0..12 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }
    assert_eq!(data(&d).score, before);
}

#[test]
fn film_the_instrument_windows() {
    // Two Samplers' windows side by side, Kick's and Keys', for review with
    // PHILOOP_TRACE_DIR.
    let mut d = pages::open();
    open_window(&mut d, "kick");
    open_window(&mut d, "keys");
    let r = d
        .app
        .fl
        .windows
        .rect(&Win::Instrument("keys".into()))
        .unwrap();
    let bar = pos2(r.center().x, r.top() + 13.);
    d.motion(bar);
    d.button(bar, true);
    d.motion(bar - vec2(20., 0.));
    d.motion(bar - vec2(320., 18.));
    d.button(bar - vec2(320., 18.), false);
    d.frame(vec![Input::PointerGone]);
    d.frame(vec![]);
    let moved = d
        .app
        .fl
        .windows
        .rect(&Win::Instrument("keys".into()))
        .unwrap();
    assert!(moved.left() < r.left() - 250., "{moved:?}");
    motion::Film("fl-instrument", 0).snap(&mut d, "");
}

#[test]
fn dropping_sample_preserves_sampler_settings_and_non_samples_are_refused_cleanly() {
    let mut d = pages::open();
    open_window(&mut d, "kick");

    // Configure Sampler settings on kick before dropping a replacement sample.
    let t = token(&d);
    click(&mut d, "sampler-reverse-kick");
    settle(&mut d, &t);
    let t = token(&d);
    click(&mut d, "sampler-swap-kick");
    settle(&mut d, &t);
    let t = token(&d);
    click(&mut d, "sampler-invert-kick");
    settle(&mut d, &t);
    let t = token(&d);
    drag(&mut d, "sampler-pitch-kick", vec2(0., -50.));
    settle(&mut d, &t);
    let before = data(&d).playlist.samplers["kick"].clone();
    assert!(before.reverse && before.swap_stereo && before.invert_phase);
    assert!(before.pitch_cents > 50);

    // Dropping a WAV onto the Sampler's Instrument window must preserve its settings.
    let ride = d.dir.path().join("Ride.wav");
    wav(&ride, 12000);
    let target = d
        .app
        .fl
        .windows
        .rect(&Win::Instrument("kick".into()))
        .unwrap()
        .center();
    let t = token(&d);
    d.files(Some(target), std::slice::from_ref(&ride), true);
    settle(&mut d, &t);
    let after = data(&d).playlist.samplers["kick"].clone();
    assert_eq!(after.take.as_deref(), Some("Ride"), "{after:?}");
    assert_eq!(
        (
            after.reverse,
            after.swap_stereo,
            after.invert_phase,
            after.pitch_cents
        ),
        (
            before.reverse,
            before.swap_stereo,
            before.invert_phase,
            before.pitch_cents
        ),
        "dropping a WAV on a Sampler window must preserve Sampler settings"
    );

    // Undo restores Kick and all Sampler settings.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.samplers["kick"], before);

    // Dropping a non-audio file (e.g. .txt) onto the Instrument window must be
    // refused cleanly without queueing a doomed edit or triggering unconfirmed edits.
    let note_file = d.dir.path().join("notes.txt");
    std::fs::write(&note_file, "not audio").unwrap();
    let t = token(&d);
    d.files(Some(target), &[note_file], true);
    saved(&mut d);
    assert_eq!(token(&d), t);
    assert!(
        d.app.unconfirmed.is_empty(),
        "non-audio drop must not populate unconfirmed: {:?}",
        d.app.unconfirmed
    );
    assert!(
        d.app.pages.failed.is_empty(),
        "non-audio drop must not fail pages: {}",
        d.app.pages.failed
    );
    assert!(matches!(d.app.dialog, Dialog::None));
}
