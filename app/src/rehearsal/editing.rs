//! Regression cases for queued input and project changes.
use super::*;

impl Desktop {
    pub(super) fn pause_control(&self) -> std::sync::mpsc::Sender<()> {
        let (entered, ready) = std::sync::mpsc::channel();
        let (resume, blocked) = std::sync::mpsc::channel();
        self.app.control.as_ref().unwrap().block_for_test(move || {
            entered.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(12)).unwrap();
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        resume
    }

    pub(super) fn click(&mut self, p: Pos2) {
        self.motion(p);
        self.button(p, true);
        self.button(p, false);
    }
    fn verify_take(&self, name: &str, gain: &str, sequence: &str) {
        fixtures::verify_gain(&self.dir.path().join(name), gain.parse().unwrap(), sequence);
    }
    /// Master's fader, grabbed and let go at a level: one edit.
    fn master(&mut self, gain: f64) {
        self.grab();
        self.ride("backing", gain);
        self.let_go("backing", gain);
    }
}

#[test]
fn multiple_loads_gate_input_until_the_last_result_including_failure() {
    for fail in [false, true] {
        let mut d = Desktop::open("0", Output::Manual);
        for name in ["B.phlp", "C.phlp"] {
            philoop::untitled::save(&d.workspace(), &d.dir.path().join(name), false).unwrap();
        }
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("C.phlp")}));
        d.wait(|a| !a.opening());
        d.frame(vec![]);
        let last = if fail { "absent.phlp" } else { "B.phlp" };
        for name in ["test.phlp", last] {
            d.app
                .send(json!({"op":"open","path":d.dir.path().join(name)}));
        }
        // Both replies come through the real pipe. Deliver on separate
        // frames and move Master's fader in the interval between replies.
        let mut replies = Vec::new();
        while replies.len() < 2 {
            let event = d
                .app
                .bridge
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            if event.load_id.is_some() {
                replies.push(event);
            } else {
                d.app.event(event);
            }
        }
        d.app.event(replies.remove(0));
        assert!(d.app.opening());
        d.frame(vec![]);
        d.master(0.125);
        assert!(!d.app.pending());
        assert_eq!(d.app.song.as_ref().unwrap().title, "C");
        assert!(d.draw_frame(vec![], true));
        d.app.event(replies.remove(0));
        assert_eq!(matches!(d.app.dialog, Dialog::Error(_)), fail);
        d.app.dialog = Dialog::None;
        d.wait(|a| !a.opening());
        d.frame(vec![]);
        let title = if fail { "test" } else { "B" };
        assert_eq!(d.app.song.as_ref().unwrap().title, title);
        let resume = d.pause_control();
        d.master(0.125);
        assert!(d.app.pending());
        d.app
            .dispatch(json!({"op":"open","path":d.dir.path().join("C.phlp")}));
        assert!(matches!(d.app.dialog, Dialog::Error(_)));
        assert!(!d.app.opening());
        d.app.dialog = Dialog::None;
        resume.send(()).unwrap();
        d.saved();
        assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
        // Before saving, all saved song files on disk remain untouched.
        for file in ["test", "B", "C"] {
            d.verify_take(&format!("{file}.phlp"), "1", "0");
        }
        d.save_song();
        for file in ["test", "B", "C"] {
            let (gain, seq) = if file == title {
                ("0.125", "1")
            } else {
                ("1", "0")
            };
            d.verify_take(&format!("{file}.phlp"), gain, seq);
        }
    }
}

#[test]
fn first_implicit_backing_mix_and_undo_restore_the_absent_row() {
    let mut d = Desktop::open("implicit", Output::Manual);
    assert!(d.inspect(|s| s.object("tracks", "backing")).is_null());
    d.space();
    let sample = d.pull(128)[0];
    assert!(sample[0] > 0.);
    // Master's fader makes the row it had never needed.
    d.master(0.125);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    assert!((d.pull(128)[127][0] - (0.25 + 255. / 96000.) * 0.125).abs() < 1e-6);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert!(d.inspect(|s| s.object("tracks", "backing")).is_null());
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 1.);
    assert_eq!(d.pull(128)[127][0], 0.25 + 383. / 96000.);
}

#[test]
fn double_wav_plays_and_erase_leaves_the_other_takes_audible() {
    let mut d = Desktop::open("double", Output::Manual);
    d.space();
    let original = d.pull(128);
    d.space();
    let path = d.dir.path().join("double.wav");
    // A float64 WAV dropped on the Playlist becomes an audio clip there,
    // a verified copy playing into Master.
    let playlist = d.on(&crate::windows::Win::Playlist);
    d.files(Some(playlist), std::slice::from_ref(&path), true);
    d.saved();
    d.wait(|a| a.song.as_ref().unwrap().tracks[0].clips.len() == 1 && !a.reloading);
    let id = d.app.song.as_ref().unwrap().tracks[0].clips[0].id.clone();
    d.space();
    let mixed = d.pull(128);
    for (new, old) in mixed.iter().zip(&original) {
        assert!((new[0] - old[0] - 0.125).abs() < 1e-6);
    }
    d.space();
    let exported = d.dir.path().join("bounce.wav");
    d.app.set_range(Some([0, 128]));
    d.export_wav(exported);
    assert!(d.app.probes.wav_path.is_none());
    d.wait(|a| !a.exporting);
    fixtures::verify_double(&d.workspace(), d.dir.path()).unwrap();
    d.app.set_range(None);
    // The Playlist's Delete takes the clip out, and the others play on.
    d.app
        .fl_edit(json!({"op":"arrange","edits":[{"path":["clips",id]}]}));
    d.saved();
    assert!(d.inspect(move |s| s.object("clips", &id)).is_null());
    d.space();
    compare(&d.pull(128), &original);
    assert!(path.is_file());
}

#[test]
fn missing_erase_hit_never_partially_removes_a_clip() {
    let mut d = Desktop::open("basic", Output::Manual);
    let before = d.status()["token"].clone();
    d.app.fl_edit(json!({"op":"arrange","edits":[
        {"path":["playlist","patterns","keys","events","absent"]},
        {"path":["clips","moving"]}
    ]}));
    d.wait(|a| !a.pages.failed.is_empty() && !a.pending());
    assert_eq!(d.status()["token"], before);
    let score = d.inspect(|s| s.snapshot()["score"].clone());
    assert!(score["clips"]["moving"].is_object());
    assert!(score["playlist"]["patterns"]["keys"]["events"]["hit"].is_object());
}
