//! Continuous listening across structural changes, including tempo and routing.
//! One preparation thread, one pending replacement. Reads never wait for SQLite or DSP.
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
    seconds: f64,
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
fn prepare(path: &Path, v: &Value, [start, end]: [u64; 2], registry: Registry) -> Result<Window> {
    let now = Instant::now();
    let mut audio = vec![];
    listen(path, v, registry, end, |at, block| {
        audio
            .extend_from_slice(&block[start.saturating_sub(at).min(block.len() as u64) as usize..]);
        Ok(())
    })?;
    Ok(Window {
        token: v["token"].as_str().context("token")?.into(),
        audio,
        seconds: now.elapsed().as_secs_f64(),
    })
}

/// A fixed project interval. Looping wraps the cursor, never the emitted clock.
pub struct Playback {
    start: u64,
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
        let path = path.canonicalize()?;
        let (v, _) = read(&path, 0)?;
        ensure!(v["token"] == expected, "stale workspace token");
        ensure!(
            range[0] < range[1] && quantum > 0 && fade != 1,
            "invalid playback bounds or fade"
        );
        let active = prepare(&path, &v, range, registry.clone())?;
        let updates = Arc::new(Mutex::new(None));
        let tx = updates.clone();
        let (requests, rx) = mpsc::channel();
        let mut seen = active.token.clone();
        let identity = seen.split_once('.').context("token")?.0.to_owned();
        let rate = v["rate"].clone();
        std::thread::Builder::new()
            .name("endpin-follow".into())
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
                        let window = prepare(&path, &v, range, registry.clone())?;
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
        json!({"token":self.active.token,"prepared":self.queued.as_ref().map(|w|&w.token),"seconds":self.active.seconds,"frame":self.start+self.position as u64,"output":self.clock,"playing":self.playing,"error":self.error})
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
            position >= self.start && position - self.start < self.active.audio.len() as u64,
            "outside playback interval"
        );
        self.position = (position - self.start) as usize;
        self.previous = None;
        Ok(())
    }
    pub fn play(&mut self, repeat: bool) {
        self.repeat = repeat;
        if self.position == self.active.audio.len() {
            self.position = 0;
        }
        self.playing = true;
    }
    pub fn stop(&mut self) {
        self.playing = false;
        self.previous = None;
    }
    pub fn read(&mut self, frames: usize) -> Vec<[f32; 2]> {
        self.poll();
        let mut out = Vec::new();
        while self.playing && out.len() < frames {
            if self.previous.is_none() && self.clock.is_multiple_of(self.quantum) {
                if let Some(next) = self.queued.take() {
                    let old = std::mem::replace(&mut self.active, next);
                    self.event(json!({"kind":"applied","token":self.active.token,"output":self.clock,"frame":self.start+self.position as u64,"fade":self.fade}));
                    if self.fade > 0 {
                        self.previous = Some((old, 0));
                    }
                }
            }
            let mut sample = self.active.audio[self.position];
            if let Some((old, i)) = &mut self.previous {
                let weight = *i as f32 / (self.fade - 1) as f32;
                for (v, p) in sample.iter_mut().zip(old.audio[self.position]) {
                    *v = p * (1. - weight) + *v * weight;
                }
                *i += 1;
                if *i == self.fade {
                    self.previous = None;
                }
            }
            out.push(sample);
            self.clock += 1;
            self.position += 1;
            if self.position == self.active.audio.len() {
                if self.repeat {
                    self.position = 0;
                } else {
                    self.stop();
                }
            }
        }
        out
    }
    pub fn command(&mut self, r: &Value) -> Result<Value> {
        match r["op"].as_str().context("op")? {
            "play" => self.play(r["repeat"] == true),
            "stop" => self.stop(),
            "seek" => self.seek(r["frame"].as_u64().context("frame")?)?,
            "retry" => self.retry()?,
            "events" => return Ok(json!(self.events())),
            "status" => {}
            "pull" => {
                return Ok(
                    json!({"audio":self.read(r["frames"].as_u64().filter(|n|(1..=1_000_000).contains(n)).context("frame count")? as usize),"status":self.status()}),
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
