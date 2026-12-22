//! Packed sample-accurate real-time event codec (24 bytes/event, 8-byte
//! aligned), and the host's transport and track records.
//!
//! Event layout (little-endian):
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

/// Bits of [`Transport::flags`]: which values the host gives, and what the
/// transport is doing.
pub mod transport_flags {
    /// `tempo` is valid.
    pub const HAS_TEMPO: u32 = 1 << 0;
    /// `ppq_pos` is valid.
    pub const HAS_BEATS_TIMELINE: u32 = 1 << 1;
    /// `seconds` is valid.
    pub const HAS_SECONDS_TIMELINE: u32 = 1 << 2;
    /// `time_sig_num` and `time_sig_den` are valid.
    pub const HAS_TIME_SIGNATURE: u32 = 1 << 3;
    /// `bar_start_ppq` and `bar_number` are valid.
    pub const HAS_BAR_POSITION: u32 = 1 << 4;
    /// The transport runs: the host plays the song or renders it.
    pub const IS_PLAYING: u32 = 1 << 5;
    /// The host records during this block.
    pub const IS_RECORDING: u32 = 1 << 6;
    /// The transport loops over the loop range.
    pub const IS_LOOP_ACTIVE: u32 = 1 << 7;
    /// The block lies in a pre-roll or count-in.
    pub const IS_WITHIN_PRE_ROLL: u32 = 1 << 8;
    /// The block renders offline (`RENDER_OFFLINE`).
    pub const IS_OFFLINE: u32 = 1 << 9;
    /// Every defined bit.
    pub const ALL: u32 = (1 << 10) - 1;
}

/// The host's transport at the first frame of a block, as
/// `pact_set_transport` receives it: a packed little-endian record of
/// [`TRANSPORT_SIZE`](crate::abi::TRANSPORT_SIZE) bytes. A field whose flag
/// is clear is zero.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Transport {
    /// [`transport_flags`] bits.
    pub flags: u32,
    /// Beats per bar, at least 1.
    pub time_sig_num: u32,
    /// The note value of a beat: 1, 2, 4, 8, 16 or 32.
    pub time_sig_den: u32,
    /// The bar containing the block's first frame. The bar starting at
    /// quarter note 0 is bar 0.
    pub bar_number: i32,
    /// Song position in samples at the host sample rate. It can be negative
    /// before the song's start and can jump. Always valid.
    pub sample_pos: i64,
    /// Tempo in quarter notes per minute.
    pub tempo: f64,
    /// Song position in quarter notes, `ppq_at(0)`.
    pub ppq_pos: f64,
    /// Start of the bar containing the block's first frame, in quarter notes.
    pub bar_start_ppq: f64,
    /// Song position in seconds.
    pub seconds: f64,
    /// The sample where the block's tempo took effect.
    pub tempo_start_sample: i64,
    /// The song position there, in quarter notes.
    pub tempo_start_ppq: f64,
    /// First sample of the loop range.
    pub loop_start_sample: i64,
    /// First sample after the loop range.
    pub loop_end_sample: i64,
    pub loop_start_ppq: f64,
    pub loop_end_ppq: f64,
    pub loop_start_seconds: f64,
    pub loop_end_seconds: f64,
}

impl Transport {
    /// Whether every bit of `flag` is set.
    pub fn has(&self, flag: u32) -> bool {
        self.flags & flag == flag
    }

    /// The position of frame `frame` of the block in quarter notes, in this
    /// exact order so that it is the same however blocks are split.
    pub fn ppq_at(&self, frame: u32, sample_rate: f64) -> f64 {
        let at = self.sample_pos + i64::from(frame) - self.tempo_start_sample;
        self.tempo_start_ppq + (at as f64) * (self.tempo / (60.0 * sample_rate))
    }

    pub fn encode(&self, dst: &mut [u8; crate::abi::TRANSPORT_SIZE]) {
        dst.fill(0);
        dst[0..4].copy_from_slice(&self.flags.to_le_bytes());
        dst[4..8].copy_from_slice(&self.time_sig_num.to_le_bytes());
        dst[8..12].copy_from_slice(&self.time_sig_den.to_le_bytes());
        dst[12..16].copy_from_slice(&self.bar_number.to_le_bytes());
        dst[16..24].copy_from_slice(&self.sample_pos.to_le_bytes());
        dst[24..32].copy_from_slice(&self.tempo.to_le_bytes());
        dst[32..40].copy_from_slice(&self.ppq_pos.to_le_bytes());
        dst[40..48].copy_from_slice(&self.bar_start_ppq.to_le_bytes());
        dst[48..56].copy_from_slice(&self.seconds.to_le_bytes());
        dst[56..64].copy_from_slice(&self.tempo_start_sample.to_le_bytes());
        dst[64..72].copy_from_slice(&self.tempo_start_ppq.to_le_bytes());
        dst[72..80].copy_from_slice(&self.loop_start_sample.to_le_bytes());
        dst[80..88].copy_from_slice(&self.loop_end_sample.to_le_bytes());
        dst[88..96].copy_from_slice(&self.loop_start_ppq.to_le_bytes());
        dst[96..104].copy_from_slice(&self.loop_end_ppq.to_le_bytes());
        dst[104..112].copy_from_slice(&self.loop_start_seconds.to_le_bytes());
        dst[112..120].copy_from_slice(&self.loop_end_seconds.to_le_bytes());
    }

    pub fn decode(src: &[u8; crate::abi::TRANSPORT_SIZE]) -> Self {
        let u32_at = |i: usize| u32::from_le_bytes(src[i..i + 4].try_into().unwrap());
        let i64_at = |i: usize| i64::from_le_bytes(src[i..i + 8].try_into().unwrap());
        let f64_at = |i: usize| f64::from_le_bytes(src[i..i + 8].try_into().unwrap());
        Self {
            flags: u32_at(0),
            time_sig_num: u32_at(4),
            time_sig_den: u32_at(8),
            bar_number: u32_at(12) as i32,
            sample_pos: i64_at(16),
            tempo: f64_at(24),
            ppq_pos: f64_at(32),
            bar_start_ppq: f64_at(40),
            seconds: f64_at(48),
            tempo_start_sample: i64_at(56),
            tempo_start_ppq: f64_at(64),
            loop_start_sample: i64_at(72),
            loop_end_sample: i64_at(80),
            loop_start_ppq: f64_at(88),
            loop_end_ppq: f64_at(96),
            loop_start_seconds: f64_at(104),
            loop_end_seconds: f64_at(112),
        }
    }
}

/// The kind of track a core is on.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    #[default]
    Unknown = 0,
    Audio = 1,
    Instrument = 2,
    /// A group or submix fed by tracks' outputs.
    Bus = 3,
    /// An auxiliary bus fed by sends.
    Return = 4,
    /// The main output.
    Master = 5,
}

/// Where a core sits on its track.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackLocation {
    #[default]
    Unknown = 0,
    /// The track's instrument: it makes the track's sound.
    Instrument = 1,
    /// An insert before the track's fader.
    PreFader = 2,
    /// An insert after the track's fader.
    PostFader = 3,
}

/// Bits of the track record's flags.
pub mod track_flags {
    pub const HAS_NAME: u32 = 1 << 0;
    pub const HAS_COLOR: u32 = 1 << 1;
    pub const HAS_CHANNELS: u32 = 1 << 2;
}

/// The track a core is on, as `pact_set_track_info` receives it: a packed
/// little-endian record of [`TRACK_INFO_SIZE`](crate::abi::TRACK_INFO_SIZE)
/// bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackInfo {
    pub kind: TrackKind,
    pub location: TrackLocation,
    /// UTF-8, cut to 256 bytes at a character boundary when encoded.
    pub name: Option<String>,
    /// sRGB red, green, blue and alpha.
    pub color: Option<[u8; 4]>,
    /// The track's audio channel count.
    pub channels: Option<u32>,
}

impl TrackInfo {
    /// The name as encoded: at most 256 bytes, cut at a character boundary.
    pub fn encoded_name(&self) -> Option<&str> {
        let name = self.name.as_deref()?;
        let mut end = name.len().min(crate::abi::MAX_TRACK_NAME_BYTES);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        Some(&name[..end])
    }

    pub fn encode(&self, dst: &mut [u8; crate::abi::TRACK_INFO_SIZE]) {
        dst.fill(0);
        let mut flags = 0;
        if self.name.is_some() {
            flags |= track_flags::HAS_NAME;
        }
        if self.color.is_some() {
            flags |= track_flags::HAS_COLOR;
        }
        if self.channels.is_some() {
            flags |= track_flags::HAS_CHANNELS;
        }
        dst[0..4].copy_from_slice(&flags.to_le_bytes());
        dst[4..8].copy_from_slice(&(self.kind as u32).to_le_bytes());
        dst[8..12].copy_from_slice(&(self.location as u32).to_le_bytes());
        dst[12..16].copy_from_slice(&self.color.unwrap_or_default());
        dst[16..20].copy_from_slice(&self.channels.unwrap_or(0).to_le_bytes());
        if let Some(name) = self.encoded_name() {
            dst[20..24].copy_from_slice(&(name.len() as u32).to_le_bytes());
            dst[24..24 + name.len()].copy_from_slice(name.as_bytes());
        }
    }

    pub fn decode(src: &[u8; crate::abi::TRACK_INFO_SIZE]) -> Option<Self> {
        let u32_at = |i: usize| u32::from_le_bytes(src[i..i + 4].try_into().unwrap());
        let flags = u32_at(0);
        let kind = match u32_at(4) {
            0 => TrackKind::Unknown,
            1 => TrackKind::Audio,
            2 => TrackKind::Instrument,
            3 => TrackKind::Bus,
            4 => TrackKind::Return,
            5 => TrackKind::Master,
            _ => return None,
        };
        let location = match u32_at(8) {
            0 => TrackLocation::Unknown,
            1 => TrackLocation::Instrument,
            2 => TrackLocation::PreFader,
            3 => TrackLocation::PostFader,
            _ => return None,
        };
        let name = if flags & track_flags::HAS_NAME != 0 {
            let len = u32_at(20) as usize;
            if len > crate::abi::MAX_TRACK_NAME_BYTES {
                return None;
            }
            Some(std::str::from_utf8(&src[24..24 + len]).ok()?.to_owned())
        } else {
            None
        };
        Some(Self {
            kind,
            location,
            name,
            color: (flags & track_flags::HAS_COLOR != 0).then(|| src[12..16].try_into().unwrap()),
            channels: (flags & track_flags::HAS_CHANNELS != 0).then(|| u32_at(16)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{TRACK_INFO_SIZE, TRANSPORT_SIZE};

    #[test]
    fn a_transport_record_reads_back_as_written() {
        let t = Transport {
            flags: transport_flags::ALL,
            time_sig_num: 7,
            time_sig_den: 8,
            bar_number: -2,
            sample_pos: -480,
            tempo: 97.5,
            ppq_pos: -1.25,
            bar_start_ppq: -3.5,
            seconds: -0.01,
            tempo_start_sample: -960,
            tempo_start_ppq: -2.0,
            loop_start_sample: 48_000,
            loop_end_sample: 96_000,
            loop_start_ppq: 2.0,
            loop_end_ppq: 4.0,
            loop_start_seconds: 1.0,
            loop_end_seconds: 2.0,
        };
        let mut bytes = [0xAA; TRANSPORT_SIZE];
        t.encode(&mut bytes);
        assert_eq!(Transport::decode(&bytes), t);
        assert_eq!(&bytes[120..], &[0; 8], "reserved bytes are zero");
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 0x3FF);
        assert_eq!(f64::from_le_bytes(bytes[24..32].try_into().unwrap()), 97.5);
        assert_eq!(Transport::default().flags, 0);
    }

    #[test]
    fn the_position_of_a_frame_follows_the_tempo_anchor() {
        let block = |start: i64| {
            let t = Transport {
                sample_pos: start,
                tempo: 150.0,
                tempo_start_sample: 1000,
                tempo_start_ppq: 3.0,
                ..Transport::default()
            };
            Transport {
                ppq_pos: t.ppq_at(0, 48_000.0),
                ..t
            }
        };
        // The same frame, from blocks split differently.
        assert_eq!(
            block(2000).ppq_at(64, 48_000.0),
            block(2064).ppq_at(0, 48_000.0)
        );
        assert_eq!(block(1000).ppq_pos, 3.0);
    }

    #[test]
    fn a_track_record_reads_back_and_cuts_a_long_name_at_a_character() {
        let info = TrackInfo {
            kind: TrackKind::Return,
            location: TrackLocation::PreFader,
            name: Some("Verb".into()),
            color: Some([0x33, 0x66, 0x99, 255]),
            channels: Some(2),
        };
        let mut bytes = [0xAA; TRACK_INFO_SIZE];
        info.encode(&mut bytes);
        assert_eq!(TrackInfo::decode(&bytes), Some(info));
        // 255 ASCII bytes, then a two-byte character across byte 256.
        let long = format!("{}\u{e9} tail", "a".repeat(255));
        let cut = TrackInfo {
            name: Some(long),
            ..TrackInfo::default()
        };
        cut.encode(&mut bytes);
        let back = TrackInfo::decode(&bytes).unwrap();
        assert_eq!(back.name.as_deref(), Some("a".repeat(255).as_str()));
        assert!(bytes[24 + 255..].iter().all(|&b| b == 0));
        assert_eq!(TrackInfo::default().encoded_name(), None);
        let mut empty = [0xAA; TRACK_INFO_SIZE];
        TrackInfo::default().encode(&mut empty);
        assert!(empty.iter().all(|&b| b == 0));
    }
}
