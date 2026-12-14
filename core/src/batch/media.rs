//! File and NumPy adapters. No file operation runs on a device thread.
use super::*;
use std::io::BufWriter;

pub(super) fn dispatch(request: &Value) -> Result<Value> {
    let path = Path::new(text(request, "path"));
    match text(request, "op") {
        "analyze" => analyze(path),
        "compare" => compare(path, Path::new(text(request, "right"))),
        "wav_info" => Ok(audio::Wave::open(path)?.info()),
        "convert_hound_24_in_32" => {
            crate::convert_hound_24_in_32(path, Path::new(text(request, "destination")))?;
            Ok(json!(true))
        }
        "midi_read" | "midi_write" => {
            let rate = request["rate"]
                .as_u64()
                .filter(|&r| r > 0)
                .context("rate must be a positive integer")?;
            if request["op"] == "midi_read" {
                midi::read(&fs::read(path)?, rate)
            } else {
                let bytes = midi::encode(
                    request["events"]
                        .as_array()
                        .context("expected MIDI events")?,
                    rate,
                )?;
                fs::write(path, bytes)?;
                Ok(json!(true))
            }
        }
        _ => bail!("unknown media operation"),
    }
}

/// Measure an entire WAV using bounded buffers and the Batch level definitions.
pub fn analyze(path: &Path) -> Result<Value> {
    let mut wav = audio::Wave::open(path)?;
    let mut levels = audio::Levels::new(wav.channels);
    wav.stream(0, wav.frames, |samples| {
        levels.interleaved(samples);
        Ok(())
    })?;
    Ok(levels.finish(wav.rate, wav.frames))
}

#[derive(Default)]
struct Difference {
    peak: f64,
    energy: f64,
    samples: usize,
}

impl Difference {
    fn push<T: Copy + Into<f64>>(&mut self, left: &[T], right: &[T]) {
        self.samples += left.len();
        for (&a, &b) in left.iter().zip(right) {
            let d = a.into() - b.into();
            self.peak = self.peak.max(d.abs());
            self.energy += d * d;
        }
    }
    fn finish(self) -> Value {
        json!({"equal":self.peak==0.,"peak_error":self.peak,"rms_error":(self.energy/self.samples as f64).sqrt()})
    }
}

/// Perform a sample-aligned null test without resampling or changing layouts.
pub fn compare(left: &Path, right: &Path) -> Result<Value> {
    let mut a = audio::Wave::open(left)?;
    let mut b = audio::Wave::open(right)?;
    ensure!(a.rate == b.rate, "sample rates differ");
    ensure!(
        a.channels == b.channels && a.frames == b.frames,
        "layout or duration differs"
    );
    let mut diff = Difference::default();
    let mut offset = 0;
    a.stream(0, a.frames, |samples| {
        let end = offset + samples.len() / b.channels;
        diff.push(samples, &b.read(offset, end)?);
        offset = end;
        Ok(())
    })?;
    Ok(diff.finish())
}

fn measure<T: bytemuck::Pod + Into<f64>>(
    request: &Value,
    left: &[u8],
    right: &[u8],
) -> Result<Value> {
    let samples = |bytes| -> Result<&[T]> {
        let data = bytemuck::try_cast_slice::<u8, T>(bytes)
            .map_err(|_| anyhow::anyhow!("invalid audio buffer"))?;
        ensure!(
            data.iter().all(|&x| x.into().is_finite()),
            "audio contains nonfinite samples"
        );
        Ok(data)
    };
    let left = samples(left)?;
    let channels = num(&request["channels"]);
    ensure!(
        channels > 0 && !left.is_empty() && left.len().is_multiple_of(channels),
        "invalid audio layout"
    );
    if request["op"] == "compare" {
        let right = samples(right)?;
        ensure!(left.len() == right.len(), "layout or duration differs");
        let mut diff = Difference::default();
        diff.push(left, right);
        Ok(diff.finish())
    } else {
        Ok(audio::Levels::planar(left, channels).measure(left.len() / channels))
    }
}

fn read_wav(path: &Path, request: &Value, send: impl Fn(u32, &[u8]) -> Result<()>) -> Result<()> {
    let mut wav = audio::Wave::open(path)?;
    let mut info = wav.info();
    let start = request["start"]
        .as_u64()
        .context("expected integer WAV range")?;
    let frames = info["frames"].as_u64().unwrap();
    let stop = if request["stop"].is_null() {
        frames
    } else {
        request["stop"]
            .as_u64()
            .context("expected integer WAV range")?
    };
    ensure!(
        start < stop && stop <= frames,
        "expected an integer WAV range 0 <= start < stop <= frames"
    );
    info["frames"] = json!(stop - start);
    send(0, &serde_json::to_vec(&info)?)?;
    wav.stream(start as usize, stop as usize, |samples| {
        send(4, bytemuck::cast_slice(samples))
    })
}

// The scripting API atomically replaces an existing WAV. Keep its exact RIFF
// header (including the float fact chunk) for archived v1 project inputs.
fn write_wav(path: &Path, request: &Value, bytes: &[u8]) -> Result<()> {
    let channels = u16::try_from(num(&request["channels"]))?;
    let frames = u32::try_from(num(&request["frames"]))?;
    let rate = u32::try_from(num(&request["rate"]))?;
    ensure!(channels > 0 && frames > 0 && rate > 0, "invalid WAV layout");
    let pcm = request["pcm16"].as_bool().context("expected pcm16 flag")?;
    let (tag, width, overhead) = if pcm {
        (1u16, 2u16, 36)
    } else {
        (3u16, 4u16, 48)
    };
    let align = channels.checked_mul(width).context("WAV too large")?;
    let speed = rate.checked_mul(align.into()).context("WAV too large")?;
    let size = frames.checked_mul(align.into()).context("WAV too large")?;
    let riff = size.checked_add(overhead).context("WAV too large")?;
    let input_size = if pcm {
        u64::from(size) * 4
    } else {
        u64::from(size)
    };
    ensure!(bytes.len() as u64 == input_size, "WAV input size mismatch");
    let parent = path.parent().context("expected WAV filename")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut out = BufWriter::new(&mut tmp);
    out.write_all(b"RIFF")?;
    out.write_all(&riff.to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&tag.to_le_bytes())?;
    out.write_all(&channels.to_le_bytes())?;
    out.write_all(&rate.to_le_bytes())?;
    out.write_all(&speed.to_le_bytes())?;
    out.write_all(&align.to_le_bytes())?;
    out.write_all(&(width * 8).to_le_bytes())?;
    if !pcm {
        out.write_all(b"fact")?;
        out.write_all(&4u32.to_le_bytes())?;
        out.write_all(&frames.to_le_bytes())?;
    }
    out.write_all(b"data")?;
    out.write_all(&size.to_le_bytes())?;
    if pcm {
        for &sample in bytes.as_chunks::<8>().0 {
            let x = f64::from_le_bytes(sample);
            ensure!(x.is_finite(), "audio contains nonfinite samples");
            let quantized = (x * 32768.).round_ties_even() as i16;
            out.write_all(&quantized.to_le_bytes())?;
        }
    } else {
        ensure!(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .all(|&x| f32::from_le_bytes(x).is_finite()),
            "audio contains nonfinite samples"
        );
        out.write_all(bytes)?;
    }
    out.flush()?;
    drop(out);
    tmp.persist(path)?;
    Ok(())
}

/// Read a wave in bounded blocks (event 0 gives the shape, 4 gives interleaved
/// f32 samples) or write one from an interleaved little-endian f32 array
/// (f64 for PCM16). Analyze and compare take one or two native-endian
/// planar arrays of floats (32 or 64 bits) and return JSON via event 0.
/// Events 1 and 3 report errors.
///
/// # Safety
/// All input ranges must remain readable and immutable for the entire call.
/// The callback can read each event only until it returns and must not unwind.
#[no_mangle]
pub unsafe extern "C" fn airlathe_media_v1(
    ptr: *const u8,
    len: usize,
    data: *const u8,
    size: usize,
    other: *const u8,
    other_size: usize,
    callback: Callback,
) -> i32 {
    if ptr.is_null()
        || len > isize::MAX as usize
        || size > isize::MAX as usize
        || (size > 0 && data.is_null())
        || other_size > isize::MAX as usize
        || (other_size > 0 && other.is_null())
    {
        return -1;
    }
    let send = |event, bytes: &[u8]| callback(event, bytes.as_ptr(), bytes.len());
    let result = std::panic::catch_unwind(|| -> Result<()> {
        let request: Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(ptr, len) })?;
        let path = Path::new(text(&request, "path"));
        match text(&request, "op") {
            "read" => read_wav(path, &request, |event, bytes| {
                ensure!(send(event, bytes) == 0, "WAV receiver failed");
                Ok(())
            }),
            "write" if size > 0 => write_wav(path, &request, unsafe {
                std::slice::from_raw_parts(data, size)
            }),
            "analyze" | "compare" if size > 0 => {
                let left = unsafe { std::slice::from_raw_parts(data, size) };
                let right = if other_size == 0 {
                    &[][..]
                } else {
                    unsafe { std::slice::from_raw_parts(other, other_size) }
                };
                let value = match num(&request["bits"]) {
                    32 => measure::<f32>(&request, left, right)?,
                    64 => measure::<f64>(&request, left, right)?,
                    _ => bail!("invalid input precision"),
                };
                ensure!(
                    send(0, &serde_json::to_vec(&value)?) == 0,
                    "measurement receiver failed"
                );
                Ok(())
            }
            _ => bail!("invalid media request"),
        }
    });
    match result {
        Ok(Ok(())) => 0,
        Ok(Err(err)) => {
            let missing = err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            send(if missing { 3 } else { 1 }, format!("{err:#}").as_bytes());
            1
        }
        Err(_) => {
            send(1, b"internal media error");
            1
        }
    }
}

mod midi {
    use super::*;

    // Slice a chunk only after checking its declared length against the file.
    fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
        data.split_off(..size)
            .context("truncated MIDI file or track")
    }

    fn byte(data: &mut &[u8]) -> Result<u8> {
        Ok(take(data, 1)?[0])
    }

    fn chunk<'a>(data: &mut &'a [u8]) -> Result<(&'a [u8], &'a [u8])> {
        let tag = take(data, 4)?;
        let size = u32::from_be_bytes(take(data, 4)?.try_into()?) as usize;
        Ok((tag, take(data, size)?))
    }

    fn number(data: &mut &[u8]) -> Result<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let part = byte(data)?;
            value = (value << 7) | u32::from(part & 127);
            if part < 128 {
                return Ok(value);
            }
        }
        bail!("MIDI variable-length quantity exceeds four bytes")
    }

    fn message_size(status: u8) -> Result<usize> {
        ensure!(
            (0x80..=0xef).contains(&status),
            "expected MIDI channel status 0x80..0xEF"
        );
        Ok(if (0xc0..=0xdf).contains(&status) {
            2
        } else {
            3
        })
    }

    enum Event {
        Tempo(u32),
        Channel([u8; 3]),
    }

    fn track(mut data: &[u8], index: u16, timeline: &mut Vec<(u64, u16, Event)>) -> Result<()> {
        let mut tick = 0u64;
        let mut status = 0;
        while !data.is_empty() {
            // A 32-bit track size bounds the sum of all 28-bit delta times.
            tick += u64::from(number(&mut data)?);
            let first = byte(&mut data)?;
            if first >= 0xf0 {
                status = 0;
                ensure!(
                    matches!(first, 0xf0 | 0xf7 | 0xff),
                    "unsupported MIDI system status {first:#x}"
                );
                let kind = if first == 0xff {
                    Some(byte(&mut data)?)
                } else {
                    None
                };
                let size = number(&mut data)? as usize;
                let payload = take(&mut data, size)?;
                if kind == Some(0x2f) {
                    ensure!(
                        payload.is_empty() && data.is_empty(),
                        "invalid MIDI end-of-track"
                    );
                    return Ok(());
                }
                if kind == Some(0x51) {
                    ensure!(size == 3, "invalid MIDI tempo");
                    let tempo = u32::from_be_bytes([0, payload[0], payload[1], payload[2]]);
                    ensure!(tempo > 0, "invalid MIDI tempo");
                    timeline.push((tick, index, Event::Tempo(tempo)));
                }
                continue;
            }
            let a = if first >= 128 {
                status = first;
                byte(&mut data)?
            } else {
                ensure!(status != 0, "MIDI data without running status");
                first
            };
            let b = if message_size(status)? == 3 {
                byte(&mut data)?
            } else {
                0
            };
            ensure!(a < 128 && b < 128, "MIDI data bytes must be 7-bit");
            timeline.push((tick, index, Event::Channel([status, a, b])));
        }
        bail!("missing MIDI end-of-track")
    }

    pub(super) fn read(mut data: &[u8], rate: u64) -> Result<Value> {
        let (tag, header) = chunk(&mut data)?;
        ensure!(tag == b"MThd" && header.len() >= 6, "invalid MIDI header");
        let format = u16::from_be_bytes(header[..2].try_into()?);
        let count = u16::from_be_bytes(header[2..4].try_into()?);
        let division = u16::from_be_bytes(header[4..6].try_into()?);
        ensure!(
            matches!((format, count), (0, 1) | (1, 1..)),
            "expected MIDI format 0 (one track) or 1"
        );
        let smpte = division & 0x8000 != 0;
        let (mut scale, divisor) = if smpte {
            let fps = 256 - u128::from(header[4]);
            let ticks = u128::from(header[5]);
            ensure!(
                matches!(fps, 24 | 25 | 29 | 30) && ticks > 0,
                "invalid MIDI SMPTE division"
            );
            if fps == 29 {
                (1001, 30000 * ticks)
            } else {
                (1, fps * ticks)
            }
        } else {
            ensure!(division > 0, "invalid MIDI division");
            (500000, u128::from(division) * 1_000_000)
        };
        let mut timeline = Vec::new();
        for index in 0..count {
            loop {
                let (tag, part) = chunk(&mut data)?;
                if tag == b"MTrk" {
                    track(part, index, &mut timeline)?;
                    break;
                }
            }
        }
        // Stable sort preserves track and message order at ties. Round only
        // absolute frame positions, after integrating every tempo change.
        timeline.sort_by_key(|event| event.0);
        let mut elapsed = 0u128;
        let mut last = 0;
        let mut output = Vec::new();
        for (tick, index, event) in timeline {
            elapsed += u128::from(tick - last) * scale;
            last = tick;
            match event {
                Event::Tempo(tempo) if !smpte => scale = u128::from(tempo),
                Event::Tempo(_) => {}
                Event::Channel(message) => {
                    let frame = elapsed
                        .checked_mul(u128::from(rate))
                        .and_then(|n| n.checked_add(divisor / 2))
                        .context("MIDI timeline too long")?
                        / divisor;
                    output.push(json!({"frame":frame,"track":index,"midi":&message[..message_size(message[0])?]}));
                }
            }
        }
        Ok(Value::Array(output))
    }

    fn delta(out: &mut Vec<u8>, mut value: u128) -> Result<()> {
        ensure!(
            value <= 0x0fff_ffff,
            "gap between MIDI events exceeds 28-bit delta limit"
        );
        let start = out.len();
        out.push((value & 127) as u8);
        while value >= 128 {
            value >>= 7;
            out.push(128 | (value & 127) as u8);
        }
        out[start..].reverse();
        Ok(())
    }

    pub(super) fn encode(events: &[Value], rate: u64) -> Result<Vec<u8>> {
        let rate = u128::from(rate);
        let division = (rate / 2).clamp(1, 32767) as u16;
        let timebase = u128::from(division) * 1_000_000;
        let tempo = timebase / rate;
        ensure!(tempo > 0, "rate exceeds MIDI export resolution");
        let mut tracks = BTreeMap::<u16, Vec<(u128, Vec<u8>)>>::new();
        for event in events {
            let frame = event["frame"].as_u64().context("expected frame >= 0")?;
            let index = event["track"]
                .as_u64()
                .filter(|&track| track < 65535)
                .context("expected track in 0..65534")? as u16;
            let message: Vec<u8> = serde_json::from_value(event["midi"].clone())
                .context("invalid MIDI channel message")?;
            ensure!(
                !message.is_empty()
                    && message.len() == message_size(message[0])?
                    && message[1..].iter().all(|&v| v < 128),
                "invalid MIDI channel message"
            );
            let tick = (u128::from(frame) * timebase + rate * tempo / 2) / (rate * tempo);
            tracks.entry(index).or_default().push((tick, message));
        }
        let count = tracks.last_key_value().map_or(1, |(&index, _)| index + 1);
        let mut output = b"MThd\0\0\0\x06".to_vec();
        output.extend_from_slice(&u16::from(count > 1).to_be_bytes());
        output.extend_from_slice(&count.to_be_bytes());
        output.extend_from_slice(&division.to_be_bytes());
        for index in 0..count {
            output.extend_from_slice(b"MTrk");
            let offset = output.len();
            output.extend_from_slice(&[0; 4]);
            if index == 0 {
                output.extend_from_slice(&[0, 0xff, 0x51, 3]);
                output.extend_from_slice(&(tempo as u32).to_be_bytes()[1..]);
            }
            if let Some(events) = tracks.get_mut(&index) {
                events.sort_by_key(|event| event.0);
                let mut last = 0;
                for (tick, message) in events {
                    delta(&mut output, *tick - last)?;
                    output.extend_from_slice(message);
                    last = *tick;
                }
            }
            output.extend_from_slice(&[0, 0xff, 0x2f, 0]);
            let size = u32::try_from(output.len() - offset - 4)?;
            output[offset..offset + 4].copy_from_slice(&size.to_be_bytes());
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_saturates_and_rounds_ties_to_even_before_replacing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nested").join("audio.wav");
        let settings = json!({"channels":1,"frames":6,"rate":48000,"pcm16":true});
        let input = [
            -1.5,
            -1.5 / 32768.,
            -0.5 / 32768.,
            0.5 / 32768.,
            1.5 / 32768.,
            1.5,
        ];
        let mut bytes = input
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect::<Vec<_>>();
        write_wav(&path, &settings, &bytes)?;
        let previous = fs::read(&path)?;
        assert_eq!(
            &previous[44..],
            &[0, 128, 254, 255, 0, 0, 0, 0, 2, 0, 255, 127]
        );
        bytes[40..].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(write_wav(&path, &settings, &bytes).is_err());
        assert_eq!(fs::read(path)?, previous);
        Ok(())
    }

    #[test]
    fn streamed_waves_match_batch_across_block_boundaries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = dir.path().join("a.wav");
        let b = dir.path().join("b.wav");
        let frames = 131073;
        let mut signal = audio::Signal::new(2, frames)?;
        signal.row_mut(0).fill(0.5);
        signal.row_mut(1).fill(-0.75);
        signal.row_mut(0)[frames - 1] = 1.25;
        audio::write_wave(&a, 44100, &signal)?;
        let mut bytes: Vec<_> = (0..frames)
            .flat_map(|i| [signal.row(0)[i], signal.row(1)[i]])
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut settings = json!({"channels":2, "frames":frames, "rate":44100, "pcm16":false});
        write_wav(&b, &settings, &bytes)?;
        let header = fs::read(&b)?;
        assert_eq!(&header[36..44], b"fact\x04\0\0\0");
        assert_eq!(&header[44..48], &(frames as u32).to_le_bytes());
        assert_eq!(analyze(&b)?, signal.stats(44100));
        assert_eq!(
            compare(&a, &b)?,
            json!({"equal":true,"peak_error":0.0,"rms_error":0.0})
        );
        bytes[8 * frames - 4..].copy_from_slice(&0.25f32.to_le_bytes());
        write_wav(&b, &settings, &bytes)?;
        let diff = compare(&a, &b)?;
        assert_eq!(diff["equal"], false);
        assert_eq!(diff["peak_error"], 1.);
        assert_eq!(diff["rms_error"], (1. / (2 * frames) as f64).sqrt());
        settings["rate"] = json!(48000);
        write_wav(&b, &settings, &bytes)?;
        assert!(compare(&a, &b).is_err());
        settings = json!({"channels":1, "frames":frames*2, "rate":44100, "pcm16":false});
        write_wav(&b, &settings, &bytes)?;
        assert!(compare(&a, &b).is_err());
        Ok(())
    }

    fn smf(division: u16, tracks: &[&[u8]]) -> Vec<u8> {
        let mut data = b"MThd\0\0\0\x06".to_vec();
        data.extend(u16::from(tracks.len() > 1).to_be_bytes());
        data.extend((tracks.len() as u16).to_be_bytes());
        data.extend(division.to_be_bytes());
        for track in tracks {
            data.extend(b"MTrk");
            data.extend((track.len() as u32 + 4).to_be_bytes());
            data.extend_from_slice(track);
            data.extend([0, 0xff, 0x2f, 0]);
        }
        data
    }

    #[test]
    fn tempo_changes_running_status_and_track_order() -> Result<()> {
        let file = smf(
            480,
            &[
                // 120 to 60 BPM at tick 480.
                &[0x83, 0x60, 0xff, 0x51, 3, 0x0f, 0x42, 0x40],
                &[
                    0, 0xc1, 4, 0, 5, 0, 0x91, 60, 100, 0x83, 0x60, 60, 0, 0x83, 0x60, 0xd1, 50,
                ],
                &[
                    0, 0xf0, 2, 1, 0xf7, 0x83, 0x60, 0xe2, 0, 64, 0x81, 0x70, 0xb2, 1, 127,
                ],
            ],
        );
        assert_eq!(
            midi::read(&file, 48000)?,
            json!([
                {"frame":0, "track":1, "midi":[0xc1, 4]},
                {"frame":0, "track":1, "midi":[0xc1, 5]},
                {"frame":0, "track":1, "midi":[0x91, 60, 100]},
                {"frame":24000, "track":1, "midi":[0x91, 60, 0]},
                {"frame":24000, "track":2, "midi":[0xe2, 0, 64]},
                {"frame":48000, "track":2, "midi":[0xb2, 1, 127]},
                {"frame":72000, "track":1, "midi":[0xd1, 50]},
            ])
        );
        Ok(())
    }

    #[test]
    fn round_absolute_midi_time_and_ignore_tempo_for_drop_frame() -> Result<()> {
        let mut track = vec![0, 0x90, 64, 16];
        track.extend([1, 64, 16].repeat(480));
        let events = midi::read(&smf(480, &[&track]), 44100)?;
        assert_eq!(events[8]["frame"], 368);
        assert_eq!(events[480]["frame"], 22050);
        let drop_frame = smf(
            0xe308,
            &[&[0, 0xff, 0x51, 3, 1, 2, 3, 0x81, 0x70, 0x80, 69, 127]],
        );
        assert_eq!(midi::read(&drop_frame, 48000)?[0]["frame"], 48048);
        Ok(())
    }

    #[test]
    fn roundtrip_sparse_tracks_at_multiple_rates() -> Result<()> {
        let mut events = [0, 1, 2, 127, 128, 16384, 16385, 200000001]
            .map(|frame| json!({"frame":frame, "track":3, "midi":[0xa5, 59, 32]}));
        let expected = json!(events);
        events.reverse();
        for rate in [44100, 48000, 88200, 96000, 192000] {
            assert_eq!(midi::read(&midi::encode(&events, rate)?, rate)?, expected);
        }
        assert_eq!(midi::read(&midi::encode(&[], 44100)?, 44100)?, json!([]));
        Ok(())
    }

    #[test]
    fn reject_corrupt_midi() {
        let good = smf(480, &[&[0, 0x90, 60, 64]]);
        let mut unsupported = good.clone();
        unsupported[9] = 2;
        for file in [
            good[..good.len() - 1].to_vec(),
            b"garbage".to_vec(),
            unsupported,
            smf(0, &[&[]]),
            smf(480, &[&[0, 60, 64]]),
            smf(480, &[&[0, 0x90, 255, 64]]),
            smf(480, &[&[0, 0x90, 64, 1, 0, 0xff, 1, 0, 1, 64, 2]]),
            smf(480, &[&[0x81, 0x80, 0x80, 0x80, 0, 0x90, 64, 1]]),
            smf(480, &[&[0, 0xff, 0x51, 3, 0, 0, 0]]),
        ] {
            assert!(midi::read(&file, 48000).is_err(), "{file:?}");
        }
    }

    #[test]
    fn reject_invalid_channel_events() {
        for (frame, track, message) in [
            (-1, 0, vec![0x90, 1, 2]),
            (1 << 28, 0, vec![0x90, 1, 2]),
            (0, 65535, vec![0x90, 1, 2]),
            (0, 0, vec![]),
            (0, 0, vec![0x90, 50]),
            (0, 0, vec![0x90, 50, 128]),
            (0, 0, vec![0xf1, 1]),
        ] {
            let event = json!({"frame":frame, "track":track, "midi":message});
            assert!(midi::encode(&[event], 48000).is_err());
        }
    }
}
