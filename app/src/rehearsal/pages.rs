use super::*;

mod inserts;
mod inspection;
mod motion;
mod roll;
mod scope;

pub(super) fn open() -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let app=Studio::start(&ctx,json!({"op":"new","demo":true,"playlist":true,"bpm":120,"path":dir.path().join("test.sqlite")}),Output::Manual).unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    d.frame(vec![]);
    d
}
pub(super) fn click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = *d
        .app
        .pages
        .probes
        .get(key)
        .unwrap_or_else(|| panic!("Missing {key}"));
    d.motion(at);
    d.button(at, true);
    d.button(at, false);
    d.frame(vec![]);
    d.check();
}
/// Two quick clicks, which open a clip and keep it in focus.
pub(super) fn double_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = d.app.pages.probes[key];
    d.motion(at);
    for pressed in [true, false, true, false] {
        d.button(at, pressed);
    }
    d.frame(vec![]);
    d.check();
}
/// Click a lit copy of the open clip to let go of it, a moment after any
/// earlier click so egui does not join them into a double-click. It lets
/// go once no second click can follow.
pub(super) fn let_go(d: &mut Desktop, clip: &str) {
    (0..30).for_each(|_| d.frame(vec![]));
    click(d, clip);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(d.app.open_clip(), None);
}
pub(super) fn token(d: &Desktop) -> String {
    d.app.song.as_ref().unwrap().token.clone()
}
/// What looping a clip on its own sounds like, through a separate session.
pub(super) fn looped(d: &Desktop, pattern: &str, frames: usize) -> Vec<[f32; 2]> {
    let path = d.dir.path().join("test.sqlite");
    let mut s = Session::open_native(&path, "check", philoop_music::Stop::default()).unwrap();
    let registry = philoop::starter::registry();
    s.prepare_pattern(pattern, 128, Output::Manual, registry)
        .unwrap();
    let state = s.status();
    s.command(json!({"op":"play","epoch":0,"repeat":true,"context":true,
        "version":state["version"],"expected":state["token"]}))
        .unwrap();
    s.pull(frames).unwrap()
}
fn settle(d: &mut Desktop, old: &str) {
    d.wait(|s| {
        !s.bridge.unsettled()
            && !s.reloading
            && !s.pending()
            && s.song.as_ref().unwrap().token != old
    });
    d.frame(vec![]);
    d.check();
}
#[test]
fn edit_shared_repeat_through_both_views() {
    let mut d = open();
    let t = token(&d);
    click(&mut d, "beat7");
    click(&mut d, "Playlist");
    click(&mut d, "pad-38-8");
    settle(&mut d, &t);
    let shared = d.reference();
    let t = token(&d);
    click(&mut d, "piano");
    click(&mut d, "Playlist");
    click(&mut d, "clone");
    settle(&mut d, &t);
    let saved = d.app.song.as_ref().unwrap();
    let list = &saved.pages.as_ref().unwrap().playlist;
    let variation = &list.placements["beat7"].pattern;
    assert_ne!(variation, "beat");
    let id = list.patterns[variation]
        .events
        .iter()
        .find(|(_, n)| n.pitch == 38 && n.tick == 1920)
        .unwrap()
        .0
        .clone();
    let t = token(&d);
    click(&mut d, "Playlist");
    let at = d.app.pages.probes[&format!("hit-{id}")];
    d.motion(at);
    d.button(at, true);
    let to = at + vec2(13., 0.);
    d.motion(to);
    d.button(to, false);
    settle(&mut d, &t);
    let changed = d.reference();
    assert_eq!(shared[..720000], changed[..720000]);
    assert_ne!(shared[720000..], changed[720000..]);
    for page in ["Controls", "Graph", "Glass Keys", "Playlist"] {
        click(&mut d, page);
    }
    // Let go of the clip, so Space plays the song instead of looping it.
    let_go(&mut d, "beat7");
    d.space();
    d.wait(|s| s.playing && !s.pending());
    compare(&d.pull(2048), &changed[..2048]);
    d.space();
    d.saved();
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), shared);
    let t = token(&d);
    d.key(Key::Y, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), changed);
}

#[test]
fn the_editor_has_three_depth_levels_with_a_docked_sequencer() {
    let mut d = open();
    for page in ["Playlist", "Controls", "Graph"] {
        assert!(d.app.pages.probes.contains_key(page), "{page}");
    }
    for page in ["Material", "Source"] {
        assert!(!d.app.pages.probes.contains_key(page), "{page}");
    }
    // Click Pocket to open it in the Step Sequencer. The tracks and the
    // Step Sequencer share the Playlist page.
    click(&mut d, "beat0");
    for key in [
        "head-backing",
        "head-kit",
        "beat0",
        "chord0",
        "sequencer",
        "pad-38-4",
    ] {
        assert!(d.app.pages.probes.contains_key(key), "{key}");
    }
    let pads = d.app.pages.probes["pad-38-4"];
    assert!(pads.y > d.app.pages.probes["dock-split"].y);
    assert!(d.app.pages.probes["dock-split"].y > d.app.pages.probes["beat0"].y);
    motion::Film("depth", 0).snap(&mut d, "Three depth levels and the docked editor");
    click(&mut d, "editor-toggle");
    d.app.pages.probes.remove("pad-38-4");
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("pad-38-4"));
    click(&mut d, "editor-toggle");
    assert!(d.app.pages.probes.contains_key("pad-38-4"));
    click(&mut d, "Graph");
}

#[test]
fn blocks_sit_on_the_track_that_plays_them() {
    let d = open();
    let row = |key: &str| d.app.pages.probes[key].y;
    // The kit plays Pocket and Glass Keys plays Glass.
    assert!((row("beat0") - row("beat7")).abs() < 0.5);
    assert!((row("beat0") - row("head-kit")).abs() < 1.);
    assert!((row("chord0") - row("head-backing")).abs() < 1.);
    assert!(row("head-backing") < row("head-02"));
    assert!(row("head-04") < row("head-kit"));
}

#[test]
fn clicking_a_lit_clip_lets_go() {
    let mut d = open();
    let mut film = motion::Film("focus", 0);
    // A song opens with nothing in focus, so every clip shows alike.
    assert_eq!(d.app.pages.selected_pattern(), ("", ""));
    film.snap(&mut d, "A song opens with every clip alike");
    // Clicks a moment apart, so egui does not join them into a double-click.
    // A click that lets go waits that moment too, in case a second follows.
    let apart = |d: &mut Desktop| (0..30).for_each(|_| d.frame(vec![]));
    click(&mut d, "chord3");
    assert_eq!(d.app.pages.selected_pattern(), ("chord", "chord3"));
    film.snap(&mut d, "Every Glass copy lights up and other clips fade");
    apart(&mut d);
    // Any lit copy lets go, not only the one clicked first.
    click(&mut d, "chord4");
    apart(&mut d);
    assert_eq!(d.app.pages.selected_pattern(), ("", ""));
    film.snap(&mut d, "No clip in focus, so every clip shows alike");
    // An unlit clip takes the focus from the clip in focus.
    click(&mut d, "chord4");
    apart(&mut d);
    click(&mut d, "beat2");
    assert_eq!(d.app.pages.selected_pattern(), ("beat", "beat2"));
    apart(&mut d);
    // A double-click shows the hidden editor and keeps the clip in focus,
    // even on a lit copy.
    click(&mut d, "editor-toggle");
    d.app.pages.probes.remove("pad-38-4");
    apart(&mut d);
    assert!(!d.app.pages.probes.contains_key("pad-38-4"));
    double_click(&mut d, "beat5");
    assert_eq!(d.app.pages.selected_pattern(), ("beat", "beat5"));
    assert!(d.app.pages.probes.contains_key("pad-38-4"));
    apart(&mut d);
    // Its highlighted name in the MIDI clip list lets go the same way. A
    // click on the name picks the clip again, for every copy.
    click(&mut d, "bank-beat");
    apart(&mut d);
    assert_eq!(d.app.pages.selected_pattern(), ("", ""));
    click(&mut d, "bank-beat");
    assert_eq!(d.app.pages.selected_pattern(), ("beat", ""));
    apart(&mut d);
    // Its copies are lit, so clicking one lets go too.
    click(&mut d, "beat6");
    apart(&mut d);
    assert_eq!(d.app.pages.selected_pattern(), ("", ""));
    click(&mut d, "bank-beat");
    apart(&mut d);
    // Clicking a selected audio clip again lets go of it and of the MIDI
    // clip behind it.
    let file = d.dir.path().join("sound.wav");
    std::fs::write(
        &file,
        philoop::listen::wav(48000, &vec![[0.125; 2]; 48000], false).unwrap(),
    )
    .unwrap();
    let t = token(&d);
    d.app.send(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    let s = d.app.song.as_ref().unwrap();
    let key = format!("clip-{}", s.tracks.last().unwrap().clips[0].id);
    click(&mut d, &key);
    assert!(!d.app.pages.selected_audio().is_empty());
    apart(&mut d);
    click(&mut d, &key);
    apart(&mut d);
    assert_eq!(d.app.pages.selected_audio(), "");
    assert_eq!(d.app.pages.selected_pattern(), ("", ""));
    // A double-click on it keeps it selected.
    click(&mut d, &key);
    apart(&mut d);
    double_click(&mut d, &key);
    apart(&mut d);
    assert!(!d.app.pages.selected_audio().is_empty());
}

#[test]
fn the_step_sequencer_shows_every_note_the_piano_roll_does() {
    use philoop_music::playlist::{Note, STEP};
    let mut d = open();
    click(&mut d, "beat0");
    let list = &data(&d).playlist;
    let pads: Vec<u8> = list
        .samplers
        .values()
        .flat_map(|s| s.pads.keys().copied())
        .collect();
    let lost = (40..=127).find(|k| !pads.contains(k)).unwrap();
    let (kick, on) = list.patterns["beat"]
        .events
        .iter()
        .find(|(_, n)| n.pitch == 36 && n.tick >= STEP && n.tick % STEP == 0)
        .map(|(k, n)| (k.clone(), *n))
        .unwrap();
    let note = |pitch, tick, velocity| Note {
        tick,
        duration: STEP,
        pitch,
        velocity,
        pan: 0,
    };
    // A note with no pad, a grace note a quarter step before the snare on
    // step 4, and a kick played a quarter step early.
    let path = |event: &str| json!(["playlist", "patterns", "beat", "events", event]);
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":path("lost"),"value":note(lost, 2 * STEP, 90)},
        {"path":path("flam"),"value":note(38, 4 * STEP - STEP / 4, 60)},
        {"path":path(&kick),"value":note(36, on.tick - STEP / 4, on.velocity)},
    ]}));
    settle(&mut d, &t);
    d.app
        .pages
        .probes
        .retain(|k, _| !k.starts_with("step-hit-"));
    d.frame(vec![]);
    let probes = &d.app.pages.probes;
    // The note without a pad gets its own row, though it makes no sound.
    assert!(probes.contains_key(&format!("pad-{lost}-2")));
    // Both hits of the flam sit in the snare's step, the grace note first.
    let cell = probes["pad-38-5"].x - probes["pad-38-4"].x;
    let snare = probes["pad-38-4"];
    for key in ["38-4", "flam"] {
        assert!((probes[&format!("step-hit-{key}")].x - snare.x).abs() < cell / 2.);
    }
    assert!(probes["step-hit-flam"].x < probes["step-hit-38-4"].x);
    // The early kick stays on its own step, left of center.
    let beat = probes[&format!("pad-36-{}", on.tick / STEP)];
    let early = probes[&format!("step-hit-{kick}")];
    assert!(early.x < beat.x && beat.x - early.x < cell / 2.);
    motion::Film("steps", 0).snap(&mut d, "A flam, an early kick and a note without a pad");
    // One click clears the snare's step, flam and all, and one undo brings
    // both hits back.
    let t = token(&d);
    click(&mut d, "pad-38-4");
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["beat"].events;
    assert!(!events.contains_key("38-4") && !events.contains_key("flam"));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["beat"].events;
    assert!(events.contains_key("38-4") && events.contains_key("flam"));
}

#[test]
fn drag_a_hit_up_or_down_to_change_its_velocity() {
    let mut d = open();
    click(&mut d, "beat0");
    let velocity = |d: &Desktop| data(d).playlist.patterns["beat"].events["38-4"].velocity;
    assert_eq!(velocity(&d), 105);
    let original = d.reference();
    // Fifteen points up is fifteen steps of velocity, and the snare is louder.
    let t = token(&d);
    drag(&mut d, "pad-38-4", vec2(0., -15.));
    settle(&mut d, &t);
    assert_eq!(velocity(&d), 120);
    assert!(d.reference() != original);
    // Far down stops at the softest hit.
    let t = token(&d);
    drag(&mut d, "pad-38-4", vec2(0., 200.));
    settle(&mut d, &t);
    assert_eq!(velocity(&d), 1);
    // Escape cancels a drag in progress.
    let a = d.app.pages.probes["pad-38-4"];
    d.motion(a);
    d.button(a, true);
    d.motion(a - vec2(0., 40.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(a - vec2(0., 40.), false);
    saved(&mut d);
    assert_eq!(velocity(&d), 1);
    // Each drag is one edit, so undo goes back one drag.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(velocity(&d), 120);
}

#[test]
fn overlapping_blocks_share_their_track_row() {
    let mut d = open();
    let probes = |d: &Desktop, key: &str| d.app.pages.probes[key];
    let heads = ["head-backing", "head-02", "head-kit"].map(|k| probes(&d, k));
    // Drag the last Glass one beat earlier, so it overlaps the one before.
    let beat = (probes(&d, "bar-2").x - probes(&d, "bar-1").x) / 4.;
    let t = token(&d);
    drag(&mut d, "chord7", vec2(-beat, 0.));
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["chord7"].tick, 25920);
    // Like FL Studio, both stay in the track's one row and nothing below moves.
    assert_eq!(probes(&d, "chord7").y, probes(&d, "chord6").y);
    assert_eq!(
        ["head-backing", "head-02", "head-kit"].map(|k| probes(&d, k)),
        heads
    );
    motion::Film("overlap", 0).snap(&mut d, "Overlapping Glass blocks share one row");
}

// A hand drags with some sideways wobble. Grid snap keeps the time.
fn drag_to(d: &mut Desktop, key: &str, track: &str) {
    let from = d.app.pages.probes[key];
    let rows = &d.app.pages.probes;
    let to = from + vec2(6., rows[&format!("head-{track}")].y - from.y);
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(0., 8.));
    d.motion(to);
    d.button(to, false);
}

/// Right-click a MIDI clip and open its Clone to or Move to menu.
fn open_menu(d: &mut Desktop, clip: &str, menu: &str) {
    d.app
        .pages
        .probes
        .retain(|k, _| !k.starts_with("menu-") && !k.contains("-to-"));
    let at = d.app.pages.probes[clip];
    right_click(d, at);
    d.frame(vec![]);
    let item = d.app.pages.probes[&format!("menu-{menu}")];
    d.motion(item);
    d.frame(vec![]);
    d.frame(vec![]);
}
/// Choose a track from a MIDI clip's Clone to or Move to menu.
fn choose(d: &mut Desktop, clip: &str, menu: &str, track: &str) {
    open_menu(d, clip, menu);
    let item = d.app.pages.probes[&format!("{menu}-to-{track}")];
    d.motion(item);
    d.button(item, true);
    d.button(item, false);
    d.frame(vec![]);
}

#[test]
fn move_a_midi_clip_and_its_copies_to_another_track() {
    let mut d = open();
    let original = d.reference();
    // A MIDI clip belongs to its track. A drag moves a copy in time only.
    let t = token(&d);
    drag_to(&mut d, "chord7", "03");
    d.saved();
    assert_eq!(token(&d), t);
    assert_eq!(data(&d).playlist.patterns["chord"].track, "backing");
    assert_eq!(d.app.pages.selected_pattern(), ("chord", "chord7"));
    // Glass repeats on every bar. Moved to Sub Bass from its right-click
    // menu, every linked copy goes along and the bass plays them all.
    let t = token(&d);
    choose(&mut d, "chord7", "move", "03");
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    assert_eq!(list.patterns["chord"].track, "03");
    assert_eq!(list.placements["chord7"].tick, 26880);
    assert_eq!(
        list.placements
            .values()
            .filter(|p| p.pattern == "chord")
            .count(),
        8
    );
    // The editor and the selected track follow the clip.
    assert_eq!(d.app.pages.selected_pattern(), ("chord", "chord7"));
    assert_eq!(d.app.song.as_ref().unwrap().tracks[d.app.track].id, "03");
    motion::Film("tracks", 0).snap(&mut d, "Glass moved onto Sub Bass with all its copies");
    let changed = d.reference();
    assert_ne!(original[..96000], changed[..96000]);
    // The Piano Roll now plays the clip's notes through the bass.
    drag(&mut d, "dock-split", vec2(0., -300.));
    let at = d.app.pages.probes["hit-key4"];
    d.motion(at);
    d.button(at, true);
    let note = philoop_music::playlist::Note {
        tick: 26880 + 2880,
        duration: 480,
        pitch: 67,
        velocity: 75,
        pan: 0,
    };
    assert_eq!(d.pull(4800), roll::played(&d, "03", note, 4800));
    d.button(at, false);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), original);
    assert_eq!(data(&d).playlist.patterns["chord"].track, "backing");
}

#[test]
fn clone_a_midi_clip_onto_another_track() {
    let mut d = open();
    let original = d.reference();
    let t = token(&d);
    choose(&mut d, "chord7", "clone", "02");
    settle(&mut d, &t);
    // The clone opens in the editor. It has its own copy of the notes, on
    // Velvet Pad, at the same time as the copy it came from.
    let (id, place) = d.app.pages.selected_pattern();
    let (id, place) = (id.to_owned(), place.to_owned());
    let list = &data(&d).playlist;
    let clone = &list.patterns[&id];
    assert_eq!(
        (clone.name.as_str(), clone.track.as_str()),
        ("Glass · copy", "02")
    );
    assert_eq!(clone.events, list.patterns["chord"].events);
    assert_eq!(list.placements[&place].tick, 26880);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[d.app.track].id, "02");
    // The original stays on Glass Keys.
    assert_eq!(list.patterns["chord"].track, "backing");
    assert_eq!(list.placements["chord7"].pattern, "chord");
    motion::Film("tracks", 1).snap(&mut d, "A Glass clone on Velvet Pad in the last bar");
    // Only the last bar changes, where Velvet Pad joins in.
    let changed = d.reference();
    let bar = 96000 * 7;
    assert_eq!(original[..bar], changed[..bar]);
    assert_ne!(original[bar..], changed[bar..]);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), original);
    assert!(!data(&d).playlist.patterns.contains_key(&id));
}

#[test]
fn delete_a_midi_clip_from_the_list() {
    let mut d = open();
    let original = d.reference();
    // Loop Glass, then right-click it in the MIDI clip list and delete it
    // with every copy. With nothing open, the song plays from its start.
    click(&mut d, "chord0");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    let t = token(&d);
    let at = d.app.pages.probes["bank-chord"];
    right_click(&mut d, at);
    d.frame(vec![]);
    click(&mut d, "bank-delete");
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    assert!(!list.patterns.contains_key("chord"));
    assert!(list.placements.values().all(|p| p.pattern != "chord"));
    assert_eq!(d.app.open_clip(), None);
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing() && s.looping.is_none());
    let without = d.reference();
    assert_ne!(original, without);
    compare(&d.pull(4096), &without[..4096]);
    d.space();
    // Undo brings Glass back with every copy.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    assert_eq!(
        list.placements
            .values()
            .filter(|p| p.pattern == "chord")
            .count(),
        8
    );
    assert_eq!(d.reference(), original);
}

#[test]
fn an_audio_track_cannot_play_a_midi_clip() {
    let mut d = open();
    let path = d.dir.path().join("Loop.wav");
    std::fs::write(
        &path,
        philoop::listen::wav(48000, &vec![[0.1; 2]; 4800], false).unwrap(),
    )
    .unwrap();
    let t = token(&d);
    d.app.send(json!({"op":"import","path":path,"start":0}));
    settle(&mut d, &t);
    let audio = d
        .app
        .song
        .as_ref()
        .unwrap()
        .tracks
        .last()
        .unwrap()
        .id
        .clone();
    // A clip's menus offer only tracks with an instrument or sampler.
    open_menu(&mut d, "chord7", "move");
    let probes = &d.app.pages.probes;
    assert!(probes.contains_key("move-to-03") && probes.contains_key("move-to-kit"));
    assert!(!probes.contains_key(&format!("move-to-{audio}")));
    assert!(!probes.contains_key("move-to-backing"));
    d.key(Key::Escape, Modifiers::NONE);
    // The shared edit, as an agent would send it, explains why.
    let pages = data(&d);
    let cmd = json!({"op":"move_pattern","pattern":"chord","track":audio});
    let refused = philoop::ArrangementEdit::plan(&pages.score, &pages.clock, &cmd).err();
    assert!(format!("{refused:?}").contains("Loop has no instrument"));
    assert_eq!(data(&d).playlist.patterns["chord"].track, "backing");
}

fn right_click(d: &mut Desktop, at: Pos2) {
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(at),
            Input::PointerButton {
                pos: at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
}

#[test]
fn a_new_midi_clip_starts_on_the_selected_track() {
    let mut d = open();
    // Select the Pocket kit track by its name. + New starts a MIDI clip on
    // that track at the first free bar from the playhead, so it never hides
    // a clip already there. Like FL Studio, the first one takes the track's
    // name. The kit fills all eight bars, so the clip goes after the End and
    // the song grows.
    let name = d.app.pages.probes["head-kit"] - vec2(50., 15.);
    scope::tap(&mut d, name);
    let t = token(&d);
    click(&mut d, "new-pattern");
    settle(&mut d, &t);
    let (late, at) = d.app.pages.selected_pattern();
    let list = &data(&d).playlist;
    assert_eq!(
        (
            list.patterns[late].name.as_str(),
            list.patterns[late].track.as_str()
        ),
        ("Pocket kit", "kit")
    );
    assert_eq!(list.placements[at].tick, 8 * 3840);
    assert_eq!(d.app.song.as_ref().unwrap().frames, 9 * 96000);
    // With bar 4 free, the next one goes there.
    let t = token(&d);
    let at = d.app.pages.probes["beat3"];
    right_click(&mut d, at);
    d.frame(vec![]);
    click(&mut d, "menu-delete");
    settle(&mut d, &t);
    let t = token(&d);
    click(&mut d, "new-pattern");
    settle(&mut d, &t);
    let (id, place) = d.app.pages.selected_pattern();
    let (id, place) = (id.to_owned(), place.to_owned());
    let list = &data(&d).playlist;
    let clip = &list.patterns[&id];
    assert_eq!(
        (clip.name.as_str(), clip.track.as_str()),
        ("Pocket kit 2", "kit")
    );
    assert_eq!(list.placements[&place].tick, 3 * 3840);
    // The kit plays it, so the editor shows the kit's pads.
    let t = token(&d);
    click(&mut d, "pad-38-4");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.patterns[&id].events.len(), 1);
    motion::Film("fresh", 0).snap(&mut d, "A new MIDI clip on the Pocket kit track");
    // An empty spot on another track starts a clip of that track's own,
    // never a copy of the kit's clip.
    let t = token(&d);
    let at = pos2(
        d.app.pages.probes["bar-3"].x + 20.,
        d.app.pages.probes["head-03"].y,
    );
    scope::tap(&mut d, at);
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    assert_eq!(
        list.placements.values().filter(|p| p.pattern == id).count(),
        1
    );
    let (bass, copy) = d.app.pages.selected_pattern();
    assert_eq!(list.patterns[bass].track, "03");
    assert_eq!(list.patterns[bass].name, "Sub Bass");
    assert_eq!(list.placements[copy].tick, 7680);
}

#[test]
fn start_a_midi_clip_on_a_track_then_paint_another_there() {
    let mut d = open();
    let t = token(&d);
    // A click on an empty spot of the Sub Bass track starts a MIDI clip in
    // that bar. Like FL Studio, the first one takes the track's name.
    let at = pos2(
        d.app.pages.probes["bar-1"].x + 20.,
        d.app.pages.probes["head-03"].y,
    );
    scope::tap(&mut d, at);
    settle(&mut d, &t);
    let (id, place) = d.app.pages.selected_pattern();
    let (id, place) = (id.to_owned(), place.to_owned());
    let list = &data(&d).playlist;
    let pattern = &list.patterns[&id];
    assert_eq!(pattern.name, "Sub Bass");
    assert!(pattern.events.is_empty());
    let start = &list.placements[&place];
    assert_eq!((start.pattern.as_str(), start.tick), (id.as_str(), 0));
    assert_eq!(pattern.track, "03");
    // Draw one note in the docked Piano Roll.
    let before = d.reference();
    let t = token(&d);
    click(&mut d, "roll");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.patterns[&id].events.len(), 1);
    let after = d.reference();
    motion::Film("draw", 0).snap(&mut d, "A new Sub Bass MIDI clip in the docked Piano Roll");
    assert_ne!(before, after);
    // Like FL Studio's draw tool, a click on an empty spot of the clip's own
    // track paints a linked copy there.
    let t = token(&d);
    let row = d.app.pages.probes["head-03"].y;
    let at = pos2(d.app.pages.probes["bar-5"].x + 20., row);
    scope::tap(&mut d, at);
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    let (copy, painted) = list
        .placements
        .iter()
        .find(|(key, p)| p.pattern == id && **key != place)
        .unwrap();
    assert!((15360..19200).contains(&painted.tick), "{}", painted.tick);
    // Right-click a copy and choose Delete to remove it.
    let copy = copy.clone();
    let t = token(&d);
    let at = d.app.pages.probes[&copy];
    right_click(&mut d, at);
    d.frame(vec![]);
    click(&mut d, "menu-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key(&copy));
    assert!(data(&d).playlist.placements.contains_key(&place));
}

#[test]
fn drop_audio_on_a_track_or_below_for_a_new_one() {
    let mut d = open();
    let path = d.dir.path().join("Loop.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..4800 {
        wav.write_sample(2048i16).unwrap();
    }
    wav.finalize().unwrap();
    let count = |d: &Desktop| d.app.song.as_ref().unwrap().tracks.len();
    let before = count(&d);
    // Onto Velvet Pad, then into the space below the last track.
    let pad = d.app.pages.probes["head-02"] + vec2(300., 0.);
    let below = d.app.pages.probes["head-kit"] + vec2(300., 38.);
    for (at, track) in [(pad, Some("02")), (below, None)] {
        let t = token(&d);
        d.drop_file(at, path.clone());
        settle(&mut d, &t);
        let clips = data(&d).score["clips"].as_object().unwrap().clone();
        let imported: Vec<_> = clips
            .iter()
            .filter(|(id, c)| *id == c["take"].as_str().unwrap_or_default())
            .collect();
        let s = d.app.song.as_ref().unwrap();
        match track {
            Some(id) => {
                assert_eq!(imported.len(), 1);
                assert_eq!(imported[0].1["track"], id);
                assert_eq!(count(&d), before);
            }
            None => {
                // A new audio track joins the bottom of the Playlist.
                assert_eq!(imported.len(), 2);
                assert_eq!(count(&d), before + 1);
                let last = &s.tracks.last().unwrap().id;
                assert!(imported.iter().any(|(_, c)| c["track"] == *last));
                motion::Film("drop", 0).snap(&mut d, "Audio on Velvet Pad and on a new track");
            }
        }
    }
}

#[test]
fn gain_stage_matches_the_channels_at_the_insert() {
    let mut d = open();
    let path = d.dir.path().join("Mono.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..2400 {
        wav.write_sample(4096i16).unwrap();
    }
    wav.finalize().unwrap();
    let t = token(&d);
    d.app.send(json!({"op":"import","path":path,"start":0}));
    settle(&mut d, &t);
    let original = d.reference();
    click(&mut d, "Graph");
    for (track, width) in [("Glass Keys", 2), ("Mono", 1), ("Mono", 1)] {
        click(&mut d, track);
        let t = token(&d);
        click(&mut d, "add-gain");
        settle(&mut d, &t);
        let s = d.app.song.as_ref().unwrap();
        let data = s.pages.as_ref().unwrap();
        let effects = data.score["tracks"][&s.tracks[d.app.track].id]["effects"]
            .as_array()
            .unwrap();
        let id = effects.last().unwrap().as_str().unwrap();
        let graph = &data.score["effects"][id]["graph"];
        assert_eq!(graph["outputs"].as_array().unwrap().len(), width);
        assert_eq!(graph["nodes"]["Gain"]["value"], 1.);
        assert_eq!(d.reference(), original);
    }
}

#[test]
fn drag_filter_and_draw_automation() {
    let mut d = open();
    let original = d.reference();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    let t = token(&d);
    let at = d.app.pages.probes["control"];
    d.motion(at);
    d.button(at, true);
    let to = at + vec2(60., 0.);
    d.motion(to);
    d.button(to, false);
    settle(&mut d, &t);
    let first = d.reference();
    assert_ne!(first, original);
    let t = token(&d);
    click(&mut d, "automate");
    click(&mut d, "Brightness");
    settle(&mut d, &t);
    assert_ne!(d.reference(), first);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), first);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), original);
}

#[test]
fn peer_saves_during_drag_and_passive_inspection_are_safe() {
    let mut d = open();
    assert!(matches!(d.app.canvas.pick, timeline::Pick::None));
    click(&mut d, "beat7");
    click(&mut d, "select-range");
    assert!(matches!(d.app.canvas.pick, timeline::Pick::None));
    assert_eq!(d.app.range, Some([672000, 768000]));
    // Start dragging the last Pocket toward Sub Bass, which could play it.
    let from = d.app.pages.probes["beat7"];
    d.motion(from);
    d.button(from, true);
    let to = from + vec2(0., d.app.pages.probes["head-03"].y - from.y);
    d.motion(from + vec2(0., -8.));
    d.motion(to);
    let old = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(
        &json!({"op":"open","path":d.dir.path().join("test.sqlite")}),
        false,
    )
    .unwrap();
    let written = peer
        .request(
            &json!({"op":"arrange","token":old,"edits":[
                {"path":["playlist","placements","beat7","tick"],"value":25920},
                {"path":["tracks","backing","pan"],"value":0.237},
                {"path":["playlist","patterns","chord","events","key0","duration"],"value":40000}
            ]}),
            false,
        )
        .unwrap();
    settle(&mut d, &old);
    d.button(to, false);
    d.saved();
    click(&mut d, "Controls");
    click(&mut d, "Playlist");
    // A taller editor shows the whole Glass chord, down to its low F.
    drag(&mut d, "dock-split", vec2(0., -300.));
    click(&mut d, "chord0");
    click(&mut d, "Playlist");
    click(&mut d, "hit-key0");
    assert_eq!(d.app.pages.selected_event(), "key0");
    d.saved();
    let v = peer.request(&json!({"op":"inspect"}), false).unwrap();
    assert_eq!(v["token"], written["token"]);
    assert_eq!(v["score"]["playlist"]["placements"]["beat7"]["tick"], 25920);
    assert_eq!(v["score"]["playlist"]["patterns"]["beat"]["track"], "kit");
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn a_peer_hit_survives_a_step_click_started_on_an_empty_cell() {
    let mut d = open();
    click(&mut d, "beat7");
    click(&mut d, "Playlist");
    let at = d.app.pages.probes["pad-38-8"];
    let old = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(
        &json!({"op":"open","path":d.dir.path().join("test.sqlite")}),
        false,
    )
    .unwrap();
    d.motion(at);
    d.button(at, true);
    let written=peer.request(&json!({"op":"arrange","token":old,"edits":[
        {"path":["playlist","patterns","beat","events","peer"],"value":{"tick":1920,"duration":240,"pitch":38,"velocity":118}}
    ]}),false).unwrap();
    settle(&mut d, &old);
    d.button(at, false);
    d.saved();
    let after = peer.request(&json!({"op":"inspect"}), false).unwrap();
    assert_eq!(after["token"], written["token"]);
    assert_eq!(
        after["score"]["playlist"]["patterns"]["beat"]["events"]["peer"]["velocity"],
        118
    );
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn clicks_started_while_waiting_for_the_score_do_not_apply_after_refresh() {
    let mut d = open();
    click(&mut d, "beat7");
    click(&mut d, "Playlist");
    let at = d.app.pages.probes["pad-38-8"];
    let old = token(&d);
    d.motion(at);
    // Simulate the interval between the follower reporting a token and
    // the full score arriving with that same token.
    d.app.reloading = true;
    d.button(at, true);
    d.app.refresh_projection();
    d.wait(|s| !s.reloading && !s.bridge.unsettled());
    d.button(at, false);
    d.saved();
    assert_eq!(old, token(&d));
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn playlist_miniatures_follow_the_tempo_map_and_ruler() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],[2,240]]}
    ]}));
    settle(&mut d, &t);
    let pages = d.app.song.as_ref().unwrap().pages.as_ref().unwrap();
    assert_eq!(pages.bounds["beat0"], [0, 72000]);
    assert!(pages.miniatures["beat0"].contains(&(48000, 51000, 42)));
    let p = &d.app.pages.probes;
    assert_eq!(p["grid-8"].x, p["mini-beat0-42-48000"].x);
    assert_ne!(p["grid-8"].x, (p["grid-0"].x + p["grid-16"].x) * 0.5);
}

/// Let egui's double-click window pass, so the next click stands alone.
fn pause(d: &mut Desktop) {
    for _ in 0..24 {
        d.frame(vec![]);
    }
}

/// One click that egui cannot pair with the previous one.
fn tap(d: &mut Desktop, at: Pos2) {
    pause(d);
    d.button(at, true);
    d.button(at, false);
    d.frame(vec![]);
}

fn sweep(d: &mut Desktop, from: Pos2, to: Pos2) {
    d.motion(from);
    d.button(from, true);
    d.motion(to);
    d.button(to, false);
    d.frame(vec![]);
}

#[test]
fn the_playlist_ruler_clips_and_stop_work_like_fl_studio() {
    const BAR: u64 = 96000;
    let mut d = open();
    let ruler = |d: &Desktop, bar: u64| d.app.pages.probes[&format!("grid-{}", bar * 16)];
    let (one, two, three, four, five) = (
        ruler(&d, 0) + vec2(2., 0.),
        ruler(&d, 1),
        ruler(&d, 2),
        ruler(&d, 3),
        ruler(&d, 4),
    );
    // A plain drag on the ruler moves the playhead and selects nothing.
    sweep(&mut d, two, four);
    assert_eq!(d.app.range, None);
    assert!(d.app.position.abs_diff(3 * BAR) <= 1, "{}", d.app.position);
    // Ctrl+drag selects time and moves the playhead to its start.
    d.app.probes.modifiers = Modifiers::COMMAND;
    sweep(&mut d, two, four);
    d.app.probes.modifiers = Modifiers::NONE;
    let [a, b] = d.app.range.expect("a time selection");
    assert!(a.abs_diff(BAR) <= 1 && b.abs_diff(3 * BAR) <= 1, "{a} {b}");
    assert_eq!(d.app.position, a);
    // A click keeps the selection. Inside it the playhead goes where you
    // click, after it to the same point in the loop and before it to its
    // start.
    tap(&mut d, three);
    assert!(d.app.position.abs_diff(2 * BAR) <= 1, "{}", d.app.position);
    tap(&mut d, five);
    assert!(d.app.position.abs_diff(2 * BAR) <= 2, "{}", d.app.position);
    tap(&mut d, one);
    assert_eq!(d.app.position, a);
    assert_eq!(d.app.range, Some([a, b]));
    // While it plays, a click inside jumps there and keeps the selection.
    // A double-click clears it.
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    tap(&mut d, three);
    assert_eq!(d.app.range, Some([a, b]));
    pause(&mut d);
    for _ in 0..2 {
        d.button(three, true);
        d.button(three, false);
    }
    d.frame(vec![]);
    assert_eq!(d.app.range, None);
    assert!(d.app.playing);
    // Ctrl+click clears a selection too. Changing the selection while a
    // restart is still being prepared stops playback instead, so let it start.
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    pause(&mut d);
    d.app.probes.modifiers = Modifiers::COMMAND;
    sweep(&mut d, two, four);
    assert!(d.app.range.is_some());
    pause(&mut d);
    d.button(three, true);
    d.button(three, false);
    d.frame(vec![]);
    d.app.probes.modifiers = Modifiers::NONE;
    assert_eq!(d.app.range, None);
    assert!(d.app.playing);
    // Stop returns to where playback started.
    d.space();
    assert!(!d.app.playing);
    pause(&mut d);
    d.button(four, true);
    d.button(four, false);
    d.frame(vec![]);
    let start = d.app.position;
    assert!(start.abs_diff(3 * BAR) <= 1, "{start}");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4800);
    d.space();
    assert!(!d.app.playing);
    assert_eq!(d.app.position, start);
    // In a selection too.
    pause(&mut d);
    d.app.probes.modifiers = Modifiers::COMMAND;
    sweep(&mut d, two, four);
    d.app.probes.modifiers = Modifiers::NONE;
    tap(&mut d, three);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4800);
    d.space();
    assert!(d.app.position.abs_diff(2 * BAR) <= 1, "{}", d.app.position);
    assert_eq!(d.app.range, Some([a, b]));
    // Right-click a clip and choose Delete to remove that copy.
    let t = token(&d);
    let at = d.app.pages.probes["beat0"];
    right_click(&mut d, at);
    d.frame(vec![]);
    click(&mut d, "menu-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("beat0"));
    // Ctrl+wheel zooms in.
    let bar = |d: &Desktop| d.app.pages.probes["grid-16"].x - d.app.pages.probes["grid-0"].x;
    let before = bar(&d);
    d.motion(d.app.pages.probes["grid-16"] + vec2(0., 80.));
    d.frame(vec![Input::Zoom(1.5)]);
    d.frame(vec![]);
    assert!(bar(&d) > before * 1.5, "{before} {}", bar(&d));
}

#[test]
fn project_settings_regroup_bars_until_undo() {
    let mut d = open();
    let path = d.dir.path().join("test.sqlite");
    let original = d.reference();
    let bar = |d: &Desktop, n: usize, step: usize| {
        let p = &d.app.pages.probes;
        assert_eq!(p[&format!("bar-{n}")].x, p[&format!("grid-{step}")].x);
    };
    // Like FL Studio, the End sits on a bar line of the meter. One beat
    // lasts 24,000 frames at 120 BPM.
    let end = |d: &Desktop| d.app.song.as_ref().unwrap().frames;
    let before = end(&d);
    assert_eq!(before % (4 * 24000), 0);
    bar(&d, 2, 16);
    let mut film = motion::Film("meter", 0);
    click(&mut d, "project-settings");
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
    bar(&d, 2, 12);
    bar(&d, 3, 24);
    assert_eq!(end(&d) % (3 * 24000), 0);
    assert!(original == d.render(before));
    film.snap(&mut d, "3/4 applied · bar 2 after three beats, same audio");
    let t = token(&d);
    click(&mut d, "meter-unit");
    click(&mut d, "meter-unit-8");
    settle(&mut d, &t);
    let eighths = philoop_music::Meter::try_from([3, 8]).unwrap();
    assert_eq!(d.app.song.as_ref().unwrap().meter, eighths);
    bar(&d, 2, 6);
    assert_eq!(end(&d) % (3 * 12000), 0);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
    // A new MIDI clip lasts one bar of the chosen meter.
    click(&mut d, "head-03");
    let t = token(&d);
    click(&mut d, "new-pattern");
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    let (_, made) = list
        .patterns
        .iter()
        .find(|(id, _)| !matches!(id.as_str(), "beat" | "chord"))
        .expect("new MIDI clip");
    assert_eq!(made.length, eighths.bar());
    // It starts on the selected Sub Bass track and takes its name.
    assert_eq!(
        (made.name.as_str(), made.track.as_str()),
        ("Sub Bass", "03")
    );
    film.snap(&mut d, "New MIDI clip · six steps in 3/8");
    for _ in 0..3 {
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
    click(&mut d, "Playlist");
    bar(&d, 2, 16);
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
fn changing_the_playing_loop_follows_the_new_range_through_wrap() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["playlist","placements","chord7"]}
    ]}));
    settle(&mut d, &t);
    let reference = d.reference();
    assert_ne!(reference[..2048], reference[672000..674048]);
    click(&mut d, "beat0");
    click(&mut d, "select-range");
    d.app.repeat = true;
    d.space();
    compare(&d.pull(2048), &reference[..2048]);
    // Select range let go of the clip, so a click opens the last copy.
    click(&mut d, "beat7");
    click(&mut d, "select-range");
    assert_eq!(d.app.range, Some([672000, 768000]));
    compare(&d.pull(96000), &reference[672000..]);
    // The echoes at the end of the first pass ring into the second.
    let looped = d.looped([672000, 768000], 98048);
    assert_ne!(looped[96000..], reference[672000..674048]);
    compare(&d.pull(2048), &looped[96000..]);
    // Ctrl+drag on the ruler selects time, as in FL Studio.
    let from = d.app.pages.probes["grid-16"];
    let to = d.app.pages.probes["grid-32"];
    d.app.probes.modifiers = Modifiers::COMMAND;
    d.motion(from);
    d.button(from, true);
    d.motion(to);
    assert_eq!(d.app.range, Some([672000, 768000]));
    d.button(to, false);
    d.app.probes.modifiers = Modifiers::NONE;
    let [start, end] = d.app.range.unwrap();
    assert!(start.abs_diff(96000) <= 1 && end.abs_diff(192000) <= 1);
    compare(&d.pull(2048), &reference[start as usize..][..2048]);
    d.space();
}

#[test]
fn exact_range_uses_the_tempo_change_inside_a_step() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],["1/8",240]]},
        {"path":["playlist","placements","beat0","tick"],"value":120}
    ]}));
    settle(&mut d, &t);
    click(&mut d, "beat0");
    click(&mut d, "select-range");
    assert_eq!(d.app.range, Some([3000, 51000]));
    // The range lets go of the clip, and a request covers the range.
    assert_eq!(d.app.open_clip(), None);
    assert!(matches!(d.app.canvas.pick, timeline::Pick::None));
    // Open the clip again to see where its copies play.
    click(&mut d, "beat0");
    click(&mut d, "Playlist");
    let first = d.app.pages.probes["pad-36-0"].x;
    let cell = d.app.pages.probes["pad-36-1"].x - first;
    assert!((d.app.pages.probes["editor-cursor"].x - (first - cell * 0.5)).abs() < 0.01);
    d.app.position = 4500;
    d.frame(vec![]);
    assert!((d.app.pages.probes["editor-cursor"].x - first).abs() < 0.01);
    // Before the copy, no copy of the clip plays.
    d.app.pages.probes.remove("editor-cursor");
    d.app.position = 2999;
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("editor-cursor"));
    // Where it ends, the next copy began earlier and is half a step in.
    d.app.position = 51000;
    d.frame(vec![]);
    assert!((d.app.pages.probes["editor-cursor"].x - first).abs() < 0.01);
    d.app.position = 3000;
    click(&mut d, "Playlist");
    let before = token(&d);
    click(&mut d, "clone");
    settle(&mut d, &before);
    assert_eq!(d.app.range, Some([3000, 51000]));
}

#[test]
fn cancelled_velocity_drag_or_return_to_origin_does_not_commit() {
    let mut d = open();
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    click(&mut d, "piano");
    click(&mut d, "hit-38-4");
    let t = token(&d);
    let a = d.app.pages.probes["velocity"];
    // egui's integer DragValue uses four points per unit.
    let b = a + vec2(40., 0.);
    for cancel in [false, true] {
        d.motion(a);
        d.button(a, true);
        d.motion(b);
        if cancel {
            d.key(Key::Escape, Modifiers::NONE);
            d.button(b, false);
        } else {
            d.motion(a);
            d.button(a, false);
        }
        d.wait(|s| !s.bridge.unsettled() && !s.reloading && !s.pending());
        assert!(d.app.pages.history(true).is_none());
        assert_eq!(token(&d), t);
    }
    d.motion(a);
    d.button(a, true);
    d.motion(b);
    d.button(b, false);
    settle(&mut d, &t);
    let p = &d
        .app
        .song
        .as_ref()
        .unwrap()
        .pages
        .as_ref()
        .unwrap()
        .playlist;
    assert_eq!(p.patterns["beat"].events["38-4"].velocity, 115);
}

#[test]
fn rapid_taps_with_a_delayed_follower() {
    let mut d = open();
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    let resume = d.pause_control();
    let start = Instant::now();
    click(&mut d, "pad-38-8");
    eprintln!(
        "First tap {:?} status {}",
        start.elapsed(),
        d.app.display_status()
    );
    d.wait(|s| !s.bridge.unsettled());
    eprintln!(
        "Receipt {:?} paused {} status {}",
        start.elapsed(),
        d.app.editing_paused(),
        d.app.display_status()
    );
    assert!(!d.app.editing_paused());
    assert_eq!(d.app.status, "Song opened");
    for step in [9, 10, 11] {
        click(&mut d, &format!("pad-38-{step}"));
    }
    let hits = d
        .app
        .song
        .as_ref()
        .unwrap()
        .pages
        .as_ref()
        .unwrap()
        .playlist
        .patterns["beat"]
        .events
        .len();
    eprintln!("Four taps show {hits} hits, originally 13");
    resume.send(()).unwrap();
    d.saved();
    assert_eq!(hits, 17);
    assert_eq!(data(&d).playlist.patterns["beat"].events.len(), 17);
}

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}
fn lock_writer(d: &Desktop) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.dir.path().join("test.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}
fn drag(d: &mut Desktop, key: &str, delta: Vec2) {
    let a = d.app.pages.probes[key];
    d.motion(a);
    d.button(a, true);
    d.motion(a + delta);
    d.button(a + delta, false);
    d.frame(vec![]);
    d.check();
}
pub(super) fn saved(d: &mut Desktop) {
    d.wait(|s| !s.pending() && !s.reloading && !s.bridge.unsettled());
    d.frame(vec![]);
}

#[test]
fn delayed_writes_keep_each_gesture_and_undo_in_order() {
    let mut d = open();
    let old = token(&d);
    let lock = lock_writer(&d);
    let start = Instant::now();
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    for step in [8, 9, 8, 11] {
        click(&mut d, &format!("pad-38-{step}"));
    }
    let mut snare = data(&d).playlist.patterns["beat"]
        .events
        .values()
        .filter(|e| e.pitch == 38)
        .map(|e| e.tick / 240)
        .collect::<Vec<_>>();
    snare.sort();
    assert_eq!(snare, [4, 9, 11, 12]);
    click(&mut d, "piano");
    let original = data(&d).playlist.patterns["beat"].events["38-4"].tick;
    drag(&mut d, "hit-38-4", vec2(17., 0.));
    let moved = data(&d).playlist.patterns["beat"].events["38-4"].tick;
    assert!(moved > original);
    drag(&mut d, "hit-38-4", vec2(17., 0.));
    let twice = data(&d).playlist.patterns["beat"].events["38-4"].tick;
    assert!(twice > moved);
    click(&mut d, "Playlist");
    // Move the last Pocket one beat earlier, twice, along its track.
    let beat = (d.app.pages.probes["bar-2"].x - d.app.pages.probes["bar-1"].x) / 4.;
    drag(&mut d, "beat7", vec2(-beat, 0.));
    assert_eq!(data(&d).playlist.placements["beat7"].tick, 25920);
    drag(&mut d, "beat7", vec2(-beat, 0.));
    assert_eq!(data(&d).playlist.placements["beat7"].tick, 24960);
    assert_eq!(old, token(&d));
    assert!(d.app.pending() && !d.app.editing_paused());
    eprintln!(
        "Four taps, two note moves and two placement moves while locked {:?}",
        start.elapsed()
    );
    d.key(Key::Z, Modifiers::COMMAND);
    d.key(Key::Z, Modifiers::COMMAND);
    d.key(Key::Y, Modifiers::COMMAND);
    d.space();
    assert!(d.app.playing);
    d.space();
    drop(lock);
    saved(&mut d);
    assert_eq!(data(&d).playlist.placements["beat7"].tick, 25920);
    assert_eq!(
        data(&d).playlist.patterns["beat"].events["38-4"].tick,
        twice
    );
    assert!(!d.app.playing);
    assert!(!d.inspect(|s| s.prepared()));
    assert_eq!(d.status()["token"], token(&d));
    let db = rusqlite::Connection::open(d.dir.path().join("test.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM changes", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        11
    );
}

#[test]
fn mixer_and_graph_remain_interactive_across_receipts() {
    let mut d = open();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    let lock = lock_writer(&d);
    click(&mut d, "mute-backing");
    click(&mut d, "mute-backing");
    assert_eq!(data(&d).score["tracks"]["backing"]["mute"], false);
    drag(&mut d, "gain-backing", vec2(-16., 0.));
    let gain = data(&d).score["tracks"]["backing"]["gain"].clone();
    let at = d.app.pages.probes["control"];
    d.motion(at);
    d.button(at, true);
    let mut levels = std::collections::BTreeSet::new();
    let automate = d.app.pages.probes["automate"];
    for dx in [8., 14., 22., 36., 49.] {
        let pos = at + vec2(dx, 0.);
        let out = d.frame_output(vec![Input::PointerMoved(pos)], false);
        for shape in out.shapes {
            if let Shape::Text(t) = shape.shape {
                if (t.pos.y - at.y).abs() < 18. && t.galley.text().parse::<f64>().is_ok() {
                    levels.insert(t.galley.text().to_owned());
                }
            }
        }
        assert_eq!(d.app.pages.probes["automate"], automate);
    }
    assert!(levels.len() >= 4, "Rendered Brightness values {levels:?}");
    assert_eq!(
        data(&d).score["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"],
        3600.
    );
    let epoch = d.app.pages.drag_epoch();
    let old = token(&d);
    drop(lock);
    settle(&mut d, &old);
    assert_eq!(epoch, d.app.pages.drag_epoch());
    let to = at + vec2(65., 0.);
    d.motion(to);
    d.button(to, false);
    d.frame(vec![]);
    let level =
        data(&d).score["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"].clone();
    assert_ne!(level, 3600.);
    click(&mut d, "Graph");
    click(&mut d, "bypass-colour");
    assert_eq!(data(&d).score["tracks"]["backing"]["effects"], json!([]));
    click(&mut d, "connect-colour");
    click(&mut d, "add-gain");
    click(&mut d, "add-gain");
    let effects = data(&d).score["tracks"]["backing"]["effects"].clone();
    assert_eq!(effects.as_array().unwrap().len(), 3);
    d.space();
    saved(&mut d);
    d.wait(|s| {
        s.playing && s.control.as_ref().unwrap().received == s.control.as_ref().unwrap().sent
    });
    assert_eq!(data(&d).score["tracks"]["backing"]["effects"], effects);
    assert_eq!(data(&d).score["tracks"]["backing"]["gain"], gain);
    assert_eq!(
        data(&d).score["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"],
        level
    );
    compare(&d.pull(12000), &d.reference()[..12000]);
    d.space();
    for count in [2, 1, 0, 1] {
        d.key(Key::Z, Modifiers::COMMAND);
        saved(&mut d);
        assert_eq!(
            data(&d).score["tracks"]["backing"]["effects"]
                .as_array()
                .unwrap()
                .len(),
            count
        );
    }
    d.key(Key::Z, Modifiers::COMMAND);
    saved(&mut d);
    assert_eq!(
        data(&d).score["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"],
        3600.
    );
    assert_eq!(data(&d).score["tracks"]["backing"]["gain"], gain);
}

#[test]
fn a_new_song_grows_while_it_plays_and_the_timeline_runs_on() {
    const BAR: u64 = 96000;
    let dir = tempfile::tempdir().unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"new","playlist":true,"bpm":120,"path":dir.path().join("test.sqlite")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    d.frame(vec![]);
    let song = d.app.song.as_ref().unwrap();
    // The blank starter bar is the whole song. Fit shows fifteen empty bars.
    assert_eq!((song.frames, song.room), (BAR, 16 * BAR));
    // Like FL Studio the song loops at its End until Repeat is turned off.
    assert!(d.app.repeat);
    d.app.repeat = false;
    let end = d.app.pages.probes["song-end"];
    // A kick on the last sixteenth plays its whole sample, into bar two.
    click(&mut d, "beat0");
    let t = token(&d);
    click(&mut d, "pad-36-15");
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().frames, 2 * BAR);
    // Let go of the clip, so Space plays the song instead of looping it.
    let_go(&mut d, "beat0");
    // Place the pattern at bar nine while the song plays, as an edit from
    // the Playlist does. Painting it there would open the clip and loop it.
    d.space();
    d.wait(|s| s.playing && !s.pending());
    let mut heard = d.pull(BAR as usize);
    let t = token(&d);
    d.app.queue_page(
        json!({"op":"arrange","edits":[{"path":["playlist","placements","nine"],
        "value":{"pattern":"beat","tick":8 * philoop_music::playlist::BAR}}]}),
    );
    d.frame(vec![]);
    d.check();
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().frames, 10 * BAR);
    assert!(data(&d)
        .playlist
        .placements
        .values()
        .any(|p| p.pattern == "beat" && p.tick == 8 * philoop_music::playlist::BAR));
    assert!(d.app.pages.probes["song-end"].x > end.x);
    // Playback carries on into the new bars and past the end.
    assert!(d.app.playing);
    heard.extend(d.pull(10 * BAR as usize));
    let expected = d.render(11 * BAR);
    let kick = (8 * BAR + 15 * 6000) as usize;
    assert!(expected[kick..kick + 4800].iter().any(|f| f[0] != 0.));
    compare(&heard, &expected);
    assert!(d.app.playing);
    d.space();
    d.saved();
    // Scrolling right keeps adding empty bars.
    let room = d.app.song.as_ref().unwrap().room;
    let canvas = d.app.pages.probes["beat0"] + vec2(200., 0.);
    d.motion(canvas);
    for _ in 0..12 {
        d.frame(vec![Input::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Point,
            delta: vec2(-4000., 0.),
            modifiers: Modifiers::NONE,
        }]);
        for _ in 0..20 {
            d.frame(vec![]);
        }
    }
    assert!(d.app.pages.extent > 2 * room, "{}", d.app.pages.extent);
    // Click the ruler far past the end and play from there, clear of the
    // scroll bar along the right edge of the tracks.
    d.app.pages.probes.clear();
    d.frame(vec![]);
    let ruler = d.app.pages.probes["song-end"].y;
    let far = d
        .app
        .pages
        .probes
        .iter()
        .filter(|(k, p)| k.starts_with("grid-") && (300.0..1100.).contains(&p.x))
        .map(|(_, p)| pos2(p.x, ruler))
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .unwrap();
    d.motion(far);
    d.button(far, true);
    d.button(far, false);
    d.frame(vec![]);
    let start = d.app.position;
    assert!(start > 2 * room, "{start}");
    d.space();
    d.wait(|s| s.playing && !s.pending());
    compare(&d.pull(4800), &d.render(start + 4800)[start as usize..]);
    d.space();
    d.saved();
    // Undo shrinks the song under a parked playhead, which stays put.
    d.app.position = start;
    for frames in [2 * BAR, BAR] {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
        assert_eq!(d.app.song.as_ref().unwrap().frames, frames);
    }
    assert_eq!(d.app.position, start);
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
    // A chord on the last sixteenth echoes past the End of the one-bar song.
    let t = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":path}), false)
        .unwrap();
    peer.request(
        &json!({"op":"arrange","token":t,"edits":[{"path":["playlist","patterns","chord","events","last"],
            "value":{"tick":3600,"duration":240,"pitch":72,"velocity":110}}]}),
        false,
    )
    .unwrap();
    settle(&mut d, &t);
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
fn audio_moves_close_and_reopen() {
    let mut d = open();
    let path = d.dir.path().join("test.sqlite");
    let old = token(&d);
    let file = path.parent().unwrap().join("sound.wav");
    std::fs::write(
        &file,
        philoop::listen::wav(48000, &vec![[0.125; 2]; 48000], false).unwrap(),
    )
    .unwrap();
    d.app.send(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &old);
    // The file got its own audio track at the bottom. Drag the clip later
    // and up onto the kit's track, where it then plays through the kit bus.
    let s = d.app.song.as_ref().unwrap();
    let id = s.tracks.last().unwrap().clips[0].id.clone();
    let key = format!("clip-{id}");
    let lock = lock_writer(&d);
    let up = d.app.pages.probes["head-kit"].y - d.app.pages.probes[&key].y;
    drag(&mut d, &key, vec2(60., up));
    assert_eq!(data(&d).score["clips"][&id]["track"], "kit");
    let first = d.app.pages.probes[&key];
    let end = first + vec2(60., 0.);
    d.motion(first);
    d.button(first, true);
    d.motion(end);
    assert!(d.close_and_release(end));
    assert!(d.app.closing);
    assert!(d.draw_frame(vec![], true));
    let before = d.app.pages.probes[&key];
    assert!(before.x > first.x);
    drop(lock);
    saved(&mut d);
    assert!(!d.draw_frame(vec![], true));
    let expected = d.reference();
    let Desktop { app, dir } = d;
    drop(app);
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":path}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|s| !s.opening() && s.song.is_some());
    d.frame(vec![]);
    assert_eq!(d.app.pages.probes[&key], before);
    d.space();
    compare(&d.pull(180000), &expected[..180000]);
}

#[test]
fn a_peer_between_receipts_cannot_receive_our_queued_tail() {
    let mut d = open();
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    let (tx, rx) = std::sync::mpsc::channel();
    let original = std::mem::replace(&mut d.app.bridge.events, rx);
    click(&mut d, "pad-38-8");
    click(&mut d, "pad-38-9");
    click(&mut d, "pad-38-10");
    let first = original.recv_timeout(Duration::from_secs(10)).unwrap();
    let token = first.receipt.as_ref().unwrap()["token"].clone();
    let path = d.dir.path().join("test.sqlite");
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let peer=peer.request(&json!({"op":"arrange","token":token,"edits":[
        {"path":["playlist","patterns","beat","events","peer"],"value":{"tick":2160,"duration":240,"pitch":38,"velocity":111}}
    ]}),false).unwrap();
    d.wait(|s| peer["token"] == s.song.as_ref().unwrap().token);
    tx.send(first).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = original;
    saved(&mut d);
    assert_eq!(
        data(&d).playlist.patterns["beat"].events["peer"].velocity,
        111
    );
    assert_eq!(data(&d).playlist.patterns["beat"].events.len(), 15);
    assert_eq!(d.app.pages.history(true).as_deref(), token.as_str());
    assert_eq!(d.app.unconfirmed.len(), 2);
    assert!(d.app.display_status().contains("Check edits"));
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["token"],
        peer["token"]
    );
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Recovery);
    d.key(Key::Escape, Modifiers::NONE);
    click(&mut d, "pad-38-11");
    saved(&mut d);
    assert_eq!(data(&d).playlist.patterns["beat"].events.len(), 16);
}

#[test]
fn continued_control_input_during_a_checked_save_is_retained() {
    let mut d = open();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    d.app.send(json!({"op":"source"}));
    saved(&mut d);
    for _ in 0..5 {
        d.frame(vec![]);
    }
    let bass = d.app.bench.bass.unwrap().center();
    d.click(bass);
    d.frame(vec![]);
    let lock = lock_writer(&d);
    let top = d.app.bench.text.unwrap().min;
    d.click(d.app.bench.save_controls.unwrap().0.center());
    assert!(d.app.bench.busy);
    d.frame(vec![]);
    assert_eq!(top, d.app.bench.text.unwrap().min);
    let next = d
        .frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|s| match s.shape {
            Shape::Text(t) if t.galley.text() == "Pad" => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap();
    d.click(next);
    d.frame(vec![]);
    let (save, enabled) = d.app.bench.save_controls.unwrap();
    assert!(!enabled);
    d.click(save.center());
    assert!(d.app.bench.busy);
    drop(lock);
    saved(&mut d);
    assert!(d.app.dialog == Dialog::Sources);
    assert!(d.app.bench.save_controls.unwrap().1);
    assert_eq!(
        data(&d).score["instruments"]["01"]["params"]["voice"],
        "Bass"
    );
    d.click(d.app.bench.save_controls.unwrap().0.center());
    saved(&mut d);
    assert_eq!(
        data(&d).score["instruments"]["01"]["params"]["voice"],
        "Pad"
    );
}

#[test]
fn playing_and_stopped_edits_follow_the_verified_score() {
    let mut d = open();
    let original = d.reference();
    // The open clip loops on its own, and its notes change as it plays.
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    let before = looped(&d, "beat", 256);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(128), &before[..128]);
    let lock = lock_writer(&d);
    click(&mut d, "pad-38-8");
    click(&mut d, "pad-38-9");
    assert!(d.app.playing);
    compare(&d.pull(128), &before[128..256]);
    drop(lock);
    saved(&mut d);
    let revised = d.reference();
    assert_ne!(original, revised);
    assert_eq!(d.app.playing, d.status()["playing"] == true);
    assert!(
        d.app.playing,
        "A pattern edit must keep the running transport"
    );
    compare(&d.pull(96000 - 256), &looped(&d, "beat", 96000)[256..]);
    d.space();
    // Let go of the clip, and the song plays the verified notes.
    let_go(&mut d, "beat0");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(96000), &revised[..96000]);
    d.space();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    click(&mut d, "Graph");
    let old = token(&d);
    d.app
        .page_write(json!({"op":"edit_patch","id":"colour","graph":{}}));
    saved(&mut d);
    assert_eq!(token(&d), old);
    assert!(d.app.display_status().contains("Check edits"));
    assert_eq!(d.reference(), revised);
    click(&mut d, "add-gain");
    saved(&mut d);
    assert_ne!(token(&d), old);
    assert_eq!(d.reference(), revised);
}

#[test]
fn late_ride_under_writer_lock() {
    let mut film = motion::Film("ride", 0);
    let mut d = open();
    let original = d.reference();
    let before = token(&d);
    click(&mut d, "Controls");
    let a = d.app.pages.probes["gain-kit"];
    let start = 672000;
    d.app
        .send(json!({"op":"play","visits":[[start,start+8192]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    let lock = lock_writer(&d);
    compare(&d.pull(128), &original[start..start + 128]);
    d.motion(a);
    d.button(a, true);
    film.snap(
        &mut d,
        "Kit gain held on repeat eight. SQLite writer delayed.",
    );
    let mut at = start + 128;
    for x in [-36., 24., -14.] {
        let t = Instant::now();
        d.motion(a + vec2(x, 0.));
        let audio = d.pull(512);
        let reference = &original[at..at + 512];
        let first = audio
            .iter()
            .zip(reference)
            .position(|(a, b)| (a[0] - b[0]).abs() > 1e-5);
        eprintln!(
            "Manual pointer {x} first changed sample {first:?} block returned {:?} peak {}",
            t.elapsed(),
            audio.iter().flatten().map(|v| v.abs()).fold(0f32, f32::max)
        );
        assert!(first.is_some(), "silent gesture");
        film.snap(
            &mut d,
            &format!(
                "Pointer {x:+} px. First changed sample {} before release.",
                first.unwrap()
            ),
        );
        at += 512;
    }
    d.key(Key::Escape, Modifiers::NONE);
    d.button(a, false);
    d.pull(512);
    at += 512;
    compare(&d.pull(256), &original[at..at + 256]);
    film.snap(
        &mut d,
        "Escape restores original gain and audio while the writer is still blocked.",
    );
    assert_eq!(token(&d), before);
    let t = Instant::now();
    drag(&mut d, "gain-kit", vec2(-30., 0.));
    assert_eq!(token(&d), before);
    drop(lock);
    settle(&mut d, &before);
    eprintln!("Release to saved {:?}", t.elapsed());
    film.snap(&mut d, "Another ride released and saved once.");
    assert_eq!(token(&d).rsplit('.').next(), Some("1"));
    let after = d.reference();
    assert!(original != after);
    for (op, expected) in [("undo", &original), ("redo", &after)] {
        let current = token(&d);
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("test.sqlite")}));
        d.wait(|s| !s.opening() && !s.bridge.unsettled());
        d.app.send(json!({"op":op}));
        settle(&mut d, &current);
        assert!(&d.reference() == expected);
    }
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
    // A marker only labels time, so the loop keeps playing through the save.
    d.app.page_write(json!({"op":"arrange","edits":[
        {"path":["playlist","markers","Last"],"value":672000}
    ]}));
    settle(&mut d, &before);
    assert_eq!(data(&d).playlist.markers["Last"], 672000);
    compare(&d.pull(3072), &reference[673024..676096]);
    compare(&d.pull(4096), &d.looped([672000, 676096], 8192)[4096..]);
}
#[test]
fn reviewer_double() {
    let mut d = open();
    click(&mut d, "Controls");
    eprintln!("tracks {}", data(&d).score["tracks"]);
    d.app
        .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    d.pull(128);
    let lock = lock_writer(&d);
    drag(&mut d, "gain-kit", vec2(-30., 0.));
    d.pull(128);
    let a = d.app.pages.probes["gain-kit"];
    d.motion(a);
    d.button(a, true);
    let p = a + vec2(25., 0.);
    d.motion(p);
    let out = d.inspect(|s| s.pull(128)).unwrap();
    d.app.receive();
    eprintln!(
        "second drag held, status {} | preview {:?} | peak {} | pending {}",
        d.app.status,
        d.app.gesture,
        out.iter().flatten().copied().fold(0f32, f32::max),
        d.app.pages.saves.active()
    );
    d.check();
    d.button(p, false);
    drop(lock);
    saved(&mut d);
    assert_eq!(data(&d).score["tracks"]["kit"]["gain"], 1.25);
    assert!(token(&d).ends_with(".2"));
    for expected in [0.15, 0.76] {
        let old = token(&d);
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("test.sqlite")}));
        d.wait(|s| !s.opening() && !s.bridge.unsettled());
        d.app.send(json!({"op":"undo"}));
        settle(&mut d, &old);
        let actual = data(&d).score["tracks"]["kit"]["gain"].as_f64().unwrap();
        eprintln!("reopened undo gain {actual}");
        if expected == 0.76 {
            assert_eq!(actual, expected);
        } else {
            assert!(actual < 0.4);
        }
    }
}

#[test]
fn pending_rides_hold_across_confirmations() {
    for first in ["gain-kit", "gain-backing"] {
        let mut d = open();
        click(&mut d, "Controls");
        let lock = lock_writer(&d);
        drag(&mut d, first, vec2(-30., 0.));
        let gain = data(&d).score["tracks"]["kit"]["gain"].clone();
        d.app
            .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
        d.wait(|s| !s.control.as_ref().unwrap().preparing());
        d.settle_loop(4096);
        let prior = d.pull(4096);
        let a = d.app.pages.probes["gain-kit"];
        d.motion(a);
        d.button(a, true);
        for x in [-10., 22., -22., 25.] {
            d.motion(a + vec2(x, 0.));
        }
        let held = d.pull(4096);
        assert!(held[128..] != prior[128..]);
        drop(lock);
        saved(&mut d);
        assert!(d.app.gesture.is_some());
        let confirmed = d.pull(4096);
        compare(&confirmed[128..], &held[128..]);
        d.key(Key::Escape, Modifiers::NONE);
        d.button(a, false);
        let cancelled = d.pull(4096);
        compare(&cancelled[128..], &prior[128..]);
        assert_eq!(data(&d).score["tracks"]["kit"]["gain"], gain);
        assert!(token(&d).ends_with(".1"));
    }
}

#[test]
fn pending_rides_rejected_while_held() {
    let mut d = open();
    click(&mut d, "Controls");
    d.app
        .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    d.settle_loop(4096);
    let reference = d.pull(4096);
    let db = rusqlite::Connection::open(d.dir.path().join("test.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_write BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'synthetic rejection'); END; BEGIN IMMEDIATE").unwrap();
    drag(&mut d, "gain-kit", vec2(-30., 0.));
    let a = d.app.pages.probes["gain-kit"];
    d.motion(a);
    d.button(a, true);
    d.motion(a + vec2(25., 0.));
    assert!(d.pull(4096)[128..] != reference[128..]);
    drop(db);
    saved(&mut d);
    d.button(a, false);
    assert!(d.app.gesture.is_none());
    assert!(!d.app.unconfirmed.is_empty());
    assert!(token(&d).ends_with(".0"));
    compare(&d.pull(4096)[128..], &reference[128..]);
}

#[test]
fn escape_cancels_ride_in_actual_selected_loop() {
    for pending in [false, true] {
        let mut d = open();
        let path = d.dir.path().join("test.sqlite");
        let v=philoop_music::project_with_registry(&path,json!({"op":"preview","expected":token(&d),"start":672000,"stop":676096,"targets":["score/stem/kit","score/stem/backing"]}),philoop::starter::registry()).unwrap();
        let stem =
            |id: &str| serde_json::from_value::<Vec<[f32; 2]>>(v["targets"][id].clone()).unwrap();
        let kit = stem("score/stem/kit");
        click(&mut d, "Controls");
        let range = Some([672000, 676096]);
        d.app.set_range(range);
        d.app.repeat = true;
        d.space();
        d.wait(|a| a.playing && !a.control.as_ref().unwrap().preparing());
        // The dry kit sounds the same in every pass. Once the echoes of
        // the Glass keys settle, the rest of the mix repeats as well.
        d.settle_loop(4096);
        let settled = d.pull(4096);
        let gain = data(&d).score["tracks"]["kit"]["gain"].as_f64().unwrap() as f32;
        let lock = lock_writer(&d);
        if pending {
            drag(&mut d, "gain-kit", vec2(-30., 0.));
        }
        d.pull(128);
        let to = data(&d).score["tracks"]["kit"]["gain"].as_f64().unwrap() as f32;
        let a = d.app.pages.probes["gain-kit"];
        d.motion(a);
        d.button(a, true);
        d.motion(a + vec2(25., 0.));
        let from = d.app.gesture.as_ref().unwrap().1["edits"][0]["value"]
            .as_f64()
            .unwrap() as f32;
        assert!(from > to + 0.25);
        d.pull(256);
        let epoch = d.status()["epoch"].clone();
        d.key(Key::Escape, Modifiers::NONE);
        d.button(a + vec2(25., 0.), false);
        let actual = d.pull(4096);
        let expected: Vec<[f32; 2]> = (0..4096)
            .map(|i| {
                let j = (384 + i) % 4096;
                let level = from + (to - from) * (i + 1).min(64) as f32 / 64.;
                std::array::from_fn(|c| kit[j][c] * level + (settled[j][c] - kit[j][c] * gain))
            })
            .collect();
        eprintln!(
            "Escape pending={pending} kit {from} -> {to} range {:?} epoch {epoch} clock {}",
            d.app.range,
            d.status()["frame"]
        );
        compare(&actual, &expected);
        assert_eq!(d.app.range, range);
        assert!(d.app.playing && d.app.repeat);
        assert_eq!(d.status()["epoch"], epoch);
        assert_eq!(d.status()["frame"], 672384);
        drop(lock);
        saved(&mut d);
        assert!(token(&d).ends_with(if pending { ".1" } else { ".0" }));
    }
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
    call(json!({"op":"start_monitor","token":head,"visits":[[672000,676096]],"repeat":true}));
    call(
        json!({"op":"audition","token":head,"gesture":"one","edits":[{"path":["tracks","kit","gain"],"value":0.29}]}),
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
            "Agent take {key:?} {} kit {}, unchanged parent {}",
            token(&d),
            expected["tracks"]["kit"]["gain"],
            prior["token"]
        );
    }
}

#[test]
fn patch_moves_and_automation_keep_the_running_mix() {
    let mut d = open();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    click(&mut d, "Graph");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let epoch = d.status()["epoch"].clone();
    let first = d.reference();
    compare(&d.pull(256), &first[..256]);
    let previous = token(&d);
    click(&mut d, "add-gain");
    settle(&mut d, &previous);
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(1024), &first[256..1280]);
    let chain = data(&d).score["tracks"]["backing"]["effects"].clone();
    assert_eq!(chain[0], "colour");
    let prior = token(&d);
    let db = lock_writer(&d);
    for _ in 0..2 {
        click(&mut d, "bypass-colour");
        click(&mut d, "connect-colour");
        assert_eq!(data(&d).score["tracks"]["backing"]["effects"], chain);
    }
    drop(db);
    settle(&mut d, &prior);
    assert_eq!(data(&d).score["tracks"]["backing"]["effects"], chain);
    eprintln!("Rapid reroute state {}", d.status());
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(1024), &first[1280..2304]);
    let t = token(&d);
    d.app.page_write(json!({"op":"arrange","edits":[{"path":["effects","colour","graph","nodes","Brightness","events"],"value":[{"frame":4096,"value":240,"ramp":256}]}]}));
    settle(&mut d, &t);
    let after = d.reference();
    assert!(first[4096..12288] != after[4096..12288]);
    compare(&d.pull(12288 - 2304), &after[2304..12288]);
    let old = token(&d);
    d.app
        .page_write(json!({"op":"edit_patch","id":"colour","graph":{}}));
    saved(&mut d);
    assert_eq!(old, token(&d));
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(8192), &after[12288..20480]);
}

#[test]
fn proof_discovery_keeps_playback() {
    let mut d = open();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    click(&mut d, "Graph");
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
    let own = call(
        json!({"op":"arrange","token":pair["token"],"edits":[{"path":["tracks","kit","gain"],"value":0.33}]}),
    );
    let idea = call(json!({"op":"open","path":agent}));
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
        click(&mut d, "Controls");
        click(&mut d, "Glass Keys");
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

#[test]
fn paired_follow_pause_and_resume() {
    let mut d = open();
    let prior = token(&d);
    d.app.page_write(json!({"op":"arrange","edits":[
        {"path":["tracks","bass"],"value":{"instruments":["low"],"name":"Bass Synth"}},
        {"path":["instruments","low"],"value":{"op":"stock","params":{"wave":"sine","release":0.2,"gain":0.3}}},
        {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["wave","release"]}},
        {"path":["playlist","patterns","riff"],"value":{"name":"Bass","track":"bass","length":3840,"events":{"a":{"tick":0,"duration":480,"velocity":100,"pitch":36}}}},
        {"path":["playlist","placements","line"],"value":{"pattern":"riff","tick":0}}
    ]}));
    settle(&mut d, &prior);
    let mut film = motion::Film("duet", 0);
    let main = d.dir.path().join("test.sqlite");
    let base = philoop::snapshot(&main, None).unwrap();
    d.app.send(json!({"op":"fork","paired":true}));
    d.wait(|s| !s.opening() && !s.reloading && !s.bridge.unsettled());
    let player = d.app.song.as_ref().unwrap().workspace.clone();
    let links = philoop_music::take_links(&player).unwrap();
    let peer = links
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "agent")
        .unwrap();
    let path = player.with_file_name(peer["name"].as_str().unwrap());
    let mut client = philoop::Desk::default();
    let mut agent = |cmd: Value| client.request(&cmd, false).unwrap();
    let initial = agent(json!({"op":"open","path":path,"identity":peer["identity"]}));
    let t = &initial["token"];
    agent(json!({"op":"start_monitor","token":t,"visits":[[0,48000]],"repeat":true}));
    click(&mut d, "Controls");
    d.app.range = Some([0, 4096]);
    d.app.repeat = true;
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let before = d.reference();
    compare(&d.pull(4096), &before[..4096]);
    let prior = token(&d);
    let a = d.app.pages.probes["gain-kit"];
    let b = a + vec2(-18., 0.);
    d.motion(a);
    d.button(a, true);
    d.motion(b);
    let edits = json!([{"path":["instruments","low","params","wave"],"value":"square"}]);
    agent(json!({"op":"audition","gesture":"private","token":t,"edits":edits}));
    let candidate = agent(json!({"op":"preview","start":0,"stop":4096,"token":t,"edits":edits}));
    let expected: Vec<[f32; 2]> =
        serde_json::from_value(candidate["targets"][candidate["target"].as_str().unwrap()].clone())
            .unwrap();
    assert_ne!(&expected[..], &before[..4096]);
    let private = agent(json!({"op":"pull","token":t,"frames":4096,"share_page":2}));
    assert!(private.get("shared_frame").is_none());
    assert!(philoop_music::take_links(&path)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l.get("view").is_none()));
    assert_eq!(private["heard"]["private"], true);
    compare(
        &serde_json::from_value::<Vec<[f32; 2]>>(private["audio"].clone()).unwrap(),
        &expected,
    );
    let riding = d.pull(4096);
    assert_ne!(riding[..], before[..4096]);
    film.snap(
        &mut d,
        "Second loop · musician holds kit fader · agent privately auditions square bass",
    );
    d.button(b, false);
    settle(&mut d, &prior);
    let player_score = philoop::snapshot(&player, None).unwrap();
    // Each pass carries the echoes of the one before, so compare with
    // the loop played straight through at the saved fader level.
    let looped = d.looped([0, 4096], 12288);
    compare(&riding[64..], &looped[4096 + 64..8192]);
    compare(&d.pull(4096), &looped[8192..]);
    assert_ne!(player_score["score"], initial["score"]);
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"],
        initial["score"]
    );
    agent(json!({"op":"cancel","token":t,"gesture":"private"}));
    agent(
        json!({"op":"show_workspace","token":t,"frame":4096,"page":2,"track":"bass","placement":"line"}),
    );
    d.app.stop();
    for key in [
        "Playlist",
        "beat7",
        "Playlist",
        "piano",
        "hit-38-4",
        "select-chord",
    ] {
        click(&mut d, key);
    }
    let personal = d
        .app
        .pages
        .selection(d.app.song.as_ref().unwrap(), "kit")
        .unwrap();
    d.app.send(json!({"op":"open","take":true,"path":path}));
    d.wait(|s| s.pages.following && s.pages.agent_frame == Some(4096) && !s.opening());
    assert_eq!(d.app.song.as_ref().unwrap().tracks[d.app.track].id, "bass");
    film.snap(
        &mut d,
        "Entered agent take · following Controls at frame 4096",
    );
    click(&mut d, "Graph");
    assert!(!d.app.pages.following);
    let p = agent(json!({"op":"pull","token":t,"frames":4096,"share_page":1}));
    compare(
        &serde_json::from_value::<Vec<[f32; 2]>>(p["audio"].clone()).unwrap(),
        &before[4096..8192],
    );
    assert_eq!(p["shared_frame"], 8192);
    d.wait(|a| {
        a.song
            .as_ref()
            .unwrap()
            .links
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["view"]["frame"] == 8192)
    });
    assert_eq!(d.app.pages.agent_frame, Some(4096));
    film.snap(
        &mut d,
        "Manual navigation pauses following · agent reaches frame 8192",
    );
    click(&mut d, "follow");
    d.wait(|s| s.pages.following && s.pages.agent_frame == Some(8192));
    film.snap(&mut d, "Follow Agent resumes · Playlist at frame 8192");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    agent(
        json!({"op":"audition","token":t,"gesture":"public","edits":[
            {"path":["instruments","low","params","wave"],"value":"triangle"},
            {"path":["tracks","kit","gain"],"value":0.18}
        ]}),
    );
    compare(&d.pull(256), &before[..256]);
    film.snap(
        &mut d,
        "Agent tries triangle bass · listener still hears confirmed sine",
    );
    let committed = agent(json!({"op":"commit","token":t,"gesture":"public"}));
    let t = &committed["token"];
    agent(
        json!({"op":"show_workspace","token":t,"page":2,"frame":8192,"track":"bass","placement":"line"}),
    );
    d.wait(|s| {
        s.song.as_ref().unwrap().token == *t && !s.reloading && s.pages.agent_frame == Some(8192)
    });
    assert!(d.app.playing);
    assert_eq!(
        d.app.song.as_ref().unwrap().pages.as_ref().unwrap().score["instruments"]["low"]["params"]
            ["wave"],
        "triangle"
    );
    let fresh = philoop_music::render(
        &path,
        t.as_str().unwrap(),
        0,
        2048,
        philoop::starter::registry(),
    )
    .unwrap();
    assert!(before[320..2048] != fresh[320..2048]);
    compare(&d.pull(1792)[64..], &fresh[320..2048]);
    film.snap(
        &mut d,
        "Saved triangle bass and kit gain · following matches fresh render after ramp",
    );
    d.app.stop();
    d.app.send(json!({"op":"open","take":true,"path":player}));
    d.wait(|s| !s.opening() && !s.reloading && !s.bridge.unsettled());
    assert_eq!(
        d.app.pages.selection(d.app.song.as_ref().unwrap(), "kit"),
        Some(personal)
    );
    agent(json!({"op":"pull","token":t,"frames":4096}));
    agent(json!({"op":"stop_monitor","token":t}));
    assert_eq!(
        philoop::snapshot(&main, None).unwrap()["score"],
        base["score"]
    );
    assert_eq!(
        philoop::snapshot(&player, None).unwrap()["score"],
        player_score["score"]
    );
    film.snap(
        &mut d,
        "Musician chord restored · independent monitor reached frame 12288",
    );
}

#[test]
fn stock_default_release_pin_and_drag() {
    let mut d = open();
    let prior = token(&d);
    d.app.page_write(json!({"op":"arrange","edits":[
        {"path":["tracks","bass"],"value":{"instruments":["low"],"name":"Bass Synth"}},
        {"path":["instruments","low"],"value":{"op":"stock","params":{"attack":0.005}}},
        {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["attack"]}},
        {"path":["playlist","patterns","riff"],"value":{"name":"Answer","track":"bass","length":3840,"events":{"root":{"tick":0,"duration":240,"velocity":100,"pitch":36}}}},
        {"path":["playlist","placements","line"],"value":{"pattern":"riff","tick":0}}
    ]}));
    settle(&mut d, &prior);
    let path = d.dir.path().join("test.sqlite");
    let base = philoop::snapshot(&path, None).unwrap();
    let original = d.reference();
    let mut film = motion::Film("panel", 0);
    for key in ["line", "Controls"] {
        click(&mut d, key);
    }
    assert_eq!(d.app.song.as_ref().unwrap().tracks[d.app.track].id, "bass");
    film.snap(&mut d, "Bass Synth · tailored attack control");
    click(&mut d, "more-parameters");
    for _ in 0..15 {
        d.frame(vec![]);
    }
    let t = token(&d);
    assert_eq!(base["token"], t);
    assert!(original == d.reference());
    assert!(base["score"]["instruments"]["low"]["params"]
        .get("release")
        .is_none());
    film.snap(&mut d, "More parameters · defaults shown without edits");
    click(&mut d, "pin-release");
    settle(&mut d, &t);
    let pinned = philoop::snapshot(&path, None).unwrap();
    assert_eq!(
        pinned["score"]["playlist"]["panels"]["low"]["pins"],
        json!(["attack", "release"])
    );
    assert_eq!(pinned["score"]["instruments"], base["score"]["instruments"]);
    assert!(original == d.reference());
    click(&mut d, "more-parameters");
    film.snap(&mut d, "Pinned release · identical full mix");
    let t = token(&d);
    drag(&mut d, "param-release", vec2(54., 0.));
    settle(&mut d, &t);
    let changed = d.reference();
    assert!(changed[..6000] == original[..6000]);
    assert!(changed[10800..13000] != original[10800..13000]);
    film.snap(
        &mut d,
        "Release lengthened · new tail audible after frame 10800",
    );
    for (key, want) in [(Key::Z, &original), (Key::Y, &changed), (Key::Z, &original)] {
        d.app.send(json!({"op":"open","path":path}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        click(&mut d, "line");
        click(&mut d, "Controls");
        let before = token(&d);
        eprintln!(
            "Reopened for {key:?}, undo {:?} redo {:?}",
            d.app.pages.history(true),
            d.app.pages.history(false)
        );
        assert!(d.app.pages.can_reverse(key == Key::Z));
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &before);
        assert!(d.reference() == *want);
    }
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"],
        pinned["score"]
    );
    eprintln!("Unwritten release exposed and pinned. Attack unchanged for 6000 frames. Undo and Redo matched all 768000 frames on reopen.");
}

#[test]
#[ignore = "Run explicitly with the reviewed typed compiler"]
fn typed_flare_default_control_on_real_panel() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = philoop::Desk::default();
    let mut call = |cmd: Value| agent.request(&cmd, false).unwrap();
    let new = call(json!({"op":"new","path":path,"playlist":true,"bpm":120}));
    let spec = philoop::typed::template("instrument").unwrap();
    let typed: philoop_engine::processor::Spec = serde_json::from_value(spec.clone()).unwrap();
    let build =
        |id: &str| json!({"id":id,"spec":spec,"authorized_digest":typed.digest(),"params":{}});
    let built = call(
        json!({"op":"change","token":new["token"],"processors":[build("low"),build("bright")],"edits":[
            {"path":["tracks","duo"],"value":{"name":"Two voices","instruments":["low","bright"]}},
            {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["edge"]}},
            {"path":["playlist","panels","bright"],"value":{"name":"Answer","pins":[]}},
            {"path":["playlist","patterns","phrase"],"value":{"name":"Phrase","track":"duo","length":3840,"events":{"x":{"tick":0,"duration":960,"pitch":43,"velocity":80}}}},
            {"path":["playlist","placements","first"],"value":{"pattern":"phrase","tick":0}}
        ]}),
    );
    let opened = call(json!({"op":"inspect"}));
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":path}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    let mut film = motion::Film("flare", 0);
    let enter = |d: &mut Desktop| {
        d.wait(|s| !s.opening() && !s.reloading && !s.bridge.unsettled());
        for id in built["identities"].as_array().unwrap() {
            d.app.send(json!({"op":"authorize","identity":id}));
            saved(d);
        }
        click(d, "first");
        click(d, "Controls");
    };
    let view = |d: &Desktop, id: &str| {
        let node = &data(d).score["instruments"][id];
        let projection = node.to_string();
        for key in ["source", "artifact", "dependencies", "compiler", "identity"] {
            assert!(!projection.contains(key), "{projection}");
        }
        let controls = philoop_music::playlist::instrument_controls(node);
        assert!(!controls.contains_key("freq") && !controls.contains_key("gate"));
        controls["edge"].as_f64().unwrap()
    };
    let hear = |d: &mut Desktop| {
        d.app.position = 0;
        d.space();
        d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
        let audio = d.pull(8192);
        d.space();
        saved(d);
        audio
    };
    enter(&mut d);
    assert!((view(&d, "low") - 0.3).abs() < 1e-6);
    assert!((view(&d, "bright") - 0.3).abs() < 1e-6);
    assert!(d.app.pages.probes.contains_key("param-low-edge"));
    let original = hear(&mut d);
    assert!(original.iter().flatten().any(|v| v.abs() > 0.01));
    film.snap(&mut d, "Agent-created Flare · pinned edge defaults to 0.3");
    click(&mut d, "more-bright");
    for _ in 0..15 {
        d.frame(vec![]);
    }
    assert!(d.app.pages.probes.contains_key("param-bright-edge"));
    assert_eq!(token(&d), opened["token"]);
    let t = token(&d);
    click(&mut d, "pin-bright-edge");
    settle(&mut d, &t);
    let pinned = call(json!({"op":"inspect"}));
    assert_eq!(
        pinned["score"]["instruments"],
        opened["score"]["instruments"]
    );
    assert_eq!(
        pinned["score"]["playlist"]["panels"]["bright"]["pins"],
        json!(["edge"])
    );
    assert!(hear(&mut d) == original);
    film.snap(
        &mut d,
        "Second sparse instrument pinned · both parameter maps still empty",
    );
    let t = token(&d);
    let lock = lock_writer(&d);
    drag(&mut d, "param-low-edge", vec2(43., 0.));
    assert!(d.app.pages.saves.active());
    let edge = view(&d, "low");
    assert!(edge > 0.3);
    assert!((view(&d, "bright") - 0.3).abs() < 1e-6);
    assert_eq!(token(&d), t);
    film.snap(
        &mut d,
        "Saving · edited edge shown while the second voice keeps its own default",
    );
    drop(lock);
    settle(&mut d, &t);
    let saved = call(json!({"op":"inspect"}));
    assert_eq!(saved["score"]["instruments"]["low"]["params"]["edge"], edge);
    assert_eq!(saved["score"]["instruments"]["bright"]["params"], json!({}));
    let changed = hear(&mut d);
    assert!(changed != original);
    let render = call(json!({"op":"preview","token":saved["token"],"start":0,"stop":8192}));
    let expected: Vec<[f32; 2]> =
        serde_json::from_value(render["targets"][render["target"].as_str().unwrap()].clone())
            .unwrap();
    compare(&changed, &expected);
    for (key, want) in [(Key::Z, &original), (Key::Y, &changed)] {
        d.app.send(json!({"op":"open","path":path}));
        enter(&mut d);
        let prior = token(&d);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &prior);
        let shown = view(&d, "low");
        assert!((shown - if key == Key::Z { 0.3 } else { edge }).abs() < 1e-6);
        compare(&hear(&mut d), want);
        film.snap(
            &mut d,
            &format!("Reopened · Ctrl+{key:?} · edge {shown:.3} · 8192 reference frames match"),
        );
    }
}
