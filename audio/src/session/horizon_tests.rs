//! Drive the real device ring without CPAL, a timer or a page worker.
//! Thus an incorrectly primed page cannot happen to arrive during the test.
use super::*;
use std::collections::VecDeque;

struct Sink {
    writer: Session,
    render: Engine,
    receiver: Receiver,
    replies: VecDeque<(Status, u64)>,
}

impl Sink {
    fn new(block: usize) -> Result<Self> {
        let mut writer = Session::new(48000, block, Output::Manual)?;
        let render = writer.manual.take().unwrap();
        let link = Arc::new(Link::create()?);
        writer.stop.0.link.set(link.clone()).ok().unwrap();
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("index.wav");
        let mut file = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for i in 1..=300000 {
            file.write_sample(i as f32)?;
        }
        file.finalize()?;
        writer.wav(1, &path)?;
        link.data().size.store(block as u64, SeqCst);
        Ok(Self {
            writer,
            render,
            receiver: Receiver {
                link,
                request: 0,
                priming: false,
            },
            replies: VecDeque::new(),
        })
    }
    fn render(&mut self) {
        let mut block = vec![[0.; 2]; self.writer.block];
        self.render.process(&mut block);
        let d = self.receiver.link.data();
        assert!(d.write.load(SeqCst) - d.read.load(SeqCst) + block.len() as u64 <= CAP as u64);
        enqueue(d, self.render.state.epoch, &block);
        self.replies
            .push_back((self.render.state, self.render.started));
    }
    fn consume(&mut self, expected: Option<u64>) {
        let mut data = vec![0.; self.writer.block * 2];
        self.receiver.consume(&mut data, true);
        let (status, started) = self.replies.pop_front().unwrap();
        self.writer.feedback.write(status, started);
        assert_eq!(
            (status.fault, status.gaps, status.misses),
            (None, 0, 0),
            "{status:?}"
        );
        assert_eq!(self.receiver.link.data().underrun.load(SeqCst), 0);
        for (i, x) in data.as_chunks::<2>().0.iter().enumerate() {
            let value = expected.map_or(0., |p| (p + i as u64 + 1) as f32);
            assert_eq!(*x, [value; 2], "sample {i} at {status:?}");
        }
    }
}

fn clip(start: u64, offset: u64) -> Edit {
    Edit::Put(Hit {
        id: 7,
        bus: 1,
        start,
        stop: 270000,
        offset,
        fade_in: 0,
        fade_out: 0,
        release: 0,
        level: [1.; 2],
        source: Source::Media(1),
    })
}

fn check_move(block: usize, lead: usize) -> Result<()> {
    let mut s = Sink::new(block)?;
    for _ in 0..2 {
        s.render();
        s.consume(None);
    }
    s.writer.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            clip(200000, 0),
        ],
    )?;
    s.writer.play(0, vec![[50000, 260000]], true)?;
    s.render();
    s.consume(None);
    let reported = 50000 + block as u64;
    for _ in 0..lead {
        s.render();
    }
    let first = reported + lead as u64 * block as u64;
    assert_eq!(s.render.state.position, first);
    assert_eq!(s.writer.status().position, reported);
    s.writer.submit(1, 2, vec![clip(1000, 113)])?;
    assert_eq!(s.writer.status().revision, 1);
    let at = s.render.state.clock;
    if block == 4096 {
        assert_eq!((reported, first, at), (54096, 66384, 24576));
    }
    s.render();
    assert_eq!(s.writer.status().position, reported);
    for _ in 0..lead {
        s.consume(None);
    }
    s.consume(Some(first - 1000 + 113));
    let status = s.writer.status();
    assert_eq!(
        (status.revision, status.applied_at, status.position),
        (2, at, first + block as u64)
    );

    // A queued seek, then another edit before its position is heard.
    let visits = vec![[30000, 250000]];
    s.writer.play_from(0, visits, true, 0, 130000)?;
    s.writer.submit(2, 3, vec![clip(2345, 123)])?;
    for i in 0..lead {
        if i >= 3 {
            s.writer.media.sync(&s.render)?;
        }
        s.render();
    }
    assert!(s.writer.status().starting);
    s.writer.submit(3, 4, vec![clip(4567, 60000)])?;
    s.render();
    for i in 0..lead {
        s.consume(Some(130000 + i as u64 * block as u64 - 2345 + 123));
    }
    s.consume(Some(130000 + lead as u64 * block as u64 - 4567 + 60000));
    assert_eq!(s.writer.status().revision, 4);

    s.writer
        .play_from(0, vec![[20000, 90000]], true, 0, 40000)?;
    s.render();
    let epoch = s.writer.stop_handle().stop();
    s.consume(None);
    s.render();
    s.consume(None);
    assert!(!s.writer.status().playing);
    s.writer.play(epoch, vec![[90000, 140000]], false)?;
    s.render();
    s.consume(Some(90000 - 4567 + 60000));
    Ok(())
}

#[test]
fn move_at_device_write_head() -> Result<()> {
    check_move(4096, 3)
}
#[test]
fn small_blocks_with_short_and_long_lead() -> Result<()> {
    check_move(128, 3)?;
    check_move(128, 66)
}

#[test]
fn unaligned_ring_refill_includes_the_retained_tail() -> Result<()> {
    let mut s = Sink::new(3000)?;
    s.render();
    s.consume(None);
    // After startup the measured request can grow to a whole ring.
    // Six 3000-frame blocks cover it, leaving 1616 frames unqueued.
    let link = &s.receiver.link;
    link.data().size.store(CAP as u64, SeqCst);
    let burst = link.burst(3000);
    assert_eq!(burst, 18000);
    let Edit::Put(mut hit) = clip(0, 4095) else {
        unreachable!()
    };
    hit.source = Source::Varispeed {
        media: 1,
        speed: 3.5,
    };
    s.writer.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Put(hit),
        ],
    )?;
    s.writer.play_from(0, vec![[0, 50000]], false, 0, 4095)?;
    let mut block = vec![[0.; 2]; 3000];
    for n in 0..6 {
        assert!(s.render.device_block(&mut block, burst));
        for (i, x) in block.iter().enumerate() {
            let age = 4095 + 3000 * n + i;
            assert_eq!(*x, [4096. + age as f32 * 3.5; 2]);
        }
    }
    assert!(!s.render.device_block(&mut block, burst));
    assert_eq!(s.render.state.position, 4095 + 18000);
    Ok(())
}
