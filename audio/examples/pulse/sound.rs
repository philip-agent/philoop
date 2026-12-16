use super::*;

pub fn render(c: Block<'_>) -> Result<Signal> {
    let n = c.stop - c.start;
    if c.node["function"] == "echo" {
        let mono = c.inputs["dry"].row(0);
        let gain = x(&c.node["params"]["gain"]);
        let mut out = Signal::new(2, n)?;
        for (ch, delay) in [9213, 13779].into_iter().enumerate() {
            for (i, y) in out.row_mut(ch).iter_mut().enumerate() {
                *y = if i >= delay {
                    (mono[i] as f64 + gain * mono[i - delay] as f64) as f32
                } else {
                    mono[i]
                };
            }
        }
        return Ok(out);
    }
    let mut out = Signal::new(1, n)?;
    for hit in c.events {
        let at = num(&hit["frame"]);
        for i in at.max(c.start)..c.stop {
            let t = (i - at) as f64 / c.rate as f64;
            let p = TAU * x(&hit["hz"]) * t;
            out.data[i - c.start] += (0.4
                * (p + 2. * (3.01 * p).sin() * (-15. * t).exp()).sin()
                * (-9. * t).exp()) as f32;
        }
    }
    Ok(out)
}
