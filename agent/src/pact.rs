//! Headless PACT & OAC authoring operations shared by CLI, MCP, and Desktop:
//! - `pact_compile`: zero-install pure-Rust DSP compilation with structured diagnostics
//! - `stage_bundle`: compile or load a `.pact` bundle and stage it under `Plugins/`
//! - `plugin_inspect`: unified OAC manifest, params, state & View inspection across PACT/CLAP/VST3
//! - `plugin_set`: validated parameter & structured JSON state edits (atomic Undo/Redo)
//! - `plugin_tool`: execute a semantic OAC/PACT tool and persist state (atomic Undo/Redo)
//! - `plugin_view`: pin/switch an OAC modular `ViewSpec` or revert to host Stock UI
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
use std::{io::Write, path::Path};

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
    pact::apply_spec_state(&mut inst, initial_state, initial_params)?;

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

/// Resolve `(collection, id, spec)` for either `track` (an instrument track,
/// whose instrument has the track's ID) or `effect` in `cmd`.
fn resolve_target<'a>(score: &'a Value, cmd: &Value) -> Result<(&'static str, String, &'a Value)> {
    let track = cmd.get("track").and_then(Value::as_str);
    let effect = cmd.get("effect").and_then(Value::as_str);
    match (track, effect) {
        (Some(id), None) => {
            let spec = score["instruments"]
                .get(id)
                .with_context(|| format!("Track {id} has no plugin instrument"))?;
            Ok(("instruments", id.to_owned(), spec))
        }
        (None, Some(id)) => {
            let spec = score["effects"]
                .get(id)
                .with_context(|| format!("Unknown effect {id}"))?;
            Ok(("effects", id.to_owned(), spec))
        }
        _ => bail!("Specify either track or effect"),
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

/// Inspect any PACT instrument (by its track) or effect in the open song OR
/// probe a local CLAP/VST3 plugin path, returning a unified OAC inspection
/// document.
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
    pact::apply_spec_state(&mut inst, spec.get("state"), spec.get("params"))?;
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

/// Manage an agent OAC dynamic View on a PACT instrument (by its track) or
/// effect:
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
        "PACT core {:?} is {:?}, expected an instrument for an instrument track",
        bundle.manifest.name,
        bundle.manifest.category
    );
    Ok(())
}

pub fn ensure_effect(bundle: &PluginBundle) -> Result<()> {
    ensure!(
        bundle.manifest.category != PluginCategory::Instrument,
        "PACT core {:?} is an instrument; put it on an instrument track (add_track or instrument) instead of add_effect",
        bundle.manifest.name
    );
    Ok(())
}
