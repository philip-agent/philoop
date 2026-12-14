//! Direct processing for trusted native modules.
//! PCM and component state never pass through JSON or the filesystem.
use super::*;
use crate::batch::clap;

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
        // The adapter gets one normalized step per parameter and frame.
        // Keep the last occurrence when two edits target the same step.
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
    mut req: Value,
    pcm: &[f32],
    state: Option<&[u8]>,
) -> Result<(Vec<f32>, Option<Vec<u8>>)> {
    ensure!(req["op"] == "process", "unknown plugin operation");
    let channels = num(&req["channels"]);
    let frames = num(&req["frames"]);
    ensure!(channels > 0 && frames > 0, "invalid plugin dimensions");
    let rate = num(&req["rate"]);
    ensure!(
        channels.checked_mul(frames) == Some(pcm.len()),
        "invalid plugin input dimensions"
    );
    let input = Signal {
        channels,
        frames,
        data: pcm.to_vec(),
    };
    ensure!(rate > 0, "invalid sample rate");
    let events = req["changes"].take();
    let path = module(&req)?;
    let index = index(&req)?;
    let vst3 = path.extension().unwrap().eq_ignore_ascii_case("vst3");
    let changes = ordered(events, frames, vst3)?;
    let (out, saved) = if vst3 {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            let adapter = Adapter::new(&req, &req["environment"])?;
            adapter.render(path, index, &input, rate, &changes, state)?
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
        bail!("VST3 needs Windows x64 and the native VST3 adapter")
    } else {
        clap::render(path, index, &input, rate, changes, state)?
    };
    out.check()?;
    Ok((out.data, saved))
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
