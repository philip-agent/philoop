use anyhow::{ensure, Context, Result};
use philoop_music::*;
use serde_json::{json, Value};
use std::path::Path;

fn noise() -> Vec<f64> {
    let mut x = 27u32;
    (0..100000)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            x as i32 as f64 / i32::MAX as f64
        })
        .collect()
}
#[test]
fn fractional_delay_drift_inversion() -> Result<()> {
    let x = noise();
    let y: Vec<_> = (0..x.len())
        .map(|i| {
            let t = (i as f64 - 123.3) / 1.0001;
            let j = t as usize;
            3. - 0.3 * (x[j] + (x[j + 1] - x[j]) * t.fract())
        })
        .collect();
    let f = calibrate(
        &x,
        &y,
        &[[1000, 1512], [48000, 48512], [98000, 98512]],
        3000,
    )?;
    assert_eq!(f["polarity"], -1);
    assert!((f["offset"].as_f64().unwrap() - 123.3).abs() < 0.25);
    assert!((f["drift_ppm"].as_f64().unwrap() - 100.).abs() < 3.);
    Ok(())
}
#[test]
fn guide_failures_and_edges() -> Result<()> {
    let x = noise();
    let w = [[0, 128], [512, 640], [1000, 1128]];
    let f = calibrate(&x, &x, &w, 8)?;
    assert_eq!(f["offset"], 0.);
    for y in [
        vec![],
        vec![0.; 1200],
        vec![f64::NAN; 1200],
        x[5000..6500].to_vec(),
    ] {
        assert!(calibrate(&x, &y, &w, 16).is_err());
    }
    let mut y = x.clone();
    y[512..640].iter_mut().for_each(|v| *v *= -1.);
    assert!(calibrate(&x, &y, &w, 8).is_err());
    y[516..644].copy_from_slice(&x[512..640]);
    assert!(calibrate(&x, &y, &w, 8).is_err());
    assert!(calibrate(&x, &x, &[[0, 16], [14, 30]], 4).is_err());
    let periodic = x[0..8].repeat(200);
    assert!(calibrate(&periodic, &periodic, &w, 16).is_err());
    Ok(())
}
#[test]
fn seek_slices_preserve_observation_ids() -> Result<()> {
    let mut report = json!({"mode":"record","frames":800,"played_frames":600,"backing_frames":500,
 "route":[[40,160],[40,160]],"gaps":[],"input_xruns":0,"graph":{"seeks":[{"frame":100,"position":70},{"frame":100,"position":118},{"frame":301,"position":0}]}});
    let fit = json!({"offset":22,"speed":1.002});
    let rows = passes(&report, "v", [41, 160], None)?;
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["reasons"], json!(["partial"]));
    assert_eq!(
        punch(&report, "v", [41, 160], 1, Some(&fit))?,
        json!({"take":"v","span":[41,160],"offset":325,"speed":1.002})
    );
    report["gaps"] = json!([[444, 455]]);
    let aligned = passes(&report, "v", [42, 160], Some(&fit))?;
    assert_eq!(rows[2]["id"], aligned[2]["id"]);
    assert!(punch(&report, "v", [41, 160], 1, Some(&fit)).is_err());
    assert!(punch(&report, "v", [41, 160], 3, None).is_err());
    Ok(())
}
#[test]
fn interpolation_monitor_and_dry_evidence() -> Result<()> {
    let mut r = json!({"mode":"record","frames":30,"played_frames":30,"backing_frames":10,"route":[[0,10],[0,10],[0,10]],"gaps":[[10,20]],"monitor_gaps":[[0,12]],"input_xruns":0});
    let rows = passes(&r, "v", [0, 10], None)?;
    assert!(rows[0]["clip"].is_object());
    assert_eq!(rows[1]["monitor_gaps"], json!([[10, 12]]));
    assert_eq!(rows[2]["gaps"], json!([]));
    let rows = passes(&r, "v", [0, 10], Some(&json!({"speed":1.001})))?;
    assert_eq!(rows[0]["capture"], json!([0, 11]));
    assert_eq!(rows[0]["reasons"], json!(["capture_gap"]));
    assert_eq!(rows[2]["reasons"], json!(["truncated"]));
    r["gaps"] = Value::Null;
    r["frames"] = Value::Null;
    assert_eq!(
        passes(&r, "v", [0, 10], Some(&json!({"offset":-1})))?[0]["reasons"],
        json!(["before_capture", "unknown_length", "unknown_gaps"])
    );
    Ok(())
}
#[test]
fn input_glitch_leaves_the_take_without_exact_clips() -> Result<()> {
    let mut r = json!({"mode":"record","frames":48000,"played_frames":48000,"backing_frames":48000,
        "route":[[0,48000]],"gaps":[],"monitor_gaps":[],"input_xruns":1,"complete":false});
    let rows = passes(&r, "v", [24000, 25000], None)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["capture"], json!([24000, 25000]));
    assert_eq!(rows[0]["reasons"], json!(["uncertain_input_timing"]));
    assert!(rows[0]["clip"].is_null());
    let request = json!({"op":"punch","report":r,"take":"v","region":[24000,25000]});
    for error in [
        punch(&r, "v", [24000, 25000], 0, None).unwrap_err(),
        project(Path::new("."), request).unwrap_err(),
    ] {
        assert!(
            format!("{error:#}").contains("uncertain_input_timing"),
            "{error:#}"
        );
    }
    r["input_xruns"] = json!(0);
    r["complete"] = json!(true);
    assert_eq!(
        punch(&r, "v", [24000, 25000], 0, None)?,
        json!({"take":"v","span":[24000,25000],"offset":24000,"speed":1.0})
    );
    r.as_object_mut().unwrap().remove("input_xruns");
    assert_eq!(
        passes(&r, "v", [24000, 25000], None)?[0]["reasons"],
        json!(["unknown_xruns"])
    );
    Ok(())
}
#[test]
fn midi_file_and_boundary_retrigger() -> Result<()> {
    let d = tempfile::tempdir()?;
    let file = d.path().join("song.mid");
    let score = json!({"instruments":{"keys":{"op":"native","source":"keys.rs"}},"notes":{
 "z":{"instrument":"keys","pitch":62,"channel":2,"velocity":85,"span":[0,4000]},
 "a":{"instrument":"keys","pitch":62,"channel":2,"velocity":43,"release":19,"span":[4000,8000]}}});
    let events = note_events(&score, 8000, 8000, "keys")?;
    assert_eq!(events[1]["midi"], json!([130, 62, 0]));
    assert_eq!(events[3]["frame"], 8000);
    assert_eq!(
        import_notes(&events, "keys", "line")?["notes"],
        score["notes"]
    );
    export_midi(&file, 8000, &events)?;
    assert!(export_midi(&file, 8000, &events).is_err());
    let data = import_midi(&file, 8000, "keys", "line")?;
    assert_eq!(data["notes"]["line-1"]["span"], json!([0, 4000]));
    assert_eq!(data["notes"]["line-2"]["release"], 19);
    Ok(())
}
struct Level;
struct Held(f32);
impl Voice for Held {
    fn sample(&self, _: u64) -> [f32; 2] {
        [self.0; 2]
    }
}
impl Processor for Level {
    fn voice(
        &self,
        _: &Value,
        _: &str,
        note: &Value,
        _: [u64; 2],
        _: u32,
        _: u64,
    ) -> Result<(std::sync::Arc<dyn Voice>, u64)> {
        let velocity = note["velocity"].as_f64().unwrap_or_default();
        Ok((std::sync::Arc::new(Held(velocity as f32 / 127.)), 0))
    }
    fn effect(&self, _: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
        Ok(None)
    }
}

#[test]
fn midi_unisons_keep_independent_tracks_and_selection_precedes_pairing() -> Result<()> {
    let d = tempfile::tempdir()?;
    let file = d.path().join("duo.mid");
    let mut events = vec![
        json!({"frame":30,"track":1,"midi":[144,62,100]}),
        json!({"frame":90,"track":2,"midi":[144,62,70]}),
        json!({"frame":127,"track":2,"midi":[128,62,12]}),
        json!({"frame":130,"track":1,"midi":[128,62,22]}),
    ];
    export_midi(&file, 48000, &events)?;
    assert_eq!(
        project(&file, json!({"op":"read_midi","rate":48000}))?,
        json!(events)
    );
    let notes = import_midi(&file, 48000, "duo", "n")?["notes"].clone();
    assert_eq!(notes["n-1"]["midi_track"], 1);
    assert_eq!(notes["n-2"]["midi_track"], 2);
    let source = d.path().join("duo.rs");
    std::fs::write(&source, "caller-supplied test instrument")?;
    let digest = philoop_engine::batch::sha(&source)?;
    let mut registry = Registry::default();
    registry.register(&digest, std::sync::Arc::new(Level));
    let score = json!({"tracks":{"main":{"instruments":["duo"]}},"instruments":{"duo":{"op":"native","source":"duo.rs"}},"notes":notes});
    project_with_registry(
        &d.path().join("duo.phlp"),
        json!({"op":"create","files":{"duo.rs":digest},"score":score,"playable":true}),
        registry,
    )?;
    let mut saved = note_events(&score, 48000, 256, "duo")?;
    let copy = d.path().join("second.mid");
    export_midi(&copy, 48000, &saved)?;
    assert_eq!(import_midi(&copy, 48000, "duo", "n")?["notes"], notes);
    for e in &mut saved {
        e["track"] = json!(1);
    }
    assert!(export_midi(&d.path().join("flatten.mid"), 48000, &saved).is_err());
    events.push(json!({"frame":117,"track":2,"midi":[144,62,40]}));
    let ambiguous = d.path().join("ambiguous.mid");
    export_midi(&ambiguous, 48000, &events)?;
    assert!(import_midi(&ambiguous, 48000, "duo", "n").is_err());
    let selected = project(
        &ambiguous,
        json!({"op":"import_midi","rate":48000,"instrument":"solo","track":1}),
    )?;
    assert_eq!(selected["notes"]["note-1"]["span"], json!([30, 130]));
    assert_eq!(selected["notes"]["note-1"]["release"], 22);
    assert_eq!(selected["notes"].as_object().unwrap().len(), 1);
    Ok(())
}
#[test]
fn midi_ambiguity_and_non_notes() -> Result<()> {
    let on = json!({"frame":0,"midi":[144,34,64]});
    let off = json!({"frame":3,"midi":[144,34,0]});
    let cc = json!({"frame":1,"midi":[176,3,25]});
    assert_eq!(
        import_notes(&[on.clone(), cc.clone(), off.clone()], "k", "k")?["other"],
        json!([cc])
    );
    for bad in [
        json!([on]),
        json!([off]),
        json!([on, on, off, off]),
        json!([on,{"frame":0,"midi":[128,34,0]}]),
        json!([{"frame":1,"midi":[128,128,2]}]),
    ] {
        assert!(import_notes(bad.as_array().unwrap(), "k", "k").is_err());
    }
    Ok(())
}
#[test]
fn protected_listening_levels() -> Result<()> {
    let clip = |name: &str, x: f64| json!({"name":name,"rate":8000,"start":12,"stop":14,"audio":[[x,x/2.],[x,x/2.]]});
    let mut clips = [clip("base", 2.), clip("soft", 0.2), clip("silence", 0.)];
    let raw = compare_phrases(&clips, None, false)?;
    assert_eq!(raw["report"]["versions"]["soft"]["gain"], 0.5);
    let matched = compare_phrases(&clips, None, true)?;
    assert_eq!(matched["audio"]["base"], matched["audio"]["soft"]);
    assert_eq!(matched["report"]["versions"]["base"]["levels"]["peak"], 2.);
    assert_eq!(
        matched["report"]["versions"]["silence"]["difference"]["peak_error"],
        2.
    );
    assert!(compare_phrases(&clips, Some("missing"), true).is_err());
    clips[1]["rate"] = json!(44100);
    assert!(compare_phrases(&clips, None, false).is_err());
    Ok(())
}

fn wav(file: &Path, rate: u32, samples: &[f32]) -> Result<()> {
    let mut w = hound::WavWriter::create(
        file,
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for &x in samples {
        w.write_sample(x)?;
    }
    w.finalize()?;
    Ok(())
}
#[test]
#[ignore = "requires PHILOOP_OUTPUT pointing at the trusted Philoop audio process"]
fn file_rehearsal_partial_pass() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let input = root.join("in.wav");
    let bed = root.join("bed.wav");
    let dry = root.join("dry.wav");
    let samples: Vec<_> = (0..192).map(|i| i as f32 / 192.).collect();
    wav(&input, 8000, &samples)?;
    wav(&bed, 8000, &[0.; 100])?;
    let plan = json!({"mode":"rehearse","source":input,"backing":bed,"take":dry,"monitor_file":root.join("heard.wav"),"route":vec![[10,90];4]});
    let binary = std::path::PathBuf::from(std::env::var("PHILOOP_OUTPUT")?);
    let report = capture(&binary, &plan)?;
    assert!(capture(&binary, &plan).is_err());
    let rows = passes(&report, "v", [14, 88], None)?;
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0]["id"],
        "044ec3358595c251fa93c705591e7cedc0544d3654ccdbabf745db727f04c26e"
    );
    assert_eq!(rows[2]["capture"], json!([164, 192]));
    assert_eq!(rows[2]["reasons"], json!(["partial"]));
    assert_eq!(
        hound::WavReader::open(dry)?
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?,
        samples
    );
    Ok(())
}

#[test]
fn exact_tempo_region_retime_and_route() -> Result<()> {
    let score =
        json!({"tempo":[[0,123],["7/3",100]],"regions":{"line":[{"beat":"7/3"},{"beat":4}]}});
    let expected = [54634, 102634];
    assert_eq!(span(&score, 48000, 150000, &json!("line"))?, expected);
    let r = project(
        Path::new("."),
        json!({"op":"retime","score":score,"rate":48000,"frames":150000,"interval":"line","new_span":[54633,102637]}),
    )?;
    assert_eq!(span(&score, 48000, 150000, &r)?, [54633, 102637]);
    let route = project(
        Path::new("."),
        json!({"op":"route","score":score,"rate":48000,"frames":150000,"visits":["line",r,"line"]}),
    )?;
    assert_eq!(route, json!([expected, [54633, 102637], expected]));
    assert!(span(&score, 48000, 150000, &json!([0, 150001])).is_err());
    assert_eq!(beat_frame(&json!({}), 48000, &json!("1/48000"))?, 1);
    Ok(())
}

#[test]
fn generated_retiming_preserves_frame_boundaries_and_position_types() -> Result<()> {
    for rate in [8000, 44100, 48000, 96000] {
        for bpm in [60, 91, 123, 500] {
            for (n, d) in [(1, 8), (7, 3), (11, 7), (31, 16)] {
                check_retiming(rate, bpm, n, d)
                    .with_context(|| format!("{rate} Hz, {bpm} to 120 BPM at beat {n}/{d}"))?;
            }
        }
    }
    Ok(())
}

fn check_retiming(rate: u32, bpm: u64, n: u64, d: u64) -> Result<()> {
    let beat = format!("{n}/{d}");
    let boundary = (u64::from(rate) * 60 * n + bpm * d / 2) / (bpm * d);
    let end = boundary + u64::from(rate);
    let mut score = json!({"tempo":[[0,bpm],[beat,120]],"regions":{}});
    let clock = Clock::new(rate, end, &score)?;
    let line = json!("line");
    for start in [json!(boundary), json!({"beat":beat})] {
        for stop in [json!(end), json!({"beat":format!("{}/{d}", n + 2 * d)})] {
            let pair = json!([start, stop]);
            score["regions"]["line"] = pair.clone();
            let original = [boundary, end];
            ensure!(
                clock.span(&score, &line)? == original,
                "{pair} must span {original:?}"
            );
            ensure!(
                clock.retime(&score, &line, original)? == line,
                "lost named region {pair}"
            );
            for target in [
                [0, 1],
                [boundary - 1, boundary],
                [boundary - 1, boundary + 1],
                [boundary, boundary + 1],
                [boundary + 1, end],
                [end - 1, end],
            ] {
                let moved = clock
                    .retime(&score, &line, target)
                    .with_context(|| format!("move {pair} to {target:?}"))?;
                ensure!(
                    clock.span(&score, &moved)? == target,
                    "{pair} to {target:?} gave {moved}"
                );
                for i in 0..2 {
                    ensure!(
                        moved[i].is_u64() == pair[i].is_u64(),
                        "changed units from {pair} to {moved}"
                    );
                    if target[i] == original[i] {
                        ensure!(
                            moved[i] == pair[i],
                            "rewrote unchanged endpoint {pair} as {moved}"
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn five_millisecond_crossfade_between_two_passes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dry = dir.path().join("dry.wav");
    let mut passes = [0.5; 960];
    passes[480..].fill(-0.5);
    wav(&dry, 48000, &passes)?;
    let song = dir.path().join("song.phlp");
    let view = project(
        &song,
        json!({
            "op":"create","rate":48000,"files":{"dry.wav":philoop_engine::batch::sha(&dry)?},
            "score":{"tracks":{},"takes":{"dry":"dry.wav"},"clips":{
                "opening":{"take":"dry","span":[0,480],"fade_out":240},
                "answer":{"take":"dry","span":[240,720],"offset":480,"fade_in":240}
            }}
        }),
    )?;
    let token = view["token"].as_str().unwrap();
    let audio = render(&song, token, 0, 720, Registry::default())?;
    assert_eq!(audio.len(), 720);
    for (i, frame) in audio.iter().enumerate() {
        let expected = 0.5 - i.saturating_sub(240).min(239) as f32 / 239.;
        assert!(frame.iter().all(|x| (x - expected).abs() < 1e-6), "{i}");
    }
    Ok(())
}

#[test]
fn graph_ownership_downstream_and_fades() -> Result<()> {
    let p = json!({"format":"philoop.graph/1","rate":8000,"frames":8000,"output":"bed","nodes":{"bed":{"op":"sample","files":{"audio":"bed.wav"}}}});
    let mut score = json!({"takes":{"t":"dry.wav","alternative":"two.wav"},"clips":{"hit":{"span":[200,210],"take":"t","fade_in":4,"fade_out":6}}});
    let mut a = arrange(&p, &score)?;
    a["nodes"]["bus"] = json!({"op":"mix","inputs":{"audio":"score/mix"},"params":{"audio":0.25}});
    a["output"] = json!("bus");
    score["clips"]["hit"]["take"] = json!("alternative");
    let b = arrange(&a, &score)?;
    assert_eq!(b["output"], "bus");
    assert_eq!(b["nodes"]["score/clip/hit"]["files"]["audio"], "two.wav");
    assert_eq!(b["nodes"]["score/take/t"]["files"]["audio"], "dry.wav");
    assert_eq!(b["nodes"]["bus"], a["nodes"]["bus"]);
    a["nodes"]["score/clip/hit"]["params"]["offset"] = json!(12);
    assert!(arrange(&a, &score).is_err());
    score["clips"]["hit"]["fade_out"] = json!(7);
    assert!(arrange(&p, &score).is_err());
    Ok(())
}

#[test]
fn meter_regroups_bars_without_changing_the_graph() -> Result<()> {
    let p = json!({"format":"philoop.graph/1","rate":8000,"frames":8000,"output":"bed","nodes":{"bed":{"op":"sample","files":{"audio":"bed.wav"}}}});
    let mut score = json!({"takes":{"t":"dry.wav"},"clips":{"hit":{"span":[200,210],"take":"t"}}});
    let common = arrange(&p, &score)?;
    assert_eq!(Meter::read(&score)?, Meter::default());
    score["meter"] = json!([3, 4]);
    let waltz = arrange(&p, &score)?;
    assert_eq!(waltz["nodes"], common["nodes"]);
    assert_eq!(
        waltz["metadata"]["arrangement"]["score"]["meter"],
        json!([3, 4])
    );
    for bad in [
        json!([3, 3]),
        json!([0, 4]),
        json!([17, 4]),
        json!([7, 32]),
        json!([3]),
        json!([3.5, 4]),
        json!("3/4"),
        json!(null),
    ] {
        score["meter"] = bad;
        let error = format!("{:#}", arrange(&p, &score).unwrap_err());
        assert!(error.contains("meter"), "{error}");
    }
    for (meter, bar, pulse) in [
        ([4, 4], 3840, 960),
        ([3, 4], 2880, 960),
        ([6, 8], 2880, 1440),
        ([7, 8], 3360, 480),
        ([12, 8], 5760, 1440),
        ([3, 8], 1440, 480),
        ([2, 2], 3840, 1920),
    ] {
        let m = Meter::read(&json!({"meter":meter}))?;
        assert_eq!((m.bar(), m.pulse()), (bar, pulse), "{m}");
    }
    Ok(())
}

#[test]
#[ignore = "trusted audio and Batch executables, file only"]
fn monitor_replay_from_sealed_dry_take() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path();
    let input = root.join("input.wav");
    let bed = root.join("bed.wav");
    let take = root.join("dry.wav");
    let heard = root.join("monitor.wav");
    let data: Vec<_> = (0..2048).map(|i| ((i as f32) * 0.03).sin() * 0.1).collect();
    wav(&input, 8000, &data)?;
    wav(&bed, 8000, &data[50..562])?;
    let graph = json!({"nodes":{"v":{"op":"input","channel":0},"b":{"op":"backing","channel":0}},"outputs":["v","b"]});
    let plan = json!({"mode":"rehearse","source":input,"take":take,"backing":bed,"monitor_file":heard,"graph":graph,"output_channels":2,"route":vec![[0,512];4]});
    let report = capture(Path::new(&std::env::var("PHILOOP_OUTPUT")?), &plan)?;
    let clip = punch(&report, "dry", [32, 96], 2, None)?;
    assert_eq!(clip["offset"], 1056);
    let graph = project(
        root,
        json!({"op":"performance_project","report":report,"source":"dry.wav","backing":"bed.wav"}),
    )?;
    let path = root.join("performance.phlp");
    let saved = project(
        &path,
        json!({"op":"create","project":graph,"score":null,"files":{"dry.wav":philoop_engine::batch::sha(&take)?,"bed.wav":philoop_engine::batch::sha(&bed)?}}),
    )?;
    let preview = project(
        &path,
        json!({"op":"preview","store":root.join("store"),"expected":saved["token"]}),
    )?;
    let samples: Vec<[f32; 2]> =
        serde_json::from_value(preview["targets"][graph["output"].as_str().unwrap()].clone())?;
    let wet = hound::WavReader::open(heard)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(samples.into_iter().flatten().collect::<Vec<_>>(), wet);
    Ok(())
}
