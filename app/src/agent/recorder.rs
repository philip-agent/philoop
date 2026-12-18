//! Record the musician's audio note through the separate audio helper. Only a
//! click on the microphone opens the input device. The note stays in a private
//! temporary folder until the musician deletes it, opens another song or quits.
//! A folder left by a crash goes at the next start.
use philoop::note::{Folder, Note, NOTE_FOLDER, SECONDS};
use philoop_engine::batch::session;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    thread,
    time::Instant,
};

/// One waveform bar covers this many milliseconds.
const BAR_MS: u64 = 50;

/// Where a take comes from.
#[derive(Clone, Default)]
pub enum Input {
    /// The default microphone, opened by the bundled audio helper.
    #[default]
    Microphone,
    /// A file played in real time by a given helper, for device-free checks.
    #[cfg(test)]
    Rehearsal { helper: PathBuf, source: PathBuf },
}

struct Take {
    token: String,
    path: PathBuf,
    channels: usize,
    rate: u32,
    // Start of the WAV samples once the helper has written its header.
    data: Option<u64>,
    read: u64,
    peaks: Vec<f32>,
    bucket: (f32, u64),
    started: Instant,
    stopping: bool,
}

enum State {
    Idle,
    Starting(thread::JoinHandle<anyhow::Result<Take>>, bool),
    Recording(Take),
}

pub struct AudioNote {
    dir: Folder,
    pub note: Note,
    pub file: PathBuf,
    // The original file's name, for audio attached from outside Philoop.
    pub name: Option<String>,
    peaks: Vec<f32>,
    state: State,
    takes: usize,
}

fn control(token: &str, action: &str, timeout: f64) -> anyhow::Result<Value> {
    session::run(&json!({"token":token,"control":action,"timeout":timeout}))
}

/// Ask the helper for the default input's own rate and width. Recording at
/// these values never changes the device settings other programs rely on.
fn microphone(helper: &Path) -> anyhow::Result<(Value, u32, usize)> {
    let found = session::run(&json!({"mode":"devices","binary":helper}))?;
    let inputs = found["inputs"].as_array().cloned().unwrap_or_default();
    let device = inputs
        .iter()
        .find(|d| d["default"] == true)
        .or(inputs.first())
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("No microphone found. Connect one and try again."))?;
    let rate = device["rate"].as_u64().and_then(|r| u32::try_from(r).ok());
    let channels = device["channels"].as_u64().map(|c| c as usize);
    match (rate, channels) {
        (Some(rate), Some(channels)) if rate > 0 && channels > 0 => {
            Ok((device["id"].clone(), rate, channels))
        }
        _ => anyhow::bail!(
            "The microphone is unavailable. {}",
            device["error"].as_str().unwrap_or_default()
        ),
    }
}

fn start(input: Input, path: PathBuf, room: (usize, u32)) -> anyhow::Result<Take> {
    let token = format!("philoop-note-{}", uuid::Uuid::new_v4().simple());
    // A crashed desktop closes the pipe, which ends the take.
    let mut request = json!({"token":token,"wait":false,"take":path,"stop_on_eof":true});
    let (rate, channels) = match input {
        Input::Microphone => {
            let helper = philoop_engine::bundled("philoop-output")?;
            anyhow::ensure!(
                helper.is_file(),
                "Philoop's audio helper is missing from {}",
                helper.display()
            );
            let (id, rate, channels) = microphone(&helper)?;
            request["mode"] = json!("record");
            request["binary"] = json!(helper);
            request["input_device"] = id;
            request["rate"] = json!(rate);
            request["channels"] = json!(channels);
            (rate, channels)
        }
        #[cfg(test)]
        Input::Rehearsal { helper, source } => {
            let wave = philoop_engine::Wave::open(&source)?;
            request["mode"] = json!("rehearse");
            request["binary"] = json!(helper);
            request["source"] = json!(source);
            request["paced"] = json!(true);
            (wave.rate as u32, wave.channels)
        }
    };
    // Leave room for the rest of the note at its existing rate.
    let (left, note_rate) = room;
    let frames = if note_rate == 0 {
        SECONDS * rate as u64
    } else {
        left as u64 * rate as u64 / note_rate as u64
    };
    anyhow::ensure!(
        frames > 0,
        "This note already lasts {} minutes",
        SECONDS / 60
    );
    if request["mode"] == "record" {
        request["frames"] = json!(frames);
    }
    session::run(&request)?;
    Ok(Take {
        token,
        path,
        channels,
        rate,
        data: None,
        read: 0,
        peaks: vec![],
        bucket: (0., 0),
        started: Instant::now(),
        stopping: false,
    })
}

impl Take {
    // The helper writes float samples, checkpointing its header about once a
    // second. Read whole frames beyond the last checkpoint for live levels.
    fn level(&mut self) {
        let Ok(mut file) = fs::File::open(&self.path) else {
            return;
        };
        if self.data.is_none() {
            let mut head = [0u8; 512];
            let Ok(n) = file.read(&mut head) else { return };
            let mut pos = 12;
            while pos + 8 <= n {
                let size = u32::from_le_bytes(head[pos + 4..pos + 8].try_into().unwrap()) as usize;
                if &head[pos..pos + 4] == b"data" {
                    self.data = Some(pos as u64 + 8);
                    break;
                }
                pos += 8 + size + size % 2;
            }
        }
        let (Some(data), Ok(meta)) = (self.data, file.metadata()) else {
            return;
        };
        let frame = 4 * self.channels as u64;
        let available = meta.len().saturating_sub(data + self.read) / frame * frame;
        let mut bytes = vec![0; available.min(1 << 20) as usize];
        if bytes.is_empty()
            || file.seek(SeekFrom::Start(data + self.read)).is_err()
            || file.read_exact(&mut bytes).is_err()
        {
            return;
        }
        self.read += bytes.len() as u64;
        let width = self.rate as u64 * BAR_MS / 1000;
        for f in bytes.chunks_exact(frame as usize) {
            for s in f.as_chunks::<4>().0 {
                let x = f32::from_le_bytes(*s).abs();
                if x.is_finite() {
                    self.bucket.0 = self.bucket.0.max(x);
                }
            }
            self.bucket.1 += 1;
            if self.bucket.1 >= width.max(1) {
                self.peaks.push(self.bucket.0.min(1.));
                self.bucket = (0., 0);
            }
        }
    }
}

pub fn peaks(note: &Note) -> Vec<f32> {
    let width = (note.rate as u64 * BAR_MS / 1000).max(1) as usize;
    note.samples
        .chunks(width)
        .map(|c| {
            c.iter()
                .map(|s| (*s as f32 / 32768.).abs())
                .fold(0., f32::max)
        })
        .collect()
}

pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl AudioNote {
    pub fn new() -> std::io::Result<Self> {
        let name = format!("{NOTE_FOLDER}{}", uuid::Uuid::new_v4().simple());
        let dir = Folder::new(std::env::temp_dir().join(name))?;
        let file = dir.path().join("note.wav");
        Ok(Self {
            dir,
            note: Note::default(),
            file,
            name: None,
            peaks: vec![],
            state: State::Idle,
            takes: 0,
        })
    }

    /// An independent copy of a finished note for another take's draft.
    pub fn duplicate(&self) -> std::io::Result<Self> {
        let mut copy = Self::new()?;
        if matches!(self.state, State::Idle) && !self.note.samples.is_empty() {
            fs::copy(&self.file, &copy.file)?;
            copy.note = self.note.clone();
            copy.name = self.name.clone();
            copy.peaks = self.peaks.clone();
        }
        Ok(copy)
    }

    /// Attach a copy of an audio file, mixed and limited like a recording.
    /// Only reads the original.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let wav = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        if !wav {
            return Err(format!("Attach a WAV file. {name} is not one."));
        }
        let fail = |e: anyhow::Error| format!("Could not attach {name}. {e:#}");
        let note = Note::read(path).map_err(fail)?;
        if note.samples.is_empty() {
            return Err(format!("Could not attach {name}. It holds no audio."));
        }
        let mut copy = Self::new().map_err(|e| fail(e.into()))?;
        fs::write(&copy.file, note.wav().map_err(fail)?).map_err(|e| fail(e.into()))?;
        copy.peaks = peaks(&note);
        copy.note = note;
        copy.name = Some(name);
        Ok(copy)
    }

    /// Start a take, or continue the note with another one. Device discovery
    /// and startup run off the UI thread.
    pub fn record(&mut self, input: Input) -> Result<(), String> {
        if !matches!(self.state, State::Idle) {
            return Ok(());
        }
        if self.name.is_some() {
            return Err("Attached audio cannot be continued. Record a new note instead.".into());
        }
        self.takes += 1;
        let path = self.dir.path().join(format!("take-{}.wav", self.takes));
        let room = if self.note.samples.is_empty() {
            (0, 0)
        } else {
            let left = self.note.limit().saturating_sub(self.note.samples.len());
            (left, self.note.rate)
        };
        let worker = thread::Builder::new()
            .name("Philoop audio note".into())
            .spawn(move || start(input, path, room))
            .map_err(|e| format!("Could not record. {e}"))?;
        self.state = State::Starting(worker, false);
        Ok(())
    }

    pub fn stop(&mut self) {
        match &mut self.state {
            State::Starting(_, stop) => *stop = true,
            State::Recording(take) if !take.stopping => {
                take.stopping = true;
                // Returns at once. The helper finalizes the take on its own.
                let _ = control(&take.token, "stop", 0.);
            }
            _ => {}
        }
    }

    pub fn recording(&self) -> bool {
        !matches!(self.state, State::Idle)
    }
    pub fn starting(&self) -> bool {
        matches!(self.state, State::Starting(..))
    }
    pub fn stopping(&self) -> bool {
        match &self.state {
            State::Starting(_, stop) => *stop,
            State::Recording(take) => take.stopping,
            State::Idle => false,
        }
    }

    /// Seconds including the take in progress.
    pub fn seconds(&self) -> f64 {
        let take = match &self.state {
            State::Recording(t) => t.started.elapsed().as_secs_f64(),
            _ => 0.,
        };
        (self.note.seconds() + take).min(SECONDS as f64)
    }

    /// The bars to draw, oldest first, including any live take.
    pub fn bars(&self) -> Vec<f32> {
        let mut bars = self.peaks.clone();
        if let State::Recording(take) = &self.state {
            bars.extend(&take.peaks);
        }
        bars
    }

    /// Advance a take. Returns an error the musician should see.
    pub fn poll(&mut self) -> Option<String> {
        let state = std::mem::replace(&mut self.state, State::Idle);
        let (state, error) = match state {
            State::Starting(worker, stop) if worker.is_finished() => match worker.join() {
                Ok(Ok(mut take)) => {
                    if stop {
                        take.stopping = true;
                        let _ = control(&take.token, "stop", 0.);
                    }
                    (State::Recording(take), None)
                }
                Ok(Err(e)) => (State::Idle, Some(format!("Could not record. {e:#}"))),
                Err(_) => (State::Idle, Some("Could not record.".into())),
            },
            State::Recording(mut take) => {
                take.level();
                match control(&take.token, "running", 0.) {
                    Ok(Value::Bool(true)) => (State::Recording(take), None),
                    _ => (State::Idle, self.finish_take(take).err()),
                }
            }
            other => (other, None),
        };
        self.state = state;
        error
    }

    /// Stop now and wait for the helper, for example before switching takes.
    pub fn finish(&mut self) -> Option<String> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Starting(worker, _) => match worker.join() {
                Ok(Ok(take)) => {
                    let _ = control(&take.token, "stop", 5.);
                    self.finish_take(take).err()
                }
                _ => None,
            },
            State::Recording(take) => {
                let _ = control(&take.token, "stop", 5.);
                self.finish_take(take).err()
            }
            State::Idle => None,
        }
    }

    fn finish_take(&mut self, take: Take) -> Result<(), String> {
        let report = control(&take.token, "wait", 5.);
        let _ = control(&take.token, "release", 0.);
        self.finalize(&take.path, report)
    }

    /// Add a finished take to the note with the helper's report, then delete
    /// the take. A take with input glitches still keeps what it recorded.
    fn finalize(&mut self, take: &Path, report: anyhow::Result<Value>) -> Result<(), String> {
        // A device error still leaves the finalized audio from before it.
        let kept = match &report {
            Ok(r) if !r.is_object() => Err(anyhow::anyhow!("The recording did not finish")),
            Ok(r) if r["frames"].as_u64() == Some(0) => Ok(false),
            _ => self.keep(take),
        };
        let _ = fs::remove_file(take);
        let mut sidecar = take.as_os_str().to_owned();
        sidecar.push(".json");
        let _ = fs::remove_file(sidecar);
        match (report, kept) {
            (Ok(_), Ok(_)) => Ok(()),
            (Ok(_), Err(e)) => Err(format!("Could not keep the recording. {e:#}")),
            (Err(e), Ok(true)) => Err(format!(
                "The recording stopped early. The note keeps what came before. {e:#}"
            )),
            (Err(e), _) => Err(format!("Could not record. {e:#}")),
        }
    }

    /// Add a finished take. Reports whether it held any audio.
    fn keep(&mut self, take: &Path) -> anyhow::Result<bool> {
        let more = Note::read(take)?;
        if more.samples.is_empty() {
            return Ok(false);
        }
        self.note.append(more)?;
        let next = self.file.with_extension("next");
        fs::write(&next, self.note.wav()?)?;
        fs::rename(next, &self.file)?;
        self.peaks = peaks(&self.note);
        Ok(true)
    }
}

impl Drop for AudioNote {
    fn drop(&mut self) {
        // Close the microphone before the folder and its take disappear.
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Stdio, time::Duration};

    fn write(path: &Path, rate: u32, channels: u16, frames: usize) {
        let mut wav = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for i in 0..frames * channels as usize {
            wav.write_sample((i % 7) as f32 / 8.).unwrap();
        }
        wav.finalize().unwrap();
    }

    #[test]
    fn attached_files_become_mono_notes_and_stay_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Reference Groove.WAV");
        write(&path, 96000, 2, 9600);
        let before = std::fs::read(&path).unwrap();
        let note = AudioNote::from_file(&path).unwrap();
        assert_eq!(note.name.as_deref(), Some("Reference Groove.WAV"));
        assert_eq!(note.note, Note::read(&path).unwrap());
        assert_eq!((note.note.rate, note.note.samples.len()), (48000, 4800));
        assert_eq!(std::fs::read(&note.file).unwrap(), note.note.wav().unwrap());
        assert!(!note.bars().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // A copy for another take keeps the name. Attached audio never records.
        let mut copy = note.duplicate().unwrap();
        assert_eq!(copy.name, note.name);
        assert!(copy.record(Input::Microphone).is_err() && !copy.recording());
    }

    fn refused(path: &Path) -> String {
        match AudioNote::from_file(path) {
            Err(e) => e,
            Ok(_) => panic!("{} was attached", path.display()),
        }
    }

    #[test]
    fn unsupported_empty_and_long_files_are_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("song.mp3");
        std::fs::write(&song, b"ID3 not a wave").unwrap();
        assert!(refused(&song).contains("WAV"));
        assert_eq!(std::fs::read(&song).unwrap(), b"ID3 not a wave");
        let fake = dir.path().join("fake.wav");
        std::fs::write(&fake, b"RIFF").unwrap();
        assert!(refused(&fake).contains("fake.wav"));
        let blip = dir.path().join("blip.wav");
        write(&blip, 96000, 1, 1);
        assert!(refused(&blip).contains("no audio"));
        let long = dir.path().join("long.wav");
        write(&long, 8000, 1, 8000 * SECONDS as usize + 1);
        assert!(refused(&long).contains("2 minutes"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 4);
    }

    #[test]
    fn a_take_with_input_glitches_keeps_its_audio() {
        let mut note = AudioNote::new().unwrap();
        let take = note.dir.path().join("take-1.wav");
        write(&take, 48000, 2, 4800);
        let expected = Note::read(&take).unwrap();
        let mut sidecar = take.clone().into_os_string();
        sidecar.push(".json");
        // The helper's report for a whole take without gaps that lost some
        // input in one device glitch.
        let report = json!({"requested_frames":4800,"frames":4800,"gaps":[],
            "input_xruns":1,"output_xruns":0,"complete":false});
        fs::write(&sidecar, report.to_string()).unwrap();
        // A spoken note keeps its audio and shows no error.
        assert_eq!(note.finalize(&take, Ok(report)), Ok(()));
        assert_eq!(note.note, expected);
        assert_eq!(fs::read(&note.file).unwrap(), expected.wav().unwrap());
        assert!(!take.exists() && !Path::new(&sidecar).exists());
    }

    #[test]
    fn the_next_start_deletes_notes_a_crash_left_but_keeps_live_ones() {
        const ROOT: &str = "PHILOOP_TEST_NOTE_ROOT";
        if let Some(root) = std::env::var_os(ROOT) {
            // A desktop with a recorded note, in its own temporary folder.
            // It quits when its input closes, unless it is killed first.
            let mut note = AudioNote::new().unwrap();
            let take = note.dir.path().join("take-1.wav");
            write(&take, 48000, 1, 4800);
            note.keep(&take).unwrap();
            let ready = Path::new(&root).join(format!("{}.ready", std::process::id()));
            fs::write(ready, b"").unwrap();
            let _ = std::io::stdin().read_to_end(&mut vec![]);
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let notes = || -> Vec<PathBuf> {
            fs::read_dir(root)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.join("note.wav").is_file())
                .collect()
        };
        let start = || {
            let mut child = crate::bridge::background_command(std::env::current_exe().unwrap())
                .env(ROOT, root)
                .env("TMP", root)
                .env("TEMP", root)
                .env("TMPDIR", root)
                .args([
                    "--exact",
                    "agent::recorder::tests::the_next_start_deletes_notes_a_crash_left_but_keeps_live_ones",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let ready = root.join(format!("{}.ready", child.id()));
            let begin = Instant::now();
            while !ready.exists() {
                assert!(child.try_wait().unwrap().is_none());
                assert!(begin.elapsed() < Duration::from_secs(30));
                thread::sleep(Duration::from_millis(10));
            }
            child
        };
        let mut crashed = start();
        let orphan = notes().pop().unwrap();
        let mut live = start();
        let kept = notes().into_iter().find(|n| *n != orphan).unwrap();
        // Killing a program runs none of its cleanup, as in a crash.
        crashed.kill().unwrap();
        crashed.wait().unwrap();
        assert!(orphan.join("note.wav").is_file());
        // A note's name alone never makes a file or folder Philoop's, and a
        // crashed note's files stay under another name.
        let unrelated = [
            root.join(format!("{NOTE_FOLDER}idea.wav")),
            root.join(format!("{NOTE_FOLDER}unlocked")).join("note.wav"),
        ];
        for path in &unrelated {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"keep").unwrap();
        }
        let copy = root.join("philoop-checks");
        fs::create_dir(&copy).unwrap();
        for file in fs::read_dir(&orphan).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), copy.join(file.file_name())).unwrap();
        }
        // The system frees a stopped program's locks soon after it ends.
        let begin = Instant::now();
        while orphan.exists() {
            assert!(
                begin.elapsed() < Duration::from_secs(10),
                "{} stays",
                orphan.display()
            );
            philoop::note::reclaim(root);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(kept.join("note.wav").is_file());
        for path in &unrelated {
            assert_eq!(fs::read(path).unwrap(), b"keep");
        }
        assert!(copy.join("note.wav").is_file());
        for child in [&crashed, &live] {
            assert!(root.join(format!("{}.ready", child.id())).is_file());
        }
        // A Philoop that quits normally deletes its own notes.
        drop(live.stdin.take());
        assert!(live.wait().unwrap().success());
        assert!(!kept.exists());
    }
}
