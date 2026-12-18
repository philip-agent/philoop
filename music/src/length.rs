//! A song ends on the first bar line of its meter after the last thing in
//! it: a note, sampler hit, clip, placement, section, marker or automation
//! point.
//! Releases and echoes are not part of the song. Playback keeps sounding
//! after the end, and Export renders them until they fade out.
use crate::{
    arrange::rows,
    playlist::{beat, generated, Playlist},
    time::Clock,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

/// The longest song, in seconds.
pub const MAX_SECONDS: u64 = 24 * 3600;
/// Like "Leave remainder" in FL Studio and "Include Audio Tail" in Logic,
/// Export keeps rendering after the end until the sound stays below this
/// level, -90 dBFS, for `QUIET_SECONDS`. Two seconds covers the gaps
/// between echoes of a slow delay.
pub const SILENCE: f32 = 3.162_277_7e-5;
pub const QUIET_SECONDS: u64 = 2;
/// A tail that never fades, such as a drone or a noisy effect, stops after
/// this many seconds.
pub const MAX_TAIL_SECONDS: u64 = 30;

/// What a whole-song export does with the sound after the end, like the
/// remainder choice in FL Studio's export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tail {
    /// Keep rendering until the sound fades out ("Leave remainder").
    #[default]
    Keep,
    /// Stop exactly at the end ("Cut remainder").
    Cut,
    /// Add the sound after the end onto the start, so the file loops
    /// seamlessly ("Wrap remainder").
    Wrap,
}
impl Tail {
    pub const ALL: [Self; 3] = [Self::Keep, Self::Cut, Self::Wrap];
    pub fn name(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Cut => "cut",
            Self::Wrap => "wrap",
        }
    }
    /// Keep when the request doesn't choose.
    pub fn parse(v: Option<&Value>) -> Result<Self> {
        let Some(v) = v else {
            return Ok(Self::Keep);
        };
        Self::ALL
            .into_iter()
            .find(|t| v.as_str() == Some(t.name()))
            .context("Choose tail keep, cut or wrap")
    }
}

/// The last frame playback and rendering can reach: the longest song and
/// its longest tail.
pub fn horizon(rate: u32) -> u64 {
    (MAX_SECONDS + MAX_TAIL_SECONDS) * u64::from(rate)
}

/// The frame where the song ends. `floor` keeps an audible original
/// project whole.
pub fn end(score: &Value, rate: u32, floor: u64) -> Result<u64> {
    let clock = Clock::new(rate, u64::MAX, score)?;
    let mut last = floor.max(1);
    let mut reach = |end: u64| last = last.max(end);
    for kind in ["notes", "clips"] {
        for (key, row) in rows(score, kind)? {
            if !generated(key) {
                reach(clock.span(score, &row["span"])?[1]);
            }
        }
    }
    for (_, region) in rows(score, "regions")? {
        reach(clock.span(score, region)?[1]);
    }
    // A control reaches each automation point on the last frame of its ramp.
    for kind in ["instruments", "effects"] {
        for (_, node) in rows(score, kind)? {
            for (_, control) in node["graph"]["nodes"].as_object().into_iter().flatten() {
                for event in control["events"].as_array().into_iter().flatten() {
                    if let Some(at) = event["frame"].as_u64() {
                        let ramp = event["ramp"].as_u64().unwrap_or(0).max(1);
                        reach(at.saturating_add(ramp));
                    }
                }
            }
        }
    }
    if score.get("playlist").is_some() {
        let list = Playlist::read(score)?;
        let at = |tick: u64| clock.position(&json!({"beat":beat(tick)}));
        for (key, place) in &list.placements {
            let p = list
                .patterns
                .get(&place.pattern)
                .with_context(|| format!("Unknown pattern in placement {key}"))?;
            let tick = |delta: u64| {
                place
                    .tick
                    .checked_add(delta)
                    .context("Pattern position overflow")
            };
            reach(at(tick(p.length)?)?);
            // A sampler hit plays its whole sample. A note ends at its release.
            // Every sampler and instrument on the clip's track plays it.
            let instruments = score["tracks"][&p.track]["instruments"]
                .as_array()
                .is_some_and(|voices| !voices.is_empty());
            for n in p.events.values() {
                let start = at(tick(n.tick)?)?;
                let pads: Vec<u64> = list
                    .samplers
                    .values()
                    .filter(|s| s.track == p.track)
                    .filter_map(|s| s.pads.get(&n.pitch))
                    .map(|pad| pad.frames)
                    .collect();
                for frames in &pads {
                    reach(start.saturating_add(*frames));
                }
                if pads.is_empty() || instruments {
                    reach(at(tick(n.tick)?
                        .checked_add(n.duration)
                        .context("Pattern position overflow")?)?);
                }
            }
        }
        for &marker in list.markers.values() {
            reach(marker);
        }
        // A rendered track parks its live clips until Restore live.
        for render in list.renders.values() {
            for clip in render.clips.values() {
                reach(clock.span(score, &clip["span"])?[1]);
            }
        }
    }
    // Like FL Studio, bars follow the time signature.
    let end = clock.bar_line(last, crate::Meter::read(score)?.bar())?;
    ensure!(
        end <= MAX_SECONDS * u64::from(rate),
        "The song would be longer than {} hours",
        MAX_SECONDS / 3600
    );
    Ok(end)
}

/// The original project under a song: its output, which becomes the
/// backing, and its own length. From the first arrangement on, the
/// project's frames follow the score, so the arrangement keeps that length
/// as `backing_frames`.
pub(crate) fn backing(project: &Value) -> Result<(&str, u64)> {
    let arrangement = &project["metadata"]["arrangement"];
    let (id, frames) = if arrangement.is_null() {
        (&project["output"], &project["frames"])
    } else {
        ensure!(
            arrangement.get("backing_frames").is_some(),
            "This song comes from an earlier build. Now a song keeps the length of the \
             project it was built on. Open the song in an earlier build or start a new one."
        );
        (&arrangement["backing"], &arrangement["backing_frames"])
    };
    Ok((
        id.as_str().context("backing")?,
        frames
            .as_u64()
            .filter(|&frames| frames > 0)
            .context("backing frames")?,
    ))
}

/// A new song starts from silence and can shrink to one bar. A song made
/// on top of an original project that makes sound keeps at least its length.
pub(crate) fn floor(project: &Value) -> Result<u64> {
    let (id, frames) = backing(project)?;
    let node = &project["nodes"][id];
    let silent = node["op"] == "patch"
        && node["graph"]["nodes"].as_object().is_some_and(|nodes| {
            nodes.values().all(|n| {
                n["op"] == "control" && n["value"].as_f64() == Some(0.) && n.get("events").is_none()
            })
        });
    Ok(if silent { 1 } else { frames })
}
