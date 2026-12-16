//! Display indexes only. Philoop supplies every resolved span and object.
//! Use the same tie breaker for painting and picking. Keep waveforms on moves.
use crate::{
    bridge::{Note, Song, Track},
    session::Change,
};
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub struct Index {
    ids: HashMap<String, usize>,
    // A swap removal relocates a note in storage. Keep its original stacking
    // order so erasing elsewhere cannot change which overlapping note wins.
    stack: Vec<usize>,
    next: usize,
    starts: BTreeSet<(u64, usize, usize)>,
    lengths: BTreeSet<(u64, usize)>,
    removed_clips: HashMap<String, crate::bridge::Clip>,
    pub overview: std::sync::Mutex<Option<crate::timeline::Overview>>,
}

impl Track {
    fn index_note(&mut self, i: usize) {
        *self.index.overview.get_mut().unwrap() = None;
        let note = &self.notes[i];
        self.index.ids.insert(note.id.clone(), i);
        if self.index.stack.len() == i {
            self.index.stack.push(self.index.next);
            self.index.next += 1;
        }
        self.index
            .starts
            .insert((note.start, self.index.stack[i], i));
        self.index.lengths.insert((note.end - note.start, i));
    }
    fn unindex_note(&mut self, i: usize) {
        *self.index.overview.get_mut().unwrap() = None;
        let note = &self.notes[i];
        self.index.ids.remove(&note.id);
        self.index
            .starts
            .remove(&(note.start, self.index.stack[i], i));
        self.index.lengths.remove(&(note.end - note.start, i));
    }
    fn remove_note(&mut self, i: usize) {
        let last = self.notes.len() - 1;
        self.unindex_note(i);
        if i != last {
            self.unindex_note(last);
        }
        self.notes.swap_remove(i);
        self.index.stack.swap_remove(i);
        if i != last {
            self.index_note(i);
        }
    }
    fn reindex(&mut self) {
        self.index = Index {
            removed_clips: std::mem::take(&mut self.index.removed_clips),
            ..Default::default()
        };
        for i in 0..self.notes.len() {
            self.index_note(i)
        }
    }
    pub fn note_index(&self, id: &str) -> Option<usize> {
        if self.notes.len() == self.index.ids.len() {
            self.index.ids.get(id).copied()
        } else {
            self.notes.iter().position(|n| n.id == id)
        }
    }
    pub fn longest(&self) -> u64 {
        self.index.lengths.last().map_or(0, |&(len, _)| len)
    }
    pub fn visible(&self, left: u64, right: u64) -> impl DoubleEndedIterator<Item = &Note> {
        let first = left.saturating_sub(self.longest());
        self.index
            .starts
            .range((first, 0, 0)..=(right, usize::MAX, usize::MAX))
            .map(|&(_, _, i)| &self.notes[i])
            .filter(move |n| n.end >= left)
    }
}

impl Song {
    pub fn reindex(&mut self) {
        for t in &mut self.tracks {
            t.reindex()
        }
    }

    /// None signals a structural change requiring a fresh projection.
    pub fn reconcile(&mut self, change: Change) -> Option<String> {
        let Change { kind, id, object } = change;
        let value = &object["value"];
        match kind.as_str() {
            "tracks" => {
                let t = self.tracks.iter_mut().find(|t| t.id == id)?;
                if object.is_null() && (id != "backing" || !t.instruments.is_empty()) {
                    return None;
                }
                let old_gain = t.gain;
                let old_pan = t.pan;
                t.gain = value["gain"].as_f64().unwrap_or(1.) as f32;
                t.pan = value["pan"].as_f64().unwrap_or_default() as f32;
                t.mute = value["mute"].as_bool().unwrap_or_default();
                t.solo = value["solo"].as_bool().unwrap_or_default();
                t.name = value["name"]
                    .as_str()
                    .unwrap_or(if id == "backing" { "Backing" } else { &id })
                    .into();
                let description = if old_gain != t.gain {
                    format!(
                        "{} → {}",
                        crate::style::db(old_gain),
                        crate::style::db(t.gain)
                    )
                } else if old_pan != t.pan {
                    format!("Pan {old_pan:.2} → {:.2}", t.pan)
                } else {
                    format!("Mute {} · Solo {}", t.mute, t.solo)
                };
                Some(format!("{}   {description}", t.name))
            }
            "notes" => {
                let current = self
                    .tracks
                    .iter()
                    .enumerate()
                    .find_map(|(i, t)| t.note_index(&id).map(|j| (i, j)));
                if object.is_null() {
                    if let Some((i, j)) = current {
                        self.tracks[i].remove_note(j);
                    }
                    return Some(format!("Removed note {id}"));
                }
                let instrument = value["instrument"].as_str()?;
                let i = self
                    .tracks
                    .iter()
                    .position(|t| t.instruments.iter().any(|k| k == instrument))?;
                let note = Note {
                    id,
                    start: object["span"][0].as_u64()?,
                    end: object["span"][1].as_u64()?,
                    pitch: value["pitch"].as_i64()? as i32,
                    velocity: value["velocity"].as_i64()? as i32,
                };
                let t = &mut self.tracks[i];
                let description = format!(
                    "{}   {} at frame {}",
                    t.name,
                    crate::style::note_name(note.pitch),
                    note.start
                );
                if let Some((old, j)) = current {
                    if old != i {
                        return None;
                    }
                    t.unindex_note(j);
                    t.notes[j] = note;
                    t.index_note(j);
                } else {
                    t.notes.push(note);
                    t.index_note(t.notes.len() - 1);
                }
                Some(description)
            }
            "clips" => {
                if object.is_null() {
                    let Some(track) = self
                        .tracks
                        .iter_mut()
                        .find(|t| t.clips.iter().any(|c| c.id == id))
                    else {
                        return Some(format!("Removed clip {id}"));
                    };
                    let i = track.clips.iter().position(|c| c.id == id)?;
                    track
                        .index
                        .removed_clips
                        .insert(id.clone(), track.clips.remove(i));
                    return Some(format!("Removed clip {id}"));
                }
                let target = value["track"].as_str().unwrap_or("backing");
                let track = self.tracks.iter_mut().find(|t| t.id == target)?;
                if let Some(clip) = track.index.removed_clips.remove(&id) {
                    track.clips.push(clip)
                }
                let clip = track.clips.iter_mut().find(|c| c.id == id)?;
                let start = object["span"][0].as_u64()?;
                let end = object["span"][1].as_u64()?;
                if clip.end - clip.start != end - start
                    || value["take"] != clip.name
                    || value["speed"].as_f64().unwrap_or(1.) != clip.speed
                    || value["offset"].as_u64().unwrap_or_default() != clip.offset
                    || value["track"].as_str().unwrap_or("backing") != track.id
                {
                    return None;
                }
                clip.start = start;
                clip.end = end;
                Some(format!("{}   {} at frame {start}", track.name, clip.name))
            }
            _ => None,
        }
    }
}
