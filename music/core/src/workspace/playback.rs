//! One manual engine path for preflight, agent listening and verified WAV export.
use super::{import, publish, read, root, view};
use crate::{arrange::object, score::Score, Audio, Output, Registry, Stop};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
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
pub(super) fn listen_route(
    path: &Path,
    v: &Value,
    registry: Registry,
    end: u64,
    stem: Option<(&str, bool)>,
    mut emit: impl FnMut(u64, &[[f32; 2]]) -> Result<()>,
) -> Result<()> {
    let mut data = v.clone();
    let dir = root(path)?;
    import(&mut data, &dir)?;
    let score = Score::load(data)?;
    ensure!(end > 0 && end <= score.frames, "invalid render range");
    let stop = Stop::default();
    let epoch = stop.epoch();
    let mut audio =
        Audio::prepare_route(&score, &dir, (128, Output::Manual), registry, stop, 1, stem)?;
    audio.engine.play(epoch, vec![[0, score.frames]], false)?;
    let mut at = 0;
    while at < end {
        let block = audio
            .engine
            .pull((end - at).min(128) as usize)
            .with_context(|| {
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
        emit(at, &block)?;
        at += block.len() as u64;
    }
    Ok(())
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
/// Stream a pre-fader, post-insert stem with the same scheduler as Play.
/// The caller publishes the file only if the revision is still current.
pub fn write_stem<W: std::io::Write + std::io::Seek>(
    path: &Path,
    expected: &str,
    track: &str,
    registry: Registry,
    writer: W,
) -> Result<()> {
    let (v, _) = read(path, 0)?;
    ensure!(v["token"] == expected, "Song changed before rendering");
    let end = v["frames"].as_u64().context("frames")?;
    ensure!(end <= (u32::MAX as u64 - 128) / 8, "WAV exceeds RIFF limit");
    let mut wav = hound::WavWriter::new(
        writer,
        hound::WavSpec {
            channels: 2,
            sample_rate: v["rate"].as_u64().context("rate")?.try_into()?,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    listen_route(path, &v, registry, end, Some((track, true)), |_, block| {
        for sample in block.iter().flatten() {
            wav.write_sample(*sample)?;
        }
        Ok(())
    })?;
    wav.finalize()?;
    Ok(())
}
pub(super) fn export(path: &Path, v: &Value, out: &Path, registry: Registry) -> Result<Value> {
    export_range(
        path,
        v,
        out,
        registry,
        [0, v["frames"].as_u64().context("frames")?],
        None,
    )
}
pub(super) fn export_range(
    path: &Path,
    v: &Value,
    out: &Path,
    registry: Registry,
    [start, end]: [u64; 2],
    target: Option<&str>,
) -> Result<Value> {
    let target = target.unwrap_or(v["project"]["output"].as_str().context("output")?);
    let route = super::preview::route(v, target)?;
    let mut file = NamedTempFile::new_in(root(out)?)?;
    let frames = end
        .checked_sub(start)
        .filter(|n| *n > 0)
        .context("invalid range")?;
    ensure!(
        frames <= (u32::MAX as u64 - 128) / 8,
        "WAV exceeds RIFF limit"
    );
    let mut wav = hound::WavWriter::new(
        std::io::BufWriter::new(file.as_file_mut()),
        hound::WavSpec {
            channels: 2,
            sample_rate: v["rate"].as_u64().context("rate")?.try_into()?,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    listen_route(path, v, registry, end, route, |at, block| {
        let skip = start.saturating_sub(at).min(block.len() as u64) as usize;
        for sample in block[skip..].iter().flatten() {
            wav.write_sample(*sample)?;
        }
        Ok(())
    })?;
    wav.finalize()?;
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
    let mix = export(path, v, &dir.join("mix.wav"), registry)?;
    files["mix.wav"] = mix["sha256"].clone();
    let graph = json!({"format":"philoop.graph/1","rate":v["rate"],"frames":v["frames"],"output":"master","nodes":{"master":{"op":"sample","files":{"audio":"mix.wav"}}},"attachments":attachments});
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
