use super::*;
pub fn prepare(out: &Path) -> Result<()> {
    let mut old = 0.;
    let mut brush: Vec<f64> = (0..2400)
        .map(|i| {
            let t = i as f64 / 24000.;
            let noise = (i as f64 * 78231.432).sin() * 37892.;
            let noise = noise.fract();
            let y = (noise - old) * (1. - (-600. * t).exp()) * (-49. * t).exp();
            old = noise;
            y
        })
        .collect();
    let peak = brush.iter().fold(0f64, |a, y| a.max(y.abs()));
    for v in &mut brush {
        *v /= peak;
    }
    batch::media::write_wav(
        &out.join("brush.wav"),
        &json!({"rate":24000,"frames":2400,"channels":1,"pcm16":true}),
        bytemuck::cast_slice(&brush),
    )?;
    fs::write(out.join("voices.rs"), include_bytes!("voices.rs"))?;
    for (variant, swing) in [("straight", false), ("swing", true)] {
        let mut nodes = json!({"grain":{"op":"sample","files":{"audio":"brush.wav"}},
            "wake":{"op":"kernel","source":"voices.rs","function":"foam","inputs":{"dry":"tines"},"params":{"frames":18000},
            "automation":{"send":{"mode":"linear","points":[[0,0.22],[252000,0.92],[336000,0.28],[588000,1.2]]}}},
            "deck":{"op":"mix","inputs":{"wake":"wake"}}});
        for name in ["kick", "bass", "brush", "tines"] {
            nodes[name] =
                json!({"op":"kernel","source":"voices.rs","events":[],"params":{"voice":name}});
            nodes["deck"]["inputs"][name] = json!(name);
        }
        nodes["brush"]["inputs"] = json!({"grain":"grain"});
        for bar in 0..8 {
            let (root, chord) = [
                (38, [65, 69, 72, 76]),
                (31, [64, 67, 71, 74]),
                (36, [64, 67, 71, 74]),
                (33, [60, 64, 67, 74]),
            ][bar % 4];
            let mut hit = |name: &str, s: usize, len: usize, amp: f64, pitch: i32, pan: f64| {
                let time = bar * 84000 + s * 6000 + if swing && s % 2 == 1 { 560 } else { 0 };
                nodes[name]["events"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"frame":time,"length":len,"amp":amp,"pitch":pitch,"pan":pan}));
            };
            for s in [0, 6, if swing { 11 } else { 10 }] {
                hit("kick", s, 18000, if s == 0 { 0.34 } else { 0.24 }, 0, 0.);
            }
            hit("bass", 0, 30000, 0.21, root, 0.);
            hit("bass", 6, 21000, 0.16, root + 7, 0.);
            hit("bass", 10, 18000, 0.14, root + 12, 0.);
            if bar != 6 {
                for s in if swing {
                    vec![2, 3, 5, 8, 9, 12, 13]
                } else {
                    vec![2, 4, 8, 12]
                } {
                    let odd = s % 2 == 1;
                    hit(
                        "brush",
                        s,
                        6000,
                        if odd { 0.075 } else { 0.18 },
                        0,
                        if odd { 0.43 } else { -0.32 },
                    );
                }
            }
            let steps = if swing {
                [0, 3, 5, 8, 12]
            } else {
                [0, 2, 6, 8, 10]
            };
            for (i, s) in steps.into_iter().enumerate() {
                if bar == 7 && i >= 2 {
                    break;
                }
                let mut key = chord[[0, 2, 1, 3, 2][i]];
                if swing && i == 2 {
                    key = chord[0] + 12;
                }
                if bar >= 4 && matches!(i, 1 | 4) {
                    key += 12;
                }
                hit(
                    "tines",
                    s,
                    60000,
                    if i == 0 { 0.155 } else { 0.11 },
                    key,
                    if i % 2 == 0 { 0.46 } else { -0.46 },
                );
            }
        }
        let score = json!({"format":"philoop.graph/1","rate":48000,"frames":768000,"seed":103,"nodes":nodes,"output":"deck"});
        fs::write(
            out.join(format!("{variant}.json")),
            serde_json::to_vec_pretty(&score)?,
        )?;
    }
    Ok(())
}

pub fn render(c: Block<'_>) -> Result<Signal> {
    let mut out = Signal::new(2, c.stop)?;
    let params = &c.node["params"];
    if c.node["function"] == "foam" {
        let gain = c.curve("send", 0.)?;
        for k in 1..=5 {
            let d = num(&params["frames"]) * k;
            for ch in 0..2 {
                for i in d..c.stop {
                    out.row_mut(ch)[i] += c.inputs["dry"].row(ch ^ (k % 2))[i - d]
                        * (gain[i - d] * 0.55f64.powi(k as i32)) as f32;
                }
            }
        }
        return Ok(out);
    }
    let rate = c.rate as f64;
    for (j, e) in c.events.iter().enumerate() {
        let at = num(&e["frame"]);
        let n = num(&e["length"]).min(c.stop - at);
        let hz = freq(x(&e["pitch"]));
        let speed = 0.87 + 0.29 * c.uniform(j as u64);
        for i in 0..n {
            let t = i as f64 / rate;
            let p = TAU * hz * t;
            let y = match params["voice"].as_str().unwrap() {
                "brush" => {
                    let z = i as f64 * speed;
                    let k = z as usize;
                    let grain = c.inputs["grain"].row(0);
                    if k + 1 >= n {
                        0.
                    } else {
                        grain[k] as f64 + (grain[k + 1] - grain[k]) as f64 * z.fract()
                    }
                }
                "kick" => {
                    (TAU * (49. * t + 2.9 * (1. - (-45. * t).exp()))).sin() * (-11. * t).exp()
                }
                "bass" => {
                    (1.5 * p.sin() + 0.4 * (2. * p).sin()).tanh()
                        * (1. - (-160. * t).exp())
                        * (-2. * t).exp()
                }
                _ => {
                    ((p + 1.8 * (3.51 * p).sin() * (-14. * t).exp()).sin()
                        + 0.28 * (2.004 * p).sin())
                        * (1. - (-550. * t).exp())
                        * (-4.2 * t).exp()
                }
            };
            let amp = y * ((n - 1 - i) as f64 / (0.012 * rate)).min(1.) * x(&e["amp"]);
            for ch in 0..2 {
                out.row_mut(ch)[at + i] +=
                    (amp * (1. + [-1., 1.][ch] * x(&e["pan"])).sqrt()) as f32;
            }
        }
    }
    Ok(out)
}
