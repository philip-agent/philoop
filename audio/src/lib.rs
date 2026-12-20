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

/// Philoop's other programs, which Cargo builds beside the desktop.
#[doc(hidden)]
pub const HELPERS: [&str; 5] = [
    "philoop-agent",
    "philoop-output",
    "philoop-python",
    "philoop-render",
    "philoop-score",
];

/// Locate another Philoop program in this program's own folder.
#[doc(hidden)]
pub fn bundled(name: &str) -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or(std::io::ErrorKind::NotFound)?;
    Ok(dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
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
