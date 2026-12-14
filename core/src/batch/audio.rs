//! Native Batch signals are always planar. Quantize to f32 once at each node boundary.
use super::*;
use std::io::{BufReader, Seek, SeekFrom};

#[derive(Debug)]
pub struct Signal {
    pub channels: usize,
    pub frames: usize,
    pub data: Vec<f32>,
}

impl Signal {
    pub fn new(channels: usize, frames: usize) -> Result<Self> {
        let count = channels.checked_mul(frames).context("signal too large")?;
        ensure!(count > 0, "empty signal");
        let mut data = Vec::new();
        data.try_reserve_exact(count)?;
        data.resize(count, 0.);
        Ok(Self {
            channels,
            frames,
            data,
        })
    }
    pub fn row(&self, ch: usize) -> &[f32] {
        &self.data[ch * self.frames..(ch + 1) * self.frames]
    }
    pub fn row_mut(&mut self, ch: usize) -> &mut [f32] {
        &mut self.data[ch * self.frames..(ch + 1) * self.frames]
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.data.iter().all(|x| x.is_finite()),
            "audio contains nonfinite samples"
        );
        Ok(())
    }
    pub fn slice(&self, [a, b]: Span) -> Result<Self> {
        ensure!(a < b && b <= self.frames, "invalid signal interval");
        let mut result = Self::new(self.channels, b - a)?;
        for c in 0..self.channels {
            result.row_mut(c).copy_from_slice(&self.row(c)[a..b]);
        }
        Ok(result)
    }
    pub fn stats(&self, rate: usize) -> Value {
        Levels::planar(&self.data, self.channels).finish(rate, self.frames)
    }
}

/// Accumulate in frame order for each channel, independent of the file reader's
/// block size. The same reductions serve Batch signals and standalone WAVs.
#[derive(Default)]
struct Channel {
    peak: f64,
    over: usize,
    sum: f64,
    energy: f64,
}

impl Channel {
    fn push(&mut self, x: f64) {
        self.peak = self.peak.max(x.abs());
        self.over += usize::from(x.abs() > 1.);
        self.sum += x;
        self.energy += x * x;
    }
}

pub(super) struct Levels {
    rows: Vec<Channel>,
    dot: f64,
}

impl Levels {
    pub fn new(channels: usize) -> Self {
        Self {
            rows: (0..channels).map(|_| Channel::default()).collect(),
            dot: 0.,
        }
    }
    pub fn planar<T: Copy + Into<f64>>(data: &[T], channels: usize) -> Self {
        let frames = data.len() / channels;
        let mut result = Self::new(channels);
        for (row, samples) in result.rows.iter_mut().zip(data.chunks_exact(frames)) {
            for &x in samples {
                row.push(x.into());
            }
        }
        if channels == 2 {
            result.dot = data[..frames]
                .iter()
                .zip(&data[frames..])
                .map(|(&a, &b)| a.into() * b.into())
                .sum();
        }
        result
    }
    pub fn interleaved(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.rows.len()) {
            for (row, &x) in self.rows.iter_mut().zip(frame) {
                row.push(x.into());
            }
            if frame.len() == 2 {
                self.dot += f64::from(frame[0]) * f64::from(frame[1]);
            }
        }
    }
    pub fn finish(self, rate: usize, frames: usize) -> Value {
        let mut stats = self.measure(frames);
        stats["rate"] = json!(rate);
        stats["seconds"] = json!(frames as f64 / rate as f64);
        stats
    }
    pub fn measure(self, frames: usize) -> Value {
        let peak = self.rows.iter().map(|row| row.peak).fold(0., f64::max);
        let over = self.rows.iter().map(|row| row.over).sum::<usize>();
        let dc = self
            .rows
            .iter()
            .map(|row| row.sum / frames as f64)
            .collect::<Vec<_>>();
        let square = self
            .rows
            .iter()
            .map(|row| row.energy / frames as f64)
            .collect::<Vec<_>>();
        let channels = self.rows.len();
        let mut stats = json!({"frames":frames,"channels":channels,"peak":peak,"over":over,"dc":dc,
            "rms":(square.iter().sum::<f64>()/channels as f64).sqrt(),
            "rms_channels":square.iter().map(|x|x.sqrt()).collect::<Vec<_>>()});
        if channels == 2 && square[0] > 0. && square[1] > 0. {
            stats["lr_cosine"] = json!(self.dot / frames as f64 / (square[0] * square[1]).sqrt());
        }
        stats
    }
}

fn gains(node: &Value, port: &str, [a, b]: Span) -> Result<(f64, Option<Vec<f64>>)> {
    let c = &node["automation"][port];
    if c.is_null() {
        let gain = match node["params"].get(port) {
            Some(v) => v.as_f64().context("invalid gain")?,
            None => 1.,
        };
        return Ok((gain, None));
    }
    let points = list(&c["points"]);
    let values = points
        .iter()
        .map(|p| Ok((num(&p[0]), p[1].as_f64().context("invalid gain")?)))
        .collect::<Result<Vec<_>>>()?;
    let linear = c["mode"] == "linear";
    let mut i = 0;
    let mut curve = Vec::with_capacity(b - a);
    for t in a..b {
        while i + 1 < values.len() && t >= values[i + 1].0 {
            i += 1;
        }
        let (x, y) = values[i];
        curve.push(if linear && t > x && i + 1 < values.len() {
            let (u, v) = values[i + 1];
            (v - y) / (u - x) as f64 * (t - x) as f64 + y
        } else {
            y
        });
    }
    Ok((1., Some(curve)))
}

pub(super) fn mix(n: &Value, span: Span, inputs: &BTreeMap<&str, Signal>) -> Result<Signal> {
    let frames = span[1] - span[0];
    let width = inputs
        .values()
        .map(|s| s.channels)
        .max()
        .context("empty mix")?;
    let mut bus = vec![0.; width.checked_mul(frames).context("mix too large")?];
    for (port, src) in fields(&n["inputs"]) {
        let s = &inputs[src.as_str().unwrap()];
        ensure!(
            (s.channels == 1 || s.channels == width) && s.frames == frames,
            "mix expects matched channels or mono"
        );
        let (gain, curve) = gains(n, port, span)?;
        crate::accumulate(&s.data, frames, gain, curve.as_deref(), &mut bus);
    }
    Ok(Signal {
        channels: width,
        frames,
        data: bus.into_iter().map(|v| v as f32).collect(),
    })
}

pub(super) fn patch(
    n: &Value,
    rate: usize,
    frames: usize,
    inputs: &BTreeMap<&str, Signal>,
) -> Result<Signal> {
    let load = |port: &str| inputs.get(text(&n["inputs"], port));
    let (input, backing) = (load("input"), load("backing"));
    let width = list(&n["graph"]["outputs"]).len();
    let rate = u32::try_from(rate)?;
    for channels in std::iter::once(width).chain(inputs.values().map(|s| s.channels)) {
        ensure!(
            channels <= 256
                && frames <= 128 * 1024 * 1024 / channels
                && rate.checked_mul(4 * channels as u32).is_some(),
            "patch exceeds 256 channels, 512 MiB or WAV byte rate limit"
        );
    }
    let edits = serde_json::from_value(n.get("edits").cloned().unwrap_or(json!([])))?;
    let mut graph = crate::control::Replay::compile(
        n["graph"].clone(),
        edits,
        rate,
        input.map_or(0, |s| s.channels),
        backing.map_or(0, |s| s.channels),
        width,
        frames as u64,
    )?;
    let mut result = Signal::new(width, frames)?;
    let mut src = Vec::with_capacity(256);
    let mut track = Vec::with_capacity(256);
    let mut out = vec![0.; width];
    let mut gaps = list(&n["input_gaps"]).iter().peekable();
    let mut cursor = 0;
    let copy = |s: Option<&Signal>, i: usize, buf: &mut Vec<f32>| {
        buf.clear();
        if let Some(s) = s {
            buf.extend((0..s.channels).map(|c| s.row(c)[i]));
        }
    };
    for frame in 0..frames {
        if let Some(gap) = gaps.peek().filter(|g| frame >= num(&g[0])) {
            src.clear();
            if frame + 1 == num(&gap[1]) {
                gaps.next();
            }
        } else {
            copy(input, cursor, &mut src);
            cursor += 1;
        }
        copy(backing, frame, &mut track);
        ensure!(
            graph.tick(frame as u64, &src, &track, &mut out)?,
            "non-finite graph signal at frame {frame}"
        );
        for (c, v) in out.iter().enumerate() {
            result.row_mut(c)[frame] = *v;
        }
    }
    Ok(result)
}

pub(super) struct Wave {
    stream: BufReader<fs::File>,
    offset: u64,
    pub channels: usize,
    bytes: usize,
    float: bool,
    pub(super) rate: usize,
    pub(super) frames: usize,
}

// Compute constants once per sample node. Preserve the v1 operation order
// when converting absolute integer ticks to fractional source positions.
struct Playback {
    start: usize,
    offset: f64,
    source_rate: f64,
    rate: f64,
    speed: f64,
    epsilon: f64,
    last: f64,
}

impl Playback {
    fn new(wave: &Wave, params: &Value, rate: usize) -> Result<Self> {
        let offset = num(&params["offset"]);
        let max = offset.max(wave.frames) as f64;
        let speed = match params.get("speed") {
            Some(v) => v.as_f64().context("invalid speed")?,
            None => 1.,
        };
        Ok(Self {
            start: num(&params["start"]),
            offset: offset as f64,
            source_rate: wave.rate as f64,
            rate: rate as f64,
            speed,
            epsilon: 4. * (max.next_up() - max),
            last: (wave.frames - 1) as f64,
        })
    }

    fn position(&self, frame: usize) -> f64 {
        let elapsed = (frame - self.start) as f64;
        let x = self.offset + elapsed * self.source_rate * self.speed / self.rate;
        let x = if x.abs() <= self.epsilon { 0. } else { x };
        if (x - self.last).abs() <= self.epsilon {
            self.last
        } else {
            x
        }
    }

    // A plan only needs a conservative bound, including interpolation neighbours.
    fn bounds(&self, [a, b]: Span) -> Span {
        if a >= b {
            return [0, 0];
        }
        let x = self.position(a);
        let y = self.position(b - 1);
        if x.max(y) < 0. || x.min(y) > self.last {
            return [0, 0];
        }
        [
            x.min(y).max(0.).floor() as usize,
            x.max(y).min(self.last).ceil() as usize + 1,
        ]
    }

    // A stride can jump over the end of the file or even over the whole
    // signal. Trim silent ticks before decoding the remaining monotone span.
    fn active(&self, [a, b]: Span) -> Span {
        let a = a.max(self.start);
        let partition = |before: &dyn Fn(f64) -> bool| {
            let (mut lo, mut hi) = (a, b);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if before(self.position(mid)) {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        if self.speed < 0. {
            [partition(&|x| x > self.last), partition(&|x| x >= 0.)]
        } else {
            [partition(&|x| x < 0.), partition(&|x| x <= self.last)]
        }
    }
}

impl Wave {
    pub fn open(path: &Path) -> Result<Self> {
        // Avoid reading ahead into the samples when only metadata is requested.
        let mut stream = fs::File::open(path)?;
        let mut h = [0u8; 12];
        stream.read_exact(&mut h)?;
        ensure!(
            &h[..4] == b"RIFF" && &h[8..] == b"WAVE",
            "expected RIFF WAV"
        );
        let end = 8 + u32::from_le_bytes(h[4..8].try_into()?) as u64;
        ensure!(end <= stream.metadata()?.len(), "truncated WAV");
        let (mut pos, mut fmt, mut data) = (12, Vec::new(), None);
        while pos + 8 <= end {
            stream.seek(SeekFrom::Start(pos))?;
            stream.read_exact(&mut h[..8])?;
            let size = u32::from_le_bytes(h[4..8].try_into()?) as u64;
            pos += 8;
            ensure!(pos + size <= end, "truncated WAV chunk");
            match &h[..4] {
                b"fmt " => {
                    fmt.resize(size.min(40) as usize, 0);
                    stream.read_exact(&mut fmt)?;
                }
                b"data" => data = Some((pos, size as usize)),
                _ => {}
            }
            if !fmt.is_empty() && data.is_some() {
                break;
            }
            pos += size + size % 2;
        }
        let (offset, size) = data.context("missing WAV data")?;
        ensure!(
            fmt.len() >= 16 && size != 0,
            "missing or incomplete WAV fmt or data"
        );
        let word = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]) as usize;
        let (mut tag, channels, align, bits) = (word(0), word(2), word(12), word(14));
        let rate = u32::from_le_bytes(fmt[4..8].try_into()?) as usize;
        if tag == 65534 {
            ensure!(
                fmt.len() >= 40
                    && word(16) >= 22
                    && fmt[26..40] == [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113],
                "unsupported extensible WAV format"
            );
            tag = word(24);
        }
        ensure!(
            rate > 0
                && channels > 0
                && align > 0
                && align * 8 == channels * bits
                && size % align == 0,
            "invalid WAV layout"
        );
        ensure!(
            matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64)),
            "unsupported WAV tag {tag}, {bits} bits"
        );
        Ok(Self {
            stream: BufReader::new(stream),
            offset,
            channels,
            bytes: bits / 8,
            float: tag == 3,
            rate,
            frames: size / align,
        })
    }

    pub(super) fn info(&self) -> Value {
        json!({"rate":self.rate,"frames":self.frames,"channels":self.channels,
               "bytes_per_frame":self.channels*self.bytes})
    }

    /// Deliver a bounded interleaved window without decoding any other samples.
    pub(super) fn stream(
        &mut self,
        first: usize,
        end: usize,
        mut send: impl FnMut(&[f32]) -> Result<()>,
    ) -> Result<()> {
        ensure!(first < end && end <= self.frames, "invalid WAV range");
        let step = 262144 / self.channels;
        for start in (first..end).step_by(step) {
            send(&self.read(start, start.saturating_add(step).min(end))?)?;
        }
        Ok(())
    }

    pub(super) fn read(&mut self, first: usize, end: usize) -> Result<Vec<f32>> {
        let align = self.channels * self.bytes;
        let mut data = vec![0; (end - first) * align];
        self.stream
            .seek(SeekFrom::Start(self.offset + (first * align) as u64))?;
        self.stream.read_exact(&mut data)?;
        data.chunks_exact(self.bytes)
            .map(|s| {
                let value = match (self.float, s.len()) {
                    (true, 8) => f64::from_le_bytes(s.try_into()?) as f32,
                    (true, 4) => f32::from_le_bytes(s.try_into()?),
                    (false, 1) => (s[0] as f32 - 128.) / 128.,
                    (false, 2) => i16::from_le_bytes(s.try_into()?) as f32 / 32768.,
                    (false, 3) => i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 2147483648.,
                    (false, 4) => i32::from_le_bytes(s.try_into()?) as f32 / 2147483648.,
                    _ => unreachable!(),
                };
                ensure!(value.is_finite(), "audio contains nonfinite samples");
                Ok(value)
            })
            .collect()
    }
    fn pieces(&self, p: &Value, rate: usize, [a, b]: Span) -> Result<Vec<(usize, usize, usize)>> {
        ensure!(rate == self.rate, "sample slices require project-rate WAVs");
        let mut pieces = Vec::new();
        for part in list(&p["slices"]) {
            let (lo, hi, offset) = (num(&part[0]), num(&part[1]), num(&part[2]));
            ensure!(
                offset.saturating_add(hi - lo) <= self.frames,
                "sample slice outside WAV"
            );
            if lo.max(a) < hi.min(b) {
                pieces.push((
                    lo.max(a) - a,
                    offset + (lo.max(a) - lo),
                    offset + (hi.min(b) - lo),
                ));
            }
        }
        Ok(pieces)
    }

    pub fn span(&self, p: &Value, rate: usize, [a, b]: Span) -> Result<Span> {
        if p.get("slices").is_some() {
            let pieces = self.pieces(p, rate, [a, b])?;
            return Ok([
                pieces.iter().map(|p| p.1).min().unwrap_or(0),
                pieces.iter().map(|p| p.2).max().unwrap_or(0),
            ]);
        }
        let playback = Playback::new(self, p, rate)?;
        Ok(playback.bounds([a.max(playback.start), b]))
    }

    pub fn sample(&mut self, n: &Value, rate: usize, [a, b]: Span) -> Result<Signal> {
        let mut result = Signal::new(self.channels, b - a)?;
        let (gain, curve) = gains(n, "gain", [a, b])?;
        let level = |i: usize| curve.as_ref().map_or(gain, |v| v[i]);
        // Gain also applies to silence. Preserve signed zero in v1 hashes.
        if curve.is_some() || gain.is_sign_negative() {
            for i in 0..result.frames {
                let silent = (0.0 * level(i)) as f32;
                for c in 0..result.channels {
                    result.row_mut(c)[i] = silent;
                }
            }
        }
        let p = &n["params"];
        let limit = (262144 / self.channels).clamp(2, 65536);
        if p.get("slices").is_some() {
            for (mut dst, mut first, end) in self.pieces(p, rate, [a, b])? {
                while first < end {
                    let stop = (first + limit).min(end);
                    let data = self.read(first, stop)?;
                    for row in data.chunks_exact(self.channels) {
                        for (c, &x) in row.iter().enumerate() {
                            result.row_mut(c)[dst] = (x as f64 * level(dst)) as f32;
                        }
                        dst += 1;
                    }
                    first = stop;
                }
            }
        } else {
            // Read only interpolation neighbours. Split large strides to avoid
            // decoding an entire file for a handful of distant frames.
            let playback = Playback::new(self, p, rate)?;
            let [first, end] = playback.active([a, b]);
            let mut pending = vec![(first, end)];
            while let Some((lo, hi)) = pending.pop() {
                if lo >= hi {
                    continue;
                }
                let [first, end] = playback.bounds([lo, hi]);
                if first == end {
                    continue;
                }
                let count = hi - lo;
                if count > 1
                    && (count > limit
                        || end - first > limit
                        || (end - first).saturating_sub(count) * self.channels * self.bytes
                            > (count - 1) * 16384)
                {
                    let mid = lo + count / 2;
                    pending.extend([(mid, hi), (lo, mid)]);
                    continue;
                }
                let data = self.read(first, end)?;
                for frame in lo..hi {
                    let x = playback.position(frame);
                    let i = (x as usize - first) * self.channels;
                    let fract = x.fract();
                    for c in 0..self.channels {
                        let v = data[i + c] as f64;
                        let y = if fract == 0. {
                            v
                        } else {
                            (data[i + c + self.channels] as f64 - v) * fract + v
                        };
                        result.row_mut(c)[frame - a] = (y * level(frame - a)) as f32;
                    }
                }
            }
        }
        Ok(result)
    }
}

pub fn write_wave(path: &Path, rate: usize, signal: &Signal) -> Result<()> {
    write_wave_as(path, rate, signal, false, false)
}

pub(super) fn write_wave_as(
    path: &Path,
    rate: usize,
    signal: &Signal,
    pcm: bool,
    replace: bool,
) -> Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    if replace {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let channels = u16::try_from(signal.channels)?;
    let sample_rate = u32::try_from(rate)?;
    ensure!(
        signal.data.len() <= (u32::MAX as usize - 128) / 4
            && rate * signal.channels <= u32::MAX as usize / 4
            && channels <= u16::MAX / 4,
        "WAV too large"
    );
    let spec = hound::WavSpec {
        channels,
        sample_rate,
        bits_per_sample: if pcm { 16 } else { 32 },
        sample_format: if pcm {
            hound::SampleFormat::Int
        } else {
            hound::SampleFormat::Float
        },
    };
    let mut out = hound::WavWriter::new(std::io::BufWriter::new(&mut tmp), spec)?;
    for i in 0..signal.frames {
        for c in 0..signal.channels {
            let sample = signal.row(c)[i];
            if pcm {
                out.write_sample((f64::from(sample) * 32768.).round_ties_even() as i16)?;
            } else {
                out.write_sample(sample)?;
            }
        }
    }
    out.finalize()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

#[test]
fn metadata_does_not_read_ahead_into_samples() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("samples.wav");
    write_wave(&path, 24000, &Signal::new(1, 100000)?)?;
    let wave = Wave::open(&path)?;
    assert_eq!(wave.info()["frames"], 100000);
    // Inspect the OS cursor so even buffered I/O into the payload is detected.
    assert_eq!(wave.stream.get_ref().stream_position()?, wave.offset);
    Ok(())
}
