//! PACT admission, edit atomicity and playback. Synthetic, file-only, no device.
use anyhow::Result;
use philoop_agent::Desk;
use philoop_engine::{
    batch,
    pact::{
        self,
        spec::{Event, PluginBundle, Transport},
    },
};
use philoop_music::{project, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs};

#[path = "../../tests/fixtures/readonly.rs"]
mod readonly;

const FRAMES: usize = 8192;
type Stereo = Vec<[f32; 2]>;

const SYNTH: &str = r#"
plugin "Signal" { id: "org.philoop.test.signal", kind: instrument, voices: 2, }
voice {
    let phase: f32 = 0.0;
    fn render(note: Note) -> (f32, f32) {
        phase = wrap(phase + note.hz * inv_sample_rate);
        let y = sine(phase) * note.gate * 0.5;
        (y, y * 0.5)
    }
}
"#;
const FX: &str = r#"
plugin "Level" { id: "org.philoop.test.level", kind: effect, }
"#;
// Every output affects the stereo signal on its own. No dependence on render mode.
const CONTROLS: &str = r#"
param tone: pct = 0.25 (0.0..1.0)
param bright: bool = false
param mode: int = 0 (0..1, labels: ["Low", "High"])
param gain: pct = 0.75 (0.0..1.0)
fn process(l: f32, r: f32) -> (f32, f32) {
    let a = if bright { 0.25 } else { 0.0 };
    let b = if mode == 1 { 0.25 } else { 0.0 };
    let g = gain * (0.5 + tone + a + b);
    (l * g, r * g)
}
"#;

fn matching(plugin: &str) -> Result<PluginBundle> {
    // Extend the shared fixture's single readonly flag to bool and enum too.
    // Keep the padded descriptor's size and rebuild the checksum from real Wasm.
    let mut bundle = readonly::bundle(&format!("{plugin}{CONTROLS}"), "tone");
    let mut wasm = bundle.decode_wasm().unwrap();
    let old = serde_json::to_vec(&bundle.manifest)?;
    let pos = wasm.windows(old.len()).position(|w| w == old).unwrap();
    for p in &mut bundle.manifest.params {
        if matches!(p.key.as_str(), "bright" | "mode") {
            p.readonly = true;
        }
    }
    let mut new = serde_json::to_vec(&bundle.manifest)?;
    assert_eq!(new.len() + 2, old.len());
    new.resize(old.len(), b' ');
    wasm[pos..pos + old.len()].copy_from_slice(&new);
    let bundle = PluginBundle::from_wasm(bundle.manifest, &wasm).unwrap();
    verify_guest(&bundle)?;
    Ok(bundle)
}

fn verify_guest(bundle: &PluginBundle) -> Result<()> {
    let inst = pact::shared_engine()?
        .compile_bundle(bundle)?
        .instantiate(48000., 128, None, None)?;
    assert_eq!(inst.manifest(), &bundle.manifest);
    Ok(())
}

fn id(bundle: &PluginBundle, key: &str) -> u32 {
    bundle.manifest.param_by_key(key).unwrap().id
}

struct Song {
    desk: Desk,
    track: String,
    fx: String,
    synth: PluginBundle,
    effect: PluginBundle,
    _dir: tempfile::TempDir,
}

impl Song {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("song.phlp");
        let synth = matching(SYNTH)?;
        let effect = matching(FX)?;
        let instrument = dir.path().join("voice.pact");
        let processor = dir.path().join("level.pact");
        fs::write(&instrument, serde_json::to_vec(&synth)?)?;
        fs::write(&processor, serde_json::to_vec(&effect)?)?;
        let mut desk = Desk::default();
        let mut v = desk.request(&json!({"op":"new","path":path,"bpm":120}), false)?;
        v = desk.request(&json!({"op":"add_track","kind":"instrument","pact_file":instrument,"token":v["token"]}),false)?;
        let track = v["id"].as_str().unwrap().to_owned();
        v = desk.request(
            &json!({"op":"add_clip","track":track,"tick":0,"token":v["token"]}),
            false,
        )?;
        v = desk.request(
            &json!({"op":"notes","token":v["token"],"clip":v["id"],"set":{
            "held":{"tick":0,"duration":960,"pitch":57,"velocity":110}}}),
            false,
        )?;
        v = desk.request(&json!({"op":"add_effect","track":track,"slot":1,"pact_file":processor,"token":v["token"]}),false)?;
        let fx = v["id"].as_str().unwrap().to_owned();
        for node in [
            &v["score"]["instruments"][&track],
            &v["score"]["effects"][&fx],
        ] {
            for params in [&node["params"], &node["state"]["params"]] {
                assert!(params["gain"].is_number());
                for key in ["tone", "bright", "mode"] {
                    assert!(params.get(key).is_none());
                }
            }
        }
        Ok(Self {
            desk,
            track,
            fx,
            synth,
            effect,
            _dir: dir,
        })
    }

    fn node(&self, fx: bool) -> (&str, &str, &PluginBundle) {
        if fx {
            ("effects", &self.fx, &self.effect)
        } else {
            ("instruments", &self.track, &self.synth)
        }
    }

    fn lanes(&self, fx: bool, curves: Value) -> Value {
        let (kind, node, _) = self.node(fx);
        json!({"path":[kind,node,"automation"], "value":curves})
    }
}

fn step(value: f64) -> Value {
    json!({"mode":"step","points":[[0,value]]})
}

fn gain() -> Value {
    json!({"mode":"step","points":[[23,0.5],[129,1.0],[256,0.25]]})
}

// Read both paths from the current revision, even when a supposedly forbidden
// edit succeeded. Never let a stale-token error stand in for a sound comparison.
struct Audio {
    preview: Stereo,
    batch: Stereo,
}

fn delta(label: &str, a: &[[f32; 2]], b: &[[f32; 2]]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mut peak = 0.0_f64;
    let mut sum = 0.0;
    for (x, y) in a.iter().flatten().zip(b.iter().flatten()) {
        let d = f64::from(*x) - f64::from(*y);
        assert!(d.is_finite());
        peak = peak.max(d.abs());
        sum += d * d;
    }
    let rms = (sum / (2 * a.len()) as f64).sqrt();
    eprintln!(
        "{label} frames={} max_diff={peak:.9} rms_diff={rms:.9}",
        a.len()
    );
    peak
}

impl Audio {
    fn read(desk: &Desk, view: &Value) -> Result<Self> {
        let preview = desk.preview(view["token"].as_str().unwrap(), &json!([0, FRAMES]))?;
        assert_eq!(preview.len(), FRAMES);
        for ch in 0..2 {
            assert!(
                preview.iter().any(|f| f[ch].abs() > 0.01),
                "silent channel {ch}"
            );
        }
        let store = tempfile::tempdir()?;
        let mut graph = view["project"].clone();
        graph["format"] = json!("philoop.graph/1");
        let (_, clips) = batch::local::run(
            &json!({
                "action":"preview","start":0,"stop":FRAMES,"project":graph,
                "root":desk.path()?.parent().unwrap(),"store":store.path(),"fresh":true
            }),
            |_| anyhow::bail!("unexpected processor"),
        )?;
        let signal = &clips[graph["output"].as_str().unwrap()];
        assert_eq!((signal.frames, signal.channels), (FRAMES, 2));
        let batch: Stereo = (0..FRAMES)
            .map(|i| [signal.row(0)[i], signal.row(1)[i]])
            .collect();
        assert!(delta("preview vs fresh Batch", &preview, &batch) < 1e-6);
        Ok(Self { preview, batch })
    }

    fn unchanged(&self, after: &Self) -> bool {
        delta("preview before/after", &self.preview, &after.preview);
        delta("Batch before/after", &self.batch, &after.batch);
        self.preview == after.preview && self.batch == after.batch
    }

    fn changed(&self, after: &Self) {
        assert!(delta("preview control", &self.preview, &after.preview) > 0.01);
        assert!(delta("Batch control", &self.batch, &after.batch) > 0.01);
    }
}

struct Snapshot {
    view: Value,
    history: Value,
    bytes: Vec<u8>,
    plugins: BTreeMap<String, Vec<u8>>,
    audio: Audio,
}

impl Snapshot {
    fn take(desk: &mut Desk) -> Result<Self> {
        let view = desk.request(&json!({"op":"inspect"}), false)?;
        let history = desk.request(&json!({"op":"edit_history","token":view["token"]}), false)?;
        let bytes = fs::read(desk.path()?)?;
        let mut plugins = BTreeMap::new();
        for entry in fs::read_dir(desk.path()?.parent().unwrap().join("Plugins"))? {
            let entry = entry?;
            plugins.insert(
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path())?,
            );
        }
        let audio = Audio::read(desk, &view)?;
        Ok(Self {
            view,
            history,
            bytes,
            plugins,
            audio,
        })
    }

    fn assert_rejected(&self, desk: &mut Desk, result: &Result<Value>, reason: &str) -> Result<()> {
        self.check(&Self::take(desk)?, result, reason)
    }

    fn check(&self, after: &Self, result: &Result<Value>, reason: &str) -> Result<()> {
        let err = outcome(result);
        let bytes = self.bytes == after.bytes;
        let token = self.view["token"] == after.view["token"];
        let score = self.view["score"] == after.view["score"];
        let digest = self.view["digest"] == after.view["digest"];
        let history = self.history == after.history;
        let pins = self.view["files"] == after.view["files"] && self.plugins == after.plugins;
        let audio = self.audio.unchanged(&after.audio);
        eprintln!("response={err} unchanged: bytes={bytes} token={token} score={score} digest={digest} history={history} pins_and_plugins={pins} audio={audio}");
        assert!(
            result.is_err()
                && err.to_lowercase().contains(reason)
                && bytes
                && token
                && score
                && digest
                && history
                && pins
                && audio,
            "expected atomic {reason} refusal, got {err}; see unchanged fields and stereo deltas"
        );
        Ok(())
    }
}

fn outcome(result: &Result<Value>) -> String {
    match result {
        Ok(_) => "ACCEPTED".to_owned(),
        Err(e) => format!("{e:#}"),
    }
}

fn arrange(desk: &mut Desk, v: &Value, edits: Value) -> Result<Value> {
    desk.request(
        &json!({"op":"arrange","token":v["token"],"edits":edits}),
        false,
    )
}

fn blocked(fx: bool, key: &str, numeric: bool, mixed: bool) -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    let (_, _, bundle) = song.node(fx);
    let target = if numeric {
        id(bundle, key).to_string()
    } else {
        key.to_owned()
    };
    let mut curves = json!({&target:step(1.0)});
    let mut edits = vec![];
    if mixed {
        curves["gain"] = gain();
        let (other, node, _) = song.node(!fx);
        edits.push(json!({"path":[other,node,"params","gain"],"value":0.5}));
    }
    edits.push(song.lanes(fx, curves));
    if fx {
        edits.reverse();
    }
    eprintln!("arrange {}", json!(edits));
    let result = arrange(&mut song.desk, &before.view, json!(edits));
    before.assert_rejected(&mut song.desk, &result, "read-only")
}

// Each case gets its own workspace and assertion, even on a broken revision.
macro_rules! blocked_cases {
    ($($name:ident, $fx:literal, $key:literal, $numeric:literal, $mixed:literal;)*) => {
        $(
            #[test]
            fn $name() -> Result<()> { blocked($fx,$key,$numeric,$mixed) }
        )*
    }
}
blocked_cases! {
    synth_float_key, false, "tone", false, false;
    synth_float_id, false, "tone", true, false;
    synth_bool_key, false, "bright", false, false;
    synth_bool_id, false, "bright", true, false;
    synth_enum_key, false, "mode", false, false;
    synth_enum_id, false, "mode", true, false;
    fx_float_key, true, "tone", false, false;
    fx_float_id, true, "tone", true, false;
    fx_bool_key, true, "bright", false, false;
    fx_bool_id, true, "bright", true, false;
    fx_enum_key, true, "mode", false, false;
    fx_enum_id, true, "mode", true, false;
    mixed_synth_invalid_last, false, "tone", false, true;
    mixed_fx_invalid_first, true, "bright", true, true;
}

#[test]
fn float_and_bool_together() -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    let edits = json!([song.lanes(false, json!({"tone":step(1.0),"bright":step(1.0)}))]);
    let result = arrange(&mut song.desk, &before.view, edits);
    before.assert_rejected(&mut song.desk, &result, "read-only")
}

#[test]
fn direct_edit_without_preparation() -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    let result = project(
        song.desk.path()?,
        json!({"op":"edit","actor":"agent","expected":before.view["token"],
        "edits":[song.lanes(false,json!({"tone":step(1.0)}))]}),
    );
    before.assert_rejected(&mut song.desk, &result, "read-only")
}

#[test]
fn temporary_preview_refuses_forbidden_edits() -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    let result = project(
        song.desk.path()?,
        json!({"op":"preview","start":0,"stop":512,"expected":before.view["token"],
        "edits":[song.lanes(true,json!({"tone":step(1.0)}))]}),
    );
    before.assert_rejected(&mut song.desk, &result, "read-only")
}

#[test]
fn writable_sibling_and_other_node_can_change_together() -> Result<()> {
    for fx in [false, true] {
        let mut song = Song::new()?;
        let before = Snapshot::take(&mut song.desk)?;
        let (kind, node, _) = song.node(!fx);
        let mut edits = vec![
            json!({"path":[kind,node,"params","gain"],"value":0.5}),
            song.lanes(fx, json!({"gain":gain()})),
        ];
        if fx {
            edits.reverse();
        }
        let v = arrange(&mut song.desk, &before.view, json!(edits))?;
        let (kind, node, _) = song.node(!fx);
        assert_eq!(v["score"][kind][node]["params"]["gain"], 0.5);
        let (kind, node, _) = song.node(fx);
        assert_eq!(v["score"][kind][node]["automation"]["gain"], gain());
        before.audio.changed(&Audio::read(&song.desk, &v)?);
    }
    Ok(())
}

#[test]
fn direct_set_is_already_atomic() -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    let result = song.desk.request(
        &json!({"op":"plugin_set","track":song.track,"token":before.view["token"],
        "params":{"gain":0.5,"tone":1.0}}),
        false,
    );
    before.assert_rejected(&mut song.desk, &result, "read-only")
}

fn control(fx: bool) -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    let by_name = song.lanes(fx, json!({"gain":gain()}));
    let by_id = song.lanes(fx, json!({id(song.node(fx).2,"gain").to_string():gain()}));
    let named = arrange(&mut song.desk, &before.view, json!([by_name]))?;
    let changed = Audio::read(&song.desk, &named)?;
    before.audio.changed(&changed);
    // Implicit hold, then the two steps straddling block boundaries.
    for (a, b, g) in [(0, 129, 0.5), (129, 256, 1.0), (256, FRAMES, 0.25)] {
        let expected: Stereo = before.audio.preview[a..b]
            .iter()
            .map(|f| f.map(|x| x * g / 0.75))
            .collect();
        assert!(delta("gain segment", &expected, &changed.preview[a..b]) < 1e-6);
    }
    let undo = song.desk.request(
        &json!({"op":"undo","token":named["token"],"checked":before.view["digest"]}),
        false,
    )?;
    assert!(before.audio.unchanged(&Audio::read(&song.desk, &undo)?));
    let redo = song.desk.request(
        &json!({"op":"redo","token":undo["token"],"checked":named["digest"]}),
        false,
    )?;
    assert!(changed.unchanged(&Audio::read(&song.desk, &redo)?));
    let numeric = arrange(&mut song.desk, &redo, json!([by_id]))?;
    assert_ne!(numeric["token"], redo["token"]);
    assert!(changed.unchanged(&Audio::read(&song.desk, &numeric)?));
    let mut fresh = Desk::default();
    let reopened = fresh.request(&json!({"op":"open","path":song.desk.path()?}), false)?;
    assert_eq!(reopened["score"], numeric["score"]);
    assert!(changed.unchanged(&Audio::read(&fresh, &reopened)?));
    Ok(())
}

#[test]
fn writable_synth_key_id_undo_redo_reopen() -> Result<()> {
    control(false)
}
#[test]
fn writable_fx_key_id_undo_redo_reopen() -> Result<()> {
    control(true)
}

// Build pinned sequence-zero songs independently of arrange, like an older file.
// The valid gain lane must still play when an obsolete output lane is present.
fn legacy(fx: bool) -> Result<()> {
    let mut song = Song::new()?;
    let base = Snapshot::take(&mut song.desk)?;
    let (kind, node, bundle) = song.node(fx);
    let hear = |name: &str, curves: Value| -> Result<(Audio, Stereo, Stereo)> {
        let path = song.desk.path()?.with_file_name(format!("{name}.phlp"));
        let mut score = base.view["score"].clone();
        score[kind][node]["automation"] = curves.clone();
        project(
            &path,
            json!({"op":"create","rate":48000,"files":base.view["files"],"score":score}),
        )?;
        let bytes = fs::read(&path)?;
        let mut desk = Desk::default();
        let view = desk.request(&json!({"op":"open","path":path}), false)?;
        assert_eq!(view["score"][kind][node]["automation"], curves);
        let audio = Audio::read(&desk, &view)?;
        let manual = {
            let mut s = Session::open_native(&path, "musician", Stop::default())?;
            s.prepare(128, Output::Manual, Registry::default())?;
            s.command(json!({"op":"play","epoch":0,"repeat":false,"visits":[[0,FRAMES]]}))?;
            s.pull(FRAMES)?
        };
        let wav = path.with_extension("wav");
        project(
            &path,
            json!({"op":"export","expected":view["token"],"start":0,"stop":FRAMES,"out":wav,"tail":"cut"}),
        )?;
        let mut reader = hound::WavReader::open(wav)?;
        assert_eq!(reader.spec().channels, 2);
        let samples = reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?;
        assert_eq!(samples.len(), 2 * FRAMES);
        let exported: Stereo = samples.as_chunks::<2>().0.to_vec();
        assert!(delta("preview vs Manual", &audio.preview, &manual) < 1e-6);
        assert!(delta("preview vs WAV", &audio.preview, &exported) < 1e-6);
        assert!(bytes == fs::read(path)?, "playback rewrote the snapshot");
        Ok((audio, manual, exported))
    };
    let (valid, manual, wav) = hear("valid", json!({"gain":gain()}))?;
    base.audio.changed(&valid);
    let (mixed, other, export) = hear(
        "legacy",
        json!({"gain":gain(),"tone":step(1.0),
        id(bundle,"bright").to_string():step(1.0)}),
    )?;
    let same = valid.unchanged(&mixed);
    delta("Manual valid vs legacy", &manual, &other);
    delta("WAV valid vs legacy", &wav, &export);
    assert!(
        same && manual == other && wav == export,
        "legacy output automation changed the valid-only mix"
    );
    Ok(())
}

#[test]
fn legacy_synth_plays_only_writable_steps() -> Result<()> {
    legacy(false)
}
#[test]
fn legacy_fx_plays_only_writable_steps() -> Result<()> {
    legacy(true)
}

// Test the two playback defenses independently. Filtering in either one alone
// would otherwise hide a broken lower or higher layer in the legacy mix test.
#[test]
fn expansion_keeps_only_known_writable_steps() -> Result<()> {
    let b = matching(SYNTH)?;
    let curves = json!({"tone":gain(),id(&b,"mode").to_string():step(1.0),
        "absent":step(1.),u32::MAX.to_string():step(0.9),"gain":gain()});
    let steps = pact::step_events(&b.manifest, &curves)?;
    let actual: Vec<_> = steps.iter().map(|s| (s.frame, s.event)).collect();
    let expected: Vec<_> = [(0, 0.5), (23, 0.5), (129, 1.0), (256, 0.25)]
        .into_iter()
        .map(|(at, value)| {
            (
                at,
                Event::ParamChange {
                    frame: 0,
                    id: id(&b, "gain"),
                    value,
                },
            )
        })
        .collect();
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn host_filters_changes_without_losing_writable_events() -> Result<()> {
    let b = matching(FX)?;
    let process = |events: &[Event]| -> Result<(f64, f64, Stereo)> {
        let mut inst = pact::shared_engine()?
            .compile_bundle(&b)?
            .instantiate(48000., 128, None, None)?;
        let mut l = [0.; 128];
        let mut r = [0.; 128];
        inst.process(
            &[&[0.5; 128], &[0.25; 128]],
            &mut [&mut l, &mut r],
            128,
            events,
            &Transport::default(),
        )?;
        Ok((
            inst.get_param(id(&b, "tone"))?,
            inst.get_param(id(&b, "gain"))?,
            (0..128).map(|i| [l[i], r[i]]).collect(),
        ))
    };
    let change = |frame, id, value| Event::ParamChange { frame, id, value };
    let first = change(5, id(&b, "gain"), 0.25);
    let last = change(64, id(&b, "gain"), 1.);
    let good = process(&[first, last])?;
    let mixed = process(&[
        change(0, id(&b, "tone"), 1.),
        first,
        change(17, u32::MAX, 0.5),
        last,
    ])?;
    assert_eq!((good.0, good.1), (0.25, 1.0));
    assert_ne!(good.2[4], good.2[5]);
    assert_ne!(good.2[63], good.2[64]);
    delta("raw host valid vs mixed", &good.2, &mixed.2);
    assert_eq!((mixed.0, mixed.1), (good.0, good.1), "raw host tone/gain");
    assert!(mixed.2 == good.2);
    Ok(())
}

// Only the OUTER tone flag changes. Decode checks packaging and the checksum.
// A bundle that passes those checks must still agree with pact_describe.
fn pair(guest_readonly: bool, tag: &str) -> (PluginBundle, PluginBundle) {
    let source = format!("{SYNTH}{CONTROLS}").replace("test.signal", &format!("test.signal-{tag}"));
    let good = if guest_readonly {
        readonly::bundle(&source, "tone")
    } else {
        pact::lang::compile(&source).unwrap().bundle
    };
    let mut bad = good.clone();
    let tone = bad
        .manifest
        .params
        .iter_mut()
        .find(|p| p.key == "tone")
        .unwrap();
    assert_eq!(tone.readonly, guest_readonly);
    tone.readonly = !guest_readonly;
    assert_eq!(good.decode_wasm().unwrap(), bad.decode_wasm().unwrap());
    (good, bad)
}

#[test]
fn host_checks_each_wrapper_in_both_directions() -> Result<()> {
    let mut failures = Vec::new();
    for guest in [true, false] {
        // Distinct modules keep cache order independent of test order.
        let (good, bad) = pair(guest, "cache");
        let engine = pact::shared_engine()?;
        for warm in [false, true] {
            let result = engine.compile_bundle(&bad).map(|_| Value::Null);
            let message = outcome(&result);
            eprintln!(
                "outer_readonly={} guest_readonly={guest} warm={warm}: {message}",
                !guest
            );
            if result.is_ok() || !message.to_lowercase().contains("manifest") {
                failures.push((guest, warm, message));
            }
            verify_guest(&good)?;
        }
    }
    assert!(failures.is_empty(),"conflicting declarations escaped manifest validation (guest readonly, warm, response): {failures:?}");
    Ok(())
}

fn conflicting_add(guest: bool) -> Result<()> {
    let mut song = Song::new()?;
    let (good, bad) = pair(guest, "add");
    verify_guest(&good)?;
    let path = song.desk.path()?.with_file_name("conflict.pact");
    let source = serde_json::to_vec(&bad)?;
    fs::write(&path, &source)?;
    let before = Snapshot::take(&mut song.desk)?;
    let result = song.desk.request(
        &json!({"op":"add_track","token":before.view["token"],
        "kind":"instrument","pact_file":path}),
        false,
    );
    eprintln!(
        "outer_readonly={} guest_readonly={guest} add_track={}",
        !guest,
        outcome(&result)
    );
    assert!(source == fs::read(&path)?);
    before.assert_rejected(&mut song.desk, &result, "manifest")?;
    let result = project(
        song.desk.path()?,
        json!({"op":"edit","actor":"agent","expected":before.view["token"],
        "files":{"conflict.pact":philoop_agent::hash(&path)?},
        "edits":[{"path":["effects",song.fx,"params","gain"],"value":0.5},
        {"path":["instruments",song.track,"files","bundle"],"value":"conflict.pact"}]}),
    );
    before.assert_rejected(&mut song.desk, &result, "manifest")
}

#[test]
fn writable_wrapper_readonly_guest() -> Result<()> {
    conflicting_add(true)
}
#[test]
fn readonly_wrapper_writable_guest() -> Result<()> {
    conflicting_add(false)
}

#[test]
fn raw_cache_priming_allows_presets_but_never_remapped_controls() -> Result<()> {
    let (mut good, _) = pair(false, "preset");
    let engine = pact::shared_engine()?;
    let raw = engine.compile(&good.decode_wasm().unwrap())?;
    good.manifest.name = "Renamed".into();
    good.manifest.params[0].default = 0.75;
    good.manifest.params.reverse();
    assert!(std::sync::Arc::ptr_eq(&raw, &engine.compile_bundle(&good)?));
    for field in [
        "key",
        "id",
        "max",
        "automatable",
        "modulatable",
        "count",
        "plugin",
    ] {
        let mut bad = good.clone();
        let p = &mut bad.manifest.params[0];
        match field {
            "key" => p.key = "different".into(),
            "id" => p.id = 9999,
            "max" => p.max = 2.,
            "automatable" => p.automatable = !p.automatable,
            "modulatable" => p.modulatable = !p.modulatable,
            "count" => {
                bad.manifest.params.pop();
            }
            _ => bad.manifest.id.push_str(".other"),
        }
        bad.decode_wasm().unwrap();
        assert!(
            engine
                .compile_bundle(&bad)
                .err()
                .unwrap()
                .to_string()
                .contains("manifest"),
            "{field}"
        );
    }
    engine.compile_bundle(&good)?;
    Ok(())
}

#[test]
fn unknown_lanes_are_atomic_and_numeric_keys_win_over_ids() -> Result<()> {
    let mut song = Song::new()?;
    let before = Snapshot::take(&mut song.desk)?;
    for name in ["absent", "4294967295", "4294967296"] {
        let edits = json!([song.lanes(true, json!({"gain":gain(),(name):step(0.5)}))]);
        let result = arrange(&mut song.desk, &before.view, edits);
        before.assert_rejected(&mut song.desk, &result, "unknown")?;
    }
    let mut m = song.synth.manifest.clone();
    let numeric = id(&song.synth, "gain").to_string();
    m.params.iter_mut().find(|p| p.key == "tone").unwrap().key = numeric.clone();
    assert!(pact::step_events(&m, &json!({(numeric):gain()}))?.is_empty());
    Ok(())
}
