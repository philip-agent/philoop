//! Continuous listening across structural changes, including tempo and routing.
//! One pending replacement. Bounded streams can return a partial block on demand.
mod stream;
use super::{connect, listen, read, store, Registry};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{
        mpsc::{self, Sender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

struct Window {
    token: String,
    audio: Vec<[f32; 2]>,
    stream: Option<stream::Stream>,
    seconds: f64,
}
impl Window {
    fn sample(&mut self, position: usize, wait: bool) -> Result<Option<[f32; 2]>> {
        if let Some(stream) = self.stream.as_mut() {
            stream.sample(position, wait)
        } else {
            Ok(Some(self.audio[position]))
        }
    }
}
enum Update {
    Preparing,
    Ready(Window),
    Failed(String),
}
enum Request {
    Retry,
    Close,
}

fn head(path: &Path) -> Result<String> {
    let (id, seq) = store::head(&connect(path, false)?)?;
    Ok(format!("{id}.{seq}"))
}
fn prepare(
    path: &Path,
    v: &Value,
    [start, end]: [u64; 2],
    registry: Registry,
    bounded: Option<usize>,
) -> Result<Window> {
    let now = Instant::now();
    let mut audio = vec![];
    let stream = if let Some(size) = bounded {
        Some(stream::Stream::open(path, v, [start, end], registry, size)?)
    } else {
        listen(path, v, registry, end, |at, block| {
            audio.extend_from_slice(
                &block[start.saturating_sub(at).min(block.len() as u64) as usize..],
            );
            Ok(())
        })?;
        None
    };
    Ok(Window {
        token: v["token"].as_str().context("token")?.into(),
        audio,
        stream,
        seconds: now.elapsed().as_secs_f64(),
    })
}

/// A fixed project interval. Looping wraps the cursor, never the emitted clock.
pub struct Playback {
    start: u64,
    frames: usize,
    bounded: Option<usize>,
    misses: u64,
    position: usize,
    clock: u64,
    quantum: u64,
    fade: usize,
    previous: Option<(Window, usize)>,
    active: Window,
    queued: Option<Window>,
    updates: Arc<Mutex<Option<Update>>>,
    requests: Sender<Request>,
    error: Option<String>,
    playing: bool,
    repeat: bool,
    events: std::collections::VecDeque<Value>,
}

impl Playback {
    pub fn open(
        path: &Path,
        expected: &str,
        range: [u64; 2],
        quantum: u64,
        fade: usize,
        registry: Registry,
    ) -> Result<Self> {
        Self::start(path, expected, range, quantum, fade, registry, None)
    }
    /// Prepare only the first block, then pull sequential blocks from a
    /// persistent manual engine. Seeks warm the state of the requested frame.
    pub fn open_bounded(
        path: &Path,
        expected: &str,
        range: [u64; 2],
        quantum: u64,
        fade: usize,
        registry: Registry,
        block: usize,
    ) -> Result<Self> {
        Self::start(path, expected, range, quantum, fade, registry, Some(block))
    }
    fn start(
        path: &Path,
        expected: &str,
        range: [u64; 2],
        quantum: u64,
        fade: usize,
        registry: Registry,
        bounded: Option<usize>,
    ) -> Result<Self> {
        let path = path.canonicalize()?;
        let (v, _) = read(&path, 0)?;
        ensure!(v["token"] == expected, "stale workspace token");
        ensure!(
            range[0] < range[1] && quantum > 0 && fade != 1,
            "invalid playback bounds or fade"
        );
        let frames = usize::try_from(range[1] - range[0])?;
        let active = prepare(&path, &v, range, registry.clone(), bounded)?;
        let updates = Arc::new(Mutex::new(None));
        let tx = updates.clone();
        let (requests, rx) = mpsc::channel();
        let mut seen = active.token.clone();
        let identity = seen.split_once('.').context("token")?.0.to_owned();
        let rate = v["rate"].clone();
        std::thread::Builder::new()
            .name("philoop-follow".into())
            .spawn(move || {
                let mut last_error = None;
                loop {
                    match rx.recv_timeout(Duration::from_millis(25)) {
                        Ok(Request::Close) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Ok(Request::Retry) => {
                            seen.clear();
                            last_error = None;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    let result = (|| -> Result<Option<Window>> {
                        let token = head(&path)?;
                        if seen == token {
                            return Ok(None);
                        }
                        ensure!(
                            token.split_once('.').is_some_and(|x| x.0 == identity),
                            "workspace replaced"
                        );
                        // Invalidate queued audio as soon as the newer head is observed.
                        *tx.lock().unwrap() = Some(Update::Preparing);
                        seen.clone_from(&token);
                        last_error = None;
                        let (v, _) = read(&path, 0)?;
                        ensure!(
                            v["rate"] == rate && v["token"] == token,
                            "workspace changed during preparation"
                        );
                        let window = prepare(&path, &v, range, registry.clone(), bounded)?;
                        if head(&path)? != token {
                            return Ok(None);
                        }
                        Ok(Some(window))
                    })();
                    let update = match result {
                        Ok(None) => continue,
                        Ok(Some(w)) => {
                            last_error = None;
                            Update::Ready(w)
                        }
                        Err(e) => {
                            let msg = format!("{e:#}");
                            if last_error.as_ref() == Some(&msg) {
                                continue;
                            }
                            last_error = Some(msg.clone());
                            Update::Failed(msg)
                        }
                    };
                    *tx.lock().unwrap() = Some(update);
                }
            })?;
        Ok(Self {
            start: range[0],
            frames,
            bounded,
            misses: 0,
            position: 0,
            clock: 0,
            quantum,
            fade,
            previous: None,
            active,
            queued: None,
            updates,
            requests,
            error: None,
            playing: false,
            repeat: false,
            events: Default::default(),
        })
    }
    fn event(&mut self, event: Value) {
        if self.events.len() == 256 {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
    fn poll(&mut self) {
        let next = self
            .updates
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(update) = next {
            match update {
                Update::Preparing => {
                    self.queued = None;
                }
                Update::Ready(w) => {
                    self.event(json!({"kind":"prepared","token":w.token,"seconds":w.seconds,"output":self.clock}));
                    self.error = None;
                    self.queued = Some(w);
                }
                Update::Failed(message) => {
                    self.event(json!({"kind":"error","message":message,"output":self.clock}));
                    self.error = Some(message);
                    self.queued = None;
                }
            }
        }
    }
    pub fn status(&mut self) -> Value {
        self.poll();
        json!({"token":self.active.token,"prepared":self.queued.as_ref().map(|w|&w.token),"seconds":self.active.seconds,"frame":self.start+self.position as u64,"output":self.clock,"playing":self.playing,"error":self.error,"bounded":self.bounded,"misses":self.misses})
    }
    pub fn events(&mut self) -> Vec<Value> {
        self.poll();
        self.events.drain(..).collect()
    }
    pub fn retry(&self) -> Result<()> {
        self.requests
            .send(Request::Retry)
            .context("preparation stopped")
    }
    pub fn seek(&mut self, position: u64) -> Result<()> {
        ensure!(
            position >= self.start && position - self.start < self.frames as u64,
            "outside playback interval"
        );
        self.position = (position - self.start) as usize;
        self.previous = None;
        Ok(())
    }
    pub fn play(&mut self, repeat: bool) {
        self.repeat = repeat;
        if self.position == self.frames {
            self.position = 0;
        }
        self.playing = true;
    }
    pub fn stop(&mut self) {
        self.playing = false;
        self.previous = None;
    }
    pub fn read(&mut self, frames: usize) -> Vec<[f32; 2]> {
        self.read_frames(frames, true)
    }
    /// Return only samples ready now. A missed deadline leaves the first
    /// missing frame at the cursor for the next call.
    pub fn try_read(&mut self, frames: usize) -> Vec<[f32; 2]> {
        self.read_frames(frames, false)
    }
    fn read_frames(&mut self, frames: usize, wait: bool) -> Vec<[f32; 2]> {
        self.poll();
        let mut out = Vec::new();
        while self.playing && out.len() < frames {
            let sample = match self.next_frame(wait) {
                Ok(Some(sample)) => sample,
                Ok(None) => {
                    self.misses += 1;
                    self.event(json!({"kind":"miss","output":self.clock,"frame":self.start+self.position as u64}));
                    break;
                }
                Err(e) => {
                    self.failure(e);
                    self.stop();
                    break;
                }
            };
            out.push(sample);
            self.clock += 1;
            self.position += 1;
            if self.position == self.frames {
                if self.repeat {
                    self.position = 0;
                } else {
                    self.stop();
                }
            }
        }
        out
    }
    fn failure(&mut self, e: anyhow::Error) {
        let message = format!("{e:#}");
        self.event(json!({"kind":"error","message":message,"output":self.clock}));
        self.error = Some(message);
    }
    fn next_frame(&mut self, wait: bool) -> Result<Option<[f32; 2]>> {
        if self.previous.is_none() && self.clock.is_multiple_of(self.quantum) {
            if let Some(mut next) = self.queued.take() {
                match next.sample(self.position, wait) {
                    Ok(None) => {
                        self.queued = Some(next);
                        return Ok(None);
                    }
                    Err(e) => {
                        self.failure(e);
                        return self.active.sample(self.position, wait);
                    }
                    Ok(Some(_)) => {}
                }
                let old = std::mem::replace(&mut self.active, next);
                self.event(json!({"kind":"applied","token":self.active.token,"output":self.clock,"frame":self.start+self.position as u64,"fade":self.fade}));
                if self.fade > 0 {
                    self.previous = Some((old, 0));
                }
            }
        }
        let Some(mut sample) = self.active.sample(self.position, wait)? else {
            return Ok(None);
        };
        if let Some((old, i)) = &mut self.previous {
            let weight = *i as f32 / (self.fade - 1) as f32;
            let Some(previous) = old.sample(self.position, wait)? else {
                return Ok(None);
            };
            for (v, p) in sample.iter_mut().zip(previous) {
                *v = p * (1. - weight) + *v * weight;
            }
            *i += 1;
            if *i == self.fade {
                self.previous = None;
            }
        }
        Ok(Some(sample))
    }
    pub fn command(&mut self, r: &Value) -> Result<Value> {
        match r["op"].as_str().context("op")? {
            "play" => self.play(r["repeat"] == true),
            "stop" => self.stop(),
            "seek" => self.seek(r["frame"].as_u64().context("frame")?)?,
            "retry" => self.retry()?,
            "events" => return Ok(json!(self.events())),
            "status" => {}
            "pull" | "try_pull" => {
                return Ok(
                    json!({"audio":self.read_frames(r["frames"].as_u64().filter(|n|(1..=1_000_000).contains(n)).context("frame count")? as usize,r["op"]=="pull"),"status":self.status()}),
                )
            }
            _ => anyhow::bail!("unknown follow command"),
        }
        Ok(self.status())
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Close);
    }
}
