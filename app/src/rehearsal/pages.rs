use super::*;

pub(super) mod motion;

/// After Hours, the Playlist demo, at its 120 BPM: a bar is 96,000 frames.
pub(super) fn open() -> Desktop {
    open_with(Output::Manual)
}
pub(super) fn open_with(output: Output) -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let app=Studio::start(&ctx,json!({"op":"new","demo":true,"playlist":true,"bpm":120,"path":dir.path().join("test.sqlite")}),output).unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    d.frame(vec![]);
    d
}
/// Where a control or a menu item was last drawn: a probe of the windows
/// and dialogs, or of FL Studio's controls.
pub(super) fn at(d: &Desktop, key: &str) -> Pos2 {
    d.app
        .pages
        .probes
        .get(key)
        .copied()
        .or_else(|| controls::probe(&d.app.ctx, key))
        .unwrap_or_else(|| panic!("Missing {key}"))
}
/// Clicks a main menu's title, then one of its items, as `item-<key>`.
pub(super) fn menu(d: &mut Desktop, title: &str, item: &str) {
    click(d, &format!("menu-{title}"));
    // Egui places a new menu in the frame after it opens.
    d.frame(vec![]);
    d.frame(vec![]);
    click(d, &format!("item-{item}"));
}
pub(super) fn click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.motion(at);
    d.button(at, true);
    d.button(at, false);
    d.frame(vec![]);
    d.check();
}
/// Two quick clicks.
pub(super) fn double_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.motion(at);
    for pressed in [true, false, true, false] {
        d.button(at, pressed);
    }
    d.frame(vec![]);
    d.check();
}
pub(super) fn token(d: &Desktop) -> String {
    d.app.song.as_ref().unwrap().token.clone()
}
pub(super) fn settle(d: &mut Desktop, old: &str) {
    d.wait(|s| {
        !s.bridge.unsettled()
            && !s.reloading
            && !s.pending()
            && s.song.as_ref().unwrap().token != old
    });
    d.frame(vec![]);
    d.check();
}
/// Wait until the desktop shows the revision a peer saved last.
fn follow(d: &mut Desktop, token: &Value) {
    d.wait(|s| {
        !s.bridge.unsettled()
            && !s.reloading
            && !s.pending()
            && s.song.as_ref().unwrap().token == *token
    });
    d.frame(vec![]);
    d.check();
}
fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}
pub(super) fn saved(d: &mut Desktop) {
    d.wait(|s| !s.pending() && !s.reloading && !s.bridge.unsettled());
    d.frame(vec![]);
}
fn pause(d: &mut Desktop) {
    for _ in 0..24 {
        d.frame(vec![]);
    }
}

#[test]
fn a_playlist_song_shows_its_channels_patterns_and_clips() {
    let mut d = open();
    let view = &data(&d).view;
    // After Hours in FL Studio's model: three drum Samplers and the four
    // Starter voices, each on an insert named after it.
    let rack: Vec<_> = view
        .rack
        .iter()
        .map(|c| (c.id.as_str(), c.name.as_str(), c.sampler, c.insert.as_str()))
        .collect();
    assert_eq!(
        rack,
        [
            ("kick", "Kick", true, "1"),
            ("snare", "Snare", true, "2"),
            ("hat", "Hat", true, "3"),
            ("keys", "Glass Keys", false, "4"),
            ("pad", "Velvet Pad", false, "5"),
            ("bass", "Sub Bass", false, "6"),
            ("pluck", "Ripple Arp", false, "7"),
        ]
    );
    let mixer: Vec<_> = view
        .mixer
        .iter()
        .map(|m| (m.key.as_str(), m.name.as_str()))
        .collect();
    assert_eq!(
        mixer,
        [
            ("backing", "Master"),
            ("1", "Kick"),
            ("2", "Snare"),
            ("3", "Hat"),
            ("4", "Glass Keys"),
            ("5", "Velvet Pad"),
            ("6", "Sub Bass"),
            ("7", "Ripple Arp"),
        ]
    );
    assert_eq!(view.mixer[4].effects, [("colour".into(), "patch".into())]);
    // Glass and Pocket, each a bar long, eight clips each.
    let patterns: Vec<_> = view
        .patterns
        .iter()
        .map(|p| (p.name.as_str(), p.length, p.clips))
        .collect();
    assert_eq!(patterns, [("Glass", 3840, 8), ("Pocket", 3840, 8)]);
    assert_eq!(view.clips.len(), 16);
    let turn = view.markers.iter().find(|m| m.name == "Turn").unwrap();
    assert_eq!((turn.tick, turn.frame), (15360, 384000));
    // The mixer strips are Master and the inserts, in order.
    let s = d.app.song.as_ref().unwrap();
    let strips: Vec<_> = s.tracks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(strips, ["backing", "1", "2", "3", "4", "5", "6", "7"]);
    motion::Film("summary", 0).snap(&mut d, "After Hours · channels, patterns and clips");
    // Selecting a channel picks its insert for Sound source and controls.
    d.app.select_channel("keys");
    d.frame(vec![]);
    let s = d.app.song.as_ref().unwrap();
    let strip = d.app.track(s);
    assert_eq!(s.tracks[strip].id, "4");
    assert_eq!(s.tracks[strip].instrument.as_deref(), Some("keys"));
    // A song with clips on the Playlist opens in SONG, and Space plays it
    // as a fresh render does.
    assert_eq!(d.app.fl.mode, crate::fl::Mode::Song);
    let reference = d.reference();
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(9600), &reference[..9600]);
    d.space();
    assert!(!d.app.playing);
}

#[test]
fn project_settings_regroup_bars_until_undo() {
    let mut d = open();
    let path = d.dir.path().join("test.sqlite");
    let original = d.reference();
    // Like FL Studio, the End sits on a bar line of the meter. One beat
    // lasts 24,000 frames at 120 BPM.
    let end = |d: &Desktop| d.app.song.as_ref().unwrap().frames;
    let before = end(&d);
    assert_eq!(before % (4 * 24000), 0);
    let mut film = motion::Film("meter", 0);
    menu(&mut d, "OPTIONS", "project-settings");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.app.dialog == Dialog::Settings);
    // Each choice applies at once and leaves the settings open.
    click(&mut d, "meter-beats");
    film.snap(&mut d, "Project settings · beats per bar");
    let t = token(&d);
    click(&mut d, "meter-beats-3");
    settle(&mut d, &t);
    assert!(d.app.dialog == Dialog::Settings);
    let waltz = philoop_music::Meter::try_from([3, 4]).unwrap();
    assert_eq!(d.app.song.as_ref().unwrap().meter, waltz);
    let saved = philoop::snapshot(&path, None).unwrap();
    assert_eq!(saved["score"]["meter"], json!([3, 4]));
    assert_eq!(end(&d) % (3 * 24000), 0);
    assert!(original == d.render(before));
    // A pattern is as long as the bars its notes reach, in the new meter.
    let glass = |d: &Desktop| {
        data(d)
            .view
            .patterns
            .iter()
            .find(|p| p.name == "Glass")
            .unwrap()
            .length
    };
    assert_eq!(glass(&d), waltz.bar() * 2);
    film.snap(&mut d, "3/4 applied · the End on a bar line, same audio");
    let t = token(&d);
    click(&mut d, "meter-unit");
    click(&mut d, "meter-unit-8");
    settle(&mut d, &t);
    let eighths = philoop_music::Meter::try_from([3, 8]).unwrap();
    assert_eq!(d.app.song.as_ref().unwrap().meter, eighths);
    assert_eq!(end(&d) % (3 * 12000), 0);
    assert_eq!(glass(&d), eighths.bar() * 3);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
    for _ in 0..2 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }
    assert_eq!(
        d.app.song.as_ref().unwrap().meter,
        philoop_music::Meter::default()
    );
    assert!(philoop::snapshot(&path, None).unwrap()["score"]
        .get("meter")
        .is_none());
    assert_eq!(glass(&d), 3840);
    assert_eq!(end(&d), before);
    assert!(original == d.reference());
}

#[test]
fn a_new_meter_keeps_playback_running() {
    let mut d = open();
    let reference = d.reference();
    d.space();
    compare(&d.pull(4800), &reference[..4800]);
    let t = token(&d);
    d.app
        .page_write(json!({"op":"arrange","edits":[{"path":["meter"],"value":[6,8]}]}));
    settle(&mut d, &t);
    assert!(d.app.playing);
    assert_eq!(d.status()["playing"], true);
    compare(&d.pull(4800), &reference[4800..9600]);
    assert!(d.app.playing);
    d.space();
}

#[test]
fn the_tempo_drags_scrolls_and_types_like_fl_studio() {
    let mut d = open();
    let path = d.dir.path().join("test.sqlite");
    let score = || philoop::snapshot(&path, None).unwrap()["score"].clone();
    let beat = |bpm: Value, beats: u64| {
        philoop_music::beat_frame(&json!({"tempo":[[0, bpm]]}), 48000, &json!(beats)).unwrap()
    };
    let bpm = |d: &Desktop| d.app.song.as_ref().unwrap().bpm.clone();
    // A recording on bar 3, and After Hours' Turn marker on bar 5.
    let wav = d.dir.path().join("hit.wav");
    std::fs::write(
        &wav,
        philoop::listen::wav(48000, &[[0.25, -0.5]; 12000], false).unwrap(),
    )
    .unwrap();
    let t = token(&d);
    d.app
        .page_write(json!({"op":"import","path":wav,"start":beat(json!(120), 8)}));
    settle(&mut d, &t);
    let before = score();
    let clip = before["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    let turn = 4 * philoop_music::playlist::BAR;
    assert_eq!(before["playlist"]["markers"]["Turn"], turn);
    let tempo = d.app.pages.probes["tempo"];
    // Drag up, one BPM for every four points, as on every number display.
    // It saves once, on release.
    let t = token(&d);
    d.motion(tempo);
    d.button(tempo, true);
    d.motion(tempo - vec2(0., 20.));
    d.motion(tempo - vec2(0., 40.));
    assert_eq!(token(&d), t);
    d.button(tempo - vec2(0., 40.), false);
    settle(&mut d, &t);
    assert_eq!(bpm(&d), "130");
    let after = score();
    assert_eq!(after["tempo"], json!([[0, 130]]));
    // Like FL Studio, the marker and the recording stay on their bars, and
    // the recording keeps its length. The marker counts ticks.
    assert_eq!(after["playlist"]["markers"]["Turn"], turn);
    let marker = data(&d).view.markers.iter().find(|m| m.name == "Turn");
    assert_eq!(marker.map(|m| m.frame), Some(beat(json!(130), 16)));
    let start = beat(json!(130), 8);
    assert_eq!(after["clips"][&clip]["span"], json!([start, start + 12000]));
    // Esc during a drag keeps the tempo.
    let t = token(&d);
    pause(&mut d);
    d.button(tempo, true);
    d.motion(tempo - vec2(0., 30.));
    d.key(Key::Escape, Modifiers::NONE);
    d.motion(tempo - vec2(0., 40.));
    d.button(tempo - vec2(0., 40.), false);
    (0..40).for_each(|_| d.frame(vec![]));
    assert_eq!((token(&d), bpm(&d)), (t.clone(), "130".into()));
    // Each turn of the wheel is a BPM. A pause in turning saves them as
    // one edit.
    d.motion(tempo);
    for _ in 0..2 {
        d.frame(vec![Input::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0., 1.),
            modifiers: Modifiers::NONE,
        }]);
    }
    assert_eq!(token(&d), t);
    settle(&mut d, &t);
    assert_eq!(bpm(&d), "132");
    // Double-click to type one, with up to three decimals.
    let t = token(&d);
    pause(&mut d);
    double_click(&mut d, "tempo");
    d.frame(vec![]);
    d.frame(vec![Input::Text("98.5".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(bpm(&d), "98.5");
    // Ctrl+Z undoes one gesture at a time, the recording too.
    for expected in ["132", "130", "120"] {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
        assert_eq!(bpm(&d), expected);
    }
    let undone = score();
    assert_eq!(undone["playlist"], before["playlist"]);
    assert_eq!(undone["clips"], before["clips"]);
}

#[test]
fn a_new_tempo_plays_on_from_the_same_beat() {
    let mut d = open();
    d.space();
    d.wait(|s| s.playing && !s.pending());
    d.pull(48000);
    d.wait(|s| s.position >= 48000);
    let at = d.app.position;
    // Drag the tempo from 120 to 130 BPM while the song plays.
    let t = token(&d);
    let tempo = d.app.pages.probes["tempo"];
    d.motion(tempo);
    d.button(tempo, true);
    d.motion(tempo - vec2(0., 20.));
    d.motion(tempo - vec2(0., 40.));
    d.button(tempo - vec2(0., 40.), false);
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "130");
    // Like FL Studio, it plays on from the same beat at the new tempo.
    d.wait(|s| s.playing && !s.pending() && !s.control.as_ref().unwrap().preparing());
    let from = d.app.position;
    assert!(from.abs_diff(at * 120 / 130) <= 1, "{at} {from}");
    compare(&d.pull(4800), &d.render(from + 4800)[from as usize..]);
    // Stop returns to where playback began.
    d.space();
    assert!(!d.app.playing);
    assert_eq!(d.app.position, 0);
}

#[test]
fn export_keeps_cuts_or_wraps_the_echo_after_the_end() {
    const BAR: usize = 96000;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let app = Studio::start(
        &Context::default(),
        json!({"op":"new","playlist":true,"bpm":120,"path":path}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    // A note of Glass Keys on the last sixteenth echoes past the End of the
    // one-bar song.
    let mut peer = philoop::Desk::default();
    let mut call = |cmd: Value| peer.request(&cmd, false).unwrap();
    let v = call(json!({"op":"open","path":path}));
    let v = call(
        json!({"op":"add_channel","token":v["token"],"kind":"instrument","voice":"Glass Keys"}),
    );
    let v = call(
        json!({"op":"notes","token":v["token"],"pattern":"pattern-1","set":{"last":
        {"channel":"glass-keys","tick":3600,"duration":240,"pitch":72,"velocity":110}}}),
    );
    let v = call(json!({"op":"place","token":v["token"],"pattern":"pattern-1","track":1,"tick":0}));
    follow(&mut d, &v["token"]);
    assert_eq!(d.app.song.as_ref().unwrap().frames, BAR as u64);
    // Keep is the default.
    let keep = d.dir.path().join("keep.wav");
    d.export_wav(keep.clone());
    d.wait(|a| !a.exporting);
    let kept = wav(&keep);
    assert!(kept.len() > BAR + 4800, "{}", kept.len());
    assert_eq!(kept[..BAR], d.reference()[..]);
    // Wrap is remembered for the next export. The file is the song as
    // Repeat plays it once the echoes of earlier passes have come around.
    let looped = d.dir.path().join("loop.wav");
    d.app.probes.wav_path = Some(looped.clone());
    d.key(Key::E, Modifiers::COMMAND);
    d.frame(vec![]);
    click(&mut d, "tail-wrap");
    click(&mut d, "export-wav");
    d.wait(|a| !a.exporting);
    let wrapped = wav(&looped);
    assert_eq!(wrapped.len(), BAR);
    compare(&wrapped, &d.looped([0, BAR as u64], 16 * BAR)[15 * BAR..]);
    // The echo is longer than the song, so it wraps more than once.
    assert!(kept.len() > 2 * BAR);
    let mut sum = kept[..BAR].to_vec();
    for (i, x) in kept[BAR..].iter().enumerate() {
        sum[i % BAR][0] += x[0];
        sum[i % BAR][1] += x[1];
    }
    for (i, (frame, x)) in wrapped.iter().zip(&sum).enumerate() {
        let silence = philoop_music::length::SILENCE;
        assert!(
            (0..2).all(|c| (frame[c] - x[c]).abs() <= silence),
            "frame {i}"
        );
    }
    assert_eq!(d.app.tail, philoop_music::length::Tail::Wrap);
    let cut = d.dir.path().join("cut.wav");
    d.app.probes.wav_path = Some(cut.clone());
    d.key(Key::E, Modifiers::COMMAND);
    d.frame(vec![]);
    click(&mut d, "tail-cut");
    click(&mut d, "export-wav");
    d.wait(|a| !a.exporting);
    assert_eq!(wav(&cut), kept[..BAR]);
    // A selection has the same choice. Cut exports it exactly.
    d.app.set_range(Some([BAR as u64 / 2, BAR as u64 + 4800]));
    let part = d.dir.path().join("part.wav");
    d.export_wav(part.clone());
    d.wait(|a| !a.exporting);
    assert_eq!(wav(&part), kept[BAR / 2..BAR + 4800]);
    // Keep lets the echo finish after it, as the song does.
    let rest = d.dir.path().join("rest.wav");
    d.app.probes.wav_path = Some(rest.clone());
    d.key(Key::E, Modifiers::COMMAND);
    d.frame(vec![]);
    click(&mut d, "tail-keep");
    click(&mut d, "export-wav");
    d.wait(|a| !a.exporting);
    assert_eq!(wav(&rest), kept[BAR / 2..]);
}

fn wav(path: &std::path::Path) -> Vec<[f32; 2]> {
    let samples: Vec<f32> = hound::WavReader::open(path)
        .unwrap()
        .samples::<f32>()
        .map(Result::unwrap)
        .collect();
    samples.chunks(2).map(|x| [x[0], x[1]]).collect()
}

#[test]
fn marker_leaves_running_loop_unchanged() {
    let mut d = open();
    let reference = d.reference();
    let before = token(&d);
    d.app
        .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(1024), &reference[672000..673024]);
    // A marker only labels time, so the loop keeps playing through the
    // save. It counts ticks: beat 28 is frame 672,000 at 120 BPM.
    d.app.page_write(json!({"op":"arrange","edits":[
        {"path":["playlist","markers","Last"],"value":28 * 960}
    ]}));
    settle(&mut d, &before);
    assert_eq!(data(&d).playlist.markers["Last"], 28 * 960);
    let last = data(&d).view.markers.iter().find(|m| m.name == "Last");
    assert_eq!(last.map(|m| m.frame), Some(672000));
    compare(&d.pull(3072), &reference[673024..676096]);
    compare(&d.pull(4096), &d.looped([672000, 676096], 8192)[4096..]);
}

#[test]
fn musician_shortcuts_follow_agent_take_and_leave_parent_intact() {
    let mut d = open();
    let parent = d.dir.path().join("test.sqlite");
    let child = d.dir.path().join("idea.sqlite");
    let prior = philoop::snapshot(&parent, None).unwrap();
    let mut agent = philoop::Desk::default();
    let mut call = |cmd: Value| agent.request(&cmd, false).unwrap();
    let original = call(json!({"op":"open","path":parent}));
    call(json!({"op":"branch_take","token":original["token"],"path":child}));
    let idea = call(json!({"op":"open","path":child}));
    let head = &idea["token"];
    // The agent rides the Kick insert's fader.
    call(json!({"op":"start_monitor","token":head,"visits":[[672000,676096]],"repeat":true}));
    call(
        json!({"op":"audition","token":head,"gesture":"one","edits":[{"path":["tracks","1","gain"],"value":0.29}]}),
    );
    call(json!({"op":"pull","frames":4096,"token":head}));
    let done = call(json!({"op":"commit","token":head,"gesture":"one"}));
    for (key, expected) in [(Key::Z, &idea["score"]), (Key::Y, &done["score"])] {
        d.app.send(json!({"op":"open","take":true,"path":child}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        d.frame(vec![]);
        let current = token(&d);
        assert_eq!(d.app.pages.history(key == Key::Z), Some(current.clone()));
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &current);
        let changed = philoop::snapshot(&child, None).unwrap();
        assert_eq!(&changed["score"], expected);
        let stable = philoop::snapshot(&parent, None).unwrap();
        assert_eq!(stable["token"], prior["token"]);
        assert_eq!(stable["score"], prior["score"]);
        eprintln!(
            "Agent take {key:?} {} kick {}, unchanged parent {}",
            token(&d),
            expected["tracks"]["1"]["gain"],
            prior["token"]
        );
    }
}

#[test]
fn proof_discovery_keeps_playback() {
    let mut d = open();
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let epoch = d.status()["epoch"].clone();
    let first = d.reference();
    compare(&d.pull(256), &first[..256]);
    let old = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(
        &json!({"op":"open","path":d.dir.path().join("test.sqlite")}),
        false,
    )
    .unwrap();
    peer.request(
        &json!({"op":"branch_take","path":d.dir.path().join("NewIdea.sqlite"),"token":old}),
        false,
    )
    .unwrap();
    d.wait(|s| {
        s.song
            .as_ref()
            .is_some_and(|song| song.links[0]["name"] == "NewIdea.sqlite")
    });
    assert_eq!(token(&d), old);
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(2048), &first[256..2304]);
}

#[test]
fn paired_eq_undo_after_reopening() {
    let mut d = open();
    let parent = d.dir.path().join("test.sqlite");
    let mut client = philoop::Desk::default();
    let mut call = |cmd: Value| client.request(&cmd, false).unwrap();
    let base = call(json!({"op":"open","path":parent}));
    let pair = call(json!({"op":"fork","paired":true,"token":base["token"]}));
    let player = std::path::PathBuf::from(pair["workspace"].as_str().unwrap());
    let peer = pair["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["role"] == "agent")
        .unwrap();
    let agent = parent.with_file_name(peer["name"].as_str().unwrap());
    let own = call(json!({"op":"insert","token":pair["token"],"insert":1,"gain":0.33}));
    let idea = call(json!({"op":"open","path":agent}));
    // The agent turns down the Colour lowpass on Glass Keys three times.
    let eq = |hz: u64| json!({"op":"arrange","edits":[{"path":["effects","colour","graph","nodes","Brightness","value"],"value":hz}]});
    let done = call(
        json!({"op":"sequence","token":idea["token"],"operations":[eq(2000),eq(800),eq(400)]}),
    );
    assert_eq!(done["receipts"].as_array().unwrap().len(), 3);
    let mut film = motion::Film("eq", 0);
    for (key, hz) in [(Key::Z, 800), (Key::Z, 2000), (Key::Y, 800), (Key::Y, 400)] {
        d.app.send(json!({"op":"open","take":true,"path":agent}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        d.frame(vec![]);
        let prior = token(&d);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &prior);
        let saved = philoop::snapshot(&agent, None).unwrap();
        assert_eq!(
            saved["score"]["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"],
            hz
        );
        assert_eq!(
            philoop::snapshot(&parent, None).unwrap()["score"],
            base["score"]
        );
        assert_eq!(
            philoop::snapshot(&player, None).unwrap()["score"],
            own["score"]
        );
        eprintln!("eq frame {} Ctrl+{key:?} {hz} Hz", film.1);
        film.snap(
            &mut d,
            &format!("Reopened agent take · Ctrl+{key:?} · {hz} Hz · player and main unchanged"),
        );
    }
}
