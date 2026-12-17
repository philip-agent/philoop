//! CPAL device boundary. The caller starts each stream explicitly with play().
//! CPAL requests real-time scheduling for the stream threads it runs before
//! their callbacks. Core Audio callback threads are already real-time.
use anyhow::{bail, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait},
    Device, ErrorKind, FromSample, Host, Sample, SampleFormat, Stream, SupportedStreamConfig,
    SupportedStreamConfigRange, I24,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
    Arc,
};

/// Failures named in messages. Any other kind reads as a device error.
const CAUSES: [ErrorKind; 8] = [
    ErrorKind::DeviceBusy,
    ErrorKind::DeviceNotAvailable,
    ErrorKind::PermissionDenied,
    ErrorKind::StreamInvalidated,
    ErrorKind::UnsupportedConfig,
    ErrorKind::ResourceExhausted,
    ErrorKind::HostUnavailable,
    ErrorKind::BackendError,
];
const UNNAMED: u8 = u8::MAX;

/// What CPAL's error callback reported for one stream. The callback can run
/// on the device thread, so this only stores atomics.
pub struct Health {
    /// The stream stopped or must be rebuilt.
    pub failed: AtomicBool,
    /// The OS kept the device thread at normal priority. Audio still
    /// plays, with more risk of dropouts under load.
    pub realtime_denied: AtomicBool,
    /// Glitches such as captured packets the system dropped. CPAL keeps the
    /// stream running after each one.
    pub xruns: AtomicU64,
    cause: AtomicU8,
}

impl Default for Health {
    fn default() -> Self {
        Self {
            failed: AtomicBool::new(false),
            realtime_denied: AtomicBool::new(false),
            xruns: AtomicU64::new(0),
            cause: AtomicU8::new(UNNAMED),
        }
    }
}

impl Health {
    fn report(&self, err: &cpal::Error) {
        match err.kind() {
            ErrorKind::RealtimeDenied => self.realtime_denied.store(true, Ordering::Release),
            ErrorKind::Xrun => {
                self.xruns.fetch_add(1, Ordering::Relaxed);
            }
            kind => {
                // Keep the first failure. Later errors usually follow from it.
                if let Some(i) = CAUSES.iter().position(|k| *k == kind) {
                    let _ = self.cause.compare_exchange(
                        UNNAMED,
                        i as u8,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
                self.failed.store(true, Ordering::Release);
            }
        }
    }

    /// The first named failure, for a message after the stream stops.
    pub fn because(&self) -> String {
        CAUSES
            .get(self.cause.load(Ordering::Acquire) as usize)
            .map(|kind| format!(": {kind}"))
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Input,
    Output,
}

impl Direction {
    fn default_device(self, host: &Host) -> Option<Device> {
        match self {
            Self::Input => host.default_input_device(),
            Self::Output => host.default_output_device(),
        }
    }

    fn list(self, host: &Host) -> Result<Vec<Value>> {
        let default = self.default_device(host).and_then(|d| d.id().ok());
        let devices = match self {
            Self::Input => host.input_devices()?,
            Self::Output => host.output_devices()?,
        };
        let mut entries = Vec::new();
        for device in devices {
            // A device can be unplugged during enumeration. Never invent an index as its ID.
            let Ok(id) = device.id() else { continue };
            let name = device
                .description()
                .map(|d| d.name().to_owned())
                .unwrap_or_else(|_| id.to_string());
            let mut entry = json!({
                "id": id.to_string(), "name": name, "default": default.as_ref() == Some(&id)
            });
            let config = match self {
                Self::Input => device.default_input_config(),
                Self::Output => device.default_output_config(),
            };
            match config {
                Ok(config) => {
                    entry["channels"] = json!(config.channels());
                    entry["rate"] = json!(config.sample_rate());
                    entry["format"] = json!(config.sample_format().to_string());
                }
                Err(err) => entry["error"] = json!(err.to_string()),
            }
            entries.push(entry);
        }
        Ok(entries)
    }

    fn select(
        self,
        id: Option<&str>,
        rate: u32,
        channels: usize,
    ) -> Result<(Device, SupportedStreamConfig)> {
        let host = cpal::default_host();
        let direction = match self {
            Self::Input => "input",
            Self::Output => "output",
        };
        let device = match id {
            Some(id) => {
                let id = id.parse().context("invalid audio device ID")?;
                host.device_by_id(&id)
                    .with_context(|| format!("{direction} device unavailable"))?
            }
            None => self
                .default_device(&host)
                .with_context(|| format!("no default {direction} device"))?,
        };
        let config = match self {
            Self::Input => choose(device.supported_input_configs()?, rate, channels),
            Self::Output => choose(device.supported_output_configs()?, rate, channels),
        }
        .with_context(|| format!("{direction} device does not support {channels} channels at {rate} Hz in a compatible sample format"))?;
        Ok((device, config))
    }
}

pub fn devices() -> Result<Value> {
    let host = cpal::default_host();
    Ok(json!({
        "inputs": Direction::Input.list(&host)?,
        "outputs": Direction::Output.list(&host)?,
    }))
}

fn choose(
    ranges: impl IntoIterator<Item = SupportedStreamConfigRange>,
    rate: u32,
    channels: usize,
) -> Option<SupportedStreamConfig> {
    use SampleFormat::*;
    let formats = [F32, I32, I24, I16, U16];
    ranges
        .into_iter()
        .filter(|range| usize::from(range.channels()) == channels)
        .filter_map(|range| range.try_with_sample_rate(rate))
        .filter_map(|cfg| {
            let priority = formats.iter().position(|&f| f == cfg.sample_format())?;
            Some((priority, cfg))
        })
        .min_by_key(|(priority, _)| *priority)
        .map(|(_, cfg)| cfg)
}

// CPAL may deliver a different frame count on every callback. Only integer devices
// need conversion storage. Allocate it once and split larger buffers on frame boundaries.
const SCRATCH_FRAMES: usize = 1024;

fn pcm_input<T: Sample>(
    channels: usize,
    mut receive: impl FnMut(&[f32]),
) -> impl FnMut(&[T], &cpal::InputCallbackInfo)
where
    f32: FromSample<T>,
{
    let mut scratch = vec![0.0; SCRATCH_FRAMES * channels];
    move |data, _| {
        for part in data.chunks(scratch.len()) {
            for (dst, &src) in scratch.iter_mut().zip(part) {
                *dst = f32::from_sample(src);
            }
            receive(&scratch[..part.len()]);
        }
    }
}

fn pcm_output<T: Sample + FromSample<f32>>(
    channels: usize,
    mut fill: impl FnMut(&mut [f32], bool),
) -> impl FnMut(&mut [T], &cpal::OutputCallbackInfo) {
    let mut scratch = vec![0.0; SCRATCH_FRAMES * channels];
    move |data, _| {
        for (index, part) in data.chunks_mut(scratch.len()).enumerate() {
            let samples = &mut scratch[..part.len()];
            samples.fill(0.0);
            fill(samples, index == 0);
            for (dst, &src) in part.iter_mut().zip(samples.iter()) {
                // Integer PCM uses [-1, 1). In particular, +1 would overflow I24.
                *dst = T::from_sample(src.clamp(-1.0, 1.0 - f32::EPSILON / 2.0));
            }
        }
    }
}

pub fn input(
    id: Option<&str>,
    rate: u32,
    channels: usize,
    health: Arc<Health>,
    mut callback: impl FnMut(&[f32]) + Send + 'static,
) -> Result<Stream> {
    let (device, selected) = Direction::Input.select(id, rate, channels)?;
    let cfg = selected.config();
    let fail = move |err: cpal::Error| health.report(&err);
    match selected.sample_format() {
        SampleFormat::F32 => device.build_input_stream(cfg, move |x, _| callback(x), fail, None),
        SampleFormat::I32 => {
            device.build_input_stream(cfg, pcm_input::<i32>(channels, callback), fail, None)
        }
        SampleFormat::I24 => {
            device.build_input_stream(cfg, pcm_input::<I24>(channels, callback), fail, None)
        }
        SampleFormat::I16 => {
            device.build_input_stream(cfg, pcm_input::<i16>(channels, callback), fail, None)
        }
        SampleFormat::U16 => {
            device.build_input_stream(cfg, pcm_input::<u16>(channels, callback), fail, None)
        }
        other => bail!("unsupported input format {other}"),
    }
    .context("could not open input stream")
}

pub fn output(
    id: Option<&str>,
    rate: u32,
    channels: usize,
    health: Arc<Health>,
    mut callback: impl FnMut(&mut [f32], bool) + Send + 'static,
) -> Result<Stream> {
    let (device, selected) = Direction::Output.select(id, rate, channels)?;
    let cfg = selected.config();
    let fail = move |err: cpal::Error| health.report(&err);
    match selected.sample_format() {
        SampleFormat::F32 => {
            device.build_output_stream(cfg, move |x, _| callback(x, true), fail, None)
        }
        SampleFormat::I32 => {
            device.build_output_stream(cfg, pcm_output::<i32>(channels, callback), fail, None)
        }
        SampleFormat::I24 => {
            device.build_output_stream(cfg, pcm_output::<I24>(channels, callback), fail, None)
        }
        SampleFormat::I16 => {
            device.build_output_stream(cfg, pcm_output::<i16>(channels, callback), fail, None)
        }
        SampleFormat::U16 => {
            device.build_output_stream(cfg, pcm_output::<u16>(channels, callback), fail, None)
        }
        other => bail!("unsupported output format {other}"),
    }
    .context("could not open output stream")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::{
        BufferSize, InputStreamTimestamp, OutputStreamTimestamp, StreamInstant, SupportedBufferSize,
    };

    #[test]
    fn exact_configuration_prefers_float_and_preserves_default_buffer() {
        let range = |ch, format| {
            SupportedStreamConfigRange::new(
                ch,
                44_100,
                48_000,
                SupportedBufferSize::Unknown,
                format,
            )
        };
        let ranges = [
            range(2, SampleFormat::I16),
            range(2, SampleFormat::F32),
            range(1, SampleFormat::U16),
            range(4, SampleFormat::I8),
        ];
        let stereo = choose(ranges, 48_000, 2).unwrap();
        assert_eq!(stereo.sample_format(), SampleFormat::F32);
        assert_eq!(stereo.config().buffer_size, BufferSize::Default);
        assert_eq!(
            choose(ranges, 44_100, 1).unwrap().sample_format(),
            SampleFormat::U16
        );
        assert!(choose(ranges, 96_000, 2).is_none());
        assert!(choose(ranges, 48_000, 3).is_none());
        assert!(choose(ranges, 48_000, 4).is_none());
    }

    #[test]
    fn refused_real_time_scheduling_is_a_warning_not_a_stream_failure() {
        let health = Health::default();
        health.report(&ErrorKind::RealtimeDenied.into());
        assert!(health.realtime_denied.load(Ordering::Acquire));
        assert!(!health.failed.load(Ordering::Acquire));
        health.report(&ErrorKind::DeviceNotAvailable.into());
        assert!(health.failed.load(Ordering::Acquire));
    }

    // WASAPI reports a dropped capture packet as Xrun and keeps capturing.
    #[test]
    fn glitches_are_counted_and_the_first_failure_names_its_cause() {
        let health = Health::default();
        for _ in 0..3 {
            health.report(&ErrorKind::Xrun.into());
        }
        assert_eq!(health.xruns.load(Ordering::Relaxed), 3);
        assert!(!health.failed.load(Ordering::Acquire));
        assert_eq!(health.because(), "");
        health.report(&ErrorKind::Other.into());
        assert!(health.failed.load(Ordering::Acquire));
        assert_eq!(health.because(), "");
        health.report(&ErrorKind::PermissionDenied.into());
        health.report(&ErrorKind::DeviceNotAvailable.into());
        assert_eq!(
            health.because(),
            format!(": {}", ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn pcm_capture_preserves_interleaving_across_chunks() {
        let info = cpal::InputCallbackInfo::new(InputStreamTimestamp {
            callback: StreamInstant::ZERO,
            capture: StreamInstant::ZERO,
        });
        let audio = [i16::MIN, 0, 16_384].repeat(SCRATCH_FRAMES + 1);
        let mut frames = 0;
        pcm_input(3, |part| {
            for frame in part.chunks(3) {
                assert_eq!(frame, &[-1.0, 0.0, 0.5]);
                frames += 1;
            }
        })(&audio, &info);
        assert_eq!(frames, SCRATCH_FRAMES + 1);
    }

    #[test]
    fn pcm_playback_saturates_and_clears_unwritten_tail() {
        let info = cpal::OutputCallbackInfo::new(OutputStreamTimestamp {
            callback: StreamInstant::ZERO,
            playback: StreamInstant::ZERO,
        });
        let mut data = vec![0u16; (SCRATCH_FRAMES + 1) * 2];
        let mut first = true;
        pcm_output(2, |part, starts_callback| {
            assert_eq!(starts_callback, first);
            if first {
                part[..2].copy_from_slice(&[-2.0, 2.0]);
                first = false;
            }
        })(&mut data, &info);
        assert_eq!(data[..2], [0, u16::MAX]);
        assert!(data[2..].iter().all(|&s| s == 32_768));

        let mut high_resolution = [I24::EQUILIBRIUM; 2];
        pcm_output(2, |part, _| part.copy_from_slice(&[-1.0, 1.0]))(&mut high_resolution, &info);
        assert_eq!(high_resolution.map(I24::inner), [-8_388_608, 8_388_607]);
    }
}
