//! The Playlist's rehearsals: FL Studio's tools, ruler, tracks, picker and
//! drops through the real frame, each gesture one edit and one undo, with
//! what plays checked against fresh renders.
use super::pages::{self, at, click, settle, token};
use super::*;
use crate::fl::{Focus, Mode};
use crate::windows::Win;

/// A bar of the fixture song at 120 BPM, in frames, and a bar in ticks.
const BAR: u64 = 96000;
const TICKS: f64 = 3840.;

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

/// The fixture song with the Playlist in front.
fn open() -> Desktop {
    let mut d = pages::open();
    front(&mut d);
    d
}

/// Brings the Playlist to the front, as a click on it does.
fn front(d: &mut Desktop) {
    d.app.fl.windows.raise(&Win::Playlist);
    for _ in 0..3 {
        d.frame(vec![]);
    }
}

/// Where a tick on a Playlist track shows, and on the ruler.
fn spot(d: &Desktop, track: u16, tick: f64) -> Pos2 {
    d.app.playlist_spot(track, tick)
}
fn ruler(d: &Desktop, tick: f64) -> Pos2 {
    d.app.playlist_ruler_spot(tick)
}

/// What a hand does on the Playlist. As methods, a gesture can take a spot
/// read from the same desktop.
trait Hand {
    /// Lets egui's double-click window pass, so the next click stands alone.
    fn pause(&mut self);
    /// One click egui cannot pair with the one before.
    fn tap(&mut self, at: Pos2);
    /// A click with keys held.
    fn tap_with(&mut self, at: Pos2, keys: Modifiers);
    /// A press, a move and a release, with keys held.
    fn sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers);
    fn right(&mut self, at: Pos2, pressed: bool);
    fn right_click(&mut self, at: Pos2);
    /// A secondary-button press, move and release, with keys held.
    fn right_sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers);
    /// Types a name into the Playlist's rename field and presses Enter.
    fn rename_to(&mut self, name: &str);
}

impl Hand for Desktop {
    fn pause(&mut self) {
        for _ in 0..24 {
            self.frame(vec![]);
        }
    }
    fn tap(&mut self, at: Pos2) {
        self.pause();
        self.motion(at);
        self.button(at, true);
        self.button(at, false);
        self.frame(vec![]);
    }
    fn tap_with(&mut self, at: Pos2, keys: Modifiers) {
        self.app.probes.modifiers = keys;
        self.tap(at);
        self.app.probes.modifiers = Modifiers::NONE;
    }
    fn sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers) {
        self.pause();
        self.app.probes.modifiers = keys;
        self.motion(from);
        self.button(from, true);
        self.motion(from + (to - from) * 0.5);
        self.motion(to);
        self.button(to, false);
        self.frame(vec![]);
        self.app.probes.modifiers = Modifiers::NONE;
    }
    fn right(&mut self, at: Pos2, pressed: bool) {
        self.frame(vec![
            Input::PointerMoved(at),
            Input::PointerButton {
                pos: at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn right_click(&mut self, at: Pos2) {
        self.pause();
        self.right(at, true);
        self.right(at, false);
        self.frame(vec![]);
    }
    fn right_sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers) {
        self.pause();
        self.app.probes.modifiers = keys;
        self.motion(from);
        self.right(from, true);
        self.motion(from + (to - from) * 0.5);
        self.motion(to);
        self.right(to, false);
        self.frame(vec![]);
        self.app.probes.modifiers = Modifiers::NONE;
    }
    fn rename_to(&mut self, name: &str) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
        *self.app.playlist_typing().expect("a rename field") = name.into();
        self.frame(vec![]);
        self.key(Key::Enter, Modifiers::NONE);
    }
}

/// The pattern clips on a Playlist track, as pattern and tick, in time.
fn on_track(d: &Desktop, track: u16) -> Vec<(String, u64)> {
    let mut clips: Vec<(String, u64)> = data(d)
        .playlist
        .placements
        .values()
        .filter(|p| p.track == track)
        .map(|p| (p.pattern.clone(), p.tick))
        .collect();
    clips.sort_by_key(|c| c.1);
    clips
}

fn clips(pattern: &str, ticks: &[u64]) -> Vec<(String, u64)> {
    ticks.iter().map(|t| (pattern.to_owned(), *t)).collect()
}

/// Every text the next frame paints.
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

fn lock_writer(d: &Desktop) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

fn playing(d: &mut Desktop) {
    d.wait(|s| s.playing && !s.pending());
}

/// A stereo WAV at the song's rate, at one level.
fn wav(path: &std::path::Path, frames: usize, level: f32) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[level; 2]; frames], false).unwrap(),
    )
    .unwrap();
}

#[test]
fn a_pattern_on_the_playlist_becomes_current_and_names_the_window() {
    let mut d = pages::open();
    click(&mut d, "playlist-pocket");
    assert_eq!(d.app.fl.pattern, "pocket");
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Playlist - Arrangement › Pocket"));
}

#[test]
fn the_title_tools_and_snap_work_like_fl_studio() {
    let mut d = open();
    assert!(texts(&mut d)
        .iter()
        .any(|t| t == "Playlist - Arrangement › Glass"));
    assert_eq!(d.app.playlist_mode(), ("Draw", "Line"));
    // FL Studio's keys pick the tools while the Playlist has focus.
    for (key, tool) in [
        (Key::B, "Paint"),
        (Key::D, "Delete"),
        (Key::E, "Select"),
        (Key::P, "Draw"),
    ] {
        d.key(key, Modifiers::NONE);
        assert_eq!(d.app.playlist_mode().0, tool);
    }
    // So do the title's icons.
    click(&mut d, "playlist-paint");
    assert_eq!(d.app.playlist_mode().0, "Paint");
    click(&mut d, "playlist-draw");
    assert_eq!(d.app.playlist_mode().0, "Draw");
    // The magnet opens the snap menu.
    click(&mut d, "playlist-snap");
    d.frame(vec![]);
    click(&mut d, "playlist-snap-bar");
    assert_eq!(d.app.playlist_mode().1, "Bar");
    // With Bar snap a click puts the current pattern at the start of the
    // bar clicked, as one edit.
    let t = token(&d);
    d.tap(spot(&d, 3, 2. * TICKS + 2000.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 3), clips("glass", &[7680]));
    // Alt puts it exactly where the pointer is.
    let t = token(&d);
    d.tap_with(spot(&d, 4, 1234.), Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 4), clips("glass", &[1234]));
    // A key in another window leaves the Playlist's tool alone.
    d.app.fl.windows.raise(&Win::Mixer);
    d.frame(vec![]);
    d.key(Key::D, Modifiers::NONE);
    assert_eq!(d.app.playlist_mode().0, "Draw");
}

#[test]
fn a_click_or_a_drag_puts_the_current_pattern_on_a_track() {
    let mut d = open();
    // With Line snap at FL Studio's zoom the lines are beats. A click on
    // empty space puts Glass, the current pattern, at the beat it is in.
    let t = token(&d);
    d.tap(spot(&d, 3, 1000.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 3), clips("glass", &[960]));
    // Ctrl+Z takes it off again: one gesture, one undo.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(on_track(&d, 3).is_empty());
    // A drag from empty space carries the new clip before it lands.
    let t = token(&d);
    d.sweep(spot(&d, 4, 100.), spot(&d, 5, 4000.), Modifiers::NONE);
    settle(&mut d, &t);
    assert!(on_track(&d, 4).is_empty());
    assert_eq!(on_track(&d, 5), clips("glass", &[3840]));
    // Esc during that drag puts nothing anywhere.
    let t = token(&d);
    d.pause();
    let from = spot(&d, 6, 100.);
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(40., 0.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(from + vec2(60., 0.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    assert!(on_track(&d, 6).is_empty());
    // The picker makes Pocket current, and a click places it.
    click(&mut d, "playlist-pocket");
    let t = token(&d);
    d.tap(spot(&d, 6, 100.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 6), clips("pocket", &[0]));
}

#[test]
fn drag_a_clip_in_time_and_across_tracks_and_shift_drag_copies_it() {
    let mut d = open();
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    // Glass on bar 1 of Track 2 goes a bar later onto Track 4.
    let t = token(&d);
    let from = spot(&d, 2, TICKS / 2.);
    d.sweep(from, from + vec2(bar, 2. * 54.), Modifiers::NONE);
    settle(&mut d, &t);
    let moved = &data(&d).playlist.placements["glass.1"];
    assert_eq!((moved.tick, moved.track), (3840, 4));
    // Its old place is empty and nothing else moved.
    assert_eq!(on_track(&d, 2).first().map(|c| c.1), Some(3840));
    // Undo puts it back.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let back = &data(&d).playlist.placements["glass.1"];
    assert_eq!((back.tick, back.track), (0, 2));
    // A drag down with a little sideways wobble keeps the time.
    let t = token(&d);
    let from = spot(&d, 2, 3. * TICKS + TICKS / 2.);
    d.sweep(from, from + vec2(2., 54.), Modifiers::NONE);
    settle(&mut d, &t);
    let down = &data(&d).playlist.placements["glass.4"];
    assert_eq!((down.tick, down.track), (11520, 3));
    // Shift+drag copies: Glass on bar 2 stays, and a copy lands on Track 5.
    let t = token(&d);
    let from = spot(&d, 2, TICKS + TICKS / 2.);
    d.sweep(from, from + vec2(0., 3. * 54.), Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["glass.2"].track, 2);
    assert_eq!(on_track(&d, 5), clips("glass", &[3840]));
    // Esc during a drag leaves the clip where it was, and saves nothing.
    let t = token(&d);
    d.pause();
    let from = spot(&d, 1, TICKS / 2.);
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(30., 80.));
    d.key(Key::Escape, Modifiers::NONE);
    d.motion(from + vec2(60., 120.));
    d.button(from + vec2(60., 120.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    let kept = &data(&d).playlist.placements["pocket.1"];
    assert_eq!((kept.tick, kept.track), (0, 1));
}

#[test]
fn right_click_deletes_and_a_right_drag_or_the_delete_tool_sweeps_several() {
    let mut d = open();
    // A right click deletes the clip under it. Its pattern stays.
    let t = token(&d);
    d.right_click(spot(&d, 2, TICKS / 2.));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("glass.1"));
    assert!(data(&d).playlist.patterns.contains_key("glass"));
    // A right drag across Pocket on bars 2 to 4 deletes all three as one
    // edit, and one undo brings them back.
    let t = token(&d);
    let (from, to) = (spot(&d, 1, 1.5 * TICKS), spot(&d, 1, 3.5 * TICKS));
    d.pause();
    d.right(from, true);
    d.frame(vec![Input::PointerMoved(from + (to - from) * 0.5)]);
    d.frame(vec![Input::PointerMoved(to)]);
    d.right(to, false);
    d.frame(vec![]);
    settle(&mut d, &t);
    assert_eq!(
        on_track(&d, 1),
        clips("pocket", &[0, 15360, 19200, 23040, 26880])
    );
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 8);
    // Esc during a right drag deletes nothing.
    let t = token(&d);
    d.pause();
    d.right(from, true);
    d.frame(vec![Input::PointerMoved(to)]);
    d.key(Key::Escape, Modifiers::NONE);
    d.right(to, false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    // FL Studio's Delete tool deletes on a click, and on a drag what it
    // crosses, as one edit.
    d.key(Key::D, Modifiers::NONE);
    let t = token(&d);
    d.tap(spot(&d, 2, 7.5 * TICKS));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("glass.8"));
    let t = token(&d);
    d.sweep(
        spot(&d, 2, 4.5 * TICKS),
        spot(&d, 2, 6.5 * TICKS),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2), clips("glass", &[3840, 7680, 11520]));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).len(), 6);
}

#[test]
fn double_click_opens_the_pattern_in_the_piano_roll_or_the_channel_rack() {
    let mut d = open();
    // Pocket's clip: Pocket becomes current and the Piano roll opens on
    // its first channel, the selected Kick.
    d.pause();
    let pocket = spot(&d, 1, 2.5 * TICKS);
    d.motion(pocket);
    for pressed in [true, false, true, false] {
        d.button(pocket, pressed);
    }
    d.frame(vec![]);
    assert_eq!(d.app.fl.pattern, "pocket");
    assert_eq!(d.app.fl.channel, "kick");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::PianoRoll));
    // Glass's clip: Keys has its notes, so the Piano roll shows it, with
    // its insert.
    front(&mut d);
    d.pause();
    let glass = spot(&d, 2, 1.5 * TICKS);
    d.motion(glass);
    for pressed in [true, false, true, false] {
        d.button(glass, pressed);
    }
    d.frame(vec![]);
    assert_eq!(d.app.fl.pattern, "glass");
    assert_eq!(d.app.fl.channel, "keys");
    assert_eq!(d.app.fl.insert, "4");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::PianoRoll));
    // An empty pattern opens the Channel rack, as FL Studio's Edit pattern
    // does.
    let t = token(&d);
    d.app.fl_edit(json!({"op":"new_pattern","id":"blank"}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"place","pattern":"blank","track":3,"tick":0}));
    settle(&mut d, &t);
    front(&mut d);
    d.pause();
    let blank = spot(&d, 3, TICKS / 2.);
    d.motion(blank);
    for pressed in [true, false, true, false] {
        d.button(blank, pressed);
    }
    d.frame(vec![]);
    assert_eq!(d.app.fl.pattern, "blank");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::ChannelRack));
    // Nothing was placed by the clicks.
    assert_eq!(on_track(&d, 3), clips("blank", &[0]));
}

#[test]
fn ctrl_drag_box_selects_for_the_agent_and_delete_removes_the_selection() {
    let mut d = open();
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    // Ctrl+drag a box over bars 2 and 3 of Tracks 1 and 2.
    d.sweep(
        spot(&d, 1, 1.5 * TICKS) - vec2(0., 20.),
        spot(&d, 2, 2.5 * TICKS),
        Modifiers::COMMAND,
    );
    let mut picked = d.app.playlist_picked();
    picked.sort();
    assert_eq!(picked, ["glass.2", "glass.3", "pocket.2", "pocket.3"]);
    // A request to the agent is about the first of them.
    assert_eq!(d.app.fl.focus, Focus::Clip("pocket.2".into()));
    assert!(texts(&mut d).iter().any(|t| t == "Pattern clip selected"));
    // Dragging one of them takes them all, as one edit.
    let t = token(&d);
    let from = spot(&d, 1, 2.5 * TICKS);
    d.sweep(from, from + vec2(0., 2. * 54.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 3), clips("pocket", &[3840, 7680]));
    assert_eq!(on_track(&d, 4), clips("glass", &[3840, 7680]));
    // Delete removes them all at once, and one undo brings them back.
    let t = token(&d);
    d.key(Key::Delete, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(on_track(&d, 3).is_empty() && on_track(&d, 4).is_empty());
    assert!(d.app.playlist_picked().is_empty());
    assert_eq!(d.app.fl.focus, Focus::None);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 3).len(), 2);
    // The Select tool picks a clip with a click, and Shift adds another.
    d.key(Key::E, Modifiers::NONE);
    d.tap(spot(&d, 1, 0.5 * TICKS));
    assert_eq!(d.app.playlist_picked(), ["pocket.1"]);
    d.tap_with(spot(&d, 2, 0.5 * TICKS), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["glass.1", "pocket.1"]);
    // Of clips at the same time, the top track's comes first.
    assert_eq!(d.app.fl.focus, Focus::Clip("pocket.1".into()));
    d.tap_with(spot(&d, 1, 0.5 * TICKS), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["glass.1"]);
    assert_eq!(d.app.fl.focus, Focus::Clip("glass.1".into()));
    // A click on empty space lets go of them, and the request is about the
    // whole song again.
    d.tap(spot(&d, 9, 0.5 * TICKS));
    assert!(d.app.playlist_picked().is_empty());
    assert_eq!(d.app.fl.focus, Focus::None);
    // Another window's pick stays when the Playlist lets go.
    d.app.focus(Focus::Channel("kick".into()));
    d.tap(spot(&d, 9, 0.5 * TICKS));
    assert_eq!(d.app.fl.focus, Focus::Channel("kick".into()));
}

#[test]
fn paint_drags_out_copies_along_a_track() {
    let mut d = open();
    click(&mut d, "playlist-pocket");
    d.key(Key::B, Modifiers::NONE);
    // A paint drag from bar 1 of Track 5 into bar 3 lays Pocket back to
    // back, as one edit.
    let t = token(&d);
    d.sweep(spot(&d, 5, 100.), spot(&d, 6, 2.5 * TICKS), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), clips("pocket", &[0, 3840, 7680]));
    assert!(on_track(&d, 6).is_empty());
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(on_track(&d, 5).is_empty());
    // Esc while painting lays nothing.
    let t = token(&d);
    d.pause();
    let from = spot(&d, 5, 100.);
    d.motion(from);
    d.button(from, true);
    d.motion(spot(&d, 5, 3.5 * TICKS));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(spot(&d, 5, 3.5 * TICKS), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    // In Draw, Shift+drag on empty space paints too, as in FL Studio.
    d.key(Key::P, Modifiers::NONE);
    let t = token(&d);
    d.sweep(
        spot(&d, 7, TICKS + 100.),
        spot(&d, 7, 2.2 * TICKS),
        Modifiers::SHIFT,
    );
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 7), clips("pocket", &[3840, 7680]));
}

#[test]
fn the_clip_menu_makes_unique_renames_and_deletes() {
    let mut d = open();
    // Make unique gives the last Pocket a pattern of its own, Pocket #2.
    click(&mut d, "clip-menu-pocket.8");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "clip-menu-unique");
    settle(&mut d, &t);
    let own = data(&d).playlist.placements["pocket.8"].pattern.clone();
    assert_ne!(own, "pocket");
    assert_eq!(data(&d).playlist.patterns[&own].name, "Pocket #2");
    // Rename names that pattern alone.
    click(&mut d, "clip-menu-pocket.8");
    d.frame(vec![]);
    click(&mut d, "clip-menu-rename");
    let t = token(&d);
    d.rename_to("Ending");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.patterns[&own].name, "Ending");
    assert_eq!(data(&d).playlist.patterns["pocket"].name, "Pocket");
    // The clip shows its new name.
    assert!(texts(&mut d).iter().any(|t| t == "Ending"));
    // Delete takes the clip away and leaves its pattern.
    click(&mut d, "clip-menu-glass.1");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "clip-menu-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("glass.1"));
    // Edit pattern opens it, as a double-click does.
    click(&mut d, "clip-menu-glass.2");
    d.frame(vec![]);
    click(&mut d, "clip-menu-edit");
    d.frame(vec![]);
    assert_eq!(d.app.fl.pattern, "glass");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::PianoRoll));
}

#[test]
fn track_headers_rename_and_mute_their_tracks() {
    let mut d = open();
    let original = d.reference();
    // A right click on a header opens its menu; Rename, color… renames the track.
    d.right_click(at(&d, "track-3"));
    d.frame(vec![]);
    click(&mut d, "track-menu-rename");
    let t = token(&d);
    d.rename_to("Keys");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.track_name(3), "Keys");
    assert!(texts(&mut d).iter().any(|t| t == "Keys"));
    // The mute light silences every clip on Track 1, and they dim.
    let t = token(&d);
    click(&mut d, "track-mute-1");
    settle(&mut d, &t);
    assert!(data(&d).playlist.muted(1));
    let muted = d.reference();
    assert_ne!(muted[..9600], original[..9600]);
    d.space();
    playing(&mut d);
    compare(&d.pull(9600), &muted[..9600]);
    d.space();
    // Lit again, Track 1 plays and leaves the score as it was.
    let t = token(&d);
    click(&mut d, "track-mute-1");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.tracks.contains_key("1"));
    assert!(d.reference() == original);
    // Back to "Track 3", the name leaves the score too.
    d.right_click(at(&d, "track-3"));
    d.frame(vec![]);
    click(&mut d, "track-menu-rename");
    let t = token(&d);
    d.rename_to("Track 3");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.tracks.contains_key("3"));
}

#[test]
fn markers_add_rename_move_and_delete() {
    let mut d = open();
    // Alt+T marks the song position.
    d.tap(ruler(&d, 2. * TICKS));
    assert_eq!(d.app.position, 2 * BAR);
    let t = token(&d);
    d.key(Key::T, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers.get("Marker 1"), Some(&7680));
    // A right click on a marker renames it.
    d.right_click(at(&d, "marker-Turn"));
    d.frame(vec![]);
    click(&mut d, "marker-rename");
    let t = token(&d);
    d.rename_to("Chorus");
    settle(&mut d, &t);
    let markers = &data(&d).playlist.markers;
    assert_eq!(
        (markers.get("Chorus"), markers.get("Turn")),
        (Some(&15360), None)
    );
    // A drag moves it, as one edit.
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let t = token(&d);
    let held = at(&d, "marker-Chorus");
    d.sweep(held, held + vec2(2. * bar, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers["Chorus"], 23040);
    // Esc during a drag leaves it there.
    let t = token(&d);
    d.pause();
    let held = at(&d, "marker-Chorus");
    d.motion(held);
    d.button(held, true);
    d.motion(held - vec2(bar, 0.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(held - vec2(bar, 0.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    // A click on a marker moves the song position to it.
    d.tap(at(&d, "marker-Chorus"));
    assert_eq!(d.app.position, 6 * BAR);
    // The right click menu deletes it.
    d.right_click(at(&d, "marker-Chorus"));
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "marker-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.markers.contains_key("Chorus"));
    // A right click on the ruler adds one where it was clicked.
    d.right_click(ruler(&d, 3. * TICKS));
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "ruler-add-marker");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers.get("Marker 2"), Some(&11520));
}

#[test]
fn the_picker_drags_patterns_and_samples_onto_tracks() {
    let mut d = open();
    // Pocket from the picker onto bar 3 of Track 6.
    let t = token(&d);
    d.sweep(
        at(&d, "playlist-pocket"),
        spot(&d, 6, 2. * TICKS + 300.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 6), clips("pocket", &[7680]));
    // Esc on the way puts nothing down.
    let t = token(&d);
    d.pause();
    let from = at(&d, "playlist-pocket");
    d.motion(from);
    d.button(from, true);
    d.motion(spot(&d, 7, 100.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(spot(&d, 7, 100.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    // A WAV on the Playlist lists its sample under the Audio picker tab.
    // Dragged from there it plays again on another track.
    let loop_wav = d.dir.path().join("Loop.wav");
    wav(&loop_wav, 4800, 0.25);
    let t = token(&d);
    d.files(
        Some(spot(&d, 7, 100.)),
        std::slice::from_ref(&loop_wav),
        true,
    );
    settle(&mut d, &t);
    click(&mut d, "picker-tab-audio");
    d.frame(vec![]);
    let t = token(&d);
    d.sweep(
        at(&d, "picker-audio-Loop"),
        spot(&d, 8, TICKS + 300.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let audio = &data(&d).view.audio;
    assert_eq!(audio.len(), 2);
    let copy = audio.iter().find(|a| a.lane == 8).unwrap();
    assert_eq!(
        (copy.take.as_str(), copy.start, copy.end),
        ("Loop", BAR, BAR + 4800)
    );
    // A click on the sample picks its clips for the agent.
    click(&mut d, "picker-audio-Loop");
    assert_eq!(d.app.playlist_picked().len(), 2);
    assert!(matches!(d.app.fl.focus, Focus::Audio(_)));
}

#[test]
fn scrolling_reaches_track_500_and_ctrl_wheel_zooms_around_the_pointer() {
    let mut d = open();
    // The wheel scrolls the tracks, drawn as they come into view.
    d.motion(spot(&d, 3, TICKS));
    for _ in 0..8 {
        d.frame(vec![Input::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., -4000.),
            modifiers: Modifiers::NONE,
        }]);
        (0..20).for_each(|_| d.frame(vec![]));
    }
    let last = at(&d, "track-500");
    let window = d.app.fl.windows.rect(&Win::Playlist).unwrap();
    assert!(window.contains(last), "{last:?}");
    let t = token(&d);
    d.tap(spot(&d, 500, 100.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 500), clips("glass", &[0]));
    // The scroll bar takes them back to Track 1.
    let thumb = at(&d, "playlist-vthumb");
    d.sweep(thumb, thumb - vec2(0., 2000.), Modifiers::NONE);
    d.app.pages.probes.remove("track-1");
    d.frame(vec![]);
    assert!((at(&d, "track-1").y - spot(&d, 1, 0.).y).abs() < 1.);
    // Ctrl+wheel zooms time around the pointer.
    let (zoom, _) = d.app.playlist_zoom();
    let under = spot(&d, 2, 5. * TICKS);
    d.motion(under);
    d.frame(vec![Input::Zoom(2.)]);
    d.frame(vec![]);
    assert_eq!(d.app.playlist_zoom().0, 2. * zoom);
    assert!((spot(&d, 2, 5. * TICKS).x - under.x).abs() < 0.01);
    // Shift+wheel scrolls time.
    d.frame(vec![Input::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0., -400.),
        modifiers: Modifiers::SHIFT,
    }]);
    (0..20).for_each(|_| d.frame(vec![]));
    assert!(spot(&d, 2, 5. * TICKS).x < under.x - 300.);
}

#[test]
fn the_playlist_ruler_clips_and_stop_work_like_fl_studio() {
    let mut d = open();
    let [one, two, three, four, five] = [0., 1., 2., 3., 4.].map(|bar| ruler(&d, bar * TICKS));
    let one = one + vec2(2., 0.);
    // A plain drag on the ruler moves the song position and selects
    // nothing. Like a click there, it plays the song: SONG.
    d.key(Key::L, Modifiers::NONE);
    assert_eq!(d.app.fl.mode, Mode::Pattern);
    d.sweep(two, four, Modifiers::NONE);
    assert_eq!(d.app.range, None);
    assert_eq!(d.app.position, 3 * BAR);
    assert_eq!(d.app.fl.mode, Mode::Song);
    // Ctrl+drag selects a range and puts the song position at its start.
    d.sweep(two, four, Modifiers::COMMAND);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    assert_eq!(d.app.position, BAR);
    // A click keeps it. Inside it the song position goes where you click,
    // after it to the same point in the loop and before it to its start.
    d.tap(three);
    assert_eq!(d.app.position, 2 * BAR);
    d.tap(five);
    assert_eq!(d.app.position, 2 * BAR);
    d.tap(one);
    assert_eq!(d.app.position, BAR);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    // While it plays, a click inside jumps there and keeps the range. A
    // double-click clears it.
    d.space();
    playing(&mut d);
    d.tap(three);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    d.pause();
    for _ in 0..2 {
        d.button(three, true);
        d.button(three, false);
    }
    d.frame(vec![]);
    assert_eq!(d.app.range, None);
    assert!(d.app.playing);
    // Ctrl+click clears a range too. Changing the range while a restart is
    // still being prepared stops playback instead, so let it start.
    playing(&mut d);
    d.sweep(two, four, Modifiers::COMMAND);
    assert!(d.app.range.is_some());
    d.tap_with(three, Modifiers::COMMAND);
    assert_eq!(d.app.range, None);
    assert!(d.app.playing);
    // Stop returns to where playback started.
    d.space();
    assert!(!d.app.playing);
    d.tap(four);
    assert_eq!(d.app.position, 3 * BAR);
    d.space();
    playing(&mut d);
    d.pull(4800);
    d.space();
    assert!(!d.app.playing);
    assert_eq!(d.app.position, 3 * BAR);
    // In a range too.
    d.sweep(two, four, Modifiers::COMMAND);
    d.tap(three);
    d.space();
    playing(&mut d);
    d.pull(4800);
    d.space();
    assert_eq!(d.app.position, 2 * BAR);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    // With the Draw tool a right click deletes a clip.
    let t = token(&d);
    d.right_click(spot(&d, 1, TICKS / 2.));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("pocket.1"));
    // Ctrl+wheel zooms in, keeping the time under the pointer.
    let width = |d: &Desktop| ruler(d, TICKS).x - ruler(d, 0.).x;
    let before = width(&d);
    let under = spot(&d, 3, 2. * TICKS);
    d.motion(under);
    d.frame(vec![Input::Zoom(1.5)]);
    d.frame(vec![]);
    assert!(
        (width(&d) - before * 1.5).abs() < 0.01,
        "{before} {}",
        width(&d)
    );
    assert!((spot(&d, 3, 2. * TICKS).x - under.x).abs() < 0.01);
}

/// Like FL Studio, a press on the ruler while the song plays moves it at
/// once, and the song follows the marker while it is dragged. Letting go
/// plays on from there without moving it again.
#[test]
fn dragging_the_ruler_while_playing_moves_the_song_as_it_goes() {
    // Two clips and a note on beat 2, with no effects or releases to ring
    // on, so each move sounds as a fresh render there does.
    let mut d = Desktop::open("basic", Output::Manual);
    front(&mut d);
    let r = d.reference();
    d.space();
    playing(&mut d);
    compare(&d.pull(1000), &r[..1000]);
    // Sixteenths of the first beat, with Alt so they don't snap.
    let [two, three, four] = [240., 480., 720.].map(|tick| ruler(&d, tick));
    d.pause();
    d.app.probes.modifiers = Modifiers::ALT;
    d.motion(three);
    d.button(three, true);
    // Heard from the next frame, before the button comes up.
    assert_eq!(d.app.position, 12000);
    compare(&d.pull(500), &r[12000..12500]);
    d.motion(two);
    assert_eq!(d.app.position, 6000);
    compare(&d.pull(500), &r[6000..6500]);
    d.motion(four);
    compare(&d.pull(500), &r[18000..18500]);
    d.button(four, false);
    d.frame(vec![]);
    compare(&d.pull(500), &r[18500..19000]);
    // A click moves it on the press too, and its release moves nothing.
    d.pause();
    d.motion(two);
    d.button(two, true);
    compare(&d.pull(500), &r[6000..6500]);
    d.button(two, false);
    d.frame(vec![]);
    d.app.probes.modifiers = Modifiers::NONE;
    compare(&d.pull(500), &r[6500..7000]);
    assert!(d.app.playing);
    // Stop returns to where it was moved last, as in FL Studio.
    d.space();
    assert_eq!(d.app.position, 6000);
}

/// Like FL Studio, the song plays on through an edit the running mix
/// cannot take, such as a new sample on the Playlist. There is no Stop and
/// the playhead keeps its place.
#[test]
fn a_sample_dropped_while_playing_plays_on_from_where_the_song_is() {
    let mut d = open();
    d.space();
    playing(&mut d);
    let at = BAR + 4800;
    d.pull(at as usize);
    // A WAV dropped on Track 7 late in bar 2.
    let loop_wav = d.dir.path().join("Loop.wav");
    wav(&loop_wav, 4800, 0.25);
    let t = token(&d);
    d.files(
        Some(spot(&d, 7, 1.5 * TICKS)),
        std::slice::from_ref(&loop_wav),
        true,
    );
    settle(&mut d, &t);
    d.caught_up();
    assert!(d.app.playing);
    assert_eq!(d.status()["frame"], at);
    // Past the first frames, where the Colour lowpass on Keys starts over
    // with the new mix, it is the edited song from where it was.
    let r = d.reference();
    let heard = d.pull(48000);
    compare(&heard[64..], &r[at as usize + 64..][..48000 - 64]);
    let clip = data(&d).view.audio.iter().find(|a| a.lane == 7).unwrap();
    assert!((at..at + 48000).contains(&clip.start), "{}", clip.start);
    assert!(d.app.playing);
    d.wait(|a| a.position == at + 48000);
    // Stop returns to where playback started, as before.
    d.space();
    assert_eq!(d.app.position, 0);
}

#[test]
fn changing_the_playing_loop_follows_the_new_range_through_wrap() {
    let mut d = open();
    // An echo after Colour on Keys' insert. A Sampler stops at the loop
    // point, but its echoes ring on.
    let echo = json!({"op":"patch","graph":{"nodes":{
        "left":{"op":"input","channel":0},
        "right":{"op":"input","channel":1},
        "wet_l":{"op":"delay","input":"left","frames":18000,"feedback":0.5},
        "wet_r":{"op":"delay","input":"right","frames":18000,"feedback":0.5},
        "Left":{"op":"add","a":"left","b":"wet_l"},
        "Right":{"op":"add","a":"right","b":"wet_r"}
    },"outputs":["Left","Right"]}});
    let t = token(&d);
    d.app.fl_edit(json!({"op":"arrange","edits":[
        {"path":["effects","echo"],"value":echo},
        {"path":["tracks","4","effects"],"value":["colour","echo"]}
    ]}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"delete_clip","placement":"glass.8"}));
    settle(&mut d, &t);
    let reference = d.reference();
    assert_ne!(reference[..2048], reference[672000..674048]);
    // Ctrl+drag the last bar on the ruler and play it on repeat.
    d.sweep(
        ruler(&d, 7. * TICKS),
        ruler(&d, 8. * TICKS),
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.range, Some([7 * BAR, 8 * BAR]));
    d.app.repeat = true;
    d.space();
    playing(&mut d);
    // Like a DAW, the range starts at once with fresh effects, as a fresh
    // session plays it.
    let looped = d.looped([672000, 768000], 98048);
    compare(&d.pull(96000), &looped[..96000]);
    // The echoes at the end of the first pass ring into the second.
    assert_ne!(looped[96000..], looped[..2048]);
    compare(&d.pull(2048), &looped[96000..]);
    // Ctrl+drag another range while it plays. It waits for the button to
    // come up, then plays from its start at once. The mix rings on, as
    // for a click on the ruler.
    let (from, to) = (ruler(&d, TICKS), ruler(&d, 2. * TICKS));
    d.pause();
    d.app.probes.modifiers = Modifiers::COMMAND;
    d.motion(from);
    d.button(from, true);
    d.motion(to);
    assert_eq!(d.app.range, Some([7 * BAR, 8 * BAR]));
    d.button(to, false);
    d.app.probes.modifiers = Modifiers::NONE;
    assert_eq!(d.app.range, Some([BAR, 2 * BAR]));
    compare(
        &d.pull(2048),
        &d.moved([672000, 768000], 98048, [BAR, 2 * BAR], 2048),
    );
    d.space();
}

#[test]
fn exact_range_uses_the_tempo_change_inside_a_step() {
    let mut d = open();
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],["1/8",240]]},
        {"path":["playlist","placements","pocket.1","tick"],"value":120}
    ]}));
    settle(&mut d, &t);
    assert_eq!(data(&d).view.bounds["pocket.1"], [3000, 51000]);
    // Like FL Studio's, the bars stay even whatever the tempo: the clip
    // starts an eighth of a beat in.
    let eighth = spot(&d, 1, 120.).x - spot(&d, 1, 0.).x;
    let beat = spot(&d, 1, 960.).x - spot(&d, 1, 0.).x;
    assert!((8. * eighth - beat).abs() < 0.01);
    // Ctrl+click picks it, and a request to the agent covers exactly its
    // frames.
    d.tap_with(spot(&d, 1, 1920.), Modifiers::COMMAND);
    assert_eq!(d.app.fl.focus, Focus::Clip("pocket.1".into()));
    assert!(texts(&mut d).iter().any(|t| t == "00:00.062 – 00:01.062"));
    // Zoomed in until steps show, a Ctrl+drag over the first step of the
    // ruler takes the tempo change inside it.
    d.motion(spot(&d, 1, 0.));
    d.frame(vec![Input::Zoom(8.)]);
    d.frame(vec![]);
    d.sweep(
        ruler(&d, 0.) + vec2(1., 0.),
        ruler(&d, 240.),
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.range, Some([0, 4500]));
    // The range is what a request is about now.
    assert_eq!(d.app.fl.focus, Focus::None);
    assert!(texts(&mut d).iter().any(|t| t == "00:00.000 – 00:00.093"));
    // It plays on repeat as a render of the range does.
    d.app.repeat = true;
    d.space();
    playing(&mut d);
    compare(&d.pull(9000), &d.looped([0, 4500], 9000));
    d.space();
}

#[test]
fn playlist_miniatures_follow_the_tempo_map_and_ruler() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],[2,240]]}
    ]}));
    settle(&mut d, &t);
    let view = &data(&d).view;
    assert_eq!(view.bounds["pocket.1"], [0, 72000]);
    assert!(view.miniatures["pocket.1"].contains(&(48000, 51000, 60)));
    d.frame(vec![]);
    // The hat on beat 3 sits on the ruler's line for beat 3, which the tempo
    // map puts at frame 48,000. The bars stay even, as in FL Studio.
    let hat = at(&d, "mini-pocket.1-hat-8");
    let third = ruler(&d, 1920.);
    assert!((hat.x - third.x).abs() < 0.01, "{hat:?} {third:?}");
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    assert!((2. * (third.x - ruler(&d, 0.).x) - bar).abs() < 0.01);
    // A click there puts the song position at the hat's frame, and the
    // playhead on its line.
    d.tap(third + vec2(1., 0.));
    assert_eq!(d.app.position, 48000);
    d.frame(vec![]);
    assert!((at(&d, "playhead").x - third.x).abs() < 0.01);
    // Beat 3 of bar 2 comes four beats of 240 BPM later.
    d.tap(ruler(&d, TICKS + 1920.));
    assert_eq!(d.app.position, 96000);
}

#[test]
fn a_new_song_grows_while_it_plays_and_the_timeline_runs_on() {
    let dir = tempfile::tempdir().unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"new","playlist":true,"bpm":120,"path":dir.path().join("test.phlp")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    front(&mut d);
    let song = d.app.song.as_ref().unwrap();
    // The empty bar is the whole song, with fifteen empty bars to scroll.
    assert_eq!((song.frames, song.room), (BAR, 16 * BAR));
    // Like FL Studio the song loops at its End until Repeat is turned off.
    assert!(d.app.repeat);
    d.app.repeat = false;
    // A Kick Sampler with a kick on the last sixteenth of Pattern 1.
    let kick = d.dir.path().join("Kick.wav");
    fixture::write_sound(&kick, "Kick").unwrap();
    d.app.fl_edit_later(json!({"op":"add_channel","file":kick}));
    d.saved();
    d.app
        .fl_edit(json!({"op":"notes","pattern":"pattern-1","set":{"last":
        {"channel":"kick","tick":3600,"duration":240,"pitch":60,"velocity":110}}}));
    d.saved();
    // A click on bar 1 of Track 1 puts Pattern 1 there, a bar long.
    let t = token(&d);
    d.tap(spot(&d, 1, 100.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1), clips("pattern-1", &[0]));
    assert_eq!(d.app.song.as_ref().unwrap().frames, BAR);
    let end = at(&d, "song-end");
    // A new song starts in PAT. A click on the ruler plays the song.
    assert_eq!(d.app.fl.mode, Mode::Pattern);
    d.tap(ruler(&d, 0.) + vec2(1., 0.));
    assert_eq!(d.app.fl.mode, Mode::Song);
    d.space();
    playing(&mut d);
    let mut heard = d.pull(BAR as usize);
    // A click on bar 9 while it plays puts Pattern 1 there, and the song
    // grows.
    let t = token(&d);
    d.tap(spot(&d, 1, 8. * TICKS + 100.));
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().frames, 9 * BAR);
    assert!(at(&d, "song-end").x > end.x);
    // Playback carries on into the new bars and past the End.
    assert!(d.app.playing);
    heard.extend(d.pull(10 * BAR as usize));
    let expected = d.render(11 * BAR);
    let kick = (8 * BAR + 15 * 6000) as usize;
    assert!(expected[kick..kick + 4800].iter().any(|f| f[0] != 0.));
    compare(&heard, &expected);
    assert!(d.app.playing);
    d.space();
    d.saved();
    // Scrolling right keeps finding empty bars.
    let room = d.app.song.as_ref().unwrap().room;
    d.motion(spot(&d, 3, 2. * TICKS));
    for _ in 0..4 {
        d.frame(vec![Input::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(-800., 0.),
            modifiers: Modifiers::NONE,
        }]);
        (0..20).for_each(|_| d.frame(vec![]));
    }
    let scrolled = d.app.playlist_zoom().1;
    assert!(
        scrolled > 2. * room as f64 / BAR as f64 * TICKS,
        "{scrolled}"
    );
    // Click the ruler far past the End and play from there.
    d.tap(ruler(&d, scrolled + 4. * TICKS + 10.));
    let start = d.app.position;
    assert!(start > 2 * room, "{start}");
    d.space();
    playing(&mut d);
    compare(&d.pull(4800), &d.render(start + 4800)[start as usize..]);
    d.space();
    d.saved();
    // Undo shrinks the song under a parked song position, which stays.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().frames, BAR);
    assert_eq!(d.app.position, start);
}

#[test]
fn overlapping_clips_share_their_track_row() {
    let mut d = open();
    let heads = [2, 3, 4].map(|n| at(&d, &format!("track-{n}")));
    let beat = ruler(&d, 960.).x - ruler(&d, 0.).x;
    // Drag the last Glass a beat earlier, so it overlaps the one before.
    let t = token(&d);
    let from = spot(&d, 2, 7. * TICKS + 1920.);
    d.sweep(from, from - vec2(beat, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let last = &data(&d).playlist.placements["glass.8"];
    assert_eq!((last.tick, last.track), (25920, 2));
    // Like FL Studio, both stay on Track 2 and no track moves.
    assert_eq!(at(&d, "clip-glass.8").y, at(&d, "clip-glass.7").y);
    assert_eq!([2, 3, 4].map(|n| at(&d, &format!("track-{n}"))), heads);
    // The later one draws over the earlier one, see-through: its body lets
    // the earlier clip's last note show under it.
    let left = spot(&d, 2, 25920.).x;
    let shapes = d.frame_output(vec![], false).shapes;
    let body = shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if (r.rect.left() - left).abs() < 0.5 && r.rect.height() > 40. => {
                Some(r.fill)
            }
            _ => None,
        })
        .expect("the last Glass clip");
    assert!(body.a() < 128, "{body:?}");
    assert!(at(&d, "mini-glass.7-key4").x >= left - 0.5);
}

#[test]
fn drop_audio_on_a_track() {
    let mut d = open();
    let path = d.dir.path().join("Loop.wav");
    let mut writer = hound::WavWriter::create(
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
        writer.write_sample(2048i16).unwrap();
    }
    writer.finalize().unwrap();
    let strips = d.app.song.as_ref().unwrap().tracks.len();
    // Onto Track 3 in bar 2: it starts on the beat it was dropped in.
    let t = token(&d);
    d.files(
        Some(spot(&d, 3, TICKS + 500.)),
        std::slice::from_ref(&path),
        true,
    );
    settle(&mut d, &t);
    let first = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.lane == 3)
        .cloned()
        .unwrap();
    assert_eq!(
        (first.start, first.end, first.insert.as_str()),
        (BAR, BAR + 4800, "backing")
    );
    // Onto Track 5's header: at the song position.
    d.tap(ruler(&d, 2. * TICKS));
    let t = token(&d);
    d.files(Some(at(&d, "track-5")), std::slice::from_ref(&path), true);
    settle(&mut d, &t);
    let second = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.lane == 5)
        .cloned()
        .unwrap();
    assert_eq!((second.start, second.insert.as_str()), (2 * BAR, "backing"));
    // They play into Master, so the mixer has no new insert.
    assert_eq!(d.app.song.as_ref().unwrap().tracks.len(), strips);
    // The clip shows its waveform on its track.
    d.frame(vec![]);
    let shown = at(&d, &format!("audio-{}", first.id));
    assert!((shown.y - spot(&d, 3, 0.).y).abs() < 1.);
    let master = &d.app.song.as_ref().unwrap().tracks[0];
    let clip = master.clips.iter().find(|c| c.id == first.id).unwrap();
    assert!(!clip.wave.is_empty());
    // And it plays where it was dropped.
    let reference = d.reference();
    // From the song's start, as a fresh render plays it.
    d.tap(ruler(&d, 0.));
    d.space();
    playing(&mut d);
    d.pull(BAR as usize);
    compare(&d.pull(9600), &reference[BAR as usize..][..9600]);
    d.space();
}

#[test]
fn an_audio_clip_moves_copies_and_deletes_like_a_pattern_clip() {
    let mut d = open();
    let file = d.dir.path().join("sound.wav");
    wav(&file, 24000, 0.125);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0,"track":4}));
    settle(&mut d, &t);
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    // A drag takes it a bar later and onto Track 6.
    let t = token(&d);
    let from = at(&d, "audio-sound");
    d.sweep(from, from + vec2(bar, 2. * 54.), Modifiers::NONE);
    settle(&mut d, &t);
    let moved = data(&d).view.audio[0].clone();
    assert_eq!((moved.lane, moved.start, moved.end), (6, BAR, BAR + 24000));
    // Shift+drag copies it onto Track 7 at the same time.
    let t = token(&d);
    let from = at(&d, "audio-sound");
    d.sweep(from, from + vec2(0., 54.), Modifiers::SHIFT);
    settle(&mut d, &t);
    let copy = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.lane == 7)
        .cloned()
        .unwrap();
    assert_eq!((copy.take.as_str(), copy.start), ("sound", BAR));
    // A right click deletes the copy.
    let t = token(&d);
    d.right_click(at(&d, &format!("audio-{}", copy.id)));
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio.len(), 1);
    // Ctrl+click picks the clip for the agent.
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    d.tap_with(at(&d, "audio-sound"), Modifiers::COMMAND);
    assert_eq!(d.app.fl.focus, Focus::Audio("sound".into()));
    assert!(texts(&mut d).iter().any(|t| t == "Audio clip selected"));
}

#[test]
fn audio_moves_close_and_reopen() {
    let mut d = open();
    let path = d.dir.path().join("test.phlp");
    let file = d.dir.path().join("sound.wav");
    wav(&file, 48000, 0.125);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0,"track":4}));
    settle(&mut d, &t);
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    // While another writer holds the song, drag the clip a bar later and
    // down onto Track 6. It shows there at once.
    let lock = lock_writer(&d);
    let from = at(&d, "audio-sound");
    d.sweep(from, from + vec2(bar, 2. * 54.), Modifiers::NONE);
    assert_eq!(data(&d).score["clips"]["sound"]["lane"], 6);
    // Another drag ends just as the window closes.
    let first = at(&d, "audio-sound");
    let end = first + vec2(bar, 0.);
    d.pause();
    d.motion(first);
    d.button(first, true);
    d.motion(end);
    assert!(d.close_and_release(end));
    assert!(d.app.closing);
    assert!(d.draw_frame(vec![], true));
    let before = at(&d, "audio-sound");
    assert!(before.x > first.x);
    drop(lock);
    d.saved();
    let expected = d.reference();
    // Explicit Save: Close prompts for unsaved changes; Save writes test.phlp.
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    (0..3).for_each(|_| d.frame(vec![]));
    click(&mut d, "unsaved-save");
    d.wait(|a| !a.saving && !a.bridge.unsettled() && !a.dirty());
    let Desktop { app, dir } = d;
    drop(app);
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":path,"work_root":dir.path().join("Working")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|s| !s.opening() && s.song.is_some());
    front(&mut d);
    // It is where it was let go, and plays there.
    assert_eq!(at(&d, "audio-sound"), before);
    let moved = &data(&d).view.audio[0];
    assert_eq!((moved.lane, moved.start), (6, 2 * BAR));
    d.space();
    playing(&mut d);
    compare(&d.pull(240000), &expected[..240000]);
}

#[test]
fn delayed_writes_keep_each_gesture_and_undo_in_order() {
    let mut d = open();
    let old = token(&d);
    let lock = lock_writer(&d);
    let start = Instant::now();
    // Four clicks put Glass on Track 3, bar by bar.
    for bar in 0..4 {
        d.tap(spot(&d, 3, bar as f64 * TICKS + 100.));
    }
    assert_eq!(on_track(&d, 3), clips("glass", &[0, 3840, 7680, 11520]));
    // Move the last Pocket a beat earlier, twice.
    let beat = ruler(&d, 960.).x - ruler(&d, 0.).x;
    let from = spot(&d, 1, 7.5 * TICKS);
    d.sweep(from, from - vec2(beat, 0.), Modifiers::NONE);
    assert_eq!(data(&d).playlist.placements["pocket.8"].tick, 25920);
    let from = spot(&d, 1, 7.5 * TICKS - 960.);
    d.sweep(from, from - vec2(beat, 0.), Modifiers::NONE);
    assert_eq!(data(&d).playlist.placements["pocket.8"].tick, 24960);
    assert_eq!(old, token(&d));
    assert!(d.app.pending() && !d.app.editing_paused());
    eprintln!(
        "Four clicks and two moves while locked {:?}",
        start.elapsed()
    );
    d.key(Key::Z, Modifiers::COMMAND);
    d.key(Key::Z, Modifiers::COMMAND);
    d.key(Key::Y, Modifiers::COMMAND);
    d.space();
    assert!(d.app.playing);
    d.space();
    drop(lock);
    d.saved();
    assert_eq!(data(&d).playlist.placements["pocket.8"].tick, 25920);
    assert_eq!(on_track(&d, 3), clips("glass", &[0, 3840, 7680, 11520]));
    assert!(!d.app.playing);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    assert_eq!(d.status()["token"], token(&d));
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM changes", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        9
    );
}

#[test]
fn rapid_taps_with_a_delayed_follower() {
    let mut d = open();
    let resume = d.pause_control();
    let start = Instant::now();
    d.tap(spot(&d, 3, 100.));
    eprintln!(
        "First click {:?} status {}",
        start.elapsed(),
        d.app.display_status()
    );
    d.wait(|s| !s.bridge.unsettled());
    assert!(!d.app.editing_paused());
    assert!(d.app.pages.failed.is_empty());
    for bar in 1..4 {
        d.tap(spot(&d, 3, bar as f64 * TICKS + 100.));
    }
    let shown = on_track(&d, 3);
    resume.send(()).unwrap();
    d.saved();
    assert_eq!(shown, clips("glass", &[0, 3840, 7680, 11520]));
    assert_eq!(on_track(&d, 3), shown);
}

#[test]
fn clicks_started_while_waiting_for_the_score_do_not_apply_after_refresh() {
    let mut d = open();
    let at = spot(&d, 3, 100.);
    let old = token(&d);
    d.pause();
    d.motion(at);
    // The follower reported a token, and the score with it is on its way.
    d.app.reloading = true;
    d.button(at, true);
    d.app.refresh_projection();
    d.wait(|s| !s.reloading && !s.bridge.unsettled());
    d.button(at, false);
    d.saved();
    assert_eq!(old, token(&d));
    assert!(d.app.pages.history(true).is_none());
    assert!(on_track(&d, 3).is_empty());
}

#[test]
fn playing_and_stopped_edits_follow_the_verified_score() {
    let mut d = open();
    let original = d.reference();
    d.space();
    playing(&mut d);
    compare(&d.pull(128), &original[..128]);
    // While another writer holds the song, two clicks put Glass on Track 3
    // at bars 3 and 4. The song plays on as saved until they save.
    let lock = lock_writer(&d);
    d.tap(spot(&d, 3, 2. * TICKS + 100.));
    d.tap(spot(&d, 3, 3. * TICKS + 100.));
    assert!(d.app.playing);
    compare(&d.pull(128), &original[128..256]);
    drop(lock);
    d.saved();
    let revised = d.reference();
    assert_ne!(original, revised);
    assert_eq!(d.app.playing, d.status()["playing"] == true);
    assert!(d.app.playing, "A Playlist edit keeps the transport running");
    // Then it plays the verified score, the new clips included.
    compare(
        &d.pull(4 * BAR as usize - 256),
        &revised[256..4 * BAR as usize],
    );
    d.space();
    // Stopped, a move a bar later saves before Space plays it.
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let t = token(&d);
    let from = spot(&d, 3, 3.5 * TICKS);
    d.sweep(from, from + vec2(bar, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 3), clips("glass", &[7680, 15360]));
    let moved = d.reference();
    assert_ne!(moved, revised);
    // From the song's start, as a fresh render plays it.
    d.tap(ruler(&d, 0.));
    d.space();
    playing(&mut d);
    d.pull(3 * BAR as usize);
    compare(&d.pull(9600), &moved[3 * BAR as usize..][..9600]);
    d.space();
}

/// Like a DAW, the song's mix loads as the song opens, and Space plays at
/// once from wherever the song position is, with fresh effects. Nothing
/// is prepared first.
#[test]
fn space_plays_at_once_from_anywhere_like_a_daw() {
    let mut d = open();
    assert!(d.inspect(|s| s.prepared() && s.looping().is_none()));
    d.tap(ruler(&d, 6. * TICKS));
    d.space();
    assert!(!d.app.status.starts_with("Preparing"), "{}", d.app.status);
    playing(&mut d);
    compare(&d.pull(9600), &d.played(6 * BAR, 9600));
    d.space();
}

#[test]
fn film_the_playlist() {
    // Stills of the Playlist with the fixture song for review, with
    // PHILOOP_TRACE_DIR: as it opens, and with a clip on its way.
    let mut d = open();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-playlist", 0).snap(&mut d, "");
    let from = spot(&d, 1, 6.5 * TICKS);
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(bar / 2., 40.));
    d.motion(from + vec2(bar, 2. * 54.));
    pages::motion::Film("fl-playlist-drag", 0).snap(&mut d, "");
    d.key(Key::Escape, Modifiers::NONE);
    d.button(from + vec2(bar, 2. * 54.), false);
}

#[test]
fn mute_slip_slice_zoom_and_playback_tools_work_like_fl_studio() {
    let mut d = open();
    let original = d.reference();
    let beat_px = ruler(&d, 960.).x - ruler(&d, 0.).x;
    // All 9 tool hotkeys switch the active tool.
    for (key, name) in [
        (Key::T, "Mute"),
        (Key::S, "Slip"),
        (Key::C, "Slice"),
        (Key::Z, "Zoom"),
        (Key::Y, "Playback"),
        (Key::P, "Draw"),
    ] {
        d.key(key, Modifiers::NONE);
        assert_eq!(d.app.playlist_mode().0, name);
    }
    // Mute tool (T): click mutes pocket.1, changing audible output; drag
    // paints mute across multiple clips as one edit.
    click(&mut d, "playlist-mute");
    assert_eq!(d.app.playlist_mode().0, "Mute");
    let t = token(&d);
    d.tap(spot(&d, 1, TICKS / 2.));
    settle(&mut d, &t);
    assert!(data(&d).playlist.placements["pocket.1"].mute);
    let muted_ref = d.reference();
    assert_ne!(muted_ref[..9600], original[..9600]);
    d.space();
    playing(&mut d);
    compare(&d.pull(9600), &muted_ref[..9600]);
    d.space();
    // Click again unmutes pocket.1.
    let t = token(&d);
    d.tap(spot(&d, 1, TICKS / 2.));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements["pocket.1"].mute);
    // Drag across bars 2..4 of Track 2 mutes glass.2, glass.3, glass.4 in one edit.
    let t = token(&d);
    d.sweep(
        spot(&d, 2, 1.5 * TICKS),
        spot(&d, 2, 3.5 * TICKS),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert!(
        data(&d).playlist.placements["glass.2"].mute
            && data(&d).playlist.placements["glass.3"].mute
            && data(&d).playlist.placements["glass.4"].mute
    );
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements["glass.2"].mute);

    // Slip tool (S): dragging left on a pattern clip advances its internal offset.
    d.key(Key::S, Modifiers::NONE);
    let t = token(&d);
    let mid = spot(&d, 2, TICKS / 2.);
    d.sweep(mid, mid - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["glass.1"].offset, 960);
    // Dragging right slips offset back to 0.
    let t = token(&d);
    d.sweep(mid, mid + vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["glass.1"].offset, 0);

    // Import an audio clip on Track 4 to test audio Slip and Slice too.
    let file = d.dir.path().join("slip.wav");
    wav(&file, 48000, 0.25);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0,"track":4}));
    settle(&mut d, &t);
    let t = token(&d);
    let amid = spot(&d, 4, 960.);
    d.sweep(amid, amid - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio[0].offset, 24000);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio[0].offset, 0);

    // Slice tool (C): vertical drag across Tracks 1 and 2 at beat 3 splits both in one edit.
    d.key(Key::C, Modifiers::NONE);
    let t = token(&d);
    d.sweep(
        spot(&d, 1, 1920.) - vec2(0., 20.),
        spot(&d, 2, 1920.) + vec2(0., 20.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["pocket.1"].length, Some(1920));
    assert_eq!(data(&d).playlist.placements["glass.1"].length, Some(1920));
    assert!(data(&d)
        .playlist
        .placements
        .values()
        .any(|p| p.pattern == "pocket" && p.track == 1 && p.tick == 1920 && p.offset == 1920));
    assert!(data(&d)
        .playlist
        .placements
        .values()
        .any(|p| p.pattern == "glass" && p.track == 2 && p.tick == 1920 && p.offset == 1920));
    // One undo restores both clips.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["pocket.1"].length, None);

    // Slice right-drag deletes the shorter side (beat 2 = 960 < 2880 -> trims left).
    let t = token(&d);
    d.right_sweep(
        spot(&d, 1, 960.) - vec2(0., 20.),
        spot(&d, 1, 960.) + vec2(0., 20.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let trimmed = &data(&d).playlist.placements["pocket.1"];
    assert_eq!((trimmed.tick, trimmed.offset), (960, 960));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);

    // Slice left-drag on audio clip splits span + offset into two audio clips.
    let t = token(&d);
    d.sweep(
        spot(&d, 4, 960.) - vec2(0., 20.),
        spot(&d, 4, 960.) + vec2(0., 20.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio.len(), 2);
    let left_a = data(&d).view.audio.iter().find(|a| a.start == 0).unwrap();
    let right_a = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.start == 24000)
        .unwrap();
    assert_eq!((left_a.end, left_a.offset), (24000, 0));
    assert_eq!((right_a.end, right_a.offset), (48000, 24000));

    // Zoom tool (Z): marquee drag zooms in, right-click zooms out to fit.
    d.key(Key::Z, Modifiers::NONE);
    let (z_before, _) = d.app.playlist_zoom();
    d.sweep(
        spot(&d, 1, TICKS) - vec2(0., 15.),
        spot(&d, 2, 2. * TICKS) + vec2(0., 15.),
        Modifiers::NONE,
    );
    let (z_after, scroll_after) = d.app.playlist_zoom();
    assert!(z_after > z_before * 2., "{z_before} -> {z_after}");
    assert!((scroll_after - TICKS).abs() < 200., "{scroll_after}");
    d.right_click(spot(&d, 1, 1.5 * TICKS));
    let (z_fit, scroll_fit) = d.app.playlist_zoom();
    assert!(z_fit < z_after && scroll_fit < 1., "{z_fit} {scroll_fit}");

    // Playback tool (Y): press plays from pointer, drag scrubs, release stops.
    d.key(Key::Y, Modifiers::NONE);
    let p1 = spot(&d, 1, 2. * TICKS);
    let p2 = spot(&d, 1, 3. * TICKS);
    d.pause();
    d.motion(p1);
    d.button(p1, true);
    assert!(d.app.playing);
    assert_eq!(d.app.position, 2 * BAR);
    d.motion(p2);
    assert_eq!(d.app.position, 3 * BAR);
    d.button(p2, false);
    d.frame(vec![]);
    assert!(!d.app.playing);

    // Alt+right-click in Draw tool auditions while held and stops on release.
    d.key(Key::P, Modifiers::NONE);
    d.pause();
    d.app.probes.modifiers = Modifiers::ALT;
    let aud = spot(&d, 1, TICKS);
    d.motion(aud);
    d.right(aud, true);
    assert!(d.app.playing);
    assert_eq!(d.app.position, BAR);
    d.right(aud, false);
    d.frame(vec![]);
    d.app.probes.modifiers = Modifiers::NONE;
    assert!(!d.app.playing);
}

#[test]
fn right_and_left_edge_clip_trimming_for_pattern_and_audio_clips() {
    let mut d = open();
    let beat_px = ruler(&d, 960.).x - ruler(&d, 0.).x;
    // Right-edge trim on pattern clip glass.1 ([0, 3840] -> [0, 2880]).
    let t = token(&d);
    let right_edge = spot(&d, 2, TICKS) - vec2(2., 0.);
    d.sweep(right_edge, right_edge - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let p = &data(&d).playlist.placements["glass.1"];
    assert_eq!((p.tick, p.offset, p.length), (0, 0, Some(2880)));

    // Left-edge trim on glass.1 keeps notes anchored in song time (tick == offset).
    assert!(d.app.fl.allow_left_resize);
    let t = token(&d);
    let left_edge = spot(&d, 2, 0.) + vec2(2., 0.);
    d.sweep(left_edge, left_edge + vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let p = &data(&d).playlist.placements["glass.1"];
    assert_eq!((p.tick, p.offset, p.length), (960, 960, Some(1920)));

    // Pulling left edge back restores tick=0, offset=0.
    let t = token(&d);
    let left_edge = spot(&d, 2, 960.) + vec2(2., 0.);
    d.sweep(left_edge, left_edge - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let p = &data(&d).playlist.placements["glass.1"];
    assert_eq!((p.tick, p.offset, p.length), (0, 0, Some(2880)));

    // Audio clip right-edge and left-edge trimming via arrange.
    let file = d.dir.path().join("trim.wav");
    wav(&file, 48000, 0.25);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0,"track":4}));
    settle(&mut d, &t);
    let t = token(&d);
    let a_right = spot(&d, 4, 1920.) - vec2(2., 0.);
    d.sweep(a_right, a_right - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(
        (data(&d).view.audio[0].start, data(&d).view.audio[0].end),
        (0, 24000)
    );
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let t = token(&d);
    let a_left = spot(&d, 4, 0.) + vec2(2., 0.);
    d.sweep(a_left, a_left + vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let a = &data(&d).view.audio[0];
    assert_eq!((a.start, a.end, a.offset), (24000, 48000, 24000));
}

#[test]
fn groups_merge_duplicate_clipboard_selection_and_space_operations() {
    let mut d = open();
    // Group (Shift+G) / Ungroup (Alt+G) / Enable groups (Shift+Alt+G).
    d.key(Key::E, Modifiers::NONE);
    d.tap(spot(&d, 1, TICKS / 2.));
    d.tap_with(spot(&d, 2, TICKS / 2.), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["glass.1", "pocket.1"]);
    let t = token(&d);
    d.key(Key::G, Modifiers::SHIFT);
    settle(&mut d, &t);
    let g1 = data(&d).playlist.placements["pocket.1"].group.clone();
    let g2 = data(&d).playlist.placements["glass.1"].group.clone();
    assert!(g1.is_some() && g1 == g2);
    // With Enable groups ON (default), selecting pocket.1 selects glass.1 too.
    assert!(d.app.playlist_groups_enabled());
    d.key(Key::D, Modifiers::COMMAND);
    assert!(d.app.playlist_picked().is_empty());
    d.tap(spot(&d, 1, TICKS / 2.));
    assert_eq!(d.app.playlist_picked(), ["glass.1", "pocket.1"]);
    // Toggling Enable groups OFF (Shift+Alt+G) selects only the clicked clip.
    d.key(Key::G, Modifiers::SHIFT | Modifiers::ALT);
    assert!(!d.app.playlist_groups_enabled());
    d.tap(spot(&d, 1, TICKS / 2.));
    assert_eq!(d.app.playlist_picked(), ["pocket.1"]);
    // Re-enable groups and Ungroup (Alt+G).
    d.key(Key::G, Modifiers::SHIFT | Modifiers::ALT);
    assert!(d.app.playlist_groups_enabled());
    let t = token(&d);
    d.key(Key::G, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["pocket.1"].group, None);
    assert_eq!(data(&d).playlist.placements["glass.1"].group, None);

    // Select by source (Shift+C), Invert (Shift+I), Select all (Ctrl+A).
    d.tap(spot(&d, 1, TICKS / 2.));
    d.key(Key::C, Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked().len(), 8);
    assert!(d
        .app
        .playlist_picked()
        .iter()
        .all(|id| id.starts_with("pocket.")));
    d.key(Key::I, Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked().len(), 8);
    assert!(d
        .app
        .playlist_picked()
        .iter()
        .all(|id| id.starts_with("glass.")));
    d.key(Key::A, Modifiers::COMMAND);
    assert_eq!(d.app.playlist_picked().len(), 16);
    d.key(Key::D, Modifiers::COMMAND);
    assert!(d.app.playlist_picked().is_empty());

    // Merge selected pattern clips (Ctrl+G).
    d.tap(spot(&d, 1, 0.5 * TICKS));
    d.tap_with(spot(&d, 1, 1.5 * TICKS), Modifiers::SHIFT);
    let t = token(&d);
    d.key(Key::G, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("pocket.1"));
    assert!(!data(&d).playlist.placements.contains_key("pocket.2"));
    assert_eq!(on_track(&d, 1).len(), 7);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 8);

    // Duplicate selection immediately after its end (Ctrl+B).
    d.tap(spot(&d, 1, 7.5 * TICKS));
    let t = token(&d);
    d.key(Key::B, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 9);
    assert_eq!(on_track(&d, 1).last().unwrap().1, 8 * 3840);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 8);

    // Cut (Ctrl+X) / Paste (Ctrl+V) and Copy (Ctrl+C) / Paste (Ctrl+V).
    d.tap(spot(&d, 2, 7.5 * TICKS));
    let t = token(&d);
    d.key(Key::X, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).len(), 7);
    d.tap(ruler(&d, 8. * TICKS));
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).last().unwrap().1, 8 * 3840);
    d.key(Key::C, Modifiers::COMMAND);
    d.tap(ruler(&d, 9. * TICKS));
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).last().unwrap().1, 9 * 3840);

    // Undo paste & cut back to clean 8-bar arrangement.
    for _ in 0..3 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }

    // Insert space (Ctrl+Ins) and Delete space (Ctrl+Del).
    d.sweep(ruler(&d, TICKS), ruler(&d, 2. * TICKS), Modifiers::COMMAND);
    assert_eq!(d.app.range, Some([BAR, 2 * BAR]));
    let t = token(&d);
    d.key(Key::Insert, Modifiers::COMMAND);
    settle(&mut d, &t);
    // Bar 2 (tick 3840) is now empty on Track 1, and Turn moved from 15360 to 19200.
    assert!(!on_track(&d, 1).iter().any(|(_, tk)| *tk == 3840));
    assert_eq!(data(&d).playlist.markers["Turn"], 19200);
    // Delete space (Ctrl+Del) collapses bar 2 back out and restores Turn to 15360.
    let t = token(&d);
    d.key(Key::Delete, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(on_track(&d, 1).iter().any(|(_, tk)| *tk == 3840));
    assert_eq!(data(&d).playlist.markers["Turn"], 15360);
}

#[test]
fn track_solo_lock_content_reorder_and_picker_tabs_split_transpose() {
    let mut d = open();
    // Place a clip on Track 3 so tracks 1..=3 are active for solo-by-muting.
    let t = token(&d);
    d.tap(spot(&d, 3, 100.));
    settle(&mut d, &t);

    // Shift+click mute light locks Track 2 (immune to solo-by-muting).
    let t = token(&d);
    d.tap_with(at(&d, "track-mute-2"), Modifiers::SHIFT);
    settle(&mut d, &t);
    assert!(data(&d).playlist.tracks["2"].locked);

    // Right-click Track 1's mute light solos Track 1: Track 3 mutes, locked Track 2 stays unmuted.
    let t = token(&d);
    d.right_click(at(&d, "track-mute-1"));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.muted(1));
    assert!(!data(&d).playlist.muted(2));
    assert!(data(&d).playlist.muted(3));
    // Right-click Track 1's mute light again unsolos, restoring Track 3 unmuted.
    let t = token(&d);
    d.right_click(at(&d, "track-mute-1"));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.muted(3));

    // Lock to content: lock Track 4 to Pocket, then switch current pattern to Glass and paint Track 4.
    click(&mut d, "playlist-pocket");
    d.right_click(at(&d, "track-4"));
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "track-menu-lock-content");
    settle(&mut d, &t);
    assert_eq!(
        data(&d).playlist.tracks["4"].lock_to_content.as_deref(),
        Some("pocket")
    );
    click(&mut d, "playlist-glass");
    assert_eq!(d.app.fl.pattern, "glass");
    let t = token(&d);
    d.tap(spot(&d, 4, 100.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 4), clips("pocket", &[0]));

    // Track reorder via Alt+Up / Alt+Down on selected track.
    click(&mut d, "track-2");
    assert_eq!(d.app.fl.track, 2);
    let t = token(&d);
    d.key(Key::ArrowUp, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(d.app.fl.track, 1);
    assert_eq!(on_track(&d, 1)[0].0, "glass");
    assert_eq!(on_track(&d, 2)[0].0, "pocket");
    let t = token(&d);
    d.key(Key::ArrowDown, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(d.app.fl.track, 2);
    assert_eq!(on_track(&d, 1)[0].0, "pocket");
    assert_eq!(on_track(&d, 2)[0].0, "glass");

    // Picker Split by channel on Pocket (Kick, Snare, Hat -> 3 patterns).
    let before_pats = data(&d).playlist.patterns.len();
    d.right_click(at(&d, "playlist-pocket"));
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "picker-menu-split");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.patterns.contains_key("pocket"));
    assert_eq!(data(&d).playlist.patterns.len(), before_pats - 1 + 3);
    // Undo brings Pocket back.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(data(&d).playlist.patterns.contains_key("pocket"));

    // Picker Transpose +12 on Glass shifts all note pitches up one octave.
    let orig_pitches: Vec<u8> = data(&d).playlist.patterns["glass"]
        .events
        .values()
        .map(|n| n.pitch)
        .collect();
    d.right_click(at(&d, "playlist-glass"));
    d.frame(vec![]);
    click(&mut d, "picker-menu-transpose");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "picker-transpose-p12");
    settle(&mut d, &t);
    let up_pitches: Vec<u8> = data(&d).playlist.patterns["glass"]
        .events
        .values()
        .map(|n| n.pitch)
        .collect();
    assert_eq!(
        up_pitches,
        orig_pitches.iter().map(|p| p + 12).collect::<Vec<_>>()
    );

    // Picker filter tabs switch between Patterns and Audio.
    click(&mut d, "picker-tab-audio");
    click(&mut d, "picker-tab-patterns");
    assert!(d.app.pages.probes.contains_key("playlist-glass"));
}

#[test]
fn audio_clip_properties_and_quick_reverse_pitch_shortcuts() {
    let mut d = open();
    let file = d.dir.path().join("prop.wav");
    // Asymmetric ramp so reverse changes audible waveform distinctly.
    let ramp: Vec<[f32; 2]> = (0..48000)
        .map(|i| {
            let v = (i as f32 / 48000.) * 0.4;
            [v, v]
        })
        .collect();
    std::fs::write(&file, philoop::listen::wav(48000, &ramp, false).unwrap()).unwrap();
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0,"track":4}));
    settle(&mut d, &t);

    // Select the audio clip and test 9 (reverse), 8 (+1 st), 7 (-1 st).
    d.tap_with(at(&d, "audio-prop"), Modifiers::COMMAND);
    assert_eq!(d.app.playlist_picked(), ["prop"]);
    let t = token(&d);
    d.key(Key::Num9, Modifiers::NONE);
    settle(&mut d, &t);
    let a = &data(&d).view.audio[0];
    assert!(a.reverse && (a.speed + 1.0).abs() < 1e-9 && a.offset == 47999);
    // Reverse again restores forward playback from offset 0.
    let t = token(&d);
    d.key(Key::Num9, Modifiers::NONE);
    settle(&mut d, &t);
    let a = &data(&d).view.audio[0];
    assert!(!a.reverse && (a.speed - 1.0).abs() < 1e-9 && a.offset == 0);
    // 8 pitches up 1 semitone, 7 pitches back down to 1.0.
    let t = token(&d);
    d.key(Key::Num8, Modifiers::NONE);
    settle(&mut d, &t);
    assert!((data(&d).view.audio[0].speed - 2.0_f64.powf(1.0 / 12.0)).abs() < 1e-9);
    let t = token(&d);
    d.key(Key::Num7, Modifiers::NONE);
    settle(&mut d, &t);
    assert!((data(&d).view.audio[0].speed - 1.0).abs() < 1e-9);

    // Double-click audio clip opens Clip properties dialog.
    d.pause();
    let pos = at(&d, "audio-prop");
    d.motion(pos);
    for pressed in [true, false, true, false] {
        d.button(pos, pressed);
    }
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.playlist_props_open());
    d.app.playlist_set_audio_props(-6.0, 50.0, 2, 0);
    click(&mut d, "clip-props-reverse");
    let t = token(&d);
    click(&mut d, "clip-props-ok");
    settle(&mut d, &t);
    assert!(!d.app.playlist_props_open());
    let a = &data(&d).view.audio[0];
    assert!(
        (a.gain - 10.0_f64.powf(-6.0 / 20.0)).abs() < 1e-5,
        "{}",
        a.gain
    );
    assert!((a.pan - 0.5).abs() < 1e-6, "{}", a.pan);
    assert!(a.reverse && a.offset == 47999);
    let expected_speed = -2.0_f64.powf(2.0 / 12.0);
    assert!(
        (a.speed - expected_speed).abs() < 1e-6,
        "{} vs {expected_speed}",
        a.speed
    );
}

#[test]
fn drop_native_rate_audio_on_playlist_and_edit_it() {
    let mut d = open();
    // 44.1 kHz stereo WAV (22050 frames = 0.5 s -> 24000 song frames = 1 beat at 120 BPM / 48 kHz).
    let pack = d.dir.path().join("Bright Pop Key (@pack).wav");
    {
        let mut w = hound::WavWriter::create(
            &pack,
            hound::WavSpec {
                channels: 2,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..22_050usize {
            let s = ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 12_000.0)
                as i16;
            w.write_sample(s).unwrap();
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }
    let t = token(&d);
    d.files(Some(spot(&d, 4, TICKS)), std::slice::from_ref(&pack), true);
    settle(&mut d, &t);
    assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
    assert!(d.app.unconfirmed.is_empty());
    let clip = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.lane == 4)
        .cloned()
        .unwrap();
    assert_eq!((clip.start, clip.end), (BAR, BAR + 24_000));
    assert_eq!((clip.source_frames, clip.source_rate), (22_050, 44_100));

    // Playback matches fresh Batch reference render bit-for-bit.
    let reference = d.reference();
    // From the song's start, as a fresh render plays it.
    d.tap(ruler(&d, 0.));
    d.space();
    playing(&mut d);
    d.pull(BAR as usize);
    compare(&d.pull(9600), &reference[BAR as usize..][..9600]);
    d.space();

    // Reverse uses source_rate scaling so offset mirrors to 22049 (not 23999).
    d.frame(vec![]);
    d.tap_with(at(&d, &format!("audio-{}", clip.id)), Modifiers::COMMAND);
    let t = token(&d);
    d.key(Key::Num9, Modifiers::NONE);
    settle(&mut d, &t);
    let rev = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.id == clip.id)
        .cloned()
        .unwrap();
    assert!(rev.reverse && rev.offset == 22_049, "offset={}", rev.offset);
}
