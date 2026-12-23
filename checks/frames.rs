use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub struct Scene {
    name: &'static str,
    pub test: &'static str,
    frames: &'static [(&'static str, &'static str)],
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "Kick fader during a delayed save",
        test: "mixer::late_ride_under_writer_lock",
        frames: &[
            ("ride000", "Hold the kick fader"),
            ("ride001", "Down 36 px"),
            ("ride002", "Up 24 px"),
            ("ride003", "Down 14 px"),
            ("ride004", "Cancel with Escape"),
            ("ride005", "Release and save a new edit"),
        ],
    },
    Scene {
        name: "Move clips in the Playlist",
        test: "playlist::film_the_playlist",
        frames: &[
            ("fl-playlist000", "Arrangement"),
            ("fl-playlist-drag000", "Drag clips"),
        ],
    },
    Scene {
        name: "Piano roll",
        test: "roll::film_the_piano_roll",
        frames: &[
            ("fl-roll000", "Select a note"),
            ("fl-roll001", "Expand the Piano roll"),
        ],
    },
    Scene {
        name: "Browse the project",
        test: "browser::film_the_browser",
        frames: &[
            ("browser000", "Session"),
            ("browser001", "Audio effects"),
            ("browser002", "Project"),
        ],
    },
    Scene {
        name: "Change the time signature",
        test: "pages::project_settings_regroup_bars_until_undo",
        frames: &[
            ("meter000", "Choose beats per bar"),
            ("meter001", "Apply 3/4"),
        ],
    },
    Scene {
        name: "Instrument controls",
        test: "instrument::film_the_instrument_windows",
        frames: &[("fl-instrument000", "Open the instrument")],
    },
];

const WIDTH: u32 = 1536;
const HEIGHT: u32 = 960;

fn read(root: &Path, stem: &str) -> Result<Vec<u8>> {
    let file = root.join(format!("{stem}.rgb"));
    let meta = file.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() == u64::from(WIDTH * HEIGHT * 3),
        "Invalid RGB frame {stem}"
    );
    let rgb = fs::read(file)?;
    ensure!(
        rgb.as_chunks::<3>()
            .0
            .iter()
            .any(|pixel| pixel != &rgb[..3]),
        "Empty frame {stem}"
    );
    Ok(rgb)
}

fn png(rgb: &[u8]) -> Result<String> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Balanced);
    encoder.set_filter(png::Filter::Up);
    encoder.write_header()?.write_image_data(rgb)?;
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

fn difference(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<3>()
        .0
        .iter()
        .zip(b.as_chunks::<3>().0)
        .filter(|(x, y)| x != y)
        .count()
}

impl Scene {
    pub fn compare(&self, base: &Path, head: &Path, errors: &mut Vec<String>) -> Result<Value> {
        let mut steps = Vec::new();
        for &(stem, label) in self.frames {
            let mut load = |dir, side| match read(dir, stem) {
                Ok(frame) => Some(frame),
                Err(e) => {
                    eprintln!("{side} {stem}: {e:#}");
                    errors.push(format!(
                        "{} · {label} · {side} frame unavailable",
                        self.name
                    ));
                    None
                }
            };
            let before = load(base, "Base");
            let after = load(head, "Candidate");
            let changed = before
                .as_ref()
                .zip(after.as_ref())
                .map(|(a, b)| difference(a, b));
            let prior = before.as_deref().filter(|_| changed != Some(0));
            steps.push(json!({
                "label":label, "changedPixels":changed,
                "before":prior.map(png).transpose()?, "after":after.as_deref().map(png).transpose()?
            }));
        }
        Ok(json!({"name":self.name, "steps":steps}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_pixels_not_channels_and_rejects_invalid_captures() -> Result<()> {
        assert_eq!(difference(&[0; 6], &[1, 2, 3, 0, 0, 0]), 1);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.rgb");
        fs::write(&path, [0; 3])?;
        assert!(read(dir.path(), "test").is_err());
        let mut rgb = vec![0; (WIDTH * HEIGHT * 3) as usize];
        fs::write(&path, &rgb)?;
        assert!(read(dir.path(), "test").is_err());
        rgb[3] = 255;
        fs::write(&path, &rgb)?;
        assert!(png(&read(dir.path(), "test")?)?.starts_with("data:image/png;base64,iVBOR"));
        Ok(())
    }
}
