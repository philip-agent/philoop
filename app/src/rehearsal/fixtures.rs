//! Deterministic peers and synthetic media in Playlist songs. All commits
//! go through Philoop.
use super::*;
use anyhow::Result;
use philoop_music::project;
use std::{fs, io::Write, path::Path};

pub(super) fn wave(
    root: &Path,
    name: &str,
    rate: u32,
    channels: u16,
    samples: impl IntoIterator<Item = f32>,
) -> Result<()> {
    let mut out = hound::WavWriter::create(
        root.join(name),
        hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for x in samples {
        out.write_sample(x)?;
    }
    out.finalize()?;
    Ok(())
}
fn double(root: &Path) -> Result<()> {
    // Float64 RIFF is outside hound's writer formats.
    let mut out = fs::File::create_new(root.join("double.wav"))?;
    out.write_all(b"RIFF")?;
    out.write_all(&96036u32.to_le_bytes())?;
    out.write_all(b"WAVEfmt \x10\0\0\0\x03\0\x01\0")?;
    for n in [48000u32, 384000] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(b"\x08\0\x40\0data")?;
    out.write_all(&96000u32.to_le_bytes())?;
    out.write_all(&0.125f64.to_le_bytes().repeat(12000))?;
    Ok(())
}
pub fn verify_double(root: &Path) -> Result<()> {
    let v = philoop::snapshot(&root.join("test.sqlite"), None)?;
    let file = v["score"]["takes"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
        .find(|s| s.starts_with("philoop-"))
        .unwrap();
    assert_eq!(
        fs::read(root.join(file))?,
        fs::read(root.join("double.wav"))?
    );
    let mut w = philoop_engine::Wave::open(&root.join("bounce.wav"))?;
    assert_eq!((w.rate, w.frames, w.channels), (48000, 128, 2));
    for (i, frame) in w.read(0, 128)?.as_chunks::<2>().0.iter().enumerate() {
        assert!((frame[0] - (0.375 + i as f32 / 96000.)).abs() < 2e-6);
    }
    Ok(())
}
pub fn verify_gain(path: &Path, gain: f64, sequence: &str) {
    let v = philoop::snapshot(path, None).unwrap();
    assert!(v["token"]
        .as_str()
        .unwrap()
        .ends_with(&format!(".{sequence}")));
    let saved = v["score"]["tracks"]["backing"]["gain"]
        .as_f64()
        .unwrap_or(1.);
    assert!((saved - gain).abs() < 1e-6);
}
pub fn edit(root: &Path, edits: Value) -> Result<Value> {
    let path = root.join("test.sqlite");
    let v = philoop::snapshot(&path, None)?;
    project(
        &path,
        json!({"op":"edit","actor":"arranger","expected":v["token"],"edits":edits}),
    )
}
pub fn gain(root: &Path, track: &str, gain: &str) {
    edit(
        root,
        json!([{"path":["tracks",track,"gain"],"value":gain.parse::<f64>().unwrap()}]),
    )
    .unwrap();
}
/// A channel of FL Studio's Channel rack at unity, centered.
fn channel(name: &str, position: u64) -> Value {
    json!({"name":name,"position":position,"volume":1.0,"pan":0.0,"mute":false,"solo":false})
}
/// A synthetic Playlist song in `root`, as FL Studio's model has it: the
/// mixer's Master and inserts, audio clips on Playlist tracks, and each
/// instrument a channel whose notes are in a pattern on the Playlist.
///
/// The default, "0" or a number of extra notes, has a mono ramp, "moving",
/// on insert 1 (Tape, hard left), a guide, "guide", on insert 2
/// (Reference, hard right), and the Keys channel on insert 3 (hard left)
/// with a note, "hit", on beat 2 in the Keys pattern. "implicit" lacks
/// Master's row. "offline" has an instrument that never compiles.
/// "starter-*" has a dry clip on insert 1 and the Keys starter voice on
/// insert 2, with the voice as an insert effect too unless "dry". "layout"
/// and "wide" have short clips on insert 1, and "varispeed" a half-speed
/// clip on Master.
pub fn create(root: &Path, mode: &str) -> Result<()> {
    let path = root.join("test.sqlite");
    let count = mode.parse::<usize>().unwrap_or_default();
    let mut score = json!({"tempo":[[0,120]],"tracks":{"backing":{}},"instruments":{},"notes":{},"regions":{},"takes":{},"clips":{},"effects":{},
        "playlist":{"channels":{},"samplers":{},"patterns":{"pattern-1":{"name":"Pattern 1","events":{}}},"placements":{},"markers":{}}});
    let mut files = json!({});
    match mode {
        "layout" | "wide" => {
            let wide = mode == "wide";
            let frames = if wide { 128 } else { 512 };
            // A song ends on a bar line. Make one bar exactly this long.
            score["tempo"] = json!([[0, 4 * 60 * 48000 / frames]]);
            let id = if wide { "select" } else { "swap" };
            score["tracks"]["1"] = json!({"effects":[id]});
            score["tracks"]["2"] = json!({});
            score["effects"][id] = json!({"op":"patch","graph":{"nodes":{"0":{"op":"input","channel":0},"1":{"op":"input","channel":1}},"outputs":if wide {["0","1"]}else{["1","0"]}}});
            if wide {
                wave(root, "wide.wav", 48000, 3, [0.125, 0.25, 0.5].repeat(128))?;
                score["takes"] = json!({"wide":"wide.wav"});
                score["clips"] = json!({"Bass Breakdown":{"track":"1","take":"wide","span":[0,128],"speed":0.5}});
            } else {
                wave(root, "mono.wav", 48000, 1, [0.25; 512])?;
                wave(root, "stereo.wav", 48000, 2, [0.5, 0.75].repeat(512))?;
                for name in ["mono", "stereo"] {
                    score["takes"][name] = json!(format!("{name}.wav"));
                    score["clips"][name] = json!({"track":"1","take":name,"span":[0,512]});
                }
            }
        }
        "varispeed" => {
            wave(
                root,
                "bass.wav",
                24000,
                1,
                [0., 0.25, 0.5, 0.25, 0., -0.25, -0.5, -0.25]
                    .into_iter()
                    .cycle()
                    .take(6005),
            )?;
            score["takes"] = json!({"bass":"bass.wav"});
            score["clips"] = json!({"Bass Breakdown":{"take":"bass","span":[0,24000],"speed":0.5,"offset":5,"gain":0.5,"fade_in":32,"fade_out":32}});
        }
        _ => {
            let source = if mode == "offline" {
                "// Unknown Rust instrument. Never compile on open."
            } else {
                philoop::starter::SOURCE
            };
            fs::write(root.join("sound.rs"), source)?;
            files["sound.rs"] = json!(philoop::hash(&root.join("sound.rs"))?);
            if mode.starts_with("starter-") {
                let frames = 16384;
                // One bar is exactly the dry clip. 703.125 BPM, so a beat
                // is 4,096 frames.
                score["tempo"] = json!([[0, "5625/8"]]);
                wave(root, "dry.wav", 48000, 1, vec![0.375; frames])?;
                let keys = json!({"op":"native","source":"sound.rs","params":{"voice":"Keys","delay":137}});
                // Master wraps every insert, so the dry clip and the voice
                // have inserts of their own.
                score["tracks"]["1"] = json!({"name":"Dry","pan":-1});
                score["tracks"]["2"] = json!({"name":"Melody","pan":1,"instruments":["keys"]});
                score["instruments"]["keys"] = keys.clone();
                score["playlist"]["channels"]["keys"] = channel("Keys", 0);
                score["playlist"]["patterns"]["melody"] = json!({"name":"Melody","events":{
                    "hit":{"channel":"keys","tick":8,"duration":232,"pitch":69,"velocity":100}}});
                score["playlist"]["placements"]["melody.1"] =
                    json!({"pattern":"melody","tick":0,"track":1});
                score["takes"]["dry"] = json!("dry.wav");
                score["clips"]["dry"] =
                    json!({"take":"dry","track":"1","lane":2,"span":[0,frames]});
                if mode != "starter-dry" {
                    score["tracks"]["1"]["effects"] = json!(["insert"]);
                    score["effects"]["insert"] = keys;
                    if mode == "starter-events" {
                        score["effects"]["insert"]["events"] = json!([{"frame":0,"midi":[144,60,100],"note_id":"voice"},{"frame":512,"midi":[128,60,0],"note_id":"voice"}]);
                    }
                }
            } else {
                wave(
                    root,
                    "left.wav",
                    48000,
                    1,
                    (0..24000).map(|i| 0.25 + i as f32 / 96000.),
                )?;
                wave(
                    root,
                    "right.wav",
                    48000,
                    1,
                    (0..96000).map(|i| (i % 256 + 1) as f32 / 1024.),
                )?;
                score["tracks"]["1"] = json!({"name":"Tape","pan":-1});
                score["tracks"]["2"] = json!({"name":"Reference","pan":1});
                score["tracks"]["3"] = json!({"name":"Keys","pan":-1,"instruments":["p"]});
                score["takes"] = json!({"a":"left.wav","b":"right.wav"});
                score["clips"] = json!({"moving":{"take":"a","track":"1","span":[0,24000]},"guide":{"take":"b","track":"2","lane":2,"span":[0,96000]}});
                score["instruments"]["p"] = json!({"op":"native","source":"sound.rs","params":{"voice":"Pluck","delay":4800,"depth":0.05}});
                score["playlist"]["channels"]["p"] = channel("Keys", 0);
                let mut events = json!({"hit":{"channel":"p","tick":960,"duration":240,"pitch":60,"velocity":95}});
                // Each further note is 4,800 frames after the one before,
                // from bar 2, and half as long.
                for i in 0..count {
                    events[format!("other{i}")] = json!({"channel":"p","tick":3840 + 192 * i,"duration":96,"pitch":48 + i % 24,"velocity":85});
                }
                score["playlist"]["patterns"]["keys"] = json!({"name":"Keys","events":events});
                score["playlist"]["placements"]["keys.1"] =
                    json!({"pattern":"keys","tick":0,"track":3});
                score["regions"] = json!({"head":[0,4096],"turn":[4096,8192],"all":[0,96000]});
                if mode == "implicit" {
                    score["tracks"].as_object_mut().unwrap().remove("backing");
                }
                if mode == "double" {
                    double(root)?;
                }
            }
        }
    }
    for file in score["takes"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
    {
        files[file] = json!(philoop::hash(&root.join(file))?);
    }
    let view = project(&path, json!({"op":"create","score":score,"files":files}))?;
    project(
        &path,
        json!({"op":"publish","expected":view["token"],"out":root.join("original.json")}),
    )?;
    Ok(())
}
