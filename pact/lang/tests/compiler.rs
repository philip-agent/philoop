//! End-to-end tests for `pact-lang`:
//! Source text -> zero-install pure-Rust compiler -> PACT v1 `.wasm` -> Cranelift JIT (`pact-host`)
//! -> audio verification, polyphony, DSP stdlib accuracy, tools, views, diagnostics, host
//! information & benchmarks.
use pact_host::{
    spec::{
        abi::{RENDER_OFFLINE, RENDER_REALTIME},
        transport_flags, Event, PluginCategory, TrackInfo, TrackKind, TrackLocation, Transport,
    },
    HostConfig, PactEngine, PactInstance,
};
use pact_lang::compile;
use serde_json::json;
use std::time::Instant;

const WARM_SUB_SYNTH: &str = r#"
plugin "Warm Sub" {
    id: "org.pact.example.warm-sub",
    vendor: "PACT",
    version: "1.0.0",
    description: "Polyphonic subtractive bass & lead synth with Cytomic SVF and master stereo saturation",
    kind: instrument,
    voices: 8,
    tail: 4800,
}

param cutoff:  hz   = 1200.0 (20.0..18000.0, log, group: "Filter")
param res:     pct  = 0.25   (0.0..0.95, group: "Filter")
param drive:   db   = 3.0    (0.0..24.0, group: "Tone")
param attack:  ms   = 5.0    (0.5..2000.0, log, group: "Env")
param release: ms   = 40.0   (2.0..4000.0, log, group: "Env")
param mode:    int  = 0      (0..1, group: "Filter", labels: ["Lowpass", "Bandpass"])

telemetry peak: meter[2] ("Output Peak")

state {
    let smooth_drive: Smooth;
    let dc_l: OnePole;
    let dc_r: OnePole;
}

fn saturate(x: f32, gain: f32) -> f32 {
    tanh(x * gain)
}

voice {
    let phase: f32 = 0.0;
    let sub_phase: f32 = 0.0;
    let env: Adsr;
    let filt: Svf;

    fn render(note: Note) -> (f32, f32) {
        let dt = note.hz * inv_sample_rate;
        phase = wrap(phase + dt);
        sub_phase = wrap(sub_phase + dt * 0.5);

        let osc = saw_blep(phase, dt) * 0.65 + sine(sub_phase) * 0.45;
        let g = env.tick(note.gate, attack, 30.0, 0.85, release);
        let shaped = if mode == 0 {
            filt.lowpass(osc, cutoff, res)
        } else {
            filt.bandpass(osc, cutoff, res)
        };
        let y = shaped * g * note.velocity * 0.4;
        (y, y)
    }
}

fn process(l: f32, r: f32) -> (f32, f32) {
    let g = smooth_drive.tick(db_to_lin(drive), 5.0);
    let ol = dc_l.highpass(saturate(l, g), 15.0);
    let or = dc_r.highpass(saturate(r, g), 15.0);
    emit(peak, ol, or);
    (ol, or)
}

tool "brighten" ("Open filter cutoff by a multiplier and boost drive") {
    let mult = arg("multiplier", 2.0);
    cutoff = clamp(cutoff * mult, 20.0, 18000.0);
    drive = clamp(drive + arg("drive_db", 3.0), 0.0, 24.0);
}
"#;

const HEADLESS_FX_CHAIN: &str = r#"
plugin "Studio Tape & EQ" {
    id: "org.pact.example.tape-eq",
    kind: effect,
}

param eq_hz:    hz   = 1000.0 (40.0..16000.0, log, group: "EQ")
param eq_db:    db   = 0.0    (-18.0..18.0, group: "EQ")
param delay_ms: ms   = 10.0   (1.0..500.0, group: "Delay")
param feedback: pct  = 0.35   (0.0..0.9, group: "Delay")
param mix:      pct  = 0.5    (0.0..1.0, group: "Master")
param bypass:   bool = false  (group: "Master")

telemetry env_level: scalar[1] ("Input Envelope")

state {
    let bq_l: Biquad;
    let bq_r: Biquad;
    let del_l: Delay(48000);
    let del_r: Delay(48000);
    let ap_l: Allpass(2048);
    let fol: EnvFollower;
    let coeffs: [f32; 4];
}

fn process(l: f32, r: f32) -> (f32, f32) {
    if bypass {
        return (l, r);
    }

    // Exercise bounded array writes, out-of-range index clamping, and `for` loops.
    for i in 0..4 {
        coeffs[i] = 0.25;
    }
    let norm = coeffs[0] + coeffs[1] + coeffs[2] + coeffs[3] + coeffs[99] * 0.0 + coeffs[-5] * 0.0;

    let el = bq_l.peak(l * norm, eq_hz, 1.0, eq_db);
    let er = bq_r.peak(r * norm, eq_hz, 1.0, eq_db);

    let d_samp = delay_ms * 0.001 * sample_rate;
    let wl = del_l.process(el, d_samp, feedback);
    let wr = del_r.process(er, d_samp, feedback);
    let diff_l = ap_l.tick(wl, 37.0, 0.3);

    let level = fol.tick(abs(l) + abs(r), 2.0, 40.0);
    emit(env_level, level);

    (lerp(el, diff_l, mix), lerp(er, wr, mix))
}
"#;

#[test]
fn polyphonic_synth_compiles_fast_renders_notes_tails_tools_views_and_is_deterministic() {
    let t0 = Instant::now();
    let compiled_src = compile(WARM_SUB_SYNTH).expect("Warm Sub must compile cleanly");
    let compile_elapsed = t0.elapsed();

    assert_eq!(compiled_src.manifest.category, PluginCategory::Instrument);
    assert_eq!(compiled_src.manifest.voices, 8);
    assert_eq!(compiled_src.manifest.params.len(), 6);
    assert!(compiled_src.bundle.ui.is_none());
    assert!(compiled_src.bundle.redistributable);
    assert!(
        compiled_src.wasm.len() < 10_240,
        "expected compact <10 KB wasm, got {} bytes",
        compiled_src.wasm.len()
    );
    assert!(
        compile_elapsed.as_millis() < 100,
        "compiler took too long: {compile_elapsed:?}"
    );

    let engine = PactEngine::new(HostConfig::default()).unwrap();
    let core = engine.compile_bundle(&compiled_src.bundle).unwrap();
    let mut synth_a = core.instantiate(48_000.0, 256, None, None).unwrap();
    let mut synth_b = core.instantiate(48_000.0, 256, None, None).unwrap();
    assert_eq!(synth_a.input_channels(), 0);
    assert_eq!(synth_a.output_channels(), 2);

    // Block 1: Play a two-note chord (C3 + G3) starting at sample 32, release at sample 180.
    let events = [
        Event::NoteOn {
            frame: 32,
            channel: 0,
            key: 48,
            note_id: 1,
            velocity: 0.9,
        },
        Event::NoteOn {
            frame: 32,
            channel: 0,
            key: 55,
            note_id: 2,
            velocity: 0.8,
        },
        Event::NoteOff {
            frame: 180,
            channel: 0,
            key: 48,
            note_id: 1,
            velocity: 0.0,
        },
        Event::NoteOff {
            frame: 180,
            channel: 0,
            key: 55,
            note_id: 2,
            velocity: 0.0,
        },
    ];
    let mut la = vec![0.0f32; 256];
    let mut ra = vec![0.0f32; 256];
    let mut lb = vec![0.0f32; 256];
    let mut rb = vec![0.0f32; 256];
    let tr = Transport::default();

    synth_a
        .process(&[], &mut [&mut la, &mut ra], 256, &events, &tr)
        .unwrap();
    synth_b
        .process(&[], &mut [&mut lb, &mut rb], 256, &events, &tr)
        .unwrap();

    // Sample-accurate onset & exact cross-instance bit determinism!
    assert!(la[..32].iter().all(|&s| s == 0.0));
    assert!(la[33..180].iter().any(|&s| s.abs() > 0.05));
    assert_eq!(la, lb);
    assert_eq!(ra, rb);

    // Live stereo peak meter telemetry matches rendered block!
    let peaks = synth_a.read_telemetry(0).unwrap();
    assert_eq!(peaks.len(), 2);
    let max_l = la.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!((peaks[0] - max_l).abs() < 1e-6);

    // Release tail continues smoothly after NoteOff (40 ms release @ 48 kHz = ~1920 samples)
    // and then automatically decays to exact silence once ADSR finishes!
    let mut tail_energy = 0.0f32;
    for b in 0..12 {
        synth_a
            .process(&[], &mut [&mut la, &mut ra], 256, &[], &tr)
            .unwrap();
        if b == 0 {
            tail_energy = la.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        }
    }
    assert!(tail_energy > 0.01, "expected audible ADSR release tail");
    // After 12*256 = 3072 samples (> 40 ms release + OnePole settle), voices deactivated cleanly!
    for _ in 0..8 {
        synth_a
            .process(&[], &mut [&mut la, &mut ra], 256, &[], &tr)
            .unwrap();
    }
    let end_peak = la.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        end_peak < 1e-3,
        "expected voice release to finish near silence, got {end_peak}"
    );

    // Semantic AI tool with JSON arguments mutates cutoff & drive cleanly!
    let before_cutoff = synth_a.get_param(1).unwrap();
    let before_drive = synth_a.get_param(3).unwrap();
    let reply = synth_a
        .invoke_tool("brighten", &json!({"multiplier": 2.5, "drive_db": 4.5}))
        .unwrap();
    assert_eq!(reply, json!({"ok": true, "tool": "brighten"}));
    assert!((synth_a.get_param(1).unwrap() - before_cutoff * 2.5).abs() < 1e-3);
    assert!((synth_a.get_param(3).unwrap() - (before_drive + 4.5)).abs() < 1e-3);

    // Structured JSON state round-trip
    let state = synth_a.get_state().unwrap();
    synth_a.set_param(1, 200.0).unwrap();
    synth_a.set_state(&state).unwrap();
    assert!((synth_a.get_param(1).unwrap() - before_cutoff * 2.5).abs() < 1e-3);

    // Cranelift throughput benchmark: 1 full second of 3-voice polyphonic synth!
    synth_a.reset().unwrap();
    let chord = [
        Event::NoteOn {
            frame: 0,
            channel: 0,
            key: 48,
            note_id: 10,
            velocity: 0.8,
        },
        Event::NoteOn {
            frame: 0,
            channel: 0,
            key: 52,
            note_id: 11,
            velocity: 0.8,
        },
        Event::NoteOn {
            frame: 0,
            channel: 0,
            key: 55,
            note_id: 12,
            velocity: 0.8,
        },
    ];
    let bench_start = Instant::now();
    synth_a
        .process(&[], &mut [&mut la, &mut ra], 256, &chord, &tr)
        .unwrap();
    for _ in 1..(48_000 / 256) {
        synth_a
            .process(&[], &mut [&mut la, &mut ra], 256, &[], &tr)
            .unwrap();
    }
    let bench_elapsed = bench_start.elapsed();
    eprintln!(
        "PACT Phase B benchmark: Warm Sub (8-voice SVF/ADSR/PolyBLEP synth) compiled in {:?}, wasm = {} bytes, 1s @ 48 kHz (3 active voices) rendered in {:?}",
        compile_elapsed,
        compiled_src.wasm.len(),
        bench_elapsed
    );
    assert!(
        bench_elapsed.as_millis() < 250,
        "synth throughput unexpectedly slow: {bench_elapsed:?}"
    );
}

#[test]
fn headless_effect_tests_biquad_delay_allpass_bypass_bounds_and_core_ref() {
    let out = compile(HEADLESS_FX_CHAIN).expect("Studio Tape & EQ must compile cleanly");
    // No monolithic faceplate attached -> headless core, host supplies its Stock UI!
    assert!(out.bundle.ui.is_none());
    assert_eq!(out.manifest.category, PluginCategory::Effect);

    // Verify CoreRef for non-redistributable installed-core referencing.
    let mut licensed = out.bundle.clone();
    licensed.redistributable = false;
    let cref = licensed.core_ref(Some("stems/tape-eq-frozen.wav".into()));
    assert_eq!(cref.id, "org.pact.example.tape-eq");
    assert_eq!(
        cref.wasm_sha256.as_deref(),
        Some(out.bundle.wasm_sha256.as_str())
    );

    let engine = PactEngine::new(HostConfig::default()).unwrap();
    let core = engine.compile_bundle(&out.bundle).unwrap();
    let mut fx = core.instantiate(48_000.0, 256, None, None).unwrap();

    // Exact delay echo timing check: set delay = 1 ms (= 48 samples @ 48 kHz), mix = 1.0, feedback = 0.0, eq_db = 0.0.
    fx.set_param_by_key("delay/delay_ms", 1.0).unwrap();
    fx.set_param_by_key("delay/feedback", 0.0).unwrap();
    fx.set_param_by_key("master/mix", 1.0).unwrap();

    let mut in_l = vec![0.0f32; 256];
    let mut in_r = vec![0.0f32; 256];
    in_l[0] = 1.0;
    in_r[0] = 1.0;
    let mut out_l = vec![0.0f32; 256];
    let mut out_r = vec![0.0f32; 256];
    fx.process(
        &[&in_l, &in_r],
        &mut [&mut out_l, &mut out_r],
        256,
        &[],
        &Transport::default(),
    )
    .unwrap();

    // Right channel goes through pure Delay(48 samples) with unity EQ: impulse appears at sample 48!
    assert!(out_r[..47].iter().all(|&s| s.abs() < 1e-4));
    assert!(
        (out_r[48] - 1.0).abs() < 1e-2,
        "expected delayed impulse at sample 48, got {} (neighbors: {:?})",
        out_r[48],
        &out_r[46..51]
    );
    // Envelope follower telemetry updated cleanly
    let env_t = fx.read_telemetry(0).unwrap();
    assert!(env_t[0] > 0.0);

    // Bypass bool param passes input untouched!
    fx.set_param_by_key("master/bypass", 1.0).unwrap();
    fx.process(
        &[&in_l, &in_r],
        &mut [&mut out_l, &mut out_r],
        256,
        &[],
        &Transport::default(),
    )
    .unwrap();
    assert_eq!(out_l, in_l);
    assert_eq!(out_r, in_r);

    // Biquad peak EQ boost (+12 dB at 1 kHz) boosts a 1 kHz sine cleanly!
    fx.reset().unwrap();
    fx.set_param_by_key("master/bypass", 0.0).unwrap();
    fx.set_param_by_key("master/mix", 0.0).unwrap(); // dry EQ path only
    fx.set_param_by_key("eq/eq_hz", 1000.0).unwrap();
    fx.set_param_by_key("eq/eq_db", 12.0).unwrap();
    let mut sine_in = vec![0.0f32; 256];
    let mut rms_out = 0.0f32;
    for blk in 0..8 {
        for (i, sample) in sine_in.iter_mut().enumerate() {
            let n = (blk * 256 + i) as f32;
            *sample = libm::sinf(std::f32::consts::TAU * 1000.0 * n / 48_000.0) * 0.1;
        }
        fx.process(
            &[&sine_in, &sine_in],
            &mut [&mut out_l, &mut out_r],
            256,
            &[],
            &Transport::default(),
        )
        .unwrap();
        if blk == 7 {
            let sq: f32 = out_l.iter().map(|s| s * s).sum();
            rms_out = (sq / 256.0).sqrt();
        }
    }
    let rms_in = 0.1 / std::f32::consts::SQRT_2;
    let gain_db = 20.0 * (rms_out / rms_in).log10();
    assert!(
        (gain_db - 12.0).abs() < 0.5,
        "expected ~+12 dB biquad peak gain at 1 kHz, measured {gain_db:.2} dB"
    );
}

#[test]
fn structured_diagnostics_pinpoint_line_col_and_hint_for_ai_self_correction() {
    // 1. Mutating a parameter inside DSP (must happen in a `tool`)
    let bad_dsp = r#"
plugin "Bad" { kind: effect }
param gain: x = 1.0 (0.0..4.0)
fn process(l: f32, r: f32) -> (f32, f32) {
    gain = 2.0;
    (l * gain, r * gain)
}
"#;
    let err = compile(bad_dsp).unwrap_err();
    assert_eq!(err.diagnostics.len(), 1);
    assert_eq!(err.diagnostics[0].line, 5);
    assert!(err.diagnostics[0]
        .message
        .contains("cannot mutate parameter"));
    assert!(err.diagnostics[0].suggestion.is_some());
    // Must serialize cleanly to JSON for agent/MCP feedback.
    let json = serde_json::to_value(&err).unwrap();
    assert_eq!(json["diagnostics"][0]["line"], 5);

    // 2. Log curve with min <= 0
    let bad_log = r#"
plugin "BadLog" { kind: effect }
param freq: hz = 100.0 (0.0..10000.0, log)
fn process(l: f32, r: f32) -> (f32, f32) { (l, r) }
"#;
    let err = compile(bad_log).unwrap_err();
    assert!(err.diagnostics[0].message.contains("min > 0"));

    // 3. Unknown identifier with exact line number
    let bad_ident = r#"
plugin "BadIdent" { kind: effect }
fn process(l: f32, r: f32) -> (f32, f32) {
    (l * nonexistent, r)
}
"#;
    let err = compile(bad_ident).unwrap_err();
    assert_eq!(err.diagnostics[0].line, 4);
    assert!(err.diagnostics[0].message.contains("nonexistent"));
}

#[test]
fn voice_stealing_pitch_bend_noise_determinism_and_waveforms() {
    let src = r#"
plugin "Mini Lead" {
    id: "org.pact.test.mini-lead",
    kind: instrument,
    voices: 2,
}

param pw: pct = 0.35 (0.1..0.9)
param grit: pct = 0.05 (0.0..0.5)

voice {
    let phase: f32 = 0.0;

    fn render(note: Note) -> (f32, f32) {
        let dt = note.hz * inv_sample_rate;
        phase = wrap(phase + dt);
        let y = (square_blep(phase, dt, pw) * 0.5 + tri(phase) * 0.3 + noise() * grit)
            * note.velocity * 0.5;
        (y, y)
    }
}
"#;
    let out = compile(src).expect("Mini Lead must compile");
    let engine = PactEngine::new(HostConfig::default()).unwrap();
    let core = engine.compile_bundle(&out.bundle).unwrap();
    let mut inst = core.instantiate(48_000.0, 256, None, None).unwrap();

    // 1. Deterministic noise across reset()
    let ev = [Event::NoteOn {
        frame: 0,
        channel: 0,
        key: 69,
        note_id: 1,
        velocity: 1.0,
    }];
    let (mut l1, mut r1) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    let (mut l2, mut r2) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    inst.process(
        &[],
        &mut [&mut l1, &mut r1],
        256,
        &ev,
        &Transport::default(),
    )
    .unwrap();
    inst.reset().unwrap();
    inst.process(
        &[],
        &mut [&mut l2, &mut r2],
        256,
        &ev,
        &Transport::default(),
    )
    .unwrap();
    assert_eq!(l1, l2);

    // 2. PitchBend (+1.0 = +2 semitones) changes rendered waveform cleanly!
    inst.reset().unwrap();
    let ev_bend = [
        Event::PitchBend {
            frame: 0,
            channel: 0,
            value: 1.0,
        },
        Event::NoteOn {
            frame: 0,
            channel: 0,
            key: 69,
            note_id: 1,
            velocity: 1.0,
        },
    ];
    inst.process(
        &[],
        &mut [&mut l2, &mut r2],
        256,
        &ev_bend,
        &Transport::default(),
    )
    .unwrap();
    assert_ne!(l1, l2, "pitch bend must shift voice pitch");

    // 3. Voice stealing on 2-voice synth when 4 notes trigger + NoteChoke silences cleanly!
    inst.reset().unwrap();
    let steal = [
        Event::NoteOn {
            frame: 0,
            channel: 0,
            key: 60,
            note_id: 1,
            velocity: 0.7,
        },
        Event::NoteOn {
            frame: 10,
            channel: 0,
            key: 64,
            note_id: 2,
            velocity: 0.7,
        },
        Event::NoteOn {
            frame: 20,
            channel: 0,
            key: 67,
            note_id: 3,
            velocity: 0.7,
        },
        Event::NoteOn {
            frame: 30,
            channel: 0,
            key: 72,
            note_id: 4,
            velocity: 0.7,
        },
        Event::NoteChoke {
            frame: 150,
            channel: 0,
            key: 67,
            note_id: 3,
        },
        Event::NoteChoke {
            frame: 150,
            channel: 0,
            key: 72,
            note_id: 4,
        },
    ];
    inst.process(
        &[],
        &mut [&mut l1, &mut r1],
        256,
        &steal,
        &Transport::default(),
    )
    .unwrap();
    assert!(l1[40..140].iter().any(|&s| s.abs() > 0.1));
    assert!(
        l1[151..].iter().all(|&s| s == 0.0),
        "choking the two surviving stolen voices must yield exact silence"
    );
}

/// Every host-information value, through two telemetry arrays.
const HOST_READER: &str = r#"
plugin "Host Reader" { id: "org.pact.test.host-reader", kind: effect }

telemetry timing: scalar[15] ("Transport")
telemetry place: scalar[10] ("Track")

fn process(l: f32, r: f32) -> (f32, f32) {
    emit(timing, playing, recording, looping, pre_roll, offline, tempo, time_sig_num,
        time_sig_den, loop_start, loop_end, has_tempo, has_beats, has_seconds, has_time_sig,
        has_bar);
    emit(place, on_audio, on_instrument, on_bus, on_return, on_master, track_red,
        track_green, track_blue, has_track_color, track_channels);
    (l, r)
}
"#;

fn open(source: &str, max_block: u32) -> PactInstance {
    let out = compile(source).expect("compiles");
    let engine = PactEngine::new(HostConfig::default()).unwrap();
    let core = engine.compile_bundle(&out.bundle).unwrap();
    core.instantiate(8_000.0, max_block, None, None).unwrap()
}

fn block(fx: &mut PactInstance, frames: usize, transport: &Transport) -> (Vec<f32>, Vec<f32>) {
    let silence = vec![0.0f32; frames];
    let (mut l, mut r) = (vec![0.0f32; frames], vec![0.0f32; frames]);
    fx.process(
        &[&silence, &silence],
        &mut [&mut l, &mut r],
        frames,
        &[],
        transport,
    )
    .unwrap();
    (l, r)
}

#[test]
fn host_values_read_the_transport_and_the_track_with_defaults_for_what_is_missing() {
    let mut fx = open(HOST_READER, 64);
    // A host that gives nothing: stopped at 120 BPM in 4/4, with no loop
    // and no track.
    block(&mut fx, 64, &Transport::default());
    assert_eq!(
        fx.read_telemetry(0).unwrap(),
        [0., 0., 0., 0., 0., 120., 4., 4., 0., 0., 0., 0., 0., 0., 0.]
    );
    assert_eq!(fx.read_telemetry(1).unwrap(), [0.0; 10]);

    // Everything, offline.
    fx.set_render_mode(RENDER_OFFLINE).unwrap();
    let full = Transport {
        flags: transport_flags::ALL & !transport_flags::IS_OFFLINE,
        time_sig_num: 7,
        time_sig_den: 8,
        bar_number: 1,
        sample_pos: 16_000,
        tempo: 97.5,
        ppq_pos: 4.0,
        bar_start_ppq: 3.5,
        seconds: 2.0,
        loop_start_sample: 8_000,
        loop_end_sample: 24_000,
        loop_start_ppq: 2.0,
        loop_end_ppq: 6.0,
        loop_start_seconds: 1.0,
        loop_end_seconds: 3.0,
        ..Transport::default()
    };
    block(&mut fx, 64, &full);
    assert_eq!(
        fx.read_telemetry(0).unwrap(),
        [1., 1., 1., 1., 1., 97.5, 7., 8., 2., 6., 1., 1., 1., 1., 1.]
    );
    // Back in real time, and a loop range the transport doesn't play.
    fx.set_render_mode(RENDER_REALTIME).unwrap();
    let unlooped = Transport {
        flags: full.flags & !transport_flags::IS_LOOP_ACTIVE,
        ..full
    };
    block(&mut fx, 64, &unlooped);
    let timing = fx.read_telemetry(0).unwrap();
    assert_eq!((timing[2], timing[4]), (0.0, 0.0));
    assert_eq!(timing[8..10], [0.0, 0.0]);
    // An invalid time signature reads as 4/4.
    let invalid = Transport {
        time_sig_den: 0,
        ..full
    };
    block(&mut fx, 64, &invalid);
    assert_eq!(fx.read_telemetry(0).unwrap()[6..8], [4.0, 4.0]);

    // The track.
    fx.set_track_info(&TrackInfo {
        kind: TrackKind::Return,
        location: TrackLocation::PostFader,
        name: Some("Verb".into()),
        color: Some([255, 51, 0, 255]),
        channels: Some(2),
    })
    .unwrap();
    block(&mut fx, 64, &full);
    assert_eq!(
        fx.read_telemetry(1).unwrap(),
        [0., 0., 0., 1., 0., 1., 0.2, 0., 1., 2.]
    );
    fx.set_track_info(&TrackInfo {
        kind: TrackKind::Master,
        ..TrackInfo::default()
    })
    .unwrap();
    block(&mut fx, 64, &full);
    assert_eq!(
        fx.read_telemetry(1).unwrap(),
        [0., 0., 0., 0., 1., 0., 0., 0., 0., 0.]
    );
}

/// `beat`, `bar`, `bar_start`, `beat_phase` and `seconds`, frame by frame.
const CLOCK: &str = r#"
plugin "Clock" { id: "org.pact.test.clock", kind: effect }

param show: int = 0 (0..2)

fn process(l: f32, r: f32) -> (f32, f32) {
    if show == 0 {
        return (beat, bar);
    }
    if show == 1 {
        return (bar_start, beat_phase(0.75));
    }
    (seconds, 0.0)
}
"#;

const CLOCK_RATE: f64 = 8_000.0;
/// From a count-in before the song's start, across bar lines and a tempo
/// change from 120 to 90 BPM at sample 10 000, in 3/4.
const CLOCK_START: i64 = -3_000;
const CLOCK_END: i64 = CLOCK_START + 4 * 4096;
const CLOCK_CHANGE: i64 = 10_000;

/// What a host gives for the block starting at `start`.
fn clock_transport(start: i64) -> Transport {
    use transport_flags::*;
    let (anchor, tempo) = if start < CLOCK_CHANGE {
        (0, 120.0)
    } else {
        (CLOCK_CHANGE, 90.0)
    };
    let mut t = Transport {
        flags: IS_PLAYING
            | HAS_TEMPO
            | HAS_BEATS_TIMELINE
            | HAS_SECONDS_TIMELINE
            | HAS_TIME_SIGNATURE
            | HAS_BAR_POSITION,
        time_sig_num: 3,
        time_sig_den: 4,
        sample_pos: start,
        tempo,
        seconds: start as f64 / CLOCK_RATE,
        tempo_start_sample: anchor,
        tempo_start_ppq: anchor as f64 * (120.0 / (60.0 * CLOCK_RATE)),
        ..Transport::default()
    };
    t.ppq_pos = t.ppq_at(0, CLOCK_RATE);
    let bar = (t.ppq_pos / 3.0).floor();
    t.bar_number = bar as i32;
    t.bar_start_ppq = bar * 3.0;
    t
}

/// Play the span in blocks of `size`, split where the tempo changes as the
/// standard requires.
fn clock(fx: &mut PactInstance, size: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let mut at = CLOCK_START;
    while at < CLOCK_END {
        let mut frames = size.min((CLOCK_END - at) as usize);
        if at < CLOCK_CHANGE && at + frames as i64 > CLOCK_CHANGE {
            frames = (CLOCK_CHANGE - at) as usize;
        }
        let (l, r) = block(fx, frames, &clock_transport(at));
        left.extend(l);
        right.extend(r);
        at += frames as i64;
    }
    (left, right)
}

#[test]
fn frame_positions_are_the_same_however_the_host_splits_blocks() {
    let source = compile(CLOCK).unwrap();
    let show = source.manifest.params[0].id;
    let mut fx = open(CLOCK, 4096);
    let beat = |pos: i64| clock_transport(pos).ppq_at(0, CLOCK_RATE);
    let positions = || CLOCK_START..CLOCK_END;
    let expected = [
        (
            positions().map(|p| beat(p) as f32).collect::<Vec<_>>(),
            positions()
                .map(|p| (beat(p) / 3.0).floor() as f32)
                .collect::<Vec<_>>(),
        ),
        (
            positions()
                .map(|p| ((beat(p) / 3.0).floor() * 3.0) as f32)
                .collect(),
            positions()
                .map(|p| {
                    let x = beat(p) / 0.75;
                    ((x - x.floor()) as f32).min(f32::from_bits(0x3F7F_FFFF))
                })
                .collect(),
        ),
        (
            positions()
                .map(|p| (p as f64 / CLOCK_RATE) as f32)
                .collect(),
            vec![0.0; positions().count()],
        ),
    ];
    for (value, (left, right)) in expected.iter().enumerate() {
        fx.set_param(show, value as f64).unwrap();
        for size in [1, 64, 128, 4096] {
            let (l, r) = clock(&mut fx, size);
            assert!(l == *left, "show {value}, blocks of {size}: left");
            assert!(r == *right, "show {value}, blocks of {size}: right");
        }
    }
    // The span crosses the song's start, two bar lines and the change.
    let bars = &expected[0].1;
    assert_eq!((bars[0], bars[bars.len() - 1]), (-1.0, 1.0));
    let phase = &expected[1].1;
    assert!(phase.iter().all(|&x| (0.0..1.0).contains(&x)));
}

#[test]
fn a_note_hears_the_position_of_its_own_frame() {
    let mut synth = open(
        r#"
plugin "Downbeat" { id: "org.pact.test.downbeat", kind: instrument, voices: 1 }

voice {
    let started: f32 = 0.0;

    fn on_note(note: Note) {
        started = beat;
    }

    fn render(note: Note) -> (f32, f32) {
        (started, beat)
    }
}
"#,
        64,
    );
    let transport = Transport {
        sample_pos: 4_000,
        ..clock_transport(4_000)
    };
    let note = Event::NoteOn {
        frame: 40,
        channel: 0,
        key: 60,
        note_id: 1,
        velocity: 1.0,
    };
    let (mut l, mut r) = (vec![0.0f32; 64], vec![0.0f32; 64]);
    synth
        .process(&[], &mut [&mut l, &mut r], 64, &[note], &transport)
        .unwrap();
    let at = |frame| transport.ppq_at(frame, CLOCK_RATE) as f32;
    assert_eq!(r[40], at(40));
    assert_eq!(l[40], at(40), "on_note runs at the note's frame");
}

/// A plugin that sets state from its track.
const LANE: &str = r#"
plugin "Lane" { id: "org.pact.test.lane", kind: effect }

state {
    let gain: f32 = 1.0;
    let calls: f32 = 0.0;
}

fn track_changed() {
    calls = calls + 1.0;
    gain = 1.0 - 0.5 * on_return;
}

fn process(l: f32, r: f32) -> (f32, f32) {
    (gain, calls)
}
"#;

#[test]
fn track_changed_runs_on_each_track_record_and_again_after_a_reset() {
    let mut fx = open(LANE, 64);
    let heard = |fx: &mut PactInstance| {
        let (l, r) = block(fx, 64, &Transport::default());
        (l[63], r[63])
    };
    assert_eq!(heard(&mut fx), (1.0, 0.0), "not told yet");
    fx.reset().unwrap();
    assert_eq!(heard(&mut fx), (1.0, 0.0), "a reset before any track");
    let on = |kind| TrackInfo {
        kind,
        ..TrackInfo::default()
    };
    fx.set_track_info(&on(TrackKind::Return)).unwrap();
    assert_eq!(heard(&mut fx), (0.5, 1.0));
    fx.set_track_info(&on(TrackKind::Audio)).unwrap();
    assert_eq!(heard(&mut fx), (1.0, 2.0));
    fx.set_track_info(&on(TrackKind::Return)).unwrap();
    assert_eq!(heard(&mut fx), (0.5, 3.0));
    // A reset clears the state, then sets it again from the track.
    fx.reset().unwrap();
    assert_eq!(heard(&mut fx), (0.5, 1.0));
}

#[test]
fn track_changed_sets_state_only_and_runs_only_for_the_host() {
    let assigns_a_param = r#"
plugin "Bad Lane" { kind: effect }
param gain: x = 1.0 (0.0..4.0)
fn track_changed() {
    gain = 0.5;
}
fn process(l: f32, r: f32) -> (f32, f32) { (l * gain, r * gain) }
"#;
    let err = compile(assigns_a_param).unwrap_err();
    assert_eq!(err.diagnostics[0].line, 5);
    assert!(err.diagnostics[0]
        .message
        .contains("cannot mutate parameter `gain`"));

    let takes_arguments = r#"
plugin "Bad Lane" { kind: effect }
fn track_changed(x: f32) {}
fn process(l: f32, r: f32) -> (f32, f32) { (l, r) }
"#;
    let err = compile(takes_arguments).unwrap_err();
    assert!(err.diagnostics[0].message.contains("fn track_changed()"));

    let called = r#"
plugin "Bad Lane" { kind: effect }
fn track_changed() {}
fn process(l: f32, r: f32) -> (f32, f32) {
    track_changed();
    (l, r)
}
"#;
    let err = compile(called).unwrap_err();
    assert!(err.diagnostics[0]
        .message
        .contains("cannot call `track_changed` directly"));
}

#[test]
fn the_specs_language_example_compiles() {
    let spec = include_str!("../../SPEC.md");
    let section = &spec[spec.find("## 7.").expect("the language reference")..];
    let block = &section[section.find("```text").unwrap()..];
    let source = &block[block.find('\n').unwrap() + 1..];
    let source = &source[..source.find("```").unwrap()];
    let out = compile(source).expect("the example compiles");
    assert_eq!(out.manifest.name, "Warm Sub");
}

#[test]
fn delay_impulse_at_small_and_fractional_taps() {
    let engine = PactEngine::new(HostConfig::default()).unwrap();
    for (capacity, delay, want) in [
        (2, "1.0", [0., 1., 0.]),
        (3, "1.0", [0., 1., 0.]),
        (4, "1.5", [0., 0.5, 0.5]),
    ] {
        let source = r#"plugin "Tap" { id:"test.delay.tap", kind:effect }
state { let d: Delay(CAP); }
fn process(l:f32,r:f32)->(f32,f32){ (d.process(l,TAP,0.0),r) }"#
            .replace("CAP", &capacity.to_string())
            .replace("TAP", delay);
        let bundle = compile(&source).unwrap().bundle;
        let mut inst = engine
            .compile_bundle(&bundle)
            .unwrap()
            .instantiate(48000., 3, None, None)
            .unwrap();
        let mut output = [0.; 3];
        inst.process(
            &[&[1., 0., 0.], &[0.; 3]],
            &mut [&mut output, &mut [0.; 3]],
            3,
            &[],
            &Transport::default(),
        )
        .unwrap();
        assert_eq!(output, want);
    }
}

#[test]
fn flush_only_subnormal_output_samples() {
    let engine = PactEngine::new(HostConfig::default()).unwrap();
    let bundle = compile(
        r#"plugin "Decay" {id:"test.output.decay", kind:effect}
fn process(l:f32,r:f32)->(f32,f32){ (l*0.5,r) }"#,
    )
    .unwrap()
    .bundle;
    let core = engine.compile_bundle(&bundle).unwrap();
    let input = [
        1.0,
        2. * f32::MIN_POSITIVE,
        f32::MIN_POSITIVE,
        -f32::MIN_POSITIVE,
        0.,
    ];
    for size in [1, 5] {
        let mut inst = core.instantiate(48000., 5, None, None).unwrap();
        let mut output = [0.; 5];
        for (src, dst) in input.chunks(size).zip(output.chunks_mut(size)) {
            inst.process(
                &[src, src],
                &mut [dst, &mut [0.; 5]],
                size,
                &[],
                &Transport::default(),
            )
            .unwrap();
        }
        assert_eq!(output, [0.5, f32::MIN_POSITIVE, 0., 0., 0.]);
    }
}
