//! Shared signal engine and Batch runtime. The audio process owns device access.
pub mod batch;
pub mod control;
mod graph;
pub mod monitor;
pub mod plan;
pub mod processor;
pub mod record;
pub mod session;
pub mod transport;
mod wave;
pub use wave::Wave;
pub use wave::{convert_hound_24_in_32, is_pcm24_in_32};
pub const LINE_LIMIT: usize = 16 * 1024 * 1024;

/// Construct a background helper with explicit standard streams supplied by
/// the caller. A Windows GUI host must not open a console per worker.
#[doc(hidden)]
pub fn helper(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let command = std::process::Command::new(program);
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        let mut child = command;
        child.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        child
    };
    command
}

use std::mem::size_of;
use std::ops::Range;
use std::slice;

fn span<T>(ptr: *const T, len: usize) -> Option<Range<usize>> {
    let bytes = len.checked_mul(size_of::<T>())?;
    if ptr.is_null() || !ptr.is_aligned() || bytes == 0 || bytes > isize::MAX as usize {
        return None;
    }
    let start = ptr as usize;
    Some(start..start.checked_add(bytes)?)
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn accumulate(src: &[f32], frames: usize, gain: f64, curve: Option<&[f64]>, out: &mut [f64]) {
    // Cycle repeats a mono input across the bus. Otherwise the channel counts match.
    let inputs = src.chunks_exact(frames).cycle();
    for (dst, input) in out.chunks_exact_mut(frames).zip(inputs) {
        if let Some(values) = curve {
            for ((y, x), g) in dst.iter_mut().zip(input).zip(values) {
                *y += f64::from(*x) * g;
            }
        } else {
            for (y, x) in dst.iter_mut().zip(input) {
                *y += f64::from(*x) * gain;
            }
        }
    }
}

/// Add one port in float64. A non-null curve replaces the scalar gain.
/// Returns 0 on success or 1 for invalid dimensions, alignment or overlap.
///
/// # Safety
/// For the duration of the call, provide initialized contiguous arrays with
/// `frames` values per channel. Each buffer must belong to one live allocation.
/// `src` and the optional single-channel `curve` must be readable and immutable.
/// `out` must be exclusively writable. Invalid addresses cannot be detected here.
#[no_mangle]
pub unsafe extern "C" fn airlathe_mix_add_v1(
    src: *const f32,
    channels: usize,
    frames: usize,
    gain: f64,
    curve: *const f64,
    out: *mut f64,
    width: usize,
) -> i32 {
    if channels != 1 && channels != width {
        return 1;
    }
    let (Some(n), Some(m)) = (channels.checked_mul(frames), width.checked_mul(frames)) else {
        return 1;
    };
    let (Some(input), Some(output)) = (span(src, n), span(out, m)) else {
        return 1;
    };
    if overlaps(&input, &output) {
        return 1;
    }
    let motion = if curve.is_null() {
        None
    } else {
        let Some(values) = span(curve, frames) else {
            return 1;
        };
        if overlaps(&values, &output) {
            return 1;
        }
        Some(unsafe { slice::from_raw_parts(curve, frames) })
    };
    unsafe {
        accumulate(
            slice::from_raw_parts(src, n),
            frames,
            gain,
            motion,
            slice::from_raw_parts_mut(out, m),
        );
    }
    0
}
