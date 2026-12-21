//! Single scheduler, single renderer. The consumed position can lag the
//! render position by an entire device ring. It is never a prefetch hint.
use super::*;

// The low byte counts published commands. The upper bits name the next
// writable block. One atomic swap both closes that block and claims its
// commands, so a late publisher cannot slip a stale read head into it.
const COUNT: u64 = 255;
const UPDATING: u64 = COUNT + 1;
const _: () = assert!(QUEUE <= COUNT as usize);

#[derive(Default)]
pub(super) struct Horizon {
    gate: AtomicU64,
    position: AtomicU64,
    serial: AtomicU64,
}

impl Horizon {
    // Render thread only. No retry, even during a slow submission.
    pub fn claim(&self) -> usize {
        let generation = self.gate.load(SeqCst) & !COUNT;
        (self.gate.swap(generation.wrapping_add(UPDATING), SeqCst) & COUNT) as usize
    }

    // Render thread only. Whether commands wait for the next block.
    #[cfg(feature = "devices")]
    pub fn pending(&self) -> bool {
        self.gate.load(SeqCst) & COUNT != 0
    }

    pub fn open(
        &self,
        state: &Status,
        (visits, wrap): (&[[u64; 2]], Option<u64>),
        started: u64,
        frames: usize,
    ) {
        let mut projected = *state;
        projected.advance_by(visits, wrap, frames as u64);
        self.position.store(projected.position, SeqCst);
        self.serial.store(started, SeqCst);
        self.gate.fetch_add(UPDATING, SeqCst);
    }

    // Scheduler only. A queued Start precedes any following revision. Until
    // the renderer has claimed it, use that Start's exact frame. Afterwards
    // use the projected position, even if consumption still reports starting.
    pub(super) fn read(&self, serial: u64, requested: u64) -> Result<(u64, u64)> {
        let start = std::time::Instant::now();
        loop {
            let stamp = self.gate.load(SeqCst);
            if stamp & UPDATING == 0 {
                let frame = if self.serial.load(SeqCst) == serial {
                    self.position.load(SeqCst)
                } else {
                    requested
                };
                if self.gate.load(SeqCst) == stamp {
                    return Ok((stamp, frame));
                }
            }
            ensure!(
                start.elapsed() < std::time::Duration::from_millis(20),
                "render boundary unavailable"
            );
            std::thread::yield_now();
        }
    }

    pub fn publish(&self) {
        self.gate.fetch_add(1, SeqCst);
    }
    pub fn prepare<T>(
        &self,
        serial: u64,
        requested: u64,
        mut stage: impl FnMut(u64) -> Result<T>,
    ) -> Result<T> {
        for _ in 0..16 {
            let (stamp, frame) = self.read(serial, requested)?;
            let pins = stage(frame)?;
            if self
                .gate
                .compare_exchange(stamp, stamp + 1, SeqCst, SeqCst)
                .is_ok()
            {
                return Ok(pins);
            }
        }
        anyhow::bail!("stream preparation fell behind playback; retry revision")
    }
}

/// How playback moved to a different place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Jump {
    None,
    /// The next visit of a play order.
    Visit,
    /// Repeat started over. Holds the frame where the pass ended.
    Loop(u64),
    /// A route that rings out passed its end. Holds that frame.
    End(u64),
}

impl Status {
    /// The frame where the current visit ends or, for a repeating song
    /// that has not yet passed its end, where it starts over.
    pub(super) fn turn(&self, visits: &[[u64; 2]], wrap: Option<u64>) -> (u64, bool) {
        if self.ended_at.is_some() {
            return (u64::MAX, false);
        }
        let end = visits[self.visit][1];
        match wrap {
            Some(w) if self.repeat && self.position < w && w < end => (w, true),
            _ => (end, false),
        }
    }
    // Advance across whole spans for the projection and single samples for
    // DSP. Work is bounded by the block length even for one-frame visits.
    // A song route keeps playing through the silence after its end unless
    // it repeats, and a playhead already past the end never jumps back.
    pub(super) fn advance_by(
        &mut self,
        visits: &[[u64; 2]],
        wrap: Option<u64>,
        mut frames: u64,
    ) -> Jump {
        let mut jump = Jump::None;
        while self.playing && frames > 0 {
            let (end, wraps) = self.turn(visits, wrap);
            let take = frames.min(end - self.position);
            frames -= take;
            self.position += take;
            if self.position < end {
                break;
            }
            let looped = wraps || self.visit + 1 == visits.len();
            if looped && !wraps && !self.repeat {
                if self.ring {
                    self.ended_at = Some(end);
                    jump = Jump::End(end);
                    continue;
                }
                self.playing = false;
                break;
            }
            if looped {
                self.iteration += 1;
                self.visit = 0;
            } else {
                self.visit += 1;
            }
            let next = visits[self.visit][0];
            if self.position != next {
                jump = if looped { Jump::Loop(end) } else { Jump::Visit };
            }
            self.position = next;
        }
        jump
    }
}

#[test]
fn advancing_during_preparation_requires_a_fresh_head() -> Result<()> {
    let h = Horizon::default();
    // A pending seek is claimed while its following edit is preparing.
    // The in-flight block straddles a discontinuity and ends at 100111.
    h.publish();
    let mut observed = Vec::new();
    let installed = h.prepare(1, 49983, |frame| {
        observed.push(frame);
        if observed.len() == 1 {
            assert_eq!(h.claim(), 1);
            h.open(
                &Status {
                    position: 49983,
                    playing: true,
                    ..Status::default()
                },
                (&[[0, 50000], [100000, 150000]], None),
                1,
                128,
            );
        }
        Ok(frame)
    })?;
    assert_eq!(observed, [49983, 100111]);
    assert_eq!(installed, 100111);
    assert_eq!(h.claim(), 1);
    Ok(())
}

#[test]
fn a_song_repeats_at_its_end_and_otherwise_plays_into_silence() -> Result<()> {
    let mut s = Session::new(48000, 16, Output::Manual)?;
    // Each sample names its frame plus one. Silence is zero.
    s.pcm(1, (1..=300).map(|i| [i as f32; 2]).collect())?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Put(Hit {
                id: 2,
                bus: 1,
                start: 0,
                stop: 300,
                offset: 0,
                fade_in: 0,
                fade_out: 0,
                release: 0,
                level: [1.; 2],
                source: Source::Media(1),
            }),
        ],
    )?;
    let heard = |s: &mut Session, n: usize| -> Result<Vec<u64>> {
        Ok(s.pull(n)?.iter().map(|x| x[0] as u64).collect())
    };
    // Without Repeat the playhead runs on past the end of the song.
    s.play_song_from(0, [100, 1000], false, 90)?;
    assert_eq!(heard(&mut s, 20)?, (91..=110).collect::<Vec<_>>());
    // Turning Repeat on after the end keeps playing forward.
    s.set_repeat(0, true)?;
    assert_eq!(heard(&mut s, 10)?, (111..=120).collect::<Vec<_>>());
    // Before the end, Repeat starts over at the end.
    s.play_song_from(0, [100, 1000], true, 95)?;
    assert_eq!(heard(&mut s, 10)?, [96, 97, 98, 99, 100, 1, 2, 3, 4, 5]);
    assert_eq!(s.status().iteration, 1);
    // The end moves while the song plays.
    s.set_wrap(0, 8)?;
    assert_eq!(heard(&mut s, 6)?, [6, 7, 8, 1, 2, 3]);
    s.set_wrap(0, 2)?;
    assert_eq!(heard(&mut s, 3)?, [4, 5, 6]);
    // The route itself still ends.
    s.play_song_from(0, [100, 200], false, 195)?;
    assert_eq!(heard(&mut s, 8)?, [196, 197, 198, 199, 200, 0, 0, 0]);
    assert!(!s.status().playing);
    assert!(s.play_song_from(0, [300, 200], false, 0).is_err());
    Ok(())
}

#[test]
fn a_loop_lets_echoes_and_releases_ring_into_the_next_pass() -> Result<()> {
    // Each sample names the note's age plus one.
    struct Age;
    impl Voice for Age {
        fn sample(&self, age: u64) -> Stereo {
            [age as f32 + 1.; 2]
        }
    }
    let note = |id, [start, stop, release]: [u64; 3], source| {
        Edit::Put(Hit {
            id,
            bus: 1,
            start,
            stop,
            offset: 0,
            fade_in: 0,
            fade_out: 0,
            release,
            level: [1.; 2],
            source,
        })
    };
    let heard = |s: &mut Session, n: usize| -> Result<Vec<f32>> {
        Ok(s.pull(n)?.iter().map(|x| x[0]).collect())
    };
    let bus = Edit::Bus {
        id: 1,
        parent: None,
        level: [1.; 2],
    };
    let voice = || Source::Voice(Arc::new(Age));
    let mut s = Session::new(48000, 16, Output::Manual)?;
    s.submit(
        0,
        1,
        vec![
            bus,
            // Ends at 80 and releases until 110.
            note(2, [60, 110, 30], voice()),
            // Still held when the loop starts over at 100.
            note(3, [90, 120, 10], voice()),
        ],
    )?;
    s.play(0, vec![[0, 100]], true)?;
    let first = heard(&mut s, 100)?;
    assert_eq!(
        first[60..90],
        (1..=30).map(|x| x as f32).collect::<Vec<_>>()
    );
    assert_eq!(
        first[90..],
        (0..10).map(|i| 32. + 2. * i as f32).collect::<Vec<_>>()
    );
    // The release finishes in the next pass. The held note fades out over
    // 5 ms (240 frames) instead of stopping with a click.
    let second = heard(&mut s, 100)?;
    for (k, y) in second[..20].iter().enumerate() {
        let release = if k < 10 { 41. + k as f32 } else { 0. };
        let held = (11. + k as f32) * (240 - k) as f32 / 241.;
        assert!((y - (release + held)).abs() < 1e-4, "frame {k}: {y}");
    }
    assert_eq!(second[20..60], [0.; 40]);
    assert_eq!(second[60..], first[60..]);

    // An echo after the end of the song carries into the next pass.
    let mut s = Session::new(48000, 16, Output::Manual)?;
    s.pcm(1, vec![[1.; 2]; 10])?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Insert {
                id: 1,
                effect: Box::new(Delay::new(vec![(30, [0.5; 2])], u64::MAX, 0)?),
            },
            note(2, [90, 100, 0], Source::Media(1)),
        ],
    )?;
    s.play_song_from(0, [100, 1000], true, 80)?;
    let first = heard(&mut s, 20)?;
    assert_eq!(first[10..], [1.; 10]);
    let second = heard(&mut s, 40)?;
    assert_eq!(second[..20], [0.; 20]);
    assert_eq!(second[20..30], [0.5; 10]);
    assert_eq!(second[30..], [0.; 10]);
    Ok(())
}

#[test]
fn a_jump_keeps_a_playing_mix_ringing_and_a_stopped_one_starts_cold() -> Result<()> {
    let heard = |s: &mut Session, n: usize| -> Result<Vec<f32>> {
        Ok(s.pull(n)?.iter().map(|x| x[0]).collect())
    };
    let mut s = Session::new(48000, 16, Output::Manual)?;
    // A hit of ten frames at frame 10 and its echo 30 frames later.
    s.pcm(1, vec![[1.; 2]; 10])?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Insert {
                id: 1,
                effect: Box::new(Delay::new(vec![(30, [0.5; 2])], u64::MAX, 0)?),
            },
            Edit::Put(Hit {
                id: 2,
                bus: 1,
                start: 10,
                stop: 20,
                offset: 0,
                fade_in: 0,
                fade_out: 0,
                release: 0,
                level: [1.; 2],
                source: Source::Media(1),
            }),
        ],
    )?;
    s.play(0, vec![[0, 1000]], false)?;
    assert_eq!(heard(&mut s, 40)?[10..20], [1.; 10]);
    // Moved while its echo is still in the delay line, the song plays on
    // from frame 500 and the echo rings there, as at the loop point.
    s.jump_from(0, vec![[0, 1000]], false, 0, 500)?;
    let moved = heard(&mut s, 20)?;
    assert_eq!(moved[..10], [0.5; 10]);
    assert_eq!(moved[10..], [0.; 10]);
    assert_eq!((s.status().position, s.status().visit), (520, 0));
    // A seek through play_from starts the effects fresh instead.
    s.play(0, vec![[0, 1000]], false)?;
    s.pull(40)?;
    s.play_from(0, vec![[0, 1000]], false, 0, 500)?;
    assert_eq!(heard(&mut s, 20)?, [0.; 20]);
    // So does a jump once the song has stopped: nothing plays to keep.
    let epoch = s.stop_handle().stop();
    s.pull(16)?;
    s.jump_from(epoch, vec![[0, 1000]], false, 0, 15)?;
    let cold = heard(&mut s, 40)?;
    assert_eq!(cold[..5], [1.; 5]);
    assert_eq!(cold[5..30], [0.; 25]);
    assert_eq!(cold[30..35], [0.5; 5]);
    // A song jumps as one long visit and still starts over at its end.
    s.play_song_from(epoch, [100, 1000], true, 0)?;
    s.pull(40)?;
    s.jump_song_from(epoch, [100, 1000], true, 95)?;
    assert_eq!(heard(&mut s, 10)?, [0.5; 10]);
    let status = s.status();
    assert_eq!((status.position, status.iteration), (5, 1));
    Ok(())
}

#[test]
fn a_new_graph_plays_on_from_where_the_song_is() -> Result<()> {
    let mut s = Session::new(48000, 16, Output::Manual)?;
    // Each sample names its frame plus one.
    s.pcm(1, (1..=1000).map(|i| [i as f32; 2]).collect())?;
    let graph = |level: f32, echo: bool| -> Result<Vec<Edit>> {
        let mut edits = vec![Edit::Bus {
            id: 1,
            parent: None,
            level: [level; 2],
        }];
        if echo {
            edits.push(Edit::Insert {
                id: 1,
                effect: Box::new(Delay::new(vec![(30, [0.5; 2])], u64::MAX, 0)?),
            });
        }
        edits.push(Edit::Put(Hit {
            id: 2,
            bus: 1,
            start: 0,
            stop: 1000,
            offset: 0,
            fade_in: 0,
            fade_out: 0,
            release: 0,
            level: [1.; 2],
            source: Source::Media(1),
        }));
        Ok(edits)
    };
    s.submit(0, 1, graph(1., true)?)?;
    s.play(0, vec![[0, 1000]], false)?;
    s.pull(100)?;
    // The whole graph again while it plays, at half level and without the
    // echo. The song goes on from frame 100 with no Stop.
    s.replace(1, 2, graph(0.5, false)?)?;
    let next = s.pull(10)?;
    for (i, x) in next.iter().enumerate() {
        assert_eq!(x[0], (101 + i) as f32 * 0.5, "frame {i}");
    }
    let status = s.status();
    assert!(status.playing);
    assert_eq!((status.position, status.revision), (110, 2));
    // A graph that cannot be built leaves the running one playing.
    let unknown = Edit::Level {
        id: 9,
        level: [1.; 2],
        ramp: 0,
    };
    assert!(s.replace(2, 3, vec![unknown]).is_err());
    assert_eq!(s.pull(1)?[0][0], 111. * 0.5);
    // Edits apply to the new graph as to any other.
    s.submit(
        2,
        3,
        vec![Edit::Level {
            id: 1,
            level: [1.; 2],
            ramp: 0,
        }],
    )?;
    assert_eq!(s.pull(1)?[0][0], 112.);
    Ok(())
}

#[test]
fn a_new_route_keeps_a_playing_loop_where_it_is() -> Result<()> {
    let heard = |s: &mut Session, n: usize| -> Result<Vec<f32>> {
        Ok(s.pull(n)?.iter().map(|x| x[0]).collect())
    };
    let count = |from: u64, n: u64| (from..from + n).map(|i| i as f32).collect::<Vec<_>>();
    let mut s = Session::new(48000, 16, Output::Manual)?;
    // Each sample names its frame plus one.
    s.pcm(1, (1..=300).map(|i| [i as f32; 2]).collect())?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Put(Hit {
                id: 2,
                bus: 1,
                start: 0,
                stop: 300,
                offset: 0,
                fade_in: 0,
                fade_out: 0,
                release: 0,
                level: [1.; 2],
                source: Source::Media(1),
            }),
        ],
    )?;
    s.play(0, vec![[0, 100]], true)?;
    assert_eq!(heard(&mut s, 40)?, count(1, 40));
    // Made longer, the loop plays on past its old end.
    s.reroute(0, vec![[0, 200]], true)?;
    assert_eq!(heard(&mut s, 80)?, count(41, 80));
    assert_eq!(s.status().started_at, 0);
    // Shorter than where it is, it plays the same point of the new loop.
    s.reroute(0, vec![[0, 50]], true)?;
    assert_eq!(heard(&mut s, 40)?, [count(21, 30), count(1, 10)].concat());
    assert_eq!(s.status().iteration, 1);
    // Stopped, a new route waits for Play.
    let epoch = s.stop_handle().stop();
    s.pull(16)?;
    s.reroute(epoch, vec![[0, 300]], true)?;
    assert_eq!(heard(&mut s, 16)?, [0.; 16]);
    assert!(!s.status().playing);
    Ok(())
}

#[test]
fn a_route_rings_out_with_nothing_new_after_its_end() -> Result<()> {
    // Each sample names the note's age plus one.
    struct Age;
    impl Voice for Age {
        fn sample(&self, age: u64) -> Stereo {
            [age as f32 + 1.; 2]
        }
    }
    let hit = |id, [start, stop, release]: [u64; 3], source| {
        Edit::Put(Hit {
            id,
            bus: 1,
            start,
            stop,
            offset: 0,
            fade_in: 0,
            fade_out: 0,
            release,
            level: [1.; 2],
            source,
        })
    };
    let mut s = Session::new(48000, 16, Output::Manual)?;
    s.pcm(1, vec![[1000.; 2]; 200])?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Insert {
                id: 1,
                effect: Box::new(Delay::new(vec![(30, [0.5; 2])], u64::MAX, 0)?),
            },
            // Ends at 80 and releases until 110.
            hit(2, [60, 110, 30], Source::Voice(Arc::new(Age))),
            // Starts at the end and never sounds.
            hit(3, [100, 150, 0], Source::Voice(Arc::new(Age))),
            // A clip over the end stops there.
            hit(4, [95, 200, 0], Source::Media(1)),
        ],
    )?;
    // The bus input of the song played straight, and after the end.
    let song = |m: u64| {
        let note = if (60..110).contains(&m) { m - 59 } else { 0 };
        let clip = if (95..200).contains(&m) { 1000 } else { 0 };
        (note + clip) as f32
    };
    let after = |m: u64| if m < 110 { (m - 59) as f32 } else { 0. };
    s.play_out(0, vec![[0, 100]], 0)?;
    let heard: Vec<f32> = s.pull(160)?.iter().map(|x| x[0]).collect();
    for (n, y) in heard.iter().enumerate() {
        let n = n as u64;
        let input = |m: u64| if m < 100 { song(m) } else { after(m) };
        let echo = if n >= 30 { 0.5 * input(n - 30) } else { 0. };
        assert_eq!(*y, input(n) + echo, "frame {n}");
    }
    // The echoes ring on and the playhead keeps counting.
    assert!(heard[100..130].iter().any(|y| *y > 400.));
    let status = s.status();
    assert!(status.playing && status.ring);
    assert_eq!((status.position, status.ended_at), (160, Some(100)));
    Ok(())
}

#[test]
fn sustained_race_cannot_publish_a_stale_head() {
    let h = Horizon::default();
    let mut position = 0;
    let result = h.prepare(0, 0, |frame| {
        assert_eq!(position, frame);
        assert_eq!(h.claim(), 0);
        let s = Status {
            position,
            playing: true,
            ..Status::default()
        };
        h.open(&s, (&[[0, 100000]], None), 0, 128);
        position += 128;
        Ok(frame)
    });
    assert!(result.is_err());
    assert_eq!(h.claim(), 0);
}
