//! Small immutable PCM and streaming PCM. Each long interval has its own
//! read head. Pin jump destinations before publication. Fetch sequential
//! pages independently of both the writer and the render thread.
use super::*;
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
// Up to four disjoint two-page destinations, each with at most three
// additional pages to cover an unaligned 16k device burst. Keep two
// generations. Storage is allocated lazily by the writer or page service.
const HEADS: usize = 40;
const _: () = assert!(HEADS <= u64::BITS as usize);
const ROLL: usize = 6;
const STREAMS: usize = 128;
const RESIDENT: usize = 32 * 1024 * 1024;
const EMPTY: u64 = u64::MAX;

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
    fn load(&self, source: &Disk, n: u64) -> Result<()> {
        if self.number.load(SeqCst) == n {
            return Ok(());
        }
        let first = n * PAGE as u64;
        let count = (source.len - first).min(PAGE as u64) as usize;
        let mut data = vec![[0f32; 2]; count];
        let mut f = source.file.lock().unwrap();
        f.seek(SeekFrom::Start(first * 8))?;
        f.read_exact(bytemuck::cast_slice_mut(&mut data))?;
        drop(f);
        self.number.store(EMPTY, SeqCst);
        self.generation.fetch_add(1, SeqCst);
        let cells = self
            .data
            .get_or_init(|| (0..PAGE).map(|_| AtomicU64::new(0)).collect());
        for (dst, x) in cells.iter().zip(data) {
            dst.store(bytemuck::cast(x), SeqCst);
        }
        self.number.store(n, SeqCst);
        Ok(())
    }
    fn read(&self, n: u64, index: usize) -> Option<Stereo> {
        let before = self.generation.load(SeqCst);
        if self.number.load(SeqCst) != n {
            return None;
        }
        let value = self.data.get()?[index].load(SeqCst);
        // A reinstalled page always has identical bytes. A generation
        // counter also detects A -> B -> A with a B sample in the middle.
        (self.number.load(SeqCst) == n && self.generation.load(SeqCst) == before)
            .then(|| bytemuck::cast(value))
    }
}

pub(super) struct Disk {
    file: Mutex<File>,
    len: u64,
}
struct Cursor {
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
    fn read(&self, pos: u64) -> Option<Stereo> {
        let n = pos / PAGE as u64;
        let i = pos as usize % PAGE;
        if self.wanted.load(SeqCst) != n {
            self.wanted.store(n, SeqCst);
        }
        self.rolling[n as usize % ROLL]
            .read(n, i)
            .or_else(|| self.heads.iter().find_map(|p| p.read(n, i)))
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
        if n >= self.source.len.div_ceil(PAGE as u64)
            || (self.loaded.load(SeqCst) == n && self.loaded_pages.load(SeqCst) == width)
        {
            return Ok(());
        }
        let _guard = self.service.lock().unwrap();
        for k in n..n + width {
            if k * PAGE as u64 >= self.source.len {
                break;
            }
            self.rolling[k as usize % ROLL].load(&self.source, k)?;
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
        let source = pos - self.start + self.offset;
        if source >= c.source.len || c.worker.failed.load(SeqCst) {
            // EOF is valid zero extension. A failed service is terminal:
            // leave exact fault-frame reporting to the normal sample path.
            return true;
        }
        let count = span.min(self.stop - pos).min(c.source.len - source);
        let first = source / PAGE as u64;
        let last = (source + count - 1) / PAGE as u64;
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
        let mut head = |pos: u64| {
            if (event.start..event.stop).contains(&pos)
                && pos - event.start + event.offset < c.source.len
            {
                let source = pos - event.start + event.offset;
                let n = source / PAGE as u64;
                pages.insert(n);
                if (n + 1) * (PAGE as u64) < c.source.len {
                    pages.insert(n + 1);
                }
                // A device can refill several blocks without giving the
                // service thread a turn. Cover only samples it can reach.
                let count = (burst as u64)
                    .min(event.stop - pos)
                    .min(c.source.len - source);
                let last = (source + count - 1) / PAGE as u64;
                ahead.extend(n + 2..=last);
            }
        };
        head(frame);
        for &[a, b] in visits {
            if a < event.stop && b > event.start {
                head(a.max(event.start));
            }
        }
        ensure!(
            pages.len() <= JUMP_PAGES,
            "too many distinct streamed jump pages"
        );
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
            c.heads[i].load(&c.source, n)?;
            c.heads[i].users.fetch_add(1, SeqCst);
            self.mask |= 1 << i;
        }
        Ok(())
    }
}

pub(super) enum Sound {
    Pcm(Arc<[Stereo]>),
    Stream(Arc<Head>),
    Voice(Arc<dyn Voice>),
}
impl Sound {
    pub fn sample(&self, pos: u64) -> Option<Stereo> {
        match self {
            Self::Pcm(x) => Some(if pos < x.len() as u64 {
                x[pos as usize]
            } else {
                [0.; 2]
            }),
            Self::Voice(v) => Some(v.sample(pos)),
            Self::Stream(head) => {
                let c = &head.cursor;
                if pos < c.source.len {
                    c.read(pos)
                } else {
                    Some([0.; 2])
                }
            }
        }
    }
}
enum Asset {
    Pcm(Arc<[Stereo]>),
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
        self.assets.insert(id, Asset::Pcm(data.into()));
        Ok(())
    }
    pub fn wav(&mut self, id: u64, path: &Path) -> Result<u64> {
        self.check(id)?;
        let mut reader = crate::wave::Wave::open(path)?;
        let channels = reader.channels;
        ensure!(
            matches!(channels, 1 | 2) && reader.rate == self.rate as usize,
            "expected mono or stereo WAV at session rate"
        );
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
            self.pcm(id, pcm)?;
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
                })),
            );
        }
        Ok(len)
    }
    fn cursor(&mut self, source: Arc<Disk>) -> Result<Arc<Cursor>> {
        let shared = self.service.clone();
        ensure!(!shared.failed.load(SeqCst), "WAV page worker failed");
        if self.background && self.worker.is_none() {
            let service = shared.clone();
            self.worker = Some(thread::Builder::new().name("airlathe-pages".into()).spawn(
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
        let c = Arc::new(Cursor {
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
    pub fn resolve(&mut self, bus: usize, h: Hit) -> Result<Arc<Event>> {
        let dur = h.stop.saturating_sub(h.start);
        ensure!(
            dur > 0
                && h.fade_in != 1
                && h.fade_out != 1
                && h.fade_in <= dur
                && h.fade_out <= dur - h.fade_in
                && finite(h.level),
            "invalid interval, fades or level"
        );
        h.offset
            .checked_add(dur - 1)
            .context("source offset overflow")?;
        let sound = match h.source {
            Source::Voice(v) => Sound::Voice(v),
            Source::Media(id) => match self.assets.get(&id).context("unknown media")? {
                Asset::Pcm(x) => Sound::Pcm(x.clone()),
                Asset::File(x) => {
                    let existing = self
                        .streams
                        .get(&h.id)
                        .and_then(|event| match &event.sound {
                            Sound::Stream(h) if Arc::ptr_eq(&h.cursor.source, x) => {
                                Some(h.cursor.clone())
                            }
                            _ => None,
                        });
                    let cursor = match existing {
                        Some(c) => c,
                        None => self.cursor(x.clone())?,
                    };
                    Sound::Stream(Arc::new(Head {
                        cursor,
                        active: AtomicU64::new(0),
                    }))
                }
            },
        };
        Ok(Arc::new(Event {
            bus,
            start: h.start,
            stop: h.stop,
            offset: h.offset,
            fade_in: h.fade_in,
            fade_out: h.fade_out,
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
    pub fn prime(&self, visits: &[[u64; 2]], frame: u64, burst: usize) -> Result<Leases> {
        let mut leases = BTreeMap::new();
        for (&id, e) in &self.streams {
            let mut pins = Pins::default();
            pins.reserve(e, visits, frame, burst)?;
            leases.insert(id, Arc::new(pins));
        }
        Ok(Arc::new(leases))
    }
    pub fn sync(&self, e: &Engine) -> Result<()> {
        if !e.state.playing {
            return Ok(());
        }
        let pos = e.state.position;
        let fill = |ev: &Event| -> Result<()> {
            if let Sound::Stream(head) = &ev.sound {
                let c = &head.cursor;
                if (ev.start..ev.stop).contains(&pos) {
                    c.fill((pos - ev.start + ev.offset) / PAGE as u64)?;
                }
            }
            Ok(())
        };
        if let Some(solo) = &e.route.solo {
            fill(solo)?;
        } else {
            for ev in self.streams.values() {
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
