use super::*;

fn mul([a, b]: [f64; 2], [c, d]: [f64; 2]) -> [f64; 2] {
    [a * c - b * d, a * d + b * c]
}
// Iterative radix two, with inverse normalization at the end.
fn fft(a: &mut [[f64; 2]], inverse: bool) {
    let n = a.len();
    for i in 1..n {
        let j = i.reverse_bits() >> (usize::BITS - n.ilog2());
        if i < j {
            a.swap(i, j);
        }
    }
    for power in 1..=n.ilog2() {
        let size = 1 << power;
        let step = if inverse { TAU } else { -TAU } / size as f64;
        let w = [step.cos(), step.sin()];
        for chunk in a.chunks_exact_mut(size) {
            let mut z = [1., 0.];
            for i in 0..size / 2 {
                let [r, s] = chunk[i];
                let [t, u] = mul(chunk[i + size / 2], z);
                chunk[i] = [r + t, s + u];
                chunk[i + size / 2] = [r - t, s - u];
                z = mul(z, w);
            }
        }
    }
    if inverse {
        for pair in a {
            for v in pair {
                *v /= n as f64;
            }
        }
    }
}
fn spectrum(row: &[f32], size: usize) -> Vec<[f64; 2]> {
    let mut v = vec![[0.; 2]; size];
    for (x, y) in v.iter_mut().zip(row) {
        x[0] = *y as f64;
    }
    fft(&mut v, false);
    v
}
pub fn bass_fraction(s: &Signal, rate: usize) -> f64 {
    let n = s.frames.next_power_of_two();
    let (mut low, mut total) = (0., 0.);
    for ch in 0..s.channels {
        for (i, [a, b]) in spectrum(s.row(ch), n)
            .into_iter()
            .take(n / 2 + 1)
            .enumerate()
        {
            let power = a * a + b * b;
            if i * rate < 100 * n {
                low += power;
            }
            total += power;
        }
    }
    low / total.max(f64::MIN_POSITIVE)
}

pub fn render(c: Block<'_>) -> Result<Signal> {
    let n = c.stop;
    let rate = c.rate as f64;
    let mut out = Signal::new(2, n)?;
    match c.node["function"].as_str().unwrap() {
        "orbit" => {
            let q = &c.inputs["quad"];
            for (i, m) in c.curve("move", 0.)?.into_iter().enumerate() {
                let [a, b, d, e] = [0, 1, 2, 3].map(|j| q.row(j)[i] as f64);
                out.row_mut(0)[i] = (a + 0.53 * b + m * e + (1. - m) * d) as f32;
                out.row_mut(1)[i] = (d + 0.53 * e + m * b + (1. - m) * a) as f32;
            }
        }
        "pump" => {
            let mut prev = 0f64;
            let pole = (-96. / (rate * 0.115)).exp();
            let env: Vec<_> = c.inputs["trigger"]
                .row(0)
                .chunks(96)
                .map(|chunk| {
                    prev = chunk.iter().fold(prev * pole, |a, x| a.max(x.abs() as f64));
                    prev
                })
                .collect();
            for (i, depth) in c.curve("depth", 0.)?.into_iter().enumerate() {
                let pos = (i + 90) as f64 / 96.;
                let a = (pos as usize).min(env.len() - 1);
                let b = (a + 1).min(env.len() - 1);
                let gain = 1. - depth * (env[a] + pos.fract() * (env[b] - env[a]));
                for ch in 0..2 {
                    out.row_mut(ch)[i] = c.inputs["music"].row(ch)[i] * gain as f32;
                }
            }
        }
        "reflections" => {
            let src = &c.inputs["send"];
            let delay = (rate * 0.45).round() as usize;
            let taps = batch::network::run(
                &json!({"frames":n,"block":4096,"nodes":[["tap",2,[["echo","tap",delay]]]]}),
                |_, span, ports| {
                    Ok((0..2)
                        .map(|ch| {
                            span.clone()
                                .enumerate()
                                .map(|(i, t)| {
                                    src.row(ch)[t] as f64 + 0.36 * ports["echo"][1 - ch][i].tanh()
                                })
                                .collect()
                        })
                        .collect())
                },
            )?;
            let len = (1.7 * rate) as usize;
            let size = (n + len).next_power_of_two();
            for ch in 0..2 {
                let row = out.row_mut(ch);
                for (sec, gain, swap) in [(0.071, 0.21, 1), (0.113, 0.17, 0), (0.75, 0.26, 1)] {
                    let at = (rate * sec).round() as usize;
                    for (sample, dry) in row.iter_mut().skip(at).zip(src.row(ch ^ swap)) {
                        *sample += gain * dry;
                    }
                }
                for i in delay..n {
                    row[i] += (0.55 * taps["tap"][1 - ch][i - delay]) as f32;
                }
                let noise: Vec<_> = (0..len + 10)
                    .map(|i| {
                        let k = 2 * (i + ch * (len + 10)) as u64;
                        (-2. * (1. - c.uniform(k)).ln()).sqrt() * (TAU * c.uniform(k + 1)).cos()
                    })
                    .collect();
                let mut ir = vec![[0.; 2]; size];
                let mut norm = 0.;
                for i in 1300..len {
                    let y = (0..11)
                        .map(|j| noise[i + j] * (1. - (TAU * j as f64 / 10.).cos()) / 10.)
                        .sum::<f64>()
                        * (-4.4 * i as f64 / rate).exp();
                    ir[i][0] = y;
                    norm += y * y;
                }
                fft(&mut ir, false);
                for (h, y) in ir.iter_mut().zip(spectrum(src.row(ch), size)) {
                    *h = mul(*h, y);
                }
                fft(&mut ir, true);
                for (v, [a, _]) in row.iter_mut().zip(ir) {
                    *v += (a * 0.68 / norm.sqrt().max(1e-12)) as f32;
                }
            }
        }
        _ => bail!("unknown effect"),
    }
    Ok(out)
}
