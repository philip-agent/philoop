//! Small immutable PCM and streaming PCM. Each long interval has its own
//! read head. Pin jump destinations before publication. Fetch sequential
//! pages independently of both the writer and the render thread.
use super::*;
use crate::wave::{interpolate, SampleClock};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    sync::{Mutex, OnceLock, Weak},
    thread,
    time::Duration,
};
const PAGE: usize = 4096;
const JUMP_PAGES: usize = 8;
// Up to four disjoint two-page destinations, each with at most four
// additional pages to cover an unaligned 16k ring plus a retained tail. Keep two
// generations. Storage is allocated lazily by the writer or page service.
const HEADS: usize = 48;
const _: () = assert!(HEADS <= u64::BITS as usize);
const ROLL: usize = 7;
const STREAMS: usize = 128;
const RESIDENT: usize = 32 * 1024 * 1024;
const EMPTY: u64 = u64::MAX;

type Sample = [f64; 2];
fn blend(a: Stereo, b: Stereo, fraction: f64) -> Sample {
    std::array::from_fn(|i| interpolate(a[i], b[i], fraction))
}

// A direct cursor caches consecutive source frames. A mapped cursor caches
// both raw neighbours per *audible project tick*, in playback order. Thus
// any render block still intersects at most two pages, even in reverse or
// at a stride larger than a source page. Only the renderer interpolates.
#[derive(Clone, Copy, PartialEq)]
struct Mapping {
    clock: SampleClock,
    first_age: u64,
}

impl Mapping {
    // The caller supplies <= PAGE pairs. Split sparse reads (at most 12
    // levels), so a huge stride cannot allocate or scan the skipped span.
    fn gather(
        &self,
        file: &mut File,
        age: u64,
        pairs: &mut [Stereo],
        scratch: &mut Vec<Stereo>,
    ) -> Result<()> {
        let count = pairs.len() / 2;
        let a = self.clock.position(age);
        let b = self.clock.position(age + (count - 1) as u64);
        let first = a.min(b) as u64;
        let len = a.max(b).ceil() as u64 - first + 1;
        if len > (2 * PAGE).min(16 * count) as u64 {
            let mid = count / 2;
            let (left, right) = pairs.split_at_mut(2 * mid);
            self.gather(file, age, left, scratch)?;
            return self.gather(file, age + mid as u64, right, scratch);
        }
        scratch.resize(len as usize, [0.; 2]);
        file.seek(SeekFrom::Start(first * 8))?;
        file.read_exact(bytemuck::cast_slice_mut(scratch))?;
        for (i, pair) in pairs.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let x = self.clock.position(age + i as u64);
            pair[0] = scratch[(x as u64 - first) as usize];
            pair[1] = scratch[(x.ceil() as u64 - first) as usize];
        }
        Ok(())
    }
}

struct Page {
    number: AtomicU64,
    generation: AtomicU64,
    users: AtomicU64,
    data: OnceLock<Box<[AtomicU64]>>,
}
impl Page {
    fn new() -> Self {
        Self {
            number: AtomicU64::new(EMPTY),
            users: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            data: OnceLock::new(),
        }
    }
    fn load(&self, cursor: &Cursor, n: u64) -> Result<()> {
        if self.number.load(SeqCst) == n {
            return Ok(());
        }
        let first = n * PAGE as u64;
        let count = (cursor.len - first).min(PAGE as u64) as usize;
        let width = if cursor.mapping.is_some() { 2 } else { 1 };
        let mut data = vec![[0f32; 2]; count * width];
        let mut f = cursor.source.file.lock().unwrap();
        if let Some(map) = cursor.mapping {
            map.gather(&mut f, map.first_age + first, &mut data, &mut Vec::new())?;
        } else {
            f.seek(SeekFrom::Start(first * 8))?;
            f.read_exact(bytemuck::cast_slice_mut(&mut data))?;
        }
        drop(f);
        self.number.store(EMPTY, SeqCst);
        self.generation.fetch_add(1, SeqCst);
        let cells = self
            .data
            .get_or_init(|| (0..PAGE * width).map(|_| AtomicU64::new(0)).collect());
        for (dst, x) in cells.iter().zip(data) {
            dst.store(bytemuck::cast(x), SeqCst);
        }
        self.number.store(n, SeqCst);
        Ok(())
    }
    fn read(&self, n: u64, index: usize, fraction: f64) -> Option<Sample> {
        let before = self.generation.load(SeqCst);
        if self.number.load(SeqCst) != n {
            return None;
        }
        let cells = self.data.get()?;
        let a: Stereo = bytemuck::cast(cells[index].load(SeqCst));
        let value = if fraction == 0. {
            a.map(f64::from)
        } else {
            blend(a, bytemuck::cast(cells[index + 1].load(SeqCst)), fraction)
        };
        // A reinstalled page always has identical bytes. A generation
        // counter also detects A -> B -> A with a B sample in the middle.
        (self.number.load(SeqCst) == n && self.generation.load(SeqCst) == before).then_some(value)
    }
}

pub(super) struct Disk {
    file: Mutex<File>,
    len: u64,
    rate: u32,
}
struct Cursor {
    mapping: Option<Mapping>,
    len: u64,
    source: Arc<Disk>,
    heads: [Page; HEADS],
    rolling: [Page; ROLL],
    wanted: AtomicU64,
    loaded: AtomicU64,
    loaded_pages: AtomicU64,
    lookahead: AtomicU64,
    #[cfg(feature = "devices")]
    worker: Arc<Service>,
    service: Mutex<()>,
}

impl Cursor {
    fn read(&self, pos: u64) -> Option<Sample> {
        let n = pos / PAGE as u64;
        let i = pos as usize % PAGE;
        let (i, fraction) = match self.mapping {
            Some(map) => (2 * i, map.clock.position(map.first_age + pos).fract()),
            None => (i, 0.),
        };
        if self.wanted.load(SeqCst) != n {
            self.wanted.store(n, SeqCst);
        }
        self.rolling[n as usize % ROLL]
            .read(n, i, fraction)
            .or_else(|| self.heads.iter().find_map(|p| p.read(n, i, fraction)))
    }
    fn service_demand(&self) -> Result<()> {
        let wanted = self.wanted.load(SeqCst);
        let loaded = self.loaded.load(SeqCst);
        if wanted == EMPTY
            || (wanted == loaded && self.loaded_pages.load(SeqCst) == self.lookahead.load(SeqCst))
        {
            return Ok(());
        }
        // A sequential fill has a spare slot. All pages in the published
        // window stay readable while the next page is being loaded.
        if loaded != EMPTY && (wanted == loaded || wanted == loaded + 1) {
            return self.fill(wanted);
        }
        // Invalidate before sampling the demand again. A renderer that
        // has published n and then sees a completed fill can rely on its
        // rolling pages: no older, incompatible fill is still in flight.
        self.loaded.store(EMPTY, SeqCst);
        self.fill(self.wanted.load(SeqCst))
    }
    fn fill(&self, n: u64) -> Result<()> {
        let width = self.lookahead.load(SeqCst);
        if n >= self.len.div_ceil(PAGE as u64)
            || (self.loaded.load(SeqCst) == n && self.loaded_pages.load(SeqCst) == width)
        {
            return Ok(());
        }
        let _guard = self.service.lock().unwrap();
        for k in n..(n + width).min(self.len.div_ceil(PAGE as u64)) {
            self.rolling[k as usize % ROLL].load(self, k)?;
        }
        self.loaded_pages.store(width, SeqCst);
        self.loaded.store(n, SeqCst);
        Ok(())
    }
}

// Moving an interval can reuse its disk cursor. Pin ownership, however,
// belongs to a particular event and applied route. Do not rely on pages
// left behind by a retired lease or held by a still speculative revision.
pub(super) struct Head {
    cursor: Arc<Cursor>,
    active: AtomicU64,
    hold: bool,
}

impl Head {
    // Convert a nonempty interval of hit ages to page coordinates. Intersect
    // with real source coverage, including a reverse entry from beyond EOF.
    fn window(&self, offset: u64, start: u64, end: u64) -> std::ops::Range<u64> {
        let c = &self.cursor;
        let span = if let Some(map) = c.mapping {
            start.saturating_sub(map.first_age)..end.saturating_sub(map.first_age)
        } else if self.hold {
            offset..offset.saturating_add(1)
        } else {
            offset.saturating_add(start)..offset.saturating_add(end)
        };
        span.start..span.end.min(c.len)
    }
}

#[cfg(all(test, feature = "devices"))]
impl Head {
    pub(super) fn delay_pages(&self) -> std::sync::MutexGuard<'_, ()> {
        self.cursor.service.lock().unwrap()
    }
}

#[cfg(feature = "devices")]
impl Event {
    pub(super) fn device_ready(&self, pos: u64, span: u64, burst: usize) -> bool {
        let Sound::Stream(head) = &self.sound else {
            return true;
        };
        let c = &head.cursor;
        let age = pos - self.start;
        let window = head.window(self.offset, age, age + span.min(self.stop - pos));
        if window.is_empty() || c.worker.failed.load(SeqCst) {
            // EOF is valid zero extension. A failed service is terminal:
            // leave exact fault-frame reporting to the normal sample path.
            return true;
        }
        let first = window.start / PAGE as u64;
        let last = (window.end - 1) / PAGE as u64;
        c.lookahead
            .fetch_max((1 + burst.div_ceil(PAGE)) as u64, SeqCst);
        c.wanted.store(first, SeqCst);
        let loaded = c.loaded.load(SeqCst);
        let active = head.active.load(SeqCst);
        (first..=last).all(|n| {
            if n >= loaded
                && n - loaded < (ROLL - 1) as u64
                && c.rolling[n as usize % ROLL].number.load(SeqCst) == n
            {
                return true;
            }
            let mut mask = active;
            while mask != 0 {
                let i = mask.trailing_zeros() as usize;
                if c.heads[i].number.load(SeqCst) == n {
                    return true;
                }
                mask &= mask - 1;
            }
            false
        })
    }
}

#[derive(Default)]
pub(super) struct Pins {
    head: Option<Arc<Head>>,
    mask: u64,
}
impl Drop for Pins {
    fn drop(&mut self) {
        if let Some(head) = &self.head {
            while self.mask != 0 {
                let i = self.mask.trailing_zeros() as usize;
                head.cursor.heads[i].users.fetch_sub(1, SeqCst);
                self.mask &= self.mask - 1;
            }
        }
    }
}
impl Pins {
    pub fn activate(&self) {
        if let Some(head) = &self.head {
            head.active.store(self.mask, SeqCst);
        }
    }
    pub fn reserve(
        &mut self,
        event: &Event,
        visits: &[[u64; 2]],
        frame: u64,
        burst: usize,
    ) -> Result<()> {
        let Sound::Stream(stream) = &event.sound else {
            return Ok(());
        };
        self.head = Some(stream.clone());
        let c = &stream.cursor;
        let mut pages = BTreeSet::new();
        let mut ahead = BTreeSet::new();
        let mut head = |pos: u64, stop: u64| -> Result<()> {
            if (event.start..stop).contains(&pos) {
                let window = stream.window(event.offset, pos - event.start, stop - event.start);
                if window.is_empty() {
                    return Ok(());
                }
                let n = window.start / PAGE as u64;
                pages.insert(n);
                if n + 1 < c.len.div_ceil(PAGE as u64) && !stream.hold {
                    pages.insert(n + 1);
                }
                ensure!(
                    pages.len() <= JUMP_PAGES,
                    "too many distinct streamed jump pages"
                );
                let count = (burst as u64).min(window.end - window.start);
                let last = (window.start + count - 1) / PAGE as u64;
                ahead.extend(n + 2..=last);
            }
            Ok(())
        };
        head(frame, event.stop)?;
        for &[a, b] in visits {
            head(a.max(event.start), b.min(event.stop))?;
        }
        pages.extend(ahead);
        c.lookahead
            .fetch_max((1 + burst.div_ceil(PAGE)) as u64, SeqCst);
        for n in pages {
            let i = c
                .heads
                .iter()
                .position(|p| p.number.load(SeqCst) == n)
                .or_else(|| c.heads.iter().position(|p| p.users.load(SeqCst) == 0))
                .context("streamed seeks pending; retry after application")?;
            c.heads[i].load(c, n)?;
            c.heads[i].users.fetch_add(1, SeqCst);
            self.mask |= 1 << i;
        }
        Ok(())
    }
}

pub(super) enum Sound {
    Pcm(Arc<[Stereo]>, Option<Box<SampleClock>>),
    Stream(Arc<Head>),
    Voice(Arc<dyn Voice>),
}
impl Sound {
    pub fn sample(&self, age: u64, offset: u64) -> Option<Sample> {
        match self {
            Self::Pcm(x, None) => Some(if age < (x.len() as u64).saturating_sub(offset) {
                x[(age + offset) as usize].map(f64::from)
            } else {
                [0.; 2]
            }),
            Self::Pcm(data, Some(clock)) => {
                let x = clock.position(age);
                if !(0.0..=clock.last).contains(&x) {
                    return Some([0.; 2]);
                }
                let a = data[x as usize];
                Some(if x.fract() == 0. {
                    a.map(f64::from)
                } else {
                    blend(a, data[x as usize + 1], x.fract())
                })
            }
            Self::Voice(v) => Some(v.sample(age + offset).map(f64::from)),
            Self::Stream(head) => {
                let window = head.window(offset, age, age + 1);
                if window.is_empty() {
                    Some([0.; 2])
                } else {
                    head.cursor.read(window.start)
                }
            }
        }
    }
}
enum Asset {
    Pcm(Arc<[Stereo]>, u32),
    File(Arc<Disk>),
}
type Streams = BTreeMap<u64, Arc<Event>>;
pub(super) type Leases = Arc<BTreeMap<u64, Arc<Pins>>>;

#[derive(Default)]
struct Service {
    cursors: Mutex<Vec<Weak<Cursor>>>,
    quit: AtomicBool,
    failed: AtomicBool,
}
pub(super) struct Bank {
    rate: u32,
    resident: usize,
    assets: BTreeMap<u64, Asset>,
    streams: Streams,
    leases: Leases,
    background: bool,
    service: Arc<Service>,
    worker: Option<JoinHandle<()>>,
}

impl Bank {
    pub fn new(rate: u32, background: bool) -> Self {
        Self {
            rate,
            resident: 0,
            assets: BTreeMap::new(),
            streams: Streams::new(),
            leases: Leases::default(),
            background,
            service: Arc::default(),
            worker: None,
        }
    }
    fn check(&self, id: u64) -> Result<()> {
        ensure!(
            !self.assets.contains_key(&id) && self.assets.len() < 4096,
            "duplicate media id or media budget exhausted"
        );
        Ok(())
    }
    pub fn pcm(&mut self, id: u64, data: Vec<Stereo>) -> Result<()> {
        self.check(id)?;
        ensure!(
            !data.is_empty()
                && data.len() <= RESIDENT - self.resident
                && data.iter().copied().all(finite),
            "empty, non-finite or excessive PCM"
        );
        self.resident += data.len();
        self.assets.insert(id, Asset::Pcm(data.into(), self.rate));
        Ok(())
    }
    pub fn duration(&self, id: u64) -> Result<u64> {
        let (frames, rate) = match self.assets.get(&id).context("unknown media")? {
            Asset::Pcm(pcm, rate) => (pcm.len() as u64, *rate),
            Asset::File(disk) => (disk.len, disk.rate),
        };
        Ok((frames * self.rate as u64).div_ceil(rate as u64))
    }
    pub fn wav(&mut self, id: u64, path: &Path) -> Result<u64> {
        self.check(id)?;
        let mut reader = crate::wave::Wave::open(path)?;
        let channels = reader.channels;
        ensure!(matches!(channels, 1 | 2), "expected mono or stereo WAV");
        let rate = reader.rate as u32;
        let len = reader.frames as u64;
        if reader.frames <= 262144 && reader.frames <= RESIDENT - self.resident {
            let mut pcm = Vec::with_capacity(reader.frames);
            reader.stream(0, reader.frames, |samples| {
                pcm.extend(
                    samples
                        .chunks_exact(channels)
                        .map(|x| [x[0], x[channels - 1]]),
                );
                Ok(())
            })?;
            self.resident += pcm.len();
            self.assets.insert(id, Asset::Pcm(pcm.into(), rate));
        } else {
            ensure!(
                self.assets
                    .values()
                    .filter(|a| matches!(a, Asset::File(_)))
                    .count()
                    < 128,
                "streaming file limit exceeded"
            );
            let mut file = BufWriter::new(tempfile::tempfile()?);
            reader.stream(0, reader.frames, |samples| {
                if channels == 2 {
                    file.write_all(bytemuck::cast_slice(samples))?;
                } else {
                    for &x in samples {
                        file.write_all(bytemuck::bytes_of(&[x, x]))?;
                    }
                }
                Ok(())
            })?;
            self.assets.insert(
                id,
                Asset::File(Arc::new(Disk {
                    file: Mutex::new(file.into_inner()?),
                    len,
                    rate,
                })),
            );
        }
        Ok(len)
    }
    fn cursor(
        &mut self,
        id: u64,
        source: Arc<Disk>,
        clock: Option<SampleClock>,
    ) -> Result<Arc<Cursor>> {
        // A moved hit can reuse its pages. A different mapping must never
        // overwrite the taps still being used by the previous revision.
        if let Some(event) = self.streams.get(&id) {
            if let Sound::Stream(head) = &event.sound {
                let c = &head.cursor;
                if Arc::ptr_eq(&c.source, &source) && c.mapping.map(|m| m.clock) == clock {
                    return Ok(c.clone());
                }
            }
        }
        let shared = self.service.clone();
        ensure!(!shared.failed.load(SeqCst), "WAV page worker failed");
        if self.background && self.worker.is_none() {
            let service = shared.clone();
            self.worker = Some(thread::Builder::new().name("philoop-pages".into()).spawn(
                move || {
                    while !service.quit.load(SeqCst) {
                        let work = service.cursors.lock().unwrap().clone();
                        for c in work.iter().filter_map(Weak::upgrade) {
                            if c.service_demand().is_err() {
                                service.failed.store(true, SeqCst);
                                return;
                            }
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                },
            )?);
        }
        let (mapping, len) = if let Some(clock) = clock {
            let [first_age, end] = clock.active(0, u64::MAX);
            (Some(Mapping { clock, first_age }), end - first_age)
        } else {
            (None, source.len)
        };
        let c = Arc::new(Cursor {
            mapping,
            len,
            source,
            heads: std::array::from_fn(|_| Page::new()),
            rolling: std::array::from_fn(|_| Page::new()),
            wanted: AtomicU64::new(EMPTY),
            loaded: AtomicU64::new(EMPTY),
            loaded_pages: AtomicU64::new(3),
            lookahead: AtomicU64::new(3),
            #[cfg(feature = "devices")]
            worker: shared.clone(),
            service: Mutex::new(()),
        });
        let mut list = shared.cursors.lock().unwrap();
        list.retain(|w| w.strong_count() > 0);
        ensure!(list.len() < STREAMS * 2, "stream cache admission exhausted");
        list.push(Arc::downgrade(&c));
        Ok(c)
    }
    fn media(&mut self, hit: u64, id: u64, offset: u64, speed: f64) -> Result<Sound> {
        ensure!(speed.is_finite(), "non-finite playback speed");
        let clock = |rate: u32, frames| {
            (rate != self.rate || speed != 1.)
                .then(|| SampleClock::new(offset, speed, rate as usize, self.rate as usize, frames))
        };
        Ok(match self.assets.get(&id).context("unknown media")? {
            Asset::Pcm(x, rate) => {
                Sound::Pcm(x.clone(), clock(*rate, x.len() as u64).map(Box::new))
            }
            Asset::File(x) => {
                // A hold needs only one ordinary source frame.
                let hold = speed == 0.;
                let mapping = if hold { None } else { clock(x.rate, x.len) };
                Sound::Stream(Arc::new(Head {
                    cursor: self.cursor(hit, x.clone(), mapping)?,
                    active: AtomicU64::new(0),
                    hold,
                }))
            }
        })
    }
    pub fn resolve(&mut self, bus: usize, h: Hit) -> Result<Arc<Event>> {
        let dur = h.stop.saturating_sub(h.start);
        ensure!(
            dur > 0
                && h.fade_in != 1
                && h.fade_out != 1
                && h.fade_in <= dur
                && h.fade_out <= dur - h.fade_in
                && h.release <= dur
                && finite(h.level),
            "invalid interval, fades, release or level"
        );
        let sound = match h.source {
            Source::Voice(v) => {
                h.offset
                    .checked_add(dur - 1)
                    .context("source offset overflow")?;
                Sound::Voice(v)
            }
            Source::Media(id) => self.media(h.id, id, h.offset, 1.)?,
            Source::Varispeed { media, speed } => self.media(h.id, media, h.offset, speed)?,
        };
        let resampled = match &sound {
            Sound::Stream(head) => head.hold || head.cursor.mapping.is_some(),
            Sound::Pcm(_, clock) => clock.is_some(),
            Sound::Voice(_) => false,
        };
        Ok(Arc::new(Event {
            resampled,
            bus,
            start: h.start,
            stop: h.stop,
            offset: h.offset,
            fade_in: h.fade_in,
            fade_out: h.fade_out,
            release: h.release,
            level: h.level,
            sound,
        }))
    }

    pub fn stage(&self, delta: &BTreeMap<u64, Option<Arc<Event>>>) -> Result<Option<Streams>> {
        let mut staged = None;
        for (&id, e) in delta {
            if e.as_ref()
                .is_some_and(|e| matches!(e.sound, Sound::Stream(_)))
            {
                staged
                    .get_or_insert_with(|| self.streams.clone())
                    .insert(id, e.clone().unwrap());
            } else if self.streams.contains_key(&id) {
                staged
                    .get_or_insert_with(|| self.streams.clone())
                    .remove(&id);
            }
        }
        let Some(streams) = staged else {
            return Ok(None);
        };
        ensure!(streams.len() <= STREAMS, "too many streamed intervals");
        Ok(Some(streams))
    }
    pub fn leases(&self) -> Leases {
        self.leases.clone()
    }
    pub fn prepare(
        &self,
        streams: &Streams,
        delta: &BTreeMap<u64, Option<Arc<Event>>>,
        visits: &[[u64; 2]],
        frame: u64,
        burst: usize,
    ) -> Result<Leases> {
        // Preserve unrelated cursors and pinned pages. Only changed read
        // heads need I/O, even when several visits are in flight.
        let mut leases = (*self.leases).clone();
        for id in delta.keys() {
            if let Some(e) = streams.get(id) {
                let mut pins = Pins::default();
                pins.reserve(e, visits, frame, burst)?;
                // Changed events have a private head until publication.
                pins.activate();
                leases.insert(*id, Arc::new(pins));
            } else {
                leases.remove(id);
            }
        }
        Ok(Arc::new(leases))
    }
    pub fn commit(&mut self, streams: Option<Streams>, leases: Option<Leases>) {
        if let Some(s) = streams {
            self.streams = s;
        }
        if let Some(p) = leases {
            self.leases = p;
        }
    }
    pub fn prime_checked(
        &self,
        visits: &[[u64; 2]],
        frame: u64,
        burst: usize,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Leases> {
        let mut leases = BTreeMap::new();
        for (&id, e) in &self.streams {
            ensure!(!cancelled(), "selection start cancelled");
            let mut pins = Pins::default();
            pins.reserve(e, visits, frame, burst)?;
            leases.insert(id, Arc::new(pins));
        }
        Ok(Arc::new(leases))
    }
    // Independent read heads over the same immutable spooled files. Priming
    // cannot evict a live cursor's pages or redirect its demand.
    pub fn fork(&self, timeline: &mut Timeline) -> Result<Self> {
        let mut copy = Self::new(self.rate, false);
        for (&id, event) in &self.streams {
            let Sound::Stream(head) = &event.sound else {
                unreachable!()
            };
            let c = &head.cursor;
            let stream = Arc::new(Head {
                cursor: copy.cursor(id, c.source.clone(), c.mapping.map(|m| m.clock))?,
                active: AtomicU64::new(0),
                hold: head.hold,
            });
            let e = Arc::new(Event {
                sound: Sound::Stream(stream),
                ..**event
            });
            timeline.remove(id, event);
            timeline.put(id, e.clone());
            copy.streams.insert(id, e);
        }
        Ok(copy)
    }
    pub fn sync(&self, e: &Engine) -> Result<()> {
        if !e.state.playing {
            return Ok(());
        }
        self.sync_at(e.state.position, e.route.solo.as_ref(), &|| false)
    }
    pub fn sync_at(
        &self,
        pos: u64,
        solo: Option<&Arc<Event>>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<()> {
        let fill = |ev: &Event| -> Result<()> {
            if let Sound::Stream(head) = &ev.sound {
                let c = &head.cursor;
                if (ev.start..ev.stop).contains(&pos) {
                    let age = pos - ev.start;
                    let window = head.window(ev.offset, age, ev.stop - ev.start);
                    if !window.is_empty() {
                        c.fill(window.start / PAGE as u64)?;
                    }
                }
            }
            Ok(())
        };
        if let Some(solo) = solo {
            fill(solo)?;
        } else {
            for ev in self.streams.values() {
                ensure!(!cancelled(), "selection start cancelled");
                fill(ev)?;
            }
        }
        Ok(())
    }
}
impl Drop for Bank {
    fn drop(&mut self) {
        self.service.quit.store(true, SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
