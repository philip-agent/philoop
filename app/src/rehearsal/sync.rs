//! A peer's committed score remains authoritative even if playback rejects it.
use super::*;

impl Desktop {
    fn followed(&self, sequence: u32, stereo: bool) {
        let state = self.status();
        let song = self.app.song.as_ref().unwrap();
        assert_eq!(state["token"], song.token);
        assert!(song.token.ends_with(&format!(".{sequence}")));
        assert_eq!(state["blocked"], false);
        assert_eq!(state["pending"], 0);
        assert_eq!(state["version"], state["saved"]);
        assert!(!self.app.reloading && !self.app.pending());
        assert_eq!(self.app.save_label, "Saved");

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
    }
}

#[test]
fn mixer_edits_preserve_overlapping_paint_order_and_pick_the_top_note() {
    let mut d = Desktop::open("0", Output::Manual);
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
    let note = json!({"instrument":"p","pitch":60,"velocity":95,"span":[24000,30000]});
    fixtures::edit(d.dir.path(), json!([{"path":["notes","z"],"value":note}])).unwrap();
    d.wait_for_layout(1);
    let mut local = note;
    local["op"] = json!("note");
    local["id"] = json!("");
    d.app.send(local);
    d.saved();
    let top = d.app.canvas.ids.iter().next().unwrap().clone();
    let order = |d: &Desktop| {
        d.app.song.as_ref().unwrap().tracks[track]
            .visible(24000, 24001)
            .map(|n| n.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&d), ["hit", "z", top.as_str()]);
    d.app
        .send(json!({"op":"track","track":"backing","field":"mute","value":true}));
    d.saved();
    d.peer("keys", "0.5");
    assert_eq!(order(&d), ["hit", "z", top.as_str()]);
    d.app.canvas.ids.clear();
    d.click(d.app.probes.note);
    assert_eq!(d.app.canvas.ids.len(), 1);
    assert!(d.app.canvas.ids.contains(&top));
    d.key(Key::ArrowUp, Modifiers::NONE);
    d.saved();
    let score = &philoop::snapshot(&d.dir.path().join("test.sqlite"), None).unwrap()["score"];
    assert_eq!(score["notes"][&top]["pitch"], 61);
    for id in ["hit", "z"] {
        assert_eq!(score["notes"][id]["pitch"], 60);
    }
}

#[test]
fn unavailable_workspace_reports_once_until_verified_reopen_or_switch() {
    let mut d = Desktop::open("0", Output::Manual);
    let first = d.dir.path().join("test.sqlite");
    let second = d.dir.path().join("other.sqlite");
    let moved = d.dir.path().join("unavailable.sqlite");
    // Philoop blocks the disconnected writer. Recovery is an explicit
    // verified reopen, never a silent retry of an uncertain write.
    for (i, path) in [&first, &first, &second].into_iter().enumerate() {
        if i > 0 {
            let cmd = if i == 1 {
                json!({"op":"open","path":path})
            } else {
                json!({"op":"new","playlist":false,"path":path,"seconds":1})
            };
            d.app.send(cmd);
            d.wait(|app| !app.opening() && app.control.is_some());
            assert_eq!(d.status()["blocked"], false);
        }
        let token = d.status()["token"].clone();
        std::fs::rename(path, &moved).unwrap();
        let failure = d.wait_for_error();
        assert!(!failure.is_empty());
        assert_eq!(d.status()["blocked"], true);
        assert_eq!(d.app.save_label, "Save unconfirmed");
        d.app.dialog = Dialog::None;
        for _ in 0..4 {
            thread::sleep(Duration::from_millis(55));
            d.frame(vec![]);
            d.check();
            assert!(d.app.failures.waiting.is_empty());
        }
        assert!(!path.exists());
        std::fs::rename(&moved, path).unwrap();
        assert_eq!(philoop::snapshot(path, None).unwrap()["token"], token);
    }
}

#[test]
fn structural_reset_replaces_the_complete_display_before_replay() {
    let mut d = Desktop::open("layout", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0], [1., 0.75]);
    fixtures::edit(
        d.dir.path(),
        json!([
         {"path":["tracks","one","gain"],"value":0.3},
         {"path":["tracks","one","name"],"value":"Swapped"},
         {"path":["clips","mono","span"],"value":[0,256]},
         {"path":["regions"],"value":{"intro":[0,256]}},
         {"path":["tracks","two"]},
         {"path":["tracks","three"],"value":{}}
        ]),
    )
    .unwrap();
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
fn invalid_peer_layout_cannot_partially_commit_gain() {
    let mut d = Desktop::open("layout", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0], [1., 0.75]);
    let gain = json!({"path":["tracks","one","gain"],"value":0.3});
    let root = d.dir.path();
    let path = root.join("test.sqlite");
    let before = philoop::snapshot(&path, None).unwrap();
    let error = fixtures::edit(root, json!([gain,{"path":["clips","stereo"]}])).unwrap_err();
    assert!(format!("{error:#}").contains("channel"), "{error:#}");
    assert_eq!(philoop::snapshot(&path, None).unwrap(), before);
    fixtures::edit(root, json!([gain])).unwrap();
    d.wait_for_layout(1);
    d.followed(1, true);
    assert!((d.pull(128)[127][0] - 0.3).abs() < 1e-6);
}
