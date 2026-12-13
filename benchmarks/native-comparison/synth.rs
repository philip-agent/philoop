use std::f64::consts::TAU;

/// # Safety
/// hits contains events packed [frame, note, velocity, hardness] rows.
/// out is exclusive, initialized planar stereo storage for 2 * frames doubles.
/// Both buffers must be aligned, contiguous, and disjoint for the call.
#[no_mangle]
pub unsafe extern "C" fn strike(rate: u32, frames: u32, events: u32,
                                hits: *const f64, out: *mut f64) {
    if rate == 0 || frames == 0 || events == 0 || hits.is_null() || out.is_null() {
        return;
    }
    let frames = frames as usize;
    let events = events as usize;
    let max_doubles = isize::MAX as usize / std::mem::size_of::<f64>();
    if frames > max_doubles / 2 || events > max_doubles / 4 {
        return;
    }
    let hits = unsafe { std::slice::from_raw_parts(hits, events * 4) };
    let out = unsafe { std::slice::from_raw_parts_mut(out, frames * 2) };
    render(rate as f64, hits, out);
}

fn render(rate: f64, hits: &[f64], out: &mut [f64]) {
    const RATIO: [f64; 4] = [1., 2.005, 3.87, 6.31];
    const WEIGHT: [f64; 4] = [1., 0.43, 0.25, 0.16];
    const DECAY: [f64; 4] = [3.2, 6., 10., 25.];
    let frames = out.len() / 2;
    let (left, right) = out.split_at_mut(frames);
    for hit in hits.chunks_exact(4) {
        if !(hit[0] >= 0. && hit[0] < frames as f64) { continue; }
        let i = hit[0] as usize;
        let m = ((1.85 * rate) as usize).min(frames - i);
        let (note, velocity) = (hit[1], hit[2]);
        let f = 440. * 2f64.powf((note - 69.) / 12.);
        let h = hit[3] * velocity;
        let pan = 0.5 + 0.35 * (note * 4.1 + i as f64 / rate).sin();
        let (l, r) = ((1. - pan).sqrt(), pan.sqrt());
        let bend_scale = RATIO.map(|ratio| h * ratio.powf(1.3));
        for j in 0..m {
            let t = j as f64 / rate;
            let tremor = h * (-12. * t).exp() * (TAU * f * 1.414 * t).sin();
            let relaxation = 1. - (-27. * t).exp();
            let mut modes = 0.;
            for k in 0..4 {
                let bend = bend_scale[k] * relaxation;
                modes += WEIGHT[k] * (-DECAY[k] * t).exp()
                       * (TAU * f * RATIO[k] * t + bend + tremor).sin();
            }
            let tail = ((m - 1 - j) as f64 / 192.).min(1.);
            modes *= velocity * (1. - (-850. * t).exp()) * tail;
            left[i + j] += l * modes;
            right[i + j] += r * modes;
        }
    }
}
