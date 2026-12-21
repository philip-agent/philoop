//! Direct processing for trusted native modules.
//! PCM and component state never pass through JSON or the filesystem.
use super::*;
use crate::batch::clap;
use crate::plugin::PluginFormat;

fn ordered(changes: Value, frames: usize, vst3: bool) -> Result<Vec<Change>> {
    let mut points: Vec<Change> = serde_json::from_value(changes)?;
    for &(frame, id, value) in &points {
        ensure!(frame < frames, "invalid plugin event frame {frame}");
        ensure!(
            value.is_finite() && (!vst3 || (0.0..=1.0).contains(&value)),
            "invalid plugin parameter {id}"
        );
    }
    if vst3 {
        // One normalized step per parameter and frame; last occurrence wins ties.
        let mut steps = BTreeMap::new();
        for (frame, id, value) in points {
            steps.insert((frame, id), value);
        }
        Ok(steps.into_iter().map(|((at, id), v)| (at, id, v)).collect())
    } else {
        // CLAP receives all events, retaining the caller's order within ties.
        points.sort_by_key(|c| c.0);
        Ok(points)
    }
}

pub fn process(
    req: Value,
    pcm: &[f32],
    state: Option<&[u8]>,
) -> Result<(Vec<f32>, Option<Vec<u8>>)> {
    let (data, _, saved) = process_with_events(req, pcm, state)?;
    Ok((data, saved))
}

pub(super) fn process_with_events(
    mut req: Value,
    pcm: &[f32],
    state: Option<&[u8]>,
) -> Result<(Vec<f32>, usize, Option<Vec<u8>>)> {
    ensure!(req["op"] == "process", "unknown plugin operation");
    let channels = num(&req["channels"]);
    let frames = num(&req["frames"]);
    ensure!(frames > 0, "invalid plugin frame count");
    let rate = num(&req["rate"]);
    ensure!(rate > 0, "invalid sample rate");
    let input = if channels > 0 {
        ensure!(
            channels.checked_mul(frames) == Some(pcm.len()),
            "invalid plugin input dimensions"
        );
        Some(Signal {
            channels,
            frames,
            data: pcm.to_vec(),
        })
    } else {
        ensure!(
            pcm.is_empty(),
            "unexpected PCM input for 0-channel instrument"
        );
        None
    };
    let param_changes = req["changes"].take();
    let raw_events = req["events"].take();
    let (format, path) = module(&req)?;
    let idx = index(&req)?;
    let vst3 = format == PluginFormat::Vst3;
    let changes = ordered(param_changes, frames, vst3)?;
    let extra_events = midi_events(&raw_events, frames)?;
    let time = crate::pact::Tempo::read(req.get("tempo"), req.get("meter"))?;
    let (out, saved) = match format {
        PluginFormat::Vst3 => render_vst3(
            &path,
            idx,
            input.as_ref(),
            frames,
            rate,
            &changes,
            &extra_events,
            state,
            time,
        )?,
        PluginFormat::Clap => clap::render(
            &path,
            idx,
            input.as_ref(),
            frames,
            rate,
            changes,
            extra_events,
            state,
            time,
        )?,
    };
    out.check()?;
    Ok((out.data, out.channels, saved))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_events_respect_format_and_tie_order() -> Result<()> {
        let events = json!([
            [512, 9, 0.25],
            [1, 7, 1],
            [0, 0, 0],
            [511, 9, 0.5],
            [512, 9, 0.75],
            [512, 8, 0.25]
        ]);
        assert_eq!(
            ordered(events.clone(), 513, true)?,
            [
                (0, 0, 0.),
                (1, 7, 1.),
                (511, 9, 0.5),
                (512, 8, 0.25),
                (512, 9, 0.75)
            ]
        );
        assert_eq!(
            &ordered(events, 513, false)?[3..],
            [(512, 9, 0.25), (512, 9, 0.75), (512, 8, 0.25)]
        );
        for invalid in [
            json!([-1, 0, 0]),
            json!([513, 0, 0]),
            json!([1, -1, 0]),
            json!([1, 4294967296u64, 0]),
            json!([0, 0, -0.1]),
            json!([0, 0, 1.01]),
            json!([0, 0, null]),
        ] {
            assert!(ordered(json!([invalid]), 513, true).is_err(), "{invalid}");
        }
        Ok(())
    }
}
