//! File-only authoring operations shared by the desktop, CLI and MCP. A
//! song is laid out like a traditional DAW's: every Playlist track is an
//! instrument, audio or bus track with its own mixer strip, and Master is
//! always there. An instrument track plays one instrument, a Sampler or a
//! PACT instrument, from MIDI clips with notes of their own. Audio tracks
//! hold audio clips, buses sum what plays into them, and each track outputs
//! to Master or a bus and sends to buses. Each gesture is one edit and one
//! Undo.
use super::*;
use music::playlist::{
    self, EqChange, Instrument, Kind, NewTrack, Note, Playlist, Sampler, Track, TrackChange,
};
use std::collections::{BTreeMap, BTreeSet};

/// FL Studio 2026's mixer has 25 fixed effect slots on each strip (10 shown at once).
pub(crate) const SLOTS: usize = playlist::FX_SLOTS;
/// The built-in effects a strip can add.
pub(crate) const EFFECTS: [&str; 2] = ["gain", "lowpass"];

/// The first free ID for a name: its letters and digits in lower case,
/// words joined by hyphens, then "-2", "-3" and so on.
pub(crate) fn key(name: &str, fallback: &str, taken: impl Fn(&str) -> bool) -> String {
    playlist::slug_id(name, fallback, taken)
}

/// FL Studio's empty project in track form: one instrument track named
/// "Sampler" holding an empty Sampler, into Master, with no clips.
pub(crate) fn empty(score: &mut Value) -> Result<()> {
    let mut list = Playlist::default();
    list.samplers.insert("sampler".into(), Sampler::empty());
    score["tracks"]["sampler"] = serde_json::to_value(Track::new(Kind::Instrument, "Sampler", 0))?;
    score["playlist"] = serde_json::to_value(list)?;
    Ok(())
}

/// Lower one editor action into score paths while the original time units,
/// routing order and stable IDs are still available.
pub struct ArrangementEdit {
    pub edits: Vec<Value>,
    pub playable: bool,
    /// The ID of what the action made: a track, bus, clip, its notes or an
    /// effect.
    pub id: Option<String>,
}

// Graph edits can typecheck as JSON yet still make the song unplayable.
// Run a proposal that reaches a compiled voice through the real engine first.
fn custom_voice(score: &Value) -> bool {
    score["instruments"]
        .as_object()
        .is_some_and(|voices| voices.values().any(|v| v["op"] == "processor"))
}

/// An optional field of a request, checked against its type.
fn opt<T: serde::de::DeserializeOwned>(cmd: &Value, key: &str) -> Result<Option<T>> {
    cmd.get(key)
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value(v.clone()).with_context(|| format!("Invalid {key}")))
        .transpose()
}

/// An optional field that may also be explicitly `null` to clear a setting.
fn opt_nullable<T: serde::de::DeserializeOwned>(
    cmd: &Value,
    key: &str,
) -> Result<Option<Option<T>>> {
    let Some(v) = cmd.get(key) else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(Some(None));
    }
    Ok(Some(Some(
        serde_json::from_value(v.clone()).with_context(|| format!("Invalid {key}"))?,
    )))
}

fn wav_peak(path: &Path) -> Result<f64> {
    let mut wave = philoop_engine::Wave::open(path)?;
    let mut peak = 0.0f64;
    for i in (0..wave.frames).step_by(65536) {
        for &s in &wave.read(i, (i + 65536).min(wave.frames))? {
            let a = f64::from(s).abs();
            if a > peak {
                peak = a;
            }
        }
    }
    Ok(if peak > 1e-6 {
        (1.0 / peak).min(1000.0)
    } else {
        1.0
    })
}

/// A track a request names by its ID, or `master` or `backing` for Master
/// where an operation takes Master.
pub(crate) fn track_arg<'a>(cmd: &'a Value, key: &str) -> Result<&'a str> {
    match cmd.get(key) {
        None | Some(Value::Null) => bail!("Missing {key}"),
        Some(v) => v
            .as_str()
            .filter(|s| !s.is_empty())
            .with_context(|| format!("Name the {key} by its track ID, like \"kick\"")),
    }
}

/// A fixed FX slot, 1 to 25 in a request and 0-based in the score.
fn slot(cmd: &Value, key: &str) -> Result<usize> {
    cmd[key]
        .as_u64()
        .filter(|&n| (1..=SLOTS as u64).contains(&n))
        .map(|n| n as usize - 1)
        .with_context(|| format!("Choose a slot from 1 to {SLOTS}"))
}

/// A track's or Master's playing effects, in order.
fn chain(score: &Value, track: &str) -> Result<Vec<String>> {
    Ok(score["tracks"][playlist::master_key(track)]
        .get("effects")
        .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
        .transpose()?
        .unwrap_or_default())
}

/// A built-in effect for a strip with one or two channels. "gain" is a
/// gain stage and "lowpass" a Colour filter.
pub(crate) fn effect(kind: &str, stereo: bool) -> Result<Value> {
    let sides: &[(&str, u64)] = if stereo {
        &[("left", 0), ("right", 1)]
    } else {
        &[("left", 0)]
    };
    let mut nodes = json!({});
    let mut outputs = vec![];
    let control = match kind {
        "gain" => ("Gain", 1.0),
        "lowpass" => ("Brightness", 3600.0),
        _ => bail!("Choose an effect: {}", EFFECTS.join(" or ")),
    };
    nodes[control.0] = json!({"op":"control","value":control.1});
    for (side, channel) in sides {
        let out = format!("{kind}_{side}");
        nodes[*side] = json!({"op":"input","channel":channel});
        nodes[&out] = match kind {
            "gain" => json!({"op":"mul","a":side,"b":control.0}),
            _ => json!({"op":"lowpass","input":side,"hz":control.0}),
        };
        outputs.push(out);
    }
    Ok(json!({"op":"patch","graph":{"nodes":nodes,"outputs":outputs}}))
}

impl ArrangementEdit {
    fn edit(edits: Vec<Value>, playable: bool) -> Self {
        Self {
            edits,
            playable,
            id: None,
        }
    }

    /// An action that made something with this ID.
    fn made((id, edits): (String, Vec<Value>), playable: bool) -> Self {
        Self {
            edits,
            playable,
            id: Some(id),
        }
    }

    pub fn plan(score: &Value, clock: &music::Clock, cmd: &Value) -> Result<Self> {
        let list = || Playlist::read(score);
        let bar = || -> Result<u64> { Ok(music::Meter::read(score)?.bar()) };
        let id = opt::<String>(cmd, "id")?;
        let id = id.as_deref();
        let name = opt::<String>(cmd, "name")?;
        let name = name.as_deref();
        let sound = custom_voice(score);
        match field(cmd, "op")? {
            "edit_patch" => {
                let id = field(cmd, "id")?;
                ensure!(
                    score["effects"][id]["op"] == "patch",
                    "Select a patch effect first"
                );
                Ok(Self::edit(
                    vec![json!({"path":["effects",id,"graph"],"value":cmd["graph"]})],
                    true,
                ))
            }
            // Bypass or reconnect an effect in place, on a track or Master.
            "route_effect" => {
                let list = list()?;
                let track = playlist::master_key(track_arg(cmd, "track")?);
                ensure!(
                    track == "backing" || playlist::track_row(score, track).is_ok(),
                    "Unknown track {track}"
                );
                if cmd.get("slot").is_some() {
                    let edits = list.toggle_effect_slot_edits(
                        score,
                        track,
                        slot(cmd, "slot")?,
                        opt::<bool>(cmd, "connected")?,
                    )?;
                    return Ok(Self::edit(edits, true));
                }
                let effect = field(cmd, "effect")?;
                ensure!(
                    score["effects"].get(effect).is_some(),
                    "Unknown effect {effect}"
                );
                let connected = cmd["connected"].as_bool().context("Specify connected")?;
                let mut edits = vec![];
                if track == "backing" && connected && !score["tracks"]["backing"].is_object() {
                    edits.push(json!({"path":["tracks","backing"],"value":{}}));
                }
                edits.extend(list.route_effect(track, &chain(score, track)?, effect, connected)?);
                if connected
                    && !list
                        .bypassed
                        .get(effect)
                        .is_some_and(|(owner, _)| owner == track)
                {
                    let slots = playlist::resolve_slots(score, &list.bypassed, &list.fx, track);
                    let free = slots
                        .iter()
                        .position(Option::is_none)
                        .context("All FX slots on this track are full")?;
                    let mix = list.fx.get(effect).map_or(1.0, |m| m.mix);
                    let mut fx = list.fx.clone();
                    fx.insert(
                        effect.to_owned(),
                        playlist::FxMeta {
                            slot: free as u8,
                            mix,
                        },
                    );
                    if fx != list.fx {
                        edits.push(json!({"path":["playlist","fx"],"value":fx}));
                    }
                }
                Ok(Self::edit(edits, true))
            }
            "arrange" => {
                let mut changes = cmd["edits"]
                    .as_array()
                    .context("Expected score edits")?
                    .clone();
                ensure!(!changes.is_empty(), "Nothing to change");
                // A pointer edits frame positions. Keep each endpoint in the
                // musical or absolute units its author chose, using the same
                // revision for retiming and the conditional commit.
                for edit in &mut changes {
                    if let Some(frames) = edit.get("frames") {
                        let p = &edit["path"];
                        ensure!(
                            edit.as_object().is_some_and(|o| o.len() == 2)
                                && p.as_array().is_some_and(|p| p.len() == 3)
                                && p[0] == "clips"
                                && p[2] == "span",
                            "Use frames only for an existing clip span, without value"
                        );
                        let id = p[1].as_str().context("Missing clip ID")?;
                        let clip = score["clips"].get(id).context("Unknown clip")?;
                        let span = clock.retime(
                            score,
                            &clip["span"],
                            serde_json::from_value(frames.clone())?,
                        )?;
                        *edit = json!({"path":p,"value":span});
                    }
                }
                let mixer = changes.iter().all(|e| {
                    e["path"][0] == "tracks"
                        && matches!(
                            e["path"][2].as_str(),
                            Some("gain" | "pan" | "mute" | "solo")
                        )
                        && e["path"].as_array().is_some_and(|p| p.len() == 3)
                });
                // A meter only regroups bars. It cannot make the song unplayable.
                let meter = changes.iter().all(|e| e["path"] == json!(["meter"]));
                // Like every Playlist edit, it checks that the mix builds
                // without rendering the whole song first. Only a custom
                // voice needs the song rendered to check it.
                Ok(Self::edit(changes, !mixer && !meter && sound))
            }
            // Like FL Studio, a new tempo keeps everything on its bar.
            // MIDI clips and markers count ticks and follow by themselves.
            // Audio clips sit at frames, so each moves to its beat at the
            // new tempo in the same edit. Audio keeps its length in frames,
            // as FL Studio leaves audio unstretched. A later tempo change in
            // the map keeps its own BPM and beat.
            "tempo" => {
                let mut map = score.get("tempo").cloned().unwrap_or(json!([[0, 120]]));
                *map.get_mut(0)
                    .and_then(|point| point.get_mut(1))
                    .context("Invalid tempo map")? = tempo(&cmd["bpm"])?;
                let mut next = score.clone();
                next["tempo"] = map.clone();
                let after = music::Clock::new(clock.rate(), u64::MAX, &next)?;
                let mut edits = vec![json!({"path":["tempo"],"value":map})];
                for (id, clip) in score["clips"].as_object().into_iter().flatten() {
                    let span = &clip["span"];
                    // A clip over a named section stays with the section.
                    if span.is_string() {
                        continue;
                    }
                    let [a, b] = clock.span(score, span)?;
                    let start = if span[0].is_u64() {
                        clock.follow(a, &after)?
                    } else {
                        after.position(&span[0])?
                    };
                    let moved = after.retime(&next, span, [start, start + (b - a)])?;
                    if moved != *span {
                        edits.push(json!({"path":["clips",id,"span"],"value":moved}));
                    }
                }
                Ok(Self::edit(edits, sound))
            }
            // A track's or Master's name, fader, pan, lights, output, strip
            // switches, cut groups and swing mix, as one edit.
            "track" => {
                let list = list()?;
                let track = track_arg(cmd, "track")?;
                if opt::<bool>(cmd, "reset")? == Some(true) {
                    ensure!(
                        cmd.as_object().is_some_and(|m| m.keys().all(|k| matches!(
                            k.as_str(),
                            "op" | "token" | "direct" | "track" | "reset"
                        ))),
                        "Reset a strip on its own, without other fields"
                    );
                    let edits = list.track_reset_edits(score, track)?;
                    let effects = edits.iter().any(|e| e["path"][0] == "effects");
                    return Ok(Self::edit(edits, effects));
                }
                let change = TrackChange {
                    name: opt(cmd, "name")?,
                    color: opt_nullable(cmd, "color")?,
                    gain: opt(cmd, "gain")?,
                    pan: opt(cmd, "pan")?,
                    mute: opt(cmd, "mute")?,
                    solo: opt(cmd, "solo")?,
                    output: opt(cmd, "output")?,
                    stereo_sep: opt(cmd, "stereo_sep")?,
                    swap_stereo: opt(cmd, "swap_stereo")?,
                    invert_phase: opt(cmd, "invert_phase")?,
                    delay_samples: opt(cmd, "delay_samples")?,
                    fx_enabled: opt(cmd, "fx_enabled")?,
                    separator: opt(cmd, "separator")?,
                    folded: opt(cmd, "folded")?,
                    cut_self: opt_nullable(cmd, "cut_self")?,
                    cut_by: opt_nullable(cmd, "cut_by")?,
                    swing_mix: opt(cmd, "swing_mix")?,
                };
                ensure!(
                    change != TrackChange::default(),
                    "Supply at least one track field to change"
                );
                let routed = change.output.is_some();
                Ok(Self::edit(
                    list.track_edits(score, track, &change)?,
                    routed && sound,
                ))
            }
            // Exactly this soloed set. A click on S solos one track alone,
            // and Ctrl+click adds it to the set or takes it out.
            "solo" => {
                let tracks: BTreeSet<String> = opt(cmd, "tracks")?
                    .context("Supply tracks, the soloed set ([] clears every solo)")?;
                Ok(Self::edit(playlist::solo_edits(score, &tracks)?, false))
            }
            "delete_track" => Ok(Self::edit(
                list()?.delete_track_edits(score, track_arg(cmd, "track")?)?,
                sound,
            )),
            "clone_track" => Ok(Self::made(
                list()?.clone_track_edits(score, track_arg(cmd, "track")?, id, name)?,
                sound,
            )),
            "move_track" => {
                let to = cmd["to"]
                    .as_u64()
                    .context("Choose the 0-based row to move it to")?;
                let to = usize::try_from(to).unwrap_or(usize::MAX);
                // A move into or out of a bus changes its output.
                Ok(Self::edit(
                    playlist::move_track_edits(score, track_arg(cmd, "track")?, to)?,
                    sound,
                ))
            }
            // Ctrl+G: a new bus at the first selected track, which each
            // selected track outputs to.
            "group_tracks" => {
                let tracks: Vec<String> =
                    opt(cmd, "tracks")?.context("Select the tracks to group")?;
                Ok(Self::made(
                    list()?.group_tracks_edits(score, &tracks, id, name)?,
                    sound,
                ))
            }
            "send" => {
                let remove = opt::<bool>(cmd, "remove")?.unwrap_or(false);
                let edits = playlist::send_edits(
                    score,
                    track_arg(cmd, "track")?,
                    track_arg(cmd, "to")?,
                    opt(cmd, "gain")?,
                    opt(cmd, "pre")?,
                    remove,
                )?;
                Ok(Self::edit(edits, sound))
            }
            "track_eq" => {
                let change = EqChange {
                    band: opt(cmd, "band")?,
                    db: opt(cmd, "db")?,
                    hz: opt(cmd, "hz")?,
                    width: opt(cmd, "width")?,
                    eq: opt(cmd, "eq")?,
                    reset: opt::<bool>(cmd, "reset")?.unwrap_or(false),
                };
                Ok(Self::edit(
                    playlist::track_eq_edits(score, track_arg(cmd, "track")?, &change)?,
                    false,
                ))
            }
            // Logic's pencil: an empty clip a bar long on an instrument track.
            "add_clip" => {
                let tick = cmd["tick"].as_u64().context("Expected a tick")?;
                Ok(Self::made(
                    list()?.add_clip_edits(
                        score,
                        id,
                        track_arg(cmd, "track")?,
                        tick,
                        opt(cmd, "length")?,
                        name,
                    )?,
                    false,
                ))
            }
            // Draw, move, resize and erase notes of a clip as one edit. Its
            // linked copies play them too.
            "notes" => {
                let set: BTreeMap<String, Note> = opt(cmd, "set")?.unwrap_or_default();
                let remove: Vec<String> = opt(cmd, "remove")?.unwrap_or_default();
                ensure!(
                    !set.is_empty() || !remove.is_empty(),
                    "Supply notes to set or remove"
                );
                Ok(Self::edit(
                    list()?.note_edits(field(cmd, "clip")?, &set, &remove)?,
                    sound,
                ))
            }
            "clip" => {
                let color = opt_nullable::<String>(cmd, "color")?;
                ensure!(
                    name.is_some() || color.is_some(),
                    "Supply the clip's name or color"
                );
                Ok(Self::edit(
                    list()?.clip_edits(
                        field(cmd, "clip")?,
                        name,
                        color.as_ref().map(Option::as_deref),
                    )?,
                    false,
                ))
            }
            // Ctrl+D, Shift+drag and Ctrl+B copy a clip with notes of its
            // own. Ctrl+Alt+D makes a linked copy that shares them.
            "duplicate_clip" => {
                let track = opt::<String>(cmd, "track")?;
                Ok(Self::made(
                    list()?.duplicate_clip_edits(
                        score,
                        field(cmd, "clip")?,
                        id,
                        opt(cmd, "tick")?,
                        track.as_deref(),
                        opt::<bool>(cmd, "linked")?.unwrap_or(false),
                        bar()?,
                    )?,
                    sound,
                ))
            }
            "unlink_clip" => Ok(Self::made(
                list()?.unlink_clip_edits(field(cmd, "clip")?, id)?,
                false,
            )),
            "move_clip" => {
                let tick = opt::<u64>(cmd, "tick")?;
                let track = opt::<String>(cmd, "track")?;
                ensure!(
                    tick.is_some() || track.is_some(),
                    "Supply a tick, a track or both"
                );
                Ok(Self::edit(
                    list()?.move_clip_edits(score, field(cmd, "clip")?, tick, track.as_deref())?,
                    sound,
                ))
            }
            "delete_clip" => Ok(Self::edit(
                list()?.delete_clip_edits(field(cmd, "clip")?)?,
                sound,
            )),
            "trim_clip" => {
                let list = list()?;
                let clip = field(cmd, "clip")?;
                let old = list.placements.get(clip).context("Unknown clip")?;
                let tick = opt::<u64>(cmd, "tick")?.unwrap_or(old.tick);
                let offset = opt::<u64>(cmd, "offset")?.unwrap_or(old.offset);
                let length = match opt_nullable::<u64>(cmd, "length")? {
                    Some(v) => v,
                    None => old.length,
                };
                Ok(Self::edit(
                    list.trim_clip_edits(clip, tick, offset, length)?,
                    sound,
                ))
            }
            "slice_clip" => {
                let tick = cmd["tick"].as_u64().context("Expected a tick")?;
                Ok(Self::made(
                    list()?.slice_clip_edits(field(cmd, "clip")?, bar()?, tick, id)?,
                    sound,
                ))
            }
            "mute_clip" => {
                let mute = cmd["mute"].as_bool().context("Specify mute")?;
                Ok(Self::edit(
                    list()?.mute_clip_edits(field(cmd, "clip")?, mute)?,
                    sound,
                ))
            }
            "slip_clip" => {
                let delta = cmd["delta"].as_i64().context("Expected delta ticks")?;
                Ok(Self::edit(
                    list()?.slip_clip_edits(field(cmd, "clip")?, bar()?, delta)?,
                    sound,
                ))
            }
            "group_clips" => {
                let clips = opt::<Vec<String>>(cmd, "clips")?.unwrap_or_default();
                let audio = opt::<Vec<String>>(cmd, "audio")?.unwrap_or_default();
                let group = opt_nullable::<String>(cmd, "group")?.flatten();
                Ok(Self::edit(
                    list()?.group_clips_edits(score, &clips, &audio, group.as_deref())?,
                    false,
                ))
            }
            // Ctrl+J: one new clip with notes of its own.
            "merge_clips" => {
                let clips: Vec<String> = opt(cmd, "clips")?.context("Expected clips")?;
                Ok(Self::made(
                    list()?.merge_clips_edits(&clips, bar()?, id)?,
                    sound,
                ))
            }
            "move_effect" => Ok(Self::edit(
                list()?.move_effect_slot_edits(
                    score,
                    track_arg(cmd, "track")?,
                    slot(cmd, "from")?,
                    slot(cmd, "to")?,
                )?,
                true,
            )),
            "effect_mix" => {
                let mix = cmd["mix"]
                    .as_f64()
                    .context("Choose an FX mix from 0 to 1")?;
                Ok(Self::edit(
                    list()?.effect_mix_edits(score, field(cmd, "effect")?, mix)?,
                    false,
                ))
            }
            "swing" => {
                let list = list()?;
                let swing = cmd["swing"]
                    .as_f64()
                    .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    .context("Choose swing from 0 to 1")?;
                let edits = if list.swing == swing {
                    vec![]
                } else {
                    let mut e = json!({"path":["playlist","swing"]});
                    if swing != 0.0 {
                        e["value"] = json!(swing);
                    }
                    vec![e]
                };
                Ok(Self::edit(edits, false))
            }
            "pan_law" => {
                let list = list()?;
                let law: playlist::PanLaw = serde_json::from_value(cmd["pan_law"].clone())
                    .context("Choose pan_law circular or triangular")?;
                let edits = if list.pan_law == law {
                    vec![]
                } else {
                    let mut e = json!({"path":["playlist","pan_law"]});
                    if law != playlist::PanLaw::Circular {
                        e["value"] = json!(law);
                    }
                    vec![e]
                };
                Ok(Self::edit(edits, false))
            }
            // Take an effect out of its slot and the song, as FL Studio's
            // Delete does. Undo puts it back.
            "remove_effect" => Ok(Self::edit(
                list()?.remove_effect_slot_edits(
                    score,
                    track_arg(cmd, "track")?,
                    slot(cmd, "slot")?,
                )?,
                true,
            )),
            _ => bail!("Expected a Playlist edit"),
        }
    }
}

/// The operations planned from the score alone. The desktop shows each one
/// before its save is confirmed.
pub const PLANNED: &[&str] = &[
    "edit_patch",
    "route_effect",
    "arrange",
    "tempo",
    "track",
    "solo",
    "delete_track",
    "clone_track",
    "move_track",
    "group_tracks",
    "send",
    "track_eq",
    "add_clip",
    "notes",
    "clip",
    "duplicate_clip",
    "unlink_clip",
    "move_clip",
    "delete_clip",
    "trim_clip",
    "slice_clip",
    "mute_clip",
    "slip_clip",
    "group_clips",
    "merge_clips",
    "move_effect",
    "effect_mix",
    "remove_effect",
    "swing",
    "pan_law",
];

/// The Playlist operations that bring in a file or read the song's files,
/// reversal and the plugin edits, which read a PACT bundle. Together with
/// `PLANNED` they are every Playlist edit. A new track is among them, since
/// its sample or PACT bundle comes into the song's folder.
pub const FILED: &[&str] = &[
    "add_track",
    "instrument",
    "load_sample",
    "sampler",
    "add_effect",
    "replace_effect",
    "reverse_edit",
    "plugin_set",
    "plugin_tool",
    "plugin_view",
];

/// The fields each Playlist operation takes, besides op, token and the
/// desktop's direct flag.
pub(crate) fn fields(op: &str) -> Option<&'static [&'static str]> {
    Some(match op {
        "add_track" => &[
            "kind",
            "file",
            "pact_source",
            "pact_file",
            "pact_ui",
            "pact_theme",
            "params",
            "state",
            "name",
            "id",
            "at",
            "output",
        ],
        "track" => &[
            "track",
            "name",
            "color",
            "gain",
            "pan",
            "mute",
            "solo",
            "output",
            "stereo_sep",
            "swap_stereo",
            "invert_phase",
            "delay_samples",
            "fx_enabled",
            "separator",
            "folded",
            "cut_self",
            "cut_by",
            "swing_mix",
            "reset",
        ],
        "solo" => &["tracks"],
        "delete_track" => &["track"],
        "clone_track" => &["track", "id", "name"],
        "move_track" => &["track", "to"],
        "group_tracks" => &["tracks", "name", "id"],
        "send" => &["track", "to", "gain", "pre", "remove"],
        "track_eq" => &["track", "band", "db", "hz", "width", "eq", "reset"],
        "instrument" => &[
            "track",
            "file",
            "pact_source",
            "pact_file",
            "pact_ui",
            "pact_theme",
            "params",
            "state",
        ],
        "load_sample" => &["track", "file"],
        "sampler" => &[
            "track",
            "start",
            "length",
            "pitch_cents",
            "pitch_range",
            "reverse",
            "normalize",
            "swap_stereo",
            "invert_phase",
        ],
        "add_clip" => &["track", "tick", "length", "name", "id"],
        "notes" => &["clip", "set", "remove"],
        "clip" => &["clip", "name", "color"],
        "duplicate_clip" => &["clip", "tick", "track", "linked", "id"],
        "unlink_clip" => &["clip", "id"],
        "move_clip" => &["clip", "tick", "track"],
        "delete_clip" => &["clip"],
        "trim_clip" => &["clip", "tick", "offset", "length"],
        "slice_clip" => &["clip", "tick", "id"],
        "mute_clip" => &["clip", "mute"],
        "slip_clip" => &["clip", "delta"],
        "group_clips" => &["clips", "audio", "group"],
        "merge_clips" => &["clips", "id"],
        "add_effect" => &[
            "track",
            "kind",
            "pact_source",
            "pact_file",
            "pact_ui",
            "pact_theme",
            "params",
            "state",
            "slot",
        ],
        "replace_effect" => &[
            "track",
            "slot",
            "kind",
            "pact_source",
            "pact_file",
            "pact_ui",
            "pact_theme",
            "params",
            "state",
        ],
        "plugin_set" => &["track", "effect", "params", "state"],
        "plugin_tool" => &["track", "effect", "tool", "arguments"],
        "plugin_view" => &["track", "effect", "clear", "view"],
        "move_effect" => &["track", "from", "to"],
        "effect_mix" => &["effect", "mix"],
        "remove_effect" => &["track", "slot"],
        "route_effect" => &["track", "slot", "effect", "connected"],
        "swing" => &["swing"],
        "pan_law" => &["pan_law"],
        _ => return None,
    })
}

/// A WAV copied beside the song, checked and pinned. `named` says where it
/// goes, and drops the copy when the song already holds the sound.
pub(crate) struct Import {
    pub(crate) file: Option<tempfile::NamedTempFile>,
    pub(crate) name: String,
    pub(crate) pin: String,
    pub(crate) frames: u64,
    pub(crate) rate: u32,
}

impl Import {
    /// Copy a mono or stereo audio file beside the song at its native sample
    /// rate, as FL Studio does (playback resamples live through `SampleClock`).
    /// When `any_rate` is true (Playlist songs), accepts any valid sample rate
    /// (`1..=384_000` Hz) and also decodes AIFF/AIFF-C losslessly at its native
    /// rate. Non-playlist songs require a WAV at the song's exact `rate`.
    pub(crate) fn copy(root: &Path, src: &Path, rate: u64, any_rate: bool) -> Result<Self> {
        let mut file = song_file(root)?;
        let before = hash(src)?;
        std::io::copy(&mut fs::File::open(src)?, &mut file)?;
        file.as_file().sync_all()?;
        ensure!(
            before == hash(file.path())? && before == hash(src)?,
            "Audio file changed during import"
        );
        if any_rate && is_aiff_header(file.path())? {
            let (wav, frames, src_rate) = decode_aiff_to_wav(root, file.path())?;
            drop(file);
            let pin = hash(wav.path())?;
            return Ok(Self {
                name: String::new(),
                frames,
                rate: src_rate,
                file: Some(wav),
                pin,
            });
        }
        Self::check(file, before, rate, any_rate)
    }

    /// Name the sound as FL Studio's project folders keep samples:
    /// `Samples/<title>.wav`, numbered after `_` only when another sound has
    /// that name in the song or in `folders`, the first of which holds the
    /// song. A sound the song already holds keeps its one copy, and this
    /// copy goes.
    pub(crate) fn named(mut self, files: &Value, folders: &[&Path], title: &str) -> Self {
        let pins = files.as_object();
        let held = pins.into_iter().flatten().find(|(name, pin)| {
            pin.as_str() == Some(self.pin.as_str())
                && folders
                    .first()
                    .is_some_and(|song| song.join(name.as_str()).is_file())
        });
        if let Some((name, _)) = held {
            self.name = name.clone();
            self.file = None;
            return self;
        }
        // Windows and macOS don't tell Kick.wav from kick.wav.
        let taken = |name: &str| {
            pins.into_iter()
                .flatten()
                .any(|(pinned, _)| pinned.eq_ignore_ascii_case(name))
                || folders
                    .iter()
                    .any(|folder| folder.join(name).symlink_metadata().is_ok())
        };
        self.name = (1..)
            .map(|n| match n {
                1 => format!("Samples/{title}.wav"),
                n => format!("Samples/{title}_{n}.wav"),
            })
            .find(|name| !taken(name))
            .unwrap();
        self
    }
    fn check(
        file: tempfile::NamedTempFile,
        pin: String,
        rate: u64,
        any_rate: bool,
    ) -> Result<Self> {
        let mut wave = philoop_engine::Wave::open(file.path())?;
        ensure!(
            (1..=2).contains(&wave.channels)
                && wave.frames > 0
                && (1..=384_000).contains(&wave.rate),
            "Choose a mono or stereo WAV"
        );
        if wave.rate as u64 != rate {
            ensure!(any_rate, "Choose a mono or stereo WAV at {rate} Hz");
        }
        for i in (0..wave.frames).step_by(65536) {
            ensure!(
                wave.read(i, (i + 65536).min(wave.frames))?
                    .iter()
                    .all(|s| s.is_finite()),
                "Non-finite sample"
            );
        }
        Ok(Self {
            name: String::new(),
            frames: wave.frames as u64,
            rate: wave.rate as u32,
            file: Some(file),
            pin,
        })
    }
}

fn is_aiff_header(path: &Path) -> Result<bool> {
    let mut f = fs::File::open(path)?;
    let mut h = [0u8; 12];
    if f.read_exact(&mut h).is_err() {
        return Ok(false);
    }
    Ok(&h[..4] == b"FORM" && (&h[8..12] == b"AIFF" || &h[8..12] == b"AIFC"))
}

/// Decode an IEEE 754 80-bit extended-precision float (big-endian, as used in
/// AIFF `COMM` chunks) into a positive sample rate in Hz.
fn decode_ieee80_rate(b: &[u8]) -> Result<u32> {
    ensure!(
        b.len() >= 10 && (b[0] & 0x80) == 0,
        "Invalid AIFF sample rate"
    );
    let exp = u16::from_be_bytes([b[0] & 0x7f, b[1]]) as i32;
    let mantissa = u64::from_be_bytes(b[2..10].try_into()?);
    ensure!(
        exp != 0 && exp != 0x7fff && mantissa != 0,
        "Invalid AIFF sample rate"
    );
    let rate = (mantissa as f64) * 2.0_f64.powi(exp - 16383 - 63);
    ensure!(
        rate.is_finite() && (1.0..=384_000.0).contains(&rate),
        "Unsupported AIFF sample rate"
    );
    Ok(rate.round() as u32)
}

/// Losslessly decode an uncompressed AIFF / AIFF-C file (mono or stereo,
/// PCM 8/16/24/32 big-endian or `sowt` little-endian, or IEEE float `fl32`/`fl64`)
/// into a native-rate WAV file in `root`, without resampling.
fn decode_aiff_to_wav(root: &Path, path: &Path) -> Result<(tempfile::NamedTempFile, u64, u32)> {
    use std::io::{BufReader, BufWriter, Seek, SeekFrom};
    let mut f = BufReader::new(fs::File::open(path)?);
    let file_len = f.get_ref().metadata()?.len();
    let mut h = [0u8; 12];
    f.read_exact(&mut h)?;
    let aifc = &h[8..12] == b"AIFC";
    ensure!(
        &h[..4] == b"FORM" && (&h[8..12] == b"AIFF" || aifc),
        "Expected AIFF"
    );
    let end = 8 + u32::from_be_bytes(h[4..8].try_into()?) as u64;
    ensure!(end <= file_len, "Truncated AIFF");

    let mut pos = 12u64;
    let mut comm: Option<(usize, usize, usize, u32, [u8; 4])> = None;
    let mut ssnd: Option<(u64, u64)> = None;
    while pos + 8 <= end {
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut h[..8])?;
        let cid: [u8; 4] = h[..4].try_into()?;
        let size = u32::from_be_bytes(h[4..8].try_into()?) as u64;
        pos += 8;
        ensure!(pos + size <= end, "Truncated AIFF chunk");
        match &cid {
            b"COMM" => {
                ensure!(size >= 18, "Incomplete AIFF COMM chunk");
                let mut buf = vec![0u8; size.min(22) as usize];
                f.read_exact(&mut buf)?;
                let channels = u16::from_be_bytes([buf[0], buf[1]]) as usize;
                let frames = u32::from_be_bytes(buf[2..6].try_into()?) as usize;
                let bits = u16::from_be_bytes([buf[6], buf[7]]) as usize;
                let rate = decode_ieee80_rate(&buf[8..18])?;
                let comp = if aifc && buf.len() >= 22 {
                    buf[18..22].try_into()?
                } else {
                    *b"NONE"
                };
                comm = Some((channels, frames, bits, rate, comp));
            }
            b"SSND" => {
                ensure!(size >= 8, "Incomplete AIFF SSND chunk");
                let mut hdr = [0u8; 8];
                f.read_exact(&mut hdr)?;
                let offset = u32::from_be_bytes(hdr[0..4].try_into()?) as u64;
                ensure!(8 + offset <= size, "Invalid AIFF SSND offset");
                ssnd = Some((pos + 8 + offset, size - 8 - offset));
            }
            _ => {}
        }
        if comm.is_some() && ssnd.is_some() {
            break;
        }
        pos += size + (size % 2);
    }
    let (channels, frames, bits, rate, comp) = comm.context("Missing AIFF COMM chunk")?;
    let (data_offset, data_bytes) = ssnd.context("Missing AIFF SSND chunk")?;
    ensure!(
        (1..=2).contains(&channels) && frames > 0 && (1..=384_000).contains(&rate),
        "Choose a mono or stereo WAV or AIFF"
    );
    #[derive(Clone, Copy)]
    enum Enc {
        BeInt(usize),
        LeInt(usize),
        BeF32,
        BeF64,
    }
    let enc = match (&comp, bits) {
        (b"NONE" | b"twos", 8 | 16 | 24 | 32) => Enc::BeInt(bits / 8),
        (b"sowt", 8 | 16 | 24 | 32) => Enc::LeInt(bits / 8),
        (b"fl32" | b"FL32", 32) => Enc::BeF32,
        (b"fl64" | b"FL64", 64) => Enc::BeF64,
        _ => bail!("Unsupported AIFF encoding"),
    };
    let bps = match enc {
        Enc::BeInt(n) | Enc::LeInt(n) => n,
        Enc::BeF32 => 4,
        Enc::BeF64 => 8,
    };
    let needed = (frames as u64)
        .checked_mul(channels as u64)
        .and_then(|n| n.checked_mul(bps as u64))
        .context("AIFF sample data too large")?;
    ensure!(needed <= data_bytes, "Truncated AIFF sample data");

    let (wav_bits, wav_fmt) = match enc {
        Enc::BeInt(1 | 2) | Enc::LeInt(1 | 2) => (16, hound::SampleFormat::Int),
        Enc::BeInt(3) | Enc::LeInt(3) => (24, hound::SampleFormat::Int),
        Enc::BeInt(4) | Enc::LeInt(4) => (32, hound::SampleFormat::Int),
        Enc::BeF32 | Enc::BeF64 => (32, hound::SampleFormat::Float),
        _ => unreachable!(),
    };
    let out_bytes = (frames as u128) * (channels as u128) * (wav_bits as u128 / 8);
    ensure!(
        out_bytes <= (u32::MAX as u128) - 1024,
        "AIFF exceeds the 4 GiB RIFF WAV limit"
    );

    let mut out = song_file(root)?;
    let spec = hound::WavSpec {
        channels: channels as u16,
        sample_rate: rate,
        bits_per_sample: wav_bits,
        sample_format: wav_fmt,
    };
    f.seek(SeekFrom::Start(data_offset))?;
    let total_samples = frames * channels;
    let chunk_samples = 32_768usize;
    let mut buf = vec![0u8; chunk_samples * bps];
    {
        let mut writer = hound::WavWriter::new(BufWriter::new(out.as_file_mut()), spec)?;
        let mut remaining = total_samples;
        while remaining > 0 {
            let take = remaining.min(chunk_samples);
            let slice = &mut buf[..take * bps];
            f.read_exact(slice)?;
            match enc {
                Enc::BeInt(1) | Enc::LeInt(1) => {
                    for &b in slice.iter() {
                        writer.write_sample((b as i8 as i16) << 8)?;
                    }
                }
                Enc::BeInt(2) => {
                    for &c in slice.as_chunks::<2>().0 {
                        writer.write_sample(i16::from_be_bytes(c))?;
                    }
                }
                Enc::LeInt(2) => {
                    for &c in slice.as_chunks::<2>().0 {
                        writer.write_sample(i16::from_le_bytes(c))?;
                    }
                }
                Enc::BeInt(3) => {
                    for &c in slice.as_chunks::<3>().0 {
                        writer.write_sample(i32::from_be_bytes([c[0], c[1], c[2], 0]) >> 8)?;
                    }
                }
                Enc::LeInt(3) => {
                    for &c in slice.as_chunks::<3>().0 {
                        writer.write_sample(i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8)?;
                    }
                }
                Enc::BeInt(4) => {
                    for &c in slice.as_chunks::<4>().0 {
                        writer.write_sample(i32::from_be_bytes(c))?;
                    }
                }
                Enc::LeInt(4) => {
                    for &c in slice.as_chunks::<4>().0 {
                        writer.write_sample(i32::from_le_bytes(c))?;
                    }
                }
                Enc::BeF32 => {
                    for &c in slice.as_chunks::<4>().0 {
                        let v = f32::from_be_bytes(c);
                        ensure!(v.is_finite(), "Non-finite sample");
                        writer.write_sample(v)?;
                    }
                }
                Enc::BeF64 => {
                    for &c in slice.as_chunks::<8>().0 {
                        let v = f64::from_be_bytes(c) as f32;
                        ensure!(v.is_finite(), "Non-finite sample");
                        writer.write_sample(v)?;
                    }
                }
                _ => unreachable!(),
            }
            remaining -= take;
        }
        writer.finalize()?;
    }
    out.as_file().sync_all()?;
    Ok((out, frames as u64, rate))
}

/// The first free take name for a sample.
fn take_name(score: &Value, title: &str) -> String {
    (1..)
        .map(|n| match n {
            1 => title.to_owned(),
            _ => format!("{title} {n}"),
        })
        .find(|name| score["takes"].get(name).is_none())
        .unwrap()
}

/// The fields that name an instrument track's instrument.
const INSTRUMENT_FIELDS: [&str; 7] = [
    "file",
    "pact_source",
    "pact_file",
    "pact_ui",
    "pact_theme",
    "params",
    "state",
];

/// The instrument a request names for an instrument track: a Sampler on a
/// WAV or AIFF, a PACT instrument, or an empty Sampler. It holds the file it
/// brings into the song's folder until the edit that plays it is saved, and
/// the copy goes when the edit fails.
struct Sound {
    instrument: Instrument,
    /// The name a new track takes: the file's, the plugin's, or "Sampler".
    name: String,
    /// The Sampler's take, which comes in the same edit.
    take: Option<Value>,
    /// The copy beside the song (none when the song already holds it), its
    /// name there and its pin.
    file: Option<(Option<tempfile::NamedTempFile>, String, String)>,
    /// A PACT instrument's manifest, which the reply carries.
    manifest: Option<Value>,
}

impl Sound {
    /// Save `edits` with this instrument's file pinned. Like every Playlist
    /// edit it checks that the mix builds. A PACT instrument is also checked
    /// by rendering the song, as `render` asks for a song with a custom
    /// voice.
    fn commit(
        self,
        path: &Path,
        edits: Result<Vec<Value>>,
        run: impl Fn(Value) -> Result<Value>,
        render: bool,
    ) -> Result<Value> {
        let all: Vec<Value> = self.take.into_iter().chain(edits?).collect();
        let playable = self.manifest.is_some() && render;
        let mut result = match self.file {
            Some((copy, name, pin)) => finish_import(path, &name, &pin, copy, || {
                run(json!({"op":"edit","edits":all,"files":{name.clone():pin},"playable":playable}))
            })?,
            None => run(json!({"op":"edit","edits":all}))?,
        };
        if let Some(manifest) = self.manifest {
            result["manifest"] = manifest;
        }
        Ok(result)
    }
}

/// Save `edits` with a staged PACT bundle pinned, checking that the mix
/// builds (and with `render`, for a song with a custom voice, that the song
/// renders), and report what the edit made.
fn staged_commit(
    path: &Path,
    staged: crate::pact::StagedBundle,
    edits: Vec<Value>,
    run: impl Fn(Value) -> Result<Value>,
    id: &str,
    render: bool,
) -> Result<Value> {
    let manifest = serde_json::to_value(&staged.bundle.manifest)?;
    let (rel, pin) = (staged.rel_path, staged.pin);
    let mut result = finish_import(path, &rel, &pin, staged.copy, || {
        run(json!({"op":"edit","edits":edits,"files":{rel.clone():pin},"playable":render}))
    })?;
    result["id"] = json!(id);
    result["manifest"] = manifest;
    Ok(result)
}

impl Desk {
    /// The instrument `file` or `pact_source`/`pact_file` names, or an
    /// empty Sampler.
    fn sound(&self, view: &Value, cmd: &Value, root: &Path, rate: u64) -> Result<Sound> {
        let score = &view["score"];
        let file = opt::<PathBuf>(cmd, "file")?;
        let pact_source = opt::<String>(cmd, "pact_source")?;
        let pact_file = opt::<PathBuf>(cmd, "pact_file")?;
        if pact_source.is_some() || pact_file.is_some() {
            ensure!(
                file.is_none(),
                "Provide either file (Sampler) or pact_source/pact_file"
            );
            let staged = crate::pact::stage_bundle(
                root,
                &view["files"],
                &self.folders(root),
                pact_source.as_deref(),
                pact_file.as_deref(),
                cmd.get("pact_ui"),
                cmd.get("pact_theme"),
            )?;
            crate::pact::ensure_instrument(&staged.bundle)?;
            let spec = crate::pact::node_spec(
                &staged.rel_path,
                &staged.bundle,
                cmd.get("params"),
                cmd.get("state"),
            )?;
            return Ok(Sound {
                instrument: Instrument::Declaration(spec),
                name: staged.bundle.manifest.name.clone(),
                take: None,
                manifest: Some(serde_json::to_value(&staged.bundle.manifest)?),
                file: Some((staged.copy, staged.rel_path, staged.pin)),
            });
        }
        if let Some(src) = file {
            let title = src
                .file_stem()
                .context("Missing filename")?
                .to_string_lossy()
                .into_owned();
            let import = Import::copy(root, &src, rate, true)?.named(
                &view["files"],
                &self.folders(root),
                &title,
            );
            let take = take_name(score, &title);
            let instrument = Instrument::Sampler {
                take: Some(take.clone()),
                frames: import.frames,
                rate: (import.rate as u64 != rate).then_some(import.rate),
            };
            return Ok(Sound {
                instrument,
                name: title,
                take: Some(json!({"path":["takes",take],"value":import.name})),
                manifest: None,
                file: Some((import.file, import.name, import.pin)),
            });
        }
        // FL Studio's empty Sampler.
        Ok(Sound {
            instrument: Instrument::empty_sampler(),
            name: "Sampler".into(),
            take: None,
            manifest: None,
            file: None,
        })
    }

    /// A PACT effect `pact_source` or `pact_file` brings in, staged beside
    /// the song, with its declaration. None for a built-in kind.
    fn pact_effect(
        &self,
        view: &Value,
        cmd: &Value,
        root: &Path,
    ) -> Result<Option<(crate::pact::StagedBundle, Value)>> {
        let source = opt::<String>(cmd, "pact_source")?;
        let file = opt::<PathBuf>(cmd, "pact_file")?;
        if source.is_none() && file.is_none() {
            return Ok(None);
        }
        let staged = crate::pact::stage_bundle(
            root,
            &view["files"],
            &self.folders(root),
            source.as_deref(),
            file.as_deref(),
            cmd.get("pact_ui"),
            cmd.get("pact_theme"),
        )?;
        crate::pact::ensure_effect(&staged.bundle)?;
        let spec = crate::pact::node_spec(
            &staged.rel_path,
            &staged.bundle,
            cmd.get("params"),
            cmd.get("state"),
        )?;
        Ok(Some((staged, spec)))
    }

    /// A built-in effect fits the signal entering `slot` on `track`. Every
    /// Playlist track sums in stereo (mono clips play dual mono), so built-in
    /// effects are stereo unless an earlier active effect narrows the chain to
    /// one channel.
    fn stereo_at(
        &self,
        view: &Value,
        list: &Playlist,
        track: &str,
        slot: Option<usize>,
        root: &Path,
    ) -> Result<bool> {
        let score = &view["score"];
        if !score["tracks"][track].is_object() {
            return Ok(true);
        }
        let slots = playlist::resolve_slots(score, &list.bypassed, &list.fx, track);
        let target = slot.unwrap_or_else(|| {
            slots
                .iter()
                .position(Option::is_none)
                .unwrap_or(playlist::FX_SLOTS)
        });
        let fx_width = |n: &Value| match n["op"].as_str() {
            Some("patch") => n["graph"]["outputs"].as_array().map_or(0, Vec::len),
            Some("native") => n["capabilities"]["channels"].as_u64().unwrap_or(0) as usize,
            Some("pact") => 2,
            _ => 0,
        };
        if let Some(prev) = slots[..target.min(playlist::FX_SLOTS)]
            .iter()
            .flatten()
            .filter(|(_, enabled, _)| *enabled)
            .map(|(id, _, _)| &score["effects"][id])
            .rfind(|fx| fx["op"] != "mix")
        {
            return Ok(fx_width(prev) != 1);
        }
        if score.get("playlist").is_some() {
            return Ok(true);
        }
        let nodes = &view["project"]["nodes"];
        let source = &nodes[format!("score/source/{track}")];
        let sample_channels = |file: &str| {
            root.join(file)
                .canonicalize()
                .ok()
                .filter(|p| p.starts_with(root))
                .and_then(|p| philoop_engine::Wave::open(&p).ok())
                .map_or(2, |w| w.channels)
        };
        let width = source["inputs"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, id)| {
                let id = id.as_str().unwrap_or_default();
                let n = &nodes[id];
                if n["op"] == "mix" {
                    2
                } else if n["op"] == "sample" {
                    n["files"]["audio"].as_str().map_or(0, sample_channels)
                } else {
                    fx_width(n)
                }
            })
            .max()
            .unwrap_or(2);
        Ok(width != 1)
    }

    pub(super) fn arrangement(&self, view: &Value, cmd: &Value, actor: &str) -> Result<Value> {
        let path = self.path()?;
        let token = field(view, "token")?;
        let score = &view["score"];
        let op = field(cmd, "op")?;
        let run = |mut request: Value| {
            request["actor"] = json!(actor);
            request["expected"] = json!(token);
            if request["op"] == "edit" {
                request["prepare"] = json!(true);
            }
            music::project(path, request)
        };
        // An action that changes nothing saves nothing.
        let unchanged = || {
            let mut same = view.clone();
            same["changed"] = json!(false);
            same["edit_token"] = Value::Null;
            Ok(same)
        };
        let rate = view["rate"].as_u64().context("rate")?;
        ensure!(score.get("playlist").is_some(), "Expected a Playlist");
        if PLANNED.contains(&op) {
            let clock = music::Clock::new(rate.try_into()?, u64::MAX, score)?;
            let plan = ArrangementEdit::plan(score, &clock, cmd)?;
            if plan.edits.is_empty() {
                return unchanged();
            }
            let mut result = run(json!({"op":"edit","edits":plan.edits,"playable":plan.playable}))?;
            if let Some(id) = plan.id {
                result["id"] = json!(id);
            }
            return Ok(result);
        }
        let list = || Playlist::read(score);
        let root = path.parent().context("Missing song folder")?;
        // A new effect's ID, from its kind or the plugin's name.
        let fx_id = |list: &Playlist, name: &str| {
            key(name, "effect", |k| {
                score["effects"].get(k).is_some() || list.fx.contains_key(k)
            })
        };
        match op {
            "reverse_edit" => {
                let target = field(cmd, "target")?;
                let proposal = run(json!({"op":"preview_revert","target":target}))?;
                run(json!({"op":"revert","target":target,"checked":proposal["digest"]}))
            }
            // A track at `at` or the end of the Playlist, at 0 dB and
            // centred, into Master or `output`, as the ADD menu makes one.
            "add_track" => {
                let list = list()?;
                let named = opt::<String>(cmd, "name")?;
                let id = opt::<String>(cmd, "id")?;
                let at = opt::<usize>(cmd, "at")?;
                let output = opt::<String>(cmd, "output")?;
                let add = |name: &str, track: NewTrack| {
                    list.add_track_edits(score, id.as_deref(), name, track, at, output.as_deref())
                };
                let (track, base) = match field(cmd, "kind")? {
                    "instrument" => {
                        let sound = self.sound(view, cmd, root, rate)?;
                        let name = named.unwrap_or_else(|| sound.name.clone());
                        let added = add(&name, NewTrack::Instrument(sound.instrument.clone()));
                        let id = added.as_ref().ok().map(|(id, _)| id.clone());
                        let mut result =
                            sound.commit(path, added.map(|(_, e)| e), run, custom_voice(score))?;
                        result["id"] = json!(id);
                        return Ok(result);
                    }
                    "audio" => (NewTrack::Audio, "Audio"),
                    "bus" => (NewTrack::Bus, "Bus"),
                    _ => bail!("Choose an instrument, audio or bus track"),
                };
                ensure!(
                    INSTRUMENT_FIELDS.iter().all(|k| cmd.get(*k).is_none()),
                    "Instruments go on instrument tracks. Import a recording onto an audio track."
                );
                let name = named.unwrap_or_else(|| playlist::numbered_name(score, base));
                let (id, edits) = add(&name, track)?;
                let mut result = run(json!({"op":"edit","edits":edits}))?;
                result["id"] = json!(id);
                Ok(result)
            }
            // Replace an instrument track's instrument, as a drop on its
            // header does. Its clips, mixer and effects stay.
            "instrument" => {
                let list = list()?;
                let track = track_arg(cmd, "track")?;
                let sound = self.sound(view, cmd, root, rate)?;
                let edits = list.instrument_edits(score, track, sound.instrument.clone());
                if edits.as_ref().is_ok_and(Vec::is_empty) {
                    return unchanged();
                }
                sound.commit(path, edits, run, custom_voice(score))
            }
            // Put a WAV or AIFF into a Sampler track at its native sample
            // rate. Its notes play it from C5.
            "load_sample" => {
                let list = list()?;
                let track = track_arg(cmd, "track")?;
                ensure!(list.samplers.contains_key(track), "Choose a Sampler track");
                let src = PathBuf::from(field(cmd, "file")?);
                let title = src
                    .file_stem()
                    .context("Missing filename")?
                    .to_string_lossy()
                    .into_owned();
                let import = Import::copy(root, &src, rate, true)?.named(
                    &view["files"],
                    &self.folders(root),
                    &title,
                );
                let take = take_name(score, &title);
                let mut edits = vec![json!({"path":["takes",take],"value":import.name})];
                let sample_rate = (import.rate as u64 != rate).then_some(import.rate);
                edits.extend(list.sample_edits(track, &take, import.frames, sample_rate)?);
                if list.samplers[track].normalize {
                    let wav_path = import
                        .file
                        .as_ref()
                        .map(|f| f.path().to_path_buf())
                        .unwrap_or_else(|| root.join(&import.name));
                    let gain = wav_peak(&wav_path)?;
                    edits.retain(|e| {
                        e["path"] != json!(["playlist", "samplers", track, "normalize_gain"])
                    });
                    if list.samplers[track].normalize_gain != gain {
                        let mut e = json!({"path":["playlist","samplers",track,"normalize_gain"]});
                        if gain != 1.0 {
                            e["value"] = json!(gain);
                        }
                        edits.push(e);
                    }
                }
                let (file, pin) = (import.name.clone(), import.pin.clone());
                finish_import(path, &file, &pin, import.file, || {
                    run(json!({"op":"edit","edits":edits,"files":{file.clone():pin}}))
                })
            }
            // A Sampler's trim, pitch, reverse, normalize, swap and polarity.
            "sampler" => {
                let list = list()?;
                let track = track_arg(cmd, "track")?;
                let old = list.samplers.get(track).context("Choose a Sampler track")?;
                let mut next = old.clone();
                if let Some(start) = opt::<u64>(cmd, "start")? {
                    next.start = start;
                }
                if let Some(length) = opt_nullable::<u64>(cmd, "length")? {
                    next.length = length;
                }
                if let Some(cents) = opt::<i32>(cmd, "pitch_cents")? {
                    ensure!(
                        (-4800..=4800).contains(&cents),
                        "Pitch offset must be between -4800 and 4800 cents"
                    );
                    next.pitch_cents = cents;
                }
                if let Some(range) = opt::<u8>(cmd, "pitch_range")? {
                    ensure!(
                        (1..=48).contains(&range),
                        "Pitch range must be between 1 and 48 semitones"
                    );
                    next.pitch_range = range;
                }
                if let Some(reverse) = opt::<bool>(cmd, "reverse")? {
                    next.reverse = reverse;
                }
                if let Some(swap) = opt::<bool>(cmd, "swap_stereo")? {
                    next.swap_stereo = swap;
                }
                if let Some(inv) = opt::<bool>(cmd, "invert_phase")? {
                    next.invert_phase = inv;
                }
                if let Some(norm) = opt::<bool>(cmd, "normalize")? {
                    next.normalize = norm;
                    if norm {
                        if let Some(take) = &next.take {
                            if let Some(rel) = score["takes"][take].as_str() {
                                let p = root.join(rel).canonicalize()?;
                                ensure!(p.starts_with(root), "Sample escapes workspace");
                                next.normalize_gain = wav_peak(&p)?;
                            }
                        }
                    }
                }
                let edits = list.sampler_edits(track, &next)?;
                if edits.is_empty() {
                    return unchanged();
                }
                run(json!({"op":"edit","edits":edits,"playable":false}))
            }
            // A built-in or PACT effect in an exact fixed slot (1..=25) or
            // the next free slot of a track or Master.
            "add_effect" => {
                let list = list()?;
                let track = playlist::master_key(track_arg(cmd, "track")?);
                ensure!(
                    track == "backing" || playlist::track_row(score, track).is_ok(),
                    "Unknown track {track}"
                );
                let slot = opt::<usize>(cmd, "slot")?
                    .map(|s| {
                        ensure!((1..=SLOTS).contains(&s), "Choose a slot from 1 to {SLOTS}");
                        Ok(s - 1)
                    })
                    .transpose()?;
                if let Some((staged, spec)) = self.pact_effect(view, cmd, root)? {
                    let id = fx_id(&list, &staged.bundle.manifest.name);
                    let (_, edits) = list.place_effect_edits(score, track, &id, spec, slot)?;
                    return staged_commit(path, staged, edits, run, &id, custom_voice(score));
                }
                let kind = field(cmd, "kind")?;
                let patch = effect(kind, self.stereo_at(view, &list, track, slot, root)?)?;
                let id = fx_id(&list, kind);
                let (_, edits) = list.place_effect_edits(score, track, &id, patch, slot)?;
                let mut result =
                    run(json!({"op":"edit","edits":edits,"playable":custom_voice(score)}))?;
                result["id"] = json!(id);
                Ok(result)
            }
            // Replace an effect in fixed slot 1..=25 in one undoable gesture.
            "replace_effect" => {
                let list = list()?;
                let track = playlist::master_key(track_arg(cmd, "track")?);
                ensure!(
                    track == "backing" || playlist::track_row(score, track).is_ok(),
                    "Unknown track {track}"
                );
                let slot = slot(cmd, "slot")?;
                if let Some((staged, spec)) = self.pact_effect(view, cmd, root)? {
                    let id = fx_id(&list, &staged.bundle.manifest.name);
                    let edits = list.replace_effect_edits(score, track, slot, &id, spec)?;
                    return staged_commit(path, staged, edits, run, &id, custom_voice(score));
                }
                let kind = field(cmd, "kind")?;
                let patch = effect(kind, self.stereo_at(view, &list, track, Some(slot), root)?)?;
                let id = fx_id(&list, kind);
                let edits = list.replace_effect_edits(score, track, slot, &id, patch)?;
                let mut result =
                    run(json!({"op":"edit","edits":edits,"playable":custom_voice(score)}))?;
                result["id"] = json!(id);
                Ok(result)
            }
            // A PACT instrument's (by its track) or effect's parameters,
            // state, tools and agent view.
            "plugin_set" => {
                let edits = crate::pact::set_edits(root, view, cmd)?;
                if edits.is_empty() {
                    return unchanged();
                }
                run(json!({"op":"edit","edits":edits,"playable":custom_voice(score)}))
            }
            "plugin_tool" => {
                let (reply, next_state, edits) = crate::pact::tool_edits(root, view, cmd)?;
                let mut result =
                    run(json!({"op":"edit","edits":edits,"playable":custom_voice(score)}))?;
                result["reply"] = reply;
                result["state"] = next_state;
                Ok(result)
            }
            "plugin_view" => {
                let edits = crate::pact::view_edits(root, view, cmd)?;
                if edits.is_empty() {
                    return unchanged();
                }
                run(json!({"op":"edit","edits":edits,"playable":false}))
            }
            _ => bail!("Unknown arrangement operation"),
        }
    }
}

/// A recording as an audio clip, the way a drop on the Playlist makes one:
/// on audio track `track`, or on a new audio track named after the file at
/// the end of the Playlist. The take and the clip are named after the file.
/// Returns the clip's ID, its track's ID and the edits.
pub(crate) fn audio_clip(
    score: &Value,
    track: Option<&str>,
    title: &str,
    file: &str,
    span: [u64; 2],
) -> Result<(String, String, Vec<Value>)> {
    let list = Playlist::read(score)?;
    let take = take_name(score, title);
    let id = key(title, "clip", |k| score["clips"].get(k).is_some());
    let (track, added) = match track {
        Some(track) => (track.to_owned(), vec![]),
        None => list.add_track_edits(score, None, title, NewTrack::Audio, None, None)?,
    };
    // The clip goes on the track the same edit makes.
    let next = music::project_edits(score, &added)?;
    let mut edits = vec![json!({"path":["takes",take],"value":file})];
    edits.extend(added);
    edits.extend(list.audio_clip_edits(&next, &id, &track, &take, json!(span))?);
    Ok((id, track, edits))
}

#[test]
fn new_ids_come_from_names_and_skip_taken_ones() {
    assert_eq!(key("Kick Drum", "track", |_| false), "kick-drum");
    assert_eq!(key("Pocket #2", "clip", |_| false), "pocket-2");
    assert_eq!(key("Pocket #2", "clip", |k| k == "pocket-2"), "pocket-2-2");
    assert_eq!(key("  ", "clip", |_| false), "clip");
    assert_eq!(key("gain", "effect", |k| k == "gain"), "gain-2");
}

#[test]
fn built_in_effects_fit_the_strip() -> Result<()> {
    for (kind, control) in [("gain", "Gain"), ("lowpass", "Brightness")] {
        let stereo = effect(kind, true)?;
        assert_eq!(stereo["graph"]["outputs"].as_array().unwrap().len(), 2);
        assert!(stereo["graph"]["nodes"][control]["op"] == "control");
        let mono = effect(kind, false)?;
        assert_eq!(mono["graph"]["outputs"], json!([format!("{kind}_left")]));
    }
    assert!(effect("reverb", true).is_err());
    Ok(())
}

#[test]
fn every_playlist_operation_is_planned_or_filed_once_with_its_fields() {
    for op in PLANNED.iter().chain(FILED) {
        let twice = PLANNED.contains(op) && FILED.contains(op);
        assert!(!twice, "{op}");
    }
    for op in PLANNED.iter().chain(FILED) {
        let free = matches!(*op, "edit_patch" | "arrange" | "tempo" | "reverse_edit");
        assert_eq!(fields(op).is_some(), !free, "{op}");
    }
    // An instrument track takes exactly the instrument fields.
    for k in INSTRUMENT_FIELDS {
        assert!(fields("add_track").unwrap().contains(&k), "{k}");
        assert!(fields("instrument").unwrap().contains(&k), "{k}");
    }
}

#[test]
fn the_empty_song_is_one_sampler_track() -> Result<()> {
    let mut score = json!({"tempo":[[0,140]],"tracks":{}});
    empty(&mut score)?;
    assert_eq!(
        score["tracks"],
        json!({"sampler":{"kind":"instrument","name":"Sampler","position":0}})
    );
    assert_eq!(
        score["playlist"],
        json!({"samplers":{"sampler":{}},"patterns":{},"placements":{},"markers":{}})
    );
    Ok(())
}
