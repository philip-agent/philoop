use super::*;
use crate::fl::Focus;
use bridge::Pages;

/// The same selection drives the card, live request and saved handoff.
#[derive(Clone, Default, PartialEq)]
pub(super) enum Scope {
    #[default]
    Song,
    Track(String, String),
    Notes {
        track: String,
        clip: String,
        events: Vec<String>,
        name: String,
    },
    Midi([u64; 2], String, String),
    Audio(String, String, [u64; 2]),
    Passage([u64; 2]),
    Sections(Vec<String>),
}

impl Scope {
    pub(super) fn selection(
        focus: &Focus,
        d: Option<&Pages>,
        range: Option<[u64; 2]>,
        order: &[String],
    ) -> Self {
        match (focus, d) {
            (Focus::Track(id), Some(d)) => {
                if id == "backing" || d.view.tracks.iter().any(|t| t.id == *id) {
                    return Self::Track(id.clone(), crate::fl::track_name(d, id));
                }
            }
            (Focus::Notes { clip, events }, Some(d)) => {
                if let Some(row) = d.playlist.placements.get(clip) {
                    if !events.is_empty()
                        && d.playlist
                            .patterns
                            .get(&row.pattern)
                            .is_some_and(|p| events.iter().all(|id| p.events.contains_key(id)))
                    {
                        let mut events = events.clone();
                        events.sort();
                        events.dedup();
                        return Self::Notes {
                            track: row.track.clone(),
                            clip: clip.clone(),
                            events,
                            name: crate::fl::track_name(d, &row.track),
                        };
                    }
                }
            }
            (Focus::Clip(id), Some(d)) => {
                if let Some(span) = d.view.bounds.get(id) {
                    return Self::Midi(*span, id.clone(), crate::fl::clip_name(d, id));
                }
            }
            (Focus::Audio(id), Some(d)) => {
                if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                    return Self::Audio(a.track.clone(), a.id.clone(), [a.start, a.end]);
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
            Self::Track(track, _) => json!({"text":text,"track":track}),
            Self::Notes {
                track,
                clip,
                events,
                ..
            } => {
                json!({"text":text,"track":track,"selection":{"clip":clip,"events":events}})
            }
            Self::Midi(span, clip, _) => {
                json!({"text":text,"frames":span,"selection":{"clip":clip}})
            }
            Self::Audio(track, id, span) => {
                json!({"text":text,"track":track,"clips":[id],"frames":span})
            }
            Self::Passage(span) => json!({"text":text,"frames":span}),
            Self::Sections(names) => json!({"text":text,"regions":names}),
        }
    }

    /// The card's title: what was picked, or the song.
    pub(super) fn title(&self, song: &Song) -> String {
        match self {
            Self::Track(_, name) | Self::Notes { name, .. } | Self::Midi(_, _, name) => {
                name.clone()
            }
            Self::Audio(_, id, _) => song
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
            Self::Track(..) | Self::Notes { .. } | Self::Midi(..) | Self::Audio(..)
        )
    }

    pub(super) fn detail(&self, song: &Song) -> (String, String) {
        let times = |span| interval_label(span, song.rate);
        match self {
            Self::Song => {
                let tracks = song.pages.as_ref().map_or(0, |d| d.view.tracks.len());
                (
                    format!("{tracks} track{}", if tracks == 1 { "" } else { "s" }),
                    times([0, song.frames]),
                )
            }
            Self::Track(..) => ("Selected track".into(), times([0, song.frames])),
            Self::Notes { events, .. } => {
                let n = events.len();
                let noun = if n == 1 { "note" } else { "notes" };
                (format!("{n} {noun} selected"), times([0, song.frames]))
            }
            Self::Midi(span, ..) => ("Clip selected".into(), times(*span)),
            Self::Audio(_, _, span) => ("Audio clip selected".into(), times(*span)),
            Self::Passage(span) => ("Time selection   ·   All tracks".into(), times(*span)),
            Self::Sections(names) => {
                if let [name] = names.as_slice() {
                    if let Some(r) = song.regions.iter().find(|r| &r.name == name) {
                        return (format!("Section   ·   {name}"), times([r.start, r.end]));
                    }
                }
                (
                    format!("{} sections   ·   All tracks", names.len()),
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

    /// Two instrument tracks, a MIDI clip on each and a vocal recording.
    fn pages() -> Pages {
        let score = json!({
            "tempo":[[0,120]],
            "tracks":{"backing":{},
                "kick":{"kind":"instrument","name":"Kick","position":0},
                "keys":{"kind":"instrument","name":"Keys","position":1},
                "vocals":{"kind":"audio","name":"Vocals","position":2}},
            "instruments":{"keys":{"op":"native","source":"Keys.rs"}},
            "takes":{"take":"take.wav"},
            "clips":{"vox":{"take":"take","span":[0,24000],"track":"vocals"}},
            "playlist":{
                "samplers":{"kick":{}},
                "patterns":{"glass":{"name":"Glass","events":{
                    "b":{"tick":0,"duration":240,"pitch":64,"velocity":100},
                    "a":{"tick":240,"duration":240,"pitch":60,"velocity":100}
                }},"empty":{"name":"Empty","events":{}}},
                "placements":{"glass.1":{"pattern":"glass","tick":3840,"track":"keys"},
                    "empty.1":{"pattern":"empty","tick":0,"track":"kick"}},
                "markers":{}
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
    fn a_picked_track_scopes_a_request_by_id() {
        let d = pages();
        assert_eq!(request(&Focus::None, &d, None), json!({"text":"test"}));
        assert_eq!(
            request(&Focus::Track("keys".into()), &d, None),
            json!({"text":"test","track":"keys"})
        );
        assert_eq!(
            request(&Focus::Track("kick".into()), &d, Some([0, 90])),
            json!({"text":"test","track":"kick"})
        );
        assert_eq!(
            request(&Focus::Track("backing".into()), &d, None),
            json!({"text":"test","track":"backing"})
        );
        // A track the song lost scopes nothing, and the range shows.
        assert_eq!(
            request(&Focus::Track("gone".into()), &d, Some([0, 90])),
            json!({"text":"test","frames":[0,90]})
        );
    }

    #[test]
    fn picked_notes_and_clips_carry_their_selection_and_frames() {
        let d = pages();
        let notes = Focus::Notes {
            clip: "glass.1".into(),
            events: vec!["b".into(), "a".into()],
        };
        assert_eq!(
            request(&notes, &d, None),
            json!({"text":"test","track":"keys","selection":{"clip":"glass.1","events":["a","b"]}})
        );
        // Glass on bar 2 at 120 BPM.
        assert_eq!(
            request(&Focus::Clip("glass.1".into()), &d, None),
            json!({"text":"test","frames":[96000,192000],"selection":
                {"clip":"glass.1"}})
        );
        // Even an empty clip names its target along with its time.
        assert_eq!(
            request(&Focus::Clip("empty.1".into()), &d, None),
            json!({"text":"test","frames":[0,96000],"selection":{"clip":"empty.1"}})
        );
        assert_eq!(
            request(&Focus::Audio("vox".into()), &d, None),
            json!({"text":"test","track":"vocals","clips":["vox"],"frames":[0,24000]})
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
