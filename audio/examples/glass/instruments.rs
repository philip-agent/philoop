use super::*;

pub fn render(c: Block<'_>) -> Result<Signal> {
    let voice = c.node["function"].as_str().unwrap();
    let rate = c.rate as f64;
    let width = match voice {
        "bloom" => 4,
        "bass" | "drum" => 1,
        _ => 2,
    };
    let mut out = Signal::new(width, c.stop)?;
    let hardness = c.curve("hardness", 0.)?;
    for (index, e) in c.events.iter().enumerate() {
        let at = num(&e["frame"]);
        let n = (c.stop - at).min(match voice {
            "strike" => (1.85 * rate) as usize,
            "bloom" => (3.48 * rate).round() as usize,
            "bass" => num(&e["length"]),
            "drum" => c.rate / 2,
            "air" => (0.28 * rate) as usize,
            _ => bail!("unknown voice"),
        });
        let vel = e["velocity"].as_f64().unwrap_or(1.);
        let key = e["note"].as_f64().unwrap_or(0.);
        let pan = if voice == "air" {
            0.75 - 0.5 * c.uniform(index as u64)
        } else {
            0.5 + 0.35 * (key * 4.1 + at as f64 / rate).sin()
        };
        let f = TAU * freq(key);
        if voice == "bloom" {
            for (j, note) in e["notes"].as_array().unwrap().iter().enumerate() {
                for k in 0..2 {
                    let start = TAU * (c.uniform((index * 8 + j * 2 + k) as u64) - 0.5);
                    let hz = freq(x(note)) * [0.998, 1.002][k];
                    let row = out.row_mut((j + k + num(&e["rotation"])) % 4);
                    for i in 0..n {
                        let t = i as f64 / rate;
                        let p = start + TAU * hz * t;
                        let env = (1. - (-5. * t).exp()) * ((3.4 - t) / 1.2).clamp(0., 1.).powi(2);
                        row[at + i] += (env
                            * (p.sin() + 0.22 * (2. * p).sin() + 0.11 * (3. * p).sin()))
                            as f32;
                    }
                }
            }
            continue;
        }
        let mut prev = [0.; 2];
        for i in 0..n {
            let t = i as f64 / rate;
            let p = f * t;
            let left = (n - 1 - i) as f64;
            let y = match voice {
                "strike" => {
                    let h = hardness[at] * vel;
                    let tremor = h * (-12. * t).exp() * (1.414 * p).sin();
                    let mut modes = 0.;
                    for (ratio, weight, decay) in [
                        (1f64, 1., 3.2),
                        (2.005, 0.43, 6.),
                        (3.87, 0.25, 10.),
                        (6.31, 0.16, 25.),
                    ] {
                        let bend = h * ratio.powf(1.3) * (1. - (-27. * t).exp());
                        modes += weight * (-decay * t).exp() * (p * ratio + bend + tremor).sin();
                    }
                    modes * vel * (1. - (-850. * t).exp()) * (left / 192.).min(1.)
                }
                "bass" => {
                    (1.35 * p.sin() + 0.45 * (2. * p).sin() * (-4. * t).exp()).tanh()
                        * (1. - (-170. * t).exp())
                        * (left / rate * 14.).min(1.)
                        * (-1.2 * t).exp()
                }
                "drum" => {
                    vel * (TAU * (49. * t + 3.1 * (1. - (-42. * t).exp()))).sin()
                        * (-10. * t).exp()
                        * (1. - (-2500. * t).exp())
                }
                _ => {
                    let z = 2 * (at + i) as u64;
                    let noise =
                        (-2. * (1. - c.uniform(z)).ln()).sqrt() * (TAU * c.uniform(z + 1)).cos();
                    let a = if e["rim"] == true {
                        ((noise - prev[0]) * 0.34 + 0.5 * (TAU * t * 204.).sin() * (-16. * t).exp())
                            * (-28. * t).exp()
                            * (1. + 0.7 * (176. * t).sin())
                    } else {
                        (noise - 2. * prev[1] + prev[0]) * 0.15 * (-x(&e["decay"]) * t).exp()
                    };
                    prev = [prev[1], noise];
                    vel * a * (1. - (-1500. * t).exp())
                }
            };
            if width == 1 {
                out.data[at + i] += y as f32;
            } else {
                out.row_mut(0)[at + i] += ((1. - pan).sqrt() * y) as f32;
                out.row_mut(1)[at + i] += (pan.sqrt() * y) as f32;
            }
        }
    }
    Ok(out)
}
