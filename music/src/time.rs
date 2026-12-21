//! Exact piecewise tempo integration. Keep fractions through the final sample rounding.
use anyhow::{ensure, Context, Result};
use num_bigint::BigInt;
use num_rational::BigRational as Q;
use num_traits::{One, ToPrimitive, Zero};
use serde_json::{json, Value};

fn rational(v: &Value) -> Result<Q> {
    let q = if let Some(s) = v.as_str() {
        let (a, b) = s.split_once('/').context("expected a/b")?;
        ensure!(
            [a, b].iter().all(|n| n.bytes().all(|c| c.is_ascii_digit())),
            "invalid fraction"
        );
        let b: BigInt = b.parse()?;
        ensure!(!b.is_zero(), "zero denominator");
        Q::new(a.parse()?, b)
    } else {
        ensure!(v.is_number(), "expected a beat number");
        let s = v.to_string();
        let (n, e) = if let Some((n, e)) = s.split_once(['e', 'E']) {
            (n, e.parse::<i32>()?)
        } else {
            (s.as_str(), 0)
        };
        ensure!((-400..=400).contains(&e), "beat exponent out of range");
        let places = n.split_once('.').map_or(0, |(_, f)| f.len() as i32);
        Q::from_integer(n.replace('.', "").parse()?) * Q::from_integer(10.into()).pow(e - places)
    };
    ensure!(q >= Q::zero(), "negative beat");
    Ok(q)
}

/// The v1 graph digest already binds integer frames, fraction strings and
/// the shortest binary64 spelling of every decimal. Bind any additional
/// precision used by the clock at its exact score location. No extension
/// is needed for scores that can be represented without loss in v1.
pub(crate) fn timing_extension(score: &Value) -> Value {
    fn extra(v: &Value) -> Option<String> {
        let Value::Number(n) = v else { return None };
        if !n.as_str().contains(['.', 'E', 'e']) {
            return None;
        }
        let short = json!(n.as_f64()?);
        if v == &short {
            return None;
        }
        let exact = rational(v).ok()?;
        (exact != rational(&short).ok()?).then(|| exact.to_string())
    }
    let mut out = Value::Null;
    if let Some(points) = score["tempo"].as_array() {
        for (index, pair) in points.iter().enumerate() {
            for i in 0..2 {
                if let Some(value) = extra(&pair[i]) {
                    out["tempo"][index.to_string()][i.to_string()] = Value::String(value);
                }
            }
        }
    }
    for kind in ["regions", "notes", "clips"] {
        if let Some(rows) = score[kind].as_object() {
            for (id, row) in rows {
                let span = if kind == "regions" { row } else { &row["span"] };
                for i in 0..2 {
                    if let Some(value) = extra(&span[i]["beat"]) {
                        out[kind][id][i.to_string()] = Value::String(value);
                    }
                }
            }
        }
    }
    out
}

struct Segment {
    beat: Q,
    frame: Q,
    step: Q,
}
pub struct Clock {
    segments: Vec<Segment>,
    frames: u64,
    rate: u32,
}
impl Clock {
    pub fn rate(&self) -> u32 {
        self.rate
    }
    pub fn new(rate: u32, frames: u64, score: &Value) -> Result<Self> {
        ensure!(rate > 0, "invalid rate");
        let mut segments: Vec<Segment> = Vec::new();
        let default = json!([[0, 120]]);
        for point in score
            .get("tempo")
            .unwrap_or(&default)
            .as_array()
            .context("tempo")?
        {
            ensure!(
                point.as_array().is_some_and(|p| p.len() == 2),
                "invalid tempo point"
            );
            let beat = rational(&point[0])?;
            ensure!(
                segments
                    .last()
                    .map_or_else(|| beat.is_zero(), |p| beat > p.beat),
                "expected increasing beats starting at zero"
            );
            let bpm = rational(&point[1])?;
            ensure!(bpm > Q::zero(), "nonpositive tempo");
            let step = Q::from_integer(BigInt::from(rate) * 60) / bpm;
            let frame = if let Some(last) = segments.last() {
                &last.frame + (&beat - &last.beat) * &last.step
            } else {
                Q::zero()
            };
            segments.push(Segment { beat, frame, step });
        }
        ensure!(!segments.is_empty(), "empty tempo");
        Ok(Self {
            segments,
            frames,
            rate,
        })
    }
    /// The frame at the same beat under `next`, another tempo map, so a
    /// marker or an audio clip stays on its bar when the tempo changes. A
    /// frame on a tick of this map lands on that tick exactly, so a
    /// position on the grid keeps it through any number of changes.
    pub fn follow(&self, frame: u64, next: &Clock) -> Result<u64> {
        let beat = self.beat_at(frame);
        let ppq = Q::from_integer(crate::playlist::PPQ.into());
        let tick = (&beat * &ppq).round() / &ppq;
        let beat = if self.frame_at(&tick)? == frame {
            tick
        } else {
            beat
        };
        next.frame_at(&beat)
    }
    /// Resolve a frame or beat position without rebuilding the tempo map.
    pub fn position(&self, value: &Value) -> Result<u64> {
        if let Some(f) = value.as_u64() {
            return Ok(f);
        }
        ensure!(
            value.as_object().is_some_and(|o| o.len() == 1),
            "expected frame or beat"
        );
        self.frame_at(&rational(&value["beat"])?)
    }
    fn frame_at(&self, beat: &Q) -> Result<u64> {
        let i = self.segments.partition_point(|s| &s.beat <= beat);
        let s = &self.segments[i - 1];
        (&s.frame + (beat - &s.beat) * &s.step + Q::new(One::one(), 2.into()))
            .to_integer()
            .to_u64()
            .context("beat outside project")
    }
    /// The first bar line at or after a frame, for bars `ticks` long at
    /// 960 ticks per quarter note.
    pub(crate) fn bar_line(&self, frame: u64, ticks: u64) -> Result<u64> {
        let length = Q::new(ticks.into(), crate::playlist::PPQ.into());
        let mut bar = (self.beat_at(frame) / &length).floor();
        loop {
            let at = self.frame_at(&(&bar * &length))?;
            if at >= frame {
                return Ok(at);
            }
            bar += Q::one();
        }
    }
    fn pair<'a>(&self, score: &'a Value, value: &'a Value) -> Result<&'a Vec<Value>> {
        let v = if let Some(k) = value.as_str() {
            &score["regions"][k]
        } else {
            value
        };
        v.as_array()
            .filter(|p| p.len() == 2)
            .context("expected known region or [start,stop]")
    }
    pub fn span(&self, score: &Value, value: &Value) -> Result<[u64; 2]> {
        let pair = self.pair(score, value)?;
        let a = self.position(&pair[0])?;
        let b = self.position(&pair[1])?;
        ensure!(a < b && b <= self.frames, "span outside project or empty");
        Ok([a, b])
    }
    fn beat_at(&self, frame: u64) -> Q {
        let frame = Q::from_integer(frame.into());
        let s = &self.segments[self.segments.partition_point(|p| p.frame <= frame) - 1];
        &s.beat + (frame - &s.frame) / &s.step
    }
    /// Each tempo of the map from the frame where it starts, in BPM, with
    /// the quarter note it starts on, for a plugin that follows the song's
    /// tempo.
    pub fn tempo_changes(&self) -> Vec<(u64, f64, f64)> {
        let minute = Q::from_integer(BigInt::from(self.rate) * 60);
        self.segments
            .iter()
            .filter_map(|s| {
                let frame = (&s.frame + Q::new(One::one(), 2.into()))
                    .to_integer()
                    .to_u64()?;
                Some((frame, (&minute / &s.step).to_f64()?, s.beat.to_f64()?))
            })
            .collect()
    }
    /// Use the exact inverse tempo map, rounding only for drawing the playhead.
    pub fn display_beat(&self, frame: u64) -> Option<f64> {
        self.beat_at(frame).to_f64().filter(|v| v.is_finite())
    }
    pub fn retime(&self, score: &Value, old: &Value, frames: [u64; 2]) -> Result<Value> {
        let original = self.span(score, old)?;
        if original == frames {
            return Ok(old.clone());
        }
        let mut pair = self.pair(score, old)?.clone();
        for (i, f) in frames.into_iter().enumerate() {
            if f == original[i] {
                continue;
            }
            pair[i] = if pair[i].get("beat").is_some() {
                let beat = self.beat_at(f);
                json!({"beat":format!("{}/{}",beat.numer(),beat.denom())})
            } else {
                json!(f)
            };
        }
        let value = Value::Array(pair);
        self.span(score, &value)?;
        Ok(value)
    }
}
