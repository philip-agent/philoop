use super::*;
use crate::fl::Focus;
use bridge::Pages;

/// One description drives the preview card, the live request and the saved
/// file. FL Studio's selections give it: the channel picked in the Channel
/// rack, notes picked in the Piano roll, a clip picked on the Playlist or
/// the ruler's range, or else the whole song.
#[derive(Clone, Default, PartialEq)]
pub(super) enum Scope {
    #[default]
    Song,
    /// A channel: the insert it plays through and its name.
    Sound(String, String),
    /// Notes of a channel in a pattern: the channel's insert, the notes as
    /// a selection, `{pattern, event, events?, placement?}`, and the
    /// channel's name.
    Hit(String, Value, String),
    /// A pattern clip: the clip's frames, its notes as a selection and its
    /// pattern's name.
    Placement([u64; 2], Value, String),
    /// An audio clip: its insert, the clip and its frames.
    Clip(String, String, [u64; 2]),
    Passage([u64; 2]),
    Sections(Vec<String>),
}

/// Event IDs in order, as a selection names them: the first is the focus.
fn selection(pattern: &str, events: &[String], placement: Option<&str>) -> Option<Value> {
    let mut ids = events.to_vec();
    ids.sort();
    ids.dedup();
    let first = ids.first()?.clone();
    let mut v = json!({"pattern":pattern,"event":first});
    if ids.len() > 1 {
        v["events"] = json!(ids);
    }
    if let Some(placement) = placement {
        v["placement"] = json!(placement);
    }
    Some(v)
}

impl Scope {
    pub(super) fn selection(
        focus: &Focus,
        d: Option<&Pages>,
        range: Option<[u64; 2]>,
        order: &[String],
    ) -> Self {
        let rack = |id: &str| d.and_then(|d| d.view.rack.iter().find(|c| c.id == id));
        match (focus, d) {
            (Focus::Channel(id), _) => {
                if let Some(c) = rack(id) {
                    return Self::Sound(c.insert.clone(), c.name.clone());
                }
            }
            (Focus::Notes { pattern, events }, Some(d)) => {
                let channel = d
                    .playlist
                    .patterns
                    .get(pattern)
                    .and_then(|p| events.iter().find_map(|e| p.events.get(e)))
                    .and_then(|n| rack(&n.channel));
                if let (Some(c), Some(v)) = (channel, selection(pattern, events, None)) {
                    return Self::Hit(c.insert.clone(), v, c.name.clone());
                }
            }
            (Focus::Clip(id), Some(d)) => {
                if let (Some(place), Some(span)) =
                    (d.playlist.placements.get(id), d.view.bounds.get(id))
                {
                    let events: Vec<String> = d
                        .playlist
                        .patterns
                        .get(&place.pattern)
                        .map(|p| p.events.keys().cloned().collect())
                        .unwrap_or_default();
                    let name = crate::fl::pattern_name(d, &place.pattern).to_owned();
                    return match selection(&place.pattern, &events, Some(id)) {
                        Some(v) => Self::Placement(*span, v, name),
                        None => Self::Passage(*span),
                    };
                }
            }
            (Focus::Audio(id), Some(d)) => {
                if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                    return Self::Clip(a.insert.clone(), a.id.clone(), [a.start, a.end]);
                }
            }
            _ => {}
        }
        if let Some(span) = range {
            Self::Passage(span)
        } else if !order.is_empty() {
            Self::Sections(order.to_vec())
        } else {
            Self::Song
        }
    }

    pub(super) fn request(&self, text: &str) -> Value {
        match self {
            Self::Song => json!({"text":text}),
            Self::Sound(track, _) => json!({"text":text,"track":track}),
            Self::Hit(track, selection, _) => {
                json!({"text":text,"track":track,"selection":selection})
            }
            Self::Placement(span, selection, _) => {
                json!({"text":text,"frames":span,"selection":selection})
            }
            Self::Clip(track, id, span) => {
                json!({"text":text,"track":track,"clips":[id],"frames":span})
            }
            Self::Passage(span) => json!({"text":text,"frames":span}),
            Self::Sections(names) => json!({"text":text,"regions":names}),
        }
    }

    /// The card's title: what was picked, or the song.
    pub(super) fn title(&self, song: &Song) -> String {
        match self {
            Self::Sound(_, name) | Self::Hit(_, _, name) | Self::Placement(_, _, name) => {
                name.clone()
            }
            Self::Clip(_, id, _) => song
                .pages
                .as_ref()
                .and_then(|d| d.view.audio.iter().find(|a| a.id == *id))
                .map_or_else(|| id.clone(), |a| a.take.clone()),
            _ => song.title.clone(),
        }
    }

    pub(super) fn uses_sound(&self) -> bool {
        matches!(
            self,
            Self::Sound(..) | Self::Hit(..) | Self::Placement(..) | Self::Clip(..)
        )
    }

    pub(super) fn detail(&self, song: &Song) -> (String, String) {
        let times = |span| interval_label(span, song.rate);
        match self {
            Self::Song => {
                let channels = song.pages.as_ref().map_or(0, |d| d.view.rack.len());
                (
                    format!("{channels} channel{}", if channels == 1 { "" } else { "s" }),
                    times([0, song.frames]),
                )
            }
            Self::Sound(..) => ("Selected channel".into(), times([0, song.frames])),
            Self::Hit(_, selection, _) => {
                let n = selection["events"].as_array().map_or(1, Vec::len);
                let noun = if n == 1 { "note" } else { "notes" };
                (format!("{n} {noun} selected"), times([0, song.frames]))
            }
            Self::Placement(span, ..) => ("Pattern clip selected".into(), times(*span)),
            Self::Clip(_, _, span) => ("Audio clip selected".into(), times(*span)),
            Self::Passage(span) => ("Time selection   ·   All channels".into(), times(*span)),
            Self::Sections(names) => {
                if let [name] = names.as_slice() {
                    if let Some(r) = song.regions.iter().find(|r| &r.name == name) {
                        return (format!("Section   ·   {name}"), times([r.start, r.end]));
                    }
                }
                (
                    format!("{} sections   ·   All channels", names.len()),
                    names.join(" → "),
                )
            }
        }
    }
}

impl Agent {
    pub(super) fn scope(&mut self, selected: Scope, toggle: bool) -> Scope {
        // The musician can temporarily include the whole song while keeping
        // their edit selection. A different selection follows automatically.
        if self.whole_for.as_ref() != Some(&selected) {
            self.whole_for = None;
        }
        if toggle && selected != Scope::Song {
            self.whole_for = if self.whole_for.is_some() {
                None
            } else {
                Some(selected.clone())
            };
        }
        if self.whole_for.is_some() {
            Scope::Song
        } else {
            selected
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After Hours in FL Studio's model, as the desktop shows it, without
    /// its media: a Kick Sampler and Glass Keys on inserts 1 and 4, the
    /// Glass pattern on the Playlist and a recording on track 3.
    fn pages() -> Pages {
        let score = json!({
            "tempo":[[0,120]],
            "tracks":{"backing":{},"1":{},"4":{"instruments":["keys"]}},
            "instruments":{"keys":{"op":"native","source":"Starter.rs","params":{"voice":"Keys"}}},
            "takes":{"take":"take.wav"},
            "clips":{"vox":{"take":"take","span":[0,24000],"lane":3,"track":"1"}},
            "playlist":{
                "channels":{
                    "kick":{"name":"Kick","position":0,"volume":1.0,"pan":0.0,"mute":false,"solo":false},
                    "keys":{"name":"Glass Keys","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}
                },
                "samplers":{"kick":{"track":"1"}},
                "patterns":{"glass":{"name":"Glass","events":{
                    "b":{"channel":"keys","tick":0,"duration":240,"pitch":64,"velocity":100},
                    "a":{"channel":"keys","tick":240,"duration":240,"pitch":60,"velocity":100}
                }},"empty":{"name":"Pattern 2","events":{}}},
                "placements":{"glass.1":{"pattern":"glass","tick":3840,"track":2},
                    "empty.1":{"pattern":"empty","tick":0,"track":1}},
                "tracks":{},"markers":{}
            }
        });
        let clock = philoop_music::Clock::new(48000, u64::MAX, &score).unwrap();
        Pages {
            playlist: philoop_music::playlist::Playlist::read(&score).unwrap(),
            view: philoop::PlaylistView::new(&clock, &score).unwrap(),
            clock,
            score,
        }
    }

    fn request(focus: &Focus, d: &Pages, range: Option<[u64; 2]>) -> Value {
        Scope::selection(focus, Some(d), range, &[]).request("test")
    }

    #[test]
    fn very_short_listening_ranges_display_exact_frames() {
        assert_eq!(interval_label([17, 18], 48000), "Frames [17, 18)");
        assert_eq!(interval_label([0, 48], 48000), "00:00.000 – 00:00.001");
    }

    #[test]
    fn a_picked_channel_scopes_a_request_by_its_insert() {
        let d = pages();
        assert_eq!(request(&Focus::None, &d, None), json!({"text":"test"}));
        assert_eq!(
            request(&Focus::Channel("keys".into()), &d, None),
            json!({"text":"test","track":"4"})
        );
        assert_eq!(
            request(&Focus::Channel("kick".into()), &d, Some([0, 90])),
            json!({"text":"test","track":"1"})
        );
        // A channel the song lost scopes nothing, and the range shows.
        assert_eq!(
            request(&Focus::Channel("gone".into()), &d, Some([0, 90])),
            json!({"text":"test","frames":[0,90]})
        );
    }

    #[test]
    fn picked_notes_and_clips_carry_their_selection_and_frames() {
        let d = pages();
        let notes = Focus::Notes {
            pattern: "glass".into(),
            events: vec!["b".into(), "a".into()],
        };
        assert_eq!(
            request(&notes, &d, None),
            json!({"text":"test","track":"4","selection":{"pattern":"glass","event":"a","events":["a","b"]}})
        );
        // Glass on bar 2 at 120 BPM.
        assert_eq!(
            request(&Focus::Clip("glass.1".into()), &d, None),
            json!({"text":"test","frames":[96000,192000],"selection":
                {"pattern":"glass","event":"a","events":["a","b"],"placement":"glass.1"}})
        );
        // A clip of an empty pattern scopes its time.
        assert_eq!(
            request(&Focus::Clip("empty.1".into()), &d, None),
            json!({"text":"test","frames":[0,96000]})
        );
        assert_eq!(
            request(&Focus::Audio("vox".into()), &d, None),
            json!({"text":"test","track":"1","clips":["vox"],"frames":[0,24000]})
        );
        let sections = Scope::selection(&Focus::None, Some(&d), None, &["B".into(), "A".into()]);
        assert_eq!(
            sections.request("test"),
            json!({"text":"test","regions":["B","A"]})
        );
    }

    #[test]
    fn whole_song_override_only_lasts_for_the_current_selection() {
        let mut agent = Agent::new();
        let one = Scope::Passage([4, 8]);
        let two = Scope::Passage([8, 12]);
        assert!(agent.scope(one.clone(), false) == one);
        assert!(agent.scope(one.clone(), true) == Scope::Song);
        assert!(agent.scope(one.clone(), false) == Scope::Song);
        assert!(agent.scope(two.clone(), false) == two);
        assert!(agent.scope(two.clone(), true) == Scope::Song);
        assert!(agent.scope(Scope::Song, false) == Scope::Song);
        assert!(agent.scope(two.clone(), false) == two);
    }
}
