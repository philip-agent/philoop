use super::{Health, CAUSES, UNNAMED};
use cpal::{ErrorKind, FromSample, Sample};
use philoop_engine::{
    session::bridge::Receiver,
    transport::{Input, Output},
};
use std::sync::atomic::Ordering;

impl Health {
    pub(super) fn report(&self, err: &cpal::Error) {
        match err.kind() {
            ErrorKind::RealtimeDenied => self.realtime_denied.store(true, Ordering::Release),
            ErrorKind::Xrun => {
                self.xruns.fetch_add(1, Ordering::Relaxed);
            }
            kind => {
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
}

pub(crate) enum Playback {
    Live(Box<Output>),
    Session(Receiver),
}

pub(super) fn playback(mut sink: Playback) -> impl FnMut(&mut [f32], bool) {
    move |data, starts| match &mut sink {
        Playback::Live(output) => Output::process(output, data, starts),
        Playback::Session(receiver) => Receiver::consume(receiver, data, starts),
    }
}

pub(super) fn capture(mut input: Input) -> impl FnMut(&[f32]) {
    move |data| Input::process(&mut input, data)
}

pub(super) fn pcm_input<T: Sample>(
    mut scratch: Vec<f32>,
    mut receive: impl FnMut(&[f32]),
) -> impl FnMut(&[T], &cpal::InputCallbackInfo)
where
    f32: FromSample<T>,
{
    move |data, _| {
        for part in data.chunks(scratch.len()) {
            for (dst, &src) in scratch.iter_mut().zip(part) {
                *dst = f32::from_sample(src);
            }
            receive(&scratch[..part.len()]);
        }
    }
}

pub(super) fn pcm_output<T: Sample + FromSample<f32>>(
    mut scratch: Vec<f32>,
    mut fill: impl FnMut(&mut [f32], bool),
) -> impl FnMut(&mut [T], &cpal::OutputCallbackInfo) {
    move |data, _| {
        for (index, part) in data.chunks_mut(scratch.len()).enumerate() {
            let samples = &mut scratch[..part.len()];
            samples.fill(0.0);
            fill(samples, index == 0);
            for (dst, &src) in part.iter_mut().zip(samples.iter()) {
                // EXTERNAL: Integer PCM uses [-1, 1). In particular, +1 would overflow I24.
                *dst = T::from_sample(src.clamp(-1.0, 1.0 - f32::EPSILON / 2.0));
            }
        }
    }
}
