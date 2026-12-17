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

/// Programs a package keeps in its helper folder, apart from the desktop.
#[doc(hidden)]
pub const HELPERS: [&str; 5] = [
    "philoop-agent",
    "philoop-output",
    "philoop-python",
    "philoop-render",
    "philoop-score",
];

/// Locate another Philoop program. A portable folder keeps the helpers in
/// `bin` beside the desktop and a Mac app keeps them in `Contents/Helpers`.
/// Cargo builds and the helpers themselves find programs in their own folder.
#[doc(hidden)]
pub fn bundled(name: &str) -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or(std::io::ErrorKind::NotFound)?;
    Ok(helpers(dir).join(executable(name)))
}

fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

// A folder counts only when it holds a Philoop helper, so an unrelated `bin`
// is ignored. Then an older copy beside the desktop never stands in for a
// missing helper.
fn helpers(dir: &std::path::Path) -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    let folder = dir
        .ends_with("Contents/MacOS")
        .then(|| dir.with_file_name("Helpers"));
    #[cfg(not(target_os = "macos"))]
    let folder = Some(dir.join("bin"));
    folder
        .filter(|f| {
            HELPERS
                .iter()
                .any(|name| f.join(executable(name)).is_file())
        })
        .unwrap_or_else(|| dir.to_owned())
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

#[cfg(test)]
mod tests {
    #[test]
    fn helpers_move_to_their_folder_once_it_exists() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        #[cfg(target_os = "macos")]
        let (desktop, folder) = (
            root.path().join("Contents/MacOS"),
            root.path().join("Contents/Helpers"),
        );
        #[cfg(not(target_os = "macos"))]
        let (desktop, folder) = (root.path().to_owned(), root.path().join("bin"));
        std::fs::create_dir_all(&desktop)?;
        // A Cargo build keeps every program side by side.
        assert_eq!(super::helpers(&desktop), desktop);
        // A folder of unrelated programs is not Philoop's helper folder.
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("unrelated"), b"")?;
        assert_eq!(super::helpers(&desktop), desktop);
        std::fs::write(folder.join(super::executable("philoop-render")), b"")?;
        assert_eq!(super::helpers(&desktop), folder);
        // Helpers find each other in their own folder.
        assert_eq!(super::helpers(&folder), folder);
        Ok(())
    }
}
