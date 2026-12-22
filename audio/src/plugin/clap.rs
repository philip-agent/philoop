//! Pure-Rust CLAP 1.x host supporting instruments, effects, MIDI/notes,
//! transport, formatted parameters, state persistence, presets, and GUI hooks.
use super::{
    AudioPortInfo, GuiSize, NativeWindow, NotePortInfo, ParamInfo, PluginCapabilities,
    PluginCategory, PluginDescriptor, PluginEvent, PluginFormat, PluginInstance, PresetInfo,
    ProcessMode, TransportInfo, MAX_STATE,
};
use anyhow::{bail, ensure, Context, Result};
use clap_sys::{
    audio_buffer::clap_audio_buffer,
    entry::clap_plugin_entry,
    events::*,
    ext::{
        audio_ports::*, gui::*, latency::*, log::*, note_ports::*, params::*, preset_load::*,
        render::*, state::*, tail::*, thread_check::*,
    },
    factory::{plugin_factory::*, preset_discovery::*},
    fixedpoint::{CLAP_BEATTIME_FACTOR, CLAP_SECTIME_FACTOR},
    host::clap_host,
    plugin::{clap_plugin, clap_plugin_descriptor},
    plugin_features::{CLAP_PLUGIN_FEATURE_AUDIO_EFFECT, CLAP_PLUGIN_FEATURE_INSTRUMENT},
    process::clap_process,
    stream::*,
    version::CLAP_VERSION,
};
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, LazyLock, Mutex, Weak,
    },
    thread::ThreadId,
};

struct HostState {
    main_thread: Mutex<ThreadId>,
    audio_thread: Mutex<Option<ThreadId>>,
    restart: AtomicBool,
    callback: AtomicBool,
    flush_params: AtomicBool,
    rescan_params: AtomicBool,
    latency_changed: AtomicBool,
    tail_changed: AtomicBool,
    state_dirty: AtomicBool,
    gui_closed: AtomicBool,
    gui_resize_w: AtomicU32,
    gui_resize_h: AtomicU32,
}

impl HostState {
    fn new() -> Self {
        Self {
            main_thread: Mutex::new(std::thread::current().id()),
            audio_thread: Mutex::new(None),
            restart: AtomicBool::new(false),
            callback: AtomicBool::new(false),
            flush_params: AtomicBool::new(false),
            rescan_params: AtomicBool::new(false),
            latency_changed: AtomicBool::new(false),
            tail_changed: AtomicBool::new(false),
            state_dirty: AtomicBool::new(false),
            gui_closed: AtomicBool::new(false),
            gui_resize_w: AtomicU32::new(0),
            gui_resize_h: AtomicU32::new(0),
        }
    }
}

unsafe fn host_state(host: *const clap_host) -> &'static HostState {
    &*(*host).host_data.cast::<HostState>()
}

unsafe extern "C" fn host_request_restart(h: *const clap_host) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).restart.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_request_process(_: *const clap_host) {}

unsafe extern "C" fn host_request_callback(h: *const clap_host) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).callback.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_params_rescan(h: *const clap_host, _flags: clap_param_rescan_flags) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).rescan_params.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_params_clear(_: *const clap_host, _: u32, _: clap_param_clear_flags) {}

unsafe extern "C" fn host_params_request_flush(h: *const clap_host) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).flush_params.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_is_main_thread(h: *const clap_host) -> bool {
    if h.is_null() || (*h).host_data.is_null() {
        return true;
    }
    host_state(h)
        .main_thread
        .lock()
        .map(|id| *id == std::thread::current().id())
        .unwrap_or(true)
}

unsafe extern "C" fn host_is_audio_thread(h: *const clap_host) -> bool {
    if h.is_null() || (*h).host_data.is_null() {
        return false;
    }
    host_state(h)
        .audio_thread
        .lock()
        .map(|id| *id == Some(std::thread::current().id()))
        .unwrap_or(false)
}

unsafe extern "C" fn host_latency_changed(h: *const clap_host) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).latency_changed.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_tail_changed(h: *const clap_host) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).tail_changed.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_state_mark_dirty(h: *const clap_host) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).state_dirty.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_log(_: *const clap_host, _: clap_log_severity, _: *const c_char) {}

unsafe extern "C" fn host_note_ports_dialects(_: *const clap_host) -> clap_note_dialect {
    CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI
}

unsafe extern "C" fn host_note_ports_rescan(_: *const clap_host, _: u32) {}

unsafe extern "C" fn host_gui_resize_hints_changed(_: *const clap_host) {}

unsafe extern "C" fn host_gui_request_resize(h: *const clap_host, width: u32, height: u32) -> bool {
    if h.is_null() || (*h).host_data.is_null() {
        return false;
    }
    let st = host_state(h);
    st.gui_resize_w.store(width, Ordering::Release);
    st.gui_resize_h.store(height, Ordering::Release);
    true
}

unsafe extern "C" fn host_gui_request_show(_: *const clap_host) -> bool {
    true
}

unsafe extern "C" fn host_gui_request_hide(_: *const clap_host) -> bool {
    true
}

unsafe extern "C" fn host_gui_closed(h: *const clap_host, _was_destroyed: bool) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).gui_closed.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_preset_on_error(
    _: *const clap_host,
    _: clap_preset_discovery_location_kind,
    _: *const c_char,
    _: *const c_char,
    _: i32,
    _: *const c_char,
) {
}

unsafe extern "C" fn host_preset_loaded(
    h: *const clap_host,
    _: clap_preset_discovery_location_kind,
    _: *const c_char,
    _: *const c_char,
) {
    if !h.is_null() && !(*h).host_data.is_null() {
        host_state(h).state_dirty.store(true, Ordering::Release);
    }
}

static HOST_PARAMS: clap_host_params = clap_host_params {
    rescan: Some(host_params_rescan),
    clear: Some(host_params_clear),
    request_flush: Some(host_params_request_flush),
};

static HOST_THREAD_CHECK: clap_host_thread_check = clap_host_thread_check {
    is_main_thread: Some(host_is_main_thread),
    is_audio_thread: Some(host_is_audio_thread),
};

static HOST_LATENCY: clap_host_latency = clap_host_latency {
    changed: Some(host_latency_changed),
};

static HOST_TAIL: clap_host_tail = clap_host_tail {
    changed: Some(host_tail_changed),
};

static HOST_STATE_EXT: clap_host_state = clap_host_state {
    mark_dirty: Some(host_state_mark_dirty),
};

static HOST_LOG: clap_host_log = clap_host_log {
    log: Some(host_log),
};

static HOST_NOTE_PORTS: clap_host_note_ports = clap_host_note_ports {
    supported_dialects: Some(host_note_ports_dialects),
    rescan: Some(host_note_ports_rescan),
};

static HOST_GUI: clap_host_gui = clap_host_gui {
    resize_hints_changed: Some(host_gui_resize_hints_changed),
    request_resize: Some(host_gui_request_resize),
    request_show: Some(host_gui_request_show),
    request_hide: Some(host_gui_request_hide),
    closed: Some(host_gui_closed),
};

static HOST_PRESET_LOAD: clap_host_preset_load = clap_host_preset_load {
    on_error: Some(host_preset_on_error),
    loaded: Some(host_preset_loaded),
};

unsafe extern "C" fn host_get_extension(
    _host: *const clap_host,
    extension_id: *const c_char,
) -> *const c_void {
    if extension_id.is_null() {
        return ptr::null();
    }
    let id = CStr::from_ptr(extension_id);
    if id == CLAP_EXT_PARAMS {
        ptr::from_ref(&HOST_PARAMS).cast()
    } else if id == CLAP_EXT_THREAD_CHECK {
        ptr::from_ref(&HOST_THREAD_CHECK).cast()
    } else if id == CLAP_EXT_LATENCY {
        ptr::from_ref(&HOST_LATENCY).cast()
    } else if id == CLAP_EXT_TAIL {
        ptr::from_ref(&HOST_TAIL).cast()
    } else if id == CLAP_EXT_STATE {
        ptr::from_ref(&HOST_STATE_EXT).cast()
    } else if id == CLAP_EXT_LOG {
        ptr::from_ref(&HOST_LOG).cast()
    } else if id == CLAP_EXT_NOTE_PORTS {
        ptr::from_ref(&HOST_NOTE_PORTS).cast()
    } else if id == CLAP_EXT_GUI {
        ptr::from_ref(&HOST_GUI).cast()
    } else if id == CLAP_EXT_PRESET_LOAD || id == CLAP_EXT_PRESET_LOAD_COMPAT {
        ptr::from_ref(&HOST_PRESET_LOAD).cast()
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn read_state(s: *const clap_istream, dst: *mut c_void, count: u64) -> i64 {
    let bytes = &mut *(*s).ctx.cast::<&[u8]>();
    let n = bytes.len().min(count.min(MAX_STATE as u64) as usize);
    if n > 0 {
        ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), n);
        *bytes = &bytes[n..];
    }
    n as i64
}

#[derive(Default)]
struct StateWriter {
    bytes: Vec<u8>,
    overflow: bool,
}

unsafe extern "C" fn write_state(s: *const clap_ostream, src: *const c_void, count: u64) -> i64 {
    let state = &mut *(*s).ctx.cast::<StateWriter>();
    if count > (MAX_STATE - state.bytes.len()) as u64 {
        state.overflow = true;
        return -1;
    }
    if count > 0 {
        state
            .bytes
            .extend_from_slice(std::slice::from_raw_parts(src.cast(), count as usize));
    }
    count as i64
}

enum ClapEvent {
    Note(clap_event_note),
    Midi(clap_event_midi),
    Param(clap_event_param_value),
}

impl ClapEvent {
    fn time(&self) -> u32 {
        match self {
            Self::Note(e) => e.header.time,
            Self::Midi(e) => e.header.time,
            Self::Param(e) => e.header.time,
        }
    }
    fn header_ptr(&self) -> *const clap_event_header {
        match self {
            Self::Note(e) => ptr::from_ref(&e.header),
            Self::Midi(e) => ptr::from_ref(&e.header),
            Self::Param(e) => ptr::from_ref(&e.header),
        }
    }
}

/// The host's transport as CLAP's `clap_event_transport` gives it: tempo,
/// beats and seconds timelines, bar and time signature, playing, recording
/// and the loop, in CLAP's fixed point.
fn clap_transport(t: &TransportInfo, sample_rate: f64) -> clap_event_transport {
    let beats = |ppq: f64| (ppq * CLAP_BEATTIME_FACTOR as f64).round() as i64;
    let seconds = |sample: i64| {
        let s = if sample_rate > 0.0 {
            sample as f64 / sample_rate
        } else {
            0.0
        };
        (s * CLAP_SECTIME_FACTOR as f64).round() as i64
    };
    let mut flags = CLAP_TRANSPORT_HAS_TEMPO
        | CLAP_TRANSPORT_HAS_BEATS_TIMELINE
        | CLAP_TRANSPORT_HAS_SECONDS_TIMELINE
        | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
    if t.playing {
        flags |= CLAP_TRANSPORT_IS_PLAYING;
    }
    if t.recording {
        flags |= CLAP_TRANSPORT_IS_RECORDING;
    }
    if t.looping.is_some() {
        flags |= CLAP_TRANSPORT_IS_LOOP_ACTIVE;
    }
    let looped = t.looping.unwrap_or(super::LoopRange {
        start_sample: 0,
        end_sample: 0,
        start_ppq: 0.0,
        end_ppq: 0.0,
    });
    clap_event_transport {
        header: clap_event_header {
            size: size_of::<clap_event_transport>() as u32,
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: CLAP_EVENT_TRANSPORT,
            flags: 0,
        },
        flags,
        song_pos_beats: beats(t.ppq_pos),
        song_pos_seconds: seconds(t.sample_pos),
        tempo: t.tempo,
        tempo_inc: 0.0,
        loop_start_beats: beats(looped.start_ppq),
        loop_end_beats: beats(looped.end_ppq),
        loop_start_seconds: seconds(looped.start_sample),
        loop_end_seconds: seconds(looped.end_sample),
        bar_start: beats(t.bar_start_ppq),
        bar_number: t.bar_number,
        tsig_num: t.time_sig_num.clamp(1, u16::MAX as i32) as u16,
        tsig_denom: t.time_sig_den.clamp(1, u16::MAX as i32) as u16,
    }
}

unsafe extern "C" fn in_event_count(list: *const clap_input_events) -> u32 {
    let events = &*(*list).ctx.cast::<Vec<ClapEvent>>();
    events.len() as u32
}

unsafe extern "C" fn in_event_get(
    list: *const clap_input_events,
    i: u32,
) -> *const clap_event_header {
    let events = &*(*list).ctx.cast::<Vec<ClapEvent>>();
    events
        .get(i as usize)
        .map_or(ptr::null(), ClapEvent::header_ptr)
}

unsafe extern "C" fn out_event_push(
    list: *const clap_output_events,
    header: *const clap_event_header,
) -> bool {
    if list.is_null() || (*list).ctx.is_null() || header.is_null() {
        return false;
    }
    let out = &mut *(*list).ctx.cast::<Vec<PluginEvent>>();
    let h = &*header;
    if h.space_id == CLAP_CORE_EVENT_SPACE_ID
        && h.type_ == CLAP_EVENT_PARAM_VALUE
        && h.size as usize >= size_of::<clap_event_param_value>()
    {
        let ev = &*header.cast::<clap_event_param_value>();
        out.push(PluginEvent::ParamChange {
            frame: ev.header.time,
            id: ev.param_id,
            value: ev.value,
        });
    }
    true
}

struct AudioBuses {
    widths: Vec<usize>,
    main_channels: usize,
    total_channels: usize,
    block: usize,
    planes: Vec<*mut f32>,
    data: Vec<f32>,
    buffers: Vec<clap_audio_buffer>,
}

impl AudioBuses {
    fn from_ports(ports: &[AudioPortInfo], block: usize) -> Result<Self> {
        let widths: Vec<usize> = ports.iter().map(|p| p.channels as usize).collect();
        let main_channels = ports.first().map_or(0, |p| p.channels as usize);
        let total_channels: usize = widths.iter().sum();
        let len = total_channels
            .checked_mul(block)
            .context("CLAP audio layout too large")?;
        Ok(Self {
            widths,
            main_channels,
            total_channels,
            block,
            planes: Vec::with_capacity(total_channels),
            data: vec![0.0; len],
            buffers: Vec::with_capacity(ports.len()),
        })
    }

    fn bind(&mut self) {
        self.planes.clear();
        if self.block > 0 && self.total_channels > 0 {
            self.planes
                .extend(self.data.chunks_mut(self.block).map(|s| s.as_mut_ptr()));
        }
        self.buffers.clear();
        let mut planes = self.planes.as_mut_slice();
        for &width in &self.widths {
            let (bus, rest) = planes.split_at_mut(width);
            planes = rest;
            self.buffers.push(clap_audio_buffer {
                data32: bus.as_mut_ptr(),
                data64: ptr::null_mut(),
                channel_count: width as u32,
                latency: 0,
                constant_mask: 0,
            });
        }
    }
}

fn c_chars_to_string(field: &[c_char]) -> String {
    let bytes = bytemuck::cast_slice(field);
    String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap()).into_owned()
}

unsafe fn c_ptr_to_string(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        CStr::from_ptr(s).to_string_lossy().into_owned()
    }
}

unsafe fn descriptor_features(desc: &clap_plugin_descriptor) -> Vec<String> {
    let mut features = Vec::new();
    if !desc.features.is_null() {
        let mut ptr = desc.features;
        while !(*ptr).is_null() && features.len() < 128 {
            features.push(c_ptr_to_string(*ptr));
            ptr = ptr.add(1);
        }
    }
    features
}

static MODULES: LazyLock<Mutex<BTreeMap<PathBuf, Weak<Module>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

struct Module {
    key: PathBuf,
    _library: libloading::Library,
    entry: *const clap_plugin_entry,
    deinit: unsafe extern "C" fn(),
}

// SAFETY: OS shared library handle and immutable `clap_plugin_entry` pointer
// live until Drop, serialized by `MODULES`.
unsafe impl Send for Module {}
unsafe impl Sync for Module {}

impl Drop for Module {
    fn drop(&mut self) {
        let mut cache = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { (self.deinit)() };
        if cache
            .get(&self.key)
            .is_some_and(|weak| weak.strong_count() == 0)
        {
            cache.remove(&self.key);
        }
    }
}

impl Module {
    fn load(path: &Path) -> Result<Arc<Self>> {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut cache = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.get(&key).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        let path_str = path.to_str().context("invalid CLAP module path")?;
        let c_path = CString::new(path_str)?;
        unsafe {
            let lib = libloading::Library::new(path)
                .with_context(|| format!("failed to load CLAP binary {}", path.display()))?;
            let entry_ptr = *lib.get::<*const clap_plugin_entry>(b"clap_entry\0")?;
            let entry = entry_ptr.as_ref().context("missing CLAP clap_entry")?;
            let deinit = entry.deinit.context("missing CLAP deinit")?;
            ensure!(
                entry.clap_version.major == 1
                    && entry.init.context("missing CLAP init")?(c_path.as_ptr()),
                "CLAP module initialization failed"
            );
            let module = Arc::new(Self {
                key: key.clone(),
                _library: lib,
                entry: entry_ptr,
                deinit,
            });
            cache.insert(key, Arc::downgrade(&module));
            Ok(module)
        }
    }
}

/// Persistent CLAP 1.x plugin instance (instrument or effect).
pub struct ClapPlugin {
    descriptor: PluginDescriptor,
    plugin: *const clap_plugin,
    destroy: unsafe extern "C" fn(*const clap_plugin),
    active: bool,
    processing: bool,
    gui_open: bool,
    sample_rate: f64,
    max_block: usize,
    mode: ProcessMode,
    steady_time: i64,
    ins: AudioBuses,
    outs: AudioBuses,
    cookies: BTreeMap<u32, *mut c_void>,
    param_meta: BTreeMap<u32, clap_param_info>,
    prefers_midi_notes: bool,
    // Keep drop order strictly after `destroy` in `Drop::drop`:
    _module: Arc<Module>,
    _host: Box<clap_host>,
    state: Arc<HostState>,
}

// SAFETY: `ClapPlugin` has exclusive ownership of its `clap_plugin`, pinned
// `clap_host`, and `Arc<Module>`. Moving it between threads (e.g., UI -> audio
// render thread) transfers exclusive access without aliasing.
unsafe impl Send for ClapPlugin {}

impl Drop for ClapPlugin {
    fn drop(&mut self) {
        self.close_gui();
        self.deactivate();
        unsafe { (self.destroy)(self.plugin) };
    }
}

impl ClapPlugin {
    pub fn open(path: &Path, index: u32) -> Result<Self> {
        let state = Arc::new(HostState::new());
        let host = Box::new(clap_host {
            clap_version: CLAP_VERSION,
            host_data: Arc::as_ptr(&state).cast_mut().cast(),
            name: c"Philoop".as_ptr(),
            vendor: c"Philoop".as_ptr(),
            url: c"".as_ptr(),
            version: c"1".as_ptr(),
            get_extension: Some(host_get_extension),
            request_restart: Some(host_request_restart),
            request_process: Some(host_request_process),
            request_callback: Some(host_request_callback),
        });

        unsafe {
            let module = Module::load(path)?;
            let entry = &*module.entry;
            let factory = entry.get_factory.context("missing CLAP get_factory")?(
                CLAP_PLUGIN_FACTORY_ID.as_ptr(),
            )
            .cast::<clap_plugin_factory>()
            .as_ref()
            .context("missing CLAP plugin factory")?;
            let count = factory.get_plugin_count.context("missing plugin count")?(factory);
            ensure!(index < count, "invalid CLAP index {index} (count {count})");
            let desc_ref = factory
                .get_plugin_descriptor
                .context("missing plugin descriptor")?(factory, index)
            .as_ref()
            .context("invalid CLAP plugin descriptor")?;
            ensure!(!desc_ref.id.is_null(), "missing CLAP plugin ID");

            let id = c_ptr_to_string(desc_ref.id);
            let name = c_ptr_to_string(desc_ref.name);
            let vendor = c_ptr_to_string(desc_ref.vendor);
            let version = c_ptr_to_string(desc_ref.version);
            let features = descriptor_features(desc_ref);

            let plugin_ptr = factory.create_plugin.context("missing create_plugin")?(
                factory,
                ptr::from_ref(host.as_ref()),
                desc_ref.id,
            );
            let plugin_ref = plugin_ptr.as_ref().context("cannot create CLAP plugin")?;
            let destroy = plugin_ref.destroy.context("missing CLAP destroy")?;

            let empty_descriptor = PluginDescriptor {
                format: PluginFormat::Clap,
                id,
                name,
                vendor,
                version,
                index,
                count,
                category: PluginCategory::Other,
                capabilities: PluginCapabilities {
                    is_instrument: false,
                    is_effect: false,
                    has_params: false,
                    param_count: 0,
                    has_state: false,
                    has_presets: false,
                    has_gui: false,
                    supports_note_input: false,
                    audio_inputs: 0,
                    audio_outputs: 0,
                    latency_samples: 0,
                    tail_samples: 0,
                    structured_state: false,
                    custom_tools: false,
                },
                inputs: 0,
                outputs: 0,
                input_ports: Vec::new(),
                output_ports: Vec::new(),
                note_inputs: Vec::new(),
                params: Vec::new(),
                presets: Vec::new(),
                path: Some(path.to_path_buf()),
                binary_sha256: None,
            };

            let mut instance = Self {
                descriptor: empty_descriptor,
                plugin: plugin_ptr,
                destroy,
                active: false,
                processing: false,
                gui_open: false,
                sample_rate: 48_000.0,
                max_block: 512,
                mode: ProcessMode::Realtime,
                steady_time: 0,
                ins: AudioBuses::from_ports(&[], 0)?,
                outs: AudioBuses::from_ports(&[], 0)?,
                cookies: BTreeMap::new(),
                param_meta: BTreeMap::new(),
                prefers_midi_notes: false,
                _module: module,
                _host: host,
                state,
            };

            ensure!(
                instance.plugin().init.context("missing CLAP init")?(instance.plugin),
                "CLAP plugin init() failed"
            );
            instance.poll_callbacks();
            instance.inspect_metadata(&features)?;
            Ok(instance)
        }
    }

    fn plugin(&self) -> &clap_plugin {
        // SAFETY: Validated non-null in `open()` and destroyed only in `Drop`.
        unsafe { &*self.plugin }
    }

    unsafe fn extension<T>(&self, id: &CStr) -> Result<Option<&T>> {
        let Some(get_ext) = self.plugin().get_extension else {
            return Ok(None);
        };
        Ok(get_ext(self.plugin, id.as_ptr()).cast::<T>().as_ref())
    }

    fn poll_callbacks(&self) {
        if self.state.callback.swap(false, Ordering::AcqRel) {
            if let Some(cb) = self.plugin().on_main_thread {
                unsafe { cb(self.plugin) };
            }
        }
    }

    /// True if the plugin requested a dynamic restart via `clap_host::request_restart`.
    pub fn restart_requested(&self) -> bool {
        self.state.restart.load(Ordering::Acquire)
    }

    /// Read any pending GUI resize requested by the plugin via `clap_host_gui::request_resize`.
    pub fn take_gui_resize(&self) -> Option<GuiSize> {
        let w = self.state.gui_resize_w.swap(0, Ordering::AcqRel);
        let h = self.state.gui_resize_h.swap(0, Ordering::AcqRel);
        (w > 0 && h > 0).then_some(GuiSize {
            width: w,
            height: h,
        })
    }

    fn inspect_metadata(&mut self, features: &[String]) -> Result<()> {
        unsafe {
            let p = self.plugin;
            let mut input_ports = Vec::new();
            let mut output_ports = Vec::new();
            let mut inputs = 0u64;
            let mut outputs = 0u64;
            if let Some(ports) = self.extension::<clap_plugin_audio_ports>(CLAP_EXT_AUDIO_PORTS)? {
                let count_fn = ports.count.context("missing CLAP audio port count")?;
                let get_fn = ports.get.context("missing CLAP audio port get")?;
                for (is_in, list, total) in [
                    (true, &mut input_ports, &mut inputs),
                    (false, &mut output_ports, &mut outputs),
                ] {
                    let count = count_fn(p, is_in);
                    for i in 0..count {
                        let mut port: clap_audio_port_info = std::mem::zeroed();
                        if get_fn(p, i, is_in, &mut port) && port.channel_count > 0 {
                            *total += u64::from(port.channel_count);
                            list.push(AudioPortInfo {
                                id: port.id,
                                name: c_chars_to_string(&port.name),
                                channels: port.channel_count,
                                main: port.flags & CLAP_AUDIO_PORT_IS_MAIN != 0,
                            });
                        }
                    }
                }
            }

            let mut note_inputs = Vec::new();
            if let Some(notes) = self.extension::<clap_plugin_note_ports>(CLAP_EXT_NOTE_PORTS)? {
                if let (Some(count_fn), Some(get_fn)) = (notes.count, notes.get) {
                    let count = count_fn(p, true);
                    for i in 0..count {
                        let mut info: clap_note_port_info = std::mem::zeroed();
                        if get_fn(p, i, true, &mut info) {
                            note_inputs.push(NotePortInfo {
                                id: info.id,
                                name: c_chars_to_string(&info.name),
                                supports_clap: info.supported_dialects & CLAP_NOTE_DIALECT_CLAP
                                    != 0,
                                supports_midi: info.supported_dialects & CLAP_NOTE_DIALECT_MIDI
                                    != 0,
                            });
                        }
                    }
                }
            }
            self.prefers_midi_notes = note_inputs
                .first()
                .is_some_and(|n| !n.supports_clap && n.supports_midi);

            let has_state = self
                .extension::<clap_plugin_state>(CLAP_EXT_STATE)?
                .is_some();
            let has_presets = self
                .extension::<clap_plugin_preset_load>(CLAP_EXT_PRESET_LOAD)?
                .is_some()
                || self
                    .extension::<clap_plugin_preset_load>(CLAP_EXT_PRESET_LOAD_COMPAT)?
                    .is_some();
            let has_gui = self
                .extension::<clap_plugin_gui>(CLAP_EXT_GUI)?
                .and_then(|gui| gui.is_api_supported)
                .is_some_and(|check| check(p, native_gui_api().as_ptr(), false));
            let latency_samples = self
                .extension::<clap_plugin_latency>(CLAP_EXT_LATENCY)?
                .and_then(|ext| ext.get)
                .map_or(0, |get| get(p));
            let tail_samples = self
                .extension::<clap_plugin_tail>(CLAP_EXT_TAIL)?
                .and_then(|ext| ext.get)
                .map_or(0, |get| get(p));

            let params = self.refresh_params()?;

            let inst_feat = features
                .iter()
                .any(|f| f == CLAP_PLUGIN_FEATURE_INSTRUMENT.to_str().unwrap());
            let fx_feat = features
                .iter()
                .any(|f| f == CLAP_PLUGIN_FEATURE_AUDIO_EFFECT.to_str().unwrap());
            let is_instrument =
                inst_feat || (!fx_feat && !note_inputs.is_empty() && inputs == 0 && outputs > 0);
            let is_effect = fx_feat || (!is_instrument && inputs > 0 && outputs > 0);
            let category = if is_instrument {
                PluginCategory::Instrument
            } else if is_effect {
                PluginCategory::Effect
            } else {
                PluginCategory::Other
            };

            self.descriptor.category = category;
            self.descriptor.inputs = inputs;
            self.descriptor.outputs = outputs;
            self.descriptor.input_ports = input_ports;
            self.descriptor.output_ports = output_ports;
            self.descriptor.capabilities = PluginCapabilities {
                is_instrument,
                is_effect,
                has_params: !params.is_empty(),
                param_count: params.len(),
                has_state,
                has_presets,
                has_gui,
                supports_note_input: !note_inputs.is_empty() || is_instrument,
                audio_inputs: inputs as usize,
                audio_outputs: outputs as usize,
                latency_samples,
                tail_samples,
                structured_state: false,
                custom_tools: false,
            };
            self.descriptor.note_inputs = note_inputs;
            self.descriptor.params = params;
            Ok(())
        }
    }

    fn refresh_params(&mut self) -> Result<Vec<ParamInfo>> {
        self.cookies.clear();
        self.param_meta.clear();
        let mut out = Vec::new();
        unsafe {
            let p = self.plugin;
            let Some(&table) = self.extension::<clap_plugin_params>(CLAP_EXT_PARAMS)? else {
                return Ok(out);
            };
            let count = table.count.context("missing CLAP param count")?(p);
            let get_info = table.get_info.context("missing CLAP param get_info")?;
            let get_value = table.get_value;
            let val_to_text = table.value_to_text;
            for i in 0..count {
                let mut info: clap_param_info = std::mem::zeroed();
                if !get_info(p, i, &mut info) {
                    continue;
                }
                self.cookies.insert(info.id, info.cookie);
                self.param_meta.insert(info.id, info);
                let mut value = 0.0;
                let present = get_value.is_some_and(|f| f(p, info.id, &mut value));
                let display = present
                    .then(|| {
                        val_to_text.and_then(|fmt| {
                            let mut buf = [0 as c_char; 256];
                            if fmt(p, info.id, value, buf.as_mut_ptr(), buf.len() as u32) {
                                let s = c_chars_to_string(&buf);
                                (!s.is_empty()).then_some(s)
                            } else {
                                None
                            }
                        })
                    })
                    .flatten();
                let stepped = info.flags & CLAP_PARAM_IS_STEPPED != 0;
                let steps = if stepped && info.max_value > info.min_value {
                    (info.max_value - info.min_value)
                        .round()
                        .clamp(0.0, u32::MAX as f64) as u32
                } else {
                    0
                };
                out.push(ParamInfo {
                    id: info.id,
                    name: c_chars_to_string(&info.name),
                    module: c_chars_to_string(&info.module),
                    unit: String::new(),
                    flags: info.flags,
                    min: info.min_value,
                    max: info.max_value,
                    default: info.default_value,
                    value: present.then_some(value),
                    display,
                    steps,
                    readonly: info.flags & CLAP_PARAM_IS_READONLY != 0,
                    automatable: info.flags & CLAP_PARAM_IS_AUTOMATABLE != 0,
                    stepped,
                    bypass: info.flags & CLAP_PARAM_IS_BYPASS != 0,
                });
            }
        }
        Ok(out)
    }

    fn flush_param_event(&mut self, id: u32, value: f64) -> Result<()> {
        let info = self
            .param_meta
            .get(&id)
            .with_context(|| format!("unknown CLAP parameter {id}"))?;
        ensure!(
            info.flags & CLAP_PARAM_IS_READONLY == 0
                && (info.min_value..=info.max_value).contains(&value)
                && (info.flags & CLAP_PARAM_IS_STEPPED == 0 || value.fract() == 0.0),
            "invalid or read-only CLAP parameter {id}"
        );
        let cookie = self.cookies.get(&id).copied().unwrap_or(ptr::null_mut());
        let mut events = vec![ClapEvent::Param(clap_event_param_value {
            header: clap_event_header {
                size: size_of::<clap_event_param_value>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_PARAM_VALUE,
                flags: 0,
            },
            param_id: id,
            cookie,
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value,
        })];
        let mut outgoing_vec: Vec<PluginEvent> = Vec::new();
        let incoming = clap_input_events {
            ctx: ptr::from_mut(&mut events).cast(),
            size: Some(in_event_count),
            get: Some(in_event_get),
        };
        let outgoing = clap_output_events {
            ctx: ptr::from_mut(&mut outgoing_vec).cast(),
            try_push: Some(out_event_push),
        };
        unsafe {
            if let Some(table) = self.extension::<clap_plugin_params>(CLAP_EXT_PARAMS)? {
                if let Some(flush) = table.flush {
                    flush(self.plugin, &incoming, &outgoing);
                }
            }
        }
        Ok(())
    }

    fn translate_events(&self, events: &[PluginEvent], frames: usize) -> Result<Vec<ClapEvent>> {
        let mut out = Vec::with_capacity(events.len());
        for ev in events {
            let time = ev.frame();
            ensure!(
                (time as usize) < frames,
                "CLAP event frame {time} out of block bounds {frames}"
            );
            match *ev {
                PluginEvent::NoteOn {
                    frame,
                    channel,
                    key,
                    velocity,
                    note_id,
                } => {
                    if self.prefers_midi_notes {
                        let vel = (velocity.clamp(0.0, 1.0) * 127.0).round() as u8;
                        out.push(ClapEvent::Midi(clap_event_midi {
                            header: clap_event_header {
                                size: size_of::<clap_event_midi>() as u32,
                                time: frame,
                                space_id: CLAP_CORE_EVENT_SPACE_ID,
                                type_: CLAP_EVENT_MIDI,
                                flags: 0,
                            },
                            port_index: 0,
                            data: [0x90 | (channel & 0x0F), key & 0x7F, vel],
                        }));
                    } else {
                        out.push(ClapEvent::Note(clap_event_note {
                            header: clap_event_header {
                                size: size_of::<clap_event_note>() as u32,
                                time: frame,
                                space_id: CLAP_CORE_EVENT_SPACE_ID,
                                type_: CLAP_EVENT_NOTE_ON,
                                flags: 0,
                            },
                            note_id,
                            port_index: 0,
                            channel: i16::from(channel),
                            key: i16::from(key),
                            velocity: f64::from(velocity.clamp(0.0, 1.0)),
                        }));
                    }
                }
                PluginEvent::NoteOff {
                    frame,
                    channel,
                    key,
                    velocity,
                    note_id,
                } => {
                    if self.prefers_midi_notes {
                        let vel = (velocity.clamp(0.0, 1.0) * 127.0).round() as u8;
                        out.push(ClapEvent::Midi(clap_event_midi {
                            header: clap_event_header {
                                size: size_of::<clap_event_midi>() as u32,
                                time: frame,
                                space_id: CLAP_CORE_EVENT_SPACE_ID,
                                type_: CLAP_EVENT_MIDI,
                                flags: 0,
                            },
                            port_index: 0,
                            data: [0x80 | (channel & 0x0F), key & 0x7F, vel],
                        }));
                    } else {
                        out.push(ClapEvent::Note(clap_event_note {
                            header: clap_event_header {
                                size: size_of::<clap_event_note>() as u32,
                                time: frame,
                                space_id: CLAP_CORE_EVENT_SPACE_ID,
                                type_: CLAP_EVENT_NOTE_OFF,
                                flags: 0,
                            },
                            note_id,
                            port_index: 0,
                            channel: i16::from(channel),
                            key: i16::from(key),
                            velocity: f64::from(velocity.clamp(0.0, 1.0)),
                        }));
                    }
                }
                PluginEvent::NoteChoke {
                    frame,
                    channel,
                    key,
                    note_id,
                } => {
                    out.push(ClapEvent::Note(clap_event_note {
                        header: clap_event_header {
                            size: size_of::<clap_event_note>() as u32,
                            time: frame,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            type_: CLAP_EVENT_NOTE_CHOKE,
                            flags: 0,
                        },
                        note_id,
                        port_index: 0,
                        channel: i16::from(channel),
                        key: i16::from(key),
                        velocity: 0.0,
                    }));
                }
                PluginEvent::MidiCc {
                    frame,
                    channel,
                    cc,
                    value,
                } => {
                    out.push(ClapEvent::Midi(clap_event_midi {
                        header: clap_event_header {
                            size: size_of::<clap_event_midi>() as u32,
                            time: frame,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            type_: CLAP_EVENT_MIDI,
                            flags: 0,
                        },
                        port_index: 0,
                        data: [0xB0 | (channel & 0x0F), cc & 0x7F, value & 0x7F],
                    }));
                }
                PluginEvent::PitchBend {
                    frame,
                    channel,
                    value,
                } => {
                    let raw = (i32::from(value) + 8192).clamp(0, 16383) as u16;
                    out.push(ClapEvent::Midi(clap_event_midi {
                        header: clap_event_header {
                            size: size_of::<clap_event_midi>() as u32,
                            time: frame,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            type_: CLAP_EVENT_MIDI,
                            flags: 0,
                        },
                        port_index: 0,
                        data: [
                            0xE0 | (channel & 0x0F),
                            (raw & 0x7F) as u8,
                            ((raw >> 7) & 0x7F) as u8,
                        ],
                    }));
                }
                PluginEvent::ParamChange { frame, id, value } => {
                    let info = self
                        .param_meta
                        .get(&id)
                        .with_context(|| format!("unknown CLAP parameter {id}"))?;
                    ensure!(
                        info.flags & CLAP_PARAM_IS_READONLY == 0
                            && (info.min_value..=info.max_value).contains(&value)
                            && (info.flags & CLAP_PARAM_IS_STEPPED == 0 || value.fract() == 0.0),
                        "invalid or read-only CLAP parameter {id}"
                    );
                    let cookie = self.cookies.get(&id).copied().unwrap_or(ptr::null_mut());
                    out.push(ClapEvent::Param(clap_event_param_value {
                        header: clap_event_header {
                            size: size_of::<clap_event_param_value>() as u32,
                            time: frame,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            type_: CLAP_EVENT_PARAM_VALUE,
                            flags: 0,
                        },
                        param_id: id,
                        cookie,
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value,
                    }));
                }
            }
        }
        out.sort_by_key(ClapEvent::time);
        Ok(out)
    }
}

fn native_gui_api() -> &'static CStr {
    #[cfg(target_os = "windows")]
    {
        CLAP_WINDOW_API_WIN32
    }
    #[cfg(target_os = "macos")]
    {
        CLAP_WINDOW_API_COCOA
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        CLAP_WINDOW_API_X11
    }
}

impl PluginInstance for ClapPlugin {
    fn descriptor(&self) -> &PluginDescriptor {
        &self.descriptor
    }

    fn activate(&mut self, sample_rate: f64, max_block: usize, mode: ProcessMode) -> Result<()> {
        ensure!(
            sample_rate > 0.0 && max_block > 0,
            "invalid CLAP sample_rate or max_block"
        );
        self.deactivate();
        self.ins = AudioBuses::from_ports(&self.descriptor.input_ports, max_block)?;
        self.outs = AudioBuses::from_ports(&self.descriptor.output_ports, max_block)?;
        ensure!(
            self.outs.total_channels > 0,
            "CLAP plugin declares no audio output ports"
        );
        unsafe {
            let p = self.plugin;
            if let Some(&render) = self.extension::<clap_plugin_render>(CLAP_EXT_RENDER)? {
                let target = match mode {
                    ProcessMode::Offline => {
                        ensure!(
                            !render
                                .has_hard_realtime_requirement
                                .context("missing CLAP render check")?(
                                p
                            ),
                            "CLAP plugin requires real-time processing"
                        );
                        CLAP_RENDER_OFFLINE
                    }
                    ProcessMode::Realtime => CLAP_RENDER_REALTIME,
                };
                if let Some(set) = render.set {
                    ensure!(set(p, target), "CLAP plugin rejected render mode");
                }
            }
            let p_ref = &*p;
            let deactivate = p_ref.deactivate.context("missing CLAP deactivate")?;
            p_ref
                .stop_processing
                .context("missing CLAP stop_processing")?;
            p_ref.process.context("missing CLAP process")?;
            let start = p_ref
                .start_processing
                .context("missing CLAP start_processing")?;
            ensure!(
                p_ref.activate.context("missing CLAP activate")?(
                    p,
                    sample_rate,
                    1,
                    max_block as u32
                ),
                "CLAP activation failed"
            );
            if !start(p) {
                deactivate(p);
                bail!("CLAP start_processing failed");
            }
            self.active = true;
            self.processing = true;
            self.sample_rate = sample_rate;
            self.max_block = max_block;
            self.mode = mode;
            self.steady_time = 0;
            if let Some(&lat) = self.extension::<clap_plugin_latency>(CLAP_EXT_LATENCY)? {
                if let Some(get) = lat.get {
                    self.descriptor.capabilities.latency_samples = get(p);
                }
            }
            if let Some(&tail) = self.extension::<clap_plugin_tail>(CLAP_EXT_TAIL)? {
                if let Some(get) = tail.get {
                    self.descriptor.capabilities.tail_samples = get(p);
                }
            }
        }
        Ok(())
    }

    fn deactivate(&mut self) {
        if self.processing {
            let p = self.plugin();
            if let Some(stop) = p.stop_processing {
                unsafe { stop(p) };
            }
            self.processing = false;
        }
        if self.active {
            let p = self.plugin();
            if let Some(deact) = p.deactivate {
                unsafe { deact(p) };
            }
            self.active = false;
        }
    }

    fn reset(&mut self) {
        if self.active {
            if let Some(reset) = self.plugin().reset {
                unsafe { reset(self.plugin) };
            }
        }
    }

    fn process(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        frames: usize,
        events: &[PluginEvent],
        transport: &TransportInfo,
    ) -> Result<Vec<PluginEvent>> {
        ensure!(self.processing, "CLAP plugin is not active");
        ensure!(
            frames > 0 && frames <= self.max_block,
            "CLAP block size {frames} outside 1..={}",
            self.max_block
        );
        if !inputs.is_empty() {
            ensure!(
                inputs.len() == self.ins.total_channels || inputs.len() == self.ins.main_channels,
                "CLAP input channel count {} does not match main ({}) or total ({})",
                inputs.len(),
                self.ins.main_channels,
                self.ins.total_channels
            );
            for ch in inputs {
                ensure!(
                    ch.len() >= frames,
                    "CLAP input buffer shorter than {frames}"
                );
            }
        }
        ensure!(
            outputs.len() == self.outs.total_channels || outputs.len() == self.outs.main_channels,
            "CLAP output channel count {} does not match main ({}) or total ({})",
            outputs.len(),
            self.outs.main_channels,
            self.outs.total_channels
        );
        for ch in outputs.iter() {
            ensure!(
                ch.len() >= frames,
                "CLAP output buffer shorter than {frames}"
            );
        }

        let mut clap_events = self.translate_events(events, frames)?;
        let mut outgoing_events: Vec<PluginEvent> = Vec::new();

        self.ins.data.fill(0.0);
        self.outs.data.fill(0.0);
        for (c, src) in inputs.iter().enumerate() {
            let dst = &mut self.ins.data[c * self.max_block..c * self.max_block + frames];
            dst.copy_from_slice(&src[..frames]);
        }
        self.ins.bind();
        self.outs.bind();

        let incoming = clap_input_events {
            ctx: ptr::from_mut(&mut clap_events).cast(),
            size: Some(in_event_count),
            get: Some(in_event_get),
        };
        let outgoing = clap_output_events {
            ctx: ptr::from_mut(&mut outgoing_events).cast(),
            try_push: Some(out_event_push),
        };

        let clap_transport = clap_transport(transport, self.sample_rate);

        let block = clap_process {
            steady_time: self.steady_time,
            frames_count: frames as u32,
            transport: &clap_transport,
            audio_inputs: if self.ins.buffers.is_empty() {
                ptr::null()
            } else {
                self.ins.buffers.as_ptr()
            },
            audio_outputs: self.outs.buffers.as_mut_ptr(),
            audio_inputs_count: self.ins.buffers.len() as u32,
            audio_outputs_count: self.outs.buffers.len() as u32,
            in_events: &incoming,
            out_events: &outgoing,
        };

        if let Ok(mut guard) = self.state.audio_thread.lock() {
            *guard = Some(std::thread::current().id());
        }
        let status = unsafe { self.plugin().process.unwrap()(self.plugin, &block) };
        if let Ok(mut guard) = self.state.audio_thread.lock() {
            *guard = None;
        }
        ensure!(
            status > 0,
            "CLAP processing failed at frame {}",
            self.steady_time
        );
        self.steady_time += frames as i64;

        for (c, dst) in outputs.iter_mut().enumerate() {
            let src = &self.outs.data[c * self.max_block..c * self.max_block + frames];
            dst[..frames].copy_from_slice(src);
        }
        Ok(outgoing_events)
    }

    fn params(&mut self) -> Result<Vec<ParamInfo>> {
        let list = self.refresh_params()?;
        self.descriptor.params = list.clone();
        Ok(list)
    }

    fn get_param(&mut self, id: u32) -> Result<f64> {
        unsafe {
            let table = self
                .extension::<clap_plugin_params>(CLAP_EXT_PARAMS)?
                .context("CLAP plugin has no parameters")?;
            let get = table.get_value.context("missing CLAP get_value")?;
            let mut val = 0.0;
            ensure!(
                get(self.plugin, id, &mut val),
                "unknown CLAP parameter {id}"
            );
            Ok(val)
        }
    }

    fn set_param(&mut self, id: u32, value: f64) -> Result<()> {
        self.flush_param_event(id, value)
    }

    fn format_param(&mut self, id: u32, value: f64) -> Option<String> {
        unsafe {
            let table = self
                .extension::<clap_plugin_params>(CLAP_EXT_PARAMS)
                .ok()??;
            let fmt = table.value_to_text?;
            let mut buf = [0 as c_char; 256];
            if fmt(self.plugin, id, value, buf.as_mut_ptr(), buf.len() as u32) {
                let text = c_chars_to_string(&buf);
                (!text.is_empty()).then_some(text)
            } else {
                None
            }
        }
    }

    fn parse_param(&mut self, id: u32, text: &str) -> Option<f64> {
        let c_text = CString::new(text).ok()?;
        unsafe {
            let table = self
                .extension::<clap_plugin_params>(CLAP_EXT_PARAMS)
                .ok()??;
            let parse = table.text_to_value?;
            let mut value = 0.0;
            parse(self.plugin, id, c_text.as_ptr(), &mut value).then_some(value)
        }
    }

    fn save_state(&mut self) -> Result<Option<Vec<u8>>> {
        unsafe {
            let Some(ext) = self.extension::<clap_plugin_state>(CLAP_EXT_STATE)? else {
                return Ok(None);
            };
            let save_fn = ext.save.context("missing CLAP state save")?;
            let try_save = |plugin: *const clap_plugin| -> Result<Option<Vec<u8>>> {
                let mut writer = StateWriter::default();
                let stream = clap_ostream {
                    ctx: ptr::from_mut(&mut writer).cast(),
                    write: Some(write_state),
                };
                if save_fn(plugin, &stream) {
                    ensure!(!writer.overflow, "CLAP state exceeds 64 MiB");
                    Ok(Some(writer.bytes))
                } else {
                    Ok(None)
                }
            };
            if let Some(bytes) = try_save(self.plugin)? {
                return Ok(Some(bytes));
            }
            // Some CLAP plugins only allow saving state while deactivated.
            if self.active {
                let (rate, block, mode) = (self.sample_rate, self.max_block, self.mode);
                self.deactivate();
                let res = try_save(self.plugin);
                self.activate(rate, block, mode)?;
                if let Some(bytes) = res? {
                    return Ok(Some(bytes));
                }
            }
            bail!("failed to save CLAP state within 64 MiB")
        }
    }

    fn load_state(&mut self, mut bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= MAX_STATE, "CLAP state exceeds 64 MiB");
        unsafe {
            let ext = self
                .extension::<clap_plugin_state>(CLAP_EXT_STATE)?
                .context("CLAP state unsupported")?;
            let load_fn = ext.load.context("missing CLAP state load")?;
            let try_load = |plugin: *const clap_plugin, mut slice: &[u8]| -> bool {
                let stream = clap_istream {
                    ctx: ptr::from_mut(&mut slice).cast(),
                    read: Some(read_state),
                };
                load_fn(plugin, &stream)
            };
            if !try_load(self.plugin, bytes) {
                if self.active {
                    let (rate, block, mode) = (self.sample_rate, self.max_block, self.mode);
                    self.deactivate();
                    let ok = try_load(self.plugin, bytes);
                    self.activate(rate, block, mode)?;
                    ensure!(ok, "CLAP state rejected");
                } else {
                    bail!("CLAP state rejected");
                }
            }
            // Ensure bytes variable is read.
            let _ = &mut bytes;
            self.poll_callbacks();
        }
        Ok(())
    }

    fn list_presets(&mut self) -> Vec<PresetInfo> {
        // CLAP preset discovery is factory-level; populated when present.
        self.descriptor.presets.clone()
    }

    fn load_preset(&mut self, preset: &PresetInfo) -> Result<()> {
        let uri = preset
            .uri
            .as_deref()
            .context("CLAP preset missing location URI")?;
        let c_uri = CString::new(uri)?;
        let c_key = preset.load_key.as_deref().map(CString::new).transpose()?;
        unsafe {
            let ext = self
                .extension::<clap_plugin_preset_load>(CLAP_EXT_PRESET_LOAD)?
                .or(self.extension::<clap_plugin_preset_load>(CLAP_EXT_PRESET_LOAD_COMPAT)?)
                .context("CLAP plugin does not support preset loading")?;
            let from_loc = ext.from_location.context("missing preset from_location")?;
            ensure!(
                from_loc(
                    self.plugin,
                    CLAP_PRESET_DISCOVERY_LOCATION_FILE,
                    c_uri.as_ptr(),
                    c_key.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                ),
                "CLAP plugin failed to load preset {}",
                preset.name
            );
            self.poll_callbacks();
        }
        Ok(())
    }

    fn poll_main_thread(&mut self) -> Result<()> {
        if let Ok(mut guard) = self.state.main_thread.lock() {
            *guard = std::thread::current().id();
        }
        self.poll_callbacks();
        if self.state.restart.swap(false, Ordering::AcqRel) && self.active {
            let (rate, block, mode) = (self.sample_rate, self.max_block, self.mode);
            self.deactivate();
            self.activate(rate, block, mode)?;
        }
        if self.state.flush_params.swap(false, Ordering::AcqRel) && !self.processing {
            let empty_in: Vec<ClapEvent> = Vec::new();
            let mut empty_out: Vec<PluginEvent> = Vec::new();
            let incoming = clap_input_events {
                ctx: ptr::from_ref(&empty_in).cast_mut().cast(),
                size: Some(in_event_count),
                get: Some(in_event_get),
            };
            let outgoing = clap_output_events {
                ctx: ptr::from_mut(&mut empty_out).cast(),
                try_push: Some(out_event_push),
            };
            unsafe {
                if let Some(table) = self.extension::<clap_plugin_params>(CLAP_EXT_PARAMS)? {
                    if let Some(flush) = table.flush {
                        flush(self.plugin, &incoming, &outgoing);
                    }
                }
            }
        }
        if self.state.latency_changed.swap(false, Ordering::AcqRel) {
            unsafe {
                if let Some(lat) = self.extension::<clap_plugin_latency>(CLAP_EXT_LATENCY)? {
                    if let Some(get) = lat.get {
                        self.descriptor.capabilities.latency_samples = get(self.plugin);
                    }
                }
            }
        }
        if self.state.tail_changed.swap(false, Ordering::AcqRel) {
            unsafe {
                if let Some(tail) = self.extension::<clap_plugin_tail>(CLAP_EXT_TAIL)? {
                    if let Some(get) = tail.get {
                        self.descriptor.capabilities.tail_samples = get(self.plugin);
                    }
                }
            }
        }
        if self.state.rescan_params.swap(false, Ordering::AcqRel) {
            let _ = self.params();
        }
        Ok(())
    }

    fn open_gui(&mut self, parent: NativeWindow) -> Result<GuiSize> {
        self.close_gui();
        let (api, handle) = match parent {
            NativeWindow::Win32(hwnd) => {
                (CLAP_WINDOW_API_WIN32, clap_window_handle { win32: hwnd })
            }
            NativeWindow::Cocoa(nsview) => {
                (CLAP_WINDOW_API_COCOA, clap_window_handle { cocoa: nsview })
            }
            NativeWindow::X11(xid) => (
                CLAP_WINDOW_API_X11,
                clap_window_handle {
                    x11: xid as clap_xwnd,
                },
            ),
        };
        unsafe {
            let &gui = self
                .extension::<clap_plugin_gui>(CLAP_EXT_GUI)?
                .context("CLAP plugin does not expose a native GUI")?;
            ensure!(
                gui.is_api_supported
                    .is_some_and(|f| f(self.plugin, api.as_ptr(), false)),
                "CLAP plugin GUI does not support this platform window API"
            );
            ensure!(
                gui.create.context("missing CLAP gui.create")?(self.plugin, api.as_ptr(), false),
                "CLAP gui.create failed"
            );
            self.gui_open = true;
            let mut width = 640u32;
            let mut height = 480u32;
            if let Some(get_size) = gui.get_size {
                let _ = get_size(self.plugin, &mut width, &mut height);
            }
            let win = clap_window {
                api: api.as_ptr(),
                specific: handle,
            };
            if let Some(set_parent) = gui.set_parent {
                if !set_parent(self.plugin, &win) {
                    self.close_gui();
                    bail!("CLAP gui.set_parent failed");
                }
            }
            if let Some(show) = gui.show {
                let _ = show(self.plugin);
            }
            Ok(GuiSize { width, height })
        }
    }

    fn close_gui(&mut self) {
        if !self.gui_open {
            return;
        }
        unsafe {
            if let Ok(Some(gui)) = self.extension::<clap_plugin_gui>(CLAP_EXT_GUI) {
                if let Some(hide) = gui.hide {
                    let _ = hide(self.plugin);
                }
                if let Some(destroy) = gui.destroy {
                    destroy(self.plugin);
                }
            }
        }
        self.gui_open = false;
    }

    fn resize_gui(&mut self, width: u32, height: u32) -> Result<GuiSize> {
        ensure!(self.gui_open, "CLAP plugin GUI is not open");
        unsafe {
            let gui = self
                .extension::<clap_plugin_gui>(CLAP_EXT_GUI)?
                .context("CLAP plugin GUI missing")?;
            let mut w = width;
            let mut h = height;
            if let Some(adjust) = gui.adjust_size {
                let _ = adjust(self.plugin, &mut w, &mut h);
            }
            if let Some(set_size) = gui.set_size {
                let _ = set_size(self.plugin, w, h);
            }
            if let Some(get_size) = gui.get_size {
                let _ = get_size(self.plugin, &mut w, &mut h);
            }
            Ok(GuiSize {
                width: w,
                height: h,
            })
        }
    }
}

/// Probe one CLAP plugin class and return its unified descriptor.
pub fn probe(path: &Path, index: u32) -> Result<PluginDescriptor> {
    let instance = ClapPlugin::open(path, index)?;
    Ok(instance.descriptor.clone())
}

#[cfg(test)]
mod transport_tests {
    use super::*;

    /// A loop, a recording and the playhead reach a CLAP plugin as CLAP
    /// says, in its 31-bit fixed point.
    #[test]
    fn the_transport_maps_onto_clap_with_its_loop() {
        let t = TransportInfo {
            playing: true,
            recording: true,
            sample_pos: 96_000,
            tempo: 90.0,
            ppq_pos: 3.0,
            bar_start_ppq: 3.0,
            bar_number: 1,
            time_sig_num: 3,
            time_sig_den: 4,
            looping: Some(super::super::LoopRange {
                start_sample: 48_000,
                end_sample: 144_000,
                start_ppq: 1.5,
                end_ppq: 4.5,
            }),
        };
        let c = clap_transport(&t, 48_000.0);
        let all = CLAP_TRANSPORT_HAS_TEMPO
            | CLAP_TRANSPORT_HAS_BEATS_TIMELINE
            | CLAP_TRANSPORT_HAS_SECONDS_TIMELINE
            | CLAP_TRANSPORT_HAS_TIME_SIGNATURE
            | CLAP_TRANSPORT_IS_PLAYING
            | CLAP_TRANSPORT_IS_RECORDING
            | CLAP_TRANSPORT_IS_LOOP_ACTIVE;
        assert_eq!(c.flags, all);
        let f = CLAP_BEATTIME_FACTOR;
        assert_eq!(
            (c.song_pos_beats, c.loop_start_beats, c.loop_end_beats),
            (3 * f, 3 * f / 2, 9 * f / 2)
        );
        let s = CLAP_SECTIME_FACTOR;
        assert_eq!(
            (c.song_pos_seconds, c.loop_start_seconds, c.loop_end_seconds),
            (2 * s, s, 3 * s)
        );
        assert_eq!((c.tsig_num, c.tsig_denom, c.bar_number), (3, 4, 1));
        assert_eq!(c.bar_start, 3 * f);
        // Stopped, without a loop.
        let still = clap_transport(&TransportInfo::default(), 48_000.0);
        assert_eq!(still.flags & CLAP_TRANSPORT_IS_LOOP_ACTIVE, 0);
        assert_eq!(still.flags & CLAP_TRANSPORT_IS_PLAYING, 0);
        assert_eq!((still.loop_start_beats, still.loop_end_beats), (0, 0));
    }
}
