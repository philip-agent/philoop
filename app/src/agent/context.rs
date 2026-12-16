use super::*;
use bridge::Track;
use timeline::Pick;

/// One description drives the preview card, the live request and the saved file.
#[derive(Clone, Default, PartialEq)]
pub(super) enum Scope {
    #[default]
    Song,
    Sound(String),
    Hit(String, Value),
    Notes(String, Vec<String>, [u64; 2]),
    Clip(String, String, [u64; 2]),
    Passage([u64; 2]),
    Sections(Vec<String>),
}

impl Scope {
    pub(super) fn selection(
        canvas: &Canvas,
        track: &Track,
        range: Option<[u64; 2]>,
        order: &[String],
    ) -> Self {
        match canvas.pick {
            Pick::Sound => return Self::Sound(track.id.clone()),
            Pick::Objects => {
                if let Some(c) = track
                    .clips
                    .iter()
                    .find(|c| Some(&c.id) == canvas.clip.as_ref())
                {
                    return Self::Clip(track.id.clone(), c.id.clone(), [c.start, c.end]);
                }
                if !canvas.ids.is_empty() {
                    let mut ids = vec![];
                    let mut span = [u64::MAX, 0];
                    for n in canvas
                        .ids
                        .iter()
                        .filter_map(|id| track.note_index(id).map(|i| &track.notes[i]))
                    {
                        ids.push(n.id.clone());
                        span[0] = span[0].min(n.start);
                        span[1] = span[1].max(n.end);
                    }
                    if !ids.is_empty() {
                        ids.sort();
                        return Self::Notes(track.id.clone(), ids, span);
                    }
                }
            }
            Pick::None => {}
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
            Self::Hit(track, selection) => json!({"text":text,"track":track,"selection":selection}),
            Self::Sound(track) => json!({"text":text,"track":track}),
            Self::Notes(track, ids, span) => {
                json!({"text":text,"track":track,"notes":ids,"frames":span})
            }
            Self::Clip(track, id, span) => {
                json!({"text":text,"track":track,"clips":[id],"frames":span})
            }
            Self::Passage(span) => json!({"text":text,"frames":span}),
            Self::Sections(names) => json!({"text":text,"regions":names}),
        }
    }

    pub(super) fn uses_sound(&self) -> bool {
        matches!(
            self,
            Self::Hit(..) | Self::Sound(_) | Self::Notes(..) | Self::Clip(..)
        )
    }

    pub(super) fn detail(&self, song: &Song) -> (String, String) {
        let times = |span| interval_label(span, song.rate);
        match self {
            Self::Song => (
                format!("{} sounds", song.tracks.len()),
                times([0, song.frames]),
            ),
            Self::Hit(_, selection) => (
                format!(
                    "{} / {}",
                    selection["placement"].as_str().unwrap_or("Shared"),
                    selection["events"]
                        .as_array()
                        .map(|a| format!("{} notes", a.len()))
                        .unwrap_or_else(|| selection["event"].as_str().unwrap_or_default().into())
                ),
                times([0, song.frames]),
            ),
            Self::Sound(_) => ("Selected sound".into(), times([0, song.frames])),
            Self::Notes(_, ids, span) => {
                let noun = if ids.len() == 1 { "note" } else { "notes" };
                (format!("{} {noun} selected", ids.len()), times(*span))
            }
            Self::Clip(_, _, span) => ("1 clip selected".into(), times(*span)),
            Self::Passage(span) => ("Time selection   ·   All sounds".into(), times(*span)),
            Self::Sections(names) => {
                if let [name] = names.as_slice() {
                    if let Some(r) = song.regions.iter().find(|r| &r.name == name) {
                        return (format!("Section   ·   {name}"), times([r.start, r.end]));
                    }
                }
                (
                    format!("{} sections   ·   All sounds", names.len()),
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

    fn track() -> Track {
        serde_json::from_value(json!({
            "id":"keys", "name":"Keys", "gain":1, "pan":0, "mute":false, "solo":false,
            "notes":[
                {"id":"z", "start":20, "end":30, "pitch":60, "velocity":80},
                {"id":"a", "start":45, "end":70, "pitch":64, "velocity":80}
            ],
            "clips":[{"id":"c","start":10,"end":80,"name":"Recording","wave":[]}]
        }))
        .unwrap()
    }

    #[test]
    fn very_short_listening_ranges_display_exact_frames() {
        assert_eq!(interval_label([17, 18], 48000), "Frames [17, 18)");
        assert_eq!(interval_label([0, 48], 48000), "00:00.000 – 00:00.001");
    }

    #[test]
    fn active_sound_and_automatic_highlights_do_not_scope_a_request() {
        let t = track();
        let mut canvas = Canvas::default();
        let request = |c: &Canvas| Scope::selection(c, &t, None, &[]).request("test");
        assert_eq!(request(&canvas), json!({"text":"test"}));
        canvas.ids.insert("z".into());
        assert_eq!(request(&canvas), json!({"text":"test"}));
        canvas.clear();
        canvas.pick = Pick::Sound;
        assert_eq!(request(&canvas), json!({"text":"test","track":"keys"}));
        canvas.clear();
        assert_eq!(request(&canvas), json!({"text":"test"}));
    }

    #[test]
    fn selected_objects_include_the_sound_and_only_the_selected_span() {
        let t = track();
        let mut canvas = Canvas::default();
        canvas.pick = Pick::Objects;
        canvas.ids.extend(["z".to_owned(), "a".to_owned()]);
        let request = |c: &Canvas| Scope::selection(c, &t, Some([0, 90]), &[]).request("test");
        assert_eq!(
            request(&canvas),
            json!({"text":"test","track":"keys","notes":["a","z"],"frames":[20,70]})
        );
        canvas.ids.clear();
        canvas.clip = Some("c".into());
        assert_eq!(
            request(&canvas),
            json!({"text":"test","track":"keys","clips":["c"],"frames":[10,80]})
        );
        canvas.clear();
        assert_eq!(request(&canvas), json!({"text":"test","frames":[0,90]}));
        let sections = Scope::selection(&canvas, &t, None, &["B".into(), "A".into(), "B".into()]);
        assert_eq!(
            sections.request("test"),
            json!({"text":"test","regions":["B","A","B"]})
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
