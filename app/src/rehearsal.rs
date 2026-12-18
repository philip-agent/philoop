//! Drive the same egui input, private authoring bridge and native session as
//! the desktop. No window or device. Use independent Philoop readers and writers.
use super::*;
use eframe::egui::Event as Input;
use philoop_music::{Output, Session};
use std::{
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub struct Probes {
    pub note: Pos2,
    pub clip: Pos2,
    pub field: Rect,
    pub fader: Rect,
    pub pan: Rect,
    pub import: Pos2,
    pub headphones: Pos2,
    pub imported_clip: Pos2,
    pub wav_path: Option<PathBuf>,
    pub queues: Vec<Duration>,
    pub saved: Option<(Instant, Instant)>,
    /// Modifier keys held during the following frames.
    pub modifiers: Modifiers,
}
impl Default for Probes {
    fn default() -> Self {
        Self {
            note: Pos2::ZERO,
            clip: Pos2::ZERO,
            field: Rect::NOTHING,
            fader: Rect::NOTHING,
            pan: Rect::NOTHING,
            import: Pos2::ZERO,
            headphones: Pos2::ZERO,
            imported_clip: Pos2::ZERO,
            wav_path: None,
            queues: vec![],
            saved: None,
            modifiers: Modifiers::NONE,
        }
    }
}
struct Desktop {
    app: Studio,
    dir: TempDir,
}
mod fixtures;
impl Desktop {
    fn open(mode: &str, output: Output) -> Self {
        Self::open_in(mode, output, tempfile::tempdir().unwrap())
    }
    fn open_in(mode: &str, output: Output, dir: TempDir) -> Self {
        assert_ne!(output, Output::Device);
        fixtures::create(dir.path(), mode).unwrap();
        let ctx = Context::default();
        let app = Studio::start(
            &ctx,
            json!({"op":"open","path":dir.path().join("test.sqlite")}),
            output,
        )
        .unwrap();
        let mut d = Self { app, dir };
        d.wait(|app| app.control.is_some());
        d.inspect(|_| ());
        d.frame(vec![]);
        d.check();
        d
    }
    fn check(&self) {
        if let Dialog::Error(ref message) = self.app.dialog {
            panic!("{message}")
        }
    }
    fn frame(&mut self, events: Vec<Input>) {
        self.draw_frame(events, false);
    }
    fn draw_frame(&mut self, events: Vec<Input>, close: bool) -> bool {
        self.frame_output(events, close).viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, ViewportCommand::CancelClose))
    }
    /// Drop a file from the desktop at a point, as a window system would.
    fn drop_file(&mut self, pos: Pos2, path: PathBuf) {
        self.motion(pos);
        let ctx = self.app.ctx.clone();
        let mut raw = RawInput {
            screen_rect: Some(rect(0., 0., 1536., 960.)),
            events: vec![Input::PointerMoved(pos)],
            dropped_files: vec![DroppedFile {
                path: Some(path),
                ..Default::default()
            }],
            ..Default::default()
        };
        eframe::App::raw_input_hook(&mut self.app, &ctx, &mut raw);
        let _ = ctx.run(raw, |ctx| self.app.draw(ctx));
        self.check();
    }
    fn frame_output(&mut self, events: Vec<Input>, close: bool) -> FullOutput {
        let ctx = self.app.ctx.clone();
        let mut raw = RawInput {
            screen_rect: Some(rect(0., 0., 1536., 960.)),
            events,
            modifiers: self.app.probes.modifiers,
            ..Default::default()
        };
        if close {
            raw.viewports
                .entry(raw.viewport_id)
                .or_default()
                .events
                .push(ViewportEvent::Close);
        }
        eframe::App::raw_input_hook(&mut self.app, &ctx, &mut raw);
        ctx.run(raw, |ctx| self.app.draw(ctx))
    }
    fn wait(&mut self, ready: impl Fn(&Studio) -> bool) {
        let start = Instant::now();
        while !ready(&self.app) {
            self.frame(vec![]);
            self.check();
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "timeout: {}",
                self.app.status
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn inspect<R: Send + 'static>(&self, f: impl FnOnce(&mut Session) -> R + Send + 'static) -> R {
        self.app.control.as_ref().unwrap().inspect(f)
    }
    fn status(&self) -> Value {
        self.inspect(|s| s.status())
    }
    fn pull(&mut self, n: usize) -> Vec<[f32; 2]> {
        let data = self.inspect(move |s| s.pull(n));
        self.app.receive();
        self.check();
        data.unwrap()
    }
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(
            [true, false]
                .map(|pressed| Input::Key {
                    key,
                    pressed,
                    physical_key: None,
                    modifiers,
                    repeat: false,
                })
                .to_vec(),
        )
    }
    fn space(&mut self) {
        self.key(Key::Space, Modifiers::NONE)
    }
    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Input::PointerMoved(pos),
            Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn motion(&mut self, pos: Pos2) {
        self.frame(vec![Input::PointerMoved(pos)])
    }
    fn level(&self, x: f32) -> Pos2 {
        self.app.probes.fader.lerp_inside(vec2(x, 0.5))
    }
    fn shift(&self, from: Pos2, frames: f32) -> Pos2 {
        from + vec2(self.app.probes.field.width() * frames / 96000., 0.)
    }
    fn peer(&mut self, track: &str, gain: &str) {
        let token = self.app.song.as_ref().unwrap().token.clone();
        fixtures::gain(self.dir.path(), track, gain);
        let observed = Instant::now();
        self.wait(|a| a.song.as_ref().unwrap().token != token);
        eprintln!(
            "Peer save notification to updated editor {:?}",
            observed.elapsed()
        );
    }
    fn saved(&mut self) {
        self.wait(|a| !a.pending());
        self.check();
    }
    fn reference(&self) -> Vec<[f32; 2]> {
        let path = self.dir.path().join("test.sqlite");
        let v = philoop::snapshot(&path, None).unwrap();
        self.render(v["frames"].as_u64().unwrap())
    }
    /// Export through the dialog, with `path` in place of the file picker.
    fn export_wav(&mut self, path: PathBuf) {
        self.app.probes.wav_path = Some(path);
        self.key(Key::E, Modifiers::COMMAND);
        self.frame(vec![]);
        let at = self.app.pages.probes["export-wav"];
        self.motion(at);
        self.button(at, true);
        self.button(at, false);
    }
    /// `frames` of a range played on repeat by a separate Manual session,
    /// starting with the song's history as the desktop does. Like FL
    /// Studio, each pass carries the echoes of the one before.
    fn looped(&self, range: [u64; 2], frames: usize) -> Vec<[f32; 2]> {
        let path = &self.app.song.as_ref().unwrap().workspace;
        let mut s =
            Session::open_native(path, "reference", philoop_music::Stop::default()).unwrap();
        s.prepare(128, Output::Manual, philoop::starter::registry())
            .unwrap();
        let v = s.status();
        s.command(json!({"op":"play","context":true,"epoch":v["epoch"],"version":v["version"],"expected":v["token"],"visits":[range],"repeat":true}))
            .unwrap();
        s.pull(frames).unwrap()
    }
    /// Play 40 passes of a loop this long, until the echoes of earlier
    /// passes have settled and each pass sounds the same as the next.
    fn settle_loop(&mut self, len: usize) {
        self.pull(len * 40);
    }
    /// A fresh render from zero, which can run past the end of the song.
    fn render(&self, stop: u64) -> Vec<[f32; 2]> {
        let path = self.dir.path().join("test.sqlite");
        let v = philoop::snapshot(&path, None).unwrap();
        philoop_music::render(
            &path,
            v["token"].as_str().unwrap(),
            0,
            stop,
            philoop::starter::registry(),
        )
        .unwrap()
    }
}
fn compare(actual: &[[f32; 2]], reference: &[[f32; 2]]) {
    assert_eq!(actual.len(), reference.len());
    let mut peak = 0f32;
    for (i, (a, b)) in actual.iter().zip(reference).enumerate() {
        let error = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
        assert!(error <= 2e-6, "frame {i}: {a:?} expected {b:?}");
        peak = peak.max(error);
    }
    eprintln!("{} frames, maximum absolute error {peak}", actual.len());
}

#[test]
fn night_bloom_all_voices_and_taps_match_score() {
    let mut d = Desktop::open("demo", Output::Manual);
    let root = d.dir.path();
    let path = root.join("test.sqlite");
    let old = philoop::snapshot(&path, None).unwrap();
    let expected = d.reference();
    // Night Bloom reference audio, before moving the voices
    // into Philoop. Check the echo taps, later sections and final release
    // independently of today's template, registry and render path.
    assert_eq!(expected.len(), 1_706_667);
    assert_eq!(
        old["score"]["notes"]["n133"],
        json!({
            "instrument":"04","pitch":72,"velocity":55,"span":[{"beat":34.5},{"beat":34.82}]
        })
    );
    assert_eq!(
        old["score"]["notes"]["n235"],
        json!({
            "instrument":"01","pitch":72,"velocity":84,"span":[{"beat":61.5},{"beat":63.5}]
        })
    );
    for (frame, sample) in [
        (777, [0.04261041, 0.04201905]),
        (20_004, [-0.04062312, -0.03319357]),
        (40_004, [-0.05737282, -0.06064672]),
        (60_004, [-0.06705946, -0.07121374]),
        (80_004, [0.04534424, 0.0350526]),
        (107_318, [0.1413176, 0.1586974]),
        (430_123, [0.05266069, 0.07428564]),
        (621_221, [0.1172139, 0.1696147]),
        (867_777, [0.09822389, 0.0818069]),
        (1_003_000, [-0.07002458, -0.1182335]),
        (1_399_222, [0.05604398, 0.06204756]),
        (1_654_777, [0.03123896, 0.03129603]),
        (1_699_890, [-0.00674203, -0.01108743]),
    ] {
        compare(&expected[frame..=frame], &[sample]);
    }
    d.space();
    compare(&d.pull(expected.len()), &expected);
    for (file, pin) in old["files"].as_object().unwrap() {
        assert_eq!(philoop::hash(&d.dir.path().join(file)).unwrap(), *pin);
    }
    let new = d.dir.path().join("new.sqlite");
    let mut desk = philoop::Desk::default();
    let native = desk
        .request(
            &json!({"op":"new","playlist":false,"path":new,"demo":true}),
            false,
        )
        .unwrap();
    for kind in ["notes", "tracks", "regions", "clips", "tempo"] {
        assert_eq!(native["score"][kind], old["score"][kind], "{kind}");
    }
    let rendered = philoop_music::render(
        &new,
        native["token"].as_str().unwrap(),
        0,
        expected.len() as u64,
        desk.grants.registry(),
    )
    .unwrap();
    compare(&rendered, &expected);
    assert_eq!(old["score"]["notes"].as_object().unwrap().len(), 236);
    assert_eq!(rendered, expected);
    let changed = d
        .dir
        .path()
        .join(old["score"]["takes"]["Pocket"].as_str().unwrap());
    std::fs::write(&changed, b"edited by musician").unwrap();
    assert!(desk
        .request(&json!({"op":"open","path":path}), false)
        .is_err());
    assert_eq!(std::fs::read(&changed).unwrap(), b"edited by musician");
    std::fs::remove_file(&changed).unwrap();
    assert!(desk
        .request(&json!({"op":"open","path":path}), false)
        .is_err());
    assert!(!changed.exists());
}

#[test]
fn starter_instrument_and_track_insert_use_their_own_inputs() {
    let mut dry = Desktop::open("starter-dry", Output::Manual);
    let before = dry.reference();
    assert!(before.iter().all(|f| f[0] == 0.375));
    assert!(before.iter().any(|f| f[1].abs() > 0.1));
    dry.space();
    compare(&dry.pull(before.len()), &before);

    let mut d = Desktop::open("starter-insert", Output::Manual);
    let expected = d.reference();
    assert!(expected.iter().all(|f| f[0] == 0.));
    assert!(expected.iter().zip(&before).all(|(a, b)| a[1] == b[1]));
    d.space();
    compare(&d.pull(expected.len()), &expected);
}

#[test]
fn starter_insert_with_events_never_silently_drops_the_performance() {
    let mut d = Desktop::open("starter-events", Output::Manual);
    assert_eq!(
        d.inspect(|s| s.snapshot()["score"]["effects"]["insert"]["events"]
            .as_array()
            .unwrap()
            .len()),
        2
    );
    d.space();
    let error = d.wait_for_error();
    assert!(
        error.contains("effect insert") && error.contains("events"),
        "{error}"
    );
    assert!(!d.app.playing);
    assert!(!d.inspect(|s| s.prepared()));
}

#[test]
fn varispeed_clip_keeps_pitch_ratio_and_source_offset_across_transport_and_edits() {
    let mut d = Desktop::open("varispeed", Output::Manual);
    let r = d.reference();
    d.space();
    let opening = d.pull(1024);
    compare(&opening, &r[..1024]);
    // A 3 kHz wave at half speed is 1.5 kHz, or 32 output frames per cycle.
    // A pitch-preserving stretch would repeat the trough after just 16 frames.
    assert_eq!(opening[36], [-0.25; 2]);
    assert_eq!(opening[37], [-0.21875; 2]);
    assert_eq!(opening[52], [0.25; 2]);
    assert_eq!(opening[68], opening[36]);

    let p = d.app.probes.clip;
    let q = d.shift(p, 4800.);
    d.button(p, true);
    d.motion(q);
    let moved = d.pull(4096);
    let silence = 4800 - opening.len();
    assert!(moved[..silence].iter().all(|f| *f == [0.; 2]));
    compare(&moved[silence..], &r[..moved.len() - silence]);
    d.button(q, false);
    d.saved();
    let clip = d.inspect(|s| s.object("clips", "Bass Breakdown"));
    assert_eq!(clip["span"], json!([4800, 28800]));
    assert_eq!(clip["value"]["speed"], 0.5);
    assert_eq!(clip["value"]["offset"], 5);

    let field = d.app.probes.field;
    let target = field.left_top() + vec2(field.width() / 16., 14.);
    d.button(target, true);
    d.button(target, false);
    compare(&d.pull(128), &r[1200..1328]);
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);

    // Wrap from beyond the clip to a fractional source position in the fade.
    d.app.set_range(Some([28769, 28809]));
    d.app.repeat = true;
    d.space();
    compare(&d.pull(80), &r[23969..24009].repeat(2));
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
}

#[test]
fn unsupported_media_names_the_clip_once_and_leaves_the_song_stopped() {
    let mut d = Desktop::open("wide", Output::Manual);
    assert_eq!(d.app.song.as_ref().unwrap().frames, 128);
    d.space();
    let error = d.wait_for_error();
    assert!(error.contains("Cannot start song playback"), "{error}");
    assert_eq!(error.matches("Bass Breakdown").count(), 1, "{error}");
    assert!(error.contains("mono or stereo"), "{error}");
    assert!(!d.app.playing);
    assert!(!d.inspect(|s| s.prepared()));
}

#[test]
fn sounding_clip_and_future_note_move_during_drag() {
    let mut d = Desktop::open("basic", Output::Manual);
    let reference = d.reference();
    d.space();
    compare(&d.pull(1024), &reference[..1024]);
    let p = d.app.probes.clip;
    let q = d.shift(p, 4800.);
    d.button(p, true);
    d.motion(q);
    let audio = d.pull(6000);
    assert_eq!(
        d.inspect(|s| s.object("clips", "moving")["span"].clone()),
        json!([4800, 28800])
    );
    for (i, a) in audio.iter().enumerate() {
        let f = i + 1024;
        assert_eq!(a[1], reference[f][1]);
        assert_eq!(a[0], if f < 4800 { 0. } else { reference[f - 4800][0] });
    }
    d.button(q, false);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].clips[0].start, 4800);
    let n = d.app.probes.note;
    let m = d.shift(n, 12000.);
    d.button(n, true);
    d.motion(m);
    let audio = d.pull(72000);
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["span"].clone()),
        json!([36000, 42000])
    );
    for (i, a) in audio.iter().enumerate() {
        let f = i + 7024;
        assert_eq!(a[1], reference[f][1]);
        let expected = if f < 28800 {
            reference[f - 4800][0]
        } else if f < 36000 {
            0.
        } else {
            reference[f - 12000][0]
        };
        assert!(
            (a[0] - expected).abs() < 2e-6,
            "stale attack or missing echo at {f}"
        );
    }
    d.button(m, false);
    d.saved();
    assert!(d.inspect(|s| s.object("notes", "hit")["value"]["span"][0]["beat"].is_string()));
    assert_eq!(
        d.app
            .song
            .as_ref()
            .unwrap()
            .tracks
            .iter()
            .flat_map(|t| &t.notes)
            .next()
            .unwrap()
            .start,
        36000
    );
}

#[test]
fn repeated_visits_seek_and_loop_follow_applied_position() {
    let mut d = Desktop::open("basic", Output::Manual);
    d.app.order = vec!["head".into(), "turn".into(), "head".into()];
    d.app.repeat = true;
    d.space();
    let r = d.reference();
    compare(
        &d.pull(12288 + 128),
        &[&r[..8192], &r[..4096], &r[..128]].concat(),
    );
    assert_eq!(d.status()["iteration"], 1);
    d.pull(8192);
    d.wait(|app| app.visit == 2 && app.position == 128);
    assert_eq!((d.app.visit, d.app.position), (2, 128));
    let target = d.app.probes.field.left_top() + vec2(d.app.probes.field.width() / 48., 14.);
    d.button(target, true);
    d.button(target, false);
    compare(&d.pull(128), &r[2000..2128]);
    assert_eq!(d.status()["visit"], 2);
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.app.set_range(Some([123, 400]));
    d.space();
    compare(&d.pull(300), &[&r[123..400], &r[123..146]].concat());
}

#[test]
fn escape_aborts_drag_release_commits_once_and_undo_targets_our_group() {
    let mut d = Desktop::open("basic", Output::Manual);
    let original = d.reference();
    let token = d.status()["token"].clone();
    d.space();
    d.pull(128);
    let p = d.level(0.5);
    let q = d.level(0.25);
    d.button(p, true);
    d.motion(q);
    assert!((d.pull(128)[127][0] - original[255][0] * 0.125).abs() < 1e-6);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(q, false);
    assert_eq!(d.pull(128)[127], original[383]);
    assert_eq!(d.status()["token"], token);
    d.button(p, true);
    d.motion(q);
    d.button(q, false);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.peer("right", "0.5");
    let sample = d.pull(128)[127];
    let reference = original[511];
    assert_eq!(sample, [reference[0] * 0.125, reference[1] * 0.5]);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert_eq!(
        d.inspect(|s| s.object("tracks", "backing")["value"]["gain"].clone()),
        1
    );
    assert_eq!(
        d.inspect(|s| s.object("tracks", "right")["value"]["gain"].clone()),
        0.5
    );
    assert_eq!(d.status()["can_undo"], false);
    d.key(Key::Y, Modifiers::COMMAND);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.peer("backing", "0.7");
    d.key(Key::Z, Modifiers::COMMAND);
    d.inspect(|_| ());
    d.app.receive();
    assert!(matches!(d.app.dialog,Dialog::Error(ref e) if e.contains("conflict")));
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.7);
}

#[test]
fn pending_play_can_be_stopped_before_start() {
    let mut d = Desktop::open("basic", Output::Manual);
    d.space();
    d.space();
    assert!(!d.app.playing);
    assert_ne!(d.status()["playing"], true);
    if d.inspect(|s| s.prepared()) {
        assert_eq!(d.pull(128), vec![[0.; 2]; 128])
    }
}

#[test]
fn unknown_kernel_remains_editable_but_cannot_export_audio() {
    let mut d = Desktop::open("offline", Output::Manual);
    d.space();
    assert!(!d.inspect(|s| s.prepared()));
    d.app.receive();
    assert!(
        matches!(d.app.dialog,Dialog::Error(ref e) if e.contains("sound.rs")&&e.contains("instrument p"))
    );
    assert!(!d.app.playing);
    d.app.dialog = Dialog::None;
    let p = d.level(0.5);
    d.button(p, true);
    d.button(p, false);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.5);
    let version = d.dir.path().join("copy.json");
    let source = std::fs::read(d.dir.path().join("sound.rs")).unwrap();
    d.app.send(json!({"op":"publish","path":version}));
    d.wait(|app| app.status.contains("copy.json"));
    let published: Value = serde_json::from_slice(&std::fs::read(&version).unwrap()).unwrap();
    let score = &published["metadata"]["arrangement"]["score"];
    assert_eq!(score["tracks"]["backing"]["gain"], 0.5);
    assert_eq!(score["instruments"]["p"]["params"]["depth"], 0.05);
    assert_eq!(score["instruments"]["p"]["source"], "sound.rs");
    assert_eq!(
        std::fs::read(d.dir.path().join("sound.rs")).unwrap(),
        source
    );
    let path = d.dir.path().join("export.wav");
    d.app.exporting = true;
    d.app.send(json!({"op":"export","regions":[],"path":path}));
    assert!(d.wait_for_error().contains("sound.rs"));
    assert!(!path.exists());
    assert_eq!(
        d.inspect(|s| s.object("instruments", "p")["value"]["params"]["depth"].clone()),
        0.05
    );
}

mod audio_note;
mod editing;
mod keys;
mod pages;
mod processors;
mod shutdown;
mod sync;
mod timing;

#[test]
fn reconnect_checks_the_lost_receipt_without_replaying_or_undoing_the_peer() {
    let mut d = Desktop::open("0", Output::Manual);
    let workspace = d.dir.path().join("test.sqlite");
    let original = d.status()["token"].clone();
    let pt = d.level(0.25);
    d.button(pt, true);
    d.button(pt, false);
    // No more UI frames until the writer has finished. Drop its unread
    // replies and reconnect using the same window's actor and operation IDs.
    let start = Instant::now();
    while d.status()["pending"] != 0 {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(12));
    }
    assert_ne!(d.status()["token"], original);
    d.app.control.take();
    fixtures::gain(d.dir.path(), "right", "0.5");
    d.app.send(json!({"op":"open","path":workspace}));
    d.wait(|a| a.control.is_some());
    d.inspect(|_| ());
    d.frame(vec![]);
    assert!(d.app.status.contains("Verified edit"), "{}", d.app.status);
    assert!(d.status()["token"].as_str().unwrap().ends_with(".2"));
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 1.);
    assert_eq!(
        d.inspect(|s| s.object("tracks", "right")["value"]["gain"].clone()),
        0.5
    );
}

#[test]
fn cancelled_clip_and_aborted_fader_restore_both_score_and_samples() {
    let mut d = Desktop::open("0", Output::Manual);
    let original = d.status()["token"].clone();
    d.space();
    let p = d.app.probes.clip;
    let q = d.shift(p, 4800.);
    d.button(p, true);
    d.motion(q);
    assert_eq!(d.pull(128)[0][0], 0.);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(q, false);
    assert_eq!(d.pull(128)[0][0], 0.25 + 128. / 96000.);
    let p = d.level(0.25);
    d.button(p, true);
    d.motion(d.level(0.35));
    d.pull(128);
    d.frame(vec![Input::PointerGone]);
    d.button(p, false);
    assert_eq!(d.pull(128)[127][0], 0.25 + 511. / 96000.);
    assert_eq!(d.status()["token"], original);
}

#[test]
fn pending_attack_is_silent_while_queued_and_after_stop() {
    let mut d = Desktop::open("0", Output::Manual);
    let (entered, ready) = std::sync::mpsc::channel();
    let (resume, blocked) = std::sync::mpsc::channel();
    d.app.control.as_ref().unwrap().block_for_test(move || {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    d.space();
    d.space();
    assert!(!d.app.playing);
    resume.send(()).unwrap();
    assert!(!d.inspect(|s| s.prepared()));
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
}

#[test]
fn tail_survives_unrelated_level_and_erase_undo_keeps_waveform() {
    let mut d = Desktop::open("basic", Output::Manual);
    let reference = d.reference();
    d.space();
    compare(&d.pull(46800), &reference[..46800]);
    let p = d.level(0.4);
    d.button(p, true);
    let tail = d.pull(19200);
    assert!(tail.iter().any(|a| a[0].abs() > 1e-5));
    compare(&tail, &reference[46800..66000]);
    d.button(p, false);
    d.saved();
    d.space();
    d.key(Key::Num2, Modifiers::NONE);
    let pos = d.app.probes.clip;
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(pos),
            Input::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    d.saved();
    assert!(d.app.song.as_ref().unwrap().tracks[0].clips.is_empty());
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    d.wait(|a| a.song.as_ref().unwrap().tracks[0].clips.len() == 1);
    assert!(!d.app.song.as_ref().unwrap().tracks[0].clips[0]
        .wave
        .is_empty());
}

#[test]
fn one_pencil_stroke_is_one_reversible_group() {
    let mut d = Desktop::open("0", Output::Manual);
    d.space();
    d.pull(128);
    d.app.choose_track(
        d.app
            .song
            .as_ref()
            .unwrap()
            .tracks
            .iter()
            .position(|t| t.id == "keys")
            .unwrap(),
    );
    d.key(Key::Num2, Modifiers::NONE);
    let p = d.app.probes.note + vec2(120., -35.);
    let q = p + vec2(160., -72.);
    d.button(p, true);
    d.motion(q);
    assert!(d.inspect(|s| s.snapshot()["score"]["notes"].as_object().unwrap().len()) > 2);
    assert_eq!(d.status()["pending"], 0);
    d.button(q, false);
    d.saved();
    assert!(d.app.song.as_ref().unwrap().tracks[d.app.track].notes.len() > 2);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert_eq!(
        d.app.song.as_ref().unwrap().tracks[d.app.track].notes.len(),
        1
    );
    assert_eq!(d.status()["can_undo"], false);
}

#[test]
fn a_pencil_note_after_the_end_extends_a_growing_timeline() {
    let dir = tempfile::tempdir().unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"new","playlist":false,"bpm":120,"path":dir.path().join("test.sqlite")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|a| a.control.is_some() && a.song.is_some() && !a.opening());
    d.frame(vec![]);
    d.check();
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.frames, song.room), (96000, 16 * 96000));
    // Fit shows the one-bar song. Zoom out to the empty bars after it.
    assert_eq!(d.app.canvas.span, 96000.);
    d.app.canvas.span = song.room as f64;
    d.frame(vec![]);
    d.key(Key::Num2, Modifiers::NONE);
    let field = d.app.probes.field;
    let at = pos2(field.left() + field.width() * 11.5 / 16., field.center().y);
    d.button(at, true);
    d.button(at, false);
    d.saved();
    d.wait(|a| a.song.as_ref().unwrap().frames > 96000 && !a.reloading);
    let song = d.app.song.as_ref().unwrap();
    let note = song.tracks[d.app.track]
        .notes
        .iter()
        .max_by_key(|n| n.end)
        .unwrap();
    assert!(note.start > 10 * 96000);
    // The end is the bar line after the new note.
    assert_eq!(song.frames % 96000, 0);
    assert!(song.frames >= note.end && song.frames < note.end + 96000);
    assert_eq!(song.room, song.frames + 8 * 96000);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    d.wait(|a| a.song.as_ref().unwrap().frames == 96000 && !a.reloading);
    assert!(d.app.song.as_ref().unwrap().tracks[d.app.track]
        .notes
        .is_empty());
    // Click the ruler past the end. The playhead goes there and plays on.
    let at = pos2(field.left() + field.width() * 14.5 / 16., field.top() + 10.);
    d.button(at, true);
    d.button(at, false);
    d.frame(vec![]);
    let start = d.app.position;
    assert!((14 * 96000..15 * 96000).contains(&start), "{start}");
    d.space();
    d.wait(|s| s.playing && !s.pending());
    compare(&d.pull(4800), &d.render(start + 4800)[start as usize..]);
    assert!(d.app.playing);
    d.space();
}

#[test]
fn structural_authoring_reconciles_then_play_and_stop_buttons_share_the_session() {
    let mut d = Desktop::open("0", Output::Manual);
    d.app
        .send(json!({"op":"section","name":"middle","span":[100,2400]}));
    d.wait(|a| {
        a.song
            .as_ref()
            .unwrap()
            .regions
            .iter()
            .any(|r| r.name == "middle")
    });
    d.app.order = vec!["middle".into()];
    d.app.position = 100;
    let pt = d.app.play_rect.center();
    d.button(pt, true);
    d.button(pt, false);
    assert!(d.app.playing);
    assert_eq!(d.pull(128)[0][0], 0.25 + 100. / 96000.);
    d.button(pt, true);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.button(pt, false);
    assert!(!d.app.playing);
    d.app
        .send(json!({"op":"import","path":d.dir.path().join("left.wav"),"start":0}));
    d.wait(|a| a.song.as_ref().unwrap().tracks.len() == 4);
    assert!(d
        .app
        .song
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .any(|t| t.name == "left" && !t.clips[0].wave.is_empty()));
}
impl Desktop {
    pub(super) fn wait_for_error(&mut self) -> String {
        let start = Instant::now();
        loop {
            self.frame(vec![]);
            if let Dialog::Error(message) = &self.app.dialog {
                return message.clone();
            }
            assert!(
                start.elapsed() < Duration::from_secs(12),
                "expected a visible error"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
}
