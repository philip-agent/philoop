//! Device-process boundary. Only stereo PCM and integer fences cross it.
//! No user code, allocator, pipe or device driver on the opposite side.
use super::*;
use std::{
    env,
    process::Stdio,
    sync::atomic::AtomicUsize,
    thread,
    time::{Duration, Instant},
};

const CAP: usize = 16384;
const MAGIC: u64 = u64::from_be_bytes(*b"PHLPOUT3");
/// Audio kept queued while a route plays, like a DAW's playback buffer.
/// Stopped output keeps only the request margin, so Play stays prompt.
/// A start never waits for it: the device skips to the start instead.
const LEAD_MS: u64 = 40;
#[repr(C)]
struct Shared {
    version: AtomicU64,
    epoch: AtomicU64,
    ready: AtomicU64,
    read: AtomicU64,
    write: AtomicU64,
    size: AtomicU64,
    // Total device frames replaced by silence after arming.
    underrun: AtomicU64,
    // Nonzero once the OS refused real-time scheduling for the device thread.
    denied: AtomicU64,
    // Where the latest start begins, once a request's worth of it is
    // queued. The device skips the audio queued before it.
    skip: AtomicU64,
    // The latest start the device skipped to, stored before its read head.
    jumped: AtomicU64,
    samples: [[AtomicU64; 2]; CAP],
}
const SIZE: usize = std::mem::size_of::<Shared>();
pub(super) struct Link {
    name: String,
    ptr: *mut Shared,
    busy: AtomicBool,
    // Frames queued while playing. Zero until a producer starts.
    lead: AtomicUsize,
    // The read and write heads where the producer last chose to wait.
    #[cfg(test)]
    settled: [AtomicU64; 2],
    #[cfg(unix)]
    owner: bool,
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}
// SAFETY: naturally aligned shared pages contain only atomic words. All
// bit patterns including zero are valid and the address stays mapped until
// the final local Arc drops. Neither process ever stores a pointer there.
unsafe impl Send for Link {}
unsafe impl Sync for Link {}
impl Link {
    fn data(&self) -> &Shared {
        unsafe { &*self.ptr }
    }
    pub(super) fn fence(&self, next: u64) {
        self.data().epoch.fetch_max(next, SeqCst);
    }
    /// Queued frames the producer maintains: the largest request plus two
    /// blocks, and at least the lead while a route plays.
    fn target(&self, size: usize, block: usize, playing: bool) -> usize {
        let lead = if playing { self.lead.load(SeqCst) } else { 0 };
        (size + 2 * block).max(lead)
    }
    pub(super) fn burst(&self, block: usize) -> usize {
        let size = self.data().size.load(SeqCst).min(CAP as u64) as usize;
        if self.data().read.load(SeqCst) == 0 {
            // An accepted Start can precede the first device request.
            // Allow any initial fill that fits in this ring.
            CAP / block * block
        } else {
            // Pin the playing lead. The final block can straddle the ring
            // boundary. Its tail stays in the producer's buffer but needs
            // source pages now.
            self.target(size, block, true)
                .min(CAP)
                .next_multiple_of(block)
        }
    }
    #[cfg(test)]
    fn settled(&self) -> (u64, u64) {
        (self.settled[0].load(SeqCst), self.settled[1].load(SeqCst))
    }
    fn create() -> Result<Self> {
        Self::map(
            format!("pl{}", &uuid::Uuid::new_v4().simple().to_string()[..24]),
            true,
        )
    }
    #[cfg(windows)]
    fn map(name: String, create: bool) -> Result<Self> {
        use windows_sys::Win32::{Foundation::*, System::Memory::*};
        let key: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: NUL-terminated key, paging-file backed region. Keep a
        // named handle open so a subsequently launched child can attach.
        unsafe {
            let handle = if create {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    0,
                    SIZE as u32,
                    key.as_ptr(),
                )
            } else {
                OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, key.as_ptr())
            };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
            let _close = scopeguard::guard(handle, |h| {
                CloseHandle(h);
            });
            ensure!(
                !create || GetLastError() != ERROR_ALREADY_EXISTS,
                "device mapping collision"
            );
            let ptr = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, SIZE)
                .Value
                .cast::<Shared>();
            if ptr.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Self {
                name,
                ptr,
                busy: AtomicBool::new(false),
                lead: AtomicUsize::new(0),
                #[cfg(test)]
                settled: Default::default(),
                handle: scopeguard::ScopeGuard::into_inner(_close),
            })
        }
    }
    #[cfg(unix)]
    fn map(name: String, create: bool) -> Result<Self> {
        let key = std::ffi::CString::new(format!("/{name}"))?;
        // SAFETY: the owner creates an exclusive zero-filled mapping. The
        // child checks its length before mapping, never resizes it.
        unsafe {
            let flags = libc::O_RDWR
                | if create {
                    libc::O_CREAT | libc::O_EXCL
                } else {
                    0
                };
            let fd = libc::shm_open(key.as_ptr(), flags, 0o600);
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let _close = scopeguard::guard(fd, |f| {
                libc::close(f);
            });
            let unlink = scopeguard::guard((), |_| {
                if create {
                    libc::shm_unlink(key.as_ptr());
                }
            });
            // Darwin reports a POSIX shared memory object's length rounded
            // up to the host page size. Keep the exact length check on both
            // ends, without assuming the same page size on Intel and Arm.
            let extent = SIZE;
            #[cfg(target_os = "macos")]
            let extent = {
                let page = libc::sysconf(libc::_SC_PAGESIZE);
                ensure!(page > 0, "cannot determine audio mapping page size");
                extent.next_multiple_of(page as usize)
            };
            if create && libc::ftruncate(fd, extent as _) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut stat: libc::stat = std::mem::zeroed();
            ensure!(
                libc::fstat(fd, &mut stat) == 0 && stat.st_size == extent as libc::off_t,
                "invalid device mapping"
            );
            let ptr = libc::mmap(
                std::ptr::null_mut(),
                SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if ptr == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error().into());
            }
            scopeguard::ScopeGuard::into_inner(unlink);
            Ok(Self {
                name,
                ptr: ptr.cast(),
                owner: create,
                busy: AtomicBool::new(false),
                lead: AtomicUsize::new(0),
                #[cfg(test)]
                settled: Default::default(),
            })
        }
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::*;
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr.cast(),
            });
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.ptr.cast(), SIZE);
            if self.owner {
                libc::shm_unlink(
                    std::ffi::CString::new(format!("/{}", self.name))
                        .unwrap()
                        .as_ptr(),
                );
            }
        }
    }
}

#[derive(Clone)]
pub struct Receiver {
    link: Arc<Link>,
    request: u64,
    priming: bool,
}
impl Receiver {
    pub fn connect() -> Result<(Self, u32)> {
        let mut args = env::args().skip(2);
        let key = args.next().context("missing device mapping")?;
        Ok((
            Self::attach(key)?,
            args.next().context("missing rate")?.parse()?,
        ))
    }
    fn attach(key: String) -> Result<Self> {
        ensure!(
            key.len() == 26
                && key.starts_with("pl")
                && key[2..].bytes().all(|x| x.is_ascii_hexdigit()),
            "invalid device mapping"
        );
        let link = Arc::new(Link::map(key, false)?);
        ensure!(
            link.data().version.load(SeqCst) == MAGIC,
            "device protocol mismatch"
        );
        Ok(Self {
            link,
            request: 0,
            priming: true,
        })
    }
    pub fn ready(&self) {
        self.link.data().ready.store(1, SeqCst);
    }
    /// Report a device thread left at normal priority. Never called from
    /// the device callback.
    pub fn realtime_denied(&self) {
        self.link.data().denied.store(1, SeqCst);
    }
    pub fn consume(&mut self, out: &mut [f32], starts: bool) {
        let d = self.link.data();
        let epoch = d.epoch.load(SeqCst);
        let read = d.read.load(SeqCst);
        let frames = (out.len() / 2) as u64;
        // The integer converter may split a single request. Budget for
        // the entire callback, not only its final conversion fragment.
        if starts {
            // Learn one complete request before consuming the ring. Keep
            // every fragment of a startup callback silent, outside the
            // stream clock. Once armed, a shortage is always counted.
            if self.priming && self.request > 0 && d.write.load(SeqCst) >= self.request {
                self.priming = false;
            }
            self.request = 0;
        }
        self.request += frames;
        d.size.fetch_max(self.request, SeqCst);
        out.fill(0.);
        if self.priming {
            if self.request > CAP as u64 {
                d.underrun.store(self.request, SeqCst);
            }
            return;
        }
        // Play, a seek or a preview renders after the audio already queued.
        // Skip to it at a request's first fragment once it covers the
        // largest request, so it is heard at once.
        let skip = d.skip.load(SeqCst);
        let read = if starts
            && skip > read
            && d.write.load(SeqCst).saturating_sub(skip) >= d.size.load(SeqCst)
        {
            d.jumped.store(skip, SeqCst);
            skip
        } else {
            read
        };
        if d.write.load(SeqCst).saturating_sub(read) < frames {
            // Play silence and keep the queued audio for the next request,
            // as a DAW does after an overload.
            d.underrun.fetch_add(frames, SeqCst);
            return;
        }
        for (i, y) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let cell = &d.samples[(read as usize + i) % CAP];
            if cell[0].load(SeqCst) == epoch {
                y.copy_from_slice(&bytemuck::cast::<u64, Stereo>(cell[1].load(SeqCst)));
            }
        }
        d.read.store(read + frames, SeqCst);
    }
}

/// Frames whose peaks share a slot in `Heard`.
const GROUP: u64 = 512;

/// The peaks of rendered blocks, held until the device has played their
/// frames, so the meters follow what is heard as the status does. Blocks
/// of one start share a slot until it covers `GROUP` frames, so a queue
/// allocated once covers the whole ring at any block size.
struct Heard {
    queue: std::collections::VecDeque<Slot>,
    free: Vec<Box<[Stereo]>>,
}
struct Slot {
    /// The output clock at the slot's first frame and after its last.
    span: [u64; 2],
    epoch: Option<u64>,
    peaks: Box<[Stereo]>,
}
impl Heard {
    fn new() -> Self {
        // Filled slots for the ring and the rest of a block retained across
        // its boundary, the one filling, and spares for starts among them.
        // Preallocate every peak array so rendering never allocates.
        let cap = CAP / GROUP as usize + 8;
        let free = (0..cap)
            .map(|_| vec![[0.; 2]; MAX_BUSES].into_boxed_slice())
            .collect();
        Self {
            queue: std::collections::VecDeque::with_capacity(cap),
            free,
        }
    }
    /// Keep the peaks of the block of `frames` that the engine just
    /// rendered. A full queue extends its newest slot instead of growing.
    /// A start begins a slot, so the device can skip what came before it.
    fn render(&mut self, e: &mut Engine, frames: usize) {
        let end = e.state.clock;
        let epoch = e.played_epoch;
        let started = e.state.started_at;
        let full = self.free.is_empty();
        if !self.queue.back().is_some_and(|s| {
            full || (s.epoch == epoch && s.span[1] - s.span[0] < GROUP && s.span[0] >= started)
        }) {
            let mut peaks = self.free.pop().unwrap();
            peaks.fill([0.; 2]);
            self.queue.push_back(Slot {
                span: [end - frames as u64, end],
                epoch,
                peaks,
            });
        }
        let slot = self.queue.back_mut().unwrap();
        slot.span[1] = end;
        e.take_peaks(|bus, [l, r]| {
            let p = &mut slot.peaks[bus];
            *p = [p[0].max(l), p[1].max(r)];
        });
    }
    /// The device has consumed every frame before `read`. Hand their
    /// peaks to the meters, unless Stop has since silenced them.
    fn consume(&mut self, read: u64, epoch: u64, meters: &driver::Peaks) {
        while let Some(slot) = self.queue.front().filter(|s| s.span[1] <= read) {
            if slot.epoch == Some(epoch) {
                for (bus, peak) in slot.peaks.iter().enumerate() {
                    meters.add(bus, *peak);
                }
            }
            if let Some(slot) = self.queue.pop_front() {
                self.free.push(slot.peaks);
            }
        }
    }
    /// The device skipped to a start at `to`. What it skipped never
    /// reaches the meters.
    fn skip(&mut self, to: u64) {
        while self.queue.front().is_some_and(|s| s.span[1] <= to) {
            if let Some(slot) = self.queue.pop_front() {
                self.free.push(slot.peaks);
            }
        }
    }
}

fn enqueue(d: &Shared, epoch: u64, pcm: &[Stereo]) {
    let start = d.write.load(SeqCst);
    for (i, x) in pcm.iter().enumerate() {
        let cell = &d.samples[(start as usize + i) % CAP];
        cell[0].store(epoch, SeqCst);
        cell[1].store(bytemuck::cast(*x), SeqCst);
    }
    d.write.store(start + pcm.len() as u64, SeqCst);
}

/// Request real-time scheduling for the calling thread. Without D-Bus the
/// Linux request is a successful no-op, so only Windows (MMCSS) and Apple
/// platforms (time-constraint threads) count as promoted.
fn promote(block: usize, rate: u32) -> Option<audio_thread_priority::RtPriorityHandle> {
    if cfg!(any(windows, target_vendor = "apple")) {
        audio_thread_priority::promote_current_thread_to_real_time(block as u32, rate).ok()
    } else {
        None
    }
}

pub(super) fn start(
    rate: u32,
    block: usize,
    e: Engine,
    feedback: Arc<driver::Feedback>,
    binary: Option<std::path::PathBuf>,
) -> Result<JoinHandle<()>> {
    let path = if let Some(path) = binary.or_else(|| env::var_os("PHILOOP_OUTPUT").map(Into::into))
    {
        path
    } else {
        crate::bundled("philoop-output")?
    };
    start_with(rate, block, e, feedback, |name| {
        let mut child = crate::helper(path);
        child
            .arg("philoop-output-v1")
            .arg(name)
            .arg(rate.to_string());
        child
    })
}

fn start_with(
    rate: u32,
    block: usize,
    mut e: Engine,
    feedback: Arc<driver::Feedback>,
    launch: impl FnOnce(&str) -> std::process::Command,
) -> Result<JoinHandle<()>> {
    let slot = &e.stop.0.link;
    if slot.get().is_none() {
        let _ = slot.set(Arc::new(Link::create()?));
    }
    let link = slot.get().unwrap().clone();
    ensure!(
        !link.busy.swap(true, SeqCst),
        "device output already attached to this Stop handle"
    );
    let lease = scopeguard::guard(link, |l| l.busy.store(false, SeqCst));
    lease.fence(e.stop.epoch());
    let lead = (rate as u64 * LEAD_MS).div_ceil(1000) as usize;
    lease.lead.store(lead.next_multiple_of(block), SeqCst);
    let d = lease.data();
    d.version.store(MAGIC, SeqCst);
    for f in [
        &d.read,
        &d.write,
        &d.ready,
        &d.underrun,
        &d.size,
        &d.denied,
        &d.skip,
        &d.jumped,
    ] {
        f.store(0, SeqCst);
    }
    let mut buf = vec![[0.; 2]; block];
    let mut replies = std::collections::VecDeque::with_capacity(CAP / block + 2);
    let mut heard = Heard::new();
    while d.write.load(SeqCst) < 2048 {
        e.process(&mut buf);
        enqueue(d, e.state.epoch, &buf);
        replies.push_back((e.state, e.started, e.played_epoch));
        heard.render(&mut e, block);
    }
    let child = launch(&lease.name)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("start matching philoop-output (set PHILOOP_OUTPUT)")?;
    let mut child = scopeguard::guard(child, |mut c| {
        let _ = c.kill();
        let _ = c.wait();
    });
    let begin = Instant::now();
    while d.ready.load(SeqCst) == 0 {
        ensure!(
            child.try_wait()?.is_none(),
            "audio output process exited at startup"
        );
        ensure!(
            begin.elapsed() < Duration::from_secs(10),
            "audio device startup timeout"
        );
        thread::sleep(Duration::from_millis(1));
    }
    Ok(thread::Builder::new()
        .name("philoop-output".into())
        .spawn(move || {
            let _guard = scopeguard::guard((), |_| feedback.failed.store(true, SeqCst));
            // Render with real-time priority, like a DAW's audio thread. A
            // refusal keeps normal scheduling and shows in status.
            let promoted = promote(block, rate);
            let d = lease.data();
            let mut last = 0;
            let mut progress = Instant::now();
            let mut applied = feedback.read();
            let mut tail = block;
            // Device frames replaced by silence and the shortages behind them.
            let (mut silent, mut dropouts) = (0, 0);
            let mut realtime = None;
            // Where the latest start begins, until the device may skip to
            // it, and then until it has.
            let (mut cut, mut skipped) = (None, None);
            // Each consumed block replaces the applied snapshot. Overlay what
            // only this thread observes.
            let publish = |applied: &(Status, u64), silent: u64, dropouts: u64, realtime: bool| {
                let mut s = applied.0;
                s.gaps += silent;
                s.misses += dropouts;
                s.realtime = realtime;
                feedback.write(s, applied.1);
            };
            while !feedback.quit.load(SeqCst) {
                let read = d.read.load(SeqCst);
                let mut changed = false;
                if read != last {
                    last = read;
                    progress = Instant::now();
                    let current = d.epoch.load(SeqCst);
                    while replies.front().is_some_and(|(s, _, _)| s.clock <= read) {
                        let (mut state, started, played_epoch) = replies.pop_front().unwrap();
                        // A stopped renderer can still carry a speculative
                        // position from before the fence. Only an accepted
                        // start in this epoch can move the consumed head.
                        if played_epoch != Some(current) {
                            state.playing = false;
                            state.position = applied.0.position;
                            state.visit = applied.0.visit;
                            state.iteration = applied.0.iteration;
                            state.started_at = applied.0.started_at;
                            state.repeat = applied.0.repeat;
                        }
                        applied = (state, started);
                    }
                    if applied.0.epoch != current {
                        applied.0.epoch = current;
                        applied.0.playing = false;
                    }
                    // What the device skipped to reach a start never
                    // reaches the meters.
                    if let Some(at) = skipped.filter(|&at| read >= at) {
                        if d.jumped.load(SeqCst) == at {
                            heard.skip(at);
                        }
                        skipped = None;
                    }
                    // Before the status, so a reader that sees this clock
                    // finds its peaks.
                    heard.consume(read, current, &feedback.peaks);
                    changed = true;
                }
                // Load the shortage total before the request size. The
                // receiver stores them in the opposite order.
                let underrun = d.underrun.load(SeqCst);
                let size = d.size.load(SeqCst);
                let now = promoted.is_some() && d.denied.load(SeqCst) == 0;
                // The initial fill can contain only whole render blocks and
                // no refill can exceed the ring. Fail such a request instead
                // of leaving the device silent.
                let limit = if read == 0 { CAP / block * block } else { CAP };
                if size > limit as u64 {
                    applied.0.gaps += size;
                    applied.0.failed = true;
                    applied.0.fault = Some(Fault::Underrun);
                    applied.0.fault_at = read;
                    applied.0.misses += 1;
                    publish(&applied, silent, dropouts, now);
                    break;
                }
                // A shortage played silence and kept the queued audio. Count
                // it and keep playing. The callbacks show the helper is alive.
                if underrun != silent {
                    silent = underrun;
                    dropouts += 1;
                    progress = Instant::now();
                    changed = true;
                }
                if realtime != Some(now) {
                    realtime = Some(now);
                    changed = true;
                }
                if changed {
                    publish(&applied, silent, dropouts, now);
                }
                if progress.elapsed() > Duration::from_secs(3)
                    || !matches!(child.try_wait(), Ok(None))
                {
                    break;
                }
                // Take commands as they arrive. A start renders at once,
                // after the audio already queued, and once a request's
                // worth of it is ready the device skips to it. So Play, a
                // seek or a preview is heard at the next request.
                if e.horizon.pending() {
                    e.accept();
                }
                if let Some(at) = e.cut.take() {
                    cut = Some(at);
                }
                let write = d.write.load(SeqCst);
                let queued = write - read;
                let available = CAP - queued as usize;
                if let Some(at) = cut {
                    let ready = write >= at + size
                        && (write >= at + size + 2 * block as u64 || available < block);
                    if read >= at {
                        cut = None;
                    } else if ready {
                        d.skip.store(at, SeqCst);
                        (cut, skipped) = (None, Some(at));
                    }
                }
                // Keep the lead after the start the device skips to.
                let head = cut.or(skipped).map_or(read, |at: u64| at.max(read));
                let ahead = write.saturating_sub(head);
                let target = lease.target(size as usize, block, e.state.playing) as u64;
                if tail < block && available > 0 {
                    // Retain the rest of a rendered block across a ring
                    // boundary. Its status is consumed only at block end.
                    let end = (tail + available).min(block);
                    enqueue(d, e.state.epoch, &buf[tail..end]);
                    tail = end;
                } else if (ahead < target && available >= block) || (queued < size && available > 0)
                {
                    let begin = Instant::now();
                    if !e.device_block(&mut buf, lease.burst(block)) {
                        // No PCM was committed. Poll the independent page
                        // service alongside Stop, new commands, and genuine
                        // receiver underruns, exactly as for a full ring.
                        thread::sleep(Duration::from_micros(250));
                        continue;
                    }
                    tail = available.min(block);
                    enqueue(d, e.state.epoch, &buf[..tail]);
                    e.state.max_process_ns = e
                        .state
                        .max_process_ns
                        .max(begin.elapsed().as_nanos() as u64);
                    replies.push_back((e.state, e.started, e.played_epoch));
                    heard.render(&mut e, block);
                } else {
                    #[cfg(test)]
                    {
                        lease.settled[0].store(read, SeqCst);
                        lease.settled[1].store(write, SeqCst);
                    }
                    thread::sleep(Duration::from_micros(250));
                }
            }
            if let Some(handle) = promoted {
                let _ = audio_thread_priority::demote_current_thread_from_real_time(handle);
            }
            drop(child);
            drop(lease);
        })?)
}

#[test]
fn isolation_ring_fences_pcm_already_queued() {
    let parent = Link::create().unwrap();
    let mut child = Receiver {
        link: Arc::new(Link::map(parent.name.clone(), false).unwrap()),
        request: 0,
        priming: false,
    };
    enqueue(parent.data(), 0, &[[1., -1.]; 3]);
    let mut frame = [0.; 2];
    child.consume(&mut frame, true);
    assert_eq!(frame, [1., -1.]);
    parent.fence(1);
    enqueue(parent.data(), 1, &[[0.25; 2]]);
    let mut block = [1.; 6];
    child.consume(&mut block, false);
    assert_eq!(parent.data().size.load(SeqCst), 4);
    assert_eq!(block, [0., 0., 0., 0., 0.25, 0.25]);
    child.consume(&mut block, true);
    assert_eq!(block, [0.; 6]);
    assert_eq!(parent.data().underrun.load(SeqCst), 3);
}

#[test]
fn shortage_inserts_silence_and_resumes_with_the_queued_audio() {
    let parent = Link::create().unwrap();
    let mut child = Receiver {
        link: Arc::new(Link::map(parent.name.clone(), false).unwrap()),
        request: 0,
        priming: false,
    };
    enqueue(parent.data(), 0, &[[0.5; 2], [0.75; 2]]);
    let mut block = [1.; 6];
    child.consume(&mut block, true);
    assert_eq!(block, [0.; 6]);
    assert_eq!(parent.data().read.load(SeqCst), 0);
    assert_eq!(parent.data().underrun.load(SeqCst), 3);
    // A refill arrives late. Nothing queued before the gap is lost.
    enqueue(parent.data(), 0, &[[0.25; 2]]);
    child.consume(&mut block, true);
    assert_eq!(block, [0.5, 0.5, 0.75, 0.75, 0.25, 0.25]);
    assert_eq!(parent.data().read.load(SeqCst), 3);
    assert_eq!(parent.data().underrun.load(SeqCst), 3);
}

#[test]
fn held_peaks_cover_the_ring_at_any_block_size_without_growing() -> Result<()> {
    for block in [1, 128, 257, 300, 511, 512, 513, 4096] {
        let mut s = Session::new(48000, block, Output::Manual)?;
        s.pcm(1, vec![[0.5; 2]; 30000])?;
        s.submit(
            0,
            1,
            vec![
                Edit::Bus {
                    id: 1,
                    parent: None,
                    level: [1.; 2],
                },
                Edit::Meter { id: 1 },
                Edit::Put(Hit {
                    id: 2,
                    bus: 1,
                    start: 0,
                    stop: 30000,
                    offset: 0,
                    fade_in: 0,
                    fade_out: 0,
                    release: 0,
                    level: [1.; 2],
                    source: Source::Media(1),
                }),
            ],
        )?;
        s.play(0, vec![[0, 30000]], false)?;
        let mut e = s.manual.take().unwrap();
        let mut heard = Heard::new();
        let capacity = heard.queue.capacity();
        let mut buf = vec![[0.; 2]; block];
        // A full ring and a block kept back, all ahead of the device.
        while e.state.clock < (CAP + block) as u64 {
            e.process(&mut buf);
            heard.render(&mut e, block);
            assert!(heard.queue.len() < capacity, "block {block}");
        }
        let meters = driver::Peaks::default();
        heard.consume(0, 0, &meters);
        assert_eq!(meters.take(0), [0.; 2]);
        heard.consume(e.state.clock, 0, &meters);
        assert_eq!(meters.take(0), [0.5; 2]);
        assert!(heard.queue.is_empty());
    }
    Ok(())
}

// Spawn the real test executable as a sink, without opening a device. In
// particular, a view still live in the parent is not proof that the child
// can open the same named mapping after startup.
#[test]
fn cross_process_cutoff() -> Result<()> {
    const KEY: &str = "PHILOOP_TEST_OUTPUT_LINK";
    if let Ok(name) = env::var(KEY) {
        let mut receiver = Receiver {
            link: Arc::new(Link::map(name, false)?),
            request: 0,
            priming: false,
        };
        let mut frame = [0.; 2];
        receiver.consume(&mut frame, true);
        assert_eq!(frame, [0.25, 0.5]);
        receiver.ready();
        let start = Instant::now();
        while receiver.link.data().epoch.load(SeqCst) == 0 {
            ensure!(start.elapsed() < Duration::from_secs(5), "no cutoff");
            thread::sleep(Duration::from_millis(1));
        }
        receiver.consume(&mut frame, true);
        assert_eq!(frame, [0.; 2]);
        return Ok(());
    }
    let parent = Link::create()?;
    enqueue(parent.data(), 0, &[[0.25, 0.5]; 2]);
    let mut child = crate::helper(env::current_exe()?)
        .args(["--exact", "session::bridge::cross_process_cutoff"])
        .env(KEY, &parent.name)
        .stdout(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    while parent.data().ready.load(SeqCst) == 0 {
        ensure!(
            child.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(5),
            "child unavailable"
        );
        thread::sleep(Duration::from_millis(1));
    }
    parent.fence(1);
    assert!(child.wait_with_output()?.status.success());
    assert_eq!(parent.data().read.load(SeqCst), 2);
    Ok(())
}

#[cfg(test)]
#[path = "horizon_tests.rs"]
mod horizon;

#[cfg(test)]
#[path = "receiver_tests.rs"]
mod receiver;
