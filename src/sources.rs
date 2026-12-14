//! Build only the bytes explicitly approved by a caller. Stage the whole
//! request in memory. Adoption takes an opaque ticket, never replacement edits.
use super::*;

pub(crate) struct Proposal {
    ticket: String,
    request: Value,
    identities: Vec<String>,
    draft: PathBuf,
}
pub fn read(view: &Value, root: &Path, cmd: &Value) -> Result<Value> {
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
            if node["op"] == "python" {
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
            items.push(json!({"id":id,"kind":kind,"node":data}));
        }
    }
    Ok(
        json!({"sources":items,"offset":view["offset"],"digest":view["digest"],"can_undo":view["can_undo"],"can_redo":view["can_redo"],"token":view["token"],"tracks":view["score"]["tracks"],"authorizations":view["authorizations"]}),
    )
}
impl Desk {
    pub(crate) fn propose(&mut self, cmd: &Value) -> Result<Value> {
        self.pending = None;
        let path = self.path()?.to_owned();
        let draft = path.with_file_name(format!("roomful-{}.draft.json", Uuid::new_v4()));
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
        let pending = self
            .build(cmd, &path, &draft)
            .with_context(|| format!("Draft retained at {}", draft.display()))?;
        let response = json!({"ticket":pending.ticket,"checked":pending.request["checked"],"identities":pending.identities,"draft":draft,"status":"Checked complete revision"});
        self.pending = Some(pending);
        if cmd["op"] == "change" {
            return self.adopt(&json!({"ticket":response["ticket"],"token":cmd["token"]}));
        }
        Ok(response)
    }
    fn build(&self, cmd: &Value, path: &Path, draft: &Path) -> Result<Proposal> {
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
            let mut request = json!({"op":"build","expected":token,"spec":item["spec"],"id":field(item,"id")?,
                "authorized_digest":field(item,"authorized_digest")?});
            for k in ["voices", "release", "params", "dependencies", "kind"] {
                if let Some(value) = item.get(k) {
                    request[k] = value.clone()
                }
            }
            let built = ep::project(path, request)?;
            let candidate = &built["candidate"];
            let id = field(&candidate["node"], "identity")?;
            registry.authorize(id);
            identities.push(id.to_owned());
            candidates.push(candidate.clone());
        }
        let mut request = json!({"op":"check","expected":token,"actor":"author","candidates":candidates,
            "edits":cmd.get("edits").cloned().unwrap_or(json!([]))});
        // Endpin resolves the final score (including simultaneous edits), then
        // runs the same 128-frame Manual engine as desktop Play through the end.
        let checked = ep::project_with_registry(path, request.clone(), registry)?;
        request["checked"] = json!(field(&checked, "digest")?);
        Ok(Proposal {
            ticket: Uuid::new_v4().to_string(),
            request,
            identities,
            draft: draft.to_owned(),
        })
    }
    pub(crate) fn adopt(&mut self, cmd: &Value) -> Result<Value> {
        let mut proposal = self.pending.take().context("Check the draft again")?;
        ensure!(
            cmd["ticket"] == proposal.ticket && cmd["token"] == proposal.request["expected"],
            "Draft or song changed"
        );
        let mut registry = self.grants.registry();
        for id in &proposal.identities {
            registry.authorize(id);
        }
        // Save an immutable comparison before any redo branch can be replaced.
        let previous = proposal.draft.with_extension("revision.json");
        ep::project(
            self.path()?,
            json!({"op":"publish","expected":cmd["token"],"out":previous}),
        )?;
        proposal.request["op"] = json!("adopt");
        let saved = ep::project_with_registry(self.path()?, proposal.request, registry)
            .with_context(|| format!("Draft retained at {}", proposal.draft.display()))?;
        for id in &proposal.identities {
            self.grants.allow(id)?
        }
        Ok(
            json!({"token":saved["token"],"checked":saved["digest"],"previous":previous,"identities":proposal.identities,"draft":proposal.draft,"status":"Saved checked processor revision"}),
        )
    }
}
