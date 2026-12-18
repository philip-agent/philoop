//! Build only the bytes explicitly approved by a caller. Stage the whole
//! request in memory. Adoption takes an opaque ticket, never replacement edits.
use super::*;

pub(crate) struct Proposal {
    ticket: String,
    request: Value,
    identities: Vec<String>,
    draft: PathBuf,
    source_files: Vec<PathBuf>,
}
pub fn read(view: &Value, path: &Path, cmd: &Value) -> Result<Value> {
    let root = path.parent().context("Missing folder")?;
    let mut items = vec![];
    for kind in ["instruments", "effects"] {
        for (id, node) in view["score"][kind].as_object().into_iter().flatten() {
            if cmd.get("kind").is_some_and(|v| v != kind) || cmd.get("id").is_some_and(|v| v != id)
            {
                continue;
            }
            let mut data = node.clone();
            data.as_object_mut()
                .context("Invalid declaration")?
                .remove("artifact");
            if node["op"] == "native" {
                let file = field(node, "source")?;
                let path = root.join(file).canonicalize()?;
                ensure!(
                    path.starts_with(root) && path.is_file(),
                    "Source outside workspace"
                );
                let mut bytes = vec![];
                fs::File::open(path)?
                    .take(4 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)?;
                ensure!(
                    bytes.len() <= 4 * 1024 * 1024
                        && view["files"][file] == format!("{:x}", Sha256::digest(&bytes)),
                    "Check the source size or identity"
                );
                data["text"] = json!(String::from_utf8(bytes)?);
            }
            let mut item = json!({"id":id,"kind":kind,"node":data});
            if node["op"] == "processor" {
                item["recipe"] = node["artifact"]["recipe"].clone();
                item["artifact_digest"] = node["artifact"]["digest"].clone();
                // A single-source request also returns Philoop’s complete
                // review. Avoid re-reading the workspace for every menu row.
                if cmd["id"] == *id && cmd["kind"] == kind {
                    let review = music::project(
                        path,
                        json!({"op":"source","expected":cmd["token"],"kind":kind,"id":id,"offset":cmd.get("offset").cloned().unwrap_or(json!(0))}),
                    )?;
                    ensure!(
                        review["digest"] == view["digest"]
                            && review["identity"] == node["identity"],
                        "Source changed during review"
                    );
                    item["review"] = review;
                }
            }
            items.push(item);
        }
    }
    ensure!(
        cmd.get("id").is_none() || !items.is_empty(),
        "Unknown source"
    );
    let mut differences = vec![];
    if cmd["offset"].as_i64().is_some_and(|n| n != 0) {
        let current = snapshot(path, Some(field(cmd, "token")?))?;
        for edit in music::difference(&current["score"], &view["score"]) {
            let p = &edit["path"];
            if p[0] != "playlist" {
                continue;
            }
            let parts = p
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap())
                .collect::<Vec<_>>();
            let old = parts.iter().fold(&current["score"], |v, k| &v[*k]);
            let mut repeats = BTreeSet::new();
            if p[1] == "patterns" {
                for score in [&current["score"], &view["score"]] {
                    for (id, row) in score["playlist"]["placements"]
                        .as_object()
                        .into_iter()
                        .flatten()
                    {
                        if row["pattern"] == p[2] {
                            repeats.insert(id);
                        }
                    }
                }
            }
            differences.push(format!(
                "{}   {old} → {}   {repeats:?}",
                parts.join("/"),
                edit["value"]
            ));
        }
        for kind in [
            "instruments",
            "effects",
            "tracks",
            "notes",
            "clips",
            "regions",
            "takes",
            "tempo",
            "meter",
        ] {
            let (a, b) = (&current["score"][kind], &view["score"][kind]);
            if a == b {
                continue;
            }
            let keys = [a, b]
                .into_iter()
                .flat_map(|v| v.as_object().into_iter().flat_map(|m| m.keys()))
                .collect::<BTreeSet<_>>();
            if keys.is_empty() {
                differences.push(format!("{kind}   {a} → {b}"))
            }
            for id in keys {
                if a[id] == b[id] {
                    continue;
                }
                let summary = |v: &Value| {
                    if v["op"] == "processor" {
                        format!(
                            "{}   {}   voices {}   release {}",
                            v["identity"], v["params"], v["voices"], v["release"]
                        )
                    } else {
                        v.to_string()
                    }
                };
                differences.push(format!(
                    "{kind}/{id}   {} → {}",
                    summary(&a[id]),
                    summary(&b[id])
                ));
            }
        }
    }
    Ok(
        json!({"sources":items,"differences":differences,"offset":view["offset"],"digest":view["digest"],"can_inspect_previous":view["can_inspect_previous"],"can_inspect_next":view["can_inspect_next"],"token":view["token"],"tracks":view["score"]["tracks"],"authorizations":view["authorizations"]}),
    )
}
impl Desk {
    pub(crate) fn propose(&mut self, cmd: &Value, desktop: bool) -> Result<Value> {
        self.pending = None;
        let path = self.path()?.to_owned();
        let draft = path.with_file_name(format!("philoop-{}.draft.json", Uuid::new_v4()));
        // Keep the musician's exact input on compile, validation and CAS errors.
        // Never store a capability or silently execute a recovered draft.
        let mut specs = cmd
            .get("processors")
            .cloned()
            .unwrap_or_else(|| json!([cmd]));
        for spec in specs.as_array_mut().context("Expected processors")? {
            spec.as_object_mut()
                .context("Expected a declaration")?
                .remove("authorized_digest");
        }
        fresh(
            &draft,
            &serde_json::to_vec_pretty(
                &json!({"processors":specs,"token":cmd["token"],"edits":cmd["edits"]}),
            )?,
        )?;
        let source_files = typed::retain(&draft, specs.as_array().unwrap())
            .with_context(|| format!("Draft retained at {}", draft.display()))?;
        let pending = self
            .build(cmd, &path, &draft, desktop, source_files)
            .with_context(|| format!("Draft retained at {}", draft.display()))?;
        let response = json!({"ticket":pending.ticket,"checked":pending.request["checked"],"identities":pending.identities,"draft":draft,"source_files":pending.source_files,"status":"Checked complete revision"});
        self.pending = Some(pending);
        if cmd["op"] == "change" {
            return self.adopt(&json!({"ticket":response["ticket"],"token":cmd["token"]}));
        }
        Ok(response)
    }
    fn build(
        &self,
        cmd: &Value,
        path: &Path,
        draft: &Path,
        desktop: bool,
        source_files: Vec<PathBuf>,
    ) -> Result<Proposal> {
        self.view(cmd)?;
        let token = field(cmd, "token")?;
        let specs = match cmd.get("processors") {
            Some(v) => v.as_array().context("Missing processors")?.as_slice(),
            None => std::slice::from_ref(cmd),
        };
        ensure!(!specs.is_empty(), "Select a processor");
        let mut candidates = vec![];
        let mut identities = vec![];
        let mut registry = self.grants.registry();
        for item in specs {
            if let Some(message) = item["validation_error"].as_str() {
                bail!("{message}")
            }
            let mut request = json!({"op":"build","expected":token,"spec":item["spec"],"id":field(item,"id")?,
                "authorized_digest":field(item,"authorized_digest")?});
            for k in [
                "voices",
                "release",
                "params",
                "dependencies",
                "kind",
                "previous",
            ] {
                if let Some(value) = item.get(k) {
                    request[k] = value.clone()
                }
            }
            let built = music::project(path, request).map_err(|e| typed::diagnostic(item, e))?;
            let candidate = &built["candidate"];
            let id = field(&candidate["node"], "identity")?;
            registry.authorize(id);
            identities.push(id.to_owned());
            candidates.push(candidate.clone());
        }
        let actor = if desktop { "musician" } else { "agent" };
        let mut request = json!({"op":"check","expected":token,"actor":actor,"candidates":candidates,
            "edits":cmd.get("edits").cloned().unwrap_or(json!([]))});
        // Philoop resolves the final score (including simultaneous edits), then
        // runs the same 128-frame Manual engine as desktop Play through the end.
        let checked = music::project_with_registry(path, request.clone(), registry)?;
        request["checked"] = json!(field(&checked, "digest")?);
        Ok(Proposal {
            ticket: Uuid::new_v4().to_string(),
            request,
            identities,
            draft: draft.to_owned(),
            source_files,
        })
    }
    pub(crate) fn adopt(&mut self, cmd: &Value) -> Result<Value> {
        ensure!(
            cmd.as_object().is_some_and(|m| m
                .keys()
                .all(|k| matches!(k.as_str(), "token" | "ticket" | "op" | "checked"))),
            "Adoption accepts only the original token, ticket and checked digest"
        );
        let mut proposal = self.pending.take().context("Check the draft again")?;
        ensure!(
            cmd["ticket"] == proposal.ticket
                && cmd["token"] == proposal.request["expected"]
                && cmd
                    .get("checked")
                    .is_none_or(|d| d == &proposal.request["checked"]),
            "Draft or song changed"
        );
        let mut registry = self.grants.registry();
        for id in &proposal.identities {
            registry.authorize(id);
        }
        // Save an immutable comparison before any redo branch can be replaced.
        let previous = proposal.draft.with_extension("revision.json");
        music::project(
            self.path()?,
            json!({"op":"publish","expected":cmd["token"],"out":previous}),
        )?;
        proposal.request["op"] = json!("adopt");
        let saved = music::project_with_registry(self.path()?, proposal.request, registry)
            .with_context(|| format!("Draft retained at {}", proposal.draft.display()))?;
        for id in &proposal.identities {
            self.grants.allow(id)?
        }
        Ok(
            json!({"token":saved["token"],"changed":saved["token"]!=cmd["token"],"reversible":saved["reversible"],"checked":saved["digest"],"previous":previous,"identities":proposal.identities,"draft":proposal.draft,"source_files":proposal.source_files,"status":"Saved checked processor revision"}),
        )
    }
}
