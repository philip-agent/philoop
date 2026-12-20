//! Native CLAP & VST3 plugin dispatch for Batch renders, probes, and monitor workers.
use super::*;
use crate::plugin::{
    self, vst3::Vst3Plugin, PluginEvent, PluginFormat, PluginInstance, ProcessMode, TransportInfo,
};
use audio::Signal;
use store::Product;

pub(super) const MAX_STATE: usize = plugin::MAX_STATE;
pub(super) type Change = (usize, u32, f64);

#[path = "insert.rs"]
pub(super) mod insert;

fn index(n: &Value) -> Result<u32> {
    Ok(serde_json::from_value(
        n.get("index").cloned().unwrap_or_else(|| json!(0)),
    )?)
}

fn module(n: &Value) -> Result<(PluginFormat, PathBuf)> {
    let raw = Path::new(text(n, "path"));
    ensure!(
        raw.is_absolute(),
        "expected an absolute .clap or .vst3 file path"
    );
    plugin::resolve_module_binary(raw)
}

/// Called only by a trusted worker or a client opting into in-process probing.
pub(super) fn dispatch(request: &Value) -> Result<Value> {
    let (_, path) = module(request)?;
    let idx = index(request)?;
    Ok(plugin::probe(&path, idx)?.to_probe_json())
}

fn changes(n: &Value) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for (k, value) in fields(&n["params"]) {
        if n["automation"].get(k).is_none() {
            changes.push((
                0,
                k.parse()?,
                value.as_f64().context("invalid plugin value")?,
            ));
        }
    }
    for (k, curve) in fields(&n["automation"]) {
        let id = k.parse()?;
        for (i, p) in list(&curve["points"]).iter().enumerate() {
            let frame = num(&p[0]);
            let value = p[1].as_f64().context("invalid plugin value")?;
            if i == 0 && frame != 0 {
                changes.push((0, id, value));
            }
            changes.push((frame, id, value));
        }
    }
    changes.sort_by_key(|&(frame, id, _)| (frame, id));
    Ok(changes)
}

pub(super) fn midi_events(raw_events: &Value, frames: usize) -> Result<Vec<PluginEvent>> {
    let Some(items) = raw_events.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for (seq, item) in items.iter().enumerate() {
        let frame = item["frame"]
            .as_u64()
            .context("plugin event missing frame")? as usize;
        ensure!(frame < frames, "plugin event frame {frame} out of range");
        let Some(midi) = item.get("midi").and_then(Value::as_array) else {
            continue;
        };
        if midi.len() < 3 {
            continue;
        }
        let status = midi[0].as_u64().context("invalid midi status")? as u8;
        let d1 = midi[1].as_u64().context("invalid midi data1")? as u8;
        let d2 = midi[2].as_u64().context("invalid midi data2")? as u8;
        let kind = status & 0xF0;
        let ch = status & 0x0F;
        let note_id = item
            .get("note_id")
            .and_then(Value::as_i64)
            .map_or(seq as i32, |n| n as i32);
        match kind {
            0x90 if d2 > 0 => out.push(PluginEvent::NoteOn {
                frame: frame as u32,
                channel: ch,
                key: d1 & 0x7F,
                velocity: f32::from(d2 & 0x7F) / 127.0,
                note_id,
            }),
            0x80 | 0x90 => out.push(PluginEvent::NoteOff {
                frame: frame as u32,
                channel: ch,
                key: d1 & 0x7F,
                velocity: f32::from(d2 & 0x7F) / 127.0,
                note_id,
            }),
            0xB0 => out.push(PluginEvent::MidiCc {
                frame: frame as u32,
                channel: ch,
                cc: d1 & 0x7F,
                value: d2 & 0x7F,
            }),
            0xE0 => {
                let raw14 = (i16::from(d2 & 0x7F) << 7) | i16::from(d1 & 0x7F);
                out.push(PluginEvent::PitchBend {
                    frame: frame as u32,
                    channel: ch,
                    value: raw14 - 8192,
                });
            }
            _ => {}
        }
    }
    Ok(out)
}

fn read_state(file: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(file)?
        .take(MAX_STATE as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_STATE, "plugin state exceeds 64 MiB");
    Ok(data)
}

fn open_insert(
    node: &Value,
    root: &Path,
    channels: usize,
    frames: usize,
    rate: usize,
) -> Result<super::clap::Stream> {
    let (format, path) = module(node)?;
    ensure!(format == PluginFormat::Clap, "invalid CLAP insert");
    ensure!(
        sha(&path)? == text(node, "binary_sha256"),
        "plugin binary changed"
    );
    let state = node["files"]["state"]
        .as_str()
        .map(|name| read_state(&store::input(root, name)?))
        .transpose()?;
    super::clap::Stream::open(
        &path,
        index(node)?,
        channels,
        frames,
        rate,
        changes(node)?,
        Vec::new(),
        state.as_deref(),
    )
}

/// Called only in the explicitly launched monitor worker, after detaching stdio.
/// Reuse Batch validation, dependency resolution and the stateful CLAP host.
pub fn serve_clap(source: impl std::io::BufRead, sink: impl Write) -> Result<()> {
    let mut source = source;
    let mut sink = sink;
    use std::io::BufRead;

    let mut line = Vec::new();
    source
        .by_ref()
        .take(2 * crate::LINE_LIMIT as u64)
        .read_until(b'\n', &mut line)?;
    ensure!(line.last() == Some(&b'\n'), "invalid monitor configuration");
    let config = decode(&line, true)?;
    let project = replay::monitor(&config, &json!("dry.wav"))?;
    let root = Path::new(text(&config, "root")).canonicalize()?;
    let channels = num(&config["channels"]);
    let frames = num(&project["frames"]);
    let rate = num(&project["rate"]);
    let mut chain = Vec::new();
    for i in 1..=list(&config["chain"]).len() {
        let name = format!("fx{i}");
        let node = &project["nodes"][&name];
        chain.push(open_insert(node, &root, channels, frames, rate)?);
    }
    let mut bytes = vec![0; 512 * channels * 4];
    sink.write_all(b"ready\n")?;
    sink.flush()?;
    for start in (0..frames).step_by(512) {
        if source.fill_buf()?.is_empty() {
            break;
        }
        let count = (frames - start).min(512);
        let buf = &mut bytes[..count * channels * 4];
        source.read_exact(buf)?;
        let mut signal = Signal::new(channels, count)?;
        for (i, sample) in buf.as_chunks::<4>().0.iter().enumerate() {
            signal.row_mut(i % channels)[i / channels] = f32::from_le_bytes(*sample);
        }
        signal.check()?;
        for stream in &mut chain {
            signal = stream.process(&signal)?;
            signal.check()?;
        }
        ensure!(signal.channels == channels, "invalid monitor output width");
        let buf = &mut bytes[..count * channels * 4];
        for (i, sample) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *sample = signal.row(i % channels)[i / channels].to_le_bytes();
        }
        sink.write_all(buf)?;
        sink.flush()?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_vst3(
    path: &Path,
    idx: u32,
    input: Option<&Signal>,
    frames: usize,
    rate: usize,
    changes: &[Change],
    extra_events: &[PluginEvent],
    state: Option<&[u8]>,
) -> Result<(Signal, Option<Vec<u8>>)> {
    const BLOCK: usize = 512;
    let mut plugin = Vst3Plugin::open(path, idx)?;
    if let Some(bytes) = state {
        plugin.load_state(bytes)?;
    }
    let desc = plugin.descriptor().clone();
    let in_channels = input.map_or(0, |s| s.channels);
    if in_channels > 0 {
        let main_in = desc.input_ports.first().map_or(0, |p| p.channels as usize);
        let total_in = desc.inputs as usize;
        ensure!(
            in_channels == total_in || in_channels == main_in,
            "incompatible VST3 input channel count {in_channels} (main {main_in}, total {total_in})"
        );
    }
    let main_out = desc.output_ports.first().map_or(0, |p| p.channels as usize);
    let total_out = desc.outputs as usize;
    let out_channels = if in_channels > 0 && in_channels == total_out {
        total_out
    } else if main_out > 0 {
        main_out
    } else {
        total_out
    };
    ensure!(out_channels > 0, "VST3 plugin has no audio output buses");

    let mut events = Vec::with_capacity(changes.len() + extra_events.len());
    for &(frame, id, value) in changes {
        ensure!(frame < frames, "VST3 event frame {frame} out of range");
        ensure!(
            (0.0..=1.0).contains(&value),
            "VST3 parameter {id} must be normalized"
        );
        events.push(PluginEvent::ParamChange {
            frame: frame as u32,
            id,
            value,
        });
    }
    for &ev in extra_events {
        ensure!(
            (ev.frame() as usize) < frames,
            "VST3 event frame {} out of range",
            ev.frame()
        );
        events.push(ev);
    }
    events.sort_by_key(PluginEvent::frame);

    plugin.activate(rate as f64, BLOCK, ProcessMode::Offline)?;
    let mut output = Signal::new(out_channels, frames)?;
    let mut cursor = 0usize;
    let mut block_events = Vec::new();
    for a in (0..frames).step_by(BLOCK) {
        let len = (frames - a).min(BLOCK);
        let end = a + len;
        block_events.clear();
        while let Some(&ev) = events.get(cursor) {
            if (ev.frame() as usize) >= end {
                break;
            }
            let rel = ev.frame() - a as u32;
            let shifted = match ev {
                PluginEvent::NoteOn {
                    channel,
                    key,
                    velocity,
                    note_id,
                    ..
                } => PluginEvent::NoteOn {
                    frame: rel,
                    channel,
                    key,
                    velocity,
                    note_id,
                },
                PluginEvent::NoteOff {
                    channel,
                    key,
                    velocity,
                    note_id,
                    ..
                } => PluginEvent::NoteOff {
                    frame: rel,
                    channel,
                    key,
                    velocity,
                    note_id,
                },
                PluginEvent::NoteChoke {
                    channel,
                    key,
                    note_id,
                    ..
                } => PluginEvent::NoteChoke {
                    frame: rel,
                    channel,
                    key,
                    note_id,
                },
                PluginEvent::MidiCc {
                    channel, cc, value, ..
                } => PluginEvent::MidiCc {
                    frame: rel,
                    channel,
                    cc,
                    value,
                },
                PluginEvent::PitchBend { channel, value, .. } => PluginEvent::PitchBend {
                    frame: rel,
                    channel,
                    value,
                },
                PluginEvent::ParamChange { id, value, .. } => PluginEvent::ParamChange {
                    frame: rel,
                    id,
                    value,
                },
            };
            block_events.push(shifted);
            cursor += 1;
        }
        let in_slices: Vec<&[f32]> = match input {
            Some(sig) => (0..sig.channels).map(|c| &sig.row(c)[a..a + len]).collect(),
            None => Vec::new(),
        };
        let mut out_vecs: Vec<Vec<f32>> = (0..out_channels).map(|_| vec![0.0; len]).collect();
        let mut out_slices: Vec<&mut [f32]> = out_vecs.iter_mut().map(Vec::as_mut_slice).collect();
        let transport = TransportInfo {
            playing: true,
            sample_pos: a as i64,
            tempo: 120.0,
            ppq_pos: (a as f64 / rate as f64) * 2.0,
            ..TransportInfo::default()
        };
        plugin.process(&in_slices, &mut out_slices, len, &block_events, &transport)?;
        for (c, ch_out) in out_vecs.iter().enumerate() {
            output.row_mut(c)[a..a + len].copy_from_slice(ch_out);
        }
    }
    plugin.deactivate();
    let saved = plugin.save_state()?;
    Ok((output, saved))
}

pub(super) fn isolated(req: &Value) -> Result<Value> {
    let work = Path::new(text(req, "job"));
    let (_, path) = module(req)?;
    let expected = text(req, "binary_sha256");
    ensure!(sha(&path)? == expected, "plugin binary changed");
    let frames = num(&req["frames"]);
    let channels = num(&req["channels"]);
    let input = if channels > 0 {
        Some(store::read_npy(
            &work.join("input.npy"),
            channels,
            frames,
            [0, frames],
        )?)
    } else {
        None
    };
    let preset = work.join("preset");
    let initial = if preset.try_exists()? {
        Some(read_state(&preset)?)
    } else {
        None
    };
    let pcm = input.as_ref().map_or(&[][..], |s| s.data.as_slice());
    let (data, out_channels, state) =
        insert::process_with_events(req.clone(), pcm, initial.as_deref())?;
    ensure!(
        sha(&path)? == expected,
        "plugin binary changed during processing"
    );
    store::write_npy(
        &work.join("output.npy"),
        &Signal {
            channels: out_channels,
            frames,
            data,
        },
    )?;
    if let Some(bytes) = &state {
        fs::File::create_new(work.join("state.bin"))?.write_all(bytes)?;
    }
    Ok(json!({"state": state.is_some(), "channels": out_channels}))
}

pub fn process(j: &Job, n: &Value, source: &Path, input: Option<&Signal>) -> Result<Product> {
    let (format, path) = module(n)?;
    ensure!(
        sha(&path)? == text(n, "binary_sha256"),
        "plugin binary changed"
    );
    let state = if let Some(rel) = n["files"]["state"].as_str() {
        Some(read_state(&source.join(rel))?)
    } else {
        None
    };
    let changes = changes(n)?;
    let idx = index(n)?;
    let frames = input.map_or(j.frames, |s| s.frames);
    let in_channels = input.map_or(0, |s| s.channels);
    let extra_events = midi_events(&n["events"], frames)?;
    if let Some(binary) = j.request["plugin_worker"].as_str() {
        let dir = tempfile::tempdir_in(&j.work)?;
        let work = dir.path();
        if let Some(sig) = input {
            store::write_npy(&work.join("input.npy"), sig)?;
        }
        if let Some(bytes) = &state {
            fs::write(work.join("preset"), bytes)?;
        }
        let req = json!({
            "action": "plugin_insert",
            "job": work,
            "environment": j.environment,
            "op": "process",
            "path": path,
            "binary_sha256": n["binary_sha256"],
            "index": idx,
            "changes": changes,
            "events": n.get("events").cloned().unwrap_or(Value::Null),
            "channels": in_channels,
            "frames": frames,
            "rate": j.rate
        });
        let mut command = crate::helper(binary);
        command.arg("--philoop-render-worker-v1");
        let (timeout, memory) = worker::limits(&j.request)?;
        let result = worker::launch(command, work, req, timeout, memory)?;
        let out_channels = result["channels"]
            .as_u64()
            .map_or(in_channels.max(2), |c| c as usize);
        let signal = store::read_npy(&work.join("output.npy"), out_channels, frames, [0, frames])?;
        let state = if result["state"] == true {
            Some(read_state(&work.join("state.bin"))?)
        } else {
            None
        };
        return Ok(Product {
            signal,
            state,
            checkpoints: None,
        });
    }
    let (signal, state) = match format {
        PluginFormat::Clap => super::clap::render(
            &path,
            idx,
            input,
            frames,
            j.rate,
            changes,
            extra_events,
            state.as_deref(),
        )?,
        PluginFormat::Vst3 => render_vst3(
            &path,
            idx,
            input,
            frames,
            j.rate,
            &changes,
            &extra_events,
            state.as_deref(),
        )?,
    };
    ensure!(
        sha(&path)? == text(n, "binary_sha256"),
        "plugin binary changed during processing"
    );
    Ok(Product {
        signal,
        state,
        checkpoints: None,
    })
}
