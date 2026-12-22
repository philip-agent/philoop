//! Measure trim and Stop through observed PCM at the independent sink.
//! The moved hit stays outside the route. Its timer covers submission only.
//! cargo run --release --locked --example session_latency
use anyhow::{ensure, Result};
use philoop_engine::session::*;
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

struct Tone;
impl Voice for Tone {
    fn sample(&self, age: u64) -> [f32; 2] {
        [0.5, (age % 8192) as f32 / 16384.]
    }
}
fn hit(id: u64, bus: u64, start: u64, len: u64) -> Edit {
    Edit::Put(Hit {
        id,
        bus,
        start,
        stop: start + len,
        level: [1.; 2],
        offset: 0,
        fade_in: 0,
        fade_out: 0,
        release: 0,
        source: Source::Voice(Arc::new(Tone)),
    })
}
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.
}
fn report(label: &str, mut data: Vec<f64>) {
    data.sort_by(f64::total_cmp);
    let p = |n: usize| data[(data.len() * n).div_ceil(100) - 1];
    println!(
        "{label} ms p50={:.4} p95={:.4} p99={:.4} max={:.4}",
        p(50usize),
        p(95),
        p(99),
        p(100)
    );
}
fn wait(s: &Session, ready: impl Fn(Status) -> bool) -> Result<Status> {
    let t = Instant::now();
    loop {
        let state = s.status();
        ensure!(!state.failed && ms(t) < 2000., "sink stalled: {state:?}");
        if ready(state) {
            return Ok(state);
        }
        thread::sleep(Duration::from_micros(100));
    }
}
fn run(n: u64) -> Result<()> {
    let cold = Instant::now();
    let mut s = Session::new(48000, 128, Output::Paced)?;
    let stop = s.stop_handle();
    let bus = |id, level| Edit::Bus {
        id,
        parent: None,
        level,
    };
    let mut edits = vec![
        bus(1, [1., 0.]),
        bus(2, [0., 1.]),
        hit(1, 1, 0, 960000),
        hit(2, 2, 0, 960000),
    ];
    for i in 0..n {
        edits.push(hit(i + 3, 1, 960000 + i * 128, 64));
    }
    s.submit(0, 1, edits)?;
    let prepared = ms(cold);
    let play = Instant::now();
    s.play(stop.epoch(), vec![[0, 960000]], true)?;
    let started = wait(&s, |a| a.playing)?;
    println!(
        "{n} future events, prepare={prepared:.3} ms, first Play={:.3} ms",
        ms(play)
    );
    let mut rev = 1;
    let mut moves = vec![];
    let mut gains = vec![];
    let mut next = vec![];
    let mut submit = vec![];
    let mut stops = vec![];
    let mut clock = s.capture().len() as u64;
    for i in 0..100 {
        let t = Instant::now();
        s.submit(rev, rev + 1, vec![hit(3, 1, 960000 + i, 64)])?;
        moves.push(ms(t));
        rev += 1;
        for (level, stats) in [(0.5, &mut gains), (1., &mut next)] {
            let t = Instant::now();
            s.submit(
                rev,
                rev + 1,
                vec![Edit::Level {
                    id: 1,
                    level: [level, 0.],
                    ramp: 64,
                }],
            )?;
            submit.push(ms(t));
            rev += 1;
            let applied = wait(&s, |a| a.revision == rev)?;
            let pcm = s.capture();
            let changed = (applied.applied_at - clock) as usize;
            ensure!(
                pcm[changed][0] != (1.5 - level) * 0.5 && pcm[changed + 63][0] == level * 0.5,
                "missing adjustment"
            );
            stats.push(ms(t));
            for (k, x) in pcm.iter().enumerate() {
                ensure!(
                    x[1].to_bits()
                        == Tone.sample(clock + k as u64 - started.started_at)[1].to_bits(),
                    "bed drift"
                );
            }
            clock += pcm.len() as u64;
            thread::sleep(Duration::from_secs_f64(1. / 60.).saturating_sub(t.elapsed()));
        }
    }
    for _ in 0..100 {
        s.capture();
        let t = Instant::now();
        let epoch = stop.stop();
        wait(&s, |a| a.epoch == epoch && !a.playing)?;
        let pcm = s.capture();
        ensure!(
            pcm.len() >= 128 && pcm[pcm.len() - 128..].iter().all(|x| *x == [0.; 2]),
            "audible stopped block"
        );
        stops.push(ms(t));
        s.play(epoch, vec![[0, 960000]], true)?;
        wait(&s, |a| a.playing)?;
    }
    report("out-of-route move submit", moves);
    report("trim submit", submit);
    report("trim PCM", gains);
    report("next PCM", next);
    report("stop PCM", stops);
    let status = s.status();
    println!("{:?}", s.timing());
    println!(
        "active misses={} gaps={} dropped={} clock={}",
        status.misses, status.gaps, status.capture_dropped, status.clock
    );
    Ok(())
}
fn main() -> Result<()> {
    for n in [1000, 10000, 50000] {
        run(n)?;
    }
    Ok(())
}
