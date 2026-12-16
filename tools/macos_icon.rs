//! Generate the input for Apple's iconutil from the desktop's own mark.
#[path = "../app/src/icon.rs"]
mod icon;
use eframe::{egui::IconData, icon_data::IconDataExt};
use std::{env, fs, path::PathBuf};

fn main() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::args_os().nth(1).expect("Supply a new .iconset path"));
    fs::create_dir(&dir)?;
    for points in [16, 32, 128, 256, 512] {
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            let size = points * scale;
            let data = IconData {
                rgba: icon::pixels(size),
                width: size,
                height: size,
            };
            fs::write(
                dir.join(format!("icon_{points}x{points}{suffix}.png")),
                data.to_png_bytes().map_err(anyhow::Error::msg)?,
            )?;
        }
    }
    Ok(())
}
