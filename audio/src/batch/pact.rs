//! Offline Batch execution for deterministic PACT `.pact` instrument & effect nodes.
use super::*;
use crate::pact as runtime;
use audio::Signal;
use pact_spec::{
    abi::{RENDER_OFFLINE, RENDER_REALTIME},
    Event, PluginCategory, TrackInfo,
};
use store::Product;

pub(super) fn process(
    job: &Job,
    node: &Value,
    root: &Path,
    input: Option<&Signal>,
) -> Result<Product> {
    let rel = text(&node["files"], "bundle");
    let canon_root = root.canonicalize()?;
    let path = store::input(&canon_root, rel)?;
    let bundle = runtime::load_bundle(&path)?;

    let is_instrument = bundle.manifest.category == PluginCategory::Instrument;
    let in_ch = if is_instrument { 0u32 } else { 2u32 };
    let out_ch = 2u32;
    let frames = job.frames;
    let block_size = 128usize;

    let compiled = runtime::shared_engine()?.compile_bundle(&bundle)?;
    let mut inst = compiled.instantiate(
        job.rate as f64,
        block_size as u32,
        Some(in_ch),
        Some(out_ch),
    )?;
    runtime::apply_bundle_and_spec_state(
        &mut inst,
        &bundle,
        node.get("state"),
        node.get("params"),
    )?;
    // Like playback, it hears whether it renders offline and its track.
    inst.set_render_mode(match node["render_mode"].as_str() {
        Some("offline") => RENDER_OFFLINE,
        _ => RENDER_REALTIME,
    })?;
    if let Some(track) = node.get("track") {
        let track: TrackInfo =
            serde_json::from_value(track.clone()).context("invalid PACT track")?;
        inst.set_track_info(&track)?;
    }

    let mut events = runtime::parse_midi_events(&node["events"])?;
    // Merge any step automation parameter changes into the sorted event stream.
    for (k, curve) in fields(&node["automation"]) {
        let param_id = if let Some(p) = inst.manifest().param_by_key(k) {
            p.id
        } else {
            k.parse::<u32>()
                .with_context(|| format!("unknown PACT automation parameter {k:?}"))?
        };
        for (i, pt) in list(&curve["points"]).iter().enumerate() {
            let f = num(&pt[0]) as u64;
            let val = pt[1].as_f64().context("invalid PACT automation value")?;
            if i == 0 && f != 0 {
                events.push(runtime::TimelineEvent {
                    frame: 0,
                    event: Event::ParamChange {
                        frame: 0,
                        id: param_id,
                        value: val,
                    },
                });
            }
            events.push(runtime::TimelineEvent {
                frame: f,
                event: Event::ParamChange {
                    frame: 0,
                    id: param_id,
                    value: val,
                },
            });
        }
    }
    runtime::sort_timeline_events(&mut events);

    let mut out = Signal::new(2, frames)?;
    let mut zero_in = vec![0.0f32; block_size];
    let mut out_l = vec![0.0f32; block_size];
    let mut out_r = vec![0.0f32; block_size];
    let mut block_events = Vec::new();
    let mut ev_idx = 0usize;
    // The song's tempo map and meter where the plugin plays. A block ends
    // where the tempo changes, as it does in playback.
    let time = runtime::Tempo::read(node.get("tempo"), node.get("meter"))?;

    let mut start = 0usize;
    while start < frames {
        let (_, count) = time.run(start as u64, (frames - start).min(block_size));
        let transport = time.transport(start as u64, job.rate as f64, true, None);
        let end = (start + count) as u64;
        block_events.clear();
        while let Some(te) = events.get(ev_idx) {
            if te.frame >= end {
                break;
            }
            let local_frame = (te.frame - start as u64) as u32;
            let shifted = match te.event {
                Event::NoteOn {
                    channel,
                    key,
                    note_id,
                    velocity,
                    ..
                } => Event::NoteOn {
                    frame: local_frame,
                    channel,
                    key,
                    note_id,
                    velocity,
                },
                Event::NoteOff {
                    channel,
                    key,
                    note_id,
                    velocity,
                    ..
                } => Event::NoteOff {
                    frame: local_frame,
                    channel,
                    key,
                    note_id,
                    velocity,
                },
                Event::NoteChoke {
                    channel,
                    key,
                    note_id,
                    ..
                } => Event::NoteChoke {
                    frame: local_frame,
                    channel,
                    key,
                    note_id,
                },
                Event::ParamChange { id, value, .. } => Event::ParamChange {
                    frame: local_frame,
                    id,
                    value,
                },
                Event::MidiCc {
                    channel, cc, value, ..
                } => Event::MidiCc {
                    frame: local_frame,
                    channel,
                    cc,
                    value,
                },
                Event::PitchBend { channel, value, .. } => Event::PitchBend {
                    frame: local_frame,
                    channel,
                    value,
                },
                Event::NoteExpression {
                    channel,
                    expression,
                    note_id,
                    value,
                    ..
                } => Event::NoteExpression {
                    frame: local_frame,
                    channel,
                    expression,
                    note_id,
                    value,
                },
            };
            block_events.push(shifted);
            ev_idx += 1;
        }

        if is_instrument {
            inst.process(
                &[],
                &mut [&mut out_l[..count], &mut out_r[..count]],
                count,
                &block_events,
                &transport,
            )?;
        } else {
            let (in_l, in_r): (&[f32], &[f32]) = match input {
                Some(sig) if sig.channels >= 2 => (
                    &sig.row(0)[start..start + count],
                    &sig.row(1)[start..start + count],
                ),
                Some(sig) if sig.channels == 1 => (
                    &sig.row(0)[start..start + count],
                    &sig.row(0)[start..start + count],
                ),
                _ => {
                    zero_in[..count].fill(0.0);
                    (&zero_in[..count], &zero_in[..count])
                }
            };
            inst.process(
                &[in_l, in_r],
                &mut [&mut out_l[..count], &mut out_r[..count]],
                count,
                &block_events,
                &transport,
            )?;
        }

        out.row_mut(0)[start..start + count].copy_from_slice(&out_l[..count]);
        out.row_mut(1)[start..start + count].copy_from_slice(&out_r[..count]);
        start += count;
    }

    Ok(Product {
        signal: out,
        state: None,
        checkpoints: None,
    })
}
