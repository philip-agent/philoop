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
    pub(crate) fn compare_take(&self, view: &Value, cmd: &Value, actor: &str) -> Result<Value> {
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
        let mut choices = vec![];
        for edit in ep::difference(&base["score"], &source["score"]) {
            let p = &edit["path"];
            let old = at(&base["score"], p);
            let current = at(&view["score"], p);
            if current == edit.get("value") {
                continue;
            }
            let conflict = old != current;
            choices.push(json!({"edit":edit,"base":old,"current":current,"conflict":conflict}));
        }
        let report = json!({"token":token,"name":name,"identity":link["identity"],"source":revision,"origin":source["origin"],"choices":choices});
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
        let mut req = json!({"op":"edit","actor":actor,"expected":token,"edits":edits,"playable":true,"files":{}});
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
            let checked = ep::project_with_registry(path, req.clone(), self.grants.registry())?;
            req["op"] = json!("adopt");
            req["checked"] = checked["digest"].clone();
        }
        snapshot(&other, Some(revision))?;
        ep::project_with_registry(path, req, self.grants.registry())
    }
}
