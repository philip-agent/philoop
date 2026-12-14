use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize, serde::Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Play,
    Perform,
    Record,
    Rehearse,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub mode: Mode,
    #[serde(default)]
    pub paced: bool,
    pub source: Option<PathBuf>,
    pub take: Option<PathBuf>,
    pub monitor_file: Option<PathBuf>,
    pub backing: Option<PathBuf>,
    pub route: Option<Vec<[u64; 2]>>,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub frames: Option<u64>,
    pub rate: Option<u32>,
    pub channels: Option<usize>,
    pub output_channels: usize,
    pub monitor_gain: f32,
    pub backing_gain: f32,
    pub block: usize,
    pub slots: usize,
    #[serde(default, deserialize_with = "crate::control::optional_graph")]
    pub graph: Option<serde_json::Value>,
    pub effects: Option<Effects>,
    #[serde(default)]
    pub taps: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effects {
    pub root: PathBuf,
    // Python owns these parameters, including integers wider than u64.
    pub chain: Box<serde_json::value::RawValue>,
}

pub struct Audio {
    data: Vec<f32>,
    // Exclusive transport end and source start for each visit.
    visits: Vec<(u64, u64)>,
    pub channels: usize,
    pub rate: u32,
}

impl Audio {
    pub fn read(path: &Path) -> Result<Self> {
        let reader = hound::WavReader::open(path).context("cannot open WAV")?;
        Self::decode(reader)
    }

    pub(crate) fn decode(mut reader: hound::WavReader<impl std::io::Read>) -> Result<Self> {
        let spec = reader.spec();
        let channels = usize::from(spec.channels);
        ensure!(
            (1..=256).contains(&channels) && spec.sample_rate > 0,
            "invalid WAV format"
        );
        let n = reader.len() as usize;
        ensure!(
            n > 0 && n <= 128 * 1024 * 1024,
            "empty WAV or over 512 MiB decoded"
        );
        let mut data = Vec::with_capacity(n);
        match spec.sample_format {
            hound::SampleFormat::Float => {
                for x in reader.samples::<f32>() {
                    let x = x?;
                    ensure!(x.is_finite(), "non-finite input");
                    data.push(x);
                }
            }
            hound::SampleFormat::Int => {
                ensure!(
                    (1..=32).contains(&spec.bits_per_sample),
                    "invalid PCM depth"
                );
                let scale = 2.0_f32.powi(1 - i32::from(spec.bits_per_sample));
                for x in reader.samples::<i32>() {
                    data.push(x? as f32 * scale);
                }
            }
        }
        ensure!(
            data.len() == n && n.is_multiple_of(channels),
            "partial WAV frame"
        );
        Ok(Self {
            data,
            visits: Vec::new(),
            channels,
            rate: spec.sample_rate,
        })
    }

    pub fn samples(&self) -> &[f32] {
        &self.data
    }

    pub fn frames(&self) -> u64 {
        self.visits
            .last()
            .map_or((self.data.len() / self.channels) as u64, |v| v.0)
    }

    fn route(&mut self, route: &[[u64; 2]]) -> Result<()> {
        ensure!(
            (1..=65536).contains(&route.len()),
            "expected 1 to 65536 visits"
        );
        let frames = self.frames();
        let mut end = 0;
        for &[start, stop] in route {
            ensure!(start < stop && stop <= frames, "invalid backing visit");
            end += stop - start;
            self.visits.push((end, start));
        }
        Ok(())
    }

    pub fn frame(&self, index: u64) -> &[f32] {
        let index = if self.visits.is_empty() {
            index
        } else {
            let i = self.visits.partition_point(|&(end, _)| end <= index);
            let Some(&(_, source)) = self.visits.get(i) else {
                return &[];
            };
            source + (index - if i == 0 { 0 } else { self.visits[i - 1].0 })
        };
        if index >= (self.data.len() / self.channels) as u64 {
            return &[];
        }
        let start = index as usize * self.channels;
        &self.data[start..start + self.channels]
    }

    pub fn add(&self, start: u64, output: &mut [f32], width: usize, gain: f32) {
        if !self.visits.is_empty() {
            for (i, dst) in output.chunks_exact_mut(width).enumerate() {
                let src = self.frame(start + i as u64);
                if src.is_empty() {
                    break;
                }
                for (j, y) in dst.iter_mut().enumerate() {
                    *y += src[if self.channels == 1 { 0 } else { j }] * gain;
                }
            }
            return;
        }
        let base = (start as usize)
            .saturating_mul(self.channels)
            .min(self.data.len());
        for (src, dst) in self.data[base..]
            .chunks_exact(self.channels)
            .zip(output.chunks_exact_mut(width))
        {
            for (j, y) in dst.iter_mut().enumerate() {
                *y += src[if self.channels == 1 { 0 } else { j }] * gain;
            }
        }
    }
}

pub struct Plan {
    pub req: Request,
    pub source: Option<Audio>,
    pub backing: Option<Audio>,
    pub backing_frames: Option<u64>,
    pub rate: u32,
    pub frames: u64,
    pub channels: usize,
    pub output: bool,
}

impl Plan {
    pub fn prepare(req: Request) -> Result<Self> {
        let rehearsal = req.mode == Mode::Rehearse;
        let record = req.mode == Mode::Record;
        let perform = req.mode == Mode::Perform;
        let graph = req.graph.is_some();
        ensure!(
            req.take.is_some() == (record || rehearsal),
            "record and rehearse require a take"
        );
        ensure!(
            req.source.is_some() == rehearsal && (rehearsal || req.monitor_file.is_none()),
            "invalid file routing"
        );
        ensure!(
            !rehearsal || (req.input_device.is_none() && req.output_device.is_none()),
            "rehearsal cannot use devices"
        );
        ensure!(
            record
                || (req.input_device.is_none()
                    && req.channels.is_none()
                    && (perform || (req.frames.is_none() && req.rate.is_none()))),
            "capture settings require record mode"
        );
        ensure!(
            !perform || (graph && req.backing.is_none()),
            "perform requires a graph without a backing WAV"
        );
        ensure!(graph || req.taps.is_empty(), "taps require a graph");
        ensure!(
            !graph || (req.monitor_gain == 0.0 && req.backing_gain == 1.0),
            "a Live graph replaces monitor and backing gains"
        );
        ensure!(
            !graph || !rehearsal || req.monitor_file.is_some(),
            "a rehearsal graph requires a monitor destination"
        );
        ensure!(
            (1..=256).contains(&req.output_channels),
            "invalid output width"
        );
        ensure!(
            req.monitor_gain.is_finite() && req.backing_gain.is_finite(),
            "invalid gain"
        );
        ensure!(
            (1..=65536).contains(&req.block) && (2..=65536).contains(&req.slots),
            "invalid block or slot count"
        );
        if let Some(m) = &req.monitor_file {
            ensure!(
                Some(m) != req.take.as_ref() && !m.try_exists()?,
                "monitor destination is not new"
            );
        }
        if let Some(path) = &req.take {
            ensure!(!path.try_exists()?, "take already exists");
        }
        let source = req.source.as_deref().map(Audio::read).transpose()?;
        let mut backing = req.backing.as_deref().map(Audio::read).transpose()?;
        let backing_frames = backing.as_ref().map(Audio::frames);
        if let Some(route) = &req.route {
            backing
                .as_mut()
                .context("route requires backing")?
                .route(route)?;
        }
        let (rate, frames, channels) = match req.mode {
            Mode::Perform => (
                req.rate.context("missing rate")?,
                req.frames.context("missing frame count")?,
                0,
            ),
            Mode::Record => (
                req.rate.context("missing rate")?,
                req.frames.context("missing frame count")?,
                req.channels.context("missing input width")?,
            ),
            Mode::Rehearse | Mode::Play => {
                let a = if rehearsal {
                    source.as_ref()
                } else {
                    backing.as_ref()
                }
                .context("missing WAV")?;
                (a.rate, a.frames(), if rehearsal { a.channels } else { 0 })
            }
        };
        ensure!(
            rate > 0
                && frames > 0
                && (perform || req.mode == Mode::Play || (1..=256).contains(&channels)),
            "invalid capture dimensions"
        );
        ensure!(
            rate.checked_mul(4 * req.output_channels.max(channels) as u32)
                .is_some(),
            "invalid WAV byte rate"
        );
        let width = channels.max(req.output_channels);
        ensure!(
            req.block <= 16 * 1024 * 1024 / width / req.slots,
            "queue exceeds 16 million samples"
        );
        if channels != 0 {
            ensure!(
                frames <= (u64::from(u32::MAX) - 128) / 4 / channels as u64,
                "take exceeds RIFF size"
            );
        }
        if let Some(a) = &backing {
            ensure!(
                a.rate == rate && (graph || a.channels == 1 || a.channels == req.output_channels),
                "backing WAV must match sample rate and be mono or match output width"
            );
        }
        let output = if rehearsal {
            req.monitor_file.is_some()
        } else {
            graph || backing.is_some() || req.monitor_gain != 0.0
        };
        if req.effects.is_some() {
            ensure!(
                channels > 0 && output && req.block == 512 && (req.monitor_gain != 0.0 || graph),
                "invalid monitor routing or block size"
            );
        }
        if !output && (req.output_device.is_some() || backing.is_some() || req.monitor_gain != 0.0)
        {
            bail!("output was requested without a monitor destination");
        }
        if req.monitor_file.is_some() {
            ensure!(
                frames <= (u64::from(u32::MAX) - 128) / 4 / req.output_channels as u64,
                "monitor exceeds RIFF size"
            );
        }
        Ok(Self {
            req,
            source,
            backing,
            backing_frames,
            rate,
            frames,
            channels,
            output,
        })
    }
}
