use super::*;
use audio::{Signal, Wave};

// Exercise the sampler through the same planner as a pinned audition.
fn sample(path: &Path, params: Value, rate: usize, [start, stop]: Span) -> Result<(Span, Signal)> {
    let work = tempfile::tempdir()?;
    let filename = path.file_name().unwrap().to_str().unwrap();
    let node = json!({"op":"sample", "params":params, "files":{"audio":filename}});
    let request = json!({
        "action":"pinned", "hashes":{}, "pinned":{}, "environment":{},
        "job":work.path(), "destination":work.path(), "root":path.parent(),
        "start":start, "stop":stop,
        "project":{"version":1, "rate":rate, "frames":stop, "output":"x", "nodes":{"x":node}}
    });
    let result = native(request)?;
    let row = &result["plan"]["nodes"]["x"];
    let frames = stop - start;
    let data = store::read_npy(
        &work.path().join("0.npy"),
        num(&row["channels"]),
        frames,
        [0, frames],
    )?;
    Ok((serde_json::from_value(row["source_span"].clone())?, data))
}

fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut file = b"RIFF....WAVE".to_vec();
    for &(id, data) in chunks {
        file.extend(id);
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(data);
        if data.len() % 2 != 0 {
            file.push(0);
        }
    }
    let size = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&size.to_le_bytes());
    file
}

fn format(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
    let align = channels * (bits / 8);
    let mut bytes = tag.to_le_bytes().to_vec();
    bytes.extend(channels.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * u32::from(align)).to_le_bytes());
    bytes.extend(align.to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    bytes
}

#[test]
fn half_open_stereo_window_for_each_wave_encoding() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("stereo.wav");
    for (tag, bits) in [(1, 8), (1, 16), (1, 24), (1, 32), (3, 32), (3, 64)] {
        let mut data = Vec::new();
        for value in [-0.5_f32, 0.25, -0.25, 0., 0.5, -0.75] {
            match (tag, bits) {
                (3, 32) => data.extend(value.to_le_bytes()),
                (3, 64) => data.extend(f64::from(value).to_le_bytes()),
                (1, 8) => data.push((128. + value * 128.) as u8),
                _ => {
                    let pcm = (value * (1_u32 << (bits - 1)) as f32) as i32;
                    data.extend(&pcm.to_le_bytes()[..usize::from(bits / 8)]);
                }
            }
        }
        let fmt = format(tag, 2, 8000, bits);
        fs::write(
            &path,
            riff(&[(b"JUNK", b"abc"), (b"data", &data), (b"fmt ", &fmt)]),
        )?;
        let (span, signal) = sample(&path, json!({}), 8000, [1, 3])?;
        assert_eq!(span, [1, 3]);
        assert_eq!(
            signal.data,
            [-0.25, 0.5, 0., -0.75],
            "tag {tag}, bits {bits}"
        );
        // Batch is planar. Both transport readers must preserve the same
        // samples when interleaved, including a nonzero source offset.
        use crate::session::{Hit, Output, Session, Source};
        let interleaved = [
            [signal.data[0], signal.data[2]],
            [signal.data[1], signal.data[3]],
        ];
        assert_eq!(
            &crate::plan::Audio::read(&path)?.samples()[2..],
            interleaved.as_flattened()
        );
        let mut player = Session::new(8000, 128, Output::Manual)?;
        assert_eq!(player.wav(1, &path)?, 3);
        player.audition(
            0,
            Hit {
                id: 1,
                bus: 0,
                start: 0,
                stop: 3,
                offset: 1,
                fade_in: 0,
                fade_out: 0,
                level: [1.; 2],
                source: Source::Media(1),
            },
        )?;
        assert_eq!(player.pull(3)?, [interleaved[0], interleaved[1], [0.; 2]]);
    }
    Ok(())
}

#[test]
fn pcm24_packing_is_explicit_across_batch_plan_and_session() -> Result<()> {
    use crate::session::{Hit, Output, Session, Source};
    fn check(path: &Path, expected: [f32; 2]) -> Result<()> {
        assert_eq!(sample(path, json!({}), 48000, [0, 2])?.1.data, expected);
        assert_eq!(crate::plan::Audio::read(path)?.samples(), expected);
        let mut p = Session::new(48000, 128, Output::Manual)?;
        assert_eq!(p.wav(1, path)?, 2);
        p.audition(
            0,
            Hit {
                id: 1,
                bus: 0,
                start: 0,
                stop: 3,
                offset: 0,
                fade_in: 0,
                fade_out: 0,
                level: [1.; 2],
                source: Source::Media(1),
            },
        )?;
        assert_eq!(p.pull(3)?, [[expected[0]; 2], [expected[1]; 2], [0.; 2]]);
        Ok(())
    }
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("legacy.wav");
    let standard = dir.path().join("standard.wav");
    let copy = dir.path().join("copy.wav");
    let spec = hound::WavSpecEx {
        spec: hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
        bytes_per_sample: 4,
    };
    let legacy = |samples: [i32; 2]| -> Result<()> {
        let mut w = hound::WavWriter::new_with_spec_ex(fs::File::create(&old)?, spec)?;
        for x in samples {
            w.write_sample(x)?;
        }
        w.finalize()?;
        Ok(())
    };
    let values = [-4194304, 4194304];
    legacy(values)?;
    let bytes = fs::read(&old)?;
    assert!(crate::is_pcm24_in_32(&old)?);
    // Both padding bytes are zero. There is no sample-based distinction
    // from a quiet, positive, correctly left-aligned standard signal.
    check(&old, [0.005859375, 0.001953125])?;
    crate::convert_hound_24_in_32(&old, &copy)?;
    assert!(!crate::is_pcm24_in_32(&copy)?);
    check(&copy, [-0.5, 0.5])?;
    assert_eq!(fs::read(&old)?, bytes);
    assert!(crate::convert_hound_24_in_32(&old, &old).is_err());
    assert!(crate::convert_hound_24_in_32(&old, &copy).is_err());
    let mut aligned = bytes.clone();
    let end = aligned.len();
    for (dst, value) in aligned[end - 8..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(values)
    {
        dst.copy_from_slice(&(value << 8).to_le_bytes());
    }
    fs::write(&standard, &aligned)?;
    check(&standard, [-0.5, 0.5])?;
    let rejected = dir.path().join("rejected.wav");
    assert!(crate::convert_hound_24_in_32(&standard, &rejected).is_err());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&standard)?, aligned);
    legacy([-1, 1])?;
    assert!(sample(&old, json!({}), 48000, [0, 2]).is_err());
    assert!(crate::plan::Audio::read(&old).is_err());
    assert!(Session::new(48000, 128, Output::Manual)?
        .wav(1, &old)
        .is_err());
    crate::convert_hound_24_in_32(&old, &rejected)?;
    check(&rejected, [-1. / 8388608., 1. / 8388608.])?;
    Ok(())
}

#[test]
fn extensible_float_and_malformed_headers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("extensible.wav");
    let mut fmt = format(65534, 1, 8000, 32);
    fmt.extend([22, 0, 32, 0, 0, 0, 0, 0]);
    fmt.extend([3, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    let wav = |fmt: &[u8], data: &[u8]| riff(&[(b"fmt ", fmt), (b"data", data)]);
    let data = (-0.375_f32).to_le_bytes();
    let valid = wav(&fmt, &data);
    fs::write(&path, &valid)?;
    assert_eq!(sample(&path, json!({}), 8000, [0, 1])?.1.data, [-0.375]);

    let mut bad_guid = fmt.clone();
    bad_guid[39] = b'X';
    let mut oversized = valid.clone();
    oversized[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    for broken in [
        valid[..valid.len() - 1].to_vec(),
        valid[..16].to_vec(),
        wav(&fmt[..16], &data),
        wav(&bad_guid, &data),
        wav(b"abc", &data),
        wav(&fmt, &[0]),
        oversized,
    ] {
        fs::write(&path, broken)?;
        assert!(Wave::open(&path).is_err());
    }
    Ok(())
}

#[test]
fn reverse_pcm24_with_fractional_positions_and_silent_tails() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pcm24.wav");
    let mut pcm = Vec::new();
    for n in [-8388608_i32, 0, 4194304, 8388607] {
        pcm.extend(&n.to_le_bytes()[..3]);
    }
    fs::write(
        &path,
        riff(&[(b"fmt ", &format(1, 1, 24000, 24)), (b"data", &pcm)]),
    )?;
    let params = json!({"offset":2, "start":1, "speed":-1});
    let (_, output) = sample(&path, params, 48000, [0, 8])?;
    assert_eq!(output.data, [0., 0.5, 0.25, 0., -0.5, -1., 0., 0.]);
    Ok(())
}

#[test]
fn interpolation_neighbors_and_silent_spans() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mono.wav");
    write_wave(&path, 24000, &Signal::new(1, 51)?)?;
    for (window, params, expected) in [
        ([0, 22], json!({"start":22}), [0, 0]),
        ([22, 23], json!({"start":22}), [0, 1]),
        ([3, 5], json!({}), [1, 3]),
        ([3, 5], json!({"speed":-1, "offset":40}), [38, 40]),
        ([3, 45], json!({"speed":0, "offset":3}), [3, 4]),
        ([99, 102], json!({}), [49, 51]),
        ([101, 103], json!({}), [0, 0]),
    ] {
        assert_eq!(
            sample(&path, params, 48000, window)?.0,
            expected,
            "{window:?}"
        );
    }
    Ok(())
}

#[test]
fn strides_skip_nonfinite_frames_beyond_the_active_region() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("short.wav");
    let mut input = Signal::new(1, 2)?;
    input.data.copy_from_slice(&[1., f32::NAN]);
    write_wave(&path, 8000, &input)?;
    for (params, expected) in [
        (json!({"speed":2}), [1., 0.]),
        (json!({"offset":2,"speed":-2}), [0., 1.]),
        (json!({"offset":2,"speed":-3}), [0., 0.]),
    ] {
        assert_eq!(sample(&path, params, 8000, [0, 2])?.1.data, expected);
    }
    let error = sample(&path, json!({"speed":0.5}), 8000, [0, 2]).unwrap_err();
    assert!(format!("{error:#}").contains("nonfinite"));
    Ok(())
}

#[test]
fn interpolation_only_decodes_the_two_required_frames() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sparse.wav");
    let mut input = Signal::new(1, 100_000)?;
    input.data.fill(f32::NAN);
    input.data[30_000..30_002].copy_from_slice(&[30000., 30001.]);
    write_wave(&path, 24000, &input)?;
    let (span, output) = sample(&path, json!({}), 48000, [60_001, 60_003])?;
    assert_eq!(span, [30000, 30002]);
    assert_eq!(output.data, [30000.5, 30001.]);
    Ok(())
}

#[cfg(target_pointer_width = "64")]
#[test]
fn rounding_large_absolute_frames_agrees_with_planned_span() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("ramp.wav");
    let mut input = Signal::new(1, 128)?;
    for (i, v) in input.data.iter_mut().enumerate() {
        *v = i as f32;
    }
    write_wave(&path, 8192, &input)?;
    // Each absolute frame rounds individually when converted to f64.
    let first = 1_usize << 53;
    let params = json!({"offset":first+50, "speed":-1});
    let (span, output) = sample(&path, params, 8192, [first, first + 4])?;
    assert_eq!(span, [46, 51]);
    assert_eq!(output.data, [50., 50., 48., 46.]);
    Ok(())
}

#[test]
fn reverse_interpolation_is_continuous_across_source_and_output_tiles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("ramp.wav");
    let last = 131_072;
    let mut input = Signal::new(1, last + 1)?;
    for (i, v) in input.data.iter_mut().enumerate() {
        *v = i as f32;
    }
    write_wave(&path, 48000, &input)?;
    // A linear ramp gives an exact reference in half-frame units.
    for stride in [3, 1983] {
        let params = json!({"offset":last, "speed":-(stride as f64)/2.});
        let frames = 2 * last / stride + 2;
        let (_, out) = sample(&path, params, 48000, [0, frames])?;
        for (i, &actual) in out.data.iter().enumerate() {
            let expected = (2 * last).saturating_sub(i * stride) as f32 / 2.;
            assert_eq!(actual, expected, "stride {stride}, frame {i}");
        }
    }
    Ok(())
}

#[test]
fn rate_conversion_lands_on_both_endpoints() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("endpoints.wav");
    let mut input = Signal::new(1, 48_001)?;
    input.data[0] = 0.5;
    input.data[48_000] = 1.;
    write_wave(&path, 48000, &input)?;
    let reverse = json!({"offset":48000,"speed":-1});
    for (params, end) in [(json!({}), 1.), (reverse, 0.5)] {
        let (_, out) = sample(&path, params, 44100, [0, 44101])?;
        assert_eq!(out.data[44100], end);
    }
    Ok(())
}

#[test]
fn varispeed_audition_matches_batch_through_fades_chunks_and_file_edges() -> Result<()> {
    use crate::session::{Hit, Output, Session, Source};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("stereo.wav");
    for (rate, frames) in [
        (24000, 8201),
        (44100, 270003),
        (48000, 270003),
        (96000, 270003),
    ] {
        let data: Vec<[f32; 2]> = (0..frames)
            .map(|n| [(n % 127) as f32 / 128., (n % 43) as f32 / 23. - 1.])
            .collect();
        let bytes = riff(&[
            (b"fmt ", &format(3, 2, rate, 32)),
            (b"data", bytemuck::cast_slice(&data)),
        ]);
        fs::write(&path, bytes)?;
        let mut session = Session::new(48000, 4096, Output::Manual)?;
        assert_eq!(session.wav(1, &path)?, frames);
        assert_eq!(
            session.media_duration(1)?,
            (frames * 48000).div_ceil(rate as u64)
        );
        let mut wave = Wave::open(&path)?;
        for (speed, offset) in [
            (1., 4095),
            (1.00000001, 4095),
            (0.5, frames - 2),
            (0., 8191),
            (-1.5, frames + 15),
            (-0.125, 1301),
            (11.25, 1),
            (8192.25, 11),
            (-8192.75, frames - 3),
            (f64::MAX, 0),
            (f64::MIN_POSITIVE, 80),
        ] {
            if rate == 48000 && speed == 1. {
                continue; // The original unit path has f32 fades.
            }
            let node = json!({"params":{"speed":speed, "start":7, "offset":offset},
                "automation":{"gain":{"mode":"linear","points":[[7,0],[13,0.75],[16396,0.75],[16406,0]]}}});
            let reference = wave.sample(&node, 48000, [7, 16407])?;
            let source = if speed == 1. {
                Source::Media(1)
            } else {
                Source::Varispeed { media: 1, speed }
            };
            session.audition(
                0,
                Hit {
                    id: 7,
                    bus: 9,
                    start: 7,
                    stop: 16407,
                    offset,
                    fade_in: 7,
                    fade_out: 11,
                    level: [0.75; 2],
                    source,
                },
            )?;
            let mut out = session.pull(4095)?;
            out.extend(session.pull(12305)?);
            for (i, x) in out.into_iter().enumerate() {
                assert_eq!(
                    x,
                    [reference.row(0)[i], reference.row(1)[i]],
                    "{rate} Hz, speed {speed}, offset {offset}, age {i}"
                );
            }
            assert!(!session.status().playing);
            assert_eq!(session.status().gaps, 0);
        }
    }
    Ok(())
}

#[test]
fn native_rate_preserves_signed_zero_in_both_directions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("stereo.wav");
    let mut input = Signal::new(2, 4)?;
    input
        .data
        .copy_from_slice(&[-0., 0., -1., 0.3, 0.4, -0., -0., -0.65]);
    write_wave(&path, 48000, &input)?;
    for reverse in [false, true] {
        let params = if reverse {
            json!({"offset":3,"speed":-1})
        } else {
            json!({})
        };
        let (_, out) = sample(&path, params, 48000, [0, 5])?;
        for ch in 0..2 {
            let mut expected = input.row(ch).to_vec();
            if reverse {
                expected.reverse();
            }
            expected.push(0.);
            assert_eq!(
                bytemuck::cast_slice::<_, u32>(out.row(ch)),
                bytemuck::cast_slice::<_, u32>(&expected)
            );
        }
    }
    Ok(())
}

// Also run with --features preserve-order to simulate an embedded host.
#[test]
fn mix_recipe_order_matches_cached_and_fresh_audio() -> Result<()> {
    let mut f = Fixture::new(
        json!({"version":1,"rate":48000,"frames":17,"output":"out","nodes":{
            "voice":{"op":"patch","graph":{"nodes":{"v":{"op":"control","value":0.5}},"outputs":["v"]}},
            "out":{"op":"mix","inputs":{"a":"voice","b":"voice","c":"voice"},"params":{"a":1_u64<<60,"b":-(1_i64<<60),"c":1}}
        }}),
    )?;
    let cold = f.native("render", json!({}))?;
    let legacy = identity::recipes(
        &f.project,
        &["voice".into(), "out".into()],
        &json!({}),
        &json!({"mix":{"backend":"rust"}}),
        false,
        false,
    )?;
    assert_ne!(cold["nodes"]["out"]["key"], legacy["out"]);
    assert_eq!(cold["nodes"]["voice"]["key"], legacy["voice"]);
    f.project["nodes"]["out"]["inputs"] = json!({"a":"voice","c":"voice","b":"voice"});
    let warm = f.native("render", json!({}))?;
    let fresh = f.native("render", json!({"fresh":true}))?;
    assert_eq!(warm["nodes"]["out"]["cached"], true);
    assert_eq!(cold["snapshot"], warm["snapshot"]);
    for run in [&cold, &warm, &fresh] {
        assert_eq!(run["nodes"]["out"]["stats"]["peak"], 0.5);
        assert_eq!(
            run["nodes"]["out"]["sha256"],
            cold["nodes"]["out"]["sha256"]
        );
        f.save_run(run)?;
    }
    Ok(())
}

#[test]
fn mix_uses_port_order_and_broadcasts_absolute_gain_curves() -> Result<()> {
    let mut mono = Signal::new(1, 4)?;
    mono.data.fill(1.);
    let mut stereo = Signal::new(2, 4)?;
    stereo.row_mut(0).fill(1.);
    stereo.row_mut(1).fill(-1.);
    let inputs = BTreeMap::from([("mono", mono), ("stereo", stereo)]);
    // Adding c before a and b cancel would lose it to rounding.
    let node = json!({
        "inputs":{"b":"mono","c":"mono","a":"mono","d":"stereo"},
        "params":{"a":1_u64 << 60,"b":-(1_i64 << 60),"c":42},
        "automation":{"c":{"mode":"linear","points":[[3,0],[5,1]]},
                      "d":{"mode":"step","points":[[0,1],[5,-1]]}}
    });
    let out = audio::mix(&node, [3, 7], &inputs)?;
    assert_eq!(out.row(0), [1., 1.5, 0., 0.]);
    assert_eq!(out.row(1), [-1., -0.5, 2., 2.]);
    Ok(())
}

#[test]
fn mix_rejects_mismatched_widths_or_frame_counts() -> Result<()> {
    let node = json!({"inputs":{"a":"a","b":"b"}});
    for (width, frames) in [(3, 31), (2, 30)] {
        let inputs = BTreeMap::from([
            ("a", Signal::new(2, 31)?),
            ("b", Signal::new(width, frames)?),
        ]);
        assert!(audio::mix(&node, [0, 31], &inputs).is_err());
    }
    Ok(())
}

#[test]
fn mix_abi_rejects_null_overflow_aliasing_and_misalignment_before_writing() {
    use std::ptr::{null, null_mut};
    let input = [1_f32; 8];
    let mut output = [0_f64; 16];
    let x = input.as_ptr();
    let y = output.as_mut_ptr();
    for (src, frames, curve, dest) in [
        (null(), 8, null(), y),
        (x, 8, null(), null_mut()),
        (x, usize::MAX / 2 + 1, null(), y),
        (x, 8, y.cast_const(), y),
        (y.cast::<f32>().cast_const(), 8, null(), y),
        (x, 8, null(), y.wrapping_byte_add(1)),
    ] {
        // The ABI validates these layouts before forming any slices.
        let status = unsafe { crate::airlathe_mix_add_v1(src, 1, frames, 1., curve, dest, 2) };
        assert_ne!(status, 0);
        assert_eq!(output, [0.; 16]);
    }
    // Valid disjoint buffers of the declared sizes must still succeed.
    let status = unsafe { crate::airlathe_mix_add_v1(x, 1, 8, 0.25, null(), y, 2) };
    assert_eq!(status, 0);
    assert_eq!(output, [0.25; 16]);
}
