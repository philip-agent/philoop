//! The time signature groups quarter-note beats into bars for display and
//! new material, and a PACT plugin hears it as its time signature. Tempo and
//! events never depend on it.
use crate::playlist::PPQ;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// `score.meter` as `[beats, unit]`. An omitted meter is 4/4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "[u64; 2]", into = "[u64; 2]")]
pub struct Meter {
    beats: u64,
    unit: u64,
}

impl Default for Meter {
    fn default() -> Self {
        Self { beats: 4, unit: 4 }
    }
}

impl TryFrom<[u64; 2]> for Meter {
    type Error = anyhow::Error;
    fn try_from([beats, unit]: [u64; 2]) -> Result<Self> {
        // Every bar and pulse then spans whole sixteenth steps.
        ensure!(
            (1..=16).contains(&beats) && matches!(unit, 1 | 2 | 4 | 8 | 16),
            "Use a meter of 1 to 16 beats over a unit of 1, 2, 4, 8 or 16"
        );
        Ok(Self { beats, unit })
    }
}

impl From<Meter> for [u64; 2] {
    fn from(m: Meter) -> Self {
        [m.beats, m.unit]
    }
}

impl fmt::Display for Meter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}/{}", self.beats, self.unit)
    }
}

impl Meter {
    pub fn read(score: &Value) -> Result<Self> {
        score.get("meter").map_or(Ok(Self::default()), |v| {
            Self::deserialize(v).context("Expected meter [beats, unit]")
        })
    }
    /// Ticks in one bar.
    pub fn bar(&self) -> u64 {
        self.beats * 4 * PPQ / self.unit
    }
    /// Ticks in one counted pulse. 6/8, 9/8 and 12/8 count dotted beats.
    pub fn pulse(&self) -> u64 {
        let unit = 4 * PPQ / self.unit;
        if self.unit >= 8 && self.beats >= 6 && self.beats.is_multiple_of(3) {
            3 * unit
        } else {
            unit
        }
    }
}
