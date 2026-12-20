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
    assert!(!d.inspect(|s| s.prepared()));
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
