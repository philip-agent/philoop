//! Headless PACT & OAC authoring operations shared by CLI, MCP, and Desktop:
//! - `pact_compile`: zero-install pure-Rust DSP compilation with structured diagnostics
//! - `stage_bundle`: compile or load a `.pact` bundle and stage it under `Plugins/`
//! - `plugin_inspect`: unified OAC manifest, params, state & View inspection across PACT/CLAP/VST3
//! - `plugin_set`: validated parameter & structured JSON state edits (atomic Undo/Redo)
//! - `plugin_tool`: execute a semantic OAC/PACT tool and persist state (atomic Undo/Redo)
//! - `plugin_view`: pin/switch an OAC modular `ViewSpec` or revert to host Stock UI
//! - `save_plugin`: save a PACT instrument/effect to the User Library or export a `.pact` file
use crate::{arrangement::key, field, hash, song_file};
use anyhow::{bail, ensure, Context, Result};
use philoop_engine::{
    oac,
    pact::{
        self, lang,
        spec::{FaceplateSpec, PluginBundle, PluginCategory, ViewSpec},
    },
};
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

fn attach_faceplate(bundle: &mut PluginBundle, raw_ui: Option<&Value>) -> Result<()> {
    let Some(raw) = raw_ui.filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let fp: FaceplateSpec = serde_json::from_value(raw.clone())
        .context("Invalid PACT monolithic faceplate (pact_ui)")?;
    fp.validate(&bundle.manifest)
        .map_err(|e| anyhow::anyhow!("Invalid PACT monolithic faceplate: {e}"))?;
    bundle.ui = Some(fp);
    Ok(())
}

/// Compile PACT DSP source with zero external toolchains.
/// Accepts optional `pact_ui` (monolithic `FaceplateSpec`) to embed inside the
/// portable `.pact` bundle. Returns `{ok: true, manifest, has_monolithic_ui,
/// views, wasm_bytes, wasm_sha256, bundle}` on success or `{ok: false,
/// diagnostics: [...]}` on compiler errors so agents can self-correct in one pass.
pub fn compile_op(cmd: &Value) -> Result<Value> {
    let source = field(cmd, "source")?;
    match lang::compile(source) {
        Ok(mut out) => {
            attach_faceplate(
                &mut out.bundle,
                cmd.get("pact_ui").or_else(|| cmd.get("ui")),
            )?;
            // Also verify the Cranelift JIT engine accepts the compiled binary.
            let _ = pact::shared_engine()?.compile_bundle(&out.bundle)?;
            Ok(json!({
                "ok": true,
                "manifest": out.manifest,
                "has_monolithic_ui": out.bundle.ui.is_some(),
                "views": out.views,
                "wasm_bytes": out.wasm.len(),
                "wasm_sha256": out.bundle.wasm_sha256,
                "bundle": out.bundle,
            }))
        }
        Err(diag) => Ok(json!({
            "ok": false,
            "diagnostics": diag.diagnostics,
        })),
    }
}

pub struct StagedBundle {
    pub bundle: PluginBundle,
    pub copy: Option<tempfile::NamedTempFile>,
    pub rel_path: String,
    pub pin: String,
}

/// Compile inline `source` or load/verify `file`, optionally attach a bespoke
/// monolithic `pact_ui` faceplate, serialize the `.pact` bundle, and choose a
/// deduplicated `Plugins/<slug>.pact` relative path inside the song.
pub fn stage_bundle(
    root: &Path,
    files: &Value,
    folders: &[&Path],
    source: Option<&str>,
    file: Option<&Path>,
    pact_ui: Option<&Value>,
) -> Result<StagedBundle> {
    ensure!(
        source.is_some() ^ file.is_some(),
        "Provide either pact_source or pact_file"
    );
    let mut bundle = if let Some(src) = source {
        match lang::compile(src) {
            Ok(out) => out.bundle,
            Err(diag) => {
                bail!("PACT compile failed:\n{diag}");
            }
        }
    } else {
        pact::load_bundle(file.unwrap())?
    };
    attach_faceplate(&mut bundle, pact_ui)?;

    // Verify the bundle compiles cleanly in Cranelift JIT before committing to a song.
    pact::shared_engine()?.compile_bundle(&bundle)?;

    let bytes = serde_json::to_vec(&bundle)?;
    let mut temp = song_file(root)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    let pin = hash(temp.path())?;

    let pins = files.as_object();
    if let Some((existing, _)) = pins.into_iter().flatten().find(|(name, digest)| {
        digest.as_str() == Some(pin.as_str())
            && folders
                .first()
                .is_some_and(|song| song.join(name.as_str()).is_file())
    }) {
        return Ok(StagedBundle {
            bundle,
            copy: None,
            rel_path: existing.clone(),
            pin,
        });
    }

    let slug = key(&bundle.manifest.name, "plugin", |_| false);
    let taken = |name: &str| {
        pins.into_iter()
            .flatten()
            .any(|(pinned, _)| pinned.eq_ignore_ascii_case(name))
            || folders
                .iter()
                .any(|folder| folder.join(name).symlink_metadata().is_ok())
    };
    let rel_path = (1..)
        .map(|n| match n {
            1 => format!("Plugins/{slug}.pact"),
            n => format!("Plugins/{slug}_{n}.pact"),
        })
        .find(|name| !taken(name))
        .unwrap();

    Ok(StagedBundle {
        bundle,
        copy: Some(temp),
        rel_path,
        pin,
    })
}

/// Build the initial `score["instruments"][id]` or `score["effects"][id]` JSON
/// declaration for a newly staged PACT bundle.
pub fn node_spec(
    rel_path: &str,
    bundle: &PluginBundle,
    initial_params: Option<&Value>,
    initial_state: Option<&Value>,
) -> Result<Value> {
    let compiled = pact::shared_engine()?.compile_bundle(bundle)?;
    let mut inst = compiled.instantiate(48_000.0, 128, None, None)?;
    pact::apply_bundle_and_spec_state(&mut inst, bundle, initial_state, initial_params)?;

    let mut params = serde_json::Map::new();
    let specs = inst.manifest().params.clone();
    for p in &specs {
        let val = inst.get_param(p.id)?;
        params.insert(p.key.clone(), json!(val));
    }
    let state = inst.get_state()?;

    let mut spec = json!({
        "op": "pact",
        "files": { "bundle": rel_path },
        "params": Value::Object(params),
        "state": state,
    });
    // When a bundle ships a monolithic faceplate (`ui`), load it deterministically
    // without setting an OAC view override. Legacy bundles without `ui` that still
    // ship bundled OAC `views` default to their first view for backwards compatibility.
    if bundle.ui.is_none() {
        if let Some(first_view) = bundle.views.first() {
            spec["view"] = json!(first_view.id);
        }
    }
    Ok(spec)
}

/// Resolve `(collection, id, spec)` for either `channel` or `effect` in `cmd`.
fn resolve_target<'a>(score: &'a Value, cmd: &Value) -> Result<(&'static str, String, &'a Value)> {
    let channel = cmd.get("channel").and_then(Value::as_str);
    let effect = cmd.get("effect").and_then(Value::as_str);
    match (channel, effect) {
        (Some(id), None) => {
            let spec = score["instruments"]
                .get(id)
                .with_context(|| format!("Unknown instrument channel {id}"))?;
            Ok(("instruments", id.to_owned(), spec))
        }
        (None, Some(id)) => {
            let spec = score["effects"]
                .get(id)
                .with_context(|| format!("Unknown effect {id}"))?;
            Ok(("effects", id.to_owned(), spec))
        }
        _ => bail!("Specify either channel or effect"),
    }
}

fn load_verified_bundle(root: &Path, view: &Value, spec: &Value) -> Result<PluginBundle> {
    ensure!(
        spec["op"] == "pact",
        "Target is not a PACT instrument or effect"
    );
    let rel = spec["files"]["bundle"]
        .as_str()
        .context("Missing PACT bundle path")?;
    let expected = view["files"][rel]
        .as_str()
        .with_context(|| format!("Missing workspace pin for {rel}"))?;
    let full = root.join(rel).canonicalize()?;
    ensure!(full.starts_with(root), "PACT bundle escapes workspace");
    ensure!(
        hash(&full)? == expected,
        "Workspace PACT bundle changed: {rel}"
    );
    pact::load_bundle(&full)
}

/// Inspect any PACT channel/effect in the open song OR probe a local CLAP/VST3
/// plugin path, returning a unified OAC inspection document.
pub fn inspect_op(root: Option<&Path>, view: Option<&Value>, cmd: &Value) -> Result<Value> {
    if let Some(raw_path) = cmd.get("plugin_path").and_then(Value::as_str) {
        let index = cmd.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
        let desc = philoop_engine::plugin::probe(Path::new(raw_path), index)?;
        let manifest = oac::manifest_from_plugin(&desc);
        let auto_view = oac::auto_view(&manifest);
        return Ok(json!({
            "format": desc.format.as_str(),
            "redistributable": false,
            "manifest": manifest,
            "views": [],
            "active_view": Value::Null,
            "stock_ui": true,
            "auto_view": auto_view,
            "native": desc.to_probe_json(),
        }));
    }

    let root = root.context("Open a workspace first")?;
    let view = view.context("Open a workspace first")?;
    let (collection, id, spec) = resolve_target(&view["score"], cmd)?;
    let bundle = load_verified_bundle(root, view, spec)?;
    let mut report = pact::inspect_bundle(&bundle, spec.get("state"), spec.get("params"))?;
    let has_monolithic = bundle.ui.is_some();
    let (ui_mode, active_view) = match spec.get("view") {
        Some(Value::String(vid)) if vid == "stock" => ("stock", Value::Null),
        Some(Value::String(vid)) => match bundle.views.iter().find(|v| v.id == *vid) {
            Some(v) => ("agent_oac", serde_json::to_value(v)?),
            None => (
                if has_monolithic {
                    "monolithic"
                } else {
                    "stock"
                },
                Value::Null,
            ),
        },
        Some(obj @ Value::Object(_)) => ("agent_oac", obj.clone()),
        _ => (
            if has_monolithic {
                "monolithic"
            } else {
                "stock"
            },
            Value::Null,
        ),
    };
    let auto = oac::auto_view(&bundle.manifest);
    report["collection"] = json!(collection);
    report["id"] = json!(id);
    report["has_monolithic_ui"] = json!(has_monolithic);
    report["ui_mode"] = json!(ui_mode);
    report["active_view"] = active_view;
    report["stock_ui"] = json!(ui_mode == "stock");
    report["auto_view"] = serde_json::to_value(&auto)?;
    Ok(report)
}

/// Plan atomic score edits for `plugin_set` (validated parameter & state updates).
pub fn set_edits(root: &Path, view: &Value, cmd: &Value) -> Result<Vec<Value>> {
    let (collection, id, spec) = resolve_target(&view["score"], cmd)?;
    let bundle = load_verified_bundle(root, view, spec)?;
    let new_params = cmd.get("params").filter(|v| !v.is_null());
    let new_state = cmd.get("state").filter(|v| !v.is_null());
    ensure!(
        new_params.is_some() || new_state.is_some(),
        "Provide params and/or state to update"
    );

    // Validate parameter keys up front so typos fail loudly instead of silently ignoring.
    if let Some(map) = new_params.and_then(Value::as_object) {
        for k in map.keys() {
            let ok = bundle.manifest.param_by_key(k).is_some()
                || k.parse::<u32>()
                    .ok()
                    .is_some_and(|pid| bundle.manifest.param_by_id(pid).is_some());
            ensure!(ok, "Unknown parameter {k:?} on {}", bundle.manifest.name);
        }
    } else if new_params.is_some() {
        bail!("params must be an object");
    }

    let compiled = pact::shared_engine()?.compile_bundle(&bundle)?;
    let mut inst = compiled.instantiate(48_000.0, 128, None, None)?;
    pact::apply_bundle_and_spec_state(&mut inst, &bundle, spec.get("state"), spec.get("params"))?;
    pact::apply_spec_state(&mut inst, new_state, new_params)?;

    let next_state = inst.get_state()?;
    let mut next_params = serde_json::Map::new();
    let specs = inst.manifest().params.clone();
    for p in &specs {
        let val = inst.get_param(p.id)?;
        next_params.insert(p.key.clone(), json!(val));
    }

    Ok(vec![
        json!({"path": [collection, id, "params"], "value": Value::Object(next_params)}),
        json!({"path": [collection, id, "state"], "value": next_state}),
    ])
}

/// Run a semantic OAC/PACT tool and return `(tool_reply, updated_state, score_edits)`.
pub fn tool_edits(root: &Path, view: &Value, cmd: &Value) -> Result<(Value, Value, Vec<Value>)> {
    let (collection, id, spec) = resolve_target(&view["score"], cmd)?;
    let bundle = load_verified_bundle(root, view, spec)?;
    let tool = field(cmd, "tool")?;
    let args = cmd.get("arguments").cloned().unwrap_or_else(|| json!({}));
    ensure!(args.is_object(), "tool arguments must be a JSON object");
    let (reply, next_state, next_params) =
        pact::invoke_bundle_tool(&bundle, spec.get("state"), spec.get("params"), tool, &args)?;
    let edits = vec![
        json!({"path": [collection, id, "params"], "value": Value::Object(next_params)}),
        json!({"path": [collection, id, "state"], "value": next_state.clone()}),
    ];
    Ok((reply, next_state, edits))
}

/// Manage an agent OAC dynamic View on a PACT channel or effect:
/// - `clear: true`: clear any agent OAC View and return to the plugin's default UI
///   (its monolithic faceplate if present, otherwise Philoop's Stock UI).
/// - `stock: true`: switch to Philoop's Stock UI (all parameters).
/// - `view`: validate and pin an agent-composed OAC `ViewSpec` micro-surface.
/// - `view_id`: select a legacy bundled view ID if present.
pub fn view_edits(root: &Path, view: &Value, cmd: &Value) -> Result<Vec<Value>> {
    let (collection, id, spec) = resolve_target(&view["score"], cmd)?;
    let bundle = load_verified_bundle(root, view, spec)?;
    if cmd["clear"] == true {
        if spec.get("view").is_some() {
            return Ok(vec![json!({"path": [collection, id, "view"]})]);
        }
        return Ok(vec![]);
    }
    if cmd["stock"] == true {
        if bundle.ui.is_some() {
            if spec.get("view") != Some(&json!("stock")) {
                return Ok(vec![
                    json!({"path": [collection, id, "view"], "value": "stock"}),
                ]);
            }
            return Ok(vec![]);
        }
        if spec.get("view").is_some() {
            return Ok(vec![json!({"path": [collection, id, "view"]})]);
        }
        return Ok(vec![]);
    }
    if let Some(vid) = cmd.get("view_id").and_then(Value::as_str) {
        ensure!(
            bundle.views.iter().any(|v| v.id == vid),
            "Unknown bundled view_id {vid:?} on {}",
            bundle.manifest.name
        );
        return Ok(vec![
            json!({"path": [collection, id, "view"], "value": vid}),
        ]);
    }
    if let Some(raw_view) = cmd.get("view") {
        let parsed: ViewSpec =
            serde_json::from_value(raw_view.clone()).context("Invalid OAC ViewSpec")?;
        oac::validate_view(&bundle.manifest, &parsed)?;
        return Ok(vec![
            json!({"path": [collection, id, "view"], "value": parsed}),
        ]);
    }
    bail!("Specify clear: true, stock: true, view_id, or view (OAC ViewSpec)")
}

pub fn ensure_instrument(bundle: &PluginBundle) -> Result<()> {
    ensure!(
        bundle.manifest.category == PluginCategory::Instrument,
        "PACT core {:?} is {:?}, expected an instrument for add_channel",
        bundle.manifest.name,
        bundle.manifest.category
    );
    Ok(())
}

pub fn ensure_effect(bundle: &PluginBundle) -> Result<()> {
    ensure!(
        bundle.manifest.category != PluginCategory::Instrument,
        "PACT core {:?} is an instrument; add it via add_channel instead of add_effect",
        bundle.manifest.name
    );
    Ok(())
}

/// Save a PACT instrument or effect from the open song into the producer's
/// User Library (`PHILOOP_HOME/Plugins`, or `library_dir`) or export it to an
/// explicit `.pact` `path`. When `bake_state` is `true` (default), current
/// parameter settings and structured JSON state are baked into the bundle's
/// `default_state` and `manifest.params[*].default` so the plugin opens with
/// those exact dialed-in settings in any future project.
pub fn save_op(root: &Path, view: &Value, cmd: &Value) -> Result<Value> {
    let (collection, id, spec) = resolve_target(&view["score"], cmd)?;
    let mut bundle = load_verified_bundle(root, view, spec)?;

    let old_name = bundle.manifest.name.clone();
    if let Some(raw_name) = cmd.get("name").and_then(Value::as_str) {
        let trimmed = raw_name.trim();
        ensure!(!trimmed.is_empty(), "Plugin name cannot be empty");
        bundle.manifest.name = trimmed.to_owned();
        if let Some(hdr) = bundle.ui.as_mut().and_then(|ui| ui.header.as_mut()) {
            if hdr.title.eq_ignore_ascii_case(&old_name) {
                let all_upper = hdr.title.chars().any(|c| c.is_ascii_alphabetic())
                    && hdr.title.chars().all(|c| !c.is_ascii_lowercase());
                hdr.title = if all_upper {
                    trimmed.to_uppercase()
                } else {
                    trimmed.to_owned()
                };
            }
        }
    }

    let bake_state = cmd
        .get("bake_state")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if bake_state {
        let compiled = pact::shared_engine()?.compile_bundle(&bundle)?;
        let mut inst = compiled.instantiate(48_000.0, 128, None, None)?;
        pact::apply_bundle_and_spec_state(
            &mut inst,
            &bundle,
            spec.get("state"),
            spec.get("params"),
        )?;
        let baked = inst.get_state()?;
        for p in &mut bundle.manifest.params {
            if let Ok(val) = inst.get_param(p.id) {
                p.default = val.clamp(p.min, p.max);
            }
        }
        bundle.default_state = Some(baked);
    }

    bundle
        .decode_wasm()
        .map_err(|e| anyhow::anyhow!("Invalid PACT bundle: {e}"))?;

    let overwrite = cmd
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let explicit_path = cmd
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (dest, to_library) = if let Some(raw_path) = explicit_path {
        let mut dest = PathBuf::from(raw_path);
        let has_pact_ext = dest
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pact"));
        if !has_pact_ext {
            let mut os = dest.into_os_string();
            os.push(".pact");
            dest = PathBuf::from(os);
        }
        if !overwrite && dest.exists() {
            bail!(
                "Destination {} already exists (pass overwrite: true to replace)",
                dest.display()
            );
        }
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        (dest, false)
    } else {
        let lib_dir = if let Some(raw) = cmd
            .get("library_dir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(raw)
        } else {
            crate::home()?.join("Plugins")
        };
        std::fs::create_dir_all(&lib_dir)?;
        let slug = key(&bundle.manifest.name, "plugin", |_| false);
        let dest = if overwrite {
            lib_dir.join(format!("{slug}.pact"))
        } else {
            (1..)
                .map(|n| match n {
                    1 => lib_dir.join(format!("{slug}.pact")),
                    n => lib_dir.join(format!("{slug}_{n}.pact")),
                })
                .find(|candidate| !candidate.exists())
                .unwrap()
        };
        (dest, true)
    };

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let bytes = serde_json::to_vec(&bundle)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&dest)
        .map_err(|e| anyhow::anyhow!("Could not write {}: {}", dest.display(), e.error))?;

    let status = if to_library {
        format!("Saved {} to Library", bundle.manifest.name)
    } else {
        format!("Exported {}", bundle.manifest.name)
    };
    Ok(json!({
        "saved": true,
        "saved_plugin": dest,
        "path": dest,
        "name": bundle.manifest.name,
        "category": bundle.manifest.category,
        "baked": bake_state,
        "collection": collection,
        "id": id,
        "status": status,
    }))
}
