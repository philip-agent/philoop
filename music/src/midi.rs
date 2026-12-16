//! Pair timed channel messages while retaining the original MIDI track.
use crate::{arrange::rows, score::Score};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

pub fn import_notes(events: &[Value], instrument: &str, prefix: &str) -> Result<Value> {
    ensure!(
        !instrument.is_empty() && !prefix.is_empty(),
        "empty instrument or prefix"
    );
    let mut active = BTreeMap::new();
    let mut notes = serde_json::Map::new();
    let mut other = vec![];
    let mut previous = 0;
    for e in events {
        let frame = e["frame"].as_u64().context("event frame")?;
        ensure!(frame >= previous, "events out of order");
        previous = frame;
        let Some(data) = e.get("midi") else {
            other.push(e);
            continue;
        };
        let bytes: Vec<u8> = serde_json::from_value(data.clone())?;
        let status = *bytes
            .first()
            .filter(|s| **s >= 128)
            .context("MIDI status")?;
        if !matches!(status >> 4, 8 | 9) {
            other.push(e);
            continue;
        }
        ensure!(
            bytes.len() == 3 && bytes[1] < 128 && bytes[2] < 128,
            "invalid MIDI note"
        );
        let (channel, pitch, velocity) = (status & 15, bytes[1], bytes[2]);
        let track = e
            .get("track")
            .map(|t| t.as_u64().context("track"))
            .transpose()?
            .unwrap_or(0);
        let tag = e
            .get("note_id")
            .map(|v| v.as_str().filter(|s| !s.is_empty()).context("note_id"))
            .transpose()?;
        let key = (track, channel, pitch, tag);
        if status >> 4 == 9 && velocity != 0 {
            let id = tag
                .map(str::to_string)
                .unwrap_or_else(|| format!("{prefix}-{}", notes.len() + 1));
            ensure!(
                active.insert(key, id.clone()).is_none(),
                "ambiguous overlapping MIDI notes"
            );
            let mut note = json!({"instrument":instrument,"channel":channel,"pitch":pitch,"velocity":velocity,"span":[frame,null]});
            if e.get("track").is_some() {
                ensure!(track < 65535, "expected MIDI track in 0..65534");
                note["midi_track"] = json!(track);
            }
            ensure!(notes.insert(id, note).is_none(), "duplicate note id");
        } else {
            let id = active.remove(&key).context("unmatched MIDI release")?;
            let note = notes.get_mut(&id).unwrap();
            ensure!(frame != note["span"][0], "zero-length note");
            note["span"][1] = json!(frame);
            if velocity != 0 {
                note["release"] = json!(velocity);
            }
        }
    }
    ensure!(active.is_empty(), "missing MIDI release");
    Ok(json!({"notes":notes,"other":other}))
}

/// Unlike graph events, exported MIDI includes releases at the project boundary.
pub fn note_events(score: &Value, rate: u32, frames: u64, instrument: &str) -> Result<Vec<Value>> {
    ensure!(
        matches!(
            score["instruments"][instrument]["op"].as_str(),
            Some("stock" | "native" | "processor")
        ),
        "unknown note instrument"
    );
    let s = Score::load(
        json!({"rate":rate,"frames":frames,"score":score,"output":"score/mix","layout":{"tracks":{}}}),
    )?;
    let mut result = vec![];
    for (id, n) in rows(&s.raw, "notes")? {
        s.validate("notes", id)?;
        if n["instrument"] != instrument {
            continue;
        }
        let [a, b] = s.span(&n["span"])?;
        let c = n["channel"].as_u64().unwrap_or(0);
        let start = result.len();
        result.push(json!({"frame":a,"midi":[144+c,n["pitch"],n["velocity"]],"note_id":id}));
        result.push(json!({"frame":b,"midi":[128+c,n["pitch"],n["release"].as_u64().unwrap_or(0)],"note_id":id}));
        if let Some(track) = n.get("midi_track") {
            for event in &mut result[start..] {
                event["track"] = track.clone();
            }
        }
    }
    result.sort_by(|a, b| {
        let key = |e: &Value| (e["frame"].as_u64(), e["midi"][0].as_u64().unwrap() >> 4);
        key(a)
            .cmp(&key(b))
            .then_with(|| a["note_id"].as_str().cmp(&b["note_id"].as_str()))
    });
    Ok(result)
}

pub fn import_midi(path: &Path, rate: u32, instrument: &str, prefix: &str) -> Result<Value> {
    import_notes(&read_midi(path, rate)?, instrument, prefix)
}

/// Timed channel messages after integrating tempo across the entire file.
pub fn read_midi(path: &Path, rate: u32) -> Result<Vec<Value>> {
    let mut events =
        crate::batch(json!({"action":"media","op":"midi_read","path":path,"rate":rate}))?;
    Ok(std::mem::take(
        events.as_array_mut().context("expected events")?,
    ))
}

/// Select before pairing, so another track's ambiguous unison cannot
/// prevent importing a clean part.
pub fn import_midi_track(
    path: &Path,
    rate: u32,
    track: u16,
    instrument: &str,
    prefix: &str,
) -> Result<Value> {
    ensure!(track < u16::MAX, "expected MIDI track in 0..65534");
    let mut events = read_midi(path, rate)?;
    events.retain(|e| e["track"] == track);
    import_notes(&events, instrument, prefix)
}

pub fn export_midi(path: &Path, rate: u32, events: &[Value]) -> Result<Value> {
    let mut events = events.to_vec();
    for e in &mut events {
        if e.get("track").is_none() {
            e.as_object_mut()
                .context("expected event")?
                .insert("track".into(), json!(0));
        }
    }
    // SMF has no note_id. Check the projected tagged notes after losing
    // their IDs so a successful round trip cannot silently merge unisons.
    if events.iter().any(|e| e.get("note_id").is_some()) {
        let mut projected = events.clone();
        for e in &mut projected {
            e.as_object_mut()
                .context("expected event")?
                .remove("note_id");
        }
        projected.sort_by_key(|e| e["frame"].as_u64());
        import_notes(&projected, "export", "note").context(
            "cannot represent tagged notes in MIDI, use separate tracks for overlapping unisons",
        )?;
    }
    let tmp = tempfile::tempdir_in(
        std::path::absolute(path)?
            .parent()
            .context("output directory")?,
    )?;
    let file = tmp.path().join("song.mid");
    crate::batch(
        json!({"action":"media","op":"midi_write","path":file,"rate":rate,"events":events}),
    )?;
    std::fs::hard_link(file, path)?;
    Ok(json!({"events":events.len(),"rate":rate}))
}
