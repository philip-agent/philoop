//! File-only authoring operations shared by the desktop, CLI and MCP. They
//! follow FL Studio's model: channels in the Channel rack play the notes of
//! patterns, pattern clips place patterns on Playlist tracks and each
//! channel plays through a mixer insert or Master. Each gesture is one edit
//! and one Undo.
use super::*;
use music::playlist::{
    self, Channel, ChannelChange, NewChannel, Note, Pattern, Placement, Playlist, Sampler, BAR,
    STEP,
};
use std::collections::BTreeMap;

/// Philoop's built-in instruments, the voices of the song's pinned
/// Starter.rs, by name.
pub(crate) const VOICES: [(&str, &str); 4] = [
    ("Glass Keys", "Keys"),
    ("Velvet Pad", "Pad"),
    ("Sub Bass", "Bass"),
    ("Ripple Arp", "Pluck"),
];
/// Philoop's synthetic one-shots, which Samplers play.
pub(crate) const HITS: [&str; 3] = ["Kick", "Snare", "Hat"];
/// FL Studio 2026's mixer has 25 fixed effect slots on each insert (10 shown at once).
pub(crate) const SLOTS: usize = playlist::FX_SLOTS;
/// The built-in effects an insert can add.
pub(crate) const EFFECTS: [&str; 2] = ["gain", "lowpass"];

/// The synthetic one-shots at 48 kHz. One seeded sequence makes all three,
/// so each sounds the same wherever it is made.
fn one_shots() -> [(&'static str, Vec<[f32; 2]>); 3] {
    let mut seed = 11u32;
    [("Kick", 19_200), ("Snare", 12_000), ("Hat", 4_800)].map(|(name, length)| {
        let mut previous = 0.;
        let mut samples = Vec::with_capacity(length);
        for i in 0..length {
            let t = i as f64 / 48_000.;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed as f64 / u32::MAX as f64) * 2. - 1.;
            let tone = |cycles: f64| (cycles * std::f64::consts::TAU).sin();
            let x = match name {
                "Kick" => 0.79 * tone(48. * t + 3.2 * (1. - (-48. * t).exp())) * (-15. * t).exp(),
                "Snare" => (0.37 * noise + 0.24 * tone(186. * t)) * (-26. * t).exp(),
                _ => 0.13 * (noise - previous) * (-65. * t).exp(),
            };
            previous = noise;
            samples.push([x as f32; 2]);
        }
        (name, samples)
    })
}

/// A one-shot as a WAV file, with its length in frames.
pub(crate) fn one_shot(name: &str) -> Result<(Vec<u8>, u64)> {
    let (_, samples) = one_shots()
        .into_iter()
        .find(|(hit, _)| *hit == name)
        .context("Choose Kick, Snare or Hat")?;
    Ok((listen::wav(48_000, &samples, false)?, samples.len() as u64))
}

/// The first free ID for a name: its letters and digits in lower case,
/// words joined by hyphens, then "-2", "-3" and so on.
pub(crate) fn key(name: &str, fallback: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(80);
    let slug = match slug.trim_end_matches('-') {
        "" => fallback,
        s => s,
    };
    (1..)
        .map(|n| match n {
            1 => slug.to_owned(),
            _ => format!("{slug}-{n}"),
        })
        .find(|id| !taken(id))
        .unwrap()
}

/// Whether an ID is taken by a channel, its instrument or its Sampler.
fn channel_taken(list: &Playlist, score: &Value, id: &str) -> bool {
    list.channels.contains_key(id)
        || list.samplers.contains_key(id)
        || list.panels.contains_key(id)
        || score["instruments"].get(id).is_some()
}

/// Whether an ID is taken by a pattern or a pattern clip.
fn pattern_taken(list: &Playlist, id: &str) -> bool {
    list.patterns.contains_key(id) || list.placements.contains_key(id)
}

/// FL Studio's empty project: one empty Sampler named "Sampler" playing
/// into Master and an empty "Pattern 1", with nothing on the Playlist.
pub(crate) fn empty(score: &mut Value) -> Result<()> {
    let mut list = Playlist::default();
    list.channels
        .insert("sampler".into(), Channel::new("Sampler", 0));
    list.samplers.insert(
        "sampler".into(),
        Sampler {
            track: "backing".into(),
            take: None,
            frames: 0,
            ..Default::default()
        },
    );
    let name = list.next_pattern_name();
    list.patterns.insert(
        key(&name, "pattern", |_| false),
        Pattern {
            name,
            events: BTreeMap::new(),
            ..Default::default()
        },
    );
    score["playlist"] = serde_json::to_value(list)?;
    Ok(())
}

/// After Hours in FL Studio's model. The Kick, Snare and Hat Samplers play
/// the synthetic one-shots, and Glass Keys, Velvet Pad, Sub Bass and Ripple
/// Arp are the Starter voices. Each channel has an insert named after it,
/// at today's mix, and Glass Keys keeps its Colour lowpass. Pocket and Glass
/// play on Playlist tracks 1 and 2 for eight bars. Returns the samples it
/// wrote into the media folder.
pub(crate) fn after_hours(
    dir: &Path,
    media: &str,
    score: &mut Value,
    beat: impl Fn(f64) -> Result<u64>,
) -> Result<Vec<String>> {
    let mut list = Playlist::default();
    let mut files = vec![];
    let mut pocket = Pattern {
        name: "Pocket".into(),
        events: BTreeMap::new(),
        ..Default::default()
    };
    for (i, (name, samples)) in one_shots().into_iter().enumerate() {
        let file = format!("{name}.wav");
        let mut wav = song_file(dir)?;
        wav.write_all(&listen::wav(48_000, &samples, false)?)?;
        wav.as_file().sync_all()?;
        wav.persist_noclobber(dir.join(&file))?;
        files.push(file.clone());
        let id = name.to_lowercase();
        let insert = (i + 1).to_string();
        score["takes"][name] = json!(format!("{media}/{file}"));
        score["tracks"][&insert] = json!({"name":name,"gain":0.76});
        list.samplers.insert(
            id.clone(),
            Sampler {
                track: insert,
                take: Some(name.into()),
                frames: samples.len() as u64,
                ..Default::default()
            },
        );
        list.channels
            .insert(id.clone(), Channel::new(name, i as u64));
        // Today's kit steps, each drum on its own channel at C5.
        let steps: &[u64] = match name {
            "Kick" => &[0, 6, 10],
            "Snare" => &[4, 12],
            _ => &[0, 2, 4, 6, 8, 10, 12, 14],
        };
        for &step in steps {
            let velocity = match name {
                "Hat" if step % 4 == 0 => 69,
                "Hat" => 90,
                _ => 105,
            };
            pocket.events.insert(
                format!("{id}-{step}"),
                Note {
                    channel: id.clone(),
                    tick: step * STEP,
                    duration: STEP,
                    pitch: playlist::ROOT,
                    velocity,
                    pan: 0,
                    ..Default::default()
                },
            );
        }
    }
    for (i, ((name, voice), (gain, pan))) in VOICES
        .into_iter()
        .zip([(0.9, 0.), (0.72, -0.12), (0.84, 0.), (0.8, 0.18)])
        .enumerate()
    {
        let id = voice.to_lowercase();
        let insert = (i + 4).to_string();
        score["instruments"][&id] = json!({"op":"native","source":format!("{media}/Starter.rs"),
            "params":{"voice":voice,"delay":beat(0.75)?}});
        score["tracks"][&insert] = json!({"name":name,"instruments":[id],"gain":gain,"pan":pan});
        list.channels.insert(id, Channel::new(name, i as u64 + 3));
    }
    score["tracks"]["4"]["effects"] = json!(["colour"]);
    score["effects"]["colour"] = json!({"op":"patch","graph":{"nodes":{
        "left":{"op":"input","channel":0}, "right":{"op":"input","channel":1},
        "Brightness":{"op":"control","value":3600.0},
        "warm_l":{"op":"lowpass","input":"left","hz":"Brightness"},
        "warm_r":{"op":"lowpass","input":"right","hz":"Brightness"}
    },"outputs":["warm_l","warm_r"]}});
    // Today's chord on Glass Keys, strummed, with a short answer.
    let mut glass = Pattern {
        name: "Glass".into(),
        events: BTreeMap::new(),
        ..Default::default()
    };
    for (i, pitch) in [53, 60, 64, 69, 67].into_iter().enumerate() {
        glass.events.insert(
            format!("key{i}"),
            Note {
                channel: "keys".into(),
                tick: if i == 4 { 12 * STEP } else { i as u64 * 14 },
                duration: if i == 4 { 2 * STEP } else { 9 * STEP },
                pitch,
                velocity: 75,
                pan: 0,
                ..Default::default()
            },
        );
    }
    list.patterns.insert("pocket".into(), pocket);
    list.patterns.insert("glass".into(), glass);
    for bar in 0..8 {
        for (track, id) in [(1, "pocket"), (2, "glass")] {
            list.placements.insert(
                format!("{id}.{}", bar + 1),
                Placement {
                    pattern: id.into(),
                    tick: bar * BAR,
                    track,
                    ..Default::default()
                },
            );
        }
    }
    list.markers.insert("Opening".into(), 0);
    list.markers.insert("Turn".into(), 4 * BAR);
    score["playlist"] = serde_json::to_value(list)?;
    Ok(files)
}

/// Lower one editor action into score paths while the original time units,
/// routing order and stable IDs are still available.
pub struct ArrangementEdit {
    pub edits: Vec<Value>,
    pub playable: bool,
    /// The ID of what the action made: a pattern, pattern clip or effect.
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

/// A mixer insert: "master" or an insert number from 1 to 500, written as
/// text or as a number. Returns its score track.
pub(crate) fn insert_arg(v: &Value) -> Result<String> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    playlist::insert_key(&text)
}

/// A Playlist track number from 1 to 500, written as a number or as text.
pub(crate) fn track_arg(v: &Value) -> Result<u16> {
    let n = match v {
        Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
        Value::String(s) => playlist::track_number(s),
        _ => None,
    };
    n.filter(|n| (1..=playlist::TRACKS).contains(n))
        .with_context(|| format!("Choose a Playlist track from 1 to {}", playlist::TRACKS))
}

/// The effects on an insert, in order.
fn chain(score: &Value, insert: &str) -> Result<Vec<String>> {
    Ok(score["tracks"][insert]
        .get("effects")
        .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
        .transpose()?
        .unwrap_or_default())
}

/// A built-in effect for an insert with one or two channels. "gain" is a
/// gain stage and "lowpass" the Colour filter of After Hours.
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

    pub fn plan(score: &Value, clock: &music::Clock, cmd: &Value) -> Result<Self> {
        let list = || Playlist::read(score);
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
            "route_effect" => {
                // An insert by number or "master", or a track by its key.
                let track = match cmd.get("track").or_else(|| cmd.get("insert")) {
                    Some(Value::String(key)) if score["tracks"].get(key).is_some() => key.clone(),
                    Some(insert) => insert_arg(insert)?,
                    None => bail!("Missing track"),
                };
                let track = track.as_str();
                if let Some(slot) = opt::<usize>(cmd, "slot")? {
                    ensure!(
                        (1..=SLOTS).contains(&slot),
                        "Choose a slot from 1 to {SLOTS}"
                    );
                    let edits = list()?.toggle_effect_slot_edits(
                        score,
                        track,
                        slot - 1,
                        opt::<bool>(cmd, "connected")?,
                    )?;
                    return Ok(Self::edit(edits, true));
                }
                let id = field(cmd, "effect")?;
                ensure!(
                    score["tracks"].get(track).is_some() && score["effects"].get(id).is_some(),
                    "Select a valid track and insert"
                );
                let edits = list()?.route_effect(
                    track,
                    &chain(score, track)?,
                    id,
                    cmd["connected"].as_bool().context("Specify connected")?,
                )?;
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
                let check = !mixer
                    && !meter
                    && (custom_voice(score)
                        || changes
                            .iter()
                            .any(|e| !matches!(e["path"][0].as_str(), Some("playlist" | "clips"))));
                Ok(Self::edit(changes, check))
            }
            // Like FL Studio, a new tempo keeps everything on its bar.
            // Pattern clips and markers count ticks and follow by
            // themselves. Audio clips sit at frames, so each moves to its
            // beat at the new tempo in the same edit. Audio keeps its length
            // in frames, as FL Studio leaves audio unstretched. A later
            // tempo change in the map keeps its own BPM and beat.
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
                Ok(Self::edit(edits, custom_voice(score)))
            }
            // A channel's knobs, light, cut groups and target insert, as one edit.
            "channel" => {
                let list = list()?;
                let id = field(cmd, "channel")?;
                let change = ChannelChange {
                    name: opt(cmd, "name")?,
                    volume: opt(cmd, "volume")?,
                    pan: opt(cmd, "pan")?,
                    mute: opt(cmd, "mute")?,
                    solo: opt(cmd, "solo")?,
                    locked: opt(cmd, "locked")?,
                    color: opt_nullable(cmd, "color")?,
                    cut_self: opt_nullable(cmd, "cut_self")?,
                    cut_by: opt_nullable(cmd, "cut_by")?,
                    swing_mix: opt(cmd, "swing_mix")?,
                    group: opt_nullable(cmd, "group")?,
                };
                let mut edits = list.channel_edits(id, &change)?;
                let routed = match cmd.get("insert") {
                    Some(insert) => {
                        let to = insert_arg(insert)?;
                        list.route_edits(score, id, &to)?
                    }
                    None => vec![],
                };
                let playable = !routed.is_empty() && custom_voice(score);
                edits.extend(routed);
                Ok(Self::edit(edits, playable))
            }
            "delete_channel" => Ok(Self::edit(
                list()?.delete_channel_edits(score, field(cmd, "channel")?)?,
                custom_voice(score),
            )),
            "clone_channel" => {
                let list = list()?;
                let channel = field(cmd, "channel")?;
                let orig = list.channels.get(channel).context("Unknown channel")?;
                let id = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => key(&list.clone_channel_name(&orig.name), "channel", |k| {
                        channel_taken(&list, score, k)
                    }),
                };
                Ok(Self {
                    edits: list.clone_channel_edits(score, channel, &id)?,
                    playable: custom_voice(score),
                    id: Some(id),
                })
            }
            "reorder_channels" => {
                let list = list()?;
                let channels: Vec<String> =
                    serde_json::from_value(cmd["channels"].clone()).context("Expected channels")?;
                Ok(Self::edit(list.reorder_channels_edits(&channels)?, false))
            }
            "solo_channel" => {
                let list = list()?;
                let targets: std::collections::BTreeSet<String> =
                    if let Some(many) = opt::<Vec<String>>(cmd, "channels")? {
                        many.into_iter().collect()
                    } else {
                        std::collections::BTreeSet::from([field(cmd, "channel")?.to_owned()])
                    };
                Ok(Self::edit(list.solo_channel_edits(&targets)?, false))
            }
            "add_filter_group" => Ok(Self::edit(
                list()?.add_filter_group_edits(field(cmd, "name")?)?,
                false,
            )),
            "rename_filter_group" => Ok(Self::edit(
                list()?.rename_filter_group_edits(field(cmd, "from")?, field(cmd, "to")?)?,
                false,
            )),
            "delete_filter_group" => Ok(Self::edit(
                list()?.delete_filter_group_edits(field(cmd, "name")?)?,
                false,
            )),
            "group_channels" => {
                let list = list()?;
                let channels: Vec<String> =
                    serde_json::from_value(cmd["channels"].clone()).context("Expected channels")?;
                let group = opt::<String>(cmd, "group")?;
                Ok(Self::edit(
                    list.group_channels_edits(&channels, group.as_deref())?,
                    false,
                ))
            }
            "new_pattern" => {
                let list = list()?;
                let name = opt::<String>(cmd, "name")?;
                let shown = name.clone().unwrap_or_else(|| list.next_pattern_name());
                let id = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => key(&shown, "pattern", |k| pattern_taken(&list, k)),
                };
                Ok(Self {
                    edits: list.new_pattern_edits(&id, name.as_deref())?,
                    playable: false,
                    id: Some(id),
                })
            }
            "rename_pattern" => Ok(Self::edit(
                list()?.rename_pattern_edits(field(cmd, "pattern")?, field(cmd, "name")?)?,
                false,
            )),
            "pattern" => {
                let list = list()?;
                let id = field(cmd, "pattern")?;
                let p = list.patterns.get(id).context("Unknown pattern")?;
                let mut edits = vec![];
                if let Some(name) = opt::<String>(cmd, "name")? {
                    edits.extend(list.rename_pattern_edits(id, &name)?);
                }
                if let Some(color) = opt_nullable::<String>(cmd, "color")? {
                    if let Some(hex) = &color {
                        ensure!(playlist::valid_color(hex), "Color must be #RRGGBB");
                    }
                    if p.color != color {
                        let mut e = json!({"path":["playlist","patterns",id,"color"]});
                        if let Some(hex) = color {
                            e["value"] = json!(hex);
                        }
                        edits.push(e);
                    }
                }
                if let Some(steps) = opt_nullable::<u64>(cmd, "length_steps")? {
                    if let Some(n) = steps {
                        ensure!(
                            (1..=playlist::MAX_PATTERN_STEPS).contains(&n),
                            "Pattern length must be between 1 and {} steps",
                            playlist::MAX_PATTERN_STEPS
                        );
                    }
                    if p.length_steps != steps {
                        let mut e = json!({"path":["playlist","patterns",id,"length_steps"]});
                        if let Some(n) = steps {
                            e["value"] = json!(n);
                        }
                        edits.push(e);
                    }
                }
                Ok(Self::edit(edits, false))
            }
            "split_pattern" => {
                let list = list()?;
                let pattern = field(cmd, "pattern")?;
                let mut taken: std::collections::BTreeSet<String> = list
                    .patterns
                    .keys()
                    .chain(list.placements.keys())
                    .cloned()
                    .collect();
                let mut seq = 0usize;
                let (created, edits) = list.split_pattern_edits(score, pattern, |prefix| loop {
                    seq += 1;
                    let candidate = format!("{pattern}-{prefix}-{seq}");
                    if taken.insert(candidate.clone()) {
                        return candidate;
                    }
                })?;
                Ok(Self {
                    edits,
                    playable: custom_voice(score),
                    id: created.into_iter().next(),
                })
            }
            // FL Studio's Clone: a copy of the pattern, placed nowhere yet.
            "clone_pattern" => {
                let list = list()?;
                let pattern = field(cmd, "pattern")?;
                let original = list.patterns.get(pattern).context("Unknown pattern")?;
                let id = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => key(&list.clone_name(&original.name), "pattern", |k| {
                        pattern_taken(&list, k)
                    }),
                };
                Ok(Self {
                    edits: list.clone_pattern_edits(pattern, &id)?,
                    playable: false,
                    id: Some(id),
                })
            }
            "delete_pattern" => Ok(Self::edit(
                list()?.delete_edits(field(cmd, "pattern")?)?,
                custom_voice(score),
            )),
            // Draw, move, resize and erase notes of a pattern as one edit.
            // Every clip of the pattern plays them.
            "notes" => {
                let set: BTreeMap<String, Note> = opt(cmd, "set")?.unwrap_or_default();
                let remove: Vec<String> = opt(cmd, "remove")?.unwrap_or_default();
                ensure!(
                    !set.is_empty() || !remove.is_empty(),
                    "Supply notes to set or remove"
                );
                Ok(Self::edit(
                    list()?.note_edits(field(cmd, "pattern")?, &set, &remove)?,
                    custom_voice(score),
                ))
            }
            "place" => {
                let list = list()?;
                let pattern = field(cmd, "pattern")?;
                let track = track_arg(cmd.get("track").context("Missing track")?)?;
                let tick = cmd["tick"].as_u64().context("Expected a tick")?;
                let id = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => {
                        // Room for the number within an ID's 96 bytes.
                        let mut end = pattern.len().min(80);
                        while !pattern.is_char_boundary(end) {
                            end -= 1;
                        }
                        let base = &pattern[..end];
                        (1..)
                            .map(|n| format!("{base}.{n}"))
                            .find(|k| !pattern_taken(&list, k))
                            .unwrap()
                    }
                };
                Ok(Self {
                    edits: list.place_edits(&id, pattern, track, tick)?,
                    playable: custom_voice(score),
                    id: Some(id),
                })
            }
            "move_clip" => {
                let tick = opt::<u64>(cmd, "tick")?;
                let track = cmd.get("track").map(track_arg).transpose()?;
                ensure!(
                    tick.is_some() || track.is_some(),
                    "Supply a tick, a track or both"
                );
                Ok(Self::edit(
                    list()?.move_edits(field(cmd, "placement")?, tick, track)?,
                    custom_voice(score),
                ))
            }
            "delete_clip" => Ok(Self::edit(
                list()?.delete_clip_edits(field(cmd, "placement")?)?,
                custom_voice(score),
            )),
            "trim_clip" => {
                let list = list()?;
                let placement = field(cmd, "placement")?;
                let old = list
                    .placements
                    .get(placement)
                    .context("Unknown pattern clip")?;
                let tick = opt::<u64>(cmd, "tick")?.unwrap_or(old.tick);
                let offset = opt::<u64>(cmd, "offset")?.unwrap_or(old.offset);
                let length = match opt_nullable::<u64>(cmd, "length")? {
                    Some(v) => v,
                    None => old.length,
                };
                Ok(Self::edit(
                    list.trim_clip_edits(placement, tick, offset, length)?,
                    custom_voice(score),
                ))
            }
            "slice_clip" => {
                let list = list()?;
                let placement = field(cmd, "placement")?;
                let tick = cmd["tick"].as_u64().context("Expected a tick")?;
                let bar = music::Meter::read(score)?.bar();
                let right_id = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => {
                        let base = &list
                            .placements
                            .get(placement)
                            .context("Unknown pattern clip")?
                            .pattern;
                        (1..)
                            .map(|n| format!("{base}.{n}"))
                            .find(|k| !pattern_taken(&list, k))
                            .unwrap()
                    }
                };
                Ok(Self {
                    edits: list.slice_clip_edits(placement, bar, tick, &right_id)?,
                    playable: custom_voice(score),
                    id: Some(right_id),
                })
            }
            "mute_clip" => {
                let list = list()?;
                let placement = field(cmd, "placement")?;
                let mute = cmd["mute"].as_bool().context("Specify mute")?;
                Ok(Self::edit(
                    list.mute_clip_edits(placement, mute)?,
                    custom_voice(score),
                ))
            }
            "slip_clip" => {
                let list = list()?;
                let placement = field(cmd, "placement")?;
                let delta = cmd["delta"].as_i64().context("Expected delta ticks")?;
                let bar = music::Meter::read(score)?.bar();
                Ok(Self::edit(
                    list.slip_clip_edits(placement, bar, delta)?,
                    custom_voice(score),
                ))
            }
            "group_clips" => {
                let list = list()?;
                let placements = opt::<Vec<String>>(cmd, "placements")?.unwrap_or_default();
                let audio = opt::<Vec<String>>(cmd, "audio")?.unwrap_or_default();
                ensure!(
                    !placements.is_empty() || !audio.is_empty(),
                    "Choose clips to group or ungroup"
                );
                let group = opt_nullable::<String>(cmd, "group")?.unwrap_or(None);
                if let Some(g) = &group {
                    ensure!(!g.trim().is_empty(), "Group name cannot be empty");
                }
                let mut edits = vec![];
                for id in placements {
                    let pl = list.placements.get(&id).context("Unknown pattern clip")?;
                    if pl.group != group {
                        let mut e = json!({"path":["playlist","placements",id,"group"]});
                        if let Some(g) = &group {
                            e["value"] = json!(g);
                        }
                        edits.push(e);
                    }
                }
                for id in audio {
                    let clip = score["clips"].get(&id).context("Unknown audio clip")?;
                    let old = clip.get("group").and_then(Value::as_str).map(str::to_owned);
                    if old != group {
                        let mut e = json!({"path":["clips",id,"group"]});
                        if let Some(g) = &group {
                            e["value"] = json!(g);
                        }
                        edits.push(e);
                    }
                }
                Ok(Self::edit(edits, false))
            }
            "merge_clips" => {
                let list = list()?;
                let placements: Vec<String> = serde_json::from_value(cmd["placements"].clone())
                    .context("Expected placements")?;
                let bar = music::Meter::read(score)?.bar();
                let first_pat = placements
                    .first()
                    .and_then(|id| list.placements.get(id))
                    .and_then(|pl| list.patterns.get(&pl.pattern))
                    .context("Unknown pattern clip")?;
                let pid = match opt::<String>(cmd, "pattern_id")? {
                    Some(id) => id,
                    None => key(&list.clone_name(&first_pat.name), "pattern", |k| {
                        pattern_taken(&list, k)
                    }),
                };
                let cid = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => (1..)
                        .map(|n| format!("{pid}.{n}"))
                        .find(|k| !pattern_taken(&list, k) && k != &pid)
                        .unwrap(),
                };
                Ok(Self {
                    edits: list.merge_patterns_edits(&placements, bar, &pid, &cid)?,
                    playable: custom_voice(score),
                    id: Some(cid),
                })
            }
            "track" => {
                let list = list()?;
                let n = track_arg(cmd.get("track").context("Missing track")?)?;
                let k = n.to_string();
                let old = list.tracks.get(&k).cloned().unwrap_or_default();
                let mut next = old.clone();
                if let Some(name) = opt_nullable::<String>(cmd, "name")? {
                    if let Some(s) = &name {
                        ensure!(!s.trim().is_empty(), "A track needs a name");
                    }
                    next.name = name;
                }
                if let Some(mute) = opt::<bool>(cmd, "mute")? {
                    next.mute = mute;
                }
                if let Some(locked) = opt::<bool>(cmd, "locked")? {
                    next.locked = locked;
                }
                if let Some(color) = opt_nullable::<String>(cmd, "color")? {
                    if let Some(hex) = &color {
                        ensure!(playlist::valid_color(hex), "Color must be #RRGGBB");
                    }
                    next.color = color;
                }
                if let Some(lock) = opt_nullable::<String>(cmd, "lock_to_content")? {
                    if let Some(pid) = &lock {
                        ensure!(list.patterns.contains_key(pid), "Unknown pattern {pid}");
                    }
                    next.lock_to_content = lock;
                }
                let edits = if next == old {
                    vec![]
                } else if next == playlist::Track::default() {
                    vec![json!({"path":["playlist","tracks",k]})]
                } else {
                    vec![json!({"path":["playlist","tracks",k],"value":next})]
                };
                Ok(Self::edit(edits, false))
            }
            "solo_track" => {
                let list = list()?;
                let n = track_arg(cmd.get("track").context("Missing track")?)?;
                Ok(Self::edit(list.solo_track_edits(score, n)?, false))
            }
            "reorder_tracks" => {
                let map: BTreeMap<u16, u16> =
                    if let Some(m) = opt::<BTreeMap<u16, u16>>(cmd, "map")? {
                        m
                    } else {
                        let from = track_arg(cmd.get("from").context("Missing from")?)?;
                        let to = track_arg(cmd.get("to").context("Missing to")?)?;
                        let mut m = BTreeMap::new();
                        if from < to {
                            for n in (from + 1)..=to {
                                m.insert(n, n - 1);
                            }
                            m.insert(from, to);
                        } else if from > to {
                            for n in to..from {
                                m.insert(n, n + 1);
                            }
                            m.insert(from, to);
                        }
                        m
                    };
                Ok(Self::edit(
                    playlist::remap_playlist_tracks_edits(score, &map)?,
                    false,
                ))
            }
            // FL Studio's Make unique: the clip gets its own copy of its
            // pattern, so its notes can change alone.
            "make_unique" => {
                let list = list()?;
                let placement = field(cmd, "placement")?;
                let pattern = list
                    .placements
                    .get(placement)
                    .and_then(|p| list.patterns.get(&p.pattern))
                    .context("Unknown pattern clip")?;
                let id = match opt::<String>(cmd, "id")? {
                    Some(id) => id,
                    None => key(&list.clone_name(&pattern.name), "pattern", |k| {
                        pattern_taken(&list, k)
                    }),
                };
                Ok(Self {
                    edits: list.make_unique_edits(placement, &id)?,
                    playable: false,
                    id: Some(id),
                })
            }
            // A mixer insert's name, fader, pan, DSP toggles and layout flags.
            // An insert that has never changed is created.
            "insert" => {
                let key = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                if opt::<bool>(cmd, "reset")? == Some(true) {
                    let list = list()?;
                    let mut edits = vec![];
                    let row = &score["tracks"][&key];
                    let mut dropped_fx = std::collections::BTreeSet::new();
                    for id in row["effects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        dropped_fx.insert(id.to_owned());
                    }
                    let mut bypassed = list.bypassed.clone();
                    bypassed.retain(|fx, (t, _)| {
                        if t == &key {
                            dropped_fx.insert(fx.clone());
                            false
                        } else {
                            true
                        }
                    });
                    let mut fx_meta = list.fx.clone();
                    for fx in &dropped_fx {
                        fx_meta.remove(fx);
                        edits.push(json!({"path":["effects",fx]}));
                    }
                    if bypassed != list.bypassed {
                        let mut e = json!({"path":["playlist","bypassed"]});
                        if !bypassed.is_empty() {
                            e["value"] = json!(bypassed);
                        }
                        edits.push(e);
                    }
                    if fx_meta != list.fx {
                        let mut e = json!({"path":["playlist","fx"]});
                        if !fx_meta.is_empty() {
                            e["value"] = json!(fx_meta);
                        }
                        edits.push(e);
                    }
                    let mut clean = serde_json::Map::new();
                    if let Some(inst) = row.get("instruments") {
                        clean.insert("instruments".into(), inst.clone());
                    }
                    if row.is_object() {
                        edits.push(json!({"path":["tracks",key],"value":Value::Object(clean)}));
                    }
                    return Ok(Self::edit(edits, !dropped_fx.is_empty()));
                }
                let mut fields = serde_json::Map::new();
                let mut removes = vec![];
                if let Some(name) = opt_nullable::<String>(cmd, "name")? {
                    match name {
                        Some(n) => {
                            ensure!(!n.trim().is_empty(), "An insert needs a name");
                            fields.insert("name".into(), json!(n));
                        }
                        None => removes.push("name"),
                    }
                }
                if let Some(gain) = opt::<f64>(cmd, "gain")? {
                    ensure!(gain.is_finite() && gain >= 0., "Choose a gain of 0 or more");
                    fields.insert("gain".into(), json!(gain));
                }
                if let Some(pan) = opt::<f64>(cmd, "pan")? {
                    ensure!(
                        pan.is_finite() && pan.abs() <= 1.,
                        "Choose a pan from -1 to 1"
                    );
                    fields.insert("pan".into(), json!(pan));
                }
                if let Some(sep) = opt::<f64>(cmd, "stereo_sep")? {
                    ensure!(
                        sep.is_finite() && sep.abs() <= 1.,
                        "Choose a stereo separation from -1 to 1"
                    );
                    fields.insert("stereo_sep".into(), json!(sep));
                }
                if let Some(delay) = opt::<u32>(cmd, "delay_samples")? {
                    ensure!(
                        delay <= playlist::MAX_DELAY_SAMPLES,
                        "Delay cannot exceed {} samples",
                        playlist::MAX_DELAY_SAMPLES
                    );
                    fields.insert("delay_samples".into(), json!(delay));
                }
                if let Some(dock) = opt::<playlist::Dock>(cmd, "dock")? {
                    fields.insert("dock".into(), json!(dock));
                }
                if let Some(color) = opt_nullable::<String>(cmd, "color")? {
                    match color {
                        Some(hex) => {
                            ensure!(playlist::valid_color(&hex), "Color must be #RRGGBB");
                            fields.insert("color".into(), json!(hex));
                        }
                        None => removes.push("color"),
                    }
                }
                if let Some(eq) = opt::<[playlist::EqBand; 3]>(cmd, "eq")? {
                    fields.insert("eq".into(), json!(eq));
                }
                for flag in [
                    "mute",
                    "solo",
                    "locked",
                    "separator",
                    "fx_enabled",
                    "swap_stereo",
                    "invert_phase",
                ] {
                    if let Some(on) = opt::<bool>(cmd, flag)? {
                        fields.insert(flag.into(), json!(on));
                    }
                }
                ensure!(
                    !fields.is_empty() || !removes.is_empty(),
                    "Supply at least one insert field to change"
                );
                let row = &score["tracks"][&key];
                let mut edits: Vec<Value> = if row.is_object() {
                    let mut e: Vec<Value> = fields
                        .into_iter()
                        .filter(|(field, value)| row.get(field) != Some(value))
                        .map(|(field, value)| json!({"path":["tracks",key,field],"value":value}))
                        .collect();
                    for rem in removes {
                        if row.get(rem).is_some() {
                            e.push(json!({"path":["tracks",key,rem]}));
                        }
                    }
                    e
                } else if !fields.is_empty() {
                    vec![json!({"path":["tracks",key],"value":fields})]
                } else {
                    vec![]
                };
                if let Ok(n) = key.parse::<u16>() {
                    let list = list()?;
                    if n > list.inserts {
                        edits.push(json!({"path":["playlist","inserts"],"value":n}));
                    }
                }
                Ok(Self::edit(edits, false))
            }
            "solo_insert" => {
                let list = list()?;
                let owners: std::collections::BTreeSet<String> =
                    if let Some(many) = cmd.get("inserts").and_then(Value::as_array) {
                        many.iter()
                            .map(insert_arg)
                            .collect::<Result<std::collections::BTreeSet<_>>>()?
                    } else {
                        std::collections::BTreeSet::from([insert_arg(
                            cmd.get("insert").context("Missing insert")?,
                        )?])
                    };
                let alt = opt::<bool>(cmd, "alt")?.unwrap_or(false);
                Ok(Self::edit(
                    playlist::solo_insert_edits(
                        score,
                        &list.solo_inserts,
                        &list.solo_insert_owners,
                        &owners,
                        alt,
                    )?,
                    false,
                ))
            }
            "route_insert" => {
                let src = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                let mode = field(cmd, "mode")?;
                let mut edits = vec![];
                if mode == "unroute_incoming" {
                    if let Some(tracks) = score["tracks"].as_object() {
                        for (other, _) in tracks {
                            if other == "backing" || other == &src {
                                continue;
                            }
                            let mut sends = playlist::insert_sends(score, other);
                            if sends.remove(&src).is_some() {
                                edits.push(json!({"path":["tracks",other,"sends"],"value":sends}));
                            }
                        }
                    }
                    return Ok(Self::edit(edits, false));
                }
                ensure!(src != "backing", "Master cannot send to other inserts");
                if mode == "reset" {
                    if score["tracks"][&src].get("sends").is_some() {
                        edits.push(json!({"path":["tracks",src,"sends"]}));
                    }
                    return Ok(Self::edit(edits, false));
                }
                let dst = insert_arg(cmd.get("target").context("Missing target")?)?;
                let gain = opt::<f64>(cmd, "gain")?.unwrap_or(1.0);
                ensure!(
                    gain.is_finite() && gain >= 0.0,
                    "Send gain must be non-negative"
                );
                let mut sends = playlist::insert_sends(score, &src);
                match mode {
                    "send" => {
                        ensure!(
                            !playlist::would_cycle(score, &src, &dst),
                            "Routing {src} to {dst} would create a cycle"
                        );
                        sends.insert(dst.clone(), gain);
                    }
                    "only" => {
                        ensure!(
                            !playlist::would_cycle(score, &src, &dst),
                            "Routing {src} to {dst} would create a cycle"
                        );
                        sends.clear();
                        sends.insert(dst.clone(), gain);
                    }
                    "sidechain" => {
                        ensure!(
                            !playlist::would_cycle(score, &src, &dst),
                            "Routing {src} to {dst} would create a cycle"
                        );
                        sends.insert(dst.clone(), 0.0);
                    }
                    "sidechain_only" => {
                        ensure!(
                            !playlist::would_cycle(score, &src, &dst),
                            "Routing {src} to {dst} would create a cycle"
                        );
                        sends.clear();
                        sends.insert(dst.clone(), 0.0);
                    }
                    "remove" => {
                        sends.remove(&dst);
                    }
                    _ => bail!(
                        "Choose mode send, only, sidechain, sidechain_only, remove, reset or unroute_incoming"
                    ),
                }
                if dst != "backing" && !score["tracks"][&dst].is_object() {
                    edits.push(json!({"path":["tracks",dst],"value":{}}));
                }
                let default_sends = sends.len() == 1 && sends.get("backing").copied() == Some(1.0);
                if !score["tracks"][&src].is_object() {
                    if !default_sends {
                        edits.push(json!({"path":["tracks",src],"value":{"sends":sends}}));
                    }
                } else if default_sends {
                    if score["tracks"][&src].get("sends").is_some() {
                        edits.push(json!({"path":["tracks",src,"sends"]}));
                    }
                } else {
                    edits.push(json!({"path":["tracks",src,"sends"],"value":sends}));
                }
                Ok(Self::edit(edits, false))
            }
            "insert_eq" => {
                let key = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                let row = &score["tracks"][&key];
                if opt::<bool>(cmd, "reset")? == Some(true) {
                    let edits = if row.get("eq").is_some() {
                        vec![json!({"path":["tracks",key,"eq"]})]
                    } else {
                        vec![]
                    };
                    return Ok(Self::edit(edits, false));
                }
                let mut bands = if let Some(all) = opt::<[playlist::EqBand; 3]>(cmd, "eq")? {
                    all
                } else {
                    let mut b = playlist::track_eq(row)?;
                    let idx = cmd["band"]
                        .as_u64()
                        .filter(|&i| i < 3)
                        .context("Choose EQ band 0, 1 or 2")?
                        as usize;
                    if let Some(db) = opt::<f64>(cmd, "db")? {
                        b[idx].db = db;
                    }
                    if let Some(hz) = opt::<f64>(cmd, "hz")? {
                        b[idx].hz = hz;
                    }
                    if let Some(width) = opt::<f64>(cmd, "width")? {
                        b[idx].width = width;
                    }
                    b
                };
                for b in &mut bands {
                    ensure!(
                        b.db.is_finite()
                            && b.db.abs() <= playlist::EQ_MAX_DB
                            && b.hz.is_finite()
                            && (playlist::EQ_MIN_HZ..=playlist::EQ_MAX_HZ).contains(&b.hz)
                            && b.width.is_finite()
                            && (0.0..=1.0).contains(&b.width),
                        "EQ parameter out of range"
                    );
                }
                let edits = if row.is_object() {
                    if bands == playlist::EqBand::defaults() {
                        if row.get("eq").is_some() {
                            vec![json!({"path":["tracks",key,"eq"]})]
                        } else {
                            vec![]
                        }
                    } else {
                        vec![json!({"path":["tracks",key,"eq"],"value":bands})]
                    }
                } else if bands != playlist::EqBand::defaults() {
                    vec![json!({"path":["tracks",key],"value":{"eq":bands}})]
                } else {
                    vec![]
                };
                Ok(Self::edit(edits, false))
            }
            "insert_mixer_tracks" => {
                let list = list()?;
                let at = cmd["at"].as_u64().context("Expected position at")? as u16;
                let add = opt::<u16>(cmd, "count")?.unwrap_or(1);
                Ok(Self::edit(
                    playlist::insert_mixer_tracks_edits(score, list.inserts, at, add)?,
                    false,
                ))
            }
            "delete_mixer_tracks" => {
                let list = list()?;
                let indices: Vec<u16> =
                    serde_json::from_value(cmd["inserts"].clone()).context("Expected inserts")?;
                Ok(Self::edit(
                    playlist::delete_mixer_tracks_edits(score, list.inserts, &indices)?,
                    false,
                ))
            }
            "reorder_inserts" => {
                let list = list()?;
                let indices: Vec<u16> =
                    serde_json::from_value(cmd["inserts"].clone()).context("Expected inserts")?;
                let delta = cmd["delta"].as_i64().context("Expected delta")? as i32;
                Ok(Self::edit(
                    playlist::reorder_inserts_edits(score, list.inserts, &indices, delta)?,
                    false,
                ))
            }
            "trim_inserts" => {
                let list = list()?;
                Ok(Self::edit(
                    playlist::trim_unused_inserts_edits(score, list.inserts)?,
                    false,
                ))
            }
            "set_inserts" => {
                let list = list()?;
                let count = cmd["count"].as_u64().context("Expected count")? as u16;
                ensure!(
                    (1..=playlist::INSERTS as u16).contains(&count),
                    "Insert count must be between 1 and {}",
                    playlist::INSERTS
                );
                let edits = if count == list.inserts {
                    vec![]
                } else if count < list.inserts {
                    let drop: Vec<u16> = ((count + 1)..=list.inserts).collect();
                    playlist::delete_mixer_tracks_edits(score, list.inserts, &drop)?
                } else {
                    let mut e = json!({"path":["playlist","inserts"]});
                    if count != playlist::DEFAULT_INSERTS {
                        e["value"] = json!(count);
                    }
                    vec![e]
                };
                Ok(Self::edit(edits, false))
            }
            "move_effect" => {
                let list = list()?;
                let key = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                let from = cmd["from"]
                    .as_u64()
                    .filter(|&n| (1..=SLOTS as u64).contains(&n))
                    .with_context(|| format!("Choose slot from 1 to {SLOTS}"))?
                    as usize
                    - 1;
                let to = cmd["to"]
                    .as_u64()
                    .filter(|&n| (1..=SLOTS as u64).contains(&n))
                    .with_context(|| format!("Choose slot from 1 to {SLOTS}"))?
                    as usize
                    - 1;
                Ok(Self::edit(
                    list.move_effect_slot_edits(score, &key, from, to)?,
                    true,
                ))
            }
            "effect_mix" => {
                let list = list()?;
                let id = field(cmd, "effect")?;
                ensure!(score["effects"].get(id).is_some(), "Unknown effect {id}");
                let mix = cmd["mix"]
                    .as_f64()
                    .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    .context("Choose an FX mix from 0 to 1")?;
                let mut fx = list.fx.clone();
                if let Some(meta) = fx.get_mut(id) {
                    if meta.mix == mix {
                        return Ok(Self::edit(vec![], false));
                    }
                    meta.mix = mix;
                } else {
                    // Find which track holds this effect so we preserve its resolved slot.
                    let mut slot = 0usize;
                    let mut found = false;
                    for tid in score["tracks"]
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.keys().map(String::as_str))
                        .chain(["backing"])
                    {
                        let slots = playlist::resolve_slots(score, &list.bypassed, &list.fx, tid);
                        if let Some(pos) = slots
                            .iter()
                            .position(|s| s.as_ref().is_some_and(|(eid, _, _)| eid == id))
                        {
                            slot = pos;
                            found = true;
                            break;
                        }
                    }
                    ensure!(found, "Effect {id} is not on any insert");
                    fx.insert(
                        id.to_owned(),
                        playlist::FxMeta {
                            slot: slot as u8,
                            mix,
                        },
                    );
                }
                Ok(Self::edit(
                    vec![json!({"path":["playlist","fx"],"value":fx})],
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
            "remove_effect" => {
                let list = list()?;
                let key = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                let slot = cmd["slot"]
                    .as_u64()
                    .filter(|&n| (1..=SLOTS as u64).contains(&n))
                    .with_context(|| format!("Choose a slot from 1 to {SLOTS}"))?
                    as usize
                    - 1;
                Ok(Self::edit(
                    list.remove_effect_slot_edits(score, &key, slot)?,
                    true,
                ))
            }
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
    "channel",
    "delete_channel",
    "clone_channel",
    "reorder_channels",
    "solo_channel",
    "add_filter_group",
    "rename_filter_group",
    "delete_filter_group",
    "group_channels",
    "new_pattern",
    "rename_pattern",
    "pattern",
    "clone_pattern",
    "delete_pattern",
    "split_pattern",
    "notes",
    "place",
    "move_clip",
    "trim_clip",
    "slice_clip",
    "mute_clip",
    "slip_clip",
    "group_clips",
    "merge_clips",
    "delete_clip",
    "make_unique",
    "track",
    "solo_track",
    "reorder_tracks",
    "insert",
    "solo_insert",
    "route_insert",
    "insert_eq",
    "insert_mixer_tracks",
    "delete_mixer_tracks",
    "reorder_inserts",
    "trim_inserts",
    "set_inserts",
    "move_effect",
    "effect_mix",
    "remove_effect",
    "swing",
    "pan_law",
];

/// The Playlist operations that bring in a file or read the song's files,
/// and reversal. Together with `PLANNED` they are every Playlist edit.
pub const FILED: &[&str] = &[
    "add_channel",
    "load_sample",
    "sampler",
    "add_effect",
    "replace_effect",
    "reverse_edit",
];

/// The fields each FL Studio operation takes, besides op, token and the
/// desktop's direct flag.
pub(crate) fn fields(op: &str) -> Option<&'static [&'static str]> {
    Some(match op {
        "channel" => &[
            "channel",
            "name",
            "volume",
            "pan",
            "mute",
            "solo",
            "locked",
            "color",
            "cut_self",
            "cut_by",
            "swing_mix",
            "group",
            "insert",
        ],
        "delete_channel" => &["channel"],
        "clone_channel" => &["channel", "id"],
        "reorder_channels" => &["channels"],
        "solo_channel" => &["channel", "channels"],
        "add_filter_group" => &["name"],
        "rename_filter_group" => &["from", "to"],
        "delete_filter_group" => &["name"],
        "group_channels" => &["channels", "group"],
        "add_channel" => &["kind", "voice", "name", "file", "id", "at", "group"],
        "load_sample" => &["channel", "file"],
        "sampler" => &[
            "channel",
            "start",
            "length",
            "pitch_cents",
            "pitch_range",
            "reverse",
            "normalize",
            "swap_stereo",
            "invert_phase",
        ],
        "new_pattern" => &["name", "id"],
        "rename_pattern" => &["pattern", "name"],
        "pattern" => &["pattern", "name", "color", "length_steps"],
        "clone_pattern" => &["pattern", "id"],
        "delete_pattern" => &["pattern"],
        "split_pattern" => &["pattern"],
        "notes" => &["pattern", "set", "remove"],
        "place" => &["pattern", "track", "tick", "id"],
        "move_clip" => &["placement", "tick", "track"],
        "trim_clip" => &["placement", "tick", "offset", "length"],
        "slice_clip" => &["placement", "tick", "id"],
        "mute_clip" => &["placement", "mute"],
        "slip_clip" => &["placement", "delta"],
        "group_clips" => &["placements", "audio", "group"],
        "merge_clips" => &["placements", "pattern_id", "id"],
        "delete_clip" => &["placement"],
        "make_unique" => &["placement", "id"],
        "track" => &[
            "track",
            "name",
            "mute",
            "locked",
            "color",
            "lock_to_content",
        ],
        "solo_track" => &["track"],
        "reorder_tracks" => &["from", "to", "map"],
        "insert" => &[
            "insert",
            "name",
            "gain",
            "pan",
            "mute",
            "solo",
            "locked",
            "color",
            "dock",
            "separator",
            "fx_enabled",
            "stereo_sep",
            "swap_stereo",
            "invert_phase",
            "delay_samples",
            "eq",
            "reset",
        ],
        "solo_insert" => &["insert", "inserts", "alt"],
        "route_insert" => &["insert", "mode", "target", "gain"],
        "insert_eq" => &["insert", "band", "db", "hz", "width", "eq", "reset"],
        "insert_mixer_tracks" => &["at", "count"],
        "delete_mixer_tracks" => &["inserts"],
        "reorder_inserts" => &["inserts", "delta"],
        "trim_inserts" => &[],
        "set_inserts" => &["count"],
        "add_effect" => &["insert", "kind", "slot"],
        "replace_effect" => &["insert", "slot", "kind"],
        "move_effect" => &["insert", "from", "to"],
        "effect_mix" => &["effect", "mix"],
        "remove_effect" => &["insert", "slot"],
        "swing" => &["swing"],
        "pan_law" => &["pan_law"],
        _ => return None,
    })
}

/// The song's Starter.rs, which the built-in voices play, and its pin: the
/// one a voice already plays. A song keeps a pin only for a file something
/// plays, so a song without a built-in voice gets a copy of its own in a
/// new media folder, which `written` names. Another song's copy in the same
/// folder could go with that song.
struct Starter {
    source: String,
    pin: String,
    written: Option<PathBuf>,
}

impl Starter {
    fn find(view: &Value, root: &Path) -> Result<Self> {
        let starter = |name: &str| name == "Starter.rs" || name.ends_with("/Starter.rs");
        if let Some((name, pin)) = view["files"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(name, _)| starter(name))
        {
            return Ok(Self {
                source: name.clone(),
                pin: pin.as_str().context("Starter pin")?.to_owned(),
                written: None,
            });
        }
        let media = format!("philoop-{}", Uuid::new_v4().simple());
        let dir = root.join(&media);
        fs::create_dir(&dir)?;
        let written = Self {
            source: format!("{media}/Starter.rs"),
            pin: String::new(),
            written: Some(dir.clone()),
        };
        let copy = || -> Result<String> {
            let mut file = song_file(&dir)?;
            file.write_all(starter::SOURCE.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist_noclobber(dir.join("Starter.rs"))?;
            hash(&dir.join("Starter.rs"))
        };
        match copy() {
            Ok(pin) => Ok(Self { pin, ..written }),
            Err(e) => {
                written.remove();
                Err(e)
            }
        }
    }

    /// Take back a copy the song did not keep.
    fn remove(&self) {
        if let Some(dir) = &self.written {
            let _ = fs::remove_file(dir.join("Starter.rs"));
            let _ = fs::remove_dir(dir);
        }
    }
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

    /// Write generated WAV bytes beside the song.
    fn write(root: &Path, bytes: &[u8], rate: u64, any_rate: bool) -> Result<Self> {
        let mut file = song_file(root)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        let pin = hash(file.path())?;
        Self::check(file, pin, rate, any_rate)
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

impl Desk {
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
            music::project_with_registry(path, request, self.grants.registry())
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
        match op {
            "reverse_edit" => {
                let target = field(cmd, "target")?;
                let proposal = run(json!({"op":"preview_revert","target":target}))?;
                run(json!({"op":"revert","target":target,"checked":proposal["digest"]}))
            }
            // A channel at the end of the Channel rack, playing into Master,
            // as FL Studio's Add menu makes one.
            "add_channel" => {
                let list = list()?;
                let voice = opt::<String>(cmd, "voice")?;
                let file = opt::<PathBuf>(cmd, "file")?;
                let named = opt::<String>(cmd, "name")?;
                let at = opt::<usize>(cmd, "at")?;
                let group = opt::<String>(cmd, "group")?;
                let new_id = |name: &str| -> Result<String> {
                    Ok(match opt::<String>(cmd, "id")? {
                        Some(id) => id,
                        None => key(name, "channel", |k| channel_taken(&list, score, k)),
                    })
                };
                match field(cmd, "kind")? {
                    "instrument" => {
                        ensure!(
                            file.is_none(),
                            "An instrument plays notes. Load a sample into a Sampler instead."
                        );
                        let names = VOICES.map(|(name, _)| name).join(", ");
                        let voice = voice.with_context(|| format!("Choose a voice: {names}"))?;
                        let (_, param) = VOICES
                            .into_iter()
                            .find(|(name, _)| *name == voice)
                            .with_context(|| format!("Choose a voice: {names}"))?;
                        let clock = music::Clock::new(rate.try_into()?, u64::MAX, score)?;
                        // The echo of the voice falls on the dotted eighth.
                        let delay = clock.position(&json!({"beat":"3/4"}))?;
                        let name = named.unwrap_or(voice);
                        let id = new_id(&name)?;
                        let starter = Starter::find(view, root)?;
                        let spec = json!({"op":"native","source":starter.source,
                            "params":{"voice":param,"delay":delay}});
                        // Preparing the song checks that the voice loads.
                        let added = list
                            .add_channel_edits_at_group(
                                score,
                                &id,
                                &name,
                                NewChannel::Instrument(spec),
                                at,
                                group.as_deref(),
                            )
                            .and_then(|edits| {
                                run(json!({"op":"edit","edits":edits,
                                    "files":{(starter.source.clone()):starter.pin}}))
                            });
                        let mut result = added.inspect_err(|_| starter.remove())?;
                        result["id"] = json!(id);
                        Ok(result)
                    }
                    "sampler" => {
                        ensure!(
                            voice.is_none() || file.is_none(),
                            "Choose a built-in sample or a file, not both"
                        );
                        let sample = match (&voice, &file) {
                            (Some(voice), _) => {
                                ensure!(
                                    HITS.contains(&voice.as_str()),
                                    "Choose a Sampler voice: {}",
                                    HITS.join(", ")
                                );
                                let (bytes, _) = one_shot(voice)?;
                                Some((Import::write(root, &bytes, rate, true)?, voice.clone()))
                            }
                            (None, Some(src)) => {
                                let title = src
                                    .file_stem()
                                    .context("Missing filename")?
                                    .to_string_lossy()
                                    .into_owned();
                                Some((Import::copy(root, src, rate, true)?, title))
                            }
                            (None, None) => None,
                        };
                        let Some((import, title)) = sample else {
                            // FL Studio's empty Sampler.
                            let name = named.unwrap_or_else(|| "Sampler".into());
                            let id = new_id(&name)?;
                            let edits = list.add_channel_edits_at_group(
                                score,
                                &id,
                                &name,
                                NewChannel::Sampler {
                                    take: None,
                                    frames: 0,
                                    rate: None,
                                },
                                at,
                                group.as_deref(),
                            )?;
                            let mut result = run(json!({"op":"edit","edits":edits}))?;
                            result["id"] = json!(id);
                            return Ok(result);
                        };
                        let import = import.named(&view["files"], &self.folders(root), &title);
                        let name = named.unwrap_or_else(|| title.clone());
                        let id = new_id(&name)?;
                        let take = take_name(score, &title);
                        let mut edits = vec![json!({"path":["takes",take],"value":import.name})];
                        let sample_rate = (import.rate as u64 != rate).then_some(import.rate);
                        edits.extend(list.add_channel_edits_at_group(
                            score,
                            &id,
                            &name,
                            NewChannel::Sampler {
                                take: Some(take),
                                frames: import.frames,
                                rate: sample_rate,
                            },
                            at,
                            group.as_deref(),
                        )?);
                        let (file, pin) = (import.name.clone(), import.pin.clone());
                        let mut result = finish_import(path, &file, &pin, import.file, || {
                            run(json!({"op":"edit","edits":edits,"files":{file.clone():pin}}))
                        })?;
                        result["id"] = json!(id);
                        Ok(result)
                    }
                    _ => bail!("Choose a sampler or an instrument"),
                }
            }
            // Put a WAV or AIFF into a Sampler at its native sample rate. Its notes play it from C5.
            "load_sample" => {
                let list = list()?;
                let channel = field(cmd, "channel")?;
                ensure!(list.samplers.contains_key(channel), "Choose a Sampler");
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
                edits.extend(list.sample_edits(channel, &take, import.frames, sample_rate)?);
                let (file, pin) = (import.name.clone(), import.pin.clone());
                finish_import(path, &file, &pin, import.file, || {
                    run(json!({"op":"edit","edits":edits,"files":{file.clone():pin}}))
                })
            }
            // Edit Sampler DSP settings (trim, pitch, reverse, normalize, swap, polarity).
            "sampler" => {
                let list = list()?;
                let channel = field(cmd, "channel")?;
                let old = list.samplers.get(channel).context("Choose a Sampler")?;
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
                if next == *old {
                    return unchanged();
                }
                let edits = vec![json!({"path":["playlist","samplers",channel],"value":next})];
                run(json!({"op":"edit","edits":edits,"playable":false}))
            }
            // An effect in an exact fixed slot (1..=25) or the next free slot.
            "add_effect" => {
                let list = list()?;
                let insert = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                let kind = field(cmd, "kind")?;
                let slot = opt::<usize>(cmd, "slot")?
                    .map(|s| {
                        ensure!((1..=SLOTS).contains(&s), "Choose a slot from 1 to {SLOTS}");
                        Ok(s - 1)
                    })
                    .transpose()?;
                // A mono recording alone on an insert makes it mono.
                let stereo = !score["tracks"][&insert].is_object()
                    || music::insert_channels(view, &insert, |file| {
                        root.join(file)
                            .canonicalize()
                            .ok()
                            .filter(|p| p.starts_with(root))
                            .and_then(|p| philoop_engine::Wave::open(&p).ok())
                            .map_or(2, |w| w.channels)
                    })? != 1;
                let patch = effect(kind, stereo)?;
                let id = key(kind, "effect", |k| {
                    score["effects"].get(k).is_some() || list.fx.contains_key(k)
                });
                let (_, mut edits) = list.place_effect_edits(score, &insert, &id, patch, slot)?;
                if let Ok(n) = insert.parse::<u16>() {
                    if n > list.inserts {
                        edits.push(json!({"path":["playlist","inserts"],"value":n}));
                    }
                }
                let mut result = run(json!({"op":"edit","edits":edits,"playable":true}))?;
                result["id"] = json!(id);
                Ok(result)
            }
            // Replace an effect in fixed slot 1..=25 in one undoable gesture.
            "replace_effect" => {
                let list = list()?;
                let insert = insert_arg(cmd.get("insert").context("Missing insert")?)?;
                let kind = field(cmd, "kind")?;
                let slot = cmd["slot"]
                    .as_u64()
                    .filter(|&n| (1..=SLOTS as u64).contains(&n))
                    .with_context(|| format!("Choose a slot from 1 to {SLOTS}"))?
                    as usize
                    - 1;
                let stereo = !score["tracks"][&insert].is_object()
                    || music::insert_channels(view, &insert, |file| {
                        root.join(file)
                            .canonicalize()
                            .ok()
                            .filter(|p| p.starts_with(root))
                            .and_then(|p| philoop_engine::Wave::open(&p).ok())
                            .map_or(2, |w| w.channels)
                    })? != 1;
                let patch = effect(kind, stereo)?;
                let id = key(kind, "effect", |k| {
                    score["effects"].get(k).is_some() || list.fx.contains_key(k)
                });
                let edits = list.replace_effect_edits(score, &insert, slot, &id, patch)?;
                let mut result = run(json!({"op":"edit","edits":edits,"playable":true}))?;
                result["id"] = json!(id);
                Ok(result)
            }
            _ => bail!("Unknown arrangement operation"),
        }
    }
}

/// A recording as an audio clip, the way a drop on FL Studio's Playlist
/// makes one: on Playlist track `track` (default 1), through Master or an
/// `insert`, which is created if it has never changed. The take and the
/// clip are named after the file. Returns the clip's ID and edits.
pub(crate) fn audio_clip(
    score: &Value,
    cmd: &Value,
    title: &str,
    file: &str,
    span: [u64; 2],
) -> Result<(String, Vec<Value>)> {
    let lane = cmd.get("track").map(track_arg).transpose()?;
    let insert = cmd.get("insert").map(insert_arg).transpose()?;
    let take = take_name(score, title);
    let id = key(title, "clip", |k| score["clips"].get(k).is_some());
    let mut clip = json!({"take":take,"span":span});
    if let Some(lane) = lane.filter(|n| *n != 1) {
        clip["lane"] = json!(lane);
    }
    let mut edits = vec![json!({"path":["takes",take],"value":file})];
    if let Some(insert) = insert.filter(|key| key != "backing") {
        if !score["tracks"][&insert].is_object() {
            edits.push(json!({"path":["tracks",insert],"value":{}}));
        }
        clip["track"] = json!(insert);
    }
    edits.push(json!({"path":["clips",id],"value":clip}));
    Ok((id, edits))
}

#[test]
fn new_ids_come_from_names_and_skip_taken_ones() {
    assert_eq!(key("Glass Keys", "channel", |_| false), "glass-keys");
    assert_eq!(key("Pocket #2", "pattern", |_| false), "pocket-2");
    assert_eq!(
        key("Pocket #2", "pattern", |k| k == "pocket-2"),
        "pocket-2-2"
    );
    assert_eq!(key("  ", "clip", |_| false), "clip");
    assert_eq!(key("gain", "effect", |k| k == "gain"), "gain-2");
}

#[test]
fn built_in_effects_fit_the_insert() -> Result<()> {
    for (kind, control) in [("gain", "Gain"), ("lowpass", "Brightness")] {
        let stereo = effect(kind, true)?;
        assert_eq!(stereo["graph"]["outputs"].as_array().unwrap().len(), 2);
        assert!(stereo["graph"]["nodes"][control]["op"] == "control");
        let mono = effect(kind, false)?;
        assert_eq!(mono["graph"]["outputs"], json!([format!("{kind}_left")]));
    }
    assert!(effect("reverb", true).is_err());
    // The one-shots are the same each time.
    let (kick, frames) = one_shot("Kick")?;
    assert_eq!(frames, 19_200);
    assert_eq!(one_shot("Kick")?.0, kick);
    assert!(one_shot("Cowbell").is_err());
    Ok(())
}
