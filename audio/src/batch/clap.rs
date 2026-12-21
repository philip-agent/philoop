//! Offline Batch & live-monitor adapter over `crate::plugin::clap::ClapPlugin`.
use super::{audio::Signal, plugin::Change};
use crate::plugin::{clap::ClapPlugin, PluginEvent, PluginInstance, ProcessMode};
use anyhow::{ensure, Result};
use std::path::Path;

const BLOCK: usize = 512;

pub(super) struct Stream {
    plugin: ClapPlugin,
    in_channels: usize,
    out_channels: usize,
    frames: usize,
    rate: usize,
    events: Vec<PluginEvent>,
    cursor: usize,
    clock: usize,
    time: crate::pact::Tempo,
}

impl Stream {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(
        path: &Path,
        index: u32,
        in_channels: usize,
        frames: usize,
        rate: usize,
        changes: Vec<Change>,
        extra_events: Vec<PluginEvent>,
        state: Option<&[u8]>,
        time: crate::pact::Tempo,
    ) -> Result<Self> {
        ensure!(frames > 0 && rate > 0, "invalid CLAP dimensions");
        let mut plugin = ClapPlugin::open(path, index)?;
        if let Some(bytes) = state {
            plugin.load_state(bytes)?;
        }
        let desc = plugin.descriptor().clone();
        if in_channels > 0 {
            let main_in = desc.input_ports.first().map_or(0, |p| p.channels as usize);
            let total_in = desc.inputs as usize;
            ensure!(
                in_channels == total_in
                    || (desc.input_ports.first().is_some_and(|p| p.main) && in_channels == main_in),
                "incompatible CLAP input layout (got {in_channels} channels)"
            );
        }
        let main_out = desc.output_ports.first().map_or(0, |p| p.channels as usize);
        let total_out = desc.outputs as usize;
        let out_channels = if in_channels > 0 && in_channels == total_out {
            total_out
        } else if main_out > 0 {
            main_out
        } else {
            total_out
        };
        ensure!(out_channels > 0, "missing CLAP audio output ports");

        // Validate parameter changes upfront before activating.
        let mut events: Vec<PluginEvent> = Vec::with_capacity(changes.len() + extra_events.len());
        for (at, id, value) in changes {
            ensure!(at < frames, "CLAP parameter event frame {at} out of range");
            events.push(PluginEvent::ParamChange {
                frame: at as u32,
                id,
                value,
            });
        }
        for ev in extra_events {
            ensure!(
                (ev.frame() as usize) < frames,
                "CLAP event frame {} out of range",
                ev.frame()
            );
            events.push(ev);
        }
        events.sort_by_key(PluginEvent::frame);

        plugin.activate(rate as f64, BLOCK, ProcessMode::Offline)?;
        Ok(Self {
            plugin,
            in_channels,
            out_channels,
            frames,
            rate,
            events,
            cursor: 0,
            clock: 0,
            time,
        })
    }

    pub(super) fn process(&mut self, input: &Signal) -> Result<Signal> {
        ensure!(
            input.channels == self.in_channels && input.frames <= self.frames - self.clock,
            "invalid CLAP input dimensions"
        );
        self.process_frames(Some(input), input.frames)
    }

    pub(super) fn process_frames(
        &mut self,
        input: Option<&Signal>,
        frames: usize,
    ) -> Result<Signal> {
        ensure!(frames <= self.frames - self.clock, "CLAP frame overflow");
        let mut output = Signal::new(self.out_channels, frames)?;
        let mut block_events = Vec::new();
        let mut a = 0;
        while a < frames {
            let (transport, len) = super::plugin::native_block(
                &self.time,
                self.clock,
                self.rate,
                (frames - a).min(BLOCK),
            );
            let end = self.clock + len;
            block_events.clear();
            while let Some(&ev) = self.events.get(self.cursor) {
                if (ev.frame() as usize) >= end {
                    break;
                }
                let rel = ev.frame() - self.clock as u32;
                let shifted = match ev {
                    PluginEvent::NoteOn {
                        channel,
                        key,
                        velocity,
                        note_id,
                        ..
                    } => PluginEvent::NoteOn {
                        frame: rel,
                        channel,
                        key,
                        velocity,
                        note_id,
                    },
                    PluginEvent::NoteOff {
                        channel,
                        key,
                        velocity,
                        note_id,
                        ..
                    } => PluginEvent::NoteOff {
                        frame: rel,
                        channel,
                        key,
                        velocity,
                        note_id,
                    },
                    PluginEvent::NoteChoke {
                        channel,
                        key,
                        note_id,
                        ..
                    } => PluginEvent::NoteChoke {
                        frame: rel,
                        channel,
                        key,
                        note_id,
                    },
                    PluginEvent::MidiCc {
                        channel, cc, value, ..
                    } => PluginEvent::MidiCc {
                        frame: rel,
                        channel,
                        cc,
                        value,
                    },
                    PluginEvent::PitchBend { channel, value, .. } => PluginEvent::PitchBend {
                        frame: rel,
                        channel,
                        value,
                    },
                    PluginEvent::ParamChange { id, value, .. } => PluginEvent::ParamChange {
                        frame: rel,
                        id,
                        value,
                    },
                };
                block_events.push(shifted);
                self.cursor += 1;
            }
            let in_slices: Vec<&[f32]> = match input {
                Some(sig) => (0..sig.channels).map(|c| &sig.row(c)[a..a + len]).collect(),
                None => Vec::new(),
            };
            let mut out_vecs: Vec<Vec<f32>> =
                (0..self.out_channels).map(|_| vec![0.0; len]).collect();
            let mut out_slices: Vec<&mut [f32]> =
                out_vecs.iter_mut().map(Vec::as_mut_slice).collect();
            self.plugin
                .process(&in_slices, &mut out_slices, len, &block_events, &transport)?;
            ensure!(
                !self.plugin.restart_requested(),
                "dynamic CLAP restart requested"
            );
            self.clock = end;
            for (c, ch_out) in out_vecs.iter().enumerate() {
                output.row_mut(c)[a..a + len].copy_from_slice(ch_out);
            }
            a += len;
        }
        Ok(output)
    }

    pub(super) fn save(mut self) -> Result<Option<Vec<u8>>> {
        self.plugin.deactivate();
        self.plugin.save_state()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    path: &Path,
    index: u32,
    input: Option<&Signal>,
    frames: usize,
    rate: usize,
    changes: Vec<Change>,
    events: Vec<PluginEvent>,
    state: Option<&[u8]>,
    time: crate::pact::Tempo,
) -> Result<(Signal, Option<Vec<u8>>)> {
    let in_channels = input.map_or(0, |s| s.channels);
    let mut stream = Stream::open(
        path,
        index,
        in_channels,
        frames,
        rate,
        changes,
        events,
        state,
        time,
    )?;
    let output = stream.process_frames(input, frames)?;
    Ok((output, stream.save()?))
}
