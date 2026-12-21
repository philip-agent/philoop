//! Desktop rehearsals for PACT plugins, OAC modular & agent just-in-time Views,
//! Philoop's separate FL-styled Stock UI, floating Mixer FX windows (`Win::Effect`),
//! and Browser `.pact` discovery & loading.
use super::pages::{at, click, settle, token};
use super::rack::texts;
use super::*;
use crate::windows::Win;

const SYNTH_SRC: &str = r#"
plugin "Acid Sub" {
    id: "org.pact.rehearsal.acid-sub",
    kind: instrument,
    voices: 4,
    tail: 2400,
}

param cutoff: hz = 500.0 (40.0..18000.0, log, group: "Filter")
param drive:  db = 2.0   (0.0..24.0, group: "Tone")

telemetry peak: meter[2] ("Peak")

voice {
    let phase: f32 = 0.0;
    let env: Adsr;
    let filt: Svf;

    fn render(note: Note) -> (f32, f32) {
        let dt = note.hz * inv_sample_rate;
        phase = wrap(phase + dt);
        let osc = saw_blep(phase, dt);
        let g = env.tick(note.gate, 2.0, 20.0, 0.85, 50.0);
        let y = filt.lowpass(tanh(osc * db_to_lin(drive)), cutoff, 0.25) * g * note.velocity * 0.4;
        (y, y)
    }
}

fn process(l: f32, r: f32) -> (f32, f32) {
    emit(peak, l, r);
    (l, r)
}

tool "brighten" ("Boost cutoff and drive") {
    cutoff = clamp(cutoff * 2.0, 40.0, 18000.0);
    drive = clamp(drive + 6.0, 0.0, 24.0);
}
"#;

const FX_SRC: &str = r#"
plugin "Gain Drive" {
    id: "org.pact.rehearsal.gain-drive",
    kind: effect,
}

param boost: db = 6.0 (-12.0..24.0, group: "Drive")

fn process(l: f32, r: f32) -> (f32, f32) {
    let g = db_to_lin(boost);
    (tanh(l * g), tanh(r * g))
}
"#;

fn write_pact(dir: &std::path::Path, file_name: &str, src: &str, ui: Option<Value>) -> PathBuf {
    let mut compiled = philoop_engine::pact::lang::compile(src).expect("compile PACT fixture");
    if let Some(raw_ui) = ui {
        let fp: philoop_engine::pact::spec::FaceplateSpec =
            serde_json::from_value(raw_ui).expect("parse faceplate fixture");
        fp.validate(&compiled.manifest).expect("validate faceplate");
        fp.merge_control_skins(&mut compiled.bundle.theme);
        compiled.bundle.ui = Some(fp);
    }
    let path = dir.join(file_name);
    std::fs::write(&path, serde_json::to_vec(&compiled.bundle).unwrap()).unwrap();
    path
}

fn score(d: &Desktop) -> &Value {
    &d.app.song.as_ref().unwrap().pages.as_ref().unwrap().score
}

fn drag(d: &mut Desktop, key: &str, by: Vec2) {
    d.frame(vec![]);
    let from = at(d, key);
    d.motion(from);
    d.button(from, true);
    d.motion(from + by);
    d.button(from + by, false);
    d.frame(vec![]);
    d.check();
}

fn rms(frames: &[[f32; 2]]) -> f32 {
    let sum: f64 = frames
        .iter()
        .map(|[l, r]| f64::from(*l) * f64::from(*l) + f64::from(*r) * f64::from(*r))
        .sum();
    (sum / (frames.len().max(1) * 2) as f64).sqrt() as f32
}

#[test]
fn pact_synth_and_effect_windows_render_oac_views_jit_surfaces_stock_ui_and_audio() {
    let mut d = super::untitled::launch();
    let synth_ui = json!({
        "width": 520,
        "header": {"title": "ACID SUB", "subtitle": "SUB-BASS SYNTH", "badge": "4-VOICE", "meter": "peak"},
        "body": {
            "type": "column",
            "gap": 10,
            "children": [
                {"type": "display", "kind": "waveshaper", "title": "SATURATION", "params": ["tone/drive"], "height": 72},
                {"type": "row", "gap": 12, "children": [
                    {"type": "section", "title": "FILTER", "children": [
                        {"type": "knob", "param": "filter/cutoff", "radius": 24, "style": "hardware", "ticks": true}
                    ]},
                    {"type": "section", "title": "TONE", "children": [
                        {"type": "row", "gap": 10, "children": [
                            {"type": "knob", "param": "tone/drive", "radius": 24, "style": "neon_ring"},
                            {"type": "button", "tool": "brighten", "label": "Brighten"}
                        ]}
                    ]}
                ]}
            ]
        }
    });
    let synth_pact = write_pact(d.dir.path(), "acid-sub.pact", SYNTH_SRC, Some(synth_ui));
    let fx_pact = write_pact(d.dir.path(), "gain-drive.pact", FX_SRC, None);

    // 1. Drop `acid-sub.pact` onto the Channel rack -> creates PACT instrument channel.
    d.app.open_window(Win::ChannelRack);
    d.frame(vec![]);
    let rack_pt = d.on(&Win::ChannelRack);
    let t = token(&d);
    d.files(Some(rack_pt), &[synth_pact], true);
    settle(&mut d, &t);
    assert_eq!(score(&d)["instruments"]["acid-sub"]["op"], "pact");

    // Place a note in Pattern 1 on Playlist Track 1 so audio is audible.
    let pat = score(&d)["playlist"]["patterns"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    let t = token(&d);
    d.app.fl_edit_later(json!({
        "op": "notes",
        "pattern": pat,
        "set": {
            "n1": {"channel": "acid-sub", "tick": 0, "duration": 960, "pitch": 45, "velocity": 110}
        }
    }));
    settle(&mut d, &t);
    let t = token(&d);
    d.app.fl_edit_later(json!({
        "op": "place",
        "pattern": pat,
        "track": 1,
        "tick": 0
    }));
    settle(&mut d, &t);

    let before_audio = d.render(16_000);
    assert!(
        rms(&before_audio) > 0.01,
        "expected audible PACT synth output"
    );

    // 2. Open the PACT instrument's Channel settings window -> loads bespoke monolithic faceplate
    // flush edge-to-edge with zero redundant "Stock UI" or wrapper header clutter (gear OFF)!
    d.app.open_window(Win::Channel("acid-sub".into()));
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let shown = texts(&mut d);
    for expected in [
        "ACID SUB",
        "SUB-BASS SYNTH",
        "SATURATION",
        "FILTER",
        "TONE",
        "Brighten",
    ] {
        assert!(
            shown.iter().any(|s| s == expected),
            "missing {expected:?} in {shown:?}"
        );
    }
    assert!(
        !shown.iter().any(|s| s == "Stock UI"
            || s == "All controls"
            || s == "TRACK"
            || s == "Cut itself"
            || s == "Save to Library…"),
        "flush monolithic faceplate should hide wrapper controls until gear is toggled: {shown:?}"
    );

    // Toggle the FL-style title-bar gear ON -> reveals wrapper strip (ON/PAN/VOL/TRACK, Cut/Swing, Save to Library…),
    // then toggle OFF -> returns to pure flush plugin canvas!
    click(&mut d, "channel-gear-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let expanded = texts(&mut d);
    for expected in [
        "ON",
        "PAN",
        "VOL",
        "TRACK",
        "Cut itself",
        "Save to Library…",
    ] {
        assert!(
            expanded.iter().any(|s| s == expected),
            "gear ON should reveal {expected:?} in {expanded:?}"
        );
    }
    click(&mut d, "channel-gear-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let collapsed = texts(&mut d);
    assert!(
        !collapsed
            .iter()
            .any(|s| s == "Cut itself" || s == "Save to Library…"),
        "gear OFF should collapse wrapper controls back to flush mode: {collapsed:?}"
    );

    // 3. Drag the OAC `filter/cutoff` knob upward -> commits `plugin_set` and changes audio.
    let old_cutoff = score(&d)["instruments"]["acid-sub"]["params"]["filter/cutoff"]
        .as_f64()
        .unwrap();
    let t = token(&d);
    drag(&mut d, "pact-acid-sub-param-filter/cutoff", vec2(0., -50.));
    settle(&mut d, &t);
    let new_cutoff = score(&d)["instruments"]["acid-sub"]["params"]["filter/cutoff"]
        .as_f64()
        .unwrap();
    assert!(
        new_cutoff > old_cutoff * 1.3,
        "expected cutoff knob drag to raise frequency: {old_cutoff} -> {new_cutoff}"
    );
    let after_knob_audio = d.render(16_000);
    assert_ne!(before_audio, after_knob_audio);

    // 4. Click the OAC semantic `"brighten"` tool button -> runs `plugin_tool` atomically.
    let old_drive = score(&d)["instruments"]["acid-sub"]["params"]["tone/drive"]
        .as_f64()
        .unwrap();
    let t = token(&d);
    click(&mut d, "pact-acid-sub-tool-brighten");
    settle(&mut d, &t);
    let new_drive = score(&d)["instruments"]["acid-sub"]["params"]["tone/drive"]
        .as_f64()
        .unwrap();
    assert!(
        (new_drive - (old_drive + 6.0)).abs() < 1e-3,
        "expected brighten tool to add 6 dB drive: {old_drive} -> {new_drive}"
    );

    // 5. Close the channel window first, then push an Agent Just-In-Time OAC View ->
    // Philoop automatically opens & foregrounds `Win::Channel("acid-sub")` with `✦ Bass Punch`!
    d.app.close_window(Win::Channel("acid-sub".into()));
    d.frame(vec![]);
    assert!(!d
        .app
        .fl
        .windows
        .is_visible(&Win::Channel("acid-sub".into())));
    let t = token(&d);
    d.app.fl_edit_later(json!({
        "op": "plugin_view",
        "channel": "acid-sub",
        "view": {
            "id": "agent-punch",
            "title": "Bass Punch",
            "root": {
                "node": "layout",
                "kind": "row",
                "children": [
                    {"node": "control", "kind": "knob", "param": "tone/drive"}
                ]
            }
        }
    }));
    settle(&mut d, &t);
    for _ in 0..4 {
        d.frame(vec![]);
    }
    assert!(
        d.app
            .fl
            .windows
            .is_visible(&Win::Channel("acid-sub".into())),
        "pushing plugin_view should automatically open the channel window"
    );
    assert_eq!(
        d.app.fl.windows.focused(),
        Some(&Win::Channel("acid-sub".into())),
        "pushing plugin_view should bring the channel window to the foreground"
    );
    let jit_texts = texts(&mut d);
    assert!(
        jit_texts.iter().any(|s| s == "Bass Punch")
            && jit_texts.iter().any(|s| s == "AGENT VIEW")
            && jit_texts.iter().any(|s| s == "Plugin UI")
            && !jit_texts.iter().any(|s| s == "All controls" || s == "Save to Library…"),
        "expected polished Agent View bar with title, AGENT VIEW badge, and Plugin UI dismiss button in {jit_texts:?}"
    );

    // 6. Drag the knob inside the Agent OAC micro-surface -> commits via `plugin_set`.
    let before_oac_drive = score(&d)["instruments"]["acid-sub"]["params"]["tone/drive"]
        .as_f64()
        .unwrap();
    let t = token(&d);
    drag(&mut d, "pact-acid-sub-param-tone/drive", vec2(0., -40.));
    settle(&mut d, &t);
    let after_oac_drive = score(&d)["instruments"]["acid-sub"]["params"]["tone/drive"]
        .as_f64()
        .unwrap();
    assert!(
        after_oac_drive > before_oac_drive + 1.0,
        "expected Agent OAC knob drag to raise drive: {before_oac_drive} -> {after_oac_drive}"
    );

    // Click "Plugin UI" -> returns cleanly to the bespoke monolithic faceplate (`view` cleared).
    let t = token(&d);
    click(&mut d, "pact-view-acid-sub-back");
    settle(&mut d, &t);
    assert!(score(&d)["instruments"]["acid-sub"].get("view").is_none());

    // Close the channel window so Mixer is clearly visible.
    d.app.close_window(Win::Channel("acid-sub".into()));
    d.frame(vec![]);

    // 7. Raise Mixer and drop headless `gain-drive.pact` onto it -> loads into Master Slot 1.
    d.app.open_window(Win::Mixer);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let mixer_pt = d.on(&Win::Mixer);
    let t = token(&d);
    d.files(Some(mixer_pt), &[fx_pact], true);
    settle(&mut d, &t);
    assert_eq!(score(&d)["effects"]["gain-drive"]["op"], "pact");

    // 8. Click Master Slot 1 -> opens floating `Win::Effect("gain-drive")` in Philoop's Stock UI!
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "mixer-slot-1");
    for _ in 0..4 {
        d.frame(vec![]);
    }
    assert!(
        d.app
            .fl
            .windows
            .is_visible(&Win::Effect("gain-drive".into())),
        "clicking filled FX slot should open floating Win::Effect window"
    );
    let fx_texts = texts(&mut d);
    assert!(
        fx_texts.iter().any(|s| s == "Drive") && fx_texts.iter().any(|s| s == "Boost"),
        "expected headless Gain Drive Stock UI controls in floating FX window: {fx_texts:?}"
    );
    assert!(
        !fx_texts
            .iter()
            .any(|s| s == "Stock UI" || s == "Save to Library…"),
        "headless flush PACT effect should not display redundant Stock UI or wrapper clutter: {fx_texts:?}"
    );
    click(&mut d, "effect-gear-gain-drive");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let fx_expanded = texts(&mut d);
    for expected in ["ON", "MIX", "SLOT", "Save to Library…"] {
        assert!(
            fx_expanded.iter().any(|s| s == expected),
            "effect gear ON should reveal {expected:?} in {fx_expanded:?}"
        );
    }
    click(&mut d, "effect-gear-gain-drive");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let old_boost = score(&d)["effects"]["gain-drive"]["params"]["drive/boost"]
        .as_f64()
        .unwrap();
    let t = token(&d);
    drag(&mut d, "pact-gain-drive-param-drive/boost", vec2(0., -45.));
    settle(&mut d, &t);
    let new_boost = score(&d)["effects"]["gain-drive"]["params"]["drive/boost"]
        .as_f64()
        .unwrap();
    assert!(
        new_boost > old_boost + 1.0,
        "expected Stock UI boost knob drag in Win::Effect to raise gain: {old_boost} -> {new_boost}"
    );

    // 9. Close `Win::Effect("gain-drive")`, then push an Agent OAC View on the effect ->
    // Philoop automatically opens & foregrounds `Win::Effect("gain-drive")`!
    d.app.close_window(Win::Effect("gain-drive".into()));
    d.frame(vec![]);
    assert!(!d
        .app
        .fl
        .windows
        .is_visible(&Win::Effect("gain-drive".into())));
    let t = token(&d);
    d.app.fl_edit_later(json!({
        "op": "plugin_view",
        "effect": "gain-drive",
        "view": {
            "id": "fx-boost",
            "title": "Boost Trim",
            "root": {
                "node": "layout",
                "kind": "row",
                "children": [
                    {"node": "control", "kind": "knob", "param": "drive/boost"}
                ]
            }
        }
    }));
    settle(&mut d, &t);
    for _ in 0..4 {
        d.frame(vec![]);
    }
    assert!(
        d.app
            .fl
            .windows
            .is_visible(&Win::Effect("gain-drive".into())),
        "pushing plugin_view on an effect should automatically open Win::Effect"
    );
    assert_eq!(
        d.app.fl.windows.focused(),
        Some(&Win::Effect("gain-drive".into())),
        "pushing plugin_view on an effect should foreground Win::Effect"
    );
}

#[test]
fn browser_discovers_and_loads_pact_plugins_from_places_folder() {
    let mut d = super::untitled::launch();
    let library = d.dir.path().join("PactLibrary");
    std::fs::create_dir_all(&library).unwrap();
    let _ = write_pact(&library, "acid-sub.pact", SYNTH_SRC, None);
    let _ = write_pact(&library, "gain-drive.pact", FX_SRC, None);

    // Add the library folder to Browser Places and let the background indexer scan it.
    d.app.fl.browser.folders.push(library);
    d.app.fl.browser.label = crate::fl::Label::Instruments;
    let start = Instant::now();
    loop {
        d.frame(vec![]);
        if d.app
            .pages
            .probes
            .contains_key("browser-item-acid-sub.pact")
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "expected acid-sub.pact in Browser Instruments category"
        );
        thread::sleep(Duration::from_millis(10));
    }

    // Double-click `acid-sub.pact` in Browser -> loads PACT synth into Channel rack!
    let t = token(&d);
    let pos = at(&d, "browser-item-acid-sub.pact");
    d.motion(pos);
    d.button(pos, true);
    d.button(pos, false);
    d.frame(vec![]);
    d.button(pos, true);
    d.button(pos, false);
    settle(&mut d, &t);
    assert_eq!(score(&d)["instruments"]["acid-sub"]["op"], "pact");

    // Switch Browser to Audio effects -> `gain-drive.pact` appears and double-click loads it!
    d.app.fl.browser.label = crate::fl::Label::Effects;
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let t = token(&d);
    let pos = at(&d, "browser-item-gain-drive.pact");
    d.motion(pos);
    d.button(pos, true);
    d.button(pos, false);
    d.frame(vec![]);
    d.button(pos, true);
    d.button(pos, false);
    settle(&mut d, &t);
    assert_eq!(score(&d)["effects"]["gain-drive"]["op"], "pact");
}

#[test]
fn save_to_library_dialog_auto_populates_browser_preserves_baked_state_and_deletes_cleanly() {
    let mut d = super::untitled::launch();
    let synth_pact = write_pact(d.dir.path(), "acid-sub.pact", SYNTH_SRC, None);
    let fx_pact = write_pact(d.dir.path(), "gain-drive.pact", FX_SRC, None);

    // Zero Places folders configured!
    assert!(d.app.fl.browser.folders.is_empty());

    // 1. Load synth onto Channel rack, open its window, and raise cutoff.
    d.app.open_window(Win::ChannelRack);
    d.frame(vec![]);
    let rack_pt = d.on(&Win::ChannelRack);
    let t = token(&d);
    d.files(Some(rack_pt), &[synth_pact], true);
    settle(&mut d, &t);

    d.app.open_window(Win::Channel("acid-sub".into()));
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let orig_cutoff = score(&d)["instruments"]["acid-sub"]["params"]["filter/cutoff"]
        .as_f64()
        .unwrap();
    let t = token(&d);
    drag(&mut d, "pact-acid-sub-param-filter/cutoff", vec2(0., -60.));
    settle(&mut d, &t);
    let tweaked_cutoff = score(&d)["instruments"]["acid-sub"]["params"]["filter/cutoff"]
        .as_f64()
        .unwrap();
    assert!(tweaked_cutoff > orig_cutoff * 1.5);

    // 2. Toggle the FL wrapper gear ON, then click "Save to Library…" -> rename & confirm!
    click(&mut d, "channel-gear-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "pact-save-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.app.fl.save_plugin_prompt.is_some());
    d.app.fl.save_plugin_prompt.as_mut().unwrap().name = "Acid Sub Custom".into();
    d.frame(vec![]);
    click(&mut d, "save-plugin-confirm");
    d.wait(|a| !a.bridge.unsettled());
    for _ in 0..3 {
        d.frame(vec![]);
    }

    let expected_inst = d.dir.path().join("Plugins").join("acid-sub-custom.pact");
    assert!(
        expected_inst.is_file(),
        "expected saved instrument at {}",
        expected_inst.display()
    );
    assert!(
        d.app
            .pages
            .probes
            .contains_key("browser-item-acid-sub-custom.pact"),
        "saved plugin should appear immediately in Browser Instruments without any Places folder"
    );

    // 3. Double-click the User Library item in Browser -> loads a new channel with baked cutoff!
    d.app.close_window(Win::Channel("acid-sub".into()));
    d.frame(vec![]);
    let t = token(&d);
    let pos = at(&d, "browser-item-acid-sub-custom.pact");
    d.motion(pos);
    d.button(pos, true);
    d.button(pos, false);
    d.frame(vec![]);
    d.button(pos, true);
    d.button(pos, false);
    settle(&mut d, &t);
    assert_eq!(score(&d)["instruments"]["acid-sub-custom"]["op"], "pact");
    let loaded_cutoff = score(&d)["instruments"]["acid-sub-custom"]["params"]["filter/cutoff"]
        .as_f64()
        .unwrap();
    assert!(
        (loaded_cutoff - tweaked_cutoff).abs() < 1e-3,
        "loaded Library instrument should inherit baked cutoff {tweaked_cutoff}, got {loaded_cutoff}"
    );

    // 4. Load PACT effect onto Mixer Master, save it via Mixer FX slot menu -> appears in Audio effects!
    d.app.open_window(Win::Mixer);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let mixer_pt = d.on(&Win::Mixer);
    let t = token(&d);
    d.files(Some(mixer_pt), &[fx_pact], true);
    settle(&mut d, &t);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "mixer-slot-menu-1");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "mixer-item-save-library");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.app.fl.save_plugin_prompt.is_some());
    click(&mut d, "save-plugin-confirm");
    d.wait(|a| !a.bridge.unsettled());
    d.app.browse(crate::fl::Label::Effects);
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let expected_fx = d.dir.path().join("Plugins").join("gain-drive.pact");
    assert!(expected_fx.is_file());
    assert!(
        d.app
            .pages
            .probes
            .contains_key("browser-item-gain-drive.pact"),
        "saved PACT effect should appear immediately in Browser Audio effects"
    );

    // 5. Right-click User Library effect -> "Delete from Library" removes file & Browser entry!
    let fx_pos = at(&d, "browser-item-gain-drive.pact");
    d.motion(fx_pos);
    d.frame(vec![Input::PointerButton {
        pos: fx_pos,
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    d.frame(vec![Input::PointerButton {
        pos: fx_pos,
        button: PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "browser-delete-library");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(
        !expected_fx.exists(),
        "Delete from Library should delete the .pact file from home/Plugins"
    );
    assert!(
        !d.app
            .pages
            .probes
            .contains_key("browser-item-gain-drive.pact"),
        "deleted Library plugin should disappear immediately from Browser"
    );

    // 6. Channel rack right-click "Save to Library…" -> "Export .pact…" writes to chosen path!
    d.app.open_window(Win::ChannelRack);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let ch_btn = at(&d, "rack-button-acid-sub");
    d.motion(ch_btn);
    d.frame(vec![Input::PointerButton {
        pos: ch_btn,
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    d.frame(vec![Input::PointerButton {
        pos: ch_btn,
        button: PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "rack-menu-save-library");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert!(d.app.fl.save_plugin_prompt.is_some());
    let exported = d.dir.path().join("Exported").join("shared-acid.pact");
    d.app.probes.save_path = Some(exported.clone());
    click(&mut d, "save-plugin-export");
    d.wait(|a| !a.bridge.unsettled());
    d.frame(vec![]);
    assert!(
        exported.is_file(),
        "Export .pact… should write the standalone bundle to {}",
        exported.display()
    );
}
