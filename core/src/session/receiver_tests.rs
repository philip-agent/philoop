//! Gated device protocol checks. Only the CPAL callback source is replaced.
//! The child opens the real mapping. Its request/response files are test
//! synchronization outside Receiver::consume, never in the production path.
use super::*;
use std::fs;

const KEY: &str = "AIRLATHE_TEST_RECEIVER";
const DIR: &str = "AIRLATHE_TEST_EXCHANGE";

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
        };
        d.refilled();
        Ok(d)
    }
    fn link(&self) -> &Shared {
        self.writer.stop.0.link.get().unwrap().data()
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
            a.clock == self.read / block * block && ahead >= size + 2 * block
        });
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
        let learning = self.next == 0;
        let path = self.request(n, fragment)?;
        wait(|| path.exists());
        let data = fs::read(path)?;
        assert_eq!(data.len(), n * 8);
        for (i, bytes) in data.as_chunks::<8>().0.iter().enumerate() {
            let x = bytemuck::cast::<_, Stereo>(*bytes);
            assert_eq!(
                x,
                [expected(self.read + i as u64); 2],
                "clock {}",
                self.read + i as u64
            );
        }
        if !learning {
            self.read += n as u64;
        }
        assert_eq!(self.link().read.load(SeqCst), self.read);
        self.refilled();
        let s = self.writer.status();
        assert_eq!((s.fault, s.misses, s.gaps), (None, 0, 0));
        Ok(())
    }
    fn play(&mut self) -> Result<()> {
        self.writer.submit(
            0,
            1,
            vec![
                Edit::Bus {
                    id: 1,
                    parent: None,
                    level: [1.; 2],
                },
                clip(50000),
            ],
        )?;
        self.writer.play(0, vec![[50000, 200000]], false)
    }
}
fn clip(start: u64) -> Edit {
    Edit::Put(Hit {
        id: 7,
        bus: 1,
        start,
        stop: 270000,
        level: [1.; 2],
        offset: 0,
        fade_in: 0,
        fade_out: 0,
        source: Source::Media(1),
    })
}

#[test]
fn move_and_pending_seek_with_three_large_blocks_queued() -> Result<()> {
    let mut d = Device::open(4096)?;
    d.play()?;
    d.callback(4096, 4096, |_| 0.)?; // startup measurement
    for _ in 0..2 {
        d.callback(4096, 4096, |_| 0.)?;
    }
    d.callback(4096, 4096, |x| (x - 8192 + 1) as f32)?;
    assert_eq!((d.writer.status().position, d.written()), (54096, 24576));
    d.writer.submit(1, 2, vec![clip(0)])?;
    for _ in 0..3 {
        d.callback(4096, 4096, |x| (x - 8192 + 1) as f32)?;
    }
    d.callback(4096, 4096, |x| (66384 + x - 24576 + 1) as f32)?;
    let s = d.writer.status();
    assert_eq!((s.revision, s.applied_at, s.position), (2, 24576, 70480));

    let seek = d.written();
    d.writer
        .play_from(0, vec![[50000, 200000]], true, 0, 139263)?;
    d.writer.submit(2, 3, vec![clip(123)])?;
    for _ in 0..3 {
        d.callback(4096, 4096, |x| (66384 + x - 24576 + 1) as f32)?;
    }
    assert!(d.writer.status().starting);
    d.writer.submit(3, 4, vec![clip(50000)])?;
    for _ in 0..3 {
        d.callback(4096, 4096, |x| (139263 + x - seek - 123 + 1) as f32)?;
    }
    d.callback(4096, 4096, |x| (139263 + x - seek - 50000 + 1) as f32)?;
    let s = d.writer.status();
    assert_eq!(
        (s.revision, s.applied_at, s.started_at, s.position),
        (4, seek + 12288, seek, 139263 + 16384)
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
    for _ in 0..4 {
        d.callback(480, 480, shifted)?;
    }
    assert_eq!(d.writer.status().applied_at, at);
    let seek = d.written();
    d.writer
        .play_from(0, vec![[50000, 200000]], true, 0, 130000)?;
    d.writer.submit(2, 3, vec![clip(1234)])?;
    for _ in 0..4 {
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
    d.callback(480, 480, |_| 0.)?;
    for _ in 0..3 {
        d.callback(480, 480, |_| 0.)?;
    }
    assert_eq!(d.written(), 2176);
    let epoch = d.writer.stop_handle().stop();
    d.writer.submit(1, 2, vec![clip(0)])?;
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
fn large_float_and_split_startup_then_true_underrun() -> Result<()> {
    for fragment in [4096, 1024] {
        let mut d = Device::open(128)?;
        d.callback(4096, fragment, |_| 0.)?;
        assert_eq!(
            (d.link().size.load(SeqCst), d.writer.status().clock),
            (4096, 0)
        );
        d.callback(4096, fragment, |_| 0.)?;
        let _ = d.request(8192, 8192)?;
        wait(|| d.writer.status().failed);
        let s = d.writer.status();
        assert_eq!(
            (s.fault, s.fault_at, s.gaps, s.misses),
            (Some(Fault::Underrun), 4096, 8192, 1)
        );
    }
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
