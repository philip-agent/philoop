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
}

#[test]
fn multiple_loads_gate_input_until_the_last_result_including_failure() {
    for fail in [false, true] {
        let mut d = Desktop::open("0", Output::Manual);
        for name in ["B.sqlite", "C.sqlite"] {
            d.app
                .send(json!({"op":"fork","path":d.dir.path().join(name)}));
            d.wait(|a| !a.opening());
            d.frame(vec![]);
        }
        assert_eq!(d.app.takes.len(), 3);
        let last = if fail { "absent.sqlite" } else { "B.sqlite" };
        for name in ["test.sqlite", last] {
            d.app
                .send(json!({"op":"open","path":d.dir.path().join(name),"take":true}));
        }
        // Both replies come through the real pipe. Deliver on separate
        // frames and click the fader in the interval between replies.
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
        d.click(d.level(0.25));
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
        d.click(d.level(0.25));
        assert!(d.app.pending());
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("C.sqlite")}));
        assert!(matches!(d.app.dialog, Dialog::Error(_)));
        assert!(!d.app.opening());
        d.app.dialog = Dialog::None;
        resume.send(()).unwrap();
        d.saved();
        assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
        for file in ["test", "B", "C"] {
            let (gain, seq) = if file == title {
                ("0.125", "1")
            } else {
                ("1", "0")
            };
            d.verify_take(&format!("{file}.sqlite"), gain, seq);
        }
    }
}

#[test]
fn rapid_relative_keys_resolve_on_the_owner_and_close_waits_for_the_last_key() {
    let mut d = Desktop::open("0", Output::Manual);
    d.click(d.app.probes.note);
    let resume = d.pause_control();
    for _ in 0..3 {
        d.key(Key::ArrowRight, Modifiers::NONE);
        d.key(Key::ArrowUp, Modifiers::NONE);
    }
    resume.send(()).unwrap();
    d.saved();
    let hit = d.inspect(|s| s.object("notes", "hit"));
    assert_eq!(hit["span"][0], 24003);
    assert!(hit["value"]["span"][0]["beat"].is_string());
    assert_eq!(hit["value"]["pitch"], 63);
    d.click(d.app.probes.clip);
    let resume = d.pause_control();
    d.key(Key::ArrowRight, Modifiers::NONE);
    d.key(Key::ArrowRight, Modifiers::NONE);
    let last = [true, false].map(|pressed| Input::Key {
        key: Key::ArrowRight,
        physical_key: Some(Key::ArrowRight),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    assert!(d.draw_frame(last.to_vec(), true));
    resume.send(()).unwrap();
    d.saved();
    assert_eq!(
        d.inspect(|s| s.object("clips", "moving")["span"][0].clone()),
        3
    );
    assert!(d.status()["token"].as_str().unwrap().ends_with(".9"));
    d.app
        .send(json!({"op":"open","path":d.dir.path().join("test.sqlite")}));
    d.wait(|a| !a.opening());
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].clips[0].start, 3);
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["span"][0].clone()),
        24003
    );
}

#[test]
fn aborted_cue_restores_the_selected_passage() {
    let mut d = Desktop::open("0", Output::Manual);
    for lost in [false, true] {
        d.app.set_range(Some([4800, 6000]));
        d.frame(vec![]);
        let field = d.app.probes.field;
        let p = field.left_top() + vec2(field.width() / 20., 26.);
        let q = d.shift(p, 9600.);
        d.button(p, true);
        d.motion(q);
        assert!(d.app.canvas.seeking());
        assert_eq!(d.app.position, 14400);
        if lost {
            d.frame(vec![Input::PointerGone]);
        } else {
            d.key(Key::Escape, Modifiers::NONE);
        }
        d.button(q, false);
        assert_eq!(d.app.position, 4800);
        assert_eq!(d.app.range, Some([4800, 6000]));
        d.space();
        assert_eq!(d.pull(128)[0][0], 0.25 + 4800. / 96000.);
        d.space();
    }
}

#[test]
fn first_implicit_backing_mix_and_undo_restore_the_absent_row() {
    let mut d = Desktop::open("implicit", Output::Manual);
    d.space();
    let sample = d.pull(128)[0];
    assert!(sample[0] > 0.);
    d.click(d.level(0.25));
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
fn offline_instrument_can_draw_with_headphones_and_listen_independently() {
    let mut d = Desktop::open("offline", Output::Manual);
    let track = d
        .app
        .song
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .position(|t| t.id == "keys")
        .unwrap();
    d.app.choose_track(track);
    d.app.pitches = true;
    d.key(Key::Num2, Modifiers::NONE);
    d.click(d.app.probes.note + vec2(120., -35.));
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[track].notes.len(), 2);
    assert!(d.pull(128).iter().any(|f| f[0] != 0.));
    assert!(!d.inspect(|s| s.prepared()));
    d.key(Key::A, Modifiers::NONE);
    assert!(d.pull(128).iter().any(|f| f[0] != 0.));
    d.app.playing_file = true;
    d.app.playing = true;
    d.app
        .send(json!({"op":"play_file","path":d.dir.path().join("left.wav")}));
    assert_eq!(d.pull(128)[0][0], 0.25);
    d.space();
    d.space();
    d.inspect(|_| ());
    d.app.receive();
    assert!(matches!(d.app.dialog, Dialog::Error(ref e) if e.contains("sound.rs")));
}

#[test]
fn failed_independent_audition_preserves_an_active_pencil_draft() {
    let mut d = Desktop::open("offline", Output::Manual);
    let track = d
        .app
        .song
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .position(|t| t.id == "keys")
        .unwrap();
    d.app.choose_track(track);
    d.key(Key::Num2, Modifiers::NONE);
    let p = d.app.probes.note + vec2(120., -35.);
    let q = p + vec2(120., -24.);
    d.button(p, true);
    d.motion(q);
    let gesture = d.app.gesture.as_ref().unwrap().0.clone();
    let generation = d.app.control.as_ref().unwrap().generation;
    d.app
        .send(json!({"op":"play_file","path":d.dir.path().join("absent.wav")}));
    d.inspect(|_| ());
    d.frame(vec![]);
    d.check();
    assert!(d.app.status.contains("unavailable"), "{}", d.app.status);
    assert_eq!(d.app.control.as_ref().unwrap().generation, generation);
    assert_eq!(d.app.gesture.as_ref().unwrap().0, gesture);
    d.button(q, false);
    d.saved();
    assert!(d.app.song.as_ref().unwrap().tracks[track].notes.len() > 1);
}

#[test]
fn double_wav_plays_and_erase_leaves_the_other_takes_audible() {
    let mut d = Desktop::open("double", Output::Manual);
    d.space();
    let original = d.pull(128);
    d.space();
    let path = d.dir.path().join("double.wav");
    // Supply only the file picker's return value. Drive the sidebar, Space,
    // export shortcut and pencil eraser through the ordinary input path.
    d.app.probes.wav_path = Some(path.clone());
    d.click(d.app.probes.import);
    assert!(d.app.probes.wav_path.is_none());
    d.wait(|a| a.song.as_ref().unwrap().tracks.len() == 4);
    let id = d
        .app
        .song
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .find(|t| t.name == "double")
        .unwrap()
        .clips[0]
        .id
        .clone();
    d.space();
    let mixed = d.pull(128);
    for (new, old) in mixed.iter().zip(&original) {
        assert!((new[0] - old[0] - 0.125).abs() < 1e-6);
    }
    d.space();
    let exported = d.dir.path().join("bounce.wav");
    d.app.set_range(Some([0, 128]));
    d.app.probes.wav_path = Some(exported);
    d.key(Key::E, Modifiers::COMMAND);
    assert!(d.app.probes.wav_path.is_none());
    d.wait(|a| !a.exporting);
    fixtures::verify_double(d.dir.path()).unwrap();
    d.app.set_range(None);
    d.key(Key::Num2, Modifiers::NONE);
    let pos = d.app.probes.imported_clip;
    d.motion(pos);
    for pressed in [true, false] {
        d.frame(vec![Input::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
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
    d.app
        .send(json!({"op":"erase","notes":["hit","absent"],"clips":["moving"]}));
    assert!(!d.wait_for_error().is_empty());
    assert_eq!(d.status()["token"], before);
    assert!(d.inspect(|s| s.snapshot()["score"]["clips"]["moving"].is_object()));
    assert!(d.inspect(|s| s.snapshot()["score"]["notes"]["hit"].is_object()));
}
