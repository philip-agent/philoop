//! File-only authoring operations shared by the desktop, CLI and MCP.
use super::*;
use music::playlist::{Note, Pad, Pattern, Placement, Playlist, Render, Sampler, BAR, STEP};
use std::collections::BTreeMap;

pub(crate) fn starter(dir: &Path, score: &mut Value, demo: bool, frames: u64) -> Result<()> {
    let mut list = Playlist::default();
    let mut pads = BTreeMap::new();
    // Short, reproducible synthetic one-shots. The kit owns its WAVs.
    let mut seed = 11u32;
    for (pitch, name, length) in [
        (36, "Kick", 19_200),
        (38, "Snare", 12_000),
        (42, "Hat", 4_800),
    ] {
        let mut previous = 0.;
        let mut samples = vec![];
        for i in 0..length {
            let t = i as f64 / 48_000.;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed as f64 / u32::MAX as f64) * 2. - 1.;
            let tone = |cycles: f64| (cycles * std::f64::consts::TAU).sin();
            let x = match pitch {
                36 => 0.79 * tone(48. * t + 3.2 * (1. - (-48. * t).exp())) * (-15. * t).exp(),
                38 => (0.37 * noise + 0.24 * tone(186. * t)) * (-26. * t).exp(),
                _ => 0.13 * (noise - previous) * (-65. * t).exp(),
            };
            previous = noise;
            samples.push([x as f32; 2]);
        }
        let mut wav = song_file(dir)?;
        wav.write_all(&listen::wav(48_000, &samples, false)?)?;
        wav.as_file().sync_all()?;
        wav.persist_noclobber(dir.join(format!("{name}.wav")))?;
        pads.insert(
            pitch,
            Pad {
                take: name.into(),
                frames: length,
            },
        );
    }
    score["tracks"]["kit"] = json!({"name":"Pocket kit","gain":0.76});
    list.samplers.insert(
        "kit".into(),
        Sampler {
            track: "kit".into(),
            pads,
        },
    );
    score["tracks"]["backing"]["effects"] = json!(["colour"]);
    score["effects"]["colour"] = json!({"op":"patch","graph":{"nodes":{
        "left":{"op":"input","channel":0}, "right":{"op":"input","channel":1},
        "Brightness":{"op":"control","value":3600.0},
        "warm_l":{"op":"lowpass","input":"left","hz":"Brightness"},
        "warm_r":{"op":"lowpass","input":"right","hz":"Brightness"}
    },"outputs":["warm_l","warm_r"]}});
    let mut kit = Pattern {
        variation_of: None,
        local_events: None,
        name: "Pocket".into(),
        track: "kit".into(),
        length: BAR,
        events: BTreeMap::new(),
    };
    let mut keys = Pattern {
        variation_of: None,
        local_events: None,
        name: "Glass".into(),
        track: "backing".into(),
        length: BAR,
        events: BTreeMap::new(),
    };
    if demo {
        for (pitch, steps) in [
            (36, &[0, 6, 10][..]),
            (38, &[4, 12][..]),
            (42, &[0, 2, 4, 6, 8, 10, 12, 14][..]),
        ] {
            for &step in steps {
                kit.events.insert(
                    format!("{pitch}-{step}"),
                    Note {
                        tick: step * STEP,
                        duration: STEP,
                        pitch,
                        pan: 0,
                        velocity: if pitch == 42 {
                            if step % 4 == 0 {
                                69
                            } else {
                                90
                            }
                        } else {
                            105
                        },
                    },
                );
            }
        }
        for (i, pitch) in [53, 60, 64, 69, 67].into_iter().enumerate() {
            keys.events.insert(
                format!("key{i}"),
                Note {
                    tick: if i == 4 { 12 * STEP } else { i as u64 * 14 },
                    duration: if i == 4 { 2 * STEP } else { 9 * STEP },
                    pitch,
                    pan: 0,
                    velocity: 75,
                },
            );
        }
        list.markers.insert("Opening".into(), 0);
        list.markers.insert(
            "Turn".into(),
            music::playlist::frame(score, 48000, 4 * BAR)?,
        );
    }
    list.patterns.insert("beat".into(), kit);
    list.patterns.insert("chord".into(), keys);
    for n in 0..if demo { 8 } else { 1 } {
        let tick = n * BAR;
        if music::playlist::frame(score, 48_000, tick + BAR)? <= frames {
            for id in ["beat", "chord"] {
                list.placements.insert(
                    format!("{id}{n}"),
                    Placement {
                        pattern: id.into(),
                        tick,
                    },
                );
            }
        }
    }
    score["playlist"] = serde_json::to_value(list)?;
    Ok(())
}

/// Lower one editor action into score paths while the original time units,
/// routing order and stable placement IDs are still available.
pub struct ArrangementEdit {
    pub edits: Vec<Value>,
    pub playable: bool,
}

// Graph edits can typecheck as JSON yet still make the song unplayable.
// Run a proposal that reaches a compiled voice through the real engine first.
fn custom_voice(score: &Value) -> bool {
    score["instruments"]
        .as_object()
        .is_some_and(|voices| voices.values().any(|v| v["op"] == "processor"))
}

impl ArrangementEdit {
    pub fn plan(score: &Value, clock: &music::Clock, cmd: &Value) -> Result<Self> {
        match field(cmd, "op")? {
            "clone_pattern" if cmd["own_sound"] != true => {
                let mut list = Playlist::read(score)?;
                list.clone_at(field(cmd, "placement")?, field(cmd, "id")?)?;
                Ok(Self {
                    edits: vec![list.edit()],
                    playable: false,
                })
            }
            "move_placement" => {
                ensure!(
                    cmd.get("track").is_none(),
                    "A copy stays on its MIDI clip's track. Use move_pattern to move the clip."
                );
                let tick = cmd["tick"].as_u64().context("Expected a tick")?;
                let edits = Playlist::read(score)?.move_edits(field(cmd, "placement")?, tick)?;
                ensure!(!edits.is_empty(), "Nothing to change");
                Ok(Self {
                    edits,
                    playable: custom_voice(score),
                })
            }
            "move_pattern" => {
                let edits = Playlist::read(score)?.move_to(
                    score,
                    field(cmd, "pattern")?,
                    field(cmd, "track")?,
                )?;
                ensure!(!edits.is_empty(), "Nothing to change");
                Ok(Self {
                    edits,
                    playable: custom_voice(score),
                })
            }
            "clone_to_track" => Ok(Self {
                edits: Playlist::read(score)?.clone_to(
                    score,
                    field(cmd, "placement")?,
                    field(cmd, "track")?,
                    field(cmd, "id")?,
                )?,
                playable: custom_voice(score),
            }),
            "delete_pattern" => Ok(Self {
                edits: Playlist::read(score)?.delete_edits(score, field(cmd, "pattern")?)?,
                playable: custom_voice(score),
            }),
            "edit_patch" => {
                let id = field(cmd, "id")?;
                ensure!(
                    score["effects"][id]["op"] == "patch",
                    "Select a patch effect first"
                );
                Ok(Self {
                    edits: vec![json!({"path":["effects",id,"graph"],"value":cmd["graph"]})],
                    playable: true,
                })
            }
            "route_effect" => {
                let track = field(cmd, "track")?;
                let id = field(cmd, "effect")?;
                ensure!(
                    score["tracks"].get(track).is_some() && score["effects"].get(id).is_some(),
                    "Select a valid track and insert"
                );
                let chain = score["tracks"][track]
                    .get("effects")
                    .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
                    .transpose()?
                    .unwrap_or_default();
                let edits = Playlist::read(score)?.route_effect(
                    track,
                    &chain,
                    id,
                    cmd["connected"].as_bool().context("Specify connected")?,
                )?;
                Ok(Self {
                    edits,
                    playable: true,
                })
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
                Ok(Self {
                    edits: changes,
                    playable: check,
                })
            }

            _ => bail!("Expected a Playlist edit"),
        }
    }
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
        if matches!(
            op,
            "edit_patch"
                | "route_effect"
                | "arrange"
                | "move_placement"
                | "move_pattern"
                | "clone_to_track"
                | "delete_pattern"
        ) || (op == "clone_pattern" && cmd["own_sound"] != true)
        {
            ensure!(score.get("playlist").is_some(), "Expected a Playlist");
            let clock = music::Clock::new(
                view["rate"].as_u64().context("rate")?.try_into()?,
                view["frames"].as_u64().context("frames")?,
                score,
            )?;
            let plan = ArrangementEdit::plan(score, &clock, cmd)?;
            return run(json!({"op":"edit","edits":plan.edits,"playable":plan.playable}));
        }
        let mut list = Playlist::read(score)?;
        let mut edits = vec![];
        match op {
            "reverse_edit" => {
                let target = field(cmd, "target")?;
                let proposal = run(json!({"op":"preview_revert","target":target}))?;
                if actor == "musician" {
                    return music::project_with_prints(
                        path,
                        json!({"op":"revert","target":target,"expected":token,"actor":actor,"checked":proposal["digest"],"approved_comp":true}),
                        self.grants.registry(),
                        &Value::Null,
                    );
                }
                return run(json!({"op":"revert","target":target,"checked":proposal["digest"]}));
            }
            "set_hit" | "set_pattern_hit" => {
                let scope = &cmd["selection"];
                let pattern = field(scope, "pattern")?;
                let event = field(scope, "event")?;
                let placement = if op == "set_hit" {
                    Some(field(scope, "placement")?)
                } else {
                    ensure!(
                        scope.get("placement").is_none(),
                        "Remove placement to edit a shared pattern"
                    );
                    None
                };
                let insert = cmd["action"] == "insert";
                let edits = if scope.get("events").is_some() || cmd.get("pan").is_some() {
                    let ids = super::selected_events(scope)?;
                    let delete = cmd["action"] == "delete";
                    ensure!(
                        cmd.get("note").is_none()
                            && (delete || cmd.get("action").is_none() || cmd["action"] == "update"),
                        "Use velocity, pan or delete on a selection"
                    );
                    ensure!(
                        delete != (cmd.get("velocity").is_some() || cmd.get("pan").is_some()),
                        "Supply velocity or pan for update only"
                    );
                    let p = list.patterns.get(pattern).context("Missing pattern")?;
                    let mut notes = BTreeMap::new();
                    for id in ids {
                        let mut n = *p.events.get(id).context("Missing selected event")?;
                        if let Some(v) = cmd.get("velocity") {
                            n.velocity = serde_json::from_value(v.clone())?;
                        }
                        if let Some(v) = cmd.get("pan") {
                            n.pan = serde_json::from_value(v.clone())?;
                        }
                        notes.insert(id.into(), (!delete).then_some(n));
                    }
                    list.selection_edits(
                        pattern,
                        placement,
                        notes,
                        &Uuid::new_v4().simple().to_string(),
                    )?
                } else {
                    let note = match cmd["action"].as_str().unwrap_or("update") {
                        "delete" => {
                            ensure!(
                                cmd.get("note").is_none() && cmd.get("velocity").is_none(),
                                "Delete takes no note or velocity"
                            );
                            None
                        }
                        "insert" | "update" if cmd.get("note").is_some() => {
                            ensure!(cmd.get("velocity").is_none(), "Use a note or velocity");
                            Some(serde_json::from_value(cmd["note"].clone())?)
                        }
                        "update" => {
                            let mut n = *list
                                .patterns
                                .get(pattern)
                                .and_then(|p| p.events.get(event))
                                .context("Missing selected event")?;
                            n.velocity = serde_json::from_value(cmd["velocity"].clone())?;
                            Some(n)
                        }
                        _ => bail!("Use update, insert with note, or delete"),
                    };
                    list.hit_edits(
                        pattern,
                        event,
                        placement,
                        note,
                        insert,
                        &Uuid::new_v4().simple().to_string(),
                    )?
                };
                if edits.is_empty() {
                    let mut unchanged = view.clone();
                    unchanged["changed"] = json!(false);
                    unchanged["edit_token"] = Value::Null;
                    return Ok(unchanged);
                }
                return run(json!({"op":"edit","edits":edits}));
            }
            "clone_pattern" => {
                let (place, id) = (field(cmd, "placement")?, field(cmd, "id")?);
                list.clone_at(place, id)?;
                copy_sound(&mut list, score, place, id, &mut edits)?;
            }
            "restore_track" => {
                edits.extend(list.restore(field(cmd, "track")?)?);
            }
            "load_pad" | "render_track" => {
                let root = path.parent().context("Missing song folder")?;
                let mut file = song_file(root)?;
                let key = Uuid::new_v4().simple().to_string();
                let name = format!("philoop-{key}.wav");
                let rate = view["rate"].as_u64().context("Rate")?;
                if op == "load_pad" {
                    let id = field(cmd, "sampler")?;
                    let sampler = list.samplers.get_mut(id).context("Unknown sampler")?;
                    let pitch = cmd["pitch"]
                        .as_u64()
                        .filter(|n| *n <= 127)
                        .context("Choose a MIDI pitch")? as u8;
                    let src = Path::new(field(cmd, "path")?);
                    let before = hash(src)?;
                    std::io::copy(&mut fs::File::open(src)?, &mut file)?;
                    ensure!(
                        before == hash(file.path())? && before == hash(src)?,
                        "Sample changed during import"
                    );
                    let mut wave = philoop_engine::Wave::open(file.path())?;
                    ensure!(
                        wave.rate as u64 == rate && wave.channels <= 2 && wave.frames > 0,
                        "Choose a mono or stereo WAV at {rate} Hz"
                    );
                    for i in (0..wave.frames).step_by(65536) {
                        ensure!(
                            wave.read(i, (i + 65536).min(wave.frames))?
                                .iter()
                                .all(|v| v.is_finite()),
                            "Non-finite sample"
                        );
                    }
                    let title = src
                        .file_stem()
                        .context("Missing filename")?
                        .to_string_lossy();
                    let take = format!("{title} · {key}");
                    sampler.pads.insert(
                        pitch,
                        Pad {
                            take: take.clone(),
                            frames: wave.frames as u64,
                        },
                    );
                    edits.push(json!({"path":["takes",take],"value":name}));
                } else {
                    super::reject_lane(cmd, "A render stays on the track it replaces.")?;
                    let track = field(cmd, "track")?;
                    let row = score["tracks"].get(track).context("No such track")?;
                    ensure!(
                        !list.renders.contains_key(track),
                        "Restore the live track before rendering again"
                    );
                    if track == "backing" {
                        let graph = &view["project"];
                        let backing = field(&graph["metadata"]["arrangement"], "backing")?;
                        ensure!(
                            graph["nodes"][backing]
                                == json!({"op":"patch","graph":{"nodes":{"zero":{"op":"control","value":0}},"outputs":["zero","zero"]}}),
                            "The backing contains audio. Render a separate instrument track."
                        );
                    }
                    music::write_stem(
                        path,
                        token,
                        track,
                        self.grants.registry(),
                        std::io::BufWriter::new(file.as_file_mut()),
                    )?;
                    let mut clips = BTreeMap::new();
                    for (id, clip) in score["clips"].as_object().into_iter().flatten() {
                        if clip["track"].as_str().unwrap_or("backing") == track {
                            clips.insert(id.clone(), clip.clone());
                            edits.push(json!({"path":["clips",id]}));
                        }
                    }
                    let ids = |kind: &str| -> Result<Vec<String>> {
                        Ok(serde_json::from_value(
                            row.get(kind).cloned().unwrap_or(json!([])),
                        )?)
                    };
                    let title =
                        format!("Render · {} · {key}", row["name"].as_str().unwrap_or(track));
                    list.renders.insert(
                        track.into(),
                        Render {
                            clip: key.clone(),
                            instruments: ids("instruments")?,
                            samplers: list
                                .samplers
                                .iter()
                                .filter(|(_, sampler)| sampler.track == track)
                                .map(|(id, _)| id.clone())
                                .collect(),
                            effects: ids("effects")?,
                            clips,
                        },
                    );
                    edits.extend([
                        json!({"path":["takes",title],"value":name}),
                        json!({"path":["tracks",track,"effects"],"value":[]}),
                        json!({"path":["tracks",track,"instruments"],"value":[]}),
                        json!({"path":["clips",key],"value":{"track":track,"take":title,"span":[0,view["frames"]]}})
                    ]);
                }
                file.as_file().sync_all()?;
                let pin = hash(file.path())?;
                edits.push(list.edit());
                return finish_import(path, &name, &pin, file, || {
                    run(json!({"op":"edit","edits":edits,"files":{name.clone():pin}}))
                });
            }
            _ => bail!("Unknown arrangement operation"),
        }
        edits.push(list.edit());
        // A copied compiled node needs the same verification and admission
        // as a new instance, even when its pinned binary is already in use.
        let mut candidates = vec![];
        edits.retain(|e| {
            if e["value"]["op"] != "processor" {
                return true;
            }
            candidates.push(json!({
                "expected":token,"base":view["digest"],"kind":e["path"][0],
                "id":e["path"][1],"previous":null,"node":e["value"]
            }));
            false
        });
        if !candidates.is_empty() {
            let mut req = json!({"op":"check","edits":edits,"candidates":candidates});
            let checked = run(req.clone())?;
            req["checked"] = checked["digest"].clone();
            req["op"] = json!("adopt");
            return run(req);
        }
        run(
            json!({"op":"edit","edits":edits,"playable":cmd["own_sound"]==true || op=="restore_track"}),
        )
    }
}

// Copy the MIDI clip's track onto a new one: its voice and insert chain,
// never its independent audio clips. The copy's new clip then plays there.
// Samples and compiled sources stay pinned to their original content.
fn copy_sound(
    list: &mut Playlist,
    score: &Value,
    placement: &str,
    id: &str,
    edits: &mut Vec<Value>,
) -> Result<()> {
    let new = format!("part-{id}");
    ensure!(
        new.len() <= 96
            && score["tracks"].get(&new).is_none()
            && score["instruments"].get(&new).is_none()
            && !list.samplers.contains_key(&new),
        "Choose a shorter, unused sound ID"
    );
    let track = list
        .placements
        .get(placement)
        .and_then(|p| list.patterns.get(&p.pattern))
        .context("Unknown placement")?
        .track
        .clone();
    ensure!(
        !list.renders.contains_key(&track),
        "Restore the original sound before copying it"
    );
    let voice = match list.voices(score, &track)?.as_slice() {
        [voice] => voice.clone(),
        _ => bail!("Clone with sound copies a track with one instrument or sampler."),
    };
    let instruments = if let Some(mut sampler) = list.samplers.get(&voice).cloned() {
        sampler.track = new.clone();
        list.samplers.insert(new.clone(), sampler);
        json!([])
    } else {
        if let Some(panel) = list.panels.get(&voice).cloned() {
            list.panels.insert(new.clone(), panel);
        }
        edits.push(json!({"path":["instruments",new],"value":score["instruments"][&voice]}));
        json!([new])
    };
    let mut row = score["tracks"][&track].clone();
    let mut chain = vec![];
    for (index, fx) in row["effects"].as_array().into_iter().flatten().enumerate() {
        let key = format!("fx{index}-{id}");
        ensure!(
            score["effects"].get(&key).is_none(),
            "Effect ID is already taken"
        );
        edits.push(json!({"path":["effects",key],"value":score["effects"][fx.as_str().context("Effect ID")?]}));
        chain.push(key);
    }
    row["name"] = json!(format!("{} · copy", row["name"].as_str().unwrap_or(&track)));
    row["instruments"] = instruments;
    row["effects"] = json!(chain);
    list.patterns
        .get_mut(id)
        .context("Unknown MIDI clip")?
        .track = new.clone();
    edits.push(json!({"path":["tracks",new],"value":row}));
    Ok(())
}
