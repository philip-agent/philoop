//! Three-way comparison against the exact score at the fork. The source
//! remains editable even after one or more decisions have been adopted.
use super::*;

fn at<'a>(score: &'a Value, path: &Value) -> Option<&'a Value> {
    path.as_array()?
        .iter()
        .try_fold(score, |v, k| v.get(k.as_str()?))
}

impl Desk {
    pub(crate) fn branch(&self, token: &str, out: &Path) -> Result<Value> {
        let path = self.path()?;
        ensure!(
            sqlite(out) && out.parent() == path.parent() && out.symlink_metadata().is_err(),
            "Choose a new .sqlite beside the song"
        );
        let v = ep::project(
            path,
            json!({"op":"fork","expected":token,"out":out,"shared":true}),
        )?;
        ep::link_take(path, token, out, field(&v, "token")?)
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
        let links = ep::take_links(path)?;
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
        let base = ep::take_base(&other, revision)?;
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
            ensure!(
                choice["blocked"].is_null(),
                "Cannot combine this assignment: {}",
                choice["blocked"]
            );
            edits.extend(choice["also"].as_array().into_iter().flatten().cloned());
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
                    "Select the entire pattern and its placement together, or the print with its graph and media"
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
        for (file, hash) in source["files"].as_object().into_iter().flatten() {
            if view["files"].get(file).is_none()
                && edits
                    .iter()
                    .any(|e| e["path"][0] == "takes" && e["value"] == *file)
            {
                req["files"][file] = hash.clone();
            }
        }
        if !candidates.is_empty() {
            req["op"] = json!("check");
            req["candidates"] = json!(candidates);
            let checked = ep::project_with_prints(
                path,
                req.clone(),
                self.grants.registry(),
                &source["score"]["playlist"]["recipes"],
            )?;
            req["op"] = json!("adopt");
            req["checked"] = checked["digest"].clone();
        }
        snapshot(&other, Some(revision))?;
        ep::project_with_prints(
            path,
            req,
            self.grants.registry(),
            &source["score"]["playlist"]["recipes"],
        )
    }
}

// A placement copy is not a replacement for its sibling's entire pattern.
// Project just the fork-relative decisions onto the target's current hits.
fn merge_copy(
    base: &Value,
    current: &Value,
    incoming: &Value,
    conflicts: &mut Vec<Value>,
) -> Result<Value> {
    let wrap = |pattern: &Value| json!({"playlist":{"patterns":{"part":pattern}}});
    let mut merged = wrap(current);
    let original = wrap(base);
    let mut local: BTreeSet<String> =
        serde_json::from_value(incoming["local_events"].clone()).unwrap_or_default();
    if current["variation_of"] == incoming["variation_of"] {
        local.extend(
            current["local_events"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    for edit in ep::difference(&original, &wrap(incoming)) {
        let p = &edit["path"];
        if p[3] == "events" {
            if let Some(id) = p[4].as_str() {
                local.insert(id.to_owned());
            }
        }
        if p[3] == "local_events" {
            continue;
        }
        let prior = at(&original, p);
        let now = at(&merged, p);
        if now == edit.get("value") {
            continue;
        }
        if prior != now && p[3] != "variation_of" && p[3] != "name" {
            conflicts.push(p.clone());
        }
        if p[3] == "name" && prior != now {
            continue;
        }
        merged = ep::apply_edits(&merged, &[edit])
            .context("An event was removed. Review the current placement before combining")?;
    }
    merged["playlist"]["patterns"]["part"]["local_events"] = json!(local);
    Ok(merged["playlist"]["patterns"]["part"].take())
}

fn decisions(base: &Value, target: &Value, incoming: &Value) -> Result<Vec<Value>> {
    let mut choices = vec![];
    let patterns = |id: &str| json!(["playlist", "patterns", id]);
    let start = &base["playlist"];
    let now = &target["playlist"];
    let source = &incoming["playlist"];
    // Independently generated IDs do not make two variations of the same
    // placement different musical decisions. Merge each against the actual
    // pattern at that placement. Never infer ancestry from event IDs alone.
    let siblings = |key: &str| {
        let Some(parent) = start["placements"][key]["pattern"].as_str() else {
            return false;
        };
        let compatible = |score: &Value| {
            let Some(id) = score["placements"][key]["pattern"].as_str() else {
                return false;
            };
            let copy = &score["patterns"][id];
            start["patterns"].get(id).is_none()
                && copy["variation_of"] == parent
                && copy["instrument"] == start["patterns"][parent]["instrument"]
                && copy["length"] == start["patterns"][parent]["length"]
        };
        compatible(now) && compatible(source)
    };
    // The first pin may create the optional panels map. Compare individual
    // instruments even when the map was absent at the fork. Use the actual
    // score for application and history so earlier projects keep their shape.
    let changes = if start.is_object()
        && source.is_object()
        && start["panels"].is_object() != source["panels"].is_object()
    {
        let with_panels = |v: &Value| {
            let mut copy = v.clone();
            if copy["playlist"]["panels"].is_null() {
                copy["playlist"]["panels"] = json!({});
            }
            copy
        };
        ep::difference(&with_panels(base), &with_panels(incoming))
    } else {
        ep::difference(base, incoming)
    };
    for mut edit in changes {
        let path = edit["path"].clone();
        let old = at(base, &path);
        let current = at(target, &path);
        let mut conflicts = Vec::new();
        let mut also = vec![];
        let mut blocked = None;
        let mut conflict = old != current && current != edit.get("value");
        if path[0] == "playlist"
            && path[1] == "placements"
            && path[3] == "pattern"
            && path[2].as_str().is_some_and(siblings)
        {
            // The linked pattern choice carries the actual field conflicts.
            conflict = false;
        }
        if path[0] == "playlist" && path[1] == "patterns" {
            let id = path[2].as_str().context("Pattern ID")?;
            if path.as_array().unwrap().len() == 3 && old.is_none() {
                let mut merged_from = None;
                let placements = source["placements"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, p)| p["pattern"] == id);
                for (key, _) in placements {
                    let Some(parent) = start["placements"][key]["pattern"].as_str() else {
                        continue;
                    };
                    let previously = &start["patterns"][parent];
                    let assigned = now["placements"][key]["pattern"]
                        .as_str()
                        .unwrap_or_default();
                    if assigned != parent && assigned != id && !siblings(key) {
                        blocked =
                            Some("Placement changed independently. Review its current pattern.");
                        continue;
                    }
                    let live = &now["patterns"][assigned];
                    if edit["value"]["variation_of"] == parent && live.is_object() {
                        if current.is_some() && assigned != id {
                            blocked = Some("Pattern ID already in use.");
                            continue;
                        }
                        if merged_from
                            .replace(assigned)
                            .is_some_and(|prior| prior != assigned)
                        {
                            blocked=Some("The proposed pattern combines distinct local variations. Compare them separately.");
                            continue;
                        }
                        edit["value"] =
                            merge_copy(previously, live, &source["patterns"][id], &mut conflicts)?;
                        conflict = !conflicts.is_empty();
                    } else if live != previously {
                        blocked = Some(
                            "The shared pattern was edited. Review this independent replacement.",
                        );
                    }
                }
            } else if path[3] == "events" {
                let mut visited = BTreeSet::new();
                for (key, p) in start["placements"].as_object().into_iter().flatten() {
                    if p["pattern"] != id || source["placements"][key]["pattern"] != id {
                        continue;
                    }
                    let Some(other) = now["placements"][key]["pattern"].as_str() else {
                        continue;
                    };
                    if other == id || !visited.insert(other) {
                        continue;
                    }
                    if now["patterns"][other]["variation_of"] != id
                        || at(base, &patterns(other)).is_some()
                    {
                        conflicts.push(json!(["playlist", "placements", key, "pattern"]));
                        continue;
                    }
                    let mut propagated = edit.clone();
                    propagated["path"][2] = json!(other);
                    let existing = at(target, &propagated["path"]);
                    if existing == edit.get("value") {
                        continue;
                    }
                    if existing != old {
                        conflicts.push(propagated["path"].clone());
                    }
                    also.push(propagated);
                }
            }
        }
        if current == edit.get("value") && also.is_empty() && blocked.is_none() {
            continue;
        }
        conflict |= !conflicts.is_empty() || blocked.is_some();
        choices.push(json!({"edit":edit,"base":old,"current":current,"conflict":conflict,"conflicts":conflicts,"blocked":blocked,"also":also}));
    }
    // Never leave a newly copied row unattached by accepting only one
    // half of a decision. All required indices refer to this exact pair
    // of verified revisions and are recomputed again during adoption.
    for i in 0..choices.len() {
        let path = &choices[i]["edit"]["path"];
        if path[0] != "playlist"
            || path[1] != "patterns"
            || path.as_array().unwrap().len() != 3
            || !choices[i]["base"].is_null()
        {
            continue;
        }
        let id = path[2].clone();
        let mut group = vec![i];
        for (j, row) in choices.iter().enumerate() {
            let p = &row["edit"]["path"];
            let v = &row["edit"]["value"];
            if p[0] == "playlist"
                && p[1] == "placements"
                && ((p[3] == "pattern" && *v == id) || v["pattern"] == id)
            {
                group.push(j);
            }
        }
        if group.len() > 1 {
            for &index in &group {
                choices[index]["requires"] = json!(group);
            }
        }
    }
    // An event may be edited on the last linked occurrence after its
    // companions were detached. Applying that field to the original pattern
    // alone would also edit the companions. Require the detachments in this
    // direction only. Selecting a detached copy alone stays meaningful.
    let mut detachments = std::collections::BTreeMap::<String, BTreeSet<usize>>::new();
    for (i, row) in choices.iter().enumerate() {
        let p = &row["edit"]["path"];
        if p[0] != "playlist" || p[1] != "placements" || !(p[3].is_null() || p[3] == "pattern") {
            continue;
        }
        let key = p[2].as_str().context("Placement ID")?;
        if let Some(id) = now["placements"][key]["pattern"].as_str() {
            if source["placements"][key]["pattern"] != id {
                let group = detachments.entry(id.to_owned()).or_default();
                group.insert(i);
                group.extend(
                    row["requires"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                        .map(|n| n as usize),
                );
            }
        }
    }
    for row in &mut choices {
        let p = &row["edit"]["path"];
        if p[0] == "playlist" && p[1] == "patterns" && !p[3].is_null() {
            if let Some(indices) = p[2].as_str().and_then(|id| detachments.get(id)) {
                row["requires"] = json!(indices);
                row["scope_warning"]=json!("Select the indicated placement changes too, to keep this edit off the other repeats.");
            }
        }
    }
    // Treat the recipe, media, editable track and any newly introduced
    // inputs as one decision. Nested prints may depend on each other.
    for (id, recipe) in incoming["playlist"]["recipes"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if base["playlist"]["recipes"].get(id).is_some() {
            continue;
        }
        let mut group = BTreeSet::new();
        for (j, row) in choices.iter().enumerate() {
            let p = &row["edit"]["path"];
            let input = p[0] == "takes"
                && row["edit"]["value"]
                    .as_str()
                    .is_some_and(|name| recipe["inputs"].get(name).is_some());
            let media = matches!(p[0].as_str(), Some("takes" | "clips" | "tracks")) && p[1] == *id;
            let detail = p[0] == "playlist"
                && matches!(p[1].as_str(), Some("lanes" | "recipes"))
                && (p[2].is_null() || p[2] == *id);
            if media || detail || input {
                group.insert(j);
                group.extend(
                    row["requires"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_u64().map(|n| n as usize)),
                );
            }
        }
        for &index in &group {
            choices[index]["requires"] = json!(group);
        }
    }
    Ok(choices)
}

// Listening prompts only. Compare changed pitched parts, excluding pads and
// unchanged common accompaniment. Bound work even for dense unison stacks.
fn listen_for(base: &Value, here: &Value, there: &Value) -> Result<Vec<String>> {
    use ep::playlist::Playlist;
    if !base["playlist"].is_object() {
        return Ok(vec![]);
    }
    let original = Playlist::read(base)?;
    type Sounding = (u64, u64, u8, String, String);
    let changed = |score: &Value| -> Result<Vec<Sounding>> {
        let list = Playlist::read(score)?;
        let mut notes = vec![];
        for (id, place) in &list.placements {
            let pattern = &list.patterns[&place.pattern];
            if list.samplers.contains_key(&pattern.instrument) {
                continue;
            }
            let prior = original.placements.get(id);
            for (key, n) in &pattern.events {
                if prior.is_some_and(|p| p.tick == place.tick)
                    && prior
                        .and_then(|p| original.patterns.get(&p.pattern))
                        .is_some_and(|p| {
                            p.instrument == pattern.instrument && p.events.get(key) == Some(n)
                        })
                {
                    continue;
                }
                let at = place.tick.saturating_add(n.tick);
                notes.push((
                    at,
                    at.saturating_add(n.duration),
                    n.pitch,
                    pattern.instrument.clone(),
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
    for (a, b, p, inst, key) in left {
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
            if *d > a && inst != *other && matches!(p.abs_diff(*q) % 12, 1 | 6 | 11) {
                hints.push(format!(
                    "Tick {} · {key} ({p}) against {name} ({q}) · listen for tension",
                    a.max(*c)
                ));
            }
        }
    }
    Ok(hints)
}
