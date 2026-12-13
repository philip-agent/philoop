//! Rust 2021, cdylib. Only the two C entry points construct slices from pointers.

use std::{mem::MaybeUninit, ptr, slice};

#[inline]
fn mix(
    kind: u32,
    stride: usize,
    src: &[f32],
    gain: &[f32],
    left: &mut [f32],
    right: &mut [f32],
    state: &mut [f32],
) {
    let count = left.len();
    for ch in 0..16 {
        let offset = ch * stride;
        let x = &src[offset..offset + count];
        let g = &gain[offset..offset + count];
        let y = if ch % 2 == 0 { &mut *left } else { &mut *right };
        if kind == 0 {
            for i in 0..count {
                y[i] += x[i] * g[i];
            }
        } else {
            let mut low = state[2 * ch];
            let mut smoothed = state[2 * ch + 1];
            for i in 0..count {
                low += 0.12 * (x[i] - low);
                let highpassed = x[i] - low;
                smoothed += 0.35 * (highpassed - smoothed);
                y[i] += smoothed * g[i];
            }
            state[2 * ch] = low;
            state[2 * ch + 1] = smoothed;
        }
    }
}

/// # Safety
/// Pointers are aligned, disjoint and point to the current block's first frame.
/// Each initialized input spans 15 * stride + count floats in one allocation.
/// Output has two writable planes, stride floats apart. State has 32 initialized
/// writable floats retained between calls. All spans fit in isize::MAX bytes.
#[no_mangle]
pub unsafe extern "C" fn process(
    kind: u32,
    count: u32,
    stride: u32,
    src: *const f32,
    gain: *const f32,
    out: *mut f32,
    state: *mut f32,
) {
    if count == 0 || count > stride || kind > 1 {
        return;
    }
    let n = count as usize;
    let pitch = stride as usize;
    let span = 15 * pitch + n;
    unsafe {
        // Initialize only the current spans, never the gap between planes.
        ptr::write_bytes(out, 0, n);
        ptr::write_bytes(out.add(pitch), 0, n);
        mix(
            kind,
            pitch,
            slice::from_raw_parts(src, span),
            slice::from_raw_parts(gain, span),
            slice::from_raw_parts_mut(out, n),
            slice::from_raw_parts_mut(out.add(pitch), n),
            slice::from_raw_parts_mut(state, 32),
        );
    }
}

#[inline]
fn decode(quad: &[f32], motion: &[f64], output: &mut [MaybeUninit<f64>]) {
    let n = motion.len();
    let (a, rest) = quad.split_at(n);
    let (b, rest) = rest.split_at(n);
    let (d, e) = rest.split_at(n);
    let (left, right) = output.split_at_mut(n);
    for i in 0..n {
        let m = motion[i];
        // NumPy 2.x keeps the fixed-gain sum in f32 and then promotes to f64.
        left[i].write((a[i] + 0.53 * b[i]) as f64 + m * e[i] as f64 + (1.0 - m) * d[i] as f64);
        right[i].write((d[i] + 0.53 * e[i]) as f64 + m * b[i] as f64 + (1.0 - m) * a[i] as f64);
    }
}

/// # Safety
/// The disjoint aligned buffers contain four contiguous initialized f32 input
/// planes, one initialized f64 curve and two writable f64 output planes.
/// Each plane holds count samples. All spans fit in isize::MAX bytes.
#[no_mangle]
pub unsafe extern "C" fn orbit(count: u32, quad: *const f32, motion: *const f64, out: *mut f64) {
    if count == 0 {
        return;
    }
    let n = count as usize;
    unsafe {
        decode(
            slice::from_raw_parts(quad, 4 * n),
            slice::from_raw_parts(motion, n),
            slice::from_raw_parts_mut(out.cast(), 2 * n),
        );
    }
}
