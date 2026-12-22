use super::*;
use eframe::egui::Event as Input;
use philoop_music::{Output, Session};
use std::{
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub struct Probes {
    pub wav_path: Option<PathBuf>,
    pub save_path: Option<PathBuf>,
    pub open_path: Option<PathBuf>,
    pub folder_path: Option<PathBuf>,
    pub queues: Vec<Duration>,
    pub saved: Option<(Instant, Instant)>,
    pub modifiers: Modifiers,
}
impl Default for Probes {
    fn default() -> Self {
        Self {
            wav_path: None,
            save_path: None,
            open_path: None,
            folder_path: None,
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
#[path = "../../agent/tests/fixture/mod.rs"]
mod fixture;
mod fixtures;

fn texts(d: &mut Desktop) -> Vec<String> {
    d.frame_output(vec![], false)
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

const HOLD: Pos2 = pos2(1500., 16.);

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
            json!({
                "op": "open",
                "path": dir.path().join("test.phlp"),
                "work_root": dir.path().join("Working"),
            }),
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
    pub(super) fn workspace(&self) -> PathBuf {
        self.app.song.as_ref().unwrap().workspace.clone()
    }
    fn below_tracks(&mut self) -> Pos2 {
        self.app.show_pane(crate::editor::Pane::Playlist);
        self.frame(vec![]);
        let row = self.app.song.as_ref().unwrap().tracks.len() as u16;
        self.app.playlist_spot(row, 1.)
    }
    pub(super) fn save_song(&mut self) {
        self.key(Key::S, Modifiers::COMMAND);
        self.wait(|a| !a.saving && !a.bridge.unsettled());
        self.frame(vec![]);
        self.check();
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
    fn files(&mut self, at: Option<Pos2>, paths: &[PathBuf], dropped: bool) -> FullOutput {
        let ctx = self.app.ctx.clone();
        let mut raw = RawInput {
            screen_rect: Some(rect(0., 0., 1536., 960.)),
            events: vec![at.map_or(Input::PointerGone, Input::PointerMoved)],
            ..Default::default()
        };
        for path in paths {
            if dropped {
                raw.dropped_files.push(DroppedFile {
                    path: Some(path.clone()),
                    ..Default::default()
                });
            } else {
                raw.hovered_files.push(HoveredFile {
                    path: Some(path.clone()),
                    ..Default::default()
                });
            }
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
    fn grab(&mut self) {
        self.button(HOLD, true);
    }
    fn ride(&mut self, track: &str, gain: f64) {
        crate::editor::Parameter::Gain(track.into()).hold(&mut self.app, gain);
        self.frame(vec![]);
    }
    fn let_go(&mut self, track: &str, gain: f64) {
        let song = self.app.song.as_ref().unwrap();
        let initial = song.tracks.iter().find(|t| t.id == track).unwrap().gain;
        crate::editor::Parameter::Gain(track.into()).finish(&mut self.app, initial.into(), gain);
        self.button(HOLD, false);
    }
    fn peer(&mut self, track: &str, gain: &str) {
        let token = self.app.song.as_ref().unwrap().token.clone();
        fixtures::gain(&self.workspace(), track, gain);
        let observed = Instant::now();
        self.wait(|a| a.song.as_ref().unwrap().token != token && !a.reloading);
        eprintln!(
            "Peer save notification to updated editor {:?}",
            observed.elapsed()
        );
    }
    fn saved(&mut self) {
        self.wait(|a| !a.pending() && !a.reloading && !a.bridge.unsettled());
        self.check();
    }
    fn caught_up(&mut self) {
        let start = Instant::now();
        while self.status()["token"] != json!(self.app.song.as_ref().unwrap().token) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the session never caught up"
            );
            self.frame(vec![]);
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn reference(&self) -> Vec<[f32; 2]> {
        let path = self.workspace();
        let v = philoop::snapshot(&path, None).unwrap();
        self.render(v["frames"].as_u64().unwrap())
    }
    fn export_wav(&mut self, path: PathBuf) {
        self.app.probes.wav_path = Some(path);
        self.key(Key::E, Modifiers::COMMAND);
        self.frame(vec![]);
        let at = self.app.pages.probes["export-wav"];
        self.motion(at);
        self.button(at, true);
        self.button(at, false);
    }
    fn looped(&self, range: [u64; 2], frames: usize) -> Vec<[f32; 2]> {
        let path = &self.app.song.as_ref().unwrap().workspace;
        let mut s =
            Session::open_native(path, "reference", philoop_music::Stop::default()).unwrap();
        s.prepare(128, Output::Manual, philoop_music::Registry::default())
            .unwrap();
        let v = s.status();
        s.command(json!({"op":"play","epoch":v["epoch"],"visits":[range],"repeat":true}))
            .unwrap();
        s.pull(frames).unwrap()
    }
    fn moved(
        &self,
        range: [u64; 2],
        before: usize,
        next: [u64; 2],
        frames: usize,
    ) -> Vec<[f32; 2]> {
        let path = &self.app.song.as_ref().unwrap().workspace;
        let mut s =
            Session::open_native(path, "reference", philoop_music::Stop::default()).unwrap();
        s.prepare(128, Output::Manual, philoop_music::Registry::default())
            .unwrap();
        let v = s.status();
        s.command(json!({"op":"play","epoch":v["epoch"],"visits":[range],"repeat":true}))
            .unwrap();
        s.pull(before).unwrap();
        s.command(
            json!({"op":"seek","epoch":v["epoch"],"visits":[next],"visit":0,
            "frame":next[0],"repeat":true,"jump":true}),
        )
        .unwrap();
        s.pull(frames).unwrap()
    }
    fn played(&self, frame: u64, frames: usize) -> Vec<[f32; 2]> {
        let path = &self.app.song.as_ref().unwrap().workspace;
        let mut s =
            Session::open_native(path, "reference", philoop_music::Stop::default()).unwrap();
        s.prepare(128, Output::Manual, philoop_music::Registry::default())
            .unwrap();
        let v = s.status();
        s.command(json!({"op":"play","epoch":v["epoch"],"frame":frame}))
            .unwrap();
        s.pull(frames).unwrap()
    }
    fn render(&self, stop: u64) -> Vec<[f32; 2]> {
        let path = self.workspace();
        let v = philoop::snapshot(&path, None).unwrap();
        philoop_music::render(
            &path,
            v["token"].as_str().unwrap(),
            0,
            stop,
            philoop_music::Registry::default(),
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
fn a_named_song_opens_in_place_of_a_new_one() {
    assert_eq!(
        startup("missing.phlp".into()).unwrap(),
        json!({"op":"open","path":"missing.phlp"})
    );
}
#[test]
fn playback_order_depends_only_on_the_selected_section_bounds() {
    let section = |name: &str, end| authoring_bridge::Region {
        name: name.into(),
        start: 0,
        end,
    };
    let original = [section("Verse", 200), section("Hook", 300)];
    let order = ["Hook".to_owned(), "Hook".to_owned()];
    assert!(!order_changed(&order, &original, &[section("Hook", 300)]));
    assert!(!order_changed(&[], &original, &[]));
    assert!(order_changed(&order, &original, &[section("Verse", 200)]));
    assert!(order_changed(&order, &original, &[section("Hook", 301)]));
}

#[test]
fn varispeed_clip_keeps_pitch_ratio_and_source_offset_across_transport_and_edits() {
    let mut d = Desktop::open("varispeed", Output::Manual);
    let r = d.reference();
    d.space();
    let opening = d.pull(1024);
    compare(&opening, &r[..1024]);
    assert_eq!(opening[36], [-0.25; 2]);
    assert_eq!(opening[37], [-0.21875; 2]);
    assert_eq!(opening[52], [0.25; 2]);
    assert_eq!(opening[68], opening[36]);
    d.app.edit(json!({"op":"arrange","edits":[
        {"path":["clips","Bass Breakdown","span"],"frames":[4800,28800]}
    ]}));
    d.saved();
    let clip = d.inspect(|s| s.object("clips", "Bass Breakdown"));
    assert_eq!(clip["span"], json!([4800, 28800]));
    assert_eq!(clip["value"]["speed"], 0.5);
    assert_eq!(clip["value"]["offset"], 5);
    d.app.song_position(6000);
    compare(&d.pull(128), &r[1200..1328]);
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);

    d.app.set_range(Some([28769, 28809]));
    d.app.set_repeat(true);
    d.space();
    compare(&d.pull(80), &r[23969..24009].repeat(2));
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
}

#[test]
fn unsupported_media_is_refused_before_it_reaches_the_song() {
    let dir = tempfile::tempdir().unwrap();
    let error = fixtures::create(dir.path(), "wide").unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains("wide") && error.contains("mono or stereo"),
        "{error}"
    );
    let mut d = Desktop::open("0", Output::Manual);
    let token = d.status()["token"].clone();
    fixtures::wave(
        d.dir.path(),
        "Wide.wav",
        48000,
        3,
        [0.125, 0.25, 0.5].repeat(128),
    )
    .unwrap();
    let wide = d.dir.path().join("Wide.wav");
    let playlist = d.below_tracks();
    d.files(Some(playlist), &[wide], true);
    d.wait(|a| !a.pages.failed.is_empty() && !a.pending());
    assert!(
        d.app.pages.failed.contains("mono or stereo"),
        "{}",
        d.app.pages.failed
    );
    assert_eq!(d.status()["token"], token);
    assert_eq!(
        d.app
            .song
            .as_ref()
            .unwrap()
            .pages
            .as_ref()
            .unwrap()
            .view
            .audio
            .len(),
        2
    );
    assert!(!d.app.playing());
}

#[test]
fn repeated_visits_seek_and_loop_follow_applied_position() {
    let mut d = Desktop::open("basic", Output::Manual);
    d.app.order = vec!["head".into(), "turn".into(), "head".into()];
    d.app.set_repeat(true);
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
    d.app.song_position(2000);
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
    d.grab();
    d.ride("backing", 0.125);
    assert!((d.pull(128)[127][0] - original[255][0] * 0.125).abs() < 1e-6);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(HOLD, false);
    assert_eq!(d.pull(128)[127], original[383]);
    assert_eq!(d.status()["token"], token);
    d.grab();
    d.ride("backing", 0.125);
    d.let_go("backing", 0.125);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.peer("reference", "0.5");
    let sample = d.pull(128)[127];
    let reference = original[511];
    assert_eq!(sample, [reference[0] * 0.125, reference[1] * 0.5 * 0.125]);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert!(d
        .inspect(|s| s.object("tracks", "backing")["value"]["gain"].clone())
        .is_null());
    assert_eq!(
        d.inspect(|s| s.object("tracks", "reference")["value"]["gain"].clone()),
        0.5
    );
    assert!(!d.app.pages.can_reverse(true));
    d.key(Key::Y, Modifiers::COMMAND);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.peer("backing", "0.7");
    d.key(Key::Z, Modifiers::COMMAND);
    d.wait(|a| !a.pages.failed.is_empty() || matches!(a.dialog, Dialog::Error(_)));
    assert_eq!(
        d.inspect(|s| s.object("tracks", "backing")["value"]["gain"].clone()),
        0.7
    );
}

#[test]
fn pending_play_can_be_stopped_before_start() {
    let mut d = Desktop::open("basic", Output::Manual);
    d.space();
    d.space();
    assert!(!d.app.playing());
    assert_ne!(d.status()["playing"], true);
    if d.inspect(|s| s.prepared()) {
        assert_eq!(d.pull(128), vec![[0.; 2]; 128])
    }
}

#[test]
fn unknown_kernel_names_itself_and_cannot_play_edit_or_export() {
    let mut d = Desktop::open("offline", Output::Manual);
    d.space();
    assert!(!d.inspect(|s| s.prepared()));
    d.app.receive();
    assert!(
        matches!(d.app.dialog,Dialog::Error(ref e) if e.contains("sound.rs")&&e.contains("instrument keys"))
    );
    assert!(!d.app.playing());
    d.app.dialog = Dialog::None;
    let token = d.status()["token"].clone();
    d.grab();
    d.let_go("backing", 0.5);
    d.wait(|a| !a.pages.failed.is_empty() && !a.pending() && !a.reloading);
    assert!(
        d.app.pages.failed.contains("sound.rs"),
        "{}",
        d.app.pages.failed
    );
    assert_eq!(d.status()["token"], token);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 1.);
    let copy = d.dir.path().join("copy.phlp");
    let source = std::fs::read(d.dir.path().join("sound.rs")).unwrap();
    d.app.probes.save_path = Some(copy.clone());
    d.key(Key::S, Modifiers::COMMAND | Modifiers::SHIFT);
    d.wait(|app| !app.saving && !app.bridge.unsettled());
    d.check();
    let saved = philoop::snapshot(&copy, None).unwrap();
    let score = &saved["score"];
    assert_eq!(score["instruments"]["keys"]["params"]["depth"], 0.05);
    assert_eq!(score["instruments"]["keys"]["source"], "sound.rs");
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
        d.inspect(|s| s.object("instruments", "keys")["value"]["params"]["depth"].clone()),
        0.05
    );
}

mod audio_note;
mod browser;
mod editing;
mod editor;
mod instrument;
mod keys;
mod mixer;
mod pact;
mod pages;
mod playlist;
mod roll;
mod shutdown;
mod sync;
mod timing;
mod untitled;

#[test]
fn cancelled_ride_restores_the_saved_level_when_the_pointer_is_lost() {
    let mut d = Desktop::open("0", Output::Manual);
    let original = d.status()["token"].clone();
    d.space();
    d.grab();
    d.ride("backing", 0.125);
    assert!((d.pull(128)[127][0] - (0.25 + 127. / 96000.) * 0.125).abs() < 1e-6);
    d.frame(vec![Input::PointerGone]);
    d.button(HOLD, false);
    assert_eq!(d.pull(128)[127][0], 0.25 + 255. / 96000.);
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
    assert!(!d.app.playing());
    resume.send(()).unwrap();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
}

#[test]
fn tail_survives_unrelated_level_and_erase_undo_keeps_waveform() {
    let mut d = Desktop::open("basic", Output::Manual);
    let reference = d.reference();
    d.space();
    compare(&d.pull(46800), &reference[..46800]);
    d.grab();
    d.ride("reference", 0.32);
    let tail = d.pull(19200);
    assert!(tail.iter().any(|a| a[0].abs() > 1e-5));
    for (i, (a, b)) in tail.iter().zip(&reference[46800..66000]).enumerate() {
        assert!((a[0] - b[0]).abs() <= 2e-6, "frame {i}");
    }
    d.let_go("reference", 0.32);
    d.saved();
    d.space();
    d.app
        .edit(json!({"op":"arrange","edits":[{"path":["clips","moving"]}]}));
    d.saved();
    let tape = |d: &Desktop| d.app.song.as_ref().unwrap().tracks[1].clips.len();
    assert_eq!(tape(&d), 0);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    d.wait(|a| a.song.as_ref().unwrap().tracks[1].clips.len() == 1);
    assert!(!d.app.song.as_ref().unwrap().tracks[1].clips[0]
        .wave
        .is_empty());
}

#[test]
fn a_clip_after_the_end_extends_a_growing_song() {
    let dir = tempfile::tempdir().unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"new","bpm":120,"path":dir.path().join("test.phlp")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|a| a.control.is_some() && a.song.is_some() && !a.opening());
    d.frame(vec![]);
    d.check();
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.frames, song.room), (96000, 16 * 96000));
    let kick = d.dir.path().join("Kick.wav");
    fixture::write_sound(&kick, "Kick").unwrap();
    d.app
        .edit(json!({"op":"add_track","kind":"instrument","file":kick}));
    d.saved();
    for cmd in [
        json!({"op":"add_clip","track":"kick","tick":11 * 3840}),
        json!({"op":"notes","clip":"kick.1","set":{"one":
            {"tick":0,"duration":240,"pitch":60,"velocity":110}}}),
    ] {
        d.app.edit(cmd);
        d.saved();
    }
    d.wait(|a| a.song.as_ref().unwrap().frames > 96000 && !a.reloading);
    let song = d.app.song.as_ref().unwrap();
    assert_eq!(song.frames, 12 * 96000);
    assert_eq!(song.room, song.frames + 8 * 96000);
    for _ in 0..2 {
        d.key(Key::Z, Modifiers::COMMAND);
        d.saved();
    }
    d.wait(|a| a.song.as_ref().unwrap().frames == 96000 && !a.reloading);
    d.app.song_position(14 * 96000 + 48000);
    let start = d.app.position;
    assert_eq!(start, 14 * 96000 + 48000);
    d.space();
    d.wait(|s| s.playing() && !s.pending());
    compare(&d.pull(4800), &d.render(start + 4800)[start as usize..]);
    assert!(d.app.playing());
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
    assert!(d.app.playing());
    assert_eq!(d.pull(128)[0][0], 0.25 + 100. / 96000.);
    d.button(pt, true);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.button(pt, false);
    assert!(!d.app.playing());
    d.app
        .edit(json!({"op":"import","path":d.dir.path().join("left.wav"),"start":0}));
    d.wait(|a| a.song.as_ref().unwrap().tracks.len() == 5 && !a.reloading);
    assert!(!d.app.song.as_ref().unwrap().tracks[4].clips[0]
        .wave
        .is_empty());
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
