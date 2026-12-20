//! Packed sample-accurate real-time event codec (24 bytes/event, 8-byte aligned).
//!
//! Layout (little-endian):
//! - `0..4`:   `frame: u32` (sample offset inside current block)
//! - `4..8`:   `kind: u32`  (`EventKind as u32`)
//! - `8..12`:  `a: u32`     (packed channel/key/cc/expr or `param_id`)
//! - `12..16`: `b: i32`     (`note_id` or 0)
//! - `16..24`: `value: f64` (velocity / param value / normalized CC / pitch bend / expression)
use serde::{Deserialize, Serialize};

pub const EVENT_SIZE: usize = 24;

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    NoteOn = 1,
    NoteOff = 2,
    NoteChoke = 3,
    ParamChange = 4,
    MidiCc = 5,
    PitchBend = 6,
    NoteExpression = 7,
}

#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteExpression {
    Volume = 0,
    Pan = 1,
    TuningSemitones = 2,
    Vibrato = 3,
    Brightness = 4,
    Pressure = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Event {
    NoteOn {
        frame: u32,
        channel: u8,
        key: u8,
        note_id: i32,
        velocity: f64,
    },
    NoteOff {
        frame: u32,
        channel: u8,
        key: u8,
        note_id: i32,
        velocity: f64,
    },
    NoteChoke {
        frame: u32,
        channel: u8,
        key: u8,
        note_id: i32,
    },
    ParamChange {
        frame: u32,
        id: u32,
        value: f64,
    },
    MidiCc {
        frame: u32,
        channel: u8,
        cc: u8,
        value: f64,
    },
    PitchBend {
        frame: u32,
        channel: u8,
        /// Normalized pitch bend in `-1.0..=1.0`.
        value: f64,
    },
    NoteExpression {
        frame: u32,
        channel: u8,
        expression: NoteExpression,
        note_id: i32,
        value: f64,
    },
}

impl Event {
    pub fn frame(&self) -> u32 {
        match *self {
            Self::NoteOn { frame, .. }
            | Self::NoteOff { frame, .. }
            | Self::NoteChoke { frame, .. }
            | Self::ParamChange { frame, .. }
            | Self::MidiCc { frame, .. }
            | Self::PitchBend { frame, .. }
            | Self::NoteExpression { frame, .. } => frame,
        }
    }

    pub fn encode(&self, dst: &mut [u8; EVENT_SIZE]) {
        let (frame, kind, a, b, value) = match *self {
            Self::NoteOn {
                frame,
                channel,
                key,
                note_id,
                velocity,
            } => (
                frame,
                EventKind::NoteOn as u32,
                (u32::from(channel) << 16) | u32::from(key),
                note_id,
                velocity,
            ),
            Self::NoteOff {
                frame,
                channel,
                key,
                note_id,
                velocity,
            } => (
                frame,
                EventKind::NoteOff as u32,
                (u32::from(channel) << 16) | u32::from(key),
                note_id,
                velocity,
            ),
            Self::NoteChoke {
                frame,
                channel,
                key,
                note_id,
            } => (
                frame,
                EventKind::NoteChoke as u32,
                (u32::from(channel) << 16) | u32::from(key),
                note_id,
                0.0,
            ),
            Self::ParamChange { frame, id, value } => {
                (frame, EventKind::ParamChange as u32, id, 0, value)
            }
            Self::MidiCc {
                frame,
                channel,
                cc,
                value,
            } => (
                frame,
                EventKind::MidiCc as u32,
                (u32::from(channel) << 16) | u32::from(cc),
                0,
                value,
            ),
            Self::PitchBend {
                frame,
                channel,
                value,
            } => (
                frame,
                EventKind::PitchBend as u32,
                u32::from(channel),
                0,
                value,
            ),
            Self::NoteExpression {
                frame,
                channel,
                expression,
                note_id,
                value,
            } => (
                frame,
                EventKind::NoteExpression as u32,
                (u32::from(channel) << 16) | u32::from(expression as u16),
                note_id,
                value,
            ),
        };
        dst[0..4].copy_from_slice(&frame.to_le_bytes());
        dst[4..8].copy_from_slice(&kind.to_le_bytes());
        dst[8..12].copy_from_slice(&a.to_le_bytes());
        dst[12..16].copy_from_slice(&b.to_le_bytes());
        dst[16..24].copy_from_slice(&value.to_le_bytes());
    }

    pub fn decode(src: &[u8; EVENT_SIZE]) -> Option<Self> {
        let frame = u32::from_le_bytes(src[0..4].try_into().ok()?);
        let kind = u32::from_le_bytes(src[4..8].try_into().ok()?);
        let a = u32::from_le_bytes(src[8..12].try_into().ok()?);
        let b = i32::from_le_bytes(src[12..16].try_into().ok()?);
        let value = f64::from_le_bytes(src[16..24].try_into().ok()?);
        match kind {
            1 => Some(Self::NoteOn {
                frame,
                channel: ((a >> 16) & 0xFF) as u8,
                key: (a & 0xFF) as u8,
                note_id: b,
                velocity: value,
            }),
            2 => Some(Self::NoteOff {
                frame,
                channel: ((a >> 16) & 0xFF) as u8,
                key: (a & 0xFF) as u8,
                note_id: b,
                velocity: value,
            }),
            3 => Some(Self::NoteChoke {
                frame,
                channel: ((a >> 16) & 0xFF) as u8,
                key: (a & 0xFF) as u8,
                note_id: b,
            }),
            4 => Some(Self::ParamChange {
                frame,
                id: a,
                value,
            }),
            5 => Some(Self::MidiCc {
                frame,
                channel: ((a >> 16) & 0xFF) as u8,
                cc: (a & 0xFF) as u8,
                value,
            }),
            6 => Some(Self::PitchBend {
                frame,
                channel: (a & 0xFF) as u8,
                value,
            }),
            7 => {
                let expression = match (a & 0xFFFF) as u16 {
                    0 => NoteExpression::Volume,
                    1 => NoteExpression::Pan,
                    2 => NoteExpression::TuningSemitones,
                    3 => NoteExpression::Vibrato,
                    4 => NoteExpression::Brightness,
                    5 => NoteExpression::Pressure,
                    _ => return None,
                };
                Some(Self::NoteExpression {
                    frame,
                    channel: ((a >> 16) & 0xFF) as u8,
                    expression,
                    note_id: b,
                    value,
                })
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transport {
    pub playing: bool,
    pub sample_pos: i64,
    pub tempo: f64,
    pub ppq_pos: f64,
    pub bar_start_ppq: f64,
    pub time_sig_num: u32,
    pub time_sig_den: u32,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: false,
            sample_pos: 0,
            tempo: 120.0,
            ppq_pos: 0.0,
            bar_start_ppq: 0.0,
            time_sig_num: 4,
            time_sig_den: 4,
        }
    }
}
