use super::pages::{at, click, menu, settle, token};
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

#[path = "../../../tests/fixtures/readonly.rs"]
mod readonly;

#[test]
fn readonly_views_leave_no_unconfirmed_edits() {
    let mut d = super::untitled::launch();
    let bundle = readonly::bundle(SYNTH_SRC, "tone/drive");
    let file = d.dir.path().join("readonly.pact");
    std::fs::write(&file, serde_json::to_vec(&bundle).unwrap()).unwrap();
    let t = token(&d);
    d.app
        .edit(json!({"op":"add_track","kind":"instrument","id":"acid","pact_file":file}));
    settle(&mut d, &t);
    for kind in ["toggle", "select"] {
        let t = token(&d);
        d.app.edit(json!({"op":"plugin_view","track":"acid","view":{
            "id":kind,"title":"Drive","root":{"node":"control","kind":kind,"param":"tone/drive"}
        }}));
        settle(&mut d, &t);
        for _ in 0..4 {
            d.frame(vec![]);
        }
        let t = token(&d);
        let pos = at(&d, "pact-acid-param-tone/drive");
        d.motion(pos);
        d.button(pos, true);
        d.button(pos, false);
        if kind == "select" {
            let option = pos + vec2(0., 42.);
            d.motion(option);
            d.button(option, true);
            d.button(option, false);
        }
        d.saved();
        assert!(d.app.unconfirmed.is_empty() && d.app.pages.failed.is_empty());
        assert!(d.app.gesture.is_none());
        assert_eq!(token(&d), t);
    }
}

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

    d.app.editor.bottom.height = Some(525.);
    d.app.show_pane(crate::editor::Pane::Mixer);
    d.frame(vec![]);
    let mixer_pt = at(&d, "mixer-empty");
    let t = token(&d);
    d.files(Some(mixer_pt), &[synth_pact], true);
    settle(&mut d, &t);
    assert_eq!(score(&d)["instruments"]["acid-sub"]["op"], "pact");
    let t = token(&d);
    d.app
        .edit(json!({"op":"add_clip","track":"acid-sub","tick":0}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app.edit(json!({
        "op": "notes", "clip":"acid-sub.1",
        "set": {
            "n1": {"tick": 0, "duration": 960, "pitch": 45, "velocity": 110}
        }
    }));
    settle(&mut d, &t);

    let before_audio = d.render(16_000);
    assert!(
        rms(&before_audio) > 0.01,
        "expected audible PACT synth output"
    );

    d.app.open_window(Win::Instrument("acid-sub".into()));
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

    click(&mut d, "instrument-gear-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let expanded = texts(&mut d);
    for removed in ["PAN", "VOL", "TRACK"] {
        assert!(
            !expanded.iter().any(|s| s == removed),
            "{removed} in {expanded:?}"
        );
    }
    for expected in ["Cut itself", "Swing", "Save to Library…"] {
        assert!(
            expanded.iter().any(|s| s == expected),
            "gear ON should reveal {expected:?} in {expanded:?}"
        );
    }
    click(&mut d, "instrument-gear-acid-sub");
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

    d.app.select_track("backing");
    d.app.close_window(Win::Instrument("acid-sub".into()));
    d.frame(vec![]);
    assert!(!d
        .app
        .editor
        .windows
        .is_visible(&Win::Instrument("acid-sub".into())));
    let t = token(&d);
    d.app.edit(json!({
        "op": "plugin_view",
        "track": "acid-sub",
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
            .editor
            .windows
            .is_visible(&Win::Instrument("acid-sub".into())),
        "pushing plugin_view should automatically open the Instrument window"
    );
    assert_eq!(
        d.app.editor.windows.focused(),
        Some(&Win::Instrument("acid-sub".into())),
        "pushing plugin_view should bring the Instrument window to the foreground"
    );
    assert_eq!(d.app.editor.track, "acid-sub");
    let jit_texts = texts(&mut d);
    assert!(
        jit_texts.iter().any(|s| s == "Bass Punch")
            && jit_texts.iter().any(|s| s == "AGENT VIEW")
            && jit_texts.iter().any(|s| s == "Plugin UI")
            && !jit_texts.iter().any(|s| s == "All controls" || s == "Save to Library…"),
        "expected polished Agent View bar with title, AGENT VIEW badge, and Plugin UI dismiss button in {jit_texts:?}"
    );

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

    let t = token(&d);
    click(&mut d, "pact-view-acid-sub-back");
    settle(&mut d, &t);
    assert!(score(&d)["instruments"]["acid-sub"].get("view").is_none());

    let before = score(&d).clone();
    let file = d.dir.path().join("Kick.wav");
    fixture::write_sound(&file, "Kick").unwrap();
    let target = d
        .app
        .editor
        .windows
        .rect(&Win::Instrument("acid-sub".into()))
        .unwrap()
        .center();
    let t = token(&d);
    d.files(Some(target), &[file], true);
    settle(&mut d, &t);
    assert!(score(&d)["playlist"]["samplers"]["acid-sub"].is_object());
    assert_eq!(
        score(&d)["playlist"]["placements"],
        before["playlist"]["placements"]
    );
    super::mixer::undo(&mut d);
    assert_eq!(score(&d), &before);

    d.app.close_window(Win::Instrument("acid-sub".into()));
    d.frame(vec![]);

    d.app.editor.bottom.height = Some(525.);
    d.app.show_pane(crate::editor::Pane::Mixer);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "mixer-backing");
    let mixer_pt = at(&d, "mixer-slot-1");
    let t = token(&d);
    d.files(Some(mixer_pt), &[fx_pact], true);
    settle(&mut d, &t);
    assert_eq!(score(&d)["effects"]["gain-drive"]["op"], "pact");

    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "mixer-slot-1");
    for _ in 0..4 {
        d.frame(vec![]);
    }
    assert!(
        d.app
            .editor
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

    d.app.close_window(Win::Effect("gain-drive".into()));
    d.frame(vec![]);
    assert!(!d
        .app
        .editor
        .windows
        .is_visible(&Win::Effect("gain-drive".into())));
    let t = token(&d);
    d.app.edit(json!({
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
            .editor
            .windows
            .is_visible(&Win::Effect("gain-drive".into())),
        "pushing plugin_view on an effect should automatically open Win::Effect"
    );
    assert_eq!(
        d.app.editor.windows.focused(),
        Some(&Win::Effect("gain-drive".into())),
        "pushing plugin_view on an effect should foreground Win::Effect"
    );
    let view = texts(&mut d);
    for expected in ["Boost Trim", "AGENT VIEW", "Back"] {
        assert!(view.iter().any(|s| s == expected), "{expected} in {view:?}");
    }
    super::mixer::hear(&mut d);
    d.app.close_window(Win::Effect("gain-drive".into()));
    for _ in 0..8 {
        super::mixer::undo(&mut d);
    }
    compare(&d.render(16_000), &before_audio);
    for _ in 0..3 {
        super::mixer::undo(&mut d);
    }
    assert!(score(&d)["tracks"].get("acid-sub").is_none());
}

#[test]
fn mixer_and_effect_mix_cancel_at_unwritten_unity() {
    let mut d = super::pages::open();
    d.app.editor.bottom.height = Some(525.);
    d.app.show_pane(crate::editor::Pane::Mixer);
    d.frame(vec![]);
    d.frame(vec![]);
    let path = write_pact(d.dir.path(), "gain-drive.pact", FX_SRC, None);
    let t = token(&d);
    d.files(Some(at(&d, "mixer-keys")), &[path], true);
    settle(&mut d, &t);
    let t = token(&d);
    fixtures::edit(&d.workspace(), json!([{"path":["playlist","fx"]}])).unwrap();
    settle(&mut d, &t);
    click(&mut d, "mixer-keys");
    let original = token(&d);
    let history = d.app.pages.history(true);
    let audio = d.render(16_000);
    assert!(score(&d)["playlist"]["fx"].get("gain-drive").is_none());
    for probe in ["mixer-slot-mix-2", "effect-mix-gain-drive"] {
        if probe == "effect-mix-gain-drive" {
            click(&mut d, "mixer-slot-2");
            click(&mut d, "effect-gear-gain-drive");
        }
        let a = at(&d, probe);
        d.motion(a);
        d.button(a, true);
        d.motion(a + vec2(0., 40.));
        assert!(d.app.gesture.is_some(), "{probe}");
        d.motion(a);
        d.button(a, false);
        super::pages::saved(&mut d);
        assert!(d.app.gesture.is_none(), "{probe}");
        assert_eq!(token(&d), original, "{probe}");
        assert_eq!(d.app.pages.history(true), history, "{probe}");
        assert!(score(&d)["playlist"]["fx"].get("gain-drive").is_none());
        compare(&d.render(16_000), &audio);
    }
}

#[test]
fn dropping_pact_effects_on_a_strip_fills_its_first_free_slot() {
    let mut d = super::pages::open();
    d.app.editor.bottom.height = Some(525.);
    d.app.show_pane(crate::editor::Pane::Mixer);
    d.frame(vec![]);
    d.frame(vec![]);
    let original = score(&d).clone();
    let dry = super::mixer::hear(&mut d);
    let path = write_pact(d.dir.path(), "gain-drive.pact", FX_SRC, None);
    let target = at(&d, "mixer-keys");
    let t = token(&d);
    d.files(Some(target), &[path], true);
    settle(&mut d, &t);
    assert_eq!(
        score(&d)["tracks"]["keys"]["effects"],
        json!(["colour", "gain-drive"])
    );
    let wet = super::mixer::hear(&mut d);
    assert!(wet != dry);
    click(&mut d, "mixer-keys");
    click(&mut d, "mixer-slot-2");
    d.app.select_track("backing");
    d.frame(vec![]);
    assert!(texts(&mut d).iter().any(|s| s == "gain-drive (Keys)"));
    click(&mut d, "effect-gear-gain-drive");
    assert!(texts(&mut d).iter().any(|s| s == "S2"));
    let t = token(&d);
    click(&mut d, "effect-light-gain-drive");
    settle(&mut d, &t);
    assert_eq!(score(&d)["playlist"]["bypassed"]["gain-drive"][0], "keys");
    compare(&super::mixer::hear(&mut d), &dry);
    super::mixer::undo(&mut d);
    let t = token(&d);
    drag(&mut d, "effect-mix-gain-drive", vec2(0., 65.));
    settle(&mut d, &t);
    let mix = score(&d)["playlist"]["fx"]["gain-drive"]["mix"]
        .as_f64()
        .unwrap();
    assert!((0.0..1.).contains(&mix));
    assert_ne!(super::mixer::hear(&mut d), wet);
    super::mixer::undo(&mut d);
    compare(&super::mixer::hear(&mut d), &wet);
    super::mixer::undo(&mut d);
    assert_eq!(score(&d), &original);
    compare(&super::mixer::hear(&mut d), &dry);
}

#[test]
fn browser_discovers_and_loads_pact_plugins_from_places_folder() {
    let mut d = super::untitled::launch();
    let library = d.dir.path().join("PactLibrary");
    std::fs::create_dir_all(&library).unwrap();
    let _ = write_pact(&library, "acid-sub.pact", SYNTH_SRC, None);
    let _ = write_pact(&library, "gain-drive.pact", FX_SRC, None);

    d.app.editor.browser.folders.push(library);
    d.app.editor.browser.label = crate::editor::Label::Instruments;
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

    d.app.editor.browser.label = crate::editor::Label::Effects;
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
    super::mixer::undo(&mut d);
    super::mixer::undo(&mut d);
    assert!(score(&d)["tracks"].get("acid-sub").is_none());
}

#[test]
fn wrong_category_pact_drops_on_mixer_are_refused_without_unconfirmed_edits() {
    let mut d = super::pages::open();
    d.app.editor.browser.collapsed = true;
    d.app.editor.bottom.height = Some(525.);
    d.app.show_pane(crate::editor::Pane::Mixer);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let instrument = write_pact(d.dir.path(), "acid-sub.pact", SYNTH_SRC, None);
    let effect = write_pact(d.dir.path(), "gain-drive.pact", FX_SRC, None);
    let original_score = score(&d).clone();
    let original_token = token(&d);

    let assert_drop_refused = |d: &mut Desktop, plugin: &PathBuf, target: &str| {
        let position = at(d, target);
        d.files(Some(position), std::slice::from_ref(plugin), true);
        super::pages::saved(d);
        assert_eq!(token(d), original_token, "{target}");
        assert_eq!(score(d), &original_score, "{target}");
        assert!(
            d.app.unconfirmed.is_empty(),
            "{target} left unconfirmed edits {:?}",
            d.app.unconfirmed
        );
        assert!(
            d.app.pages.failed.is_empty(),
            "{target} failed with {}",
            d.app.pages.failed
        );
        assert!(matches!(d.app.dialog, Dialog::None), "{target}");
    };

    assert_drop_refused(&mut d, &effect, "mixer-empty");
    assert_drop_refused(&mut d, &instrument, "mixer-keys");
    click(&mut d, "mixer-keys");
    assert_drop_refused(&mut d, &instrument, "mixer-slot-2");
}

#[test]
fn save_to_library_dialog_auto_populates_browser_preserves_baked_state_and_deletes_cleanly() {
    let mut d = super::untitled::launch();
    let synth_pact = write_pact(d.dir.path(), "acid-sub.pact", SYNTH_SRC, None);
    let fx_pact = write_pact(d.dir.path(), "gain-drive.pact", FX_SRC, None);

    assert!(d.app.editor.browser.folders.is_empty());

    d.app.editor.bottom.height = Some(525.);
    d.app.show_pane(crate::editor::Pane::Mixer);
    d.frame(vec![]);
    let mixer_pt = at(&d, "mixer-empty");
    let t = token(&d);
    d.files(Some(mixer_pt), &[synth_pact], true);
    settle(&mut d, &t);
    d.app.open_window(Win::Instrument("acid-sub".into()));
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

    click(&mut d, "instrument-gear-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "pact-save-acid-sub");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    assert_eq!(
        d.app.editor.save_plugin_prompt.as_ref().unwrap().target,
        crate::editor::SavePluginTarget::Track("acid-sub".into())
    );
    d.app.editor.save_plugin_prompt.as_mut().unwrap().name = "Acid Sub Custom".into();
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

    d.app.close_window(Win::Instrument("acid-sub".into()));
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

    d.app.show_pane(crate::editor::Pane::Mixer);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "mixer-backing");
    let mixer_pt = at(&d, "mixer-slot-1");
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
    assert!(d.app.editor.save_plugin_prompt.is_some());
    click(&mut d, "save-plugin-confirm");
    d.wait(|a| !a.bridge.unsettled());
    d.app.browse(crate::editor::Label::Effects);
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

    d.app.editor.bottom.height = Some(325.);
    for (target, item) in [
        ("mixer-acid-sub", "mixer-track-save-library"),
        ("track-acid-sub", "track-menu-save-library"),
    ] {
        super::mixer::right_click(&mut d, target);
        click(&mut d, item);
        d.frame(vec![]);
        assert_eq!(
            d.app.editor.save_plugin_prompt.as_ref().unwrap().target,
            crate::editor::SavePluginTarget::Track("acid-sub".into())
        );
        if target.starts_with("mixer") {
            d.key(Key::Escape, Modifiers::NONE);
            d.frame(vec![]);
            assert!(d.app.editor.save_plugin_prompt.is_none());
        }
    }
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

const DOWNBEAT_SRC: &str = r#"
plugin "Downbeat" { id: "org.pact.rehearsal.downbeat", kind: instrument, voices: 1 }

voice {
    fn render(note: Note) -> (f32, f32) {
        let accent = if beat - bar_start < 0.5 { 0.4 } else { 0.1 };
        let swell = 0.05 * sine(beat_phase(1.0));
        (accent + swell, bar * 0.01 + tempo * 0.0001)
    }
}
"#;

const LANTERN_SRC: &str = r#"
plugin "Lantern" { id: "org.pact.rehearsal.lantern", kind: instrument, voices: 1 }

state {
    let shade: f32 = 0.0;
    let told: f32 = 0.0;
}

fn track_changed() {
    told = told + 1.0;
    shade = has_track_color * (0.1 + track_red * 0.4 + track_green * 0.2 + track_blue * 0.1);
}

voice {
    fn render(note: Note) -> (f32, f32) {
        (0.0, 0.0)
    }
}

fn process(l: f32, r: f32) -> (f32, f32) {
    (l + shade, r + told * 0.01)
}
"#;

fn pact_song(source: &str, id: &str, beats: u64) -> Desktop {
    let mut d = super::untitled::launch();
    for op in [
        json!({"op":"add_track","kind":"instrument","id":id,"pact_source":source}),
        json!({"op":"add_clip","track":id,"tick":0}),
        json!({"op":"notes","clip":format!("{id}.1"),"set":{
            "n1":{"tick":0,"duration":960 * beats,"pitch":60,"velocity":100}
        }}),
    ] {
        let t = token(&d);
        d.app.edit(op);
        settle(&mut d, &t);
    }
    assert_eq!(score(&d)["instruments"][id]["op"], "pact");
    d
}

fn plays_as_rendered(d: &mut Desktop, frames: usize) {
    d.caught_up();
    let reference = d.reference();
    assert!(reference.len() > frames);
    d.space();
    d.wait(|s| s.playing());
    compare(&d.pull(frames), &reference[..frames]);
    d.space();
    assert!(!d.app.playing());
}

#[test]
fn a_pact_instrument_hears_the_meter_project_settings_set() {
    let mut d = pact_song(DOWNBEAT_SRC, "downbeat", 12);
    menu(&mut d, "OPTIONS", "project-settings");
    for _ in 0..3 {
        d.frame(vec![]);
    }
    click(&mut d, "meter-beats");
    let t = token(&d);
    click(&mut d, "meter-beats-3");
    settle(&mut d, &t);
    d.key(Key::Escape, Modifiers::NONE);
    assert_eq!(score(&d)["meter"], json!([3, 4]));
    plays_as_rendered(&mut d, 100_000);
}

#[test]
fn a_pact_instrument_hears_a_tempo_change_as_rendered() {
    let mut d = pact_song(DOWNBEAT_SRC, "downbeat", 12);
    let t = token(&d);
    d.app
        .edit(json!({"op":"arrange","edits":[{"path":["tempo"],"value":[[0, 100], [2, 140]]}]}));
    settle(&mut d, &t);
    plays_as_rendered(&mut d, 100_000);
}

#[test]
fn recolouring_or_renaming_a_playing_track_reaches_its_pact_instrument() {
    let mut d = pact_song(LANTERN_SRC, "lantern", 64);
    d.caught_up();
    d.space();
    d.wait(|s| s.playing());
    let heard = |d: &mut Desktop| *d.pull(4800).last().unwrap();
    let rendered = |d: &Desktop| d.render(4800)[4799];
    let first = heard(&mut d);
    assert!(first[1] > 0.0, "told once when it opened");
    assert_eq!(first[0], rendered(&d)[0]);
    for (step, (name, color)) in [("Lantern", "#b85a5a"), ("Lamp", "#b85a5a")]
        .into_iter()
        .enumerate()
    {
        let t = token(&d);
        d.app
            .edit(json!({"op":"track","track":"lantern","name":name,"color":color}));
        settle(&mut d, &t);
        d.caught_up();
        let now = heard(&mut d);
        assert!(d.app.playing());
        let told = now[1] / first[1];
        assert!(
            (told - (step + 2) as f32).abs() < 1e-3,
            "step {step}: told {told} times"
        );
        assert_eq!(now[0], rendered(&d)[0], "step {step}: the colour");
        assert_ne!(now[0], first[0], "step {step}: the colour");
    }
    d.space();
}
