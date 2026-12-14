//! Synchronous control binding. The only entry point shared with Stop is
//! an immutable handle. Neither JSON nor host callbacks reach the sink.
use super::*;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Mutex};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    id: u64,
    bus: u64,
    start: u64,
    stop: u64,
    media: u64,
    #[serde(default = "normal_speed")]
    speed: f64,
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    fade_in: u64,
    #[serde(default)]
    fade_out: u64,
    #[serde(default = "unity")]
    level: Stereo,
}
fn normal_speed() -> f64 {
    1.
}
fn unity() -> Stereo {
    [1.; 2]
}
impl From<Clip> for Hit {
    fn from(c: Clip) -> Self {
        Self {
            id: c.id,
            bus: c.bus,
            start: c.start,
            stop: c.stop,
            offset: c.offset,
            fade_in: c.fade_in,
            fade_out: c.fade_out,
            level: c.level,
            source: Source::Varispeed {
                media: c.media,
                speed: c.speed,
            },
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Bus {
        id: u64,
        parent: Option<u64>,
        #[serde(default = "unity")]
        level: Stereo,
    },
    Level {
        id: u64,
        level: Stereo,
        #[serde(default)]
        ramp: u32,
    },
    Control {
        id: u64,
        name: String,
        value: f32,
        #[serde(default)]
        ramp: u32,
    },
    Delay {
        id: u64,
        taps: Vec<(usize, Stereo)>,
        end: u64,
        #[serde(default)]
        fade: u64,
    },
    Patch {
        id: u64,
        graph: Value,
        frames: u64,
    },
    Bypass(u64),
    Put(Clip),
    Remove(u64),
}
impl Operation {
    fn compile(self, rate: u32) -> Result<Edit> {
        Ok(match self {
            Self::Bus { id, parent, level } => Edit::Bus { id, parent, level },
            Self::Level { id, level, ramp } => Edit::Level { id, level, ramp },
            Self::Control {
                id,
                name,
                value,
                ramp,
            } => Edit::Control {
                id,
                name,
                value,
                ramp,
            },
            Self::Delay {
                id,
                taps,
                end,
                fade,
            } => Edit::Insert {
                id,
                effect: Box::new(Delay::new(taps, end, fade)?),
            },
            Self::Patch { id, graph, frames } => Edit::Insert {
                id,
                effect: Box::new(Patch::new(graph, rate, frames)?),
            },
            Self::Bypass(id) => Edit::Bypass { id },
            Self::Put(c) => Edit::Put(c.into()),
            Self::Remove(id) => Edit::Remove(id),
        })
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Wav {
        id: u64,
        path: PathBuf,
    },
    Pcm {
        id: u64,
        data: Vec<Stereo>,
    },
    Submit {
        base: u64,
        revision: u64,
        edits: Vec<Operation>,
    },
    Play {
        epoch: u64,
        visits: Vec<[u64; 2]>,
        repeat: bool,
        visit: usize,
        frame: Option<u64>,
    },
    Repeat {
        epoch: u64,
        repeat: bool,
    },
    Audition {
        epoch: u64,
        hit: Clip,
    },
    MediaDuration(u64),
    Pull(usize),
    Capture,
    Status,
    Timing,
}
struct Handle {
    rate: u32,
    stop: Stop,
    session: Mutex<Session>,
}
type Callback = extern "C" fn(u32, *const u8, usize) -> i32;
impl Handle {
    fn run(&self, request: Request, callback: Callback) -> Result<i32> {
        let mut s = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("session unavailable"))?;
        let audio = |data: Vec<Stereo>| callback(4, data.as_ptr().cast(), data.len() * 8);
        let mut reply = Value::Null;
        match request {
            Request::Wav { id, path } => reply = json!(s.wav(id, &path)?),
            Request::MediaDuration(id) => reply = json!(s.media_duration(id)?),
            Request::Pcm { id, data } => s.pcm(id, data)?,
            Request::Submit {
                base,
                revision,
                edits,
            } => {
                let commands = edits
                    .into_iter()
                    .map(|x| x.compile(self.rate))
                    .collect::<Result<_>>()?;
                s.submit(base, revision, commands)?;
            }
            Request::Play {
                epoch,
                visits,
                repeat,
                visit,
                frame,
            } => {
                let pos = frame.unwrap_or(visits.get(visit).context("invalid visit")?[0]);
                s.play_from(epoch, visits, repeat, visit, pos)?;
            }
            Request::Repeat { epoch, repeat } => s.set_repeat(epoch, repeat)?,
            Request::Audition { epoch, hit } => s.audition(epoch, hit.into())?,
            Request::Status => reply = json!(s.status()),
            Request::Timing => reply = json!(s.timing()),
            Request::Pull(n) => return Ok(audio(s.pull(n)?)),
            Request::Capture => return Ok(audio(s.capture())),
        }
        let bytes = serde_json::to_vec(&reply)?;
        Ok(callback(0, bytes.as_ptr(), bytes.len()))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    rate: u32,
    block: usize,
    output: Output,
    binary: Option<PathBuf>,
}

/// # Safety
/// ptr points to len readable bytes. Pass a null handle for construction
/// or a live handle for a command. Callback must copy before returning
/// and must never unwind or re-enter. Returns the live handle on success.
#[no_mangle]
pub unsafe extern "C" fn airlathe_session_v1(
    handle: *mut (),
    ptr: *const u8,
    len: usize,
    callback: Callback,
) -> *mut () {
    let result = std::panic::catch_unwind(|| -> Result<*mut ()> {
        ensure!(
            !ptr.is_null() && len <= isize::MAX as usize,
            "invalid request buffer"
        );
        let raw = unsafe { std::slice::from_raw_parts(ptr, len) };
        if handle.is_null() {
            let Open {
                rate,
                block,
                output,
                binary,
            } = serde_json::from_slice(raw)?;
            let stop = Stop::default();
            let session = Mutex::new(Session::open(rate, block, output, stop.clone(), binary)?);
            Ok(Box::into_raw(Box::new(Handle {
                rate,
                stop,
                session,
            }))
            .cast())
        } else {
            let h = unsafe { &*handle.cast::<Handle>() };
            ensure!(
                h.run(serde_json::from_slice(raw)?, callback)? == 0,
                "session callback failed"
            );
            Ok(handle)
        }
    })
    .unwrap_or_else(|_| Err(anyhow::anyhow!("native session panic")));
    result.unwrap_or_else(|e| {
        let message = format!("{e:#}");
        callback(1, message.as_ptr(), message.len());
        std::ptr::null_mut()
    })
}

/// # Safety
/// Handle must remain live until return. May run concurrently with submit.
#[no_mangle]
pub unsafe extern "C" fn airlathe_epoch_v1(handle: *mut (), stop: bool) -> u64 {
    let h = unsafe { &*handle.cast::<Handle>() };
    if stop {
        h.stop.stop()
    } else {
        h.stop.epoch()
    }
}

/// # Safety
/// Pass a live handle once, with no concurrent calls.
#[no_mangle]
pub unsafe extern "C" fn airlathe_close_v1(handle: *mut ()) {
    drop(unsafe { Box::from_raw(handle.cast::<Handle>()) });
}
