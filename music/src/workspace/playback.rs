//! One manual engine path for preflight, agent listening and verified WAV export.
use super::{import, publish, read, root, view};
use crate::{
    arrange::object,
    length::{self, Tail},
    score::Score,
    Audio, Output, Registry, Stop,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::NamedTempFile;

/// Stage the same events and stream reservations as Play. A grid gesture
/// needs to know whether the engine will accept the edit without waiting
/// for every frame of the song to be rendered.
pub(super) fn prepare(score: &Score, dir: &Path, registry: Registry) -> Result<()> {
    let stop = Stop::default();
    let epoch = stop.epoch();
    let mut audio = Audio::prepare(score, dir, 128, Output::Manual, registry, stop, 1)?;
    audio.engine.play(epoch, vec![[0, score.frames]], false)?;
    Ok(())
}
pub(super) fn listen(
    path: &Path,
    v: &Value,
    registry: Registry,
    end: u64,
    emit: impl FnMut(u64, &[[f32; 2]]) -> Result<()>,
) -> Result<()> {
    listen_route(path, v, registry, end, None, emit)
}
/// Render from zero to `end`. The range can reach past the end of the
/// song into its tail and the silence after it.
pub(super) fn listen_route(
    path: &Path,
    v: &Value,
    registry: Registry,
    end: u64,
    stem: Option<(&str, bool)>,
    mut emit: impl FnMut(u64, &[[f32; 2]]) -> Result<()>,
) -> Result<()> {
    stream(path, v, registry, end, stem, |at, block| {
        emit(at, block)?;
        Ok(true)
    })
}
/// The song on a Manual engine, routed to one stem if asked.
fn engine(
    path: &Path,
    v: &Value,
    registry: Registry,
    stem: Option<(&str, bool)>,
) -> Result<(Score, Audio, u64)> {
    let mut data = v.clone();
    let dir = root(path)?;
    import(&mut data, &dir)?;
    let score = Score::load(data)?;
    let stop = Stop::default();
    let epoch = stop.epoch();
    let audio = Audio::prepare_route(&score, &dir, (128, Output::Manual), registry, stop, 1, stem)?;
    Ok((score, audio, epoch))
}
/// The next `n` frames, once playback is checked to have stayed exact.
/// `at` counts the frames pulled before.
fn pull(audio: &mut Audio, n: u64, at: u64) -> Result<Vec<[f32; 2]>> {
    let block = audio.engine.pull(n as usize).with_context(|| {
        let status = audio.engine.status();
        format!(
            "playback at frame {} failed with {:?}",
            status.fault_at, status.fault
        )
    })?;
    let status = audio.engine.status();
    ensure!(
        !status.failed
            && status.fault.is_none()
            && status.gaps == 0
            && status.misses == 0
            && status.revision == 1
            && status.clock == at + block.len() as u64
            && block.iter().flatten().all(|x| x.is_finite()),
        "invalid playback report {status:?}"
    );
    Ok(block)
}
/// Render from zero until `end`, or until `emit` has heard enough.
fn stream(
    path: &Path,
    v: &Value,
    registry: Registry,
    end: u64,
    stem: Option<(&str, bool)>,
    mut emit: impl FnMut(u64, &[[f32; 2]]) -> Result<bool>,
) -> Result<()> {
    let (score, mut audio, epoch) = engine(path, v, registry, stem)?;
    ensure!(end > 0 && end <= score.horizon(), "invalid render range");
    audio.engine.play(epoch, vec![[0, end]], false)?;
    let mut at = 0;
    while at < end {
        let block = pull(&mut audio, (end - at).min(128), at)?;
        let more = emit(at, &block)?;
        at += block.len() as u64;
        if !more {
            break;
        }
    }
    Ok(())
}

/// Whatever keeps sounding after an end, like the remainder a DAW leaves
/// on an export. It runs until the output stays below `length::SILENCE`
/// for `length::QUIET_SECONDS` and ends on its last audible frame. A tail
/// that never fades stops after `length::MAX_TAIL_SECONDS` with a short fade.
struct Remainder {
    tail: Vec<[f32; 2]>,
    heard: usize,
    rate: u64,
}
impl Remainder {
    fn new(rate: u64) -> Self {
        Self {
            tail: Vec::new(),
            heard: 0,
            rate,
        }
    }
    fn quiet(&self) -> bool {
        self.tail.len() - self.heard >= (length::QUIET_SECONDS * self.rate) as usize
    }
    /// Room for more of the tail before it is cut off.
    fn room(&self) -> u64 {
        (length::MAX_TAIL_SECONDS * self.rate).saturating_sub(self.tail.len() as u64)
    }
    /// Add the next frames and tell whether to keep listening.
    fn push(&mut self, block: &[[f32; 2]]) -> bool {
        for x in block {
            self.tail.push(*x);
            if x.iter().any(|s| s.abs() > length::SILENCE) {
                self.heard = self.tail.len();
            }
        }
        !self.quiet() && self.room() > 0
    }
    fn finish(mut self) -> Vec<[f32; 2]> {
        if !self.quiet() {
            let heard = self.heard;
            let fade = heard.min((self.rate * 6 / 100) as usize);
            for (i, x) in self.tail[heard - fade..heard].iter_mut().enumerate() {
                let gain = (fade - i) as f32 / (fade + 1) as f32;
                *x = x.map(|s| s * gain);
            }
        }
        self.tail.truncate(self.heard);
        self.tail
    }
}
/// Write the song, then return whatever keeps sounding after its end.
fn with_tail(
    path: &Path,
    v: &Value,
    registry: Registry,
    stem: Option<(&str, bool)>,
    mut write: impl FnMut(&[[f32; 2]]) -> Result<()>,
) -> Result<Vec<[f32; 2]>> {
    let end = v["frames"].as_u64().context("frames")?;
    let rate = v["rate"].as_u64().context("rate")?;
    let mut rest = Remainder::new(rate);
    stream(
        path,
        v,
        registry,
        end + length::MAX_TAIL_SECONDS * rate,
        stem,
        |at, block| {
            let split = (end.saturating_sub(at) as usize).min(block.len());
            write(&block[..split])?;
            Ok(rest.push(&block[split..]))
        },
    )?;
    Ok(rest.finish())
}
/// Write `[start, end)`, then return what keeps sounding after `end` with
/// nothing new starting, like FL Studio's Leave remainder on a selection.
/// Held notes end there and their releases and echoes finish.
fn ring_out(
    path: &Path,
    v: &Value,
    registry: Registry,
    stem: Option<(&str, bool)>,
    [start, end]: [u64; 2],
    mut write: impl FnMut(&[[f32; 2]]) -> Result<()>,
) -> Result<Vec<[f32; 2]>> {
    let (score, mut audio, epoch) = engine(path, v, registry, stem)?;
    ensure!(
        start < end && end <= score.horizon(),
        "invalid render range"
    );
    audio.engine.play_out(epoch, vec![[0, end]], 0)?;
    let mut at = 0;
    while at < end {
        let block = pull(&mut audio, (end - at).min(128), at)?;
        write(&block[start.saturating_sub(at).min(block.len() as u64) as usize..])?;
        at += block.len() as u64;
    }
    let mut rest = Remainder::new(score.rate.into());
    loop {
        let block = pull(&mut audio, rest.room().min(128), at)?;
        at += block.len() as u64;
        if !rest.push(&block) {
            return Ok(rest.finish());
        }
    }
}
/// Write `[start, end)` as Repeat plays it once the sound of earlier passes
/// has settled. Like FL Studio's Wrap remainder, what rings past the end
/// comes back in at the start, played through the loop point so effects
/// carry over too. FL rolls in from the last bar. This plays whole passes
/// first until a tail up to `length::MAX_TAIL_SECONDS` has come around.
fn looped(
    path: &Path,
    v: &Value,
    registry: Registry,
    stem: Option<(&str, bool)>,
    [start, end]: [u64; 2],
    mut write: impl FnMut(&[[f32; 2]]) -> Result<()>,
) -> Result<()> {
    let (score, mut audio, epoch) = engine(path, v, registry, stem)?;
    ensure!(
        start < end && end <= score.horizon(),
        "invalid render range"
    );
    let len = end - start;
    let before = (length::MAX_TAIL_SECONDS * u64::from(score.rate)).div_ceil(len) * len;
    audio
        .engine
        .play_from(epoch, vec![[start, end]], true, 0, start)?;
    let mut at = 0;
    while at < before + len {
        let block = pull(&mut audio, (before + len - at).min(128), at)?;
        write(&block[before.saturating_sub(at).min(block.len() as u64) as usize..])?;
        at += block.len() as u64;
    }
    Ok(())
}

/// 32-bit float stereo WAV. A file past the 4 GiB RIFF limit becomes RF64
/// (EBU Tech 3306) in place, in the JUNK chunk reserved for its ds64 sizes.
pub(crate) struct Wav<W: Write + Seek> {
    out: W,
    frames: u64,
    limit: u64,
}
const DATA: u64 = 12 + 8 + 28 + 8 + 16 + 8;
impl<W: Write + Seek> Wav<W> {
    pub fn new(mut out: W, rate: u32) -> Result<Self> {
        out.write_all(b"RIFF\0\0\0\0WAVEJUNK")?;
        out.write_all(&28u32.to_le_bytes())?;
        out.write_all(&[0; 28])?;
        out.write_all(b"fmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&3u16.to_le_bytes())?;
        out.write_all(&2u16.to_le_bytes())?;
        out.write_all(&rate.to_le_bytes())?;
        out.write_all(&rate.checked_mul(8).context("rate")?.to_le_bytes())?;
        out.write_all(&8u16.to_le_bytes())?;
        out.write_all(&32u16.to_le_bytes())?;
        out.write_all(b"data\0\0\0\0")?;
        Ok(Self {
            out,
            frames: 0,
            limit: u32::MAX.into(),
        })
    }
    pub fn write(&mut self, block: &[[f32; 2]]) -> Result<()> {
        for sample in block.iter().flatten() {
            self.out.write_all(&sample.to_le_bytes())?;
        }
        self.frames += block.len() as u64;
        Ok(())
    }
    pub fn finish(mut self) -> Result<W> {
        let data = self.frames * 8;
        let riff = DATA - 8 + data;
        if riff <= self.limit {
            self.out.seek(SeekFrom::Start(4))?;
            self.out.write_all(&(riff as u32).to_le_bytes())?;
            self.out.seek(SeekFrom::Start(DATA - 4))?;
            self.out.write_all(&(data as u32).to_le_bytes())?;
        } else {
            self.out.seek(SeekFrom::Start(0))?;
            self.out.write_all(b"RF64")?;
            self.out.write_all(&u32::MAX.to_le_bytes())?;
            self.out.seek(SeekFrom::Start(12))?;
            self.out.write_all(b"ds64")?;
            self.out.write_all(&28u32.to_le_bytes())?;
            for size in [riff, data, self.frames] {
                self.out.write_all(&size.to_le_bytes())?;
            }
            self.out.write_all(&0u32.to_le_bytes())?;
            self.out.seek(SeekFrom::Start(DATA - 4))?;
            self.out.write_all(&u32::MAX.to_le_bytes())?;
        }
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok(self.out)
    }
}
/// Render [start,stop) with effects warmed from frame zero. Never opens hardware.
pub fn render(
    path: &Path,
    expected: &str,
    start: u64,
    stop: u64,
    registry: Registry,
) -> Result<Vec<[f32; 2]>> {
    let path = path.canonicalize()?;
    let (v, _) = read(&path, 0)?;
    ensure!(
        v["token"] == expected && start < stop,
        "stale token or empty range"
    );
    let mut audio = vec![];
    listen(&path, &v, registry, stop, |at, block| {
        audio
            .extend_from_slice(&block[start.saturating_sub(at).min(block.len() as u64) as usize..]);
        Ok(())
    })?;
    Ok(audio)
}
/// Stream a pre-fader, post-insert stem and its tail with the same
/// scheduler as Play. The caller publishes the file only if the revision
/// is still current. Returns the stem's length in frames.
pub fn write_stem<W: Write + Seek>(
    path: &Path,
    expected: &str,
    track: &str,
    registry: Registry,
    writer: W,
) -> Result<u64> {
    let (v, _) = read(path, 0)?;
    ensure!(v["token"] == expected, "Song changed before rendering");
    let mut wav = Wav::new(writer, v["rate"].as_u64().context("rate")?.try_into()?)?;
    let after = with_tail(path, &v, registry, Some((track, true)), |block| {
        wav.write(block)
    })?;
    wav.write(&after)?;
    let frames = wav.frames;
    wav.finish()?;
    Ok(frames)
}
/// The mix, a stem or a track, for the whole song or for `span`. `tail`
/// keeps, cuts or wraps the sound after the end, as FL Studio's remainder
/// choice does for a song or a selection.
pub(super) fn export(
    path: &Path,
    v: &Value,
    out: &Path,
    registry: Registry,
    target: Option<&str>,
    span: Option<[u64; 2]>,
    tail: Tail,
) -> Result<Value> {
    let target = target.unwrap_or(v["project"]["output"].as_str().context("output")?);
    let route = super::preview::route(v, target)?;
    let [start, end] = match span {
        Some(span) => span,
        None => [0, v["frames"].as_u64().context("frames")?],
    };
    ensure!(start < end, "invalid range");
    let mut file = NamedTempFile::new_in(root(out)?)?;
    let mut wav = Wav::new(
        std::io::BufWriter::new(file.as_file_mut()),
        v["rate"].as_u64().context("rate")?.try_into()?,
    )?;
    match tail {
        Tail::Cut => listen_route(path, v, registry, end, route, |at, block| {
            wav.write(&block[start.saturating_sub(at).min(block.len() as u64) as usize..])
        })?,
        Tail::Keep => {
            let after = match span {
                Some(span) => ring_out(path, v, registry, route, span, |b| wav.write(b))?,
                None => with_tail(path, v, registry, route, |b| wav.write(b))?,
            };
            wav.write(&after)?;
        }
        Tail::Wrap => looped(path, v, registry, route, [start, end], |b| wav.write(b))?,
    }
    let frames = wav.frames;
    wav.finish()?;
    publish_wav(file, out, v, target, [start, end], frames)
}
/// `frames` counts the file, tail included.
fn publish_wav(
    file: NamedTempFile,
    out: &Path,
    v: &Value,
    target: &str,
    [start, end]: [u64; 2],
    frames: u64,
) -> Result<Value> {
    let hash = philoop_engine::batch::sha(file.path())?;
    file.persist_noclobber(out)?;
    Ok(
        json!({"target":target,"token":v["token"],"start":start,"stop":end,"frames":frames,"rate":v["rate"],"sha256":hash,"digest":v["digest"]}),
    )
}

// Keep the independent Philoop v1 playback graph and its editable relative
// inputs together. The frozen graph has no executable processor dependency.
pub(super) fn bundle(path: &Path, v: &Value, out: &Path, registry: Registry) -> Result<Value> {
    ensure!(
        !object(&v["project"]["nodes"])?
            .values()
            .any(|n| n["op"] == "plugin"),
        "external plugins cannot be bundled"
    );
    let src = root(path)?;
    let staging = tempfile::tempdir_in(root(out)?)?;
    let dir = staging.path();
    let editable = dir.join("edit");
    std::fs::create_dir(&editable)?;
    let mut attachments = json!({"revision":"edit/revision.json"});
    let mut files = json!({});
    for (i, (name, hash)) in object(&v["files"])?.iter().enumerate() {
        let from = src.join(name).canonicalize()?;
        ensure!(
            from.starts_with(&src) && from.is_file(),
            "input escapes workspace"
        );
        let dest = editable.join(name);
        std::fs::create_dir_all(dest.parent().context("asset parent")?)?;
        let mut file = std::fs::File::create_new(&dest)?;
        std::io::copy(&mut std::fs::File::open(&from)?, &mut file)?;
        let relative = format!("edit/{name}");
        files[&relative] = hash.clone();
        attachments[i.to_string()] = json!(relative);
    }
    let branch = editable.join("revision.json");
    let revision = publish(&branch, v, &v["origin"], &json!({"workspace":v["token"]}))?;
    files["edit/revision.json"] = json!(philoop_engine::batch::sha(&branch)?);
    let mix = export(
        path,
        v,
        &dir.join("mix.wav"),
        registry,
        None,
        None,
        Tail::Keep,
    )?;
    files["mix.wav"] = mix["sha256"].clone();
    // The frozen graph plays the whole mix, including the tail after the end.
    let graph = json!({"format":"philoop.graph/1","rate":v["rate"],"frames":mix["frames"],"output":"master","nodes":{"master":{"op":"sample","files":{"audio":"mix.wav"}}},"attachments":attachments});
    let frozen = publish(
        &dir.join("play.json"),
        &view(graph, files)?,
        &revision["id"],
        &json!({"frozen":v["digest"]}),
    )?;
    // Reserve exclusively before moving any completed member. Publish the
    // entry point last, so an interrupted handoff cannot look complete.
    std::fs::create_dir(out)?;
    for member in ["edit", "mix.wav", "play.json"] {
        std::fs::rename(dir.join(member), out.join(member))?;
    }
    Ok(json!({"token":v["token"],"mix":mix,"play":frozen["id"],"revision":revision["id"]}))
}

#[test]
fn a_wav_past_the_riff_limit_becomes_rf64() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let samples: Vec<[f32; 2]> = (0..1000).map(|i| [i as f32, -(i as f32)]).collect();
    for limit in [u32::MAX.into(), 7000] {
        let path = dir.path().join(format!("{limit}.wav"));
        let mut wav = Wav::new(std::fs::File::create(&path)?, 44100)?;
        wav.limit = limit;
        wav.write(&samples[..600])?;
        wav.write(&samples[600..])?;
        wav.finish()?;
        let bytes = std::fs::read(&path)?;
        assert_eq!(bytes.len() as u64, DATA + 8000);
        let mut back = philoop_engine::Wave::open(&path)?;
        assert_eq!((back.rate, back.channels, back.frames), (44100, 2, 1000));
        let read = back.read(0, 1000)?;
        assert_eq!(read, samples.iter().flatten().copied().collect::<Vec<_>>());
        if limit == 7000 {
            assert_eq!(&bytes[..4], b"RF64");
            assert_eq!(&bytes[12..16], b"ds64");
            assert_eq!(bytes[20..28], (DATA - 8 + 8000).to_le_bytes());
        } else {
            let mut riff = hound::WavReader::open(&path)?;
            let spec = riff.spec();
            assert_eq!(
                (spec.sample_rate, spec.channels, riff.duration()),
                (44100, 2, 1000)
            );
            assert_eq!(riff.samples::<f32>().count(), 2000);
        }
    }
    Ok(())
}
