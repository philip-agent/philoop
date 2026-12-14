//! A peer's committed score remains authoritative even if playback rejects it.
use super::*;

impl Desktop {
    fn layout_edit(&self, action: &str) {
        self.unchanged();
        self.write_layout(action);
    }

    fn write_layout(&self, action: &str) {
        assert!(fixture(self.dir.path())
            .arg(action)
            .status()
            .unwrap()
            .success());
    }

    fn followed(&self, sequence: u32, stereo: bool) {
        self.unchanged();
        let state = self.status();
        let song = self.app.song.as_ref().unwrap();
        assert_eq!(state["token"], song.token);
        assert!(song.token.ends_with(&format!(".{sequence}")));
        assert_eq!(state["blocked"], false);
        assert_eq!(state["pending"], 0);
        assert_eq!(state["version"], state["saved"]);
        assert!(!self.app.reloading && !self.app.pending());
        assert_eq!(self.app.save_label, "Saved");
        assert!(self.app.upgrade.is_none());
        assert!(self.app.unconfirmed.is_empty());
        let one = song.tracks.iter().find(|t| t.id == "one").unwrap();
        assert_eq!(one.gain, 0.3);
        assert_eq!(
            self.inspect(|s| s.object("tracks", "one")["value"]["gain"].clone()),
            0.3
        );
        assert_eq!(one.clips.iter().any(|c| c.id == "stereo"), stereo);
    }

    fn wait_for_layout(&mut self, sequence: u32) {
        let suffix = format!(".{sequence}");
        self.wait(|app| !app.reloading && app.song.as_ref().unwrap().token.ends_with(&suffix));
    }

    fn layout_error(&mut self, sequence: u32) {
        let error = self.wait_for_error();
        assert!(
            error.contains("swap") && error.contains("channel"),
            "{error}"
        );
        assert!(!self.app.playing);
        assert!(!self.inspect(|s| s.prepared()));
        // The display must already reflect the durable change while the
        // musician reads the playback error, before dismissing it.
        self.followed(sequence, false);
        self.key(Key::Escape, Modifiers::NONE);
        self.check();
    }

    fn play_repaired(&mut self, mono_end: usize) {
        assert!(!self.app.playing && !self.inspect(|s| s.prepared()));
        self.space();
        let heard = self.pull(512);
        assert!(self.inspect(|s| s.prepared()));
        for (i, [left, right]) in heard.into_iter().enumerate() {
            // Swap the mixed channels, then apply the externally saved gain.
            let expected = if i < mono_end {
                [0.3, 0.225]
            } else {
                [0.225, 0.15]
            };
            assert!(
                (left - expected[0]).abs() < 1e-6 && (right - expected[1]).abs() < 1e-6,
                "frame {i} gave [{left}, {right}]"
            );
        }
        self.unchanged();
    }
}

#[test]
fn structural_reset_replaces_the_complete_display_before_replay() {
    let mut d = Desktop::open("layout", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0], [1., 0.75]);
    d.layout_edit("layout-reset");
    d.wait_for_layout(1);
    d.followed(1, true);
    let song = d.app.song.as_ref().unwrap();
    assert_eq!(
        song.tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        ["backing", "one", "three"]
    );
    let one = &song.tracks[1];
    assert_eq!(one.name, "Swapped");
    assert_eq!(one.clips.len(), 2);
    assert_eq!(one.clips.iter().find(|c| c.id == "mono").unwrap().end, 256);
    assert_eq!(song.regions.len(), 1);
    let region = &song.regions[0];
    assert_eq!((&*region.name, region.start, region.end), ("intro", 0, 256));
    d.play_repaired(256);
}

#[test]
#[ignore = "set ROOMFUL_LEGACY_ENDPIN to an Endpin 27f1596 checkout"]
fn playback_error_retains_the_committed_gain_and_repair_reprepares() {
    let mut d = Desktop::open("layout-valid", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0], [1., 0.75]);
    d.layout_edit("layout-break");
    d.layout_error(2);
    d.layout_edit("layout-repair");
    d.wait_for_layout(3);
    d.followed(3, true);
    d.play_repaired(512);
}

#[test]
#[ignore = "set ROOMFUL_LEGACY_ENDPIN to an Endpin 27f1596 checkout"]
fn gain_and_layout_repair_follow_in_separate_frames_or_one_frame() {
    for together in [false, true] {
        let mut d = Desktop::open("layout-broken", Output::Manual);
        assert!(d.app.song.as_ref().unwrap().token.ends_with(".2"));
        if together {
            // Use two public peer commits. Hold the UI until the session
            // has followed both, regardless of the file watcher's cadence.
            d.unchanged();
            let resume = d.pause_control();
            d.write_layout("layout-pair");
            resume.send(()).unwrap();
            let start = Instant::now();
            while !d.status()["token"].as_str().unwrap().ends_with(".4") {
                assert!(start.elapsed() < Duration::from_secs(10));
                // The test-only inspection message bypasses poll(). Leave
                // the owner idle for at least its 15 ms receive timeout.
                thread::sleep(Duration::from_millis(25));
            }
            d.frame(vec![]);
            d.check();
            assert!(d.app.song.as_ref().unwrap().token.ends_with(".4"));
            eprintln!(
                "Peer generations in one input frame: {}",
                d.app.control.as_ref().unwrap().generation
            );
        } else {
            d.layout_edit("layout-gain");
            d.wait_for_layout(3);
            d.followed(3, false);
            d.space();
            d.layout_error(3);
            d.layout_edit("layout-repair");
        }
        d.wait_for_layout(4);
        d.followed(4, true);
        d.play_repaired(512);
    }
}
