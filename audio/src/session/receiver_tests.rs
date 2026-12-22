//! Gated device protocol checks. Only the CPAL callback source is replaced.
//! The child opens the real mapping. Its request/response files are test
//! synchronization outside Receiver::consume, never in the production path.
use super::*;
use std::fs;

const KEY: &str = "PHILOOP_TEST_RECEIVER";
const DIR: &str = "PHILOOP_TEST_EXCHANGE";

fn wait(mut ready: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !ready() {
        assert!(
            begin.elapsed() < Duration::from_secs(4),
            "synthetic callback stalled"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn synthetic_receiver() -> Result<()> {
    let Ok(name) = env::var(KEY) else {
        return Ok(());
    };
    let mut receiver = Receiver::attach(name)?;
    let dir = std::path::PathBuf::from(env::var_os(DIR).unwrap());
    receiver.ready();
    for i in 0.. {
        let request = dir.join(format!("{i}.request"));
        wait(|| request.exists());
        let args = fs::read_to_string(request)?;
        let (frames, fragment) = args.split_once(' ').unwrap();
        let mut pcm = vec![f32::NAN; 2 * frames.parse::<usize>()?];
        for (j, chunk) in pcm.chunks_mut(2 * fragment.parse::<usize>()?).enumerate() {
            receiver.consume(chunk, j == 0);
        }
        let tmp = dir.join("samples");
        fs::write(&tmp, bytemuck::cast_slice(&pcm))?;
        fs::rename(tmp, dir.join(format!("{i}.response")))?;
    }
    Ok(())
}

struct Device {
    writer: Session,
    dir: tempfile::TempDir,
    next: u64,
    read: u64,
    // Expected shortages and silent device frames so far.
    misses: u64,
    gaps: u64,
}
impl Device {
    fn open(block: usize) -> Result<Self> {
        let mut writer = Session::new(48000, block, Output::Manual)?;
        writer.media = Bank::new(48000, true);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("index.wav");
        let mut file = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for i in 1..=270000 {
            file.write_sample(i as f32)?;
        }
        file.finalize()?;
        writer.wav(1, &path)?;
        let exe = env::current_exe()?;
        writer.worker = Some(start_with(
            48000,
            block,
            writer.manual.take().unwrap(),
            writer.feedback.clone(),
            |name| {
                let mut child = crate::helper(exe);
                child
                    .args(["--exact", "session::bridge::receiver::synthetic_receiver"])
                    .env(KEY, name)
                    .env(DIR, dir.path());
                child
            },
        )?);
        let d = Self {
            writer,
            dir,
            next: 0,
            read: 0,
            misses: 0,
            gaps: 0,
        };
        d.refilled();
        Ok(d)
    }
    fn lease(&self) -> &Link {
        self.writer.stop.0.link.get().unwrap()
    }
    fn link(&self) -> &Shared {
        self.lease().data()
    }
    fn written(&self) -> u64 {
        self.link().write.load(SeqCst)
    }
    fn refilled(&self) {
        let block = self.writer.block as u64;
        wait(|| {
            let a = self.writer.status();
            assert!(!a.failed, "{a:?}");
            let size = self.link().size.load(SeqCst);
            let ahead = self.written() - self.read;
            // The producer saw this read head and chose to wait. A playing
            // route can keep more than the request margin queued.
            self.lease().settled() == (self.read, self.written())
                && a.clock == self.read / block * block
                && ahead >= size
                && (ahead >= size + 2 * block || ahead + block > CAP as u64)
        });
    }
    /// A request that finds too little queued audio. The device hears
    /// silence and the ring keeps its place for the next request.
    fn dropout(&mut self, n: usize) -> Result<()> {
        let path = self.request(n, n)?;
        wait(|| path.exists());
        let data = fs::read(path)?;
        assert_eq!(data.len(), n * 8);
        assert!(data.iter().all(|&b| b == 0), "silence expected");
        assert_eq!(self.link().read.load(SeqCst), self.read);
        self.misses += 1;
        self.gaps += n as u64;
        wait(|| {
            let s = self.writer.status();
            (s.misses, s.gaps) == (self.misses, self.gaps)
        });
        let s = self.writer.status();
        assert!(!s.failed && s.fault.is_none(), "{s:?}");
        Ok(())
    }
    fn request(&mut self, n: usize, fragment: usize) -> Result<std::path::PathBuf> {
        let i = self.next;
        self.next += 1;
        let dir = self.dir.path();
        let tmp = dir.join("args");
        fs::write(&tmp, format!("{n} {fragment}"))?;
        fs::rename(tmp, dir.join(format!("{i}.request")))?;
        Ok(dir.join(format!("{i}.response")))
    }
    fn callback(&mut self, n: usize, fragment: usize, expected: impl Fn(u64) -> f32) -> Result<()> {
        self.consume(n, fragment, expected)?;
        self.refilled();
        Ok(())
    }
    fn consume(&mut self, n: usize, fragment: usize, expected: impl Fn(u64) -> f32) -> Result<()> {
        let learning = self.next == 0;
        let path = self.request(n, fragment)?;
        wait(|| path.exists());
        let data = fs::read(path)?;
        assert_eq!(data.len(), n * 8);
        // A request can skip the audio queued before a start.
        let read = self.link().read.load(SeqCst);
        let from = if learning { read } else { read - n as u64 };
        assert!(from >= self.read, "went back from {} to {from}", self.read);
        for (i, bytes) in data.as_chunks::<8>().0.iter().enumerate() {
            let x = bytemuck::cast::<_, Stereo>(*bytes);
            assert_eq!(
                x,
                [expected(from + i as u64); 2],
                "clock {}",
                from + i as u64
            );
        }
        self.read = read;
        let block = self.writer.block as u64;
        wait(|| self.writer.status().clock == self.read / block * block);
        let s = self.writer.status();
        assert_eq!((s.fault, s.misses, s.gaps), (None, self.misses, self.gaps));
        Ok(())
    }
    fn play(&mut self) -> Result<()> {
        self.play_at(0)
    }
    fn play_at(&mut self, offset: u64) -> Result<()> {
        self.play_speed(offset, 1.)
    }
    fn play_speed(&mut self, offset: u64, speed: f64) -> Result<()> {
        self.writer.submit(
            0,
            1,
            vec![
                Edit::Bus {
                    id: 1,
                    parent: None,
                    level: [1.; 2],
                },
                speed_clip(50000, offset, speed),
            ],
        )?;
        self.writer.play(0, vec![[50000, 200000]], false)
    }
    fn head(&self) -> Arc<media::Head> {
        let media::Sound::Stream(head) = &self.writer.events[&7].sound else {
            unreachable!()
        };
        head.clone()
    }
}
fn clip(start: u64) -> Edit {
    offset_clip(start, 0)
}
fn offset_clip(start: u64, offset: u64) -> Edit {
    speed_clip(start, offset, 1.)
}
fn speed_clip(start: u64, offset: u64, speed: f64) -> Edit {
    Edit::Put(Hit {
        id: 7,
        bus: 1,
        start,
        stop: 270000,
        level: [1.; 2],
        offset,
        fade_in: 0,
        fade_out: 0,
        release: 0,
        source: if speed == 1. {
            Source::Media(1)
        } else {
            Source::Varispeed { media: 1, speed }
        },
    })
}

#[test]
fn large_first_measurement_before_and_after_play_with_delayed_pages() -> Result<()> {
    for play_first in [true, false] {
        let mut d = Device::open(128)?;
        if !play_first {
            d.callback(12288, 12288, |_| 0.)?;
        }
        let start = d.written();
        assert_eq!(start, if play_first { 2048 } else { 12544 });
        d.play_at(4095)?;
        let head = d.head();
        let hold = head.delay_pages();
        if play_first {
            assert_eq!(d.link().size.load(SeqCst), 0);
        }
        d.callback(12288, 12288, |_| 0.)?;
        let expected = |x: u64| {
            if x < start {
                0.
            } else {
                (4096 + x - start) as f32
            }
        };
        d.consume(12288, 12288, expected)?;
        // There are 16385 pinned source samples, four whole pages plus
        // one sample. Do not start the block that would run past them.
        wait(|| d.written() >= start + 16384);
        assert_eq!(d.written(), start + 16384);
        assert_eq!(d.writer.status().started_at, start);
        drop(hold);
        d.refilled();
        for _ in 0..3 {
            d.callback(12288, 12288, expected)?;
        }
        assert_eq!(d.writer.status().position, 50000 + d.read - start);
    }
    Ok(())
}

#[test]
fn varispeed_full_ring_bursts_seek_move_and_stop_with_stalled_service() -> Result<()> {
    for (speed, offset) in [(8.25, 4095), (-7.5, 250000), (0.125, 4095)] {
        let mut d = Device::open(128)?;
        d.writer.submit(
            0,
            1,
            vec![
                Edit::Bus {
                    id: 1,
                    parent: None,
                    level: [1.; 2],
                },
                speed_clip(0, offset, speed),
            ],
        )?;
        let start = d.written();
        let visits = vec![[0, 120000]];
        d.writer.play_from(0, visits.clone(), true, 0, 4095)?;
        let head = d.head();
        let hold = head.delay_pages();
        d.callback(CAP, 1024, |_| 0.)?;
        let old = |x| {
            if x < start {
                0.
            } else {
                (offset as f64 + 1. + (4095 + x - start) as f64 * speed) as f32
            }
        };
        d.consume(CAP, 1024, old)?;
        // Five unaligned logical pages cover a full ring. The next
        // block remains writable even when the old service cannot run.
        let at = start + CAP as u64;
        wait(|| d.written() >= at);
        assert_eq!(d.written(), at);
        d.writer
            .submit(1, 2, vec![speed_clip(10000, 230000, -1.25)])?;
        d.refilled();
        // Queue the seek with the ring full so it cannot race the edit.
        let seek = d.written();
        d.writer.play_from(0, visits, true, 0, 50000)?;
        drop(hold);
        let moved = |x| {
            if x < at {
                old(x)
            } else if x < seek {
                230001. - (4095 + x - start - 10000) as f32 * 1.25
            } else {
                230001. - (40000 + x - seek) as f32 * 1.25
            }
        };
        for _ in 0..3 {
            d.callback(CAP, 1024, moved)?;
        }
        let s = d.writer.status();
        assert_eq!(
            (s.applied_at, s.started_at, s.position),
            (at, seek, 50000 + d.read - seek)
        );
        let epoch = d.writer.stop_handle().stop();
        d.callback(CAP, 1024, |_| 0.)?;
        assert_eq!(d.writer.status().epoch, epoch);
    }
    Ok(())
}

#[test]
fn repeated_requests_near_ring_capacity_keep_partial_render_blocks() -> Result<()> {
    for size in [CAP, CAP - 1, CAP - 63] {
        let mut d = Device::open(128)?;
        d.play_at(4095)?;
        d.callback(size, 1024, |_| 0.)?;
        for _ in 0..5 {
            d.callback(size, 1024, |x| {
                if x < 2048 {
                    0.
                } else {
                    (4096 + x - 2048) as f32
                }
            })?;
        }
        let epoch = d.writer.stop_handle().stop();
        for _ in 0..2 {
            d.callback(size, 1024, |_| 0.)?;
        }
        assert_eq!(d.writer.status().epoch, epoch);
    }
    Ok(())
}

#[test]
fn revision_replaces_unready_demand_at_the_same_output_boundary() -> Result<()> {
    let mut d = Device::open(4096)?;
    d.callback(4096, 4096, |_| 0.)?;
    d.callback(4096, 4096, |_| 0.)?;
    let start = d.written();
    d.play_at(4095)?;
    let head = d.head();
    let hold = head.delay_pages();
    d.consume(12288, 12288, |_| 0.)?;
    let at = start + 12288;
    wait(|| d.written() >= at);
    d.writer.submit(1, 2, vec![offset_clip(50000, 100000)])?;
    d.refilled();
    d.callback(12288, 12288, |x| (4096 + x - start) as f32)?;
    drop(hold);
    d.callback(12288, 12288, |x| (100001 + x - start) as f32)?;
    let s = d.writer.status();
    assert_eq!(
        (s.applied_at, s.revision, s.position),
        (at, 2, 50000 + d.read - start)
    );
    Ok(())
}

#[test]
fn real_shortage_during_page_delay_plays_silence_then_resumes() -> Result<()> {
    for speed in [1., 3.5] {
        let mut d = Device::open(128)?;
        d.play_speed(4095, speed)?;
        let head = d.head();
        let hold = head.delay_pages();
        d.callback(12288, 12288, |_| 0.)?;
        let expected = |x: u64| {
            if x < 2048 {
                0.
            } else {
                4096. + (x - 2048) as f32 * speed as f32
            }
        };
        d.consume(12288, 12288, expected)?;
        wait(|| d.written() >= 18432);
        d.dropout(12288)?;
        drop(hold);
        d.refilled();
        // Nothing rendered before the gap is lost or repeated.
        for _ in 0..2 {
            d.callback(12288, 12288, expected)?;
        }
        let s = d.writer.status();
        assert!(s.playing && !s.failed);
        assert_eq!((s.fault, s.misses, s.gaps), (None, 1, 12288));
    }
    Ok(())
}

#[test]
fn growing_requests_allow_stop_and_pending_seek_edits_during_page_delay() -> Result<()> {
    let mut d = Device::open(4096)?;
    d.callback(4096, 4096, |_| 0.)?;
    d.callback(4096, 4096, |_| 0.)?;
    let start = d.written();
    d.play_at(4095)?;
    let head = d.head();
    let hold = head.delay_pages();
    // A 4096 request left exactly 12288 queued. The new request grows
    // the desired lead to 16384 but the original pins cover only 12289.
    // Too little of the start is ready for it, so it plays the queue.
    d.consume(12288, 12288, |_| 0.)?;
    wait(|| d.written() >= start + 12288);
    assert_eq!(d.written(), start + 12288);
    let epoch = d.writer.stop_handle().stop();
    d.refilled();
    d.callback(12288, 12288, |_| 0.)?;
    let s = d.writer.status();
    assert!(!s.playing && !s.starting);
    assert_eq!((s.epoch, s.position, s.started_at), (epoch, 0, 0));
    let seek = d.written();
    d.writer
        .play_from(epoch, vec![[50000, 200000]], false, 0, 120000)?;
    d.writer.submit(1, 2, vec![offset_clip(50000, 8191)])?;
    d.callback(12288, 12288, |_| 0.)?;
    drop(hold);
    let expected = |x: u64| {
        if x < seek {
            0.
        } else {
            (120000 - 50000 + 8192 + x - seek) as f32
        }
    };
    d.callback(12288, 12288, expected)?;
    d.callback(12288, 12288, expected)?;
    let s = d.writer.status();
    assert_eq!(
        (s.revision, s.applied_at, s.started_at, s.position),
        (2, seek, seek, 120000 + d.read - seek)
    );
    Ok(())
}

#[test]
fn move_and_pending_seek_with_three_large_blocks_queued() -> Result<()> {
    let mut d = Device::open(4096)?;
    d.play()?;
    d.callback(4096, 4096, |_| 0.)?; // startup measurement
                                     // The start renders after the silence queued at startup, at 8192, and
                                     // the first request skips to it.
    for _ in 0..3 {
        d.callback(4096, 4096, |x| (x - 8192 + 1) as f32)?;
    }
    assert_eq!((d.writer.status().position, d.read), (62288, 20480));
    // A move waits for the three queued blocks, as an edit does.
    let at = d.written();
    d.writer.submit(1, 2, vec![clip(0)])?;
    let moved = |x: u64| {
        if x < at {
            (x - 8192 + 1) as f32
        } else {
            (50000 + x - 8192 + 1) as f32
        }
    };
    for _ in 0..4 {
        d.callback(4096, 4096, moved)?;
    }
    let s = d.writer.status();
    assert_eq!((s.revision, s.applied_at, s.position), (2, at, 78672));

    // A seek is heard at the next request with an edit queued before it,
    // and the edit after it waits for the queue.
    let seek = d.written();
    d.writer.submit(2, 3, vec![clip(123)])?;
    d.writer
        .play_from(0, vec![[50000, 200000]], true, 0, 139263)?;
    wait(|| d.link().skip.load(SeqCst) == seek);
    d.callback(4096, 4096, |x| (139263 + x - seek - 123 + 1) as f32)?;
    assert!(!d.writer.status().starting);
    let next = d.written();
    d.writer.submit(3, 4, vec![clip(50000)])?;
    for _ in 0..3 {
        d.callback(4096, 4096, |x| (139263 + x - seek - 123 + 1) as f32)?;
    }
    d.callback(4096, 4096, |x| (139263 + x - seek - 50000 + 1) as f32)?;
    let s = d.writer.status();
    assert_eq!(
        (s.revision, s.applied_at, s.started_at, s.position),
        (4, next, seek, 139263 + 20480)
    );
    let epoch = d.writer.stop_handle().stop();
    for _ in 0..4 {
        d.callback(4096, 4096, |_| 0.)?;
    }
    let a = d.writer.status();
    assert!(!a.playing && !a.starting);
    assert_eq!(
        (a.epoch, a.position, a.started_at),
        (epoch, s.position, s.started_at)
    );
    Ok(())
}

#[test]
fn page_edge_move_and_seek_with_partial_device_blocks() -> Result<()> {
    let mut d = Device::open(128)?;
    d.play()?;
    d.callback(480, 480, |_| 0.)?;
    let old = |x: u64| if x < 2048 { 0. } else { (x - 2048 + 1) as f32 };
    for _ in 0..6 {
        d.callback(480, 480, old)?;
    }
    let at = d.written();
    let position = 50000 + at - 2048;
    let age = 10 * 4096 - 1;
    d.writer.submit(1, 2, vec![clip(position - age)])?;
    let shifted = |x| {
        if x < at {
            old(x)
        } else {
            (age + x - at + 1) as f32
        }
    };
    // Playing keeps the 1920-frame lead queued, so a change is heard
    // after five 480-frame requests.
    for _ in 0..6 {
        d.callback(480, 480, shifted)?;
    }
    assert_eq!(d.writer.status().applied_at, at);
    // The seek renders at once, so queue the edit for it first.
    let seek = d.written();
    d.writer.submit(2, 3, vec![clip(1234)])?;
    d.writer
        .play_from(0, vec![[50000, 200000]], true, 0, 130000)?;
    for _ in 0..6 {
        d.callback(480, 480, |x| {
            if x < seek {
                shifted(x)
            } else {
                (130000 + x - seek - 1234 + 1) as f32
            }
        })?;
    }
    let s = d.writer.status();
    assert_eq!(
        (s.revision, s.applied_at, s.started_at, s.position),
        (3, seek, seek, 130000 + s.clock - seek)
    );
    Ok(())
}

#[test]
fn stop_before_audible_start_freezes_consumed_position_until_new_play() -> Result<()> {
    let mut d = Device::open(128)?;
    d.play()?;
    // Stop before the first request. The device may skip to the start,
    // but what it queued plays as silence.
    let epoch = d.writer.stop_handle().stop();
    d.writer.submit(1, 2, vec![clip(0)])?;
    d.callback(480, 480, |_| 0.)?;
    for _ in 0..6 {
        d.callback(480, 480, |_| 0.)?;
        let s = d.writer.status();
        assert!(!s.playing && !s.starting);
        assert_eq!(
            (s.epoch, s.position, s.visit, s.iteration, s.started_at),
            (epoch, 0, 0, 0, 0)
        );
    }
    assert_eq!(d.writer.status().revision, 2);
    let start = d.written();
    d.writer.play(epoch, vec![[50000, 200000]], false)?;
    for _ in 0..4 {
        d.callback(480, 480, |x| {
            if x < start {
                0.
            } else {
                (50000 + x - start + 1) as f32
            }
        })?;
    }
    let s = d.writer.status();
    assert_eq!((s.started_at, s.position), (start, 50000 + s.clock - start));
    Ok(())
}

#[test]
fn large_float_and_split_startup_then_dropout_and_recovery() -> Result<()> {
    for fragment in [4096, 1024] {
        let mut d = Device::open(128)?;
        d.callback(4096, fragment, |_| 0.)?;
        assert_eq!(
            (d.link().size.load(SeqCst), d.writer.status().clock),
            (4096, 0)
        );
        d.callback(4096, fragment, |_| 0.)?;
        // The device suddenly asks for twice its measured request.
        d.dropout(8192)?;
        d.refilled();
        assert_eq!(d.link().size.load(SeqCst), 8192);
        for _ in 0..3 {
            d.callback(8192, fragment, |_| 0.)?;
        }
        let s = d.writer.status();
        assert_eq!(
            (s.fault, s.misses, s.gaps, s.clock),
            (None, 1, 8192, 4096 + 3 * 8192)
        );
    }
    Ok(())
}

#[test]
fn request_larger_than_the_ring_fails_instead_of_playing_silence() -> Result<()> {
    let mut d = Device::open(128)?;
    d.callback(480, 480, |_| 0.)?;
    d.callback(480, 480, |_| 0.)?;
    let _ = d.request(CAP + 1, CAP + 1)?;
    wait(|| d.writer.status().failed);
    let s = d.writer.status();
    assert_eq!(
        (s.fault, s.fault_at, s.gaps, s.misses),
        (Some(Fault::Underrun), 480, CAP as u64 + 1, 1)
    );
    Ok(())
}

#[test]
fn playing_keeps_forty_milliseconds_queued_and_stopped_output_stays_prompt() -> Result<()> {
    let mut d = Device::open(128)?;
    for _ in 0..5 {
        d.callback(480, 480, |_| 0.)?;
    }
    // Stopped: one request plus two blocks, in whole blocks.
    let margin = 480 + 2 * 128..480 + 3 * 128;
    assert!(margin.contains(&(d.written() - d.read)));
    // Pages are pinned for the playing lead of 1920 frames at 48 kHz.
    assert_eq!(d.lease().burst(128), 1920);
    let start = d.written();
    d.play()?;
    for _ in 0..4 {
        d.callback(480, 480, |x| {
            if x < start {
                0.
            } else {
                (x - start + 1) as f32
            }
        })?;
    }
    assert!((1920..1920 + 128).contains(&(d.written() - d.read)));
    // Stop silences the queued lead at once. Then the margin shrinks.
    let epoch = d.writer.stop_handle().stop();
    for _ in 0..5 {
        d.callback(480, 480, |_| 0.)?;
    }
    assert!(margin.contains(&(d.written() - d.read)));
    assert_eq!(d.writer.status().epoch, epoch);
    Ok(())
}

#[test]
fn a_seek_is_heard_at_the_next_request_and_what_it_skips_never_meters() -> Result<()> {
    let mut d = Device::open(128)?;
    d.writer.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Meter { id: 1 },
            clip(50000),
        ],
    )?;
    d.writer.play(0, vec![[50000, 200000]], false)?;
    d.callback(480, 480, |_| 0.)?;
    // Play renders after the silence queued at startup, and the first
    // request skips that silence.
    let heard = |x: u64| if x < 2048 { 0. } else { (x - 2048 + 1) as f32 };
    for _ in 0..4 {
        d.callback(480, 480, heard)?;
    }
    assert_eq!(d.read, 2048 + 4 * 480);
    // The playing lead is queued. A seek back to frame 50,100 renders
    // after it, and the next request skips it.
    assert!(d.written() - d.read >= 1920);
    d.writer.peaks();
    let at = d.written();
    d.writer
        .play_from(0, vec![[50000, 200000]], false, 0, 50100)?;
    wait(|| d.link().skip.load(SeqCst) == at);
    let back = |x: u64| {
        if x < at {
            heard(x)
        } else {
            (101 + x - at) as f32
        }
    };
    for _ in 0..2 {
        d.callback(480, 480, back)?;
    }
    assert_eq!(d.read, at + 960);
    let s = d.writer.status();
    assert_eq!((s.started_at, s.position), (at, 50100 + s.clock - at));
    // The meters show the frames after the seek, never the louder ones
    // it skipped.
    let [left, right] = d.writer.peaks()[&1];
    assert!((101. ..=1060.).contains(&left), "{left}");
    assert_eq!(left, right);
    // Stop still silences the queued lead at once.
    let epoch = d.writer.stop_handle().stop();
    d.callback(480, 480, |_| 0.)?;
    assert_eq!(d.writer.status().epoch, epoch);
    Ok(())
}

#[test]
fn meters_follow_the_frames_the_device_has_played() -> Result<()> {
    let mut d = Device::open(128)?;
    d.writer.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Meter { id: 1 },
            clip(50000),
        ],
    )?;
    d.writer.play(0, vec![[50000, 200000]], false)?;
    d.callback(480, 480, |_| 0.)?;
    // Each frame plays its count from the start, so a peak names the last
    // frame it covers.
    let heard = |x: u64| if x < 2048 { 0. } else { (x - 2048 + 1) as f32 };
    for _ in 0..8 {
        d.callback(480, 480, heard)?;
        let [left, right] = d.writer.peaks()[&1];
        // Never the 1920 frames queued ahead of the device, and at most a
        // group of blocks behind what it played.
        let last = d.read - 1;
        assert!(
            left <= heard(last) && left >= heard(last.saturating_sub(GROUP)),
            "{left} after {}",
            d.read
        );
        assert_eq!(left, right);
    }
    // Stop silences the queued lead at once. None of it reaches the meters.
    let epoch = d.writer.stop_handle().stop();
    for _ in 0..5 {
        d.callback(480, 480, |_| 0.)?;
        assert_eq!(d.writer.peaks()[&1], [0.; 2]);
    }
    assert_eq!(d.writer.status().epoch, epoch);
    Ok(())
}

#[test]
fn status_reports_real_time_scheduling_of_both_audio_threads() -> Result<()> {
    // Compare with the same request from a scratch thread on this host.
    let available = thread::spawn(|| {
        promote(128, 48000)
            .is_some_and(|h| audio_thread_priority::demote_current_thread_from_real_time(h).is_ok())
    })
    .join()
    .unwrap();
    let d = Device::open(128)?;
    wait(|| d.writer.status().realtime == available);
    // The helper reports a device thread the OS kept at normal priority.
    Receiver::attach(d.lease().name.clone())?.realtime_denied();
    wait(|| !d.writer.status().realtime);
    let s = d.writer.status();
    assert!(!s.failed && s.fault.is_none(), "{s:?}");
    Ok(())
}

#[test]
fn impossible_initial_request_fails_instead_of_waiting_forever() -> Result<()> {
    let mut d = Device::open(4095)?;
    let _ = d.request(CAP, CAP)?;
    wait(|| d.writer.status().failed);
    let s = d.writer.status();
    assert_eq!(
        (s.fault, s.fault_at, s.gaps, s.misses),
        (Some(Fault::Underrun), 0, CAP as u64, 1)
    );
    Ok(())
}
