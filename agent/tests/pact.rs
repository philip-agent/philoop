//! End-to-end headless `philoop-agent` / MCP regression tests for PACT + OAC:
//! - `pact_compile` (success + structured JSON diagnostics on invalid source)
//! - `add_channel` with inline `pact_source` (polyphonic synth pinned under `Plugins/`)
//! - Piano roll notes + pattern placement + audible `preview` render
//! - `add_effect` with inline `pact_source` on Master + audible effect change
//! - `plugin_inspect` (OAC manifest, params, state, views, stock_ui)
//! - `plugin_set` (validated parameter updates + rejection of unknown keys)
//! - `plugin_tool` (semantic AI tool invocation with JSON args + atomic persistence)
//! - `plugin_view` (custom just-in-time OAC ViewSpec + `stock: true` fallback)
//! - Atomic `undo` / `redo`
//! - Cross-folder `.phlp` portability (`save_workspace` -> reopen on clean `Desk` -> bit-identical render!)
use anyhow::Result;
use philoop_agent::Desk;
use serde_json::{json, Value};

const SYNTH_SRC: &str = r#"
plugin "Acid Sub" {
    id: "org.pact.test.acid-sub",
    kind: instrument,
    voices: 6,
    tail: 4800,
}

param cutoff:  hz = 500.0  (40.0..18000.0, log, group: "Filter")
param res:     pct = 0.25  (0.0..0.9, group: "Filter")
param drive:   db = 2.0    (0.0..24.0, group: "Tone")
param release: ms = 60.0   (5.0..2000.0, log, group: "Env")

telemetry peak: meter[2] ("Peak")

voice {
    let phase: f32 = 0.0;
    let env: Adsr;
    let filt: Svf;

    fn render(note: Note) -> (f32, f32) {
        let dt = note.hz * inv_sample_rate;
        phase = wrap(phase + dt);
        let osc = saw_blep(phase, dt) * 0.7 + sine(phase * 0.5) * 0.35;
        let g = env.tick(note.gate, 3.0, 25.0, 0.8, release);
        let y = filt.lowpass(tanh(osc * db_to_lin(drive)), cutoff, res) * g * note.velocity * 0.45;
        (y, y)
    }
}

fn process(l: f32, r: f32) -> (f32, f32) {
    emit(peak, l, r);
    (l, r)
}

tool "brighten" ("Raise filter cutoff and add drive") {
    let mult = arg("multiplier", 4.0);
    cutoff = clamp(cutoff * mult, 40.0, 18000.0);
    drive = clamp(drive + arg("drive_db", 6.0), 0.0, 24.0);
}
"#;

const FX_SRC: &str = r#"
plugin "Gain Drive" {
    id: "org.pact.test.gain-drive",
    kind: effect,
}

param boost: db = 6.0 (-12.0..24.0, group: "Drive")

fn process(l: f32, r: f32) -> (f32, f32) {
    let g = db_to_lin(boost);
    (tanh(l * g), tanh(r * g))
}
"#;

fn rms(frames: &[[f32; 2]]) -> f32 {
    let sum: f64 = frames
        .iter()
        .map(|[l, r]| f64::from(*l) * f64::from(*l) + f64::from(*r) * f64::from(*r))
        .sum();
    (sum / (frames.len().max(1) * 2) as f64).sqrt() as f32
}

fn tok(v: &Value) -> &str {
    v["token"].as_str().unwrap()
}

/// A plugin knob saves at once. Like every other Playlist edit it checks
/// that the mix builds, without rendering the whole song first, so a fault
/// later in the song shows when it plays instead of holding up the knob.
#[test]
fn a_plugin_knob_saves_without_rendering_the_song() -> Result<()> {
    let mut desk = Desk::default();
    let dir = tempfile::tempdir()?;
    let song = dir.path().join("knob.phlp");
    let mut view = desk.request(&json!({"op": "new", "path": song, "bpm": 120}), false)?;
    view = desk.request(
        &json!({"op": "add_channel", "token": tok(&view), "pact_source": SYNTH_SRC, "name": "Acid Sub"}),
        false,
    )?;
    let channel = view["id"].as_str().unwrap().to_owned();
    // Master gets an effect that blows up half a bar in. The mix builds,
    // and only playing or rendering that far meets it.
    view = desk.request(
        &json!({"op": "arrange", "token": tok(&view), "edits": [
            {"path": ["effects", "late"], "value": {"op": "patch", "graph": {"nodes": {
                "x": {"op": "control", "value": 0.0, "events": [{"frame": 48000, "value": 1e30}]},
                "y": {"op": "mul", "a": "x", "b": "x"}}, "outputs": ["y", "y"]}}},
            {"path": ["tracks", "backing", "effects"], "value": ["late"]}
        ]}),
        false,
    )?;
    assert!(desk.preview(tok(&view), &json!([0, 96000])).is_err());
    view = desk.request(
        &json!({"op": "plugin_set", "token": tok(&view), "channel": channel,
            "params": {"filter/cutoff": 2500.0}}),
        false,
    )?;
    assert_eq!(
        view["score"]["instruments"][&channel]["params"]["filter/cutoff"],
        2500.0
    );
    Ok(())
}

#[test]
fn headless_agent_compiles_plays_edits_tools_views_undoes_and_transfers_pact_song() -> Result<()> {
    let mut desk = Desk::default();

    // 1. `pact_compile` works standalone (before opening any song) and reports structured diagnostics.
    let bad = desk.request(
        &json!({
            "op": "pact_compile",
            "source": "plugin \"Broken\" { kind: effect }\nfn process(l: f32, r: f32) -> (f32, f32) { (l * oops, r) }"
        }),
        false,
    )?;
    assert_eq!(bad["ok"], false);
    assert_eq!(bad["diagnostics"][0]["line"], 2);
    assert!(bad["diagnostics"][0]["message"]
        .as_str()
        .unwrap()
        .contains("oops"));

    let good = desk.request(&json!({"op": "pact_compile", "source": SYNTH_SRC}), false)?;
    assert_eq!(good["ok"], true);
    assert_eq!(good["manifest"]["id"], "org.pact.test.acid-sub");
    assert!(good["wasm_bytes"].as_u64().unwrap() < 10_000);

    // Also verify `describe()["pact_language"]` examples (`example_instrument`, `example_faceplate`,
    // `example_oac_view`, and `example_effect`) compile and validate cleanly, and emit mandatory `theme`.
    let described = desk.request(&json!({"op": "describe"}), false)?;
    assert!(described["pact_language"]["oac_view_schema"].is_string());
    let inst_src = described["pact_language"]["example_instrument"]
        .as_str()
        .expect("describe example_instrument");
    let inst_ui = &described["pact_language"]["example_faceplate"];
    let inst_theme = &described["pact_language"]["example_theme"];
    let inst_res = desk.request(
        &json!({"op": "pact_compile", "source": inst_src, "pact_ui": inst_ui, "pact_theme": inst_theme}),
        false,
    )?;
    assert_eq!(
        inst_res["ok"], true,
        "example_instrument+faceplate failed: {inst_res}"
    );
    assert_eq!(inst_res["has_monolithic_ui"], true);
    assert_eq!(inst_res["theme"]["palette"]["accent"], "#ff6b2b");
    assert_eq!(inst_res["theme"]["palette"]["background_top"], "#0f1219");
    assert_eq!(
        inst_res["theme"]["control_skins"]["param:tone/drive"]["cap"],
        "ring_only"
    );
    let inst_manifest: philoop_engine::pact::spec::Manifest =
        serde_json::from_value(inst_res["manifest"].clone())?;
    let example_oac: philoop_engine::pact::spec::ViewSpec =
        serde_json::from_value(described["pact_language"]["example_oac_view"].clone())?;
    philoop_engine::oac::validate_view(&inst_manifest, &example_oac)?;

    let fx_src = described["pact_language"]["example_effect"]
        .as_str()
        .expect("describe example_effect");
    let fx_res = desk.request(&json!({"op": "pact_compile", "source": fx_src}), false)?;
    assert_eq!(fx_res["ok"], true, "example_effect failed: {fx_res}");
    assert_eq!(fx_res["has_monolithic_ui"], false);
    assert!(fx_res["theme"]["id"].is_string());

    // Invalid modular `pact_theme` hex color fails cleanly.
    assert!(desk
        .request(
            &json!({
                "op": "pact_compile",
                "source": fx_src,
                "pact_theme": {
                    "id": "bad.theme",
                    "name": "Bad",
                    "palette": {
                        "background": "nope",
                        "panel": "#25272d",
                        "border": "#383b44",
                        "accent": "#f39c3d",
                        "accent_secondary": "#5ec47a",
                        "text": "#eceef2",
                        "muted": "#8f94a3",
                        "warn": "#e25d5d",
                        "meter_low": "#4ec26b",
                        "meter_mid": "#e5b83b",
                        "meter_high": "#e25050"
                    }
                }
            }),
            false
        )
        .is_err());

    // 2. Create a fresh Playlist song and add our PACT synth directly from source.
    let dir = tempfile::tempdir()?;
    let song_a = dir.path().join("StudioA").join("track.phlp");
    std::fs::create_dir_all(song_a.parent().unwrap())?;
    let mut view = desk.request(&json!({"op": "new", "path": song_a, "bpm": 120}), false)?;

    let faceplate = json!({
        "width": 520,
        "header": {"title": "ACID SUB", "subtitle": "SUB-BASS SYNTH", "meter": "peak"},
        "body": {
            "type": "column",
            "gap": 10,
            "children": [
                {"type": "display", "kind": "filter", "title": "FILTER", "params": ["filter/cutoff", "filter/res"], "height": 80},
                {"type": "row", "gap": 12, "children": [
                    {"type": "knob", "param": "filter/cutoff", "radius": 26, "style": "hardware", "ticks": true},
                    {"type": "knob", "param": "tone/drive", "radius": 24, "style": "neon_ring"},
                    {"type": "button", "tool": "brighten", "label": "Brighten"}
                ]}
            ]
        }
    });

    view = desk.request(
        &json!({
            "op": "add_channel",
            "token": tok(&view),
            "pact_source": SYNTH_SRC,
            "pact_ui": faceplate,
            "name": "Acid Sub",
        }),
        false,
    )?;
    let ch_id = view["id"].as_str().unwrap().to_owned();
    assert_eq!(ch_id, "acid-sub");
    assert_eq!(view["score"]["instruments"][&ch_id]["op"], "pact");
    let bundle_rel = view["score"]["instruments"][&ch_id]["files"]["bundle"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(bundle_rel.starts_with("Plugins/"));
    assert!(song_a.parent().unwrap().join(&bundle_rel).is_file());

    // 3. Write a 2-note chord in Pattern 1, place on Playlist track 1, and preview audio!
    let pat_id = view["score"]["playlist"]["patterns"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    view = desk.request(
        &json!({
            "op": "notes",
            "token": tok(&view),
            "pattern": pat_id,
            "set": {
                "n1": {"channel": ch_id, "tick": 0,   "duration": 960, "pitch": 45, "velocity": 110},
                "n2": {"channel": ch_id, "tick": 240, "duration": 720, "pitch": 52, "velocity": 100},
            }
        }),
        false,
    )?;
    view = desk.request(
        &json!({
            "op": "place",
            "token": tok(&view),
            "pattern": pat_id,
            "track": 1,
            "tick": 0,
        }),
        false,
    )?;

    let audio_base = desk.preview(tok(&view), &json!([0, 24000]))?;
    let rms_base = rms(&audio_base);
    assert!(
        rms_base > 0.01,
        "expected audible PACT synth chord, rms={rms_base}"
    );

    // 4. `plugin_inspect` reports monolithic UI active by default (no OAC view override).
    let info = desk.request(
        &json!({"op": "plugin_inspect", "token": tok(&view), "channel": ch_id}),
        false,
    )?;
    assert_eq!(info["format"], "pact");
    assert_eq!(info["manifest"]["id"], "org.pact.test.acid-sub");
    assert_eq!(info["params"]["filter/cutoff"]["value"], 500.0);
    assert_eq!(info["has_monolithic_ui"], true);
    assert_eq!(info["ui_mode"], "monolithic");
    assert_eq!(info["stock_ui"], false);
    assert!(info["active_view"].is_null());

    // 5. `plugin_set` rejects typo keys loudly and applies valid OAC params cleanly.
    assert!(desk
        .request(
            &json!({
                "op": "plugin_set",
                "token": tok(&view),
                "channel": ch_id,
                "params": {"filter/typo": 1000.0}
            }),
            false
        )
        .is_err());

    view = desk.request(
        &json!({
            "op": "plugin_set",
            "token": tok(&view),
            "channel": ch_id,
            "params": {"filter/cutoff": 2500.0}
        }),
        false,
    )?;
    let audio_bright = desk.preview(tok(&view), &json!([0, 24000]))?;
    assert_ne!(
        audio_base, audio_bright,
        "raising cutoff must change rendered synth output"
    );

    // 6. `plugin_tool` runs the semantic `"brighten"` tool with JSON args and persists updated state!
    let tool_res = desk.request(
        &json!({
            "op": "plugin_tool",
            "token": tok(&view),
            "channel": ch_id,
            "tool": "brighten",
            "arguments": {"multiplier": 2.0, "drive_db": 8.0}
        }),
        false,
    )?;
    assert_eq!(tool_res["reply"], json!({"ok": true, "tool": "brighten"}));
    assert!(
        (tool_res["state"]["params"]["filter/cutoff"]
            .as_f64()
            .unwrap()
            - 5000.0)
            .abs()
            < 1e-3
    );
    assert!((tool_res["state"]["params"]["tone/drive"].as_f64().unwrap() - 10.0).abs() < 1e-3);
    view = tool_res;

    // 7. `plugin_view`: serve a focused 2-knob just-in-time OAC View, reject bad param keys, then revert to Host Stock UI!
    let jit_view = json!({
        "id": "agent-bass-punch",
        "title": "Bass Punch",
        "root": {
            "node": "layout",
            "kind": "row",
            "children": [
                {"node": "control", "kind": "knob", "param": "filter/cutoff"},
                {"node": "control", "kind": "knob", "param": "tone/drive"}
            ]
        }
    });
    view = desk.request(
        &json!({
            "op": "plugin_view",
            "token": tok(&view),
            "channel": ch_id,
            "view": jit_view
        }),
        false,
    )?;
    let inspected_jit = desk.request(
        &json!({"op": "plugin_inspect", "token": tok(&view), "channel": ch_id}),
        false,
    )?;
    assert_eq!(inspected_jit["active_view"]["id"], "agent-bass-punch");
    assert_eq!(inspected_jit["stock_ui"], false);

    // Reject a View referencing a non-existent parameter
    assert!(desk
        .request(
            &json!({
                "op": "plugin_view",
                "token": tok(&view),
                "channel": ch_id,
                "view": {
                    "id": "bad",
                    "title": "Bad",
                    "root": {"node": "control", "kind": "knob", "param": "nope/missing"}
                }
            }),
            false
        )
        .is_err());

    // Dismiss the Agent OAC View (`clear: true`) -> returns cleanly to the plugin's Monolithic UI.
    view = desk.request(
        &json!({
            "op": "plugin_view",
            "token": tok(&view),
            "channel": ch_id,
            "clear": true
        }),
        false,
    )?;
    let inspected_mono = desk.request(
        &json!({"op": "plugin_inspect", "token": tok(&view), "channel": ch_id}),
        false,
    )?;
    assert_eq!(inspected_mono["ui_mode"], "monolithic");
    assert_eq!(inspected_mono["stock_ui"], false);
    assert!(inspected_mono["active_view"].is_null());

    // 8. Add a headless PACT effect on Master (no View shipped -> stock_ui == true by default)
    let before_fx_digest = view["digest"].clone();
    view = desk.request(
        &json!({
            "op": "add_effect",
            "token": tok(&view),
            "insert": "master",
            "pact_source": FX_SRC,
            "params": {"drive/boost": 12.0}
        }),
        false,
    )?;
    let after_fx_digest = view["digest"].clone();
    let fx_id = view["id"].as_str().unwrap().to_owned();
    let fx_info = desk.request(
        &json!({"op": "plugin_inspect", "token": tok(&view), "effect": fx_id}),
        false,
    )?;
    assert_eq!(fx_info["stock_ui"], true);
    assert_eq!(fx_info["params"]["drive/boost"]["value"], 12.0);

    let audio_with_fx = desk.preview(tok(&view), &json!([0, 24000]))?;
    assert!(
        rms(&audio_with_fx) > rms_base,
        "driven PACT Master effect must increase signal energy"
    );

    // 9. Undo removes the PACT effect cleanly, Redo brings it right back!
    view = desk.request(
        &json!({"op": "undo", "token": tok(&view), "checked": before_fx_digest}),
        false,
    )?;
    assert!(view["score"]["effects"].get(&fx_id).is_none());
    view = desk.request(
        &json!({"op": "redo", "token": tok(&view), "checked": after_fx_digest}),
        false,
    )?;
    assert!(view["score"]["effects"].get(&fx_id).is_some());

    // 10. Portability test: save_workspace into a completely fresh folder (simulating Producer B's machine!)
    let song_b = dir.path().join("ProducerB").join("collab.phlp");
    std::fs::create_dir_all(song_b.parent().unwrap())?;
    philoop_music::save_workspace(&song_a, &song_b, false, false)?;

    // Open Producer B's copy in a brand-new Desk and verify bit-identical audio!
    let mut desk_b = Desk::default();
    let view_b: Value = desk_b.request(&json!({"op": "open", "path": song_b}), false)?;
    let audio_b = desk_b.preview(view_b["token"].as_str().unwrap(), &json!([0, 24000]))?;
    assert_eq!(
        audio_with_fx, audio_b,
        "reopened portable .phlp with embedded PACT synth & effect must render bit-identically"
    );
    Ok(())
}

#[test]
fn save_plugin_bakes_tweaked_state_into_user_library_and_reloads_bit_identically() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let lib_dir = dir.path().join("UserLibrary");
    let song_a = dir.path().join("SongA").join("a.phlp");
    std::fs::create_dir_all(song_a.parent().unwrap())?;

    let mut desk_a = Desk::default();
    let mut view_a = desk_a.request(&json!({"op": "new", "path": song_a, "bpm": 120}), false)?;
    let faceplate = json!({
        "width": 520,
        "header": {"title": "ACID SUB", "subtitle": "SUB-BASS"},
        "body": {
            "type": "row",
            "children": [
                {"type": "knob", "param": "filter/cutoff"},
                {"type": "knob", "param": "tone/drive"}
            ]
        }
    });
    view_a = desk_a.request(
        &json!({
            "op": "add_channel",
            "token": tok(&view_a),
            "pact_source": SYNTH_SRC,
            "pact_ui": faceplate,
            "name": "Acid Sub",
        }),
        false,
    )?;
    let ch_a = view_a["id"].as_str().unwrap().to_owned();

    // Tweak synth cutoff & drive and verify audible output in Song A.
    view_a = desk_a.request(
        &json!({
            "op": "plugin_set",
            "token": tok(&view_a),
            "channel": ch_a,
            "params": {"filter/cutoff": 3400.0, "tone/drive": 14.0}
        }),
        false,
    )?;
    let pat_a = view_a["score"]["playlist"]["patterns"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    view_a = desk_a.request(
        &json!({
            "op": "notes",
            "token": tok(&view_a),
            "pattern": pat_a,
            "set": {
                "n1": {"channel": ch_a, "tick": 0, "duration": 960, "pitch": 45, "velocity": 110}
            }
        }),
        false,
    )?;
    view_a = desk_a.request(
        &json!({
            "op": "place",
            "token": tok(&view_a),
            "pattern": pat_a,
            "track": 1,
            "tick": 0
        }),
        false,
    )?;
    let audio_a = desk_a.preview(tok(&view_a), &json!([0, 24000]))?;
    assert!(rms(&audio_a) > 0.01);

    // 1. Save tweaked synth to User Library with baked settings under a custom name.
    let saved = desk_a.request(
        &json!({
            "op": "save_plugin",
            "token": tok(&view_a),
            "channel": ch_a,
            "name": "Heavy Sub",
            "library_dir": lib_dir,
            "bake_state": true,
        }),
        false,
    )?;
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["name"], "Heavy Sub");
    assert_eq!(saved["baked"], true);
    let saved_path = std::path::PathBuf::from(saved["path"].as_str().unwrap());
    assert!(saved_path.is_file());
    assert_eq!(saved_path.file_name().unwrap(), "heavy-sub.pact");

    // Saving again without overwrite keeps the first copy intact and allocates `_2`.
    let saved_2 = desk_a.request(
        &json!({
            "op": "save_plugin",
            "token": tok(&view_a),
            "channel": ch_a,
            "name": "Heavy Sub",
            "library_dir": lib_dir,
            "bake_state": false,
        }),
        false,
    )?;
    let saved_path_2 = std::path::PathBuf::from(saved_2["path"].as_str().unwrap());
    assert_eq!(saved_path_2.file_name().unwrap(), "heavy-sub_2.pact");

    // Verify faceplate title followed the renamed plugin and defaults were baked only when requested.
    let bundle_baked = philoop_engine::pact::load_bundle(&saved_path)?;
    assert_eq!(bundle_baked.manifest.name, "Heavy Sub");
    assert_eq!(
        bundle_baked
            .ui
            .as_ref()
            .unwrap()
            .header
            .as_ref()
            .unwrap()
            .title,
        "HEAVY SUB"
    );
    assert!(bundle_baked.default_state.is_some());
    assert!(
        (bundle_baked
            .manifest
            .param_by_key("filter/cutoff")
            .unwrap()
            .default
            - 3400.0)
            .abs()
            < 1e-3
    );

    let bundle_clean = philoop_engine::pact::load_bundle(&saved_path_2)?;
    assert!(bundle_clean.default_state.is_none());
    assert!(
        (bundle_clean
            .manifest
            .param_by_key("filter/cutoff")
            .unwrap()
            .default
            - 500.0)
            .abs()
            < 1e-3
    );

    // 2. Open a brand-new Song B, load `heavy-sub.pact` with no params specified, and verify
    // baked params AND bit-identical rendered audio!
    let song_b = dir.path().join("SongB").join("b.phlp");
    std::fs::create_dir_all(song_b.parent().unwrap())?;
    let mut desk_b = Desk::default();
    let mut view_b = desk_b.request(&json!({"op": "new", "path": song_b, "bpm": 120}), false)?;
    view_b = desk_b.request(
        &json!({
            "op": "add_channel",
            "token": tok(&view_b),
            "pact_file": saved_path,
        }),
        false,
    )?;
    let ch_b = view_b["id"].as_str().unwrap().to_owned();
    assert_eq!(ch_b, "heavy-sub");
    let info_b = desk_b.request(
        &json!({"op": "plugin_inspect", "token": tok(&view_b), "channel": ch_b}),
        false,
    )?;
    assert_eq!(info_b["manifest"]["name"], "Heavy Sub");
    assert!((info_b["params"]["filter/cutoff"]["value"].as_f64().unwrap() - 3400.0).abs() < 1e-3);
    assert!((info_b["params"]["tone/drive"]["value"].as_f64().unwrap() - 14.0).abs() < 1e-3);

    let pat_b = view_b["score"]["playlist"]["patterns"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    view_b = desk_b.request(
        &json!({
            "op": "notes",
            "token": tok(&view_b),
            "pattern": pat_b,
            "set": {
                "n1": {"channel": ch_b, "tick": 0, "duration": 960, "pitch": 45, "velocity": 110}
            }
        }),
        false,
    )?;
    view_b = desk_b.request(
        &json!({
            "op": "place",
            "token": tok(&view_b),
            "pattern": pat_b,
            "track": 1,
            "tick": 0
        }),
        false,
    )?;
    let audio_b = desk_b.preview(tok(&view_b), &json!([0, 24000]))?;
    assert_eq!(
        audio_a, audio_b,
        "baked User Library PACT instrument must render bit-identically in a fresh song"
    );

    // 3. Explicit export path refuses clobber without overwrite: true and appends .pact extension.
    let export_base = dir.path().join("Exports").join("shared-sub");
    let exp = desk_a.request(
        &json!({
            "op": "save_plugin",
            "token": tok(&view_a),
            "channel": ch_a,
            "path": export_base,
        }),
        false,
    )?;
    let exp_path = std::path::PathBuf::from(exp["path"].as_str().unwrap());
    assert_eq!(exp_path.extension().unwrap(), "pact");
    assert!(exp_path.is_file());
    assert!(desk_a
        .request(
            &json!({
                "op": "save_plugin",
                "token": tok(&view_a),
                "channel": ch_a,
                "path": exp_path,
            }),
            false,
        )
        .is_err());
    Ok(())
}
