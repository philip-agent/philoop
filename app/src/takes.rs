//! Three-way comparison against the exact score at the fork. The source
//! remains editable even after one or more decisions have been adopted.
use super::*;

fn at<'a>(score: &'a Value, path: &Value) -> Option<&'a Value> {
    path.as_array()?
        .iter()
        .try_fold(score, |v, k| v.get(k.as_str()?))
}

/// Whether a value names a file anywhere inside it.
fn mentions(v: &Value, file: &str) -> bool {
    match v {
        Value::String(s) => s == file,
        Value::Array(items) => items.iter().any(|v| mentions(v, file)),
        Value::Object(map) => map.values().any(|v| mentions(v, file)),
        _ => false,
    }
}

impl Desk {
    pub(crate) fn branch(&self, token: &str, out: &Path) -> Result<Value> {
        let path = self.path()?;
        ensure!(
            sqlite(out) && out.parent() == path.parent() && out.symlink_metadata().is_err(),
            "Choose a new .sqlite beside the song"
        );
        let v = music::project(
            path,
            json!({"op":"fork","expected":token,"out":out,"shared":true}),
        )?;
        music::link_take(path, token, out, field(&v, "token")?)
            .with_context(|| format!("Take saved at {} but registration failed", out.display()))?;
        Ok(v)
    }
    pub(crate) fn compare_into(
        &self,
        view: &Value,
        cmd: &Value,
        actor: &str,
        destination: Option<&Path>,
    ) -> Result<Value> {
        let path = self.path()?;
        let token = field(view, "token")?;
        let name = field(cmd, "name")?;
        let links = music::take_links(path)?;
        let link = links
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name && l["child"] == true && l["identity"] == cmd["identity"])
            .context("Select a child take of this project")?;
        let other = path.with_file_name(name);
        ensure!(
            other.canonicalize()? == other && !other.is_symlink(),
            "Take must be a real sibling"
        );
        let source = snapshot(&other, None)?;
        let revision = field(&source, "token")?;
        ensure!(
            revision.split_once('.').map(|p| p.0) == link["identity"].as_str(),
            "Take was replaced"
        );
        let base = music::take_base(&other, revision)?;
        let choices = decisions(&base["score"], &view["score"], &source["score"])?;
        let warnings = listen_for(&base["score"], &view["score"], &source["score"])?;
        let report = json!({"listen_for":warnings,"token":token,"name":name,"identity":link["identity"],"source":revision,"origin":source["origin"],"choices":choices});
        if cmd["op"] == "compare_take" {
            return Ok(json!({"comparison":report}));
        }
        ensure!(cmd["source"] == revision, "Review the changed take");
        let mut edits = vec![];
        let mut candidates = vec![];
        let mut seen = BTreeSet::new();
        for index in cmd["choices"].as_array().context("Select decisions")? {
            let i = usize::try_from(index.as_u64().context("Decision index")?)?;
            ensure!(seen.insert(i), "Duplicate decision");
            let choice = choices.get(i).context("Unknown decision")?;
            ensure!(
                choice["conflict"] == false || cmd["resolve"] == "take",
                "Conflict. Review both settings and choose which to keep."
            );
            let edit = &choice["edit"];
            if edit["value"]["op"] == "processor"
                && matches!(edit["path"][0].as_str(), Some("instruments" | "effects"))
            {
                candidates.push(json!({"expected":token,"base":view["digest"],"kind":edit["path"][0],"id":edit["path"][1],"node":edit["value"]}));
            } else {
                edits.push(edit.clone());
            }
        }
        ensure!(!seen.is_empty(), "Select at least one decision");
        for index in &seen {
            for required in choices[*index]["requires"].as_array().into_iter().flatten() {
                ensure!(
                    seen.contains(&(required.as_u64().unwrap() as usize)),
                    "Select the choices that go together, as requires lists them: a pattern with its clips, a channel with its sound, routing and notes, a sample with its length, an effect with its slot or a tempo with the audio it moved"
                );
            }
        }
        let draft;
        let (path, token, view) = if let Some(out) = destination {
            let created = self.branch(token, out)?;
            draft = snapshot(out, Some(field(&created, "token")?))?;
            ensure!(draft["score"] == view["score"], "Comp base changed");
            (out, field(&draft, "token")?, &draft)
        } else {
            (path, token, view)
        };
        let mut req = json!({"op":"edit","approved_comp":actor=="musician","actor":actor,"expected":token,"edits":edits,"playable":true,"files":{}});
        // Pin each file the chosen changes use that this take does not pin
        // yet, such as a new sample or the Starter.rs of a new voice.
        let uses = |file: &str| {
            edits
                .iter()
                .map(|e| &e["value"])
                .chain(candidates.iter().map(|c| &c["node"]))
                .any(|v| mentions(v, file))
        };
        for (file, hash) in source["files"].as_object().into_iter().flatten() {
            if view["files"].get(file).is_none() && uses(file) {
                req["files"][file] = hash.clone();
            }
        }
        if !candidates.is_empty() {
            req["op"] = json!("check");
            req["candidates"] = json!(candidates);
            let checked = music::project_with_approval(path, req.clone(), self.grants.registry())?;
            req["op"] = json!("adopt");
            req["checked"] = checked["digest"].clone();
        }
        snapshot(&other, Some(revision))?;
        music::project_with_approval(path, req, self.grants.registry())
    }
}

/// The changes a take made since the fork, each a choice. Like FL Studio,
/// every clip of a pattern plays its notes, so a choice applies as it is.
/// The channels each take routed to an insert combine, as in one shared
/// mixer. Choices that only work together require each other: a new or
/// deleted pattern with the clips that play it, a new or deleted channel
/// with its instrument or Sampler, routing, sample, panel and notes, a
/// Sampler's sample with its length and insert, an effect with its slot, a
/// bypass with the slot it keeps, a channel leaving one insert with joining
/// another, and a new tempo with the audio clips it moved to their beats.
fn decisions(base: &Value, target: &Value, incoming: &Value) -> Result<Vec<Value>> {
    let length = |p: &Value| p.as_array().map_or(0, Vec::len);
    let ids = |v: Option<&Value>| v.and_then(Value::as_array).cloned().unwrap_or_default();
    let routing = |p: &Value| length(p) == 3 && p[0] == "tracks" && p[2] == "instruments";
    let mut choices = vec![];
    for mut edit in music::difference(base, incoming) {
        let path = edit["path"].clone();
        // An empty panel map is a storage detail, never a choice that
        // can erase the other take's independently pinned instruments.
        if path[0] == "playlist" && path[1] == "panels" && path[2].is_null() {
            continue;
        }
        let old = at(base, &path).cloned();
        let current = at(target, &path).cloned();
        let mut conflict = old != current;
        if routing(&path) {
            // Keep this take's channels and the other take's own.
            let before = ids(old.as_ref());
            let theirs = ids(edit.get("value"));
            let mut merged: Vec<Value> = ids(current.as_ref())
                .into_iter()
                .filter(|id| theirs.contains(id) || !before.contains(id))
                .collect();
            for id in theirs {
                if !before.contains(&id) && !merged.contains(&id) {
                    merged.push(id);
                }
            }
            edit["value"] = json!(merged);
            conflict = false;
        } else if length(&path) == 2 && path[0] == "tracks" && old.is_none() {
            // Both takes made this insert, such as Master for their first
            // channels. Its channels combine, and other settings conflict
            // only where they differ.
            let proposed = edit.get("value").cloned();
            if let (Some(Value::Object(mine)), Some(Value::Object(theirs))) =
                (current.as_ref(), proposed.as_ref())
            {
                let mut merged = mine.clone();
                conflict = false;
                for (key, value) in theirs {
                    if key == "instruments" {
                        let mut list = ids(mine.get(key));
                        for id in ids(Some(value)) {
                            if !list.contains(&id) {
                                list.push(id);
                            }
                        }
                        merged.insert(key.clone(), json!(list));
                    } else {
                        conflict |= mine.get(key).is_some_and(|v| v != value);
                        merged.insert(key.clone(), value.clone());
                    }
                }
                edit["value"] = Value::Object(merged);
            }
        }
        if current.as_ref() == edit.get("value") {
            continue;
        }
        choices.push(json!({"edit":edit,"base":old,"current":current,"conflict":conflict}));
    }
    let rows: Vec<(&Value, &Value, &Value)> = choices
        .iter()
        .map(|c| (&c["edit"]["path"], &c["edit"]["value"], &c["base"]))
        .collect();
    let whole = |p: &Value, kind: &str| length(p) == 3 && p[0] == "playlist" && p[1] == kind;
    let has = |list: &Value, id: &Value| list.as_array().is_some_and(|ids| ids.contains(id));
    // The channels this take moved into or out of an insert.
    let moved = |p: &Value| {
        let (before, theirs) = (ids(at(base, p)), ids(at(incoming, p)));
        let mut changed: Vec<Value> = before
            .iter()
            .filter(|id| !theirs.contains(id))
            .cloned()
            .collect();
        changed.extend(theirs.into_iter().filter(|id| !before.contains(id)));
        changed
    };
    let mut groups: Vec<BTreeSet<usize>> = vec![];
    for (i, (path, value, old)) in rows.iter().enumerate() {
        let id = &path[2];
        let mut group = BTreeSet::from([i]);
        let mut join = |test: &dyn Fn(&Value, &Value, &Value) -> bool| {
            for (j, (p, v, o)) in rows.iter().enumerate() {
                if test(p, v, o) {
                    group.insert(j);
                }
            }
        };
        if whole(path, "patterns") {
            // The clips that play a new pattern, or played a deleted one.
            join(&|p, value, old| {
                p[0] == "playlist"
                    && p[1] == "placements"
                    && match length(p) {
                        3 => value["pattern"] == *id || old["pattern"] == *id,
                        4 => p[3] == "pattern" && (value == id || old == id),
                        _ => false,
                    }
            });
        } else if whole(path, "channels") {
            let channel = id.as_str().unwrap_or_default();
            let named = |list: &Value| {
                list.as_array()
                    .is_some_and(|ids| ids.iter().any(|v| v == channel))
            };
            let used = [incoming, base].map(|score| &score["playlist"]["samplers"][channel]);
            join(&|p, value, old| {
                let own = (p[0] == "instruments" && p[1] == *id)
                    || (p[0] == "playlist"
                        && matches!(p[1].as_str(), Some("samplers" | "panels"))
                        && p[2] == *id);
                // Its routing, the insert made for it and its sample.
                let routed = p[0] == "tracks"
                    && match length(p) {
                        2 => {
                            named(&value["instruments"])
                                || named(&old["instruments"])
                                || used.iter().any(|s| s["track"] == p[1])
                        }
                        3 => p[2] == "instruments" && named(value) != named(old),
                        _ => false,
                    };
                let sample = p[0] == "takes" && used.iter().any(|s| s["take"] == p[1]);
                // Its notes: in a pattern of their own, one by one, or
                // notes moved to it from another channel.
                let notes = p[0] == "playlist"
                    && p[1] == "patterns"
                    && match length(p) {
                        3 => [value, old].iter().any(|pattern| {
                            pattern["events"]
                                .as_object()
                                .is_some_and(|events| events.values().any(|n| n["channel"] == *id))
                        }),
                        5 => p[3] == "events" && (value["channel"] == *id || old["channel"] == *id),
                        6 => p[3] == "events" && p[5] == "channel" && (value == id || old == id),
                        _ => false,
                    };
                own || routed || sample || notes
            });
        } else if length(path) >= 3 && path[0] == "playlist" && path[1] == "samplers" {
            // A Sampler's sample comes with its take, its length and the
            // insert made for it.
            let field = |v: &Value, key: &str| match length(path) {
                3 => v[key].clone(),
                _ if path[3] == key => v.clone(),
                _ => Value::Null,
            };
            let takes = [field(value, "take"), field(old, "take")];
            let insert = field(value, "track");
            join(&|p, _, old| {
                (length(p) >= 3 && p[0] == "playlist" && p[1] == "samplers" && p[2] == *id)
                    || (length(p) == 2 && p[0] == "takes" && takes.contains(&p[1]))
                    || (length(p) == 2 && p[0] == "tracks" && p[1] == insert && old.is_null())
            });
        } else if length(path) == 2 && path[0] == "effects" {
            // An effect with the slot it takes or leaves.
            let effect = &path[1];
            join(&|p, value, old| {
                p[0] == "tracks"
                    && match length(p) {
                        2 => has(&value["effects"], effect) || has(&old["effects"], effect),
                        3 => p[2] == "effects" && has(value, effect) != has(old, effect),
                        _ => false,
                    }
            });
        } else if length(path) >= 2 && path[0] == "playlist" && path[1] == "bypassed" {
            // A bypassed effect leaves its insert's chain and keeps its slot.
            let keys = |v: &Value| {
                v.as_object()
                    .map(|m| m.keys().map(|k| json!(k)).collect::<Vec<_>>())
                    .unwrap_or_default()
            };
            let effects = match length(path) {
                2 => [keys(value), keys(old)].concat(),
                _ => vec![path[2].clone()],
            };
            join(&|p, value, old| {
                length(p) == 3
                    && p[0] == "tracks"
                    && p[2] == "effects"
                    && effects.iter().any(|e| has(value, e) != has(old, e))
            });
        } else if routing(path) {
            // A channel leaves one insert as it joins another, which may
            // be new.
            let channels = moved(path);
            join(&|p, value, old| {
                (routing(p) && moved(p).iter().any(|c| channels.contains(c)))
                    || (length(p) == 2
                        && p[0] == "tracks"
                        && channels
                            .iter()
                            .any(|c| has(&value["instruments"], c) || has(&old["instruments"], c)))
            });
        } else if path[0] == "tempo" {
            // A new tempo keeps audio clips on their beats by moving them.
            join(&|p, _, _| length(p) >= 3 && p[0] == "clips" && p[2] == "span");
        }
        if group.len() > 1 {
            groups.push(group);
        }
    }
    // Join overlapping groups, so a choice requires all it travels with.
    let mut joined: Vec<BTreeSet<usize>> = vec![];
    for mut group in groups {
        joined.retain(|other| {
            if other.is_disjoint(&group) {
                return true;
            }
            group.extend(other);
            false
        });
        joined.push(group);
    }
    for group in joined {
        for &index in &group {
            choices[index]["requires"] = json!(group);
        }
    }
    Ok(choices)
}

// Listening prompts only. Compare changed notes of pitched channels,
// excluding Samplers and unchanged common accompaniment. Bound work even
// for dense unison stacks.
fn listen_for(base: &Value, here: &Value, there: &Value) -> Result<Vec<String>> {
    use music::playlist::Playlist;
    if !base["playlist"].is_object() {
        return Ok(vec![]);
    }
    let original = Playlist::read(base)?;
    type Sounding = (u64, u64, u8, String, String);
    let changed = |score: &Value| -> Result<Vec<Sounding>> {
        let list = Playlist::read(score)?;
        let mut notes = vec![];
        for (id, place) in &list.placements {
            let Some(pattern) = list.patterns.get(&place.pattern) else {
                continue;
            };
            let prior = original
                .placements
                .get(id)
                .filter(|p| p.tick == place.tick)
                .and_then(|p| original.patterns.get(&p.pattern));
            for (key, n) in &pattern.events {
                if list.samplers.contains_key(&n.channel)
                    || prior.is_some_and(|p| p.events.get(key) == Some(n))
                {
                    continue;
                }
                let at = place.tick.saturating_add(n.tick);
                notes.push((
                    at,
                    at.saturating_add(n.duration),
                    n.pitch,
                    n.channel.clone(),
                    format!("{id}/{key}"),
                ));
            }
        }
        notes.sort_unstable();
        Ok(notes)
    };
    let left = changed(here)?;
    let right = changed(there)?;
    let mut hints = vec![];
    let mut budget = 100_000;
    let mut first = 0;
    for (a, b, p, channel, key) in left {
        while first < right.len() && right[first].1 <= a {
            first += 1
        }
        for (c, d, q, other, name) in &right[first..] {
            if *c >= b {
                break;
            }
            if budget == 0 || hints.len() >= 32 {
                hints.push("Partial scan. Listen to the remaining overlaps by ear.".into());
                return Ok(hints);
            }
            budget -= 1;
            if *d > a && channel != *other && matches!(p.abs_diff(*q) % 12, 1 | 6 | 11) {
                hints.push(format!(
                    "Tick {} · {key} ({p}) against {name} ({q}) · listen for tension",
                    a.max(*c)
                ));
            }
        }
    }
    Ok(hints)
}

#[test]
fn choices_that_only_work_together_require_each_other() -> Result<()> {
    let base = json!({
        "tempo":[[0,120]],
        "takes":{"Kick":"kick.wav"},
        "clips":{"vox":{"take":"Kick","span":[0,48000]}},
        "instruments":{"keys":{"op":"native"}},
        "effects":{"echo":{"op":"patch"}},
        "tracks":{"backing":{"instruments":["keys"]},"2":{"name":"Two"},"3":{"effects":["echo"]}},
        "playlist":{
            "channels":{"keys":{"name":"Keys"},"kick":{"name":"Kick"}},
            "samplers":{"kick":{"track":"backing","take":"Kick","frames":100}},
            "patterns":{"p":{"name":"P","events":{"a":{"channel":"keys","tick":0}}}}
        }
    });
    // Meanwhile the musician adds a bass on Master.
    let mut target = base.clone();
    target["tracks"]["backing"]["instruments"] = json!(["keys", "bass"]);
    target["instruments"]["bass"] = json!({"op":"native"});
    target["playlist"]["channels"]["bass"] = json!({"name":"Bass"});
    // Both takes make insert 7 for channels of their own.
    target["tracks"]["7"] = json!({"instruments":["pad"],"gain":0.5});
    let mut incoming = base.clone();
    // A new sample for the Kick Sampler.
    incoming["takes"]["Snare"] = json!("snare.wav");
    incoming["playlist"]["samplers"]["kick"]["take"] = json!("Snare");
    incoming["playlist"]["samplers"]["kick"]["frames"] = json!(200);
    // Keys leaves Master for insert 2, which gets an effect.
    incoming["tracks"]["backing"]["instruments"] = json!([]);
    incoming["tracks"]["2"]["instruments"] = json!(["keys"]);
    incoming["effects"]["gain"] = json!({"op":"patch"});
    incoming["tracks"]["2"]["effects"] = json!(["gain"]);
    // An effect on an insert that never changed.
    incoming["effects"]["lowpass"] = json!({"op":"patch"});
    incoming["tracks"]["5"] = json!({"effects":["lowpass"]});
    // A bypass keeps the effect's slot.
    incoming["tracks"]["3"]["effects"] = json!([]);
    incoming["playlist"]["bypassed"] = json!({"echo":["3", 0]});
    // A new tempo moves the audio clip to its beat.
    incoming["tempo"] = json!([[0, 140]]);
    incoming["clips"]["vox"]["span"] = json!([0, 41143]);
    // A note moves to a new channel on a new insert.
    incoming["playlist"]["channels"]["lead"] = json!({"name":"Lead"});
    incoming["instruments"]["lead"] = json!({"op":"native"});
    incoming["tracks"]["6"] = json!({"instruments":["lead"]});
    incoming["playlist"]["patterns"]["p"]["events"]["a"]["channel"] = json!("lead");
    incoming["tracks"]["7"] = json!({"instruments":["pluck"]});
    let choices = decisions(&base, &target, &incoming)?;
    let find = |path: &Value| {
        choices
            .iter()
            .position(|c| c["edit"]["path"] == *path)
            .with_context(|| format!("No choice for {path}"))
    };
    // Master keeps the musician's bass and loses the keys this take moved.
    let master = &choices[find(&json!(["tracks", "backing", "instruments"]))?];
    assert_eq!(master["edit"]["value"], json!(["bass"]));
    assert_eq!(master["conflict"], false);
    let seven = &choices[find(&json!(["tracks", "7"]))?];
    assert_eq!(
        seven["edit"]["value"],
        json!({"instruments":["pad", "pluck"],"gain":0.5})
    );
    assert_eq!(seven["conflict"], false);
    for together in [
        json!([
            ["playlist", "samplers", "kick", "take"],
            ["playlist", "samplers", "kick", "frames"],
            ["takes", "Snare"]
        ]),
        json!([
            ["tracks", "2", "instruments"],
            ["tracks", "backing", "instruments"]
        ]),
        json!([["effects", "gain"], ["tracks", "2", "effects"]]),
        json!([["effects", "lowpass"], ["tracks", "5"]]),
        json!([["playlist", "bypassed"], ["tracks", "3", "effects"]]),
        json!([["tempo"], ["clips", "vox", "span"]]),
        json!([
            ["playlist", "channels", "lead"],
            ["instruments", "lead"],
            ["tracks", "6"],
            ["playlist", "patterns", "p", "events", "a", "channel"]
        ]),
    ] {
        let mut expected: Vec<usize> = vec![];
        for path in together.as_array().unwrap() {
            expected.push(find(path)?);
        }
        expected.sort();
        for &i in &expected {
            assert_eq!(choices[i]["requires"], json!(expected), "{together}");
        }
    }
    Ok(())
}
