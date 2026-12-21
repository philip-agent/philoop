use super::*;

fn space(pressed: bool, repeat: bool) -> Input {
    Input::Key {
        key: Key::Space,
        physical_key: Some(Key::Space),
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn stop_on_space_stays_silent_until_a_fresh_physical_press() {
    let mut d = Desktop::open("0", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
    d.frame(vec![space(true, false)]);
    for event in [None, Some(space(true, true)), Some(space(true, false))] {
        d.frame(event.into_iter().collect());
        assert!(!d.app.playing);
        assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    }
    d.frame(vec![space(false, false)]);
    d.frame(vec![space(true, false)]);
    assert_eq!(d.pull(128)[0][0], 0.25);
    d.frame(vec![space(true, true)]);
    assert!(d.app.playing);
    // Losing focus can also lose the release. A fresh press must still work.
    d.frame(vec![Input::WindowFocused(false)]);
    d.frame(vec![Input::WindowFocused(true)]);
    d.frame(vec![space(true, false)]);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.frame(vec![Input::WindowFocused(false)]);
    d.frame(vec![Input::WindowFocused(true), space(true, true)]);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.frame(vec![space(false, false)]);
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
}

impl Desktop {
    pub(super) fn close_and_release(&mut self, pos: Pos2) -> bool {
        self.draw_frame(
            vec![
                Input::PointerMoved(pos),
                Input::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            true,
        )
    }
}

#[test]
fn repeated_space_down_cannot_restart_a_queued_play() {
    let mut d = Desktop::open("0", Output::Manual);
    let resume = d.pause_control();
    d.space();
    d.frame(vec![space(true, false)]);
    d.frame(vec![space(true, false)]);
    d.frame(vec![space(true, true)]);
    assert!(!d.app.playing);
    resume.send(()).unwrap();
    // The Play that Stop overtook never starts.
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.frame(vec![space(false, false)]);
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
}

#[test]
fn close_with_same_frame_release_defers_exit_until_saved() {
    const ROOT: &str = "PHILOOP_TEST_CLOSE_ROOT";
    if let Some(parent) = std::env::var_os(ROOT) {
        let mut d = Desktop::open_in("0", Output::Manual, tempfile::tempdir_in(parent).unwrap());
        // Master's fader, held, moves to 0.32 and lets go just as the
        // window is closed.
        d.grab();
        d.ride("backing", 0.125);
        d.ride("backing", 0.32);
        let resume = d.pause_control();
        d.app.fl_ride_commit(&["tracks", "backing", "gain"], 0.32);
        assert!(
            d.close_and_release(HOLD),
            "window accepted Close before delivery"
        );
        assert!(d.app.pending());
        assert!(d.draw_frame(vec![], true));
        resume.send(()).unwrap();
        d.saved();
        // Now the gesture is settled in the working copy, so Close asks to save.
        assert!(d.draw_frame(vec![], true));
        assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
        (0..3).for_each(|_| d.frame(vec![]));
        pages::click(&mut d, "unsaved-save");
        d.wait(|a| !a.saving && !a.bridge.unsettled() && !a.dirty());
        assert!(!d.draw_frame(vec![], true));
        let _ = d.dir.keep();
        return;
    }
    // End the actual test process before opening an independent reader.
    let parent = tempfile::tempdir().unwrap();
    let mut child = bridge::background_command(std::env::current_exe().unwrap());
    let status = child
        .env(ROOT, parent.path())
        .args([
            "--exact",
            "rehearsal::shutdown::close_with_same_frame_release_defers_exit_until_saved",
            "--nocapture",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let song = std::fs::read_dir(parent.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fixtures::verify_gain(&song.join("test.phlp"), 0.32, "1");
}

#[test]
fn accepted_export_and_section_survive_process_exit() {
    const ROOT: &str = "PHILOOP_TEST_EXPORT_ROOT";
    if let Some(parent) = std::env::var_os(ROOT) {
        let dir = tempfile::tempdir_in(parent).unwrap();
        let path = dir.path().join("song.phlp");
        let app = Studio::start(
            &Context::default(),
            json!({
                "op": "new",
                "bpm": 120,
                "path": path,
                "work_root": dir.path().join("Working"),
            }),
            Output::Manual,
        )
        .unwrap();
        let mut d = Desktop { app, dir };
        d.wait(|a| !a.opening());
        d.frame(vec![]);
        let out = d.dir.path().join("song.wav");
        d.export_wav(out.clone());
        d.check();
        assert!(d.app.exporting || out.is_file());
        d.app
            .send(json!({"op":"section","span":[123,456],"name":"Return"}));
        assert!(d.draw_frame(vec![], true) || !d.app.bridge.unsettled());
        // The section reaches the desktop as the session follower's update
        // and the refresh it starts. Until the song shows it, Close waits
        // and Save asks to wait.
        d.wait(|a| {
            !a.exporting
                && !a.pending()
                && !a.reloading
                && !a.bridge.unsettled()
                && a.song
                    .as_ref()
                    .is_some_and(|s| s.regions.iter().any(|r| r.name == "Return"))
        });
        if d.app.dialog == Dialog::None {
            assert!(d.draw_frame(vec![], true));
        }
        assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
        (0..3).for_each(|_| d.frame(vec![]));
        pages::click(&mut d, "unsaved-save");
        d.wait(|a| !a.saving && !a.bridge.unsettled() && !a.dirty());
        assert!(!d.draw_frame(vec![], true));
        d.check();
        let _ = d.dir.keep();
        return;
    }
    let parent = tempfile::tempdir().unwrap();
    assert!(bridge::background_command(std::env::current_exe().unwrap())
        .env(ROOT, parent.path())
        .args([
            "--exact",
            "rehearsal::shutdown::accepted_export_and_section_survive_process_exit"
        ])
        .status()
        .unwrap()
        .success());
    let song = std::fs::read_dir(parent.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        hound::WavReader::open(song.join("song.wav"))
            .unwrap()
            .duration(),
        96000
    );
    let read = philoop::snapshot(&song.join("song.phlp"), None).unwrap();
    assert_eq!(read["score"]["regions"]["Return"], json!([123, 456]));
}

fn escape() -> Vec<Input> {
    [true, false]
        .map(|pressed| Input::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .to_vec()
}

fn footer(d: &mut Desktop) -> String {
    d.frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|s| match s.shape {
            Shape::Text(t) if (32.0..64.).contains(&t.pos.y) && (13.0..16.).contains(&t.pos.x) => {
                Some(t.galley.text().to_owned())
            }
            _ => None,
        })
        .expect("missing hint bar")
}

fn fresh_song() -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.phlp");
    let mut agent = philoop::Desk::default();
    agent
        .request(&json!({"op":"new","path":path}), false)
        .unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({
            "op": "open",
            "path": path,
            "work_root": dir.path().join("Working"),
        }),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|a| !a.opening());
    d
}

fn finish_after_close(d: &mut Desktop, count: usize, close: impl FnOnce(&mut Desktop) -> bool) {
    let (send, events) = std::sync::mpsc::channel();
    let original = std::mem::replace(&mut d.app.bridge.events, events);
    assert!(close(d));
    for start in (0..count).step_by(8) {
        assert!(d.app.closing && d.app.bridge.unsettled());
        let waiting = footer(d);
        assert!(waiting.starts_with("Waiting for"), "{waiting}");
        for _ in start..(start + 8).min(count) {
            send.send(original.recv_timeout(Duration::from_secs(10)).unwrap())
                .unwrap();
        }
        d.frame(vec![]);
    }
    d.app.bridge.events = original;
    assert!(!d.app.closing && !d.app.close_pending());
    let idle = footer(d);
    assert!(
        !idle.contains("Waiting") && !idle.contains("Close again"),
        "{idle}"
    );
    assert_eq!(idle, d.app.status);
}

#[test]
fn close_during_failed_save_or_multiple_reply_batches() {
    for count in [1, 11] {
        let mut d = fresh_song();
        let path = d.dir.path().join("occupied.phlp");
        std::fs::write(&path, b"original").unwrap();
        let mut expected = Vec::new();
        for i in 0..count {
            if count == 1 || i % 2 == 1 {
                d.app
                    .send(json!({"op":"save_song","path":path,"overwrite":false}));
                expected.push("Save song failed");
            } else {
                d.app
                    .send(json!({"op":"section","name":"missing","remove":true}));
                expected.push("Section missing");
            }
        }
        finish_after_close(&mut d, count, |d| d.draw_frame(vec![], true));
        for &message in &expected {
            assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains(message)));
            d.frame(vec![]);
            d.frame(escape());
        }
        assert!(d.app.dialog == Dialog::None);
        assert_eq!(footer(&mut d), *expected.last().unwrap());
        assert_eq!(std::fs::read(path).unwrap(), b"original");
        assert!(!d.draw_frame(vec![], true));
    }
}

#[test]
fn failed_export_survives_another_failure_in_one_frame() {
    let mut d = fresh_song();
    let path = d.dir.path().join("occupied.wav");
    std::fs::write(&path, b"original").unwrap();
    d.export_wav(path.clone());
    assert!(d.app.exporting);
    let occupied = d.dir.path().join("occupied.phlp");
    std::fs::write(&occupied, b"previous song").unwrap();
    d.app
        .send(json!({"op":"save_song","path":occupied,"overwrite":false}));
    let (send, events) = std::sync::mpsc::channel();
    for _ in 0..2 {
        let result = d
            .app
            .bridge
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        send.send(result).unwrap();
    }
    let original = std::mem::replace(&mut d.app.bridge.events, events);
    assert!(d.draw_frame(escape(), true));
    d.app.bridge.events = original;
    assert!(!d.app.bridge.unsettled() && !d.app.exporting);
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("WAV export failed")));
    assert!(!d.app.status.contains("Exporting"));
    assert!(d.draw_frame(vec![], true));
    d.frame(escape());
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save song failed")));
    assert!(d.draw_frame(escape(), true));
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save song failed")));
    d.frame(escape());
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(std::fs::read(path).unwrap(), b"original");
    assert_eq!(std::fs::read(occupied).unwrap(), b"previous song");
}
