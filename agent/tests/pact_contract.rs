//! PACT admission, edit atomicity and playback. Synthetic, file-only, no device.
use anyhow::Result;
use philoop_agent::Desk;
use philoop_engine::{
    batch,
    pact::{self, spec::PluginBundle},
};
use philoop_music::project;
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

struct Song {
    desk: Desk,
    track: String,
    fx: String,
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
            _dir: dir,
        })
    }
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
