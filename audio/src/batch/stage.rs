//! Source and executable are a single immutable Stage. Authorization occurs
//! before opening the job, independently of any fields in the project.
use super::*;
use crate::processor::{Event, Kind, Processor, Program, Stage};
use audio::Signal;

pub(super) fn check(node: &Value, frames: usize) -> Result<Stage> {
    let s: Stage = serde_json::from_value(node["stage"].clone())?;
    let ports = fields(&node["inputs"]);
    ensure!(
        match s.spec.kind {
            Kind::Instrument => ports.is_empty(),
            Kind::Effect => ports.len() == 1 && ports.contains_key("audio"),
        },
        "instruments take no inputs and effects require inputs.audio"
    );
    s.spec.validate_events(&s.events)?;
    ensure!(
        s.events.last().is_none_or(|e| e.frame < frames as u64),
        "processor event outside project"
    );
    Program::verify_archive(&s.spec, &s.artifact)?;
    Ok(s)
}

pub(super) struct Runner {
    dsp: Processor,
    events: Vec<Event>,
}
impl Runner {
    pub fn new(n: &Value, rate: usize, frames: usize) -> Result<Self> {
        let stage = check(n, frames)?;
        let program = Program::restore(&stage.spec, &stage.artifact)?;
        Ok(Self {
            dsp: program.instantiate(rate.try_into()?)?,
            events: stage.events,
        })
    }
    pub fn process(
        &mut self,
        start: usize,
        frames: usize,
        input: Option<&Signal>,
    ) -> Result<Signal> {
        ensure!(
            input.is_none_or(|s| matches!(s.channels, 1 | 2) && s.frames == frames),
            "expected mono or stereo input"
        );
        let mut out = Signal::new(2, frames)?;
        let mut buf = [[0f32; 2]; 512];
        for offset in (0..frames).step_by(buf.len()) {
            let block = &mut buf[..512.min(frames - offset)];
            for (i, pair) in block.iter_mut().enumerate() {
                *pair = input.map_or([0.; 2], |s| {
                    [s.row(0)[offset + i], s.row(s.channels - 1)[offset + i]]
                });
            }
            let first = (start + offset) as u64;
            let a = self.events.partition_point(|e| e.frame < first);
            let b = self
                .events
                .partition_point(|e| e.frame < first + block.len() as u64);
            self.dsp.process(first, block, &self.events[a..b])?;
            for (i, pair) in block.iter().enumerate() {
                out.row_mut(0)[offset + i] = pair[0];
                out.row_mut(1)[offset + i] = pair[1];
            }
        }
        Ok(out)
    }
}
