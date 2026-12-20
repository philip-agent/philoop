//! Exercise the real transport and replay its files in Batch without opening any devices.
mod common;

use anyhow::{ensure, Result};
use common::{check_audio, read, read_at, write};
use hound::{SampleFormat, WavSpec, WavWriter};
use philoop_engine::batch;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};
use tempfile::tempdir;

const TAKE: &str = "dry take.wav";
const REPORT: &str = "dry take.wav.json";

fn signal(samples: usize) -> Vec<f32> {
    (0..samples)
        .map(|i| ((i * 173 % 4093) as f32 - 2046.) / 1024.)
        .collect()
}

fn start(root: &Path, options: Value) -> Result<Child> {
    let mut req = json!({"mode":"rehearse","source":"source.wav","take":TAKE,
        "output_channels":2,"monitor_gain":0,"backing_gain":1,"block":127,"slots":128});
    req.as_object_mut()
        .unwrap()
        .extend(options.as_object().unwrap().clone());
    let mut child = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-output"))
        .current_dir(root)
        .arg("run")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    writeln!(child.stdin.as_mut().unwrap(), "{req}")?;
    Ok(child)
}

fn rehearse(root: &Path, options: Value) -> Result<Value> {
    // wait_with_output closes stdin immediately. Even a paced take must finish.
    let result = start(root, options)?.wait_with_output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(root.join(REPORT))?)?,
        report
    );
    assert_eq!(report["complete"], true);
    assert_eq!(report["gaps"], json!([]));
    // Only a device can glitch.
    assert_eq!(
        (&report["input_xruns"], &report["output_xruns"]),
        (&json!(0), &json!(0))
    );
    Ok(report)
}

fn reject(root: &Path, options: Value, reason: &str) -> Result<()> {
    let result = start(root, options)?.wait_with_output()?;
    let error = String::from_utf8_lossy(&result.stderr);
    ensure!(
        !result.status.success() && error.contains(reason),
        "expected {reason}, got {error}"
    );
    Ok(())
}

fn render_wav(project_path: &Path, store: &Path, fresh: bool, wav: &Path) -> Result<Value> {
    let run = batch::jobs::render(&json!({
        "action": "host_render",
        "path": project_path,
        "store": store,
        "fresh": fresh,
    }))?;
    batch::export(
        Path::new(run["manifest"].as_str().unwrap()),
        wav,
        None,
        false,
        false,
    )?;
    Ok(run)
}

fn preview_wav(root: &Path, project_path: &Path, start: u64, stop: u64, wav: &Path) -> Result<()> {
    batch::iteration::dispatch(
        &json!({
            "action": "host_preview",
            "path": project_path,
            "store": root.join(".philoop"),
            "start": start,
            "stop": stop,
        }),
        &mut |clip| {
            if clip["index"] == 0 {
                batch::export_clip(clip, wav, false)?;
            }
            Ok(())
        },
    )?;
    Ok(())
}

fn replay(root: &Path, project: Value, channels: u16, expected: &[f32]) -> Result<()> {
    let path = root.join("project.json");
    fs::write(&path, project.to_string())?;
    let first = render_wav(
        &path,
        &root.join(".philoop"),
        false,
        &root.join("render.wav"),
    )?;
    check_audio(&root.join("render.wav"), channels, expected)?;
    let second = render_wav(
        Path::new(first["project"].as_str().unwrap()),
        &root.join("replay"),
        true,
        &root.join("replay.wav"),
    )?;
    batch::verify(Path::new(second["manifest"].as_str().unwrap()), None, None)?;
    check_audio(&root.join("replay.wav"), channels, expected)
}

#[test]
fn dry_capture_is_independent_of_mix_and_replays_at_the_requested_offset() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let x = signal(48037 * 16);
    write(&root.join("source.wav"), 16, &x)?;
    write(&root.join("backing.wav"), 2, &[0.25, -0.25].repeat(137))?;
    let report = rehearse(
        root,
        json!({"monitor_file":"mix.wav","backing":"backing.wav",
        "monitor_gain":0.25,"backing_gain":0.5,"slots":8}),
    )?;
    assert_eq!(report["frames"], 48037);
    assert_eq!(report["played_frames"], 48037);
    assert_eq!(report["monitor_overflow_frames"], 0);
    assert_eq!(report["monitor_underflow_frames"], 0);
    check_audio(&root.join(TAKE), 16, &x)?;
    let mut mix = Vec::new();
    for (frame, src) in x.as_chunks::<16>().0.iter().enumerate() {
        let b = if frame < 137 { 0.125 } else { 0.0 };
        mix.extend([src[0] * 0.25 + b, src[1] * 0.25 - b]);
    }
    check_audio(&root.join("mix.wav"), 2, &mix)?;
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":48211,"output":"dry",
        "nodes":{"dry":{"op":"sample","files":{"audio":TAKE},"params":{"start":137}}},
        "metadata":{"take":report}});
    let mut expected = vec![0.; 48211 * 16];
    expected[137 * 16..137 * 16 + x.len()].copy_from_slice(&x);
    replay(root, project, 16, &expected)
}

#[test]
fn mono_pcm_broadcast_and_no_clobber() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let mut wav = WavWriter::create(
        root.join("source.wav"),
        WavSpec {
            channels: 1,
            sample_rate: 44100,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        },
    )?;
    let mut stereo = vec![];
    for i in 0..101 {
        let s = (i * 620 - 32768) as i16;
        wav.write_sample(s)?;
        stereo.extend([s as f32 / 32768.; 2]);
    }
    wav.finalize()?;
    write(&root.join("other-rate.wav"), 1, &[1.0; 8])?;
    reject(
        root,
        json!({"monitor_file":"mix.wav","backing":"other-rate.wav"}),
        "sample rate",
    )?;
    let report = rehearse(
        root,
        json!({"monitor_file":"mix.wav","monitor_gain":1,"block":32}),
    )?;
    assert_eq!(report["rate"], 44100);
    assert_eq!(read_at(&root.join("mix.wav"), 2, 44100)?, stereo);
    let take = fs::read(root.join(TAKE))?;
    reject(root, json!({}), "already exists")?;
    assert_eq!(fs::read(root.join(TAKE))?, take);
    reject(
        root,
        json!({"take":"new.wav","monitor_file":"mix.wav"}),
        "monitor destination",
    )?;
    assert!(!root.join("new.wav").exists());
    Ok(())
}

#[test]
fn invalid_routing_graphs_and_taps_never_start_capture() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    write(&root.join("source.wav"), 1, &[1.; 50])?;
    write(&root.join("backing.wav"), 3, &[1.; 30])?;
    for (opts, reason) in [
        (json!({"block":0}), "block"),
        (json!({"slots":1}), "slot"),
        (json!({"monitor_gain":0.1}), "without a monitor"),
        (
            json!({"monitor_file":"mix.wav","backing":"backing.wav"}),
            "backing WAV",
        ),
        (json!({"monitor_file":TAKE}), "monitor destination"),
        (json!({"monitor_file":REPORT}), "report destination"),
    ] {
        reject(root, opts, reason)?;
    }
    for (node, taps, reason) in [
        (
            json!({"op":"input","channel":1}),
            json!([]),
            "input channel",
        ),
        (json!({"op":"abs","input":"v"}), json!([]), "cycle"),
        (
            json!({"op":"control","value":0,"events":[{"frame":50,"value":1}]}),
            json!([]),
            "events",
        ),
        (
            json!({"op":"control","value":0}),
            json!(["v", "v"]),
            "distinct taps",
        ),
        (
            json!({"op":"control","value":0}),
            json!(["missing"]),
            "unknown tap",
        ),
    ] {
        reject(
            root,
            json!({"monitor_file":"mix.wav","taps":taps,
            "graph":{"nodes":{"v":node},"outputs":["v"]}}),
            reason,
        )?;
    }
    for name in [TAKE, REPORT, "mix.wav"] {
        assert!(!root.join(name).exists());
    }
    fs::write(root.join(REPORT), "precious")?;
    reject(root, json!({}), "report destination")?;
    assert_eq!(fs::read_to_string(root.join(REPORT))?, "precious");
    Ok(())
}

#[test]
fn controller_eof_does_not_cancel_a_bounded_take() -> Result<()> {
    let dir = tempdir()?;
    let input = signal(8197);
    write(&dir.path().join("source.wav"), 1, &input)?;
    rehearse(dir.path(), json!({"paced":true,"block":128}))?;
    check_audio(&dir.path().join(TAKE), 1, &input)
}

#[test]
fn opted_in_eof_ends_a_take_like_stop() -> Result<()> {
    let dir = tempdir()?;
    let input = signal(96000);
    write(&dir.path().join("source.wav"), 1, &input)?;
    let paced = json!({"paced":true,"block":128,"stop_on_eof":true});
    // The host closes its pipe at once, as a crashed desktop would.
    let result = start(dir.path(), paced)?.wait_with_output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(report["stopped"], true);
    let frames = report["frames"].as_u64().unwrap() as usize;
    assert!(frames < input.len(), "{report}");
    check_audio(&dir.path().join(TAKE), 1, &input[..frames])
}

#[test]
fn graph_state_is_independent_of_block_partitions_and_matches_batch() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let x = signal(13037 * 3);
    write(&root.join("source.wav"), 3, &x)?;
    write(&root.join("backing.wav"), 1, &x[..301])?;
    let graph = json!({"nodes":{
        "a":{"op":"input","channel":2},"b":{"op":"backing","channel":0},
        "sum":{"op":"add","a":"a","b":"b"},"freq":{"op":"control","value":440,
            "events":[{"frame":127,"value":220,"ramp":129},{"frame":311,"value":330}]},
        "tone":{"op":"sine","hz":"freq"},"am":{"op":"mul","a":"tone","b":"sum"},
        "wet":{"op":"delay","input":"am","frames":47,"feedback":-0.2},
        "smooth":{"op":"lowpass","input":"wet","hz":"freq"}},
        "outputs":["sum","smooth"]});
    for block in [127, 1024] {
        let subdir = root.join(block.to_string());
        fs::create_dir(&subdir)?;
        let report = rehearse(
            &subdir,
            json!({"source":"../source.wav","monitor_file":"mix.wav",
            "backing":"../backing.wav","block":block,"graph":graph,"taps":["wet","freq"]}),
        )?;
        assert_eq!(report["graph"]["blocks"], (13037 + block - 1) / block);
        assert_eq!(report["graph"]["nonfinite_frames"], 0);
        check_audio(&subdir.join(TAKE), 3, &x)?;
    }
    let mix = read(&root.join("1024/mix.wav"), 2)?;
    check_audio(&root.join("127/mix.wav"), 2, &mix)?;
    for (i, frame) in mix.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(frame[0], x[i * 3 + 2] + if i < 301 { x[i] } else { 0.0 });
    }
    assert!(mix.as_chunks::<2>().0.iter().any(|s| s[1].abs() > 0.001));
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":13037,"output":"mix","nodes":{
        "src":{"op":"sample","files":{"audio":format!("1024/{TAKE}")}},
        "backing":{"op":"sample","files":{"audio":"backing.wav"}},
        "mix":{"op":"patch","graph":graph,"inputs":{"input":"src","backing":"backing"}}}});
    replay(root, project, 2, &mix)
}

#[test]
fn monitor_fault_is_counted_and_does_not_change_the_dry_take() -> Result<()> {
    let dir = tempdir()?;
    let x = [0.5, 2., 0.25];
    write(&dir.path().join("source.wav"), 1, &x)?;
    let report = rehearse(
        dir.path(),
        json!({"monitor_file":"mix.wav","graph":{"nodes":{
        "a":{"op":"input","channel":0},"k":{"op":"control","value":3e38},
        "y":{"op":"mul","a":"k","b":"a"}},"outputs":["y"]}}),
    )?;
    assert_eq!(report["graph"]["nonfinite_frames"], 1);
    check_audio(&dir.path().join(TAKE), 1, &x)?;
    check_audio(
        &dir.path().join("mix.wav"),
        2,
        &[1.5e38, 1.5e38, 0., 0., 0.75e38, 0.75e38],
    )
}

#[test]
fn backing_visits_repeat_without_a_graph_and_reject_invalid_bounds() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    write(&root.join("source.wav"), 1, &[0.25; 201])?;
    let band = signal(201);
    write(&root.join("band.wav"), 1, &band)?;
    let request =
        |route: Value| json!({"monitor_file":"mix.wav","backing":"band.wav","route":route});
    for order in [json!([]), json!([[42, 41]]), json!([[0, 202]])] {
        reject(root, request(order), "visit")?;
        assert!(!root.join(TAKE).exists());
    }
    let report = rehearse(root, request(json!([[100, 200], [101, 201]])))?;
    assert_eq!(report["route"], json!([[100, 200], [101, 201]]));
    let expected = band[100..200]
        .iter()
        .chain(&band[101..201])
        .chain([&0.0])
        .flat_map(|&x| [x, x])
        .collect::<Vec<_>>();
    check_audio(&root.join("mix.wav"), 2, &expected)
}

#[test]
fn batch_preview_clips_backing_slices_and_validates_intervals() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let x = signal(200);
    write(&root.join("source.wav"), 1, &x)?;
    let mut p = json!({"format":"philoop.graph/1","rate":48000,"frames":17,"metadata":null,"output":"a",
        "nodes":{"a":{"op":"sample","files":{"audio":"source.wav"},
            "params":{"slices":[[2,6,100],[6,11,0],[14,17,50]]}}}});
    let path = root.join("project.json");
    fs::write(&path, p.to_string())?;
    preview_wav(root, &path, 4, 16, &root.join("preview.wav"))?;
    let expected = [&x[102..104], &x[..5], &[0.; 3], &x[50..52]].concat();
    check_audio(&root.join("preview.wav"), 1, &expected)?;
    for (params, reason) in [
        (json!({"slices":[[0,1,0]],"start":1}), "combine slices"),
        (json!({"slices":[[0,19,0]]}), "intervals"),
        (json!({"slices":[[0,3,0],[2,4,10]]}), "intervals"),
        (json!({"slices":[[false,1,0]]}), "intervals"),
    ] {
        p["nodes"]["a"]["params"] = params;
        let err = format!(
            "{:#}",
            batch::run(json!({"action":"validate","project":p}), &mut |_| {
                anyhow::bail!("unexpected callback")
            })
            .unwrap_err()
        );
        ensure!(err.contains(reason), "expected {reason:?}, got {err}");
    }
    Ok(())
}

#[test]
fn control_value_near_a_float32_midpoint_survives_the_replay_journal() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    write(&root.join("source.wav"), 1, &[0.; 67])?;
    let value = 5.450526030514879e-09_f64;
    let graph = json!({"nodes":{"k":{"op":"control","value":value}},"outputs":["k"]});
    let report = rehearse(
        root,
        json!({"monitor_file":"mix.wav","output_channels":1,"graph":graph}),
    )?;
    let patch = &report["graph"]["patch"];
    assert_eq!(patch["graph"], graph);
    let expected = [value as f32; 67];
    check_audio(&root.join("mix.wav"), 1, &expected)?;
    let p = json!({"format":"philoop.graph/1","rate":48000,"frames":67,"output":"mix","nodes":{"mix":patch}});
    replay(root, p, 1, &expected)
}

#[test]
fn replay_pauses_input_during_monitor_gaps_while_backing_advances() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let x = signal(67);
    let backing = signal(49);
    write(&root.join("source.wav"), 1, &x)?;
    write(&root.join("backing.wav"), 1, &backing)?;
    let p = json!({"format":"philoop.graph/1","rate":48000,"frames":67,"output":"mix","nodes":{
        "dry":{"op":"sample","files":{"audio":"source.wav"}},
        "band":{"op":"sample","files":{"audio":"backing.wav"}},
        "mix":{"op":"patch","inputs":{"input":"dry","backing":"band"},"input_gaps":[[0,20],[37,39]],
            "graph":{"nodes":{"a":{"op":"input","channel":0},"b":{"op":"backing","channel":0},
                              "sum":{"op":"add","a":"a","b":"b"}},"outputs":["sum"]}}}});
    let mut expected = [&[0.; 20], &x[..17], &[0.; 2], &x[17..45]].concat();
    for (sample, b) in expected.iter_mut().zip(backing) {
        *sample += b;
    }
    replay(root, p, 1, &expected)
}

#[test]
fn scheduled_edits_taps_crossfade_and_partial_stop_replay() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let x = signal(48000 * 6);
    write(&root.join("source.wav"), 1, &x)?;
    let level = |v: f32| json!({"nodes":{"v":{"op":"control","value":v}},"outputs":["v"]});
    let req = json!({"monitor_file":"mix.wav","graph":level(0.125),"taps":["v"],"paced":true});
    let child = start(root, req)?;
    let mut child = scopeguard::guard(child, |mut p| {
        let _ = p.kill();
        let _ = p.wait();
    });
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut command = |cmd: Value, error: &str| -> Result<Value> {
        writeln!(input, "{cmd}")?;
        let message: Value = serde_json::from_str(&output.next().expect("missing response")?)?;
        if error.is_empty() {
            ensure!(message["reply"].is_object(), "{cmd}: {message}");
        } else {
            ensure!(
                message["error"].as_str().is_some_and(|s| s.contains(error)),
                "{cmd}: expected {error}, got {message}"
            );
        }
        Ok(message["reply"].clone())
    };
    // Schedule from the acknowledged output clock. Wait for applied edits, not a fixed sleep.
    let status = json!({"op":"status"});
    let first = command(status.clone(), "")?["played_frames"]
        .as_u64()
        .unwrap() as usize
        + 24003;
    let set =
        |frame: usize, v: f32| json!({"op":"set","node":"v","value":v,"frame":frame,"ramp":0});
    let mut ramp = set(first, 0.625);
    ramp["ramp"] = json!(4);
    assert_eq!(command(ramp, "")?["id"], 1);
    command(set(first - 1, 0.5), "nondecreasing")?;
    command(
        json!({"op":"set","node":"other","value":1,"frame":first}),
        "unknown control",
    )?;
    let other = json!({"nodes":{"other":{"op":"control","value":1}},"outputs":["other"]});
    command(
        json!({"op":"replace","graph":other,"frame":first,"fade":4}),
        "tap",
    )?;
    let mut new = level(0.125);
    new["outputs"] = json!(["v", "v"]);
    new["nodes"]["v"]["events"] =
        json!([{"frame":4,"value":-0.375},{"frame":x.len()-1,"value":0.75}]);
    let replace = |frame: usize| json!({"op":"replace","graph":new,"frame":frame,"fade":4});
    assert_eq!(command(replace(first + 8), "")?["id"], 2);
    command(replace(first + 10), "pending")?;
    assert_eq!(command(set(first + 15, 0.25), "")?["id"], 3);
    command(json!({"op":"read","node":"missing","frames":1024}), "tap")?;
    command(json!({"op":"read","node":"v","frames":65537}), "65536")?;
    let deadline = Instant::now() + Duration::from_secs(4);
    while command(status.clone(), "")?["played_frames"]
        .as_u64()
        .unwrap()
        < (first + 32) as u64
    {
        ensure!(
            Instant::now() < deadline,
            "transport did not reach scheduled edit"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let tap = command(json!({"op":"read","node":"v","frames":65536}), "")?;
    let start = tap["start"].as_u64().unwrap() as usize;
    let samples = tap["samples"].as_array().unwrap();
    assert_eq!(tap["stop"], start + samples.len());
    assert_eq!(tap["rate"], 48000);
    assert!(first > start);
    let i = first - start;
    assert_eq!(
        &samples[i..i + 4],
        json!([0.25, 0.375, 0.5, 0.625]).as_array().unwrap()
    );
    assert_eq!(&samples[i + 8..i + 15], vec![json!(-0.375); 7]);
    assert_eq!(samples[i + 15], 0.25);
    command(set(1, 0.), "past")?;
    command(json!({"op":"replace","graph":level(-0.5),"fade":0}), "")?;
    while command(status.clone(), "")?["applied"] != 4 {
        ensure!(
            Instant::now() < deadline,
            "immediate replacement was not applied"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    command(set(x.len() - 1, -0.25), "")?; // Queued, but stopped before it plays.
    writeln!(input, "stop")?;
    let report: Value = serde_json::from_str(&output.next().expect("missing report")?)?;
    assert!(child.wait()?.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(root.join(REPORT))?)?,
        report
    );
    assert_eq!(report["stopped"], true);
    assert_eq!(report["complete"], false);
    assert_eq!(report["gaps"], json!([]));
    let frames = report["frames"].as_u64().unwrap() as usize;
    assert_eq!(report["played_frames"], frames);
    check_audio(&root.join(TAKE), 1, &x[..frames])?;
    let stats = &report["graph"];
    assert_eq!(stats["applied"], 4);
    assert_eq!(stats["queued"], 5);
    assert_eq!(stats["late"], 0);
    assert_eq!(stats["replacements"], 2);
    let last = stats["last_applied_frame"].as_u64().unwrap() as usize;
    let mut expected = vec![0.125; frames];
    expected[first..first + 4].copy_from_slice(&[0.25, 0.375, 0.5, 0.625]);
    expected[first + 4..first + 8].fill(0.625);
    expected[first + 8..first + 12].copy_from_slice(&[0.375, 0.125, -0.125, -0.375]);
    expected[first + 12..first + 15].fill(-0.375);
    expected[first + 15..last].fill(0.25);
    expected[last..].fill(-0.5);
    let stereo: Vec<_> = expected.iter().flat_map(|&v| [v, v]).collect();
    check_audio(&root.join("mix.wav"), 2, &stereo)?;

    let patch = &stats["patch"];
    let edits = patch["edits"].as_array().unwrap();
    let applied: Vec<_> = edits
        .iter()
        .map(|e| e["frame"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(applied, [first, first + 8, first + 15, last]);
    assert_eq!(patch["graph"]["outputs"], json!(["v", "v"]));
    assert_eq!(
        edits[1]["graph"]["nodes"]["v"]["events"],
        json!([{"frame":4,"value":-0.375}])
    );
    let mut p = json!({"format":"philoop.graph/1","rate":48000,"frames":frames,"output":"wet","nodes":{"wet":patch}});
    replay(root, p.clone(), 2, &stereo)?;
    p["nodes"]["wet"]["edits"][1]["fade"] = json!(0);
    let edit_path = root.join("edit.json");
    fs::write(&edit_path, p.to_string())?;
    preview_wav(
        root,
        &edit_path,
        (first + 8) as u64,
        (first + 9) as u64,
        &root.join("clip.wav"),
    )?;
    check_audio(&root.join("clip.wav"), 2, &[-0.375, -0.375])
}
