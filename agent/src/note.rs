//! An audio note travels with one request, never with the song. Philoop keeps
//! it as mono 16-bit PCM at 48 kHz or less, as heard by the agent.
use super::*;

/// The longest note in seconds.
pub const SECONDS: u64 = 120;
/// The most notes one message can carry.
pub const MOST: usize = 16;
const FASTEST: usize = 48000;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Note {
    pub rate: u32,
    pub samples: Vec<i16>,
}

fn pcm(x: f32) -> i16 {
    (x * 32768.).round() as i16
}

impl Note {
    /// Mix a PCM or float WAV to mono. A rate above 48 kHz is divided by the
    /// smallest whole factor that reaches 48 kHz or less, averaging each group.
    pub fn read(path: &Path) -> Result<Self> {
        let mut wave = philoop_engine::Wave::open(path)?;
        let factor = (wave.rate.div_ceil(FASTEST)..)
            .find(|k| wave.rate % k == 0)
            .context("Invalid sample rate")?;
        let rate = wave.rate / factor;
        let frames = wave.frames / factor;
        ensure!(
            frames <= SECONDS as usize * rate,
            "Keep the audio note to {} minutes or less",
            SECONDS / 60
        );
        let group = wave.channels * factor;
        let step = (262144 / group).max(1) * factor;
        let mut samples = Vec::with_capacity(frames);
        for start in (0..frames * factor).step_by(step) {
            let block = wave.read(start, (start + step).min(frames * factor))?;
            for g in block.chunks_exact(group) {
                samples.push(pcm(g.iter().sum::<f32>() / group as f32));
            }
        }
        Ok(Self {
            rate: rate.try_into()?,
            samples,
        })
    }

    /// Continue the note with a later recording at the same rate.
    pub fn append(&mut self, more: Note) -> Result<()> {
        if self.samples.is_empty() {
            *self = more;
            return Ok(());
        }
        ensure!(
            more.rate == self.rate,
            "The microphone changed its sample rate. Delete this note and record it again."
        );
        ensure!(
            self.samples.len() + more.samples.len() <= self.limit(),
            "Keep the audio note to {} minutes or less",
            SECONDS / 60
        );
        self.samples.extend(more.samples);
        Ok(())
    }

    pub fn limit(&self) -> usize {
        SECONDS as usize * self.rate as usize
    }

    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / self.rate.max(1) as f64
    }

    pub fn wav(&self) -> Result<Vec<u8>> {
        use hound::{SampleFormat, WavSpec, WavWriter};
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut writer = WavWriter::new(
            &mut buf,
            WavSpec {
                channels: 1,
                sample_rate: self.rate,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )?;
        for &s in &self.samples {
            writer.write_sample(s)?;
        }
        writer.finalize()?;
        Ok(buf.into_inner())
    }
}

/// The names of Philoop's private folders in the temporary directory start
/// with these: one for each audio note's takes, and one for each harness run
/// with the copies of the notes it hears.
pub const NOTE_FOLDER: &str = "philoop-note-";
pub const RUN_FOLDER: &str = "philoop-listen-";
/// Each private folder holds a lock on this file for as long as it exists.
/// The system releases the lock when Philoop stops, even in a crash.
const LOCK: &str = "folder.lock";

/// A private folder in the temporary directory, named with one of the
/// prefixes above. Dropping it deletes the folder. If Philoop stops first,
/// the next start deletes it.
pub struct Folder {
    lock: Option<fs::File>,
    path: PathBuf,
}

impl Folder {
    pub fn new(path: PathBuf) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&path)?;
        let mut folder = Self { lock: None, path };
        // Lock the file before it takes its name, so a start never finds
        // the lock free while the folder is in use.
        let next = folder.path.join("folder.next");
        let lock = fs::File::create_new(&next)?;
        lock.try_lock()?;
        fs::rename(next, folder.path.join(LOCK))?;
        folder.lock = Some(lock);
        Ok(folder)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Release the lock first, as a crash would, then delete everything.
        drop(self.lock.take());
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Delete the private folders in `temp` that a Philoop left behind when it
/// stopped without cleaning up. Folders that another running Philoop holds
/// stay, and so does everything else.
pub fn reclaim(temp: &Path) {
    let Ok(entries) = fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let ours = [NOTE_FOLDER, RUN_FOLDER]
            .iter()
            .any(|p| name.to_string_lossy().starts_with(p))
            && entry.file_type().is_ok_and(|t| t.is_dir());
        // Only a stopped owner leaves the lock free.
        if ours && fs::File::open(path.join(LOCK)).is_ok_and(|f| f.try_lock().is_ok()) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

/// The length, rounded to milliseconds, and SHA-256 that identify saved bytes.
pub fn describe(note: &Note, bytes: &[u8]) -> Value {
    let millis = note.samples.len() as u64 * 1000 / note.rate as u64;
    json!({"seconds":millis as f64 / 1000.,"sha256":format!("{:x}", Sha256::digest(bytes))})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, rate: u32, channels: u16, samples: &[f32]) -> Result<()> {
        let mut wav = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for &s in samples {
            wav.write_sample(s)?;
        }
        Ok(wav.finalize()?)
    }

    #[test]
    fn stereo_and_fast_inputs_become_mono_at_48_khz_or_less() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("take.wav");
        write(&path, 48000, 2, &[0.5, 0.25, -1., -1., 1., 0.])?;
        let note = Note::read(&path)?;
        assert_eq!(note.rate, 48000);
        assert_eq!(note.samples, [pcm(0.375), -32768, 16384]);
        // 96 kHz halves. Each output averages both channels of two frames.
        let fast = dir.path().join("fast.wav");
        write(
            &fast,
            96000,
            2,
            &[0.5, 0.5, 0.25, 0.25, 1., 0., 0.5, 0.5, 0.75, 0.75],
        )?;
        let halved = Note::read(&fast)?;
        assert_eq!(halved.rate, 48000);
        assert_eq!(halved.samples, [pcm(0.375), pcm(0.5)]);
        let bytes = halved.wav()?;
        let mut reader = hound::WavReader::new(std::io::Cursor::new(&bytes))?;
        assert_eq!(reader.spec().channels, 1);
        assert_eq!(reader.spec().bits_per_sample, 16);
        assert_eq!(
            reader.samples::<i16>().collect::<hound::Result<Vec<_>>>()?,
            halved.samples
        );
        for (rate, expected) in [
            (44100, 44100),
            (88200, 44100),
            (192000, 48000),
            (64000, 32000),
        ] {
            write(
                &path.with_file_name(format!("{rate}.wav")),
                rate,
                1,
                &[0.; 8],
            )?;
            assert_eq!(
                Note::read(&path.with_file_name(format!("{rate}.wav")))?.rate,
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn notes_reject_excess_length_and_mismatched_appends() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("long.wav");
        write(&path, 8000, 1, &vec![0.; 8000 * SECONDS as usize + 1])?;
        assert!(Note::read(&path)
            .unwrap_err()
            .to_string()
            .contains("2 minutes"));
        let single = dir.path().join("short.wav");
        write(&single, 96000, 1, &[0.5])?;
        // Less than one output frame is an empty take, not an error.
        assert!(Note::read(&single)?.samples.is_empty());
        let mut note = Note {
            rate: 8000,
            samples: vec![1; 8000 * SECONDS as usize],
        };
        let more = |rate| Note {
            rate,
            samples: vec![2],
        };
        assert!(note.append(more(16000)).is_err());
        assert!(note.append(more(8000)).is_err());
        note.samples.pop();
        note.append(more(8000))?;
        assert_eq!(note.samples.last(), Some(&2));
        let mut empty = Note::default();
        empty.append(more(16000))?;
        assert_eq!(empty, more(16000));
        let described = describe(&empty, &empty.wav()?);
        assert_eq!(described["seconds"], 0.);
        assert_eq!(described["sha256"].as_str().unwrap().len(), 64);
        Ok(())
    }
}
