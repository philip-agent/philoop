//! Real file-based v1 workspaces. Exercise the same confirmation window and
//! transport handlers as the desktop without starting a window system.
use super::*;

impl Desktop {
    pub(super) fn unchanged(&self) {
        let root = self.dir.path();
        assert!(
            std::fs::read(root.join("test.sqlite")).unwrap()
                == std::fs::read(root.join("before.bin")).unwrap(),
            "legacy database changed"
        );
        assert_eq!(self.status()["schema"], 1);
        assert_eq!(self.status()["upgrade_authorized"], false);
    }

    fn prompt(&mut self) -> String {
        self.inspect(|_| ());
        self.frame(vec![]);
        self.check();
        assert!(self.app.upgrade.is_some(), "release was not presented");
        self.frame(vec![]);
        assert!(self.app.pending());
        assert_eq!(self.status()["pending"], 0);
        self.app.upgrade.as_ref().unwrap().id.clone()
    }

    fn decide_upgrade(&mut self, yes: bool, close: bool) {
        let pos = if yes {
            self.app.probes.accept
        } else {
            self.app.probes.decline
        }
        .center();
        self.motion(pos);
        self.button(pos, true);
        if close {
            assert!(self.close_and_release(pos));
        } else {
            self.button(pos, false);
        }
        assert!(self.app.upgrade.is_none());
    }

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

    fn propose_gain(&mut self) -> String {
        self.motion(self.level(0.5));
        self.button(self.level(0.5), true);
        self.motion(self.level(0.6));
        self.button(self.level(0.25), false);
        self.prompt()
    }
}

#[test]
fn inspection_play_export_and_cancel_do_not_touch_legacy_bytes() {
    let mut d = Desktop::open("legacy", Output::Manual);
    d.unchanged();
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
    let path = d.dir.path().join("explicit.wav");
    d.app
        .send(json!({"op":"export","path":path,"regions":[[0,1024]]}));
    d.wait(|a| a.status.contains("Exported"));
    assert!(path.is_file());
    d.app.send(json!({"op":"import","path":path,"start":10}));
    assert!(d.wait_for_error().contains("upgrade"));
    assert!(!std::fs::read_dir(d.dir.path())
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("roomful-")));
    d.app.dialog = Dialog::None;
    d.unchanged();
    // Same-value release goes through Endpin's no-op check.
    let song = d.app.song.clone().unwrap();
    d.app.control(&song.tracks[0], "gain", json!(1));
    drop(song);
    d.inspect(|_| ());
    d.frame(vec![]);
    assert!(d.app.upgrade.is_none());
    let press = d.level(0.25);
    d.button(press, true);
    d.motion(d.level(0.5));
    d.pull(128);
    assert!(d.app.upgrade.is_none());
    d.key(Key::Escape, Modifiers::NONE);
    d.button(press, false);
    assert_eq!(d.pull(128)[127][0], 0.25 + 383. / 96000.);
    d.unchanged();

    let first = d.propose_gain();
    let plan = &d.app.upgrade.as_ref().unwrap().plan;
    assert_eq!(plan["historical_inputs"], json!(["retired.wav"]));
    assert_eq!(plan["retained_in_database"], false);
    assert_eq!(d.pull(128)[127][0], (0.25 + 511. / 96000.) * 0.125);
    d.unchanged();
    d.decide_upgrade(false, false);
    d.saved();
    assert_eq!(d.pull(128)[127][0], 0.25 + 639. / 96000.);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 1.);
    assert!(d.app.playing);
    assert_ne!(first, d.propose_gain());
    d.app
        .native(json!({"op":"upgrade_choice","id":first,"approved":true}));
    d.inspect(|_| ());
    d.frame(vec![]);
    d.unchanged();
    assert!(d.app.upgrade.is_some());
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.key(Key::Escape, Modifiers::NONE);
    d.saved();
    d.unchanged();
}

#[test]
fn failed_first_save_keeps_the_original_and_exposes_the_unsaved_release() {
    let mut d = Desktop::open("legacy", Output::Manual);
    d.propose_gain();
    let original = std::fs::read(d.dir.path().join("sound.py")).unwrap();
    std::fs::write(d.dir.path().join("sound.py"), b"# changed active processor").unwrap();
    d.decide_upgrade(true, true);
    let message = d.wait_for_error();
    assert!(message.contains("sound.py"), "{message}");
    d.unchanged();
    assert!(d.draw_frame(vec![], true));
    assert!(!d.app.unconfirmed.is_empty());
    assert_eq!(d.app.unconfirmed[0]["edit"]["edits"][0]["value"], 0.125);
    std::fs::write(d.dir.path().join("sound.py"), original).unwrap();
    d.app.dialog = Dialog::None;
    assert!(d.draw_frame(vec![], true));
    assert!(matches!(d.app.dialog, Dialog::Recovery));
}

#[test]
fn first_approved_release_retains_history_only_once_and_reopens() {
    let mut d = Desktop::open("legacy", Output::Manual);
    d.space();
    d.pull(128);
    d.propose_gain();
    d.unchanged();
    d.decide_upgrade(true, true);
    d.saved();
    assert_eq!(d.status()["schema"], 2);
    assert!(d.status()["token"].as_str().unwrap().ends_with(".3"));
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    assert!(fixture(d.dir.path())
        .arg("recover")
        .status()
        .unwrap()
        .success());
    let path = d.dir.path().join("test.sqlite");
    d.app.send(json!({"op":"open","path":path}));
    d.wait(|a| !a.reloading && a.control.is_some());
    d.inspect(|_| ());
    d.frame(vec![]);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    d.space();
    let p = d.app.probes.clip;
    let q = d.shift(p, 4800.);
    d.button(p, true);
    d.motion(q);
    d.button(q, false);
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].clips[0].start, 4800);
    assert!(d.status()["token"].as_str().unwrap().ends_with(".4"));
    assert!(d.app.upgrade.is_none());
}

#[test]
fn stale_approval_cannot_follow_a_peer_change_or_a_changed_manifest() {
    let mut d = Desktop::open("legacy", Output::Manual);
    d.space();
    d.pull(128);
    let first = d.propose_gain();
    std::fs::remove_file(d.dir.path().join("retired.wav")).unwrap();
    d.decide_upgrade(true, false);
    let error = d.wait_for_error();
    assert!(error.contains("upgrade"), "{error}");
    d.unchanged();
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(d.pull(128)[127][0], 0.25 + 255. / 96000.);
    let next = d.propose_gain();
    assert_ne!(first, next);
    assert_eq!(
        d.app.upgrade.as_ref().unwrap().plan["unavailable_historical_inputs"],
        json!(["retired.wav"])
    );
    assert!(fixture(d.dir.path())
        .args(["peer", "right", "gain", "0.5"])
        .status()
        .unwrap()
        .success());
    assert!(d.wait_for_error().contains("changed"));
    assert!(d.app.upgrade.is_none());
    d.app.dialog = Dialog::None;
    d.app
        .native(json!({"op":"upgrade_choice","id":next,"approved":true}));
    d.inspect(|_| ());
    d.frame(vec![]);
    assert_eq!(d.status()["schema"], 1);
    assert!(d.status()["token"].as_str().unwrap().ends_with(".3"));
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 1.);
    assert!(d.app.playing);
}

#[test]
fn cancelling_a_clip_then_approving_a_note_keeps_the_original_audio_route() {
    let mut d = Desktop::open("legacy-missing", Output::Manual);
    d.space();
    d.pull(128);
    let p = d.app.probes.clip;
    let q = d.shift(p, 4800.);
    d.button(p, true);
    d.motion(q);
    d.button(q, false);
    d.prompt();
    assert_eq!(d.pull(128)[127][0], 0.);
    d.decide_upgrade(false, false);
    d.saved();
    d.unchanged();
    assert_eq!(d.pull(128)[127][0], 0.25 + 383. / 96000.);
    let p = d.app.probes.note;
    let q = d.shift(p, 12000.);
    d.button(p, true);
    d.motion(q);
    d.button(q, false);
    d.prompt();
    d.decide_upgrade(true, false);
    d.saved();
    assert_eq!(d.status()["schema"], 2);
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["span"][0].clone()),
        36000
    );
    assert_eq!(d.pull(128)[127][0], 0.25 + 511. / 96000.);
    assert!(d.app.playing);
}
