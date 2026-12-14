//! Drive the same egui input, private authoring bridge and native session as
//! the desktop. No window or device. The fixture author is a separate process.
use super::*;
use eframe::egui::Event as Input;
use endpin_session::{Output, Session};
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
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
    pub accept: Rect,
    pub decline: Rect,
    pub import: Pos2,
    pub headphones: Pos2,
    pub imported_clip: Pos2,
    pub wav_path: Option<PathBuf>,
    pub queues: Vec<Duration>,
    pub saved: Option<(Instant, Instant)>,
}
impl Default for Probes {
    fn default() -> Self {
        Self {
            note: Pos2::ZERO,
            clip: Pos2::ZERO,
            field: Rect::NOTHING,
            fader: Rect::NOTHING,
            pan: Rect::NOTHING,
            accept: Rect::NOTHING,
            decline: Rect::NOTHING,
            import: Pos2::ZERO,
            headphones: Pos2::ZERO,
            imported_clip: Pos2::ZERO,
            wav_path: None,
            queues: vec![],
            saved: None,
        }
    }
}
struct Desktop {
    app: Studio,
    dir: TempDir,
}
fn fixture(root: &std::path::Path) -> Command {
    let mut cmd = bridge::python_command();
    cmd.args(["-I", "tests/session_fixture.py"])
        .arg(root.join("test.sqlite"));
    cmd
}
impl Desktop {
    fn open(mode: &str, output: Output) -> Self {
        Self::open_in(mode, output, tempfile::tempdir().unwrap())
    }
    fn open_in(mode: &str, output: Output, dir: TempDir) -> Self {
        assert_ne!(output, Output::Device);
        assert!(fixture(dir.path()).arg(mode).status().unwrap().success());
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
        let ctx = self.app.ctx.clone();
        let mut raw = RawInput {
            screen_rect: Some(rect(0., 0., 1536., 960.)),
            events,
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
        let output = ctx.run(raw, |ctx| self.app.draw(ctx));
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, ViewportCommand::CancelClose))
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
        let mut peer = fixture(self.dir.path())
            .args(["peer", track, "gain", gain])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(peer.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let observed = Instant::now();
        assert_eq!(line.trim(), "saved");
        self.wait(|a| a.song.as_ref().unwrap().token != token);
        eprintln!(
            "Peer save notification to updated editor {:?}",
            observed.elapsed()
        );
        assert!(peer.wait().unwrap().success());
    }
    fn saved(&mut self) {
        self.wait(|a| !a.pending());
        self.check();
    }
    fn reference(&self) -> Vec<[f32; 2]> {
        std::fs::read(self.dir.path().join("reference.f32"))
            .unwrap()
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| {
                [
                    f32::from_le_bytes(b[..4].try_into().unwrap()),
                    f32::from_le_bytes(b[4..].try_into().unwrap()),
                ]
            })
            .collect()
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
fn night_bloom_all_voices_and_taps_match_endpin() {
    let mut d = Desktop::open("demo", Output::Manual);
    d.space();
    let expected = d.reference();
    compare(&d.pull(expected.len()), &expected);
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
    let token = d.status()["token"].clone();
    d.space();
    d.pull(128);
    let p = d.level(0.5);
    let q = d.level(0.25);
    d.button(p, true);
    d.motion(q);
    assert!((d.pull(128)[127][0] - d.reference()[255][0] * 0.125).abs() < 1e-6);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(q, false);
    assert_eq!(d.pull(128)[127], d.reference()[383]);
    assert_eq!(d.status()["token"], token);
    d.button(p, true);
    d.motion(q);
    d.button(q, false);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.peer("right", "0.5");
    let sample = d.pull(128)[127];
    let reference = d.reference()[511];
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
fn offline_processor_remains_editable_and_exportable() {
    let mut d = Desktop::open("offline", Output::Manual);
    d.space();
    d.inspect(|_| ());
    d.app.receive();
    assert!(
        matches!(d.app.dialog,Dialog::Error(ref e) if e.contains("sound.py")&&e.contains("instrument p"))
    );
    assert!(!d.app.playing);
    d.app.dialog = Dialog::None;
    let p = d.level(0.5);
    d.button(p, true);
    d.button(p, false);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.5);
    let version = d.dir.path().join("copy.json");
    let source = std::fs::read(d.dir.path().join("sound.py")).unwrap();
    d.app.send(json!({"op":"publish","path":version}));
    d.wait(|app| app.status.contains("copy.json"));
    let published: Value = serde_json::from_slice(&std::fs::read(&version).unwrap()).unwrap();
    let score = &published["metadata"]["arrangement"]["score"];
    assert_eq!(score["tracks"]["backing"]["gain"], 0.5);
    assert_eq!(score["instruments"]["p"]["params"]["depth"], 0.05);
    assert_eq!(score["instruments"]["p"]["source"], "sound.py");
    assert_eq!(
        std::fs::read(d.dir.path().join("sound.py")).unwrap(),
        source
    );
    let path = d.dir.path().join("export.wav");
    d.app.exporting = true;
    d.app.send(json!({"op":"export","regions":[],"path":path}));
    d.wait(|a| !a.exporting);
    assert!(path.metadata().unwrap().len() > 96000);
    assert_eq!(
        d.inspect(|s| s.object("instruments", "p")["value"]["params"]["depth"].clone()),
        0.05
    );
}

mod editing;
mod keys;
mod shutdown;
mod sync;
mod timing;
mod upgrade;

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
    assert!(fixture(d.dir.path())
        .args(["peer", "right", "gain", "0.5"])
        .status()
        .unwrap()
        .success());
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
