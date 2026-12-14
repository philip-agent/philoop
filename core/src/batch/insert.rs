//! Buffer bridge for Python's direct plugin API.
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

fn handle(mut req: Value, pcm: &[f32], state: Option<&[u8]>, callback: Callback) -> Result<()> {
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
        bail!("VST3 needs Windows x64 and native/build_vst3.py")
    } else {
        clap::render(path, index, &input, rate, changes, state)?
    };
    out.check()?;
    let pcm: &[u8] = bytemuck::cast_slice(&out.data);
    ensure!(
        callback(4, pcm.as_ptr(), pcm.len()) == 0,
        "audio transfer failed"
    );
    if let Some(bytes) = saved {
        ensure!(
            callback(6, bytes.as_ptr(), bytes.len()) == 0,
            "state transfer failed"
        );
    }
    Ok(())
}

/// Synchronous calls from a trusted worker. Emit 4 for planar float32 audio,
/// 6 for state bytes, and 1 for errors. No memory is retained from the caller.
///
/// # Safety
/// The caller must supply valid readable buffers for the indicated lengths
/// throughout this call. Audio length is in f32 elements. Callbacks may only
/// read the returned bytes during the callback, and may never unwind.
#[no_mangle]
pub unsafe extern "C" fn airlathe_plugin_v1(
    request: *const u8,
    len: usize,
    audio: *const f32,
    samples: usize,
    state: *const u8,
    size: usize,
    callback: Callback,
) -> i32 {
    let result = std::panic::catch_unwind(|| -> Result<()> {
        ensure!(
            !request.is_null() && len <= isize::MAX as usize,
            "invalid plugin request"
        );
        let req = decode(unsafe { std::slice::from_raw_parts(request, len) }, true)?;
        let pcm = if samples == 0 {
            &[][..]
        } else {
            ensure!(
                crate::span(audio, samples).is_some(),
                "invalid audio buffer"
            );
            unsafe { std::slice::from_raw_parts(audio, samples) }
        };
        ensure!(
            size <= MAX_STATE && (!state.is_null() || size == 0),
            "invalid or oversized plugin state"
        );
        let state = (!state.is_null()).then(|| unsafe { std::slice::from_raw_parts(state, size) });
        handle(req, pcm, state, callback)
    });
    let message = match result {
        Ok(Ok(())) => return 0,
        Ok(Err(error)) => format!("{error:#}"),
        Err(_) => "internal plugin error".to_owned(),
    };
    callback(1, message.as_ptr(), message.len());
    1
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
