//! Pure-Rust VST3 host (cross-platform, zero C++ SDK or external DLL).
//!
//! Supports instruments (0-input + note/MIDI events), effects (single-bus and
//! multi-bus/sidechain), transport, `IUnitInfo` parameter groups & program
//! lists, `value_to_text`/`text_to_value`, `IMidiMapping`, bidirectional
//! `IConnectionPoint` + `IMessage`, combined component+controller state, and
//! `IPlugView` GUI hooks.
use super::{
    AudioPortInfo, GuiSize, NativeWindow, NotePortInfo, ParamInfo, PluginCapabilities,
    PluginCategory, PluginDescriptor, PluginEvent, PluginFormat, PluginInstance, PresetInfo,
    ProcessMode, TransportInfo, MAX_STATE,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicI32, AtomicU32, Ordering},
        Arc, LazyLock, Mutex, Weak,
    },
};
use vst3::{
    Class, ComPtr, ComWrapper, Interface,
    Steinberg::{
        char16, char8, int16, int32, int64, kInvalidArgument, kNoInterface, kNotImplemented,
        kOutOfMemory, kResultFalse, kResultOk, tresult, uint32, FIDString, FUnknown, IBStream,
        IBStreamTrait,
        IBStream_::IStreamSeekMode_::{kIBSeekCur, kIBSeekEnd, kIBSeekSet},
        IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, IPluginBaseTrait, IPluginFactory,
        IPluginFactory2, IPluginFactory2Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2,
        PFactoryInfo, ViewRect,
        Vst::{
            AudioBusBuffers, AudioBusBuffers__type0,
            BusDirections_::{kInput, kOutput},
            BusInfo,
            BusInfo_::BusFlags_::kDefaultActive,
            BusTypes_::kMain,
            ControllerNumbers_::kPitchBend,
            Event,
            Event_::EventTypes_::{kNoteOffEvent, kNoteOnEvent},
            Event__type0, IAttributeList, IAttributeListTrait, IAudioProcessor,
            IAudioProcessorTrait, IComponent, IComponentHandler, IComponentHandlerTrait,
            IComponentTrait, IConnectionPoint, IConnectionPointTrait, IEditController,
            IEditControllerTrait, IEventList, IEventListTrait, IHostApplication,
            IHostApplicationTrait, IMessage, IMessageTrait, IMidiMapping, IMidiMappingTrait,
            IParamValueQueue, IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait,
            IUnitInfo, IUnitInfoTrait,
            IoModes_::kOfflineProcessing,
            MediaTypes_::{kAudio, kEvent},
            NoteOffEvent, NoteOnEvent, ParamID, ParamValue, ParameterInfo,
            ParameterInfo_::ParameterFlags_::{
                kCanAutomate, kIsBypass, kIsProgramChange, kIsReadOnly,
            },
            ProcessContext,
            ProcessContext_::StatesAndFlags_::{
                kBarPositionValid, kCycleActive, kCycleValid, kPlaying, kProjectTimeMusicValid,
                kRecording, kTempoValid, kTimeSigValid,
            },
            ProcessData,
            ProcessModes_::{kOffline, kRealtime},
            ProcessSetup, ProgramListInfo, SpeakerArr, String128,
            SymbolicSampleSizes_::kSample32,
            TChar, UnitInfo, ViewType,
        },
        TUID,
    },
};

const AUDIO_EFFECT_CATEGORY: &[u8] = b"Audio Module Class";
const STATE_ENVELOPE_MAGIC: &[u8; 4] = b"PHV3";

// ---------------------------------------------------------------------------
// Host-implemented COM classes
// ---------------------------------------------------------------------------

#[derive(Default)]
struct AttrStorage {
    ints: BTreeMap<String, i64>,
    floats: BTreeMap<String, f64>,
    strings: BTreeMap<String, Vec<u16>>,
    binaries: BTreeMap<String, Vec<u8>>,
}

struct VstAttributes {
    data: Mutex<AttrStorage>,
}

impl VstAttributes {
    fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            data: Mutex::new(AttrStorage::default()),
        })
    }
}

impl Class for VstAttributes {
    type Interfaces = (IAttributeList,);
}

unsafe fn attr_key(id: *const c_char) -> Option<String> {
    (!id.is_null()).then(|| CStr::from_ptr(id).to_string_lossy().into_owned())
}

impl IAttributeListTrait for VstAttributes {
    unsafe fn setInt(&self, id: *const c_char, value: int64) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        self.data.lock().unwrap().ints.insert(k, value);
        kResultOk
    }
    unsafe fn getInt(&self, id: *const c_char, value: *mut int64) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        if value.is_null() {
            return kInvalidArgument;
        }
        match self.data.lock().unwrap().ints.get(&k) {
            Some(&v) => {
                *value = v;
                kResultOk
            }
            None => kResultFalse,
        }
    }
    unsafe fn setFloat(&self, id: *const c_char, value: f64) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        self.data.lock().unwrap().floats.insert(k, value);
        kResultOk
    }
    unsafe fn getFloat(&self, id: *const c_char, value: *mut f64) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        if value.is_null() {
            return kInvalidArgument;
        }
        match self.data.lock().unwrap().floats.get(&k) {
            Some(&v) => {
                *value = v;
                kResultOk
            }
            None => kResultFalse,
        }
    }
    unsafe fn setString(&self, id: *const c_char, string: *const TChar) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut buf = Vec::new();
        let mut p = string;
        while *p != 0 && buf.len() < 65536 {
            buf.push(*p);
            p = p.add(1);
        }
        buf.push(0);
        self.data.lock().unwrap().strings.insert(k, buf);
        kResultOk
    }
    unsafe fn getString(
        &self,
        id: *const c_char,
        string: *mut TChar,
        size_in_bytes: uint32,
    ) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        if string.is_null() || size_in_bytes < 2 {
            return kInvalidArgument;
        }
        let guard = self.data.lock().unwrap();
        let Some(stored) = guard.strings.get(&k) else {
            return kResultFalse;
        };
        let max_u16 = (size_in_bytes as usize) / 2;
        let n = stored.len().min(max_u16);
        for (i, &ch) in stored.iter().take(n).enumerate() {
            *string.add(i) = ch as TChar;
        }
        if n > 0 {
            *string.add(n - 1) = 0;
        }
        kResultOk
    }
    unsafe fn setBinary(
        &self,
        id: *const c_char,
        data: *const c_void,
        size_in_bytes: uint32,
    ) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        let bytes = if data.is_null() || size_in_bytes == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(data.cast::<u8>(), size_in_bytes as usize).to_vec()
        };
        self.data.lock().unwrap().binaries.insert(k, bytes);
        kResultOk
    }
    unsafe fn getBinary(
        &self,
        id: *const c_char,
        data: *mut *const c_void,
        size_in_bytes: *mut uint32,
    ) -> tresult {
        let Some(k) = attr_key(id) else {
            return kInvalidArgument;
        };
        if data.is_null() || size_in_bytes.is_null() {
            return kInvalidArgument;
        }
        let guard = self.data.lock().unwrap();
        let Some(stored) = guard.binaries.get(&k) else {
            return kResultFalse;
        };
        *data = stored.as_ptr().cast();
        *size_in_bytes = stored.len() as uint32;
        kResultOk
    }
}

struct VstMessage {
    id: Mutex<CString>,
    attrs: ComWrapper<VstAttributes>,
}

impl VstMessage {
    fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            id: Mutex::new(CString::new("").unwrap()),
            attrs: VstAttributes::new(),
        })
    }
}

impl Class for VstMessage {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for VstMessage {
    unsafe fn getMessageID(&self) -> FIDString {
        // Pointer remains valid while no concurrent setMessageID replaces it.
        self.id.lock().unwrap().as_ptr()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        if !id.is_null() {
            let text = CStr::from_ptr(id).to_bytes().to_vec();
            if let Ok(cs) = CString::new(text) {
                *self.id.lock().unwrap() = cs;
            }
        }
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attrs.as_com_ref::<IAttributeList>().unwrap().as_ptr()
    }
}

struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        write_str128(&mut *name, "Philoop");
        kResultOk
    }
    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        if obj.is_null() {
            return kInvalidArgument;
        }
        *obj = ptr::null_mut();
        if cid.is_null() || iid.is_null() {
            return kInvalidArgument;
        }
        let cid_bytes: [u8; 16] = std::mem::transmute(*cid);
        let iid_bytes: [u8; 16] = std::mem::transmute(*iid);
        if cid_bytes == IMessage::IID && (iid_bytes == IMessage::IID || iid_bytes == FUnknown::IID)
        {
            let msg = VstMessage::new();
            let ptr = msg.to_com_ptr::<IMessage>().unwrap();
            *obj = ptr.into_raw().cast();
            return kResultOk;
        }
        if cid_bytes == IAttributeList::IID
            && (iid_bytes == IAttributeList::IID || iid_bytes == FUnknown::IID)
        {
            let attrs = VstAttributes::new();
            let ptr = attrs.to_com_ptr::<IAttributeList>().unwrap();
            *obj = ptr.into_raw().cast();
            return kResultOk;
        }
        kNoInterface
    }
}

struct MemStreamState {
    data: Vec<u8>,
    cursor: i64,
    overflow: bool,
}

struct MemStream {
    inner: Mutex<MemStreamState>,
}

impl MemStream {
    fn empty() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            inner: Mutex::new(MemStreamState {
                data: Vec::new(),
                cursor: 0,
                overflow: false,
            }),
        })
    }

    fn from_bytes(bytes: &[u8]) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            inner: Mutex::new(MemStreamState {
                data: bytes.to_vec(),
                cursor: 0,
                overflow: false,
            }),
        })
    }

    fn rewind(&self) {
        self.inner.lock().unwrap().cursor = 0;
    }

    fn take_bytes(&self) -> Result<Vec<u8>> {
        let guard = self.inner.lock().unwrap();
        ensure!(!guard.overflow, "VST3 state exceeds 64 MiB");
        Ok(guard.data.clone())
    }
}

impl Class for MemStream {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for MemStream {
    unsafe fn read(
        &self,
        buffer: *mut c_void,
        num_bytes: int32,
        num_bytes_read: *mut int32,
    ) -> tresult {
        if !num_bytes_read.is_null() {
            *num_bytes_read = 0;
        }
        if buffer.is_null() || num_bytes < 0 {
            return kInvalidArgument;
        }
        let mut st = self.inner.lock().unwrap();
        let avail = (st.data.len() as i64 - st.cursor).max(0);
        let count = i64::from(num_bytes).min(avail) as usize;
        if count > 0 {
            ptr::copy_nonoverlapping(
                st.data.as_ptr().add(st.cursor as usize),
                buffer.cast::<u8>(),
                count,
            );
            st.cursor += count as i64;
        }
        if !num_bytes_read.is_null() {
            *num_bytes_read = count as int32;
        }
        if count == num_bytes as usize {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn write(
        &self,
        buffer: *mut c_void,
        num_bytes: int32,
        num_bytes_written: *mut int32,
    ) -> tresult {
        if !num_bytes_written.is_null() {
            *num_bytes_written = 0;
        }
        if buffer.is_null() || num_bytes < 0 {
            return kInvalidArgument;
        }
        let mut st = self.inner.lock().unwrap();
        let end = st.cursor.saturating_add(i64::from(num_bytes));
        if end > MAX_STATE as i64 {
            st.overflow = true;
            return kOutOfMemory;
        }
        if end as usize > st.data.len() {
            st.data.resize(end as usize, 0);
        }
        let n = num_bytes as usize;
        if n > 0 {
            ptr::copy_nonoverlapping(
                buffer.cast::<u8>(),
                st.data.as_mut_ptr().add(st.cursor as usize),
                n,
            );
            st.cursor += n as i64;
        }
        if !num_bytes_written.is_null() {
            *num_bytes_written = num_bytes;
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let mut st = self.inner.lock().unwrap();
        let base = match mode {
            m if m == abi::<i32>(kIBSeekSet) => 0i64,
            m if m == abi::<i32>(kIBSeekCur) => st.cursor,
            m if m == abi::<i32>(kIBSeekEnd) => st.data.len() as i64,
            _ => return kInvalidArgument,
        };
        let next = base.saturating_add(pos);
        if next < 0 || next > MAX_STATE as i64 {
            return kInvalidArgument;
        }
        st.cursor = next;
        if !result.is_null() {
            *result = next;
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        *pos = self.inner.lock().unwrap().cursor;
        kResultOk
    }
}

struct ParamQueue {
    id: ParamID,
    points: Mutex<Vec<(int32, ParamValue)>>,
}

impl ParamQueue {
    fn new(id: ParamID) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            id,
            points: Mutex::new(Vec::new()),
        })
    }

    fn push(&self, offset: int32, value: ParamValue) {
        self.points.lock().unwrap().push((offset, value));
    }
}

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.points.lock().unwrap().len() as int32
    }
    unsafe fn getPoint(
        &self,
        index: int32,
        sample_offset: *mut int32,
        value: *mut ParamValue,
    ) -> tresult {
        let guard = self.points.lock().unwrap();
        let Some(&(off, val)) = usize::try_from(index).ok().and_then(|i| guard.get(i)) else {
            return kInvalidArgument;
        };
        if !sample_offset.is_null() {
            *sample_offset = off;
        }
        if !value.is_null() {
            *value = val;
        }
        kResultOk
    }
    unsafe fn addPoint(
        &self,
        sample_offset: int32,
        value: ParamValue,
        index: *mut int32,
    ) -> tresult {
        let mut guard = self.points.lock().unwrap();
        guard.push((sample_offset, value));
        if !index.is_null() {
            *index = (guard.len() - 1) as int32;
        }
        kResultOk
    }
}

struct ParamChanges {
    queues: Mutex<Vec<ComWrapper<ParamQueue>>>,
}

impl ParamChanges {
    fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            queues: Mutex::new(Vec::new()),
        })
    }

    fn clear(&self) {
        self.queues.lock().unwrap().clear();
    }

    fn add_point(&self, id: ParamID, offset: int32, value: ParamValue) {
        let mut guard = self.queues.lock().unwrap();
        if let Some(q) = guard.iter().find(|q| q.id == id) {
            q.push(offset, value);
        } else {
            let q = ParamQueue::new(id);
            q.push(offset, value);
            guard.push(q);
        }
    }

    fn drain_events(&self) -> Vec<PluginEvent> {
        let mut out = Vec::new();
        let mut guard = self.queues.lock().unwrap();
        for q in guard.drain(..) {
            let pts = q.points.lock().unwrap();
            for &(offset, val) in pts.iter() {
                out.push(PluginEvent::ParamChange {
                    frame: offset.max(0) as u32,
                    id: q.id,
                    value: val,
                });
            }
        }
        out
    }
}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.queues.lock().unwrap().len() as int32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        let guard = self.queues.lock().unwrap();
        usize::try_from(index)
            .ok()
            .and_then(|i| guard.get(i))
            .map_or(ptr::null_mut(), |q| {
                q.as_com_ref::<IParamValueQueue>().unwrap().as_ptr()
            })
    }
    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if id.is_null() {
            return ptr::null_mut();
        }
        let pid = *id;
        let mut guard = self.queues.lock().unwrap();
        if let Some((idx, q)) = guard.iter().enumerate().find(|(_, q)| q.id == pid) {
            if !index.is_null() {
                *index = idx as int32;
            }
            return q.as_com_ref::<IParamValueQueue>().unwrap().as_ptr();
        }
        let q = ParamQueue::new(pid);
        let ptr = q.as_com_ref::<IParamValueQueue>().unwrap().as_ptr();
        guard.push(q);
        if !index.is_null() {
            *index = (guard.len() - 1) as int32;
        }
        ptr
    }
}

struct EventList {
    events: Mutex<Vec<Event>>,
}

impl EventList {
    fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            events: Mutex::new(Vec::new()),
        })
    }

    fn clear(&self) {
        self.events.lock().unwrap().clear();
    }

    fn push(&self, ev: Event) {
        self.events.lock().unwrap().push(ev);
    }
}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        self.events.lock().unwrap().len() as int32
    }
    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        if e.is_null() {
            return kInvalidArgument;
        }
        let guard = self.events.lock().unwrap();
        let Some(&ev) = usize::try_from(index).ok().and_then(|i| guard.get(i)) else {
            return kInvalidArgument;
        };
        *e = ev;
        kResultOk
    }
    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        if e.is_null() {
            return kInvalidArgument;
        }
        self.events.lock().unwrap().push(*e);
        kResultOk
    }
}

struct ComponentHandler {
    edits: Mutex<Vec<(ParamID, ParamValue)>>,
    restart_flags: AtomicI32,
}

impl ComponentHandler {
    fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            edits: Mutex::new(Vec::new()),
            restart_flags: AtomicI32::new(0),
        })
    }

    fn drain_edits(&self) -> Vec<(ParamID, ParamValue)> {
        std::mem::take(&mut *self.edits.lock().unwrap())
    }

    fn take_restart_flags(&self) -> i32 {
        self.restart_flags.swap(0, Ordering::AcqRel)
    }
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value_normalized: ParamValue) -> tresult {
        self.edits.lock().unwrap().push((id, value_normalized));
        kResultOk
    }
    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.restart_flags.fetch_or(flags, Ordering::AcqRel);
        kResultOk
    }
}

struct PlugFrame {
    requested_w: AtomicU32,
    requested_h: AtomicU32,
}

impl PlugFrame {
    fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            requested_w: AtomicU32::new(0),
            requested_h: AtomicU32::new(0),
        })
    }

    fn take_resize(&self) -> Option<GuiSize> {
        let w = self.requested_w.swap(0, Ordering::AcqRel);
        let h = self.requested_h.swap(0, Ordering::AcqRel);
        (w > 0 && h > 0).then_some(GuiSize {
            width: w,
            height: h,
        })
    }
}

impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> tresult {
        if new_size.is_null() {
            return kInvalidArgument;
        }
        let r = *new_size;
        let w = (r.right - r.left).max(1) as u32;
        let h = (r.bottom - r.top).max(1) as u32;
        self.requested_w.store(w, Ordering::Release);
        self.requested_h.store(h, Ordering::Release);
        if let Some(v) = vst3::ComRef::<IPlugView>::from_raw(view) {
            let mut rect = r;
            let _ = v.onSize(&mut rect);
        }
        kResultOk
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

// SDK enums vary in signedness by target. COM method arguments and
// struct fields have fixed widths on every target.
fn abi<T: TryFrom<i64>>(value: impl Into<i64>) -> T {
    T::try_from(value.into()).unwrap_or_else(|_| panic!("VST3 constant outside ABI range"))
}

fn char8_to_string(slice: &[char8]) -> String {
    let bytes: &[u8] = bytemuck::cast_slice(slice);
    String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap()).into_owned()
}

fn str128_to_string(slice: &String128) -> String {
    let u16s: &[u16] = bytemuck::cast_slice(slice);
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    String::from_utf16_lossy(&u16s[..end])
}

fn write_str128(dst: &mut String128, text: &str) {
    dst.fill(0);
    for (slot, unit) in dst.iter_mut().take(127).zip(text.encode_utf16()) {
        *slot = unit as char16;
    }
}

fn tuid_to_hex(cid: TUID) -> String {
    let bytes: [u8; 16] = unsafe { std::mem::transmute(cid) };
    format!("{:X}", uuid::Uuid::from_bytes_le(bytes).simple())
}

fn speaker_arrangement(channels: usize) -> u64 {
    match channels {
        0 => 0,
        1 => SpeakerArr::kMono,
        2 => SpeakerArr::kStereo,
        _ => (1u64 << channels.min(63)) - 1,
    }
}

// ---------------------------------------------------------------------------
// Module lifetime (process-wide ref-counted per binary path)
// ---------------------------------------------------------------------------

static MODULES: LazyLock<Mutex<BTreeMap<PathBuf, Weak<Module>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

struct Module {
    key: PathBuf,
    #[cfg(target_os = "windows")]
    _library: libloading::Library,
    #[cfg(target_os = "windows")]
    get_factory: unsafe extern "system" fn() -> *mut IPluginFactory,
    #[cfg(target_os = "windows")]
    exit_dll: Option<unsafe extern "system" fn() -> bool>,
    #[cfg(unix)]
    handle: *mut c_void,
    #[cfg(unix)]
    get_factory: unsafe extern "C" fn() -> *mut IPluginFactory,
    #[cfg(all(unix, not(target_os = "macos")))]
    module_exit: Option<unsafe extern "C" fn() -> bool>,
}

// SAFETY: OS dynamic library handle and symbol pointers are immutable after
// load and serialized via `MODULES` during unload in Drop.
unsafe impl Send for Module {}
unsafe impl Sync for Module {}

impl Drop for Module {
    fn drop(&mut self) {
        let mut cache = MODULES.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(target_os = "windows")]
        if let Some(exit) = self.exit_dll {
            unsafe {
                let _ = exit();
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(exit) = self.module_exit {
            unsafe {
                let _ = exit();
            }
        }
        #[cfg(unix)]
        if !self.handle.is_null() {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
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

        unsafe {
            #[cfg(target_os = "windows")]
            {
                // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS
                const FLAGS: u32 = 0x0000_0100 | 0x0000_1000;
                let lib = libloading::Library::from(
                    libloading::os::windows::Library::load_with_flags(path, FLAGS).with_context(
                        || format!("unable to load VST3 module {}", path.display()),
                    )?,
                );
                type GetFactoryProc = unsafe extern "system" fn() -> *mut IPluginFactory;
                let get_factory = *lib
                    .get::<GetFactoryProc>(b"GetPluginFactory\0")
                    .context("missing VST3 GetPluginFactory")?;
                if let Ok(init) = lib.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0") {
                    ensure!(init(), "VST3 InitDll failed");
                }
                let exit_dll = lib
                    .get::<unsafe extern "system" fn() -> bool>(b"ExitDll\0")
                    .ok()
                    .map(|f| *f);
                let module = Arc::new(Self {
                    key: key.clone(),
                    _library: lib,
                    get_factory,
                    exit_dll,
                });
                cache.insert(key, Arc::downgrade(&module));
                Ok(module)
            }

            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                let c_path = CString::new(path.as_os_str().as_bytes())?;
                let handle = libc::dlopen(c_path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                ensure!(
                    !handle.is_null(),
                    "unable to load VST3 module {}",
                    path.display()
                );
                let sym = |name: &[u8]| libc::dlsym(handle, name.as_ptr().cast());
                #[cfg(not(target_os = "macos"))]
                let module_exit = {
                    let init_ptr = sym(b"ModuleEntry\0");
                    if !init_ptr.is_null() {
                        let init: unsafe extern "C" fn(*mut c_void) -> bool =
                            std::mem::transmute(init_ptr);
                        if !init(handle) {
                            libc::dlclose(handle);
                            bail!("VST3 ModuleEntry failed");
                        }
                    }
                    let exit_ptr = sym(b"ModuleExit\0");
                    (!exit_ptr.is_null()).then(|| {
                        std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> bool>(exit_ptr)
                    })
                };
                let factory_ptr = sym(b"GetPluginFactory\0");
                if factory_ptr.is_null() {
                    #[cfg(not(target_os = "macos"))]
                    if let Some(exit) = module_exit {
                        let _ = exit();
                    }
                    libc::dlclose(handle);
                    bail!("missing VST3 GetPluginFactory");
                }
                let get_factory: unsafe extern "C" fn() -> *mut IPluginFactory =
                    std::mem::transmute(factory_ptr);
                let module = Arc::new(Self {
                    key: key.clone(),
                    handle,
                    get_factory,
                    #[cfg(not(target_os = "macos"))]
                    module_exit,
                });
                cache.insert(key, Arc::downgrade(&module));
                Ok(module)
            }
        }
    }

    fn factory(&self) -> Result<ComPtr<IPluginFactory>> {
        let raw = unsafe { (self.get_factory)() };
        unsafe { ComPtr::from_raw(raw) }.context("missing VST3 IPluginFactory")
    }
}

// ---------------------------------------------------------------------------
// Audio bus scratch buffers
// ---------------------------------------------------------------------------

struct VstBuses {
    widths: Vec<usize>,
    main_channels: usize,
    total_channels: usize,
    block: usize,
    data: Vec<f32>,
    planes: Vec<*mut f32>,
    buffers: Vec<AudioBusBuffers>,
}

impl VstBuses {
    fn from_ports(ports: &[AudioPortInfo], block: usize) -> Result<Self> {
        let widths: Vec<usize> = ports.iter().map(|p| p.channels as usize).collect();
        let main_channels = ports.first().map_or(0, |p| p.channels as usize);
        let total_channels: usize = widths.iter().sum();
        let len = total_channels
            .checked_mul(block)
            .context("VST3 audio layout too large")?;
        Ok(Self {
            widths,
            main_channels,
            total_channels,
            block,
            data: vec![0.0; len],
            planes: Vec::with_capacity(total_channels),
            buffers: Vec::with_capacity(ports.len()),
        })
    }

    fn bind(&mut self, offset: usize) {
        self.planes.clear();
        if self.block > 0 && self.total_channels > 0 {
            for ch in self.data.chunks_mut(self.block) {
                // SAFETY: `offset < self.block` is enforced by callers.
                self.planes.push(unsafe { ch.as_mut_ptr().add(offset) });
            }
        }
        self.buffers.clear();
        let mut planes = self.planes.as_mut_slice();
        for &width in &self.widths {
            let (bus, rest) = planes.split_at_mut(width);
            planes = rest;
            self.buffers.push(AudioBusBuffers {
                numChannels: width as int32,
                silenceFlags: 0,
                __field0: AudioBusBuffers__type0 {
                    channelBuffers32: if bus.is_empty() {
                        ptr::null_mut()
                    } else {
                        bus.as_mut_ptr()
                    },
                },
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Vst3Plugin
// ---------------------------------------------------------------------------

/// Persistent pure-Rust VST3 plugin instance (instrument or effect).
pub struct Vst3Plugin {
    descriptor: PluginDescriptor,
    // Ordered carefully for teardown in Drop::drop!
    view: Option<ComPtr<IPlugView>>,
    frame: Option<ComWrapper<PlugFrame>>,
    controller: Option<ComPtr<IEditController>>,
    separate_controller: bool,
    connected: bool,
    processor: ComPtr<IAudioProcessor>,
    component: ComPtr<IComponent>,
    _factory: ComPtr<IPluginFactory>,
    handler: ComWrapper<ComponentHandler>,
    host_changes: Vec<(ParamID, ParamValue)>,
    _host: ComWrapper<HostApp>,
    in_params: ComWrapper<ParamChanges>,
    out_params: ComWrapper<ParamChanges>,
    in_events: ComWrapper<EventList>,
    out_events: ComWrapper<EventList>,
    active: bool,
    processing: bool,
    sample_rate: f64,
    max_block: usize,
    mode: ProcessMode,
    ins: VstBuses,
    outs: VstBuses,
    event_bus_count: i32,
    writable_params: BTreeMap<u32, ParameterInfo>,
    program_change_params: BTreeMap<i32, u32>,
    /// Keep the OS shared library loaded until AFTER every COM object drops.
    _module: Option<Arc<Module>>,
}

// SAFETY: `Vst3Plugin` holds exclusive ownership of its COM pointers and host
// wrappers. Moving it between threads transfers ownership without aliasing.
unsafe impl Send for Vst3Plugin {}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        self.close_gui();
        self.deactivate();
        unsafe {
            if self.connected {
                if let (Some(comp_cp), Some(ctrl_cp)) = (
                    self.component.cast::<IConnectionPoint>(),
                    self.controller
                        .as_ref()
                        .and_then(|c| c.cast::<IConnectionPoint>()),
                ) {
                    let _ = comp_cp.disconnect(ctrl_cp.as_ptr());
                    let _ = ctrl_cp.disconnect(comp_cp.as_ptr());
                }
                self.connected = false;
            }
            if let Some(ctrl) = &self.controller {
                let _ = ctrl.setComponentHandler(ptr::null_mut());
                if self.separate_controller {
                    let _ = ctrl.terminate();
                }
            }
            let _ = self.component.terminate();
        }
    }
}

impl Vst3Plugin {
    /// Load a VST3 module binary from disk and instantiate audio class `index`.
    pub fn open(path: &Path, index: u32) -> Result<Self> {
        let module = Module::load(path)?;
        let factory = module.factory()?;
        let mut plugin = Self::open_with_factory(Some(module), factory, index)?;
        plugin.descriptor.path = Some(path.to_path_buf());
        Ok(plugin)
    }

    /// Instantiate a VST3 audio class from an already-loaded `IPluginFactory`.
    /// Used by in-process synthetic VST3 tests on every OS.
    #[cfg(test)]
    pub(crate) fn from_factory(factory: ComPtr<IPluginFactory>, index: u32) -> Result<Self> {
        Self::open_with_factory(None, factory, index)
    }

    // IMPORTANT: `module` MUST precede `factory` so Rust's reverse-order
    // parameter teardown drops `factory` BEFORE `module` on every error path.
    fn open_with_factory(
        module: Option<Arc<Module>>,
        factory: ComPtr<IPluginFactory>,
        index: u32,
    ) -> Result<Self> {
        let host = ComWrapper::new(HostApp);
        let handler = ComponentHandler::new();

        unsafe {
            let mut factory_info: PFactoryInfo = std::mem::zeroed();
            let _ = factory.getFactoryInfo(&mut factory_info);
            let mut vendor = char8_to_string(&factory_info.vendor);
            let mut name = String::new();
            let mut version = String::new();
            let mut sub_categories = String::new();
            let mut cid: TUID = [0; 16];

            let total_classes = factory.countClasses();
            let mut audio_classes = 0u32;
            let mut selected_i = -1i32;
            for i in 0..total_classes {
                let mut info: PClassInfo = std::mem::zeroed();
                if factory.getClassInfo(i, &mut info) != kResultOk {
                    continue;
                }
                let cat = char8_to_string(&info.category);
                if cat.as_bytes() != AUDIO_EFFECT_CATEGORY {
                    continue;
                }
                if audio_classes == index {
                    selected_i = i;
                    name = char8_to_string(&info.name);
                    cid = info.cid;
                }
                audio_classes += 1;
            }
            ensure!(
                selected_i >= 0,
                "invalid VST3 audio class index {index} (count {audio_classes})"
            );

            if let Some(f2) = factory.cast::<IPluginFactory2>() {
                let mut info2: PClassInfo2 = std::mem::zeroed();
                if f2.getClassInfo2(selected_i, &mut info2) == kResultOk {
                    let v2 = char8_to_string(&info2.vendor);
                    if !v2.is_empty() {
                        vendor = v2;
                    }
                    version = char8_to_string(&info2.version);
                    sub_categories = char8_to_string(&info2.subCategories);
                }
            }

            let mut comp_raw: *mut c_void = ptr::null_mut();
            let iid_comp: TUID = std::mem::transmute(IComponent::IID);
            ensure!(
                factory.createInstance(cid.as_ptr(), iid_comp.as_ptr(), &mut comp_raw,)
                    == kResultOk
                    && !comp_raw.is_null(),
                "cannot instantiate VST3 IComponent"
            );
            let component =
                ComPtr::<IComponent>::from_raw(comp_raw.cast()).context("null VST3 IComponent")?;

            let host_unknown = host
                .as_com_ref::<IHostApplication>()
                .unwrap()
                .upcast::<FUnknown>();
            ensure!(
                component.initialize(host_unknown.as_ptr()) == kResultOk,
                "VST3 IComponent::initialize failed"
            );

            let processor = component
                .cast::<IAudioProcessor>()
                .context("VST3 component does not implement IAudioProcessor")?;

            let mut separate_controller = false;
            let controller = if let Some(ctrl) = component.cast::<IEditController>() {
                Some(ctrl)
            } else {
                let mut ctrl_cid: TUID = [0; 16];
                if component.getControllerClassId(&mut ctrl_cid) == kResultOk && ctrl_cid != [0; 16]
                {
                    let mut ctrl_raw: *mut c_void = ptr::null_mut();
                    let iid_ctrl: TUID = std::mem::transmute(IEditController::IID);
                    if factory.createInstance(ctrl_cid.as_ptr(), iid_ctrl.as_ptr(), &mut ctrl_raw)
                        == kResultOk
                        && !ctrl_raw.is_null()
                    {
                        let ctrl = ComPtr::<IEditController>::from_raw(ctrl_raw.cast())
                            .context("null VST3 IEditController")?;
                        ensure!(
                            ctrl.initialize(host_unknown.as_ptr()) == kResultOk,
                            "VST3 IEditController::initialize failed"
                        );
                        separate_controller = true;
                        Some(ctrl)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };

            let mut connected = false;
            if let Some(ctrl) = &controller {
                let _ = ctrl.setComponentHandler(
                    handler.as_com_ref::<IComponentHandler>().unwrap().as_ptr(),
                );
                if separate_controller {
                    if let (Some(comp_cp), Some(ctrl_cp)) = (
                        component.cast::<IConnectionPoint>(),
                        ctrl.cast::<IConnectionPoint>(),
                    ) {
                        let _ = comp_cp.connect(ctrl_cp.as_ptr());
                        let _ = ctrl_cp.connect(comp_cp.as_ptr());
                        connected = true;
                    }
                }
            }

            // Initial state check and component -> controller synchronization.
            let init_stream = MemStream::empty();
            let has_state = component
                .getState(init_stream.as_com_ref::<IBStream>().unwrap().as_ptr())
                == kResultOk
                && !init_stream.take_bytes().unwrap_or_default().is_empty();
            if separate_controller && has_state {
                if let Some(ctrl) = &controller {
                    init_stream.rewind();
                    let _ = ctrl
                        .setComponentState(init_stream.as_com_ref::<IBStream>().unwrap().as_ptr());
                }
            }

            // Inspect audio and event buses.
            let mut input_ports = Vec::new();
            let mut output_ports = Vec::new();
            let mut inputs = 0u64;
            let mut outputs = 0u64;
            for (dir, list, total) in [
                (abi::<i32>(kInput), &mut input_ports, &mut inputs),
                (abi::<i32>(kOutput), &mut output_ports, &mut outputs),
            ] {
                let buses = component.getBusCount(abi::<i32>(kAudio), dir).max(0);
                for i in 0..buses {
                    let mut info: BusInfo = std::mem::zeroed();
                    if component.getBusInfo(abi::<i32>(kAudio), dir, i, &mut info) == kResultOk {
                        let ch = info.channelCount.max(0) as u32;
                        *total += u64::from(ch);
                        list.push(AudioPortInfo {
                            id: i as u32,
                            name: str128_to_string(&info.name),
                            channels: ch,
                            main: info.busType == abi::<i32>(kMain),
                        });
                    }
                }
            }

            let event_bus_count = component
                .getBusCount(abi::<i32>(kEvent), abi::<i32>(kInput))
                .max(0);
            let mut note_inputs = Vec::new();
            for i in 0..event_bus_count {
                let mut info: BusInfo = std::mem::zeroed();
                if component.getBusInfo(abi::<i32>(kEvent), abi::<i32>(kInput), i, &mut info)
                    == kResultOk
                {
                    note_inputs.push(NotePortInfo {
                        id: i as u32,
                        name: str128_to_string(&info.name),
                        supports_clap: false,
                        supports_midi: true,
                    });
                }
            }

            let latency_samples = processor.getLatencySamples();
            let tail_samples = processor.getTailSamples();

            // Check GUI availability without attaching a window.
            let has_gui = controller.as_ref().is_some_and(|ctrl| {
                let raw_view = ctrl.createView(ViewType::kEditor);
                if let Some(v) = ComPtr::<IPlugView>::from_raw(raw_view) {
                    v.isPlatformTypeSupported(native_platform_type()) == kResultOk
                } else {
                    false
                }
            });

            // Classify Instrument vs Effect from subCategories with bus fallback.
            let cats: Vec<&str> = sub_categories.split('|').collect();
            let has_inst = cats.iter().any(|c| c.eq_ignore_ascii_case("Instrument"));
            let has_fx = cats.iter().any(|c| c.eq_ignore_ascii_case("Fx"));
            let is_instrument =
                has_inst || (!has_fx && event_bus_count > 0 && inputs == 0 && outputs > 0);
            let is_effect = has_fx || (!is_instrument && inputs > 0 && outputs > 0);
            let category = if is_instrument {
                PluginCategory::Instrument
            } else if is_effect {
                PluginCategory::Effect
            } else {
                PluginCategory::Other
            };

            let descriptor = PluginDescriptor {
                format: PluginFormat::Vst3,
                id: tuid_to_hex(cid),
                name,
                vendor,
                version,
                index,
                count: audio_classes,
                category,
                capabilities: PluginCapabilities {
                    is_instrument,
                    is_effect,
                    has_params: false,
                    param_count: 0,
                    has_state,
                    has_presets: false,
                    has_gui,
                    supports_note_input: event_bus_count > 0 || is_instrument,
                    audio_inputs: inputs as usize,
                    audio_outputs: outputs as usize,
                    latency_samples,
                    tail_samples,
                    structured_state: false,
                    custom_tools: false,
                },
                inputs,
                outputs,
                input_ports,
                output_ports,
                note_inputs,
                params: Vec::new(),
                presets: Vec::new(),
                path: None,
                binary_sha256: None,
            };

            let mut plugin = Self {
                descriptor,
                view: None,
                frame: None,
                controller,
                separate_controller,
                connected,
                processor,
                component,
                _factory: factory,
                handler,
                host_changes: Vec::new(),
                _host: host,
                in_params: ParamChanges::new(),
                out_params: ParamChanges::new(),
                in_events: EventList::new(),
                out_events: EventList::new(),
                active: false,
                processing: false,
                sample_rate: 48_000.0,
                max_block: 512,
                mode: ProcessMode::Realtime,
                ins: VstBuses::from_ports(&[], 0)?,
                outs: VstBuses::from_ports(&[], 0)?,
                event_bus_count,
                writable_params: BTreeMap::new(),
                program_change_params: BTreeMap::new(),
                _module: module,
            };

            plugin.refresh_params_and_presets()?;
            Ok(plugin)
        }
    }

    /// Read any pending GUI resize requested via `IPlugFrame::resizeView`.
    pub fn take_gui_resize(&self) -> Option<GuiSize> {
        self.frame.as_ref().and_then(|f| f.take_resize())
    }

    /// Save raw `IComponent::getState` bytes only (used for legacy Batch compatibility).
    pub fn save_component_state_raw(&self) -> Result<Option<Vec<u8>>> {
        let stream = MemStream::empty();
        let ok = unsafe {
            self.component
                .getState(stream.as_com_ref::<IBStream>().unwrap().as_ptr())
        };
        if ok != kResultOk {
            return Ok(None);
        }
        let bytes = stream.take_bytes()?;
        Ok((!bytes.is_empty()).then_some(bytes))
    }

    fn refresh_params_and_presets(&mut self) -> Result<()> {
        self.writable_params.clear();
        self.program_change_params.clear();
        let Some(ctrl) = &self.controller else {
            return Ok(());
        };
        unsafe {
            // Query unit hierarchy and program lists via IUnitInfo if supported.
            let mut unit_parents: BTreeMap<i32, (i32, String, i32)> = BTreeMap::new();
            let mut presets = Vec::new();
            if let Some(unit_info) = ctrl.cast::<IUnitInfo>() {
                let unit_count = unit_info.getUnitCount().max(0);
                for i in 0..unit_count {
                    let mut info: UnitInfo = std::mem::zeroed();
                    if unit_info.getUnitInfo(i, &mut info) == kResultOk {
                        unit_parents.insert(
                            info.id,
                            (
                                info.parentUnitId,
                                str128_to_string(&info.name),
                                info.programListId,
                            ),
                        );
                    }
                }
                let list_count = unit_info.getProgramListCount().max(0);
                for i in 0..list_count {
                    let mut list_info: ProgramListInfo = std::mem::zeroed();
                    if unit_info.getProgramListInfo(i, &mut list_info) == kResultOk {
                        let count = list_info.programCount.clamp(0, 4096) as usize;
                        for prog in 0..count {
                            let mut pname: String128 = [0; 128];
                            if unit_info.getProgramName(list_info.id, prog as int32, &mut pname)
                                == kResultOk
                            {
                                presets.push(PresetInfo {
                                    index: prog,
                                    list_id: list_info.id,
                                    name: str128_to_string(&pname),
                                    uri: None,
                                    load_key: None,
                                });
                            }
                        }
                    }
                }
            }

            let resolve_unit_path = |mut uid: i32| -> String {
                let mut parts = Vec::new();
                let mut depth = 0;
                while uid != 0 && depth < 16 {
                    let Some((parent, name, _)) = unit_parents.get(&uid) else {
                        break;
                    };
                    if !name.is_empty() && !name.eq_ignore_ascii_case("Root") {
                        parts.push(name.clone());
                    }
                    if *parent == uid {
                        break;
                    }
                    uid = *parent;
                    depth += 1;
                }
                parts.reverse();
                parts.join("/")
            };

            let count = ctrl.getParameterCount();
            ensure!(
                (0..=100_000).contains(&count),
                "invalid VST3 parameter count {count}"
            );
            let mut params = Vec::with_capacity(count as usize);
            for i in 0..count {
                let mut info: ParameterInfo = std::mem::zeroed();
                if ctrl.getParameterInfo(i, &mut info) != kResultOk {
                    continue;
                }
                let readonly = info.flags & kIsReadOnly != 0;
                if !readonly {
                    self.writable_params.insert(info.id, info);
                }
                if info.flags & kIsProgramChange != 0 {
                    if let Some((_, _, list_id)) = unit_parents.get(&info.unitId) {
                        if *list_id >= 0 {
                            self.program_change_params.insert(*list_id, info.id);
                        }
                    }
                }
                let value = ctrl.getParamNormalized(info.id);
                let mut formatted: String128 = [0; 128];
                let display =
                    if ctrl.getParamStringByValue(info.id, value, &mut formatted) == kResultOk {
                        let s = str128_to_string(&formatted);
                        (!s.is_empty()).then_some(s)
                    } else {
                        None
                    };
                let steps = info.stepCount.max(0) as u32;
                params.push(ParamInfo {
                    id: info.id,
                    name: str128_to_string(&info.title),
                    module: resolve_unit_path(info.unitId),
                    unit: str128_to_string(&info.units),
                    flags: info.flags as u32,
                    min: 0.0,
                    max: 1.0,
                    default: info.defaultNormalizedValue,
                    value: Some(value),
                    display,
                    steps,
                    readonly,
                    automatable: info.flags & kCanAutomate != 0,
                    stepped: steps > 0,
                    bypass: info.flags & kIsBypass != 0,
                });
            }

            self.descriptor.capabilities.has_params = !params.is_empty();
            self.descriptor.capabilities.param_count = params.len();
            self.descriptor.capabilities.has_presets = !presets.is_empty();
            self.descriptor.params = params;
            self.descriptor.presets = presets;
        }
        Ok(())
    }

    fn map_midi_cc(&self, channel: u8, ctrl_num: int16) -> Option<ParamID> {
        let ctrl = self.controller.as_ref()?;
        let midi = ctrl.cast::<IMidiMapping>()?;
        let mut pid: ParamID = 0;
        let ok =
            unsafe { midi.getMidiControllerAssignment(0, i16::from(channel), ctrl_num, &mut pid) };
        (ok == kResultOk).then_some(pid)
    }

    fn process_subblock(
        &mut self,
        offset: usize,
        count: usize,
        block_events: &[PluginEvent],
        transport: &TransportInfo,
        outgoing: &mut Vec<PluginEvent>,
    ) -> Result<()> {
        self.in_params.clear();
        self.out_params.clear();
        self.in_events.clear();
        self.out_events.clear();

        for (id, value) in self.host_changes.drain(..) {
            self.in_params.add_point(id, 0, value);
        }
        let beat_at = |frame: usize| {
            transport.ppq_pos + frame as f64 * transport.tempo / (60. * self.sample_rate)
        };
        let sub_start = offset as u32;
        for ev in block_events {
            let local_frame = ev.frame().saturating_sub(sub_start) as int32;
            match *ev {
                PluginEvent::NoteOn {
                    channel,
                    key,
                    velocity,
                    note_id,
                    ..
                } => {
                    self.in_events.push(Event {
                        busIndex: 0,
                        sampleOffset: local_frame,
                        ppqPosition: beat_at(ev.frame() as usize),
                        flags: 0,
                        r#type: abi::<u16>(kNoteOnEvent),
                        __field0: Event__type0 {
                            noteOn: NoteOnEvent {
                                channel: i16::from(channel),
                                pitch: i16::from(key),
                                tuning: 0.0,
                                velocity: velocity.clamp(0.0, 1.0),
                                length: 0,
                                noteId: note_id,
                            },
                        },
                    });
                }
                PluginEvent::NoteOff {
                    channel,
                    key,
                    velocity,
                    note_id,
                    ..
                } => {
                    self.in_events.push(Event {
                        busIndex: 0,
                        sampleOffset: local_frame,
                        ppqPosition: beat_at(ev.frame() as usize),
                        flags: 0,
                        r#type: abi::<u16>(kNoteOffEvent),
                        __field0: Event__type0 {
                            noteOff: NoteOffEvent {
                                channel: i16::from(channel),
                                pitch: i16::from(key),
                                velocity: velocity.clamp(0.0, 1.0),
                                noteId: note_id,
                                tuning: 0.0,
                            },
                        },
                    });
                }
                PluginEvent::NoteChoke {
                    channel,
                    key,
                    note_id,
                    ..
                } => {
                    self.in_events.push(Event {
                        busIndex: 0,
                        sampleOffset: local_frame,
                        ppqPosition: beat_at(ev.frame() as usize),
                        flags: 0,
                        r#type: abi::<u16>(kNoteOffEvent),
                        __field0: Event__type0 {
                            noteOff: NoteOffEvent {
                                channel: i16::from(channel),
                                pitch: i16::from(key),
                                velocity: 0.0,
                                noteId: note_id,
                                tuning: 0.0,
                            },
                        },
                    });
                }
                PluginEvent::MidiCc {
                    channel, cc, value, ..
                } => {
                    if let Some(pid) = self.map_midi_cc(channel, i16::from(cc)) {
                        let norm = f64::from(value & 0x7F) / 127.0;
                        self.in_params.add_point(pid, local_frame, norm);
                        if let Some(ctrl) = &self.controller {
                            unsafe {
                                let _ = ctrl.setParamNormalized(pid, norm);
                            }
                        }
                    }
                }
                PluginEvent::PitchBend { channel, value, .. } => {
                    if let Some(pid) = self.map_midi_cc(channel, abi::<int16>(kPitchBend)) {
                        let norm = (f64::from(value) + 8192.0) / 16383.0;
                        let norm = norm.clamp(0.0, 1.0);
                        self.in_params.add_point(pid, local_frame, norm);
                        if let Some(ctrl) = &self.controller {
                            unsafe {
                                let _ = ctrl.setParamNormalized(pid, norm);
                            }
                        }
                    }
                }
                PluginEvent::ParamChange { id, value, .. } => {
                    ensure!(
                        self.writable_params.contains_key(&id),
                        "unknown or read-only VST3 parameter {id}"
                    );
                    ensure!(
                        (0.0..=1.0).contains(&value),
                        "VST3 parameter {id} value {value} must be normalized in 0..=1"
                    );
                    self.in_params.add_point(id, local_frame, value);
                    if let Some(ctrl) = &self.controller {
                        unsafe {
                            let _ = ctrl.setParamNormalized(id, value);
                        }
                    }
                }
            }
        }

        // Also forward any UI edits recorded by IComponentHandler::performEdit.
        for (pid, norm) in self.handler.drain_edits() {
            self.in_params.add_point(pid, 0, norm);
            outgoing.push(PluginEvent::ParamChange {
                frame: sub_start,
                id: pid,
                value: norm,
            });
        }

        self.ins.bind(offset);
        self.outs.bind(offset);

        let mut state =
            abi::<uint32>(kTempoValid | kProjectTimeMusicValid | kBarPositionValid | kTimeSigValid);
        if transport.playing {
            state |= abi::<uint32>(kPlaying);
        }
        if transport.recording {
            state |= abi::<uint32>(kRecording);
        }
        if transport.looping.is_some() {
            state |= abi::<uint32>(kCycleActive | kCycleValid);
        }
        let mut ctx: ProcessContext = unsafe { std::mem::zeroed() };
        ctx.state = state;
        ctx.sampleRate = self.sample_rate;
        ctx.projectTimeSamples = transport.sample_pos + offset as i64;
        ctx.tempo = transport.tempo;
        ctx.projectTimeMusic = beat_at(offset);
        ctx.barPositionMusic = transport.bar_start_ppq;
        if transport.time_sig_den > 0 && transport.time_sig_num > 0 {
            let bar = 4. * f64::from(transport.time_sig_num) / f64::from(transport.time_sig_den);
            ctx.barPositionMusic +=
                ((ctx.projectTimeMusic - transport.bar_start_ppq) / bar).floor() * bar;
        }
        ctx.timeSigNumerator = transport.time_sig_num;
        ctx.timeSigDenominator = transport.time_sig_den;
        if let Some(looped) = transport.looping {
            ctx.cycleStartMusic = looped.start_ppq;
            ctx.cycleEndMusic = looped.end_ppq;
        }

        let mut data = ProcessData {
            processMode: match self.mode {
                ProcessMode::Realtime => abi::<i32>(kRealtime),
                ProcessMode::Offline => abi::<i32>(kOffline),
            },
            symbolicSampleSize: abi::<i32>(kSample32),
            numSamples: count as int32,
            numInputs: self.ins.buffers.len() as int32,
            numOutputs: self.outs.buffers.len() as int32,
            inputs: if self.ins.buffers.is_empty() {
                ptr::null_mut()
            } else {
                self.ins.buffers.as_mut_ptr()
            },
            outputs: if self.outs.buffers.is_empty() {
                ptr::null_mut()
            } else {
                self.outs.buffers.as_mut_ptr()
            },
            inputParameterChanges: self
                .in_params
                .as_com_ref::<IParameterChanges>()
                .unwrap()
                .as_ptr(),
            outputParameterChanges: self
                .out_params
                .as_com_ref::<IParameterChanges>()
                .unwrap()
                .as_ptr(),
            inputEvents: self.in_events.as_com_ref::<IEventList>().unwrap().as_ptr(),
            outputEvents: self.out_events.as_com_ref::<IEventList>().unwrap().as_ptr(),
            processContext: &mut ctx,
        };

        let status = unsafe { self.processor.process(&mut data) };
        ensure!(
            status == kResultOk,
            "VST3 block processing failed ({status})"
        );

        for mut ev in self.out_params.drain_events() {
            if let PluginEvent::ParamChange { ref mut frame, .. } = ev {
                *frame += sub_start;
            }
            outgoing.push(ev);
        }
        Ok(())
    }
}

fn native_platform_type() -> FIDString {
    #[cfg(target_os = "windows")]
    {
        vst3::Steinberg::kPlatformTypeHWND
    }
    #[cfg(target_os = "macos")]
    {
        vst3::Steinberg::kPlatformTypeNSView
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        vst3::Steinberg::kPlatformTypeX11EmbedWindowID
    }
}

impl PluginInstance for Vst3Plugin {
    fn descriptor(&self) -> &PluginDescriptor {
        &self.descriptor
    }

    fn activate(&mut self, sample_rate: f64, max_block: usize, mode: ProcessMode) -> Result<()> {
        ensure!(
            sample_rate > 0.0 && max_block > 0,
            "invalid VST3 sample_rate or max_block"
        );
        self.deactivate();
        self.ins = VstBuses::from_ports(&self.descriptor.input_ports, max_block)?;
        self.outs = VstBuses::from_ports(&self.descriptor.output_ports, max_block)?;
        ensure!(
            self.outs.total_channels > 0,
            "VST3 plugin declares no audio output buses"
        );
        unsafe {
            if mode == ProcessMode::Offline {
                let _ = self.component.setIoMode(abi::<i32>(kOfflineProcessing));
            }
            ensure!(
                self.processor.canProcessSampleSize(abi::<i32>(kSample32)) == kResultOk,
                "VST3 plugin does not support 32-bit float audio"
            );

            // Negotiate bus arrangements matching the plugin's declared buses.
            let mut in_arr: Vec<u64> = self
                .ins
                .widths
                .iter()
                .map(|&w| speaker_arrangement(w))
                .collect();
            let mut out_arr: Vec<u64> = self
                .outs
                .widths
                .iter()
                .map(|&w| speaker_arrangement(w))
                .collect();
            let _ = self.processor.setBusArrangements(
                if in_arr.is_empty() {
                    ptr::null_mut()
                } else {
                    in_arr.as_mut_ptr()
                },
                in_arr.len() as int32,
                out_arr.as_mut_ptr(),
                out_arr.len() as int32,
            );

            let mut setup = ProcessSetup {
                processMode: match mode {
                    ProcessMode::Realtime => abi::<i32>(kRealtime),
                    ProcessMode::Offline => abi::<i32>(kOffline),
                },
                symbolicSampleSize: abi::<i32>(kSample32),
                maxSamplesPerBlock: max_block as int32,
                sampleRate: sample_rate,
            };
            ensure!(
                self.processor.setupProcessing(&mut setup) == kResultOk,
                "VST3 setupProcessing failed"
            );

            // Activate main buses and any default-active buses.
            for (dir, count) in [
                (abi::<i32>(kInput), self.ins.widths.len() as int32),
                (abi::<i32>(kOutput), self.outs.widths.len() as int32),
            ] {
                for i in 0..count {
                    let mut info: BusInfo = std::mem::zeroed();
                    let active_flag = i == 0
                        || (self
                            .component
                            .getBusInfo(abi::<i32>(kAudio), dir, i, &mut info)
                            == kResultOk
                            && info.flags & (abi::<u32>(kDefaultActive)) != 0);
                    let res =
                        self.component
                            .activateBus(abi::<i32>(kAudio), dir, i, active_flag as u8);
                    if i == 0 {
                        ensure!(
                            res == kResultOk || res == kNotImplemented,
                            "VST3 main audio bus activation failed"
                        );
                    }
                }
            }
            for i in 0..self.event_bus_count {
                let _ = self
                    .component
                    .activateBus(abi::<i32>(kEvent), abi::<i32>(kInput), i, 1);
            }

            ensure!(
                self.component.setActive(1) == kResultOk,
                "VST3 component setActive(true) failed"
            );
            self.active = true;

            let start = self.processor.setProcessing(1);
            if start != kResultOk && start != kNotImplemented {
                let _ = self.component.setActive(0);
                self.active = false;
                bail!("VST3 setProcessing(true) failed ({start})");
            }
            self.processing = true;
            self.sample_rate = sample_rate;
            self.max_block = max_block;
            self.mode = mode;
            self.descriptor.capabilities.latency_samples = self.processor.getLatencySamples();
            self.descriptor.capabilities.tail_samples = self.processor.getTailSamples();
        }
        Ok(())
    }

    fn deactivate(&mut self) {
        unsafe {
            if self.processing {
                let _ = self.processor.setProcessing(0);
                self.processing = false;
            }
            if self.active {
                let _ = self.component.setActive(0);
                self.active = false;
            }
        }
    }

    fn reset(&mut self) {
        if self.active {
            unsafe {
                if self.processing {
                    let _ = self.processor.setProcessing(0);
                }
                let _ = self.component.setActive(0);
                let _ = self.component.setActive(1);
                if self.processing {
                    let _ = self.processor.setProcessing(1);
                }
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
        ensure!(self.processing, "VST3 plugin is not active");
        ensure!(
            frames > 0 && frames <= self.max_block,
            "VST3 block size {frames} outside 1..={}",
            self.max_block
        );
        if !inputs.is_empty() {
            ensure!(
                inputs.len() == self.ins.total_channels || inputs.len() == self.ins.main_channels,
                "VST3 input channel count {} does not match main ({}) or total ({})",
                inputs.len(),
                self.ins.main_channels,
                self.ins.total_channels
            );
            for ch in inputs {
                ensure!(
                    ch.len() >= frames,
                    "VST3 input buffer shorter than {frames}"
                );
            }
        }
        ensure!(
            outputs.len() == self.outs.total_channels || outputs.len() == self.outs.main_channels,
            "VST3 output channel count {} does not match main ({}) or total ({})",
            outputs.len(),
            self.outs.main_channels,
            self.outs.total_channels
        );
        for ch in outputs.iter() {
            ensure!(
                ch.len() >= frames,
                "VST3 output buffer shorter than {frames}"
            );
        }

        self.ins.data.fill(0.0);
        self.outs.data.fill(0.0);
        for (c, src) in inputs.iter().enumerate() {
            let dst = &mut self.ins.data[c * self.max_block..c * self.max_block + frames];
            dst.copy_from_slice(&src[..frames]);
        }

        // Validate and sort incoming events stably by frame.
        let mut sorted: Vec<PluginEvent> = events.to_vec();
        for ev in &sorted {
            ensure!(
                (ev.frame() as usize) < frames,
                "VST3 event frame {} outside block length {frames}",
                ev.frame()
            );
        }
        sorted.sort_by_key(PluginEvent::frame);

        // Split sub-blocks at parameter-change frames so step changes always
        // arrive at offset 0 of a sub-block without implying linear ramps.
        let mut splits = Vec::new();
        for ev in &sorted {
            if matches!(ev, PluginEvent::ParamChange { .. }) {
                let f = ev.frame() as usize;
                if f > 0 && splits.last().copied() != Some(f) {
                    splits.push(f);
                }
            }
        }
        splits.push(frames);

        let mut outgoing = Vec::new();
        let mut start = 0usize;
        let mut ev_idx = 0usize;
        for end in splits {
            let mut sub_events = Vec::new();
            while ev_idx < sorted.len() && (sorted[ev_idx].frame() as usize) < end {
                sub_events.push(sorted[ev_idx]);
                ev_idx += 1;
            }
            self.process_subblock(start, end - start, &sub_events, transport, &mut outgoing)?;
            start = end;
        }

        for (c, dst) in outputs.iter_mut().enumerate() {
            let src = &self.outs.data[c * self.max_block..c * self.max_block + frames];
            dst[..frames].copy_from_slice(src);
        }
        Ok(outgoing)
    }

    fn params(&mut self) -> Result<Vec<ParamInfo>> {
        self.refresh_params_and_presets()?;
        Ok(self.descriptor.params.clone())
    }

    fn get_param(&mut self, id: u32) -> Result<f64> {
        let ctrl = self
            .controller
            .as_ref()
            .context("VST3 plugin has no edit controller")?;
        ensure!(
            self.descriptor.params.iter().any(|p| p.id == id),
            "unknown VST3 parameter {id}"
        );
        Ok(unsafe { ctrl.getParamNormalized(id) })
    }

    fn set_param(&mut self, id: u32, value: f64) -> Result<()> {
        ensure!(
            self.writable_params.contains_key(&id),
            "unknown or read-only VST3 parameter {id}"
        );
        ensure!(
            (0.0..=1.0).contains(&value),
            "VST3 parameter {id} value {value} must be normalized in 0..=1"
        );
        if let Some(ctrl) = &self.controller {
            unsafe {
                let _ = ctrl.setParamNormalized(id, value);
            }
        }
        // Queue for the audio processor on the next block (or flush via 0-frame process if active).
        self.host_changes.push((id, value));
        Ok(())
    }

    fn format_param(&mut self, id: u32, value: f64) -> Option<String> {
        let ctrl = self.controller.as_ref()?;
        let mut out: String128 = [0; 128];
        let ok = unsafe { ctrl.getParamStringByValue(id, value, &mut out) };
        if ok == kResultOk {
            let s = str128_to_string(&out);
            (!s.is_empty()).then_some(s)
        } else {
            None
        }
    }

    fn parse_param(&mut self, id: u32, text: &str) -> Option<f64> {
        let ctrl = self.controller.as_ref()?;
        let mut wide: Vec<TChar> = text.encode_utf16().map(|u| u as TChar).collect();
        wide.push(0);
        let mut value = 0.0;
        let ok = unsafe { ctrl.getParamValueByString(id, wide.as_mut_ptr(), &mut value) };
        (ok == kResultOk && (0.0..=1.0).contains(&value)).then_some(value)
    }

    fn save_state(&mut self) -> Result<Option<Vec<u8>>> {
        let comp_stream = MemStream::empty();
        let comp_ok = unsafe {
            self.component
                .getState(comp_stream.as_com_ref::<IBStream>().unwrap().as_ptr())
        };
        let comp_bytes = if comp_ok == kResultOk {
            comp_stream.take_bytes()?
        } else {
            Vec::new()
        };

        let ctrl_bytes = if self.separate_controller {
            if let Some(ctrl) = &self.controller {
                let ctrl_stream = MemStream::empty();
                let ok = unsafe {
                    ctrl.getState(ctrl_stream.as_com_ref::<IBStream>().unwrap().as_ptr())
                };
                if ok == kResultOk {
                    ctrl_stream.take_bytes()?
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        if comp_bytes.is_empty() && ctrl_bytes.is_empty() {
            return Ok(None);
        }

        if ctrl_bytes.is_empty() {
            return Ok(Some(comp_bytes));
        }

        let total = 4 + 4 + comp_bytes.len() + 4 + ctrl_bytes.len();
        ensure!(total <= MAX_STATE, "VST3 state exceeds 64 MiB");
        let mut envelope = Vec::with_capacity(total);
        envelope.extend_from_slice(STATE_ENVELOPE_MAGIC);
        envelope.extend_from_slice(&(comp_bytes.len() as u32).to_le_bytes());
        envelope.extend_from_slice(&comp_bytes);
        envelope.extend_from_slice(&(ctrl_bytes.len() as u32).to_le_bytes());
        envelope.extend_from_slice(&ctrl_bytes);
        Ok(Some(envelope))
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= MAX_STATE, "VST3 state exceeds 64 MiB");
        let (comp_slice, ctrl_slice) = decode_state_envelope(bytes);
        let comp_stream = MemStream::from_bytes(comp_slice);
        let ok = unsafe {
            self.component
                .setState(comp_stream.as_com_ref::<IBStream>().unwrap().as_ptr())
        };
        ensure!(ok == kResultOk, "VST3 component rejected state");
        if let Some(ctrl) = &self.controller {
            if self.separate_controller {
                comp_stream.rewind();
                let _ = unsafe {
                    ctrl.setComponentState(comp_stream.as_com_ref::<IBStream>().unwrap().as_ptr())
                };
                if let Some(ctrl_bytes) = ctrl_slice {
                    let ctrl_stream = MemStream::from_bytes(ctrl_bytes);
                    let _ = unsafe {
                        ctrl.setState(ctrl_stream.as_com_ref::<IBStream>().unwrap().as_ptr())
                    };
                }
            }
        }
        Ok(())
    }

    fn list_presets(&mut self) -> Vec<PresetInfo> {
        self.descriptor.presets.clone()
    }

    fn load_preset(&mut self, preset: &PresetInfo) -> Result<()> {
        let pid = *self
            .program_change_params
            .get(&preset.list_id)
            .with_context(|| {
                format!(
                    "VST3 program list {} has no selector parameter",
                    preset.list_id
                )
            })?;
        let steps = self
            .writable_params
            .get(&pid)
            .map_or(0, |p| p.stepCount.max(0) as usize);
        let norm = if steps > 0 {
            (preset.index as f64 / steps as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.set_param(pid, norm)
    }

    fn poll_main_thread(&mut self) -> Result<()> {
        let flags = self.handler.take_restart_flags();
        if flags != 0 {
            self.descriptor.capabilities.latency_samples =
                unsafe { self.processor.getLatencySamples() };
            self.descriptor.capabilities.tail_samples = unsafe { self.processor.getTailSamples() };
            let _ = self.refresh_params_and_presets();
        }
        Ok(())
    }

    fn open_gui(&mut self, parent: NativeWindow) -> Result<GuiSize> {
        self.close_gui();
        let ctrl = self
            .controller
            .as_ref()
            .context("VST3 plugin has no edit controller")?;
        let (platform, handle) = match parent {
            NativeWindow::Win32(hwnd) => (vst3::Steinberg::kPlatformTypeHWND, hwnd),
            NativeWindow::Cocoa(nsview) => (vst3::Steinberg::kPlatformTypeNSView, nsview),
            NativeWindow::X11(xid) => (
                vst3::Steinberg::kPlatformTypeX11EmbedWindowID,
                xid as *mut c_void,
            ),
        };
        unsafe {
            let raw = ctrl.createView(ViewType::kEditor);
            let view = ComPtr::<IPlugView>::from_raw(raw)
                .context("VST3 plugin does not expose an editor view")?;
            ensure!(
                view.isPlatformTypeSupported(platform) == kResultOk,
                "VST3 editor view does not support this platform"
            );
            let frame = PlugFrame::new();
            let _ = view.setFrame(frame.as_com_ref::<IPlugFrame>().unwrap().as_ptr());
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: 640,
                bottom: 480,
            };
            let _ = view.getSize(&mut rect);
            if view.attached(handle, platform) != kResultOk {
                let _ = view.setFrame(ptr::null_mut());
                bail!("VST3 IPlugView::attached failed");
            }
            let _ = view.getSize(&mut rect);
            self.view = Some(view);
            self.frame = Some(frame);
            Ok(GuiSize {
                width: (rect.right - rect.left).max(1) as u32,
                height: (rect.bottom - rect.top).max(1) as u32,
            })
        }
    }

    fn close_gui(&mut self) {
        if let Some(view) = self.view.take() {
            unsafe {
                let _ = view.removed();
                let _ = view.setFrame(ptr::null_mut());
            }
        }
        self.frame = None;
    }

    fn resize_gui(&mut self, width: u32, height: u32) -> Result<GuiSize> {
        let view = self.view.as_ref().context("VST3 plugin GUI is not open")?;
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: width as int32,
            bottom: height as int32,
        };
        unsafe {
            let _ = view.checkSizeConstraint(&mut rect);
            let _ = view.onSize(&mut rect);
            let _ = view.getSize(&mut rect);
        }
        Ok(GuiSize {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        })
    }
}

fn decode_state_envelope(bytes: &[u8]) -> (&[u8], Option<&[u8]>) {
    if bytes.len() >= 12 && &bytes[..4] == STATE_ENVELOPE_MAGIC {
        let comp_len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        if let Some(ctrl_hdr) = 8usize.checked_add(comp_len) {
            if ctrl_hdr + 4 <= bytes.len() {
                let ctrl_len =
                    u32::from_le_bytes(bytes[ctrl_hdr..ctrl_hdr + 4].try_into().unwrap()) as usize;
                if ctrl_hdr + 4 + ctrl_len == bytes.len() {
                    let comp = &bytes[8..ctrl_hdr];
                    let ctrl = &bytes[ctrl_hdr + 4..];
                    return (comp, Some(ctrl));
                }
            }
        }
    }
    (bytes, None)
}

/// Probe one VST3 audio class and return its unified descriptor.
pub fn probe(path: &Path, index: u32) -> Result<PluginDescriptor> {
    let instance = Vst3Plugin::open(path, index)?;
    Ok(instance.descriptor.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use vst3::Steinberg::{
        TBool,
        Vst::{
            BusDirection, BusTypes_::kAux, CtrlNumber, IoMode, MediaType, ProgramListID,
            RoutingInfo, SpeakerArrangement, UnitID,
        },
    };

    const SYNTH_CID: TUID = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    const SYNTH_CTRL_CID: TUID = [2, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    const EFFECT_CID: TUID = [3, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];

    fn write_char8(dst: &mut [char8], text: &str) {
        dst.fill(0);
        let max = dst.len() - 1;
        for (slot, b) in dst.iter_mut().take(max).zip(text.bytes()) {
            *slot = b as char8;
        }
    }

    #[derive(Default)]
    struct SynthCore {
        transport: Vec<(i64, f64)>,
        event_times: Vec<f64>,
        points: i32,
        gain: f64,
        preset: usize,
        ctrl_tag: u32,
        note_on: bool,
        pitch: i16,
        velocity: f32,
        phase: f64,
        rate: f64,
    }

    struct MockSynthComp {
        core: Arc<Mutex<SynthCore>>,
    }
    impl Class for MockSynthComp {
        type Interfaces = (IComponent, IAudioProcessor, IConnectionPoint);
    }
    impl IPluginBaseTrait for MockSynthComp {
        unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
            kResultOk
        }
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }
    impl IComponentTrait for MockSynthComp {
        unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
            *class_id = SYNTH_CTRL_CID;
            kResultOk
        }
        unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
            kResultOk
        }
        unsafe fn getBusCount(&self, r#type: MediaType, dir: BusDirection) -> int32 {
            if (r#type == abi::<i32>(kAudio) && dir == abi::<i32>(kOutput))
                || (r#type == abi::<i32>(kEvent) && dir == abi::<i32>(kInput))
            {
                1
            } else {
                0
            }
        }
        unsafe fn getBusInfo(
            &self,
            r#type: MediaType,
            dir: BusDirection,
            index: int32,
            bus: *mut BusInfo,
        ) -> tresult {
            if index != 0 {
                return kInvalidArgument;
            }
            let b = &mut *bus;
            b.mediaType = r#type;
            b.direction = dir;
            b.busType = abi::<i32>(kMain);
            b.flags = abi::<u32>(kDefaultActive);
            if r#type == abi::<i32>(kAudio) && dir == abi::<i32>(kOutput) {
                b.channelCount = 2;
                write_str128(&mut b.name, "Main Out");
                kResultOk
            } else if r#type == abi::<i32>(kEvent) && dir == abi::<i32>(kInput) {
                b.channelCount = 16;
                write_str128(&mut b.name, "Note In");
                kResultOk
            } else {
                kInvalidArgument
            }
        }
        unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
            kNotImplemented
        }
        unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: int32, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setActive(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let mut buf = [0u8; 8];
            let mut read = 0;
            if s.read(buf.as_mut_ptr().cast(), 8, &mut read) != kResultOk || read != 8 {
                return kResultFalse;
            }
            self.core.lock().unwrap().gain = f64::from_le_bytes(buf);
            kResultOk
        }
        unsafe fn getState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let bytes = self.core.lock().unwrap().gain.to_le_bytes();
            let mut written = 0;
            s.write(bytes.as_ptr().cast_mut().cast(), 8, &mut written)
        }
    }
    impl IAudioProcessorTrait for MockSynthComp {
        unsafe fn setBusArrangements(
            &self,
            _: *mut SpeakerArrangement,
            _: int32,
            _: *mut SpeakerArrangement,
            _: int32,
        ) -> tresult {
            kResultOk
        }
        unsafe fn getBusArrangement(
            &self,
            _: BusDirection,
            _: int32,
            arr: *mut SpeakerArrangement,
        ) -> tresult {
            *arr = SpeakerArr::kStereo;
            kResultOk
        }
        unsafe fn canProcessSampleSize(&self, symbolic_sample_size: int32) -> tresult {
            if symbolic_sample_size == abi::<i32>(kSample32) {
                kResultOk
            } else {
                kResultFalse
            }
        }
        unsafe fn getLatencySamples(&self) -> uint32 {
            16
        }
        unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
            self.core.lock().unwrap().rate = (*setup).sampleRate;
            kResultOk
        }
        unsafe fn setProcessing(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn process(&self, data: *mut ProcessData) -> tresult {
            let d = &*data;
            let mut st = self.core.lock().unwrap();
            let ctx = &*d.processContext;
            st.transport
                .push((ctx.projectTimeSamples, ctx.projectTimeMusic));
            if let Some(changes) =
                vst3::ComRef::<IParameterChanges>::from_raw(d.inputParameterChanges)
            {
                for i in 0..changes.getParameterCount() {
                    if let Some(q) =
                        vst3::ComRef::<IParamValueQueue>::from_raw(changes.getParameterData(i))
                    {
                        let pid = q.getParameterId();
                        let count = q.getPointCount();
                        st.points += count;
                        if count > 0 {
                            let mut off = 0;
                            let mut val = 0.0;
                            if q.getPoint(count - 1, &mut off, &mut val) == kResultOk {
                                if pid == 10 {
                                    st.gain = val;
                                } else if pid == 20 {
                                    st.preset = (val.round() as usize).min(1);
                                }
                            }
                        }
                    }
                }
            }
            let mut evs = Vec::new();
            if let Some(list) = vst3::ComRef::<IEventList>::from_raw(d.inputEvents) {
                for i in 0..list.getEventCount() {
                    let mut ev: Event = std::mem::zeroed();
                    if list.getEvent(i, &mut ev) == kResultOk {
                        st.event_times.push(ev.ppqPosition);
                        evs.push(ev);
                    }
                }
            }
            let out_bus = &*d.outputs;
            let l = std::slice::from_raw_parts_mut(
                *out_bus.__field0.channelBuffers32,
                d.numSamples as usize,
            );
            let r = std::slice::from_raw_parts_mut(
                *out_bus.__field0.channelBuffers32.add(1),
                d.numSamples as usize,
            );
            let mut e_idx = 0;
            for f in 0..(d.numSamples as usize) {
                while e_idx < evs.len() && evs[e_idx].sampleOffset as usize <= f {
                    let ev = evs[e_idx];
                    if ev.r#type == abi::<u16>(kNoteOnEvent) {
                        st.note_on = true;
                        st.pitch = ev.__field0.noteOn.pitch;
                        st.velocity = ev.__field0.noteOn.velocity;
                        st.phase = 0.0;
                    } else if ev.r#type == abi::<u16>(kNoteOffEvent) {
                        st.note_on = false;
                    }
                    e_idx += 1;
                }
                let sample = if st.note_on {
                    let freq = 440.0 * 2.0f64.powf((f64::from(st.pitch) - 69.0) / 12.0);
                    let amp = if st.preset == 1 {
                        st.gain * 0.5
                    } else {
                        st.gain
                    };
                    let s = ((st.phase * std::f64::consts::TAU).sin()
                        * f64::from(st.velocity)
                        * amp) as f32;
                    st.phase = (st.phase + freq / st.rate.max(1.0)) % 1.0;
                    s
                } else {
                    0.0
                };
                l[f] = sample;
                r[f] = sample;
            }
            kResultOk
        }
        unsafe fn getTailSamples(&self) -> uint32 {
            32
        }
    }
    impl IConnectionPointTrait for MockSynthComp {
        unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
            kResultOk
        }
        unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
            kResultOk
        }
        unsafe fn notify(&self, _: *mut IMessage) -> tresult {
            kResultOk
        }
    }

    struct MockSynthCtrl {
        core: Arc<Mutex<SynthCore>>,
    }
    impl Class for MockSynthCtrl {
        type Interfaces = (IEditController, IUnitInfo, IMidiMapping, IConnectionPoint);
    }
    impl IPluginBaseTrait for MockSynthCtrl {
        unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
            kResultOk
        }
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }
    impl IEditControllerTrait for MockSynthCtrl {
        unsafe fn setComponentState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let mut buf = [0u8; 8];
            let mut read = 0;
            if s.read(buf.as_mut_ptr().cast(), 8, &mut read) == kResultOk && read == 8 {
                self.core.lock().unwrap().gain = f64::from_le_bytes(buf);
            }
            kResultOk
        }
        unsafe fn setState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let mut buf = [0u8; 4];
            let mut read = 0;
            if s.read(buf.as_mut_ptr().cast(), 4, &mut read) == kResultOk && read == 4 {
                self.core.lock().unwrap().ctrl_tag = u32::from_le_bytes(buf);
            }
            kResultOk
        }
        unsafe fn getState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let bytes = self.core.lock().unwrap().ctrl_tag.to_le_bytes();
            let mut written = 0;
            s.write(bytes.as_ptr().cast_mut().cast(), 4, &mut written)
        }
        unsafe fn getParameterCount(&self) -> int32 {
            2
        }
        unsafe fn getParameterInfo(&self, param_index: int32, info: *mut ParameterInfo) -> tresult {
            let p = &mut *info;
            *p = std::mem::zeroed();
            match param_index {
                0 => {
                    p.id = 10;
                    write_str128(&mut p.title, "Level");
                    write_str128(&mut p.units, "%");
                    p.defaultNormalizedValue = 0.5;
                    p.unitId = 1;
                    p.flags = kCanAutomate;
                    kResultOk
                }
                1 => {
                    p.id = 20;
                    write_str128(&mut p.title, "Program");
                    p.stepCount = 1;
                    p.unitId = 1;
                    p.flags = kCanAutomate | kIsProgramChange;
                    kResultOk
                }
                _ => kInvalidArgument,
            }
        }
        unsafe fn getParamStringByValue(
            &self,
            id: ParamID,
            value_normalized: ParamValue,
            string: *mut String128,
        ) -> tresult {
            if id == 10 {
                write_str128(&mut *string, &format!("{:.0}%", value_normalized * 100.0));
                kResultOk
            } else {
                kResultFalse
            }
        }
        unsafe fn getParamValueByString(
            &self,
            id: ParamID,
            string: *mut TChar,
            value_normalized: *mut ParamValue,
        ) -> tresult {
            if id != 10 || string.is_null() {
                return kResultFalse;
            }
            let mut u16s = Vec::new();
            let mut p = string;
            while *p != 0 && u16s.len() < 64 {
                u16s.push(*p);
                p = p.add(1);
            }
            let text = String::from_utf16_lossy(&u16s);
            let trimmed = text.trim().trim_end_matches('%');
            let Ok(pct) = trimmed.parse::<f64>() else {
                return kResultFalse;
            };
            *value_normalized = (pct / 100.0).clamp(0.0, 1.0);
            kResultOk
        }
        unsafe fn normalizedParamToPlain(&self, _: ParamID, v: ParamValue) -> ParamValue {
            v
        }
        unsafe fn plainParamToNormalized(&self, _: ParamID, v: ParamValue) -> ParamValue {
            v
        }
        unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
            let st = self.core.lock().unwrap();
            if id == 10 {
                st.gain
            } else {
                st.preset as f64
            }
        }
        unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
            let mut st = self.core.lock().unwrap();
            if id == 10 {
                st.gain = value;
            } else if id == 20 {
                st.preset = (value.round() as usize).min(1);
            }
            kResultOk
        }
        unsafe fn setComponentHandler(&self, _: *mut IComponentHandler) -> tresult {
            kResultOk
        }
        unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
            ptr::null_mut()
        }
    }
    impl IUnitInfoTrait for MockSynthCtrl {
        unsafe fn getUnitCount(&self) -> int32 {
            1
        }
        unsafe fn getUnitInfo(&self, unit_index: int32, info: *mut UnitInfo) -> tresult {
            if unit_index != 0 {
                return kInvalidArgument;
            }
            let u = &mut *info;
            u.id = 1;
            u.parentUnitId = 0;
            write_str128(&mut u.name, "Amp");
            u.programListId = 7;
            kResultOk
        }
        unsafe fn getProgramListCount(&self) -> int32 {
            1
        }
        unsafe fn getProgramListInfo(
            &self,
            list_index: int32,
            info: *mut ProgramListInfo,
        ) -> tresult {
            if list_index != 0 {
                return kInvalidArgument;
            }
            let l = &mut *info;
            l.id = 7;
            write_str128(&mut l.name, "Factory");
            l.programCount = 2;
            kResultOk
        }
        unsafe fn getProgramName(
            &self,
            list_id: ProgramListID,
            program_index: int32,
            name: *mut String128,
        ) -> tresult {
            if list_id != 7 {
                return kInvalidArgument;
            }
            match program_index {
                0 => write_str128(&mut *name, "Init"),
                1 => write_str128(&mut *name, "Soft"),
                _ => return kInvalidArgument,
            }
            kResultOk
        }
        unsafe fn getProgramInfo(
            &self,
            _: ProgramListID,
            _: int32,
            _: vst3::Steinberg::Vst::CString,
            _: *mut String128,
        ) -> tresult {
            kNotImplemented
        }
        unsafe fn hasProgramPitchNames(&self, _: ProgramListID, _: int32) -> tresult {
            kResultFalse
        }
        unsafe fn getProgramPitchName(
            &self,
            _: ProgramListID,
            _: int32,
            _: int16,
            _: *mut String128,
        ) -> tresult {
            kNotImplemented
        }
        unsafe fn getSelectedUnit(&self) -> UnitID {
            1
        }
        unsafe fn selectUnit(&self, _: UnitID) -> tresult {
            kResultOk
        }
        unsafe fn getUnitByBus(
            &self,
            _: MediaType,
            _: BusDirection,
            _: int32,
            _: int32,
            _: *mut UnitID,
        ) -> tresult {
            kNotImplemented
        }
        unsafe fn setUnitProgramData(&self, _: int32, _: int32, _: *mut IBStream) -> tresult {
            kNotImplemented
        }
    }
    impl IMidiMappingTrait for MockSynthCtrl {
        unsafe fn getMidiControllerAssignment(
            &self,
            _bus: int32,
            _channel: int16,
            cc: CtrlNumber,
            id: *mut ParamID,
        ) -> tresult {
            if cc == 7 {
                *id = 10;
                kResultOk
            } else {
                kResultFalse
            }
        }
    }
    impl IConnectionPointTrait for MockSynthCtrl {
        unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
            kResultOk
        }
        unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
            kResultOk
        }
        unsafe fn notify(&self, _: *mut IMessage) -> tresult {
            kResultOk
        }
    }

    struct MockEffect {
        gain: Mutex<f64>,
    }
    impl Class for MockEffect {
        type Interfaces = (IComponent, IAudioProcessor, IEditController);
    }
    impl IPluginBaseTrait for MockEffect {
        unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
            kResultOk
        }
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }
    impl IComponentTrait for MockEffect {
        unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
            kNotImplemented
        }
        unsafe fn setIoMode(&self, _: IoMode) -> tresult {
            kResultOk
        }
        unsafe fn getBusCount(&self, r#type: MediaType, dir: BusDirection) -> int32 {
            if r#type == abi::<i32>(kAudio) && dir == abi::<i32>(kInput) {
                2 // main stereo + aux sidechain stereo!
            } else if r#type == abi::<i32>(kAudio) && dir == abi::<i32>(kOutput) {
                1
            } else {
                0
            }
        }
        unsafe fn getBusInfo(
            &self,
            r#type: MediaType,
            dir: BusDirection,
            index: int32,
            bus: *mut BusInfo,
        ) -> tresult {
            let b = &mut *bus;
            b.mediaType = r#type;
            b.direction = dir;
            b.channelCount = 2;
            b.busType = if index == 0 {
                abi::<i32>(kMain)
            } else {
                abi::<i32>(kAux)
            };
            b.flags = if index == 0 {
                abi::<u32>(kDefaultActive)
            } else {
                0
            };
            write_str128(&mut b.name, if index == 0 { "Main" } else { "Sidechain" });
            kResultOk
        }
        unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
            kNotImplemented
        }
        unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: int32, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setActive(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let mut buf = [0u8; 8];
            let mut read = 0;
            if s.read(buf.as_mut_ptr().cast(), 8, &mut read) != kResultOk || read != 8 {
                return kResultFalse;
            }
            *self.gain.lock().unwrap() = f64::from_le_bytes(buf);
            kResultOk
        }
        unsafe fn getState(&self, state: *mut IBStream) -> tresult {
            let Some(s) = vst3::ComRef::<IBStream>::from_raw(state) else {
                return kInvalidArgument;
            };
            let bytes = self.gain.lock().unwrap().to_le_bytes();
            let mut written = 0;
            s.write(bytes.as_ptr().cast_mut().cast(), 8, &mut written)
        }
    }
    impl IAudioProcessorTrait for MockEffect {
        unsafe fn setBusArrangements(
            &self,
            _: *mut SpeakerArrangement,
            _: int32,
            _: *mut SpeakerArrangement,
            _: int32,
        ) -> tresult {
            kResultOk
        }
        unsafe fn getBusArrangement(
            &self,
            _: BusDirection,
            _: int32,
            arr: *mut SpeakerArrangement,
        ) -> tresult {
            *arr = SpeakerArr::kStereo;
            kResultOk
        }
        unsafe fn canProcessSampleSize(&self, s: int32) -> tresult {
            if s == abi::<i32>(kSample32) {
                kResultOk
            } else {
                kResultFalse
            }
        }
        unsafe fn getLatencySamples(&self) -> uint32 {
            64
        }
        unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
            kResultOk
        }
        unsafe fn setProcessing(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn process(&self, data: *mut ProcessData) -> tresult {
            let d = &*data;
            let mut g = *self.gain.lock().unwrap();
            if let Some(changes) =
                vst3::ComRef::<IParameterChanges>::from_raw(d.inputParameterChanges)
            {
                for i in 0..changes.getParameterCount() {
                    if let Some(q) =
                        vst3::ComRef::<IParamValueQueue>::from_raw(changes.getParameterData(i))
                    {
                        if q.getParameterId() == 1 && q.getPointCount() > 0 {
                            let mut off = 0;
                            let mut val = 0.0;
                            if q.getPoint(0, &mut off, &mut val) == kResultOk {
                                assert_eq!(off, 0, "sub-block split must deliver step at offset 0");
                                g = val;
                            }
                        }
                    }
                }
            }
            *self.gain.lock().unwrap() = g;
            let in_bus = &*d.inputs;
            let out_bus = &*d.outputs;
            for ch in 0..2 {
                let src = std::slice::from_raw_parts(
                    *in_bus.__field0.channelBuffers32.add(ch),
                    d.numSamples as usize,
                );
                let dst = std::slice::from_raw_parts_mut(
                    *out_bus.__field0.channelBuffers32.add(ch),
                    d.numSamples as usize,
                );
                for (y, &x) in dst.iter_mut().zip(src) {
                    *y = (f64::from(x) * g) as f32;
                }
            }
            kResultOk
        }
        unsafe fn getTailSamples(&self) -> uint32 {
            128
        }
    }
    impl IEditControllerTrait for MockEffect {
        unsafe fn setComponentState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn getState(&self, _: *mut IBStream) -> tresult {
            kResultFalse
        }
        unsafe fn getParameterCount(&self) -> int32 {
            1
        }
        unsafe fn getParameterInfo(&self, idx: int32, info: *mut ParameterInfo) -> tresult {
            if idx != 0 {
                return kInvalidArgument;
            }
            let p = &mut *info;
            *p = std::mem::zeroed();
            p.id = 1;
            write_str128(&mut p.title, "Gain");
            p.defaultNormalizedValue = 1.0;
            p.flags = kCanAutomate;
            kResultOk
        }
        unsafe fn getParamStringByValue(
            &self,
            _: ParamID,
            _: ParamValue,
            _: *mut String128,
        ) -> tresult {
            kResultFalse
        }
        unsafe fn getParamValueByString(
            &self,
            _: ParamID,
            _: *mut TChar,
            _: *mut ParamValue,
        ) -> tresult {
            kResultFalse
        }
        unsafe fn normalizedParamToPlain(&self, _: ParamID, v: ParamValue) -> ParamValue {
            v
        }
        unsafe fn plainParamToNormalized(&self, _: ParamID, v: ParamValue) -> ParamValue {
            v
        }
        unsafe fn getParamNormalized(&self, _: ParamID) -> ParamValue {
            *self.gain.lock().unwrap()
        }
        unsafe fn setParamNormalized(&self, _: ParamID, v: ParamValue) -> tresult {
            *self.gain.lock().unwrap() = v;
            kResultOk
        }
        unsafe fn setComponentHandler(&self, _: *mut IComponentHandler) -> tresult {
            kResultOk
        }
        unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
            ptr::null_mut()
        }
    }

    struct MockFactory {
        synth_core: Arc<Mutex<SynthCore>>,
    }
    impl Class for MockFactory {
        type Interfaces = (IPluginFactory2,);
    }
    impl IPluginFactoryTrait for MockFactory {
        unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
            *info = std::mem::zeroed();
            write_char8(&mut (*info).vendor, "Philoop Test");
            kResultOk
        }
        unsafe fn countClasses(&self) -> int32 {
            2
        }
        unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
            *info = std::mem::zeroed();
            write_char8(&mut (*info).category, "Audio Module Class");
            match index {
                0 => {
                    (*info).cid = SYNTH_CID;
                    write_char8(&mut (*info).name, "Mock Synth");
                    kResultOk
                }
                1 => {
                    (*info).cid = EFFECT_CID;
                    write_char8(&mut (*info).name, "Mock Sidechain Gain");
                    kResultOk
                }
                _ => kInvalidArgument,
            }
        }
        unsafe fn createInstance(
            &self,
            cid: FIDString,
            iid: FIDString,
            obj: *mut *mut c_void,
        ) -> tresult {
            *obj = ptr::null_mut();
            let cid_slice = std::slice::from_raw_parts(cid.cast::<u8>(), 16);
            let iid_arr: [u8; 16] = *(iid.cast::<[u8; 16]>());
            let synth_bytes: [u8; 16] = std::mem::transmute(SYNTH_CID);
            let ctrl_bytes: [u8; 16] = std::mem::transmute(SYNTH_CTRL_CID);
            let fx_bytes: [u8; 16] = std::mem::transmute(EFFECT_CID);
            if cid_slice == synth_bytes && iid_arr == IComponent::IID {
                let comp = ComWrapper::new(MockSynthComp {
                    core: self.synth_core.clone(),
                });
                *obj = comp.to_com_ptr::<IComponent>().unwrap().into_raw().cast();
                kResultOk
            } else if cid_slice == ctrl_bytes && iid_arr == IEditController::IID {
                let ctrl = ComWrapper::new(MockSynthCtrl {
                    core: self.synth_core.clone(),
                });
                *obj = ctrl
                    .to_com_ptr::<IEditController>()
                    .unwrap()
                    .into_raw()
                    .cast();
                kResultOk
            } else if cid_slice == fx_bytes && iid_arr == IComponent::IID {
                let fx = ComWrapper::new(MockEffect {
                    gain: Mutex::new(1.0),
                });
                *obj = fx.to_com_ptr::<IComponent>().unwrap().into_raw().cast();
                kResultOk
            } else {
                kNoInterface
            }
        }
    }
    impl IPluginFactory2Trait for MockFactory {
        unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
            *info = std::mem::zeroed();
            write_char8(&mut (*info).category, "Audio Module Class");
            write_char8(&mut (*info).vendor, "Philoop Test");
            write_char8(&mut (*info).version, "1.0.0");
            match index {
                0 => {
                    (*info).cid = SYNTH_CID;
                    write_char8(&mut (*info).name, "Mock Synth");
                    write_char8(&mut (*info).subCategories, "Instrument|Synth");
                    kResultOk
                }
                1 => {
                    (*info).cid = EFFECT_CID;
                    write_char8(&mut (*info).name, "Mock Sidechain Gain");
                    write_char8(&mut (*info).subCategories, "Fx|Utility");
                    kResultOk
                }
                _ => kInvalidArgument,
            }
        }
    }

    #[test]
    fn vst3_instrument_notes_midi_units_presets_and_state_envelope() -> Result<()> {
        let core = Arc::new(Mutex::new(SynthCore {
            gain: 0.5,
            ctrl_tag: 0xDEAD_BEEF,
            ..Default::default()
        }));
        let factory = ComWrapper::new(MockFactory {
            synth_core: core.clone(),
        });
        let f_ptr = factory
            .to_com_ptr::<IPluginFactory2>()
            .unwrap()
            .upcast::<IPluginFactory>();
        let mut synth = Vst3Plugin::from_factory(f_ptr.clone(), 0)?;

        let desc = synth.descriptor().clone();
        assert_eq!(desc.format, PluginFormat::Vst3);
        assert_eq!(desc.category, PluginCategory::Instrument);
        assert!(desc.capabilities.is_instrument && desc.capabilities.supports_note_input);
        assert!(!desc.capabilities.structured_state && !desc.capabilities.custom_tools);
        assert_eq!(desc.inputs, 0);
        assert_eq!(desc.outputs, 2);
        assert_eq!(desc.capabilities.latency_samples, 16);
        assert_eq!(desc.capabilities.tail_samples, 32);
        assert_eq!(desc.param_groups().get("Amp"), Some(&2));
        assert_eq!(desc.search_params("level", Some("amp"), 10).len(), 1);
        assert_eq!(synth.format_param(10, 0.5).as_deref(), Some("50%"));
        assert_eq!(synth.parse_param(10, "25%"), Some(0.25));
        assert_eq!(synth.list_presets().len(), 2);
        assert_eq!(synth.list_presets()[1].name, "Soft");

        // Save combined component+controller envelope and verify PHV3 round-trip.
        synth.set_param(10, 0.8)?;
        let saved = synth.save_state()?.context("expected PHV3 state")?;
        assert_eq!(&saved[..4], STATE_ENVELOPE_MAGIC);
        core.lock().unwrap().gain = 0.1;
        core.lock().unwrap().ctrl_tag = 0;
        synth.load_state(&saved)?;
        assert!((core.lock().unwrap().gain - 0.8).abs() < 1e-12);
        assert_eq!(core.lock().unwrap().ctrl_tag, 0xDEAD_BEEF);

        // Render a block with NoteOn at frame 10, NoteOff at frame 100, and MIDI CC 7.
        synth.activate(48_000.0, 256, ProcessMode::Offline)?;
        let mut left = vec![0.0f32; 128];
        let mut right = vec![0.0f32; 128];
        let events = vec![
            PluginEvent::MidiCc {
                frame: 0,
                channel: 0,
                cc: 7,
                value: 127,
            },
            PluginEvent::NoteOn {
                frame: 10,
                channel: 0,
                key: 69,
                velocity: 1.0,
                note_id: 1,
            },
            PluginEvent::NoteOff {
                frame: 100,
                channel: 0,
                key: 69,
                velocity: 0.0,
                note_id: 1,
            },
        ];
        {
            let mut outs = [left.as_mut_slice(), right.as_mut_slice()];
            synth.process(&[], &mut outs, 128, &events, &TransportInfo::default())?;
        }
        assert!(
            left[..10].iter().all(|&s| s == 0.0),
            "silent before note-on"
        );
        assert!(
            left[11..100].iter().any(|&s| s.abs() > 0.5),
            "audible during note"
        );
        assert!(
            left[100..].iter().all(|&s| s == 0.0),
            "silent after note-off"
        );
        assert_eq!(left, right);

        // Load second preset ("Soft" halves amplitude) and verify parameter updated.
        let soft = synth.list_presets()[1].clone();
        synth.load_preset(&soft)?;
        assert_eq!(core.lock().unwrap().preset, 1);
        synth.deactivate();
        Ok(())
    }

    fn mock_instrument() -> Result<(Vst3Plugin, Arc<Mutex<SynthCore>>)> {
        let core = Arc::new(Mutex::new(SynthCore::default()));
        let factory = ComWrapper::new(MockFactory {
            synth_core: core.clone(),
        });
        let mut plugin = Vst3Plugin::from_factory(
            factory
                .to_com_ptr::<IPluginFactory2>()
                .unwrap()
                .upcast::<IPluginFactory>(),
            0,
        )?;
        plugin.activate(48000., 128, ProcessMode::Offline)?;
        Ok((plugin, core))
    }
    #[test]
    fn vst3_only_plugin_edits_go_back_to_the_host() -> Result<()> {
        let (mut plugin, core) = mock_instrument()?;
        plugin.set_param(10, 0.4)?;
        let block = |p: &mut Vst3Plugin| {
            p.process(
                &[],
                &mut [&mut [0.; 128], &mut [0.; 128]],
                128,
                &[],
                &TransportInfo::default(),
            )
        };
        assert!(block(&mut plugin)?.is_empty());
        assert_eq!(core.lock().unwrap().points, 1);
        unsafe {
            plugin.handler.performEdit(10, 0.8);
        }
        assert!(matches!(
            block(&mut plugin)?.as_slice(),
            [PluginEvent::ParamChange {
                id: 10,
                value: 0.8,
                ..
            }]
        ));
        assert!(block(&mut plugin)?.is_empty());
        assert_eq!(core.lock().unwrap().points, 2);
        Ok(())
    }
    #[test]
    fn vst3_subblock_and_event_beats_advance() -> Result<()> {
        let (mut plugin, core) = mock_instrument()?;
        let time = TransportInfo {
            tempo: 90.,
            ppq_pos: 1.,
            sample_pos: 32000,
            ..Default::default()
        };
        plugin.process(
            &[],
            &mut [&mut [0.; 128], &mut [0.; 128]],
            128,
            &[
                PluginEvent::ParamChange {
                    frame: 32,
                    id: 10,
                    value: 0.5,
                },
                PluginEvent::NoteOn {
                    frame: 80,
                    channel: 0,
                    key: 60,
                    note_id: 1,
                    velocity: 0.9,
                },
            ],
            &time,
        )?;
        let core = core.lock().unwrap();
        assert_eq!(core.transport, vec![(32000, 1.), (32032, 1.001)]);
        assert_eq!(core.event_times, vec![1.0025]);
        Ok(())
    }

    #[test]
    fn vst3_multibus_effect_splits_step_automation_exactly() -> Result<()> {
        let core = Arc::new(Mutex::new(SynthCore::default()));
        let factory = ComWrapper::new(MockFactory { synth_core: core });
        let f_ptr = factory
            .to_com_ptr::<IPluginFactory2>()
            .unwrap()
            .upcast::<IPluginFactory>();
        let mut fx = Vst3Plugin::from_factory(f_ptr, 1)?;

        let desc = fx.descriptor().clone();
        assert_eq!(desc.category, PluginCategory::Effect);
        assert_eq!(desc.input_ports.len(), 2); // Main + Sidechain
        assert_eq!(desc.inputs, 4);
        assert_eq!(desc.outputs, 2);
        assert_eq!(desc.capabilities.latency_samples, 64);
        assert_eq!(desc.capabilities.tail_samples, 128);

        fx.activate(48_000.0, 256, ProcessMode::Offline)?;
        let in_l = vec![0.5f32; 128];
        let in_r = vec![-0.5f32; 128];
        let mut out_l = vec![0.0f32; 128];
        let mut out_r = vec![0.0f32; 128];
        let events = vec![
            PluginEvent::ParamChange {
                frame: 0,
                id: 1,
                value: 0.5,
            },
            PluginEvent::ParamChange {
                frame: 64,
                id: 1,
                value: 1.0,
            },
        ];
        {
            let ins = [in_l.as_slice(), in_r.as_slice()];
            let mut outs = [out_l.as_mut_slice(), out_r.as_mut_slice()];
            fx.process(&ins, &mut outs, 128, &events, &TransportInfo::default())?;
        }
        assert!(out_l[..64].iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert!(out_l[64..].iter().all(|&s| (s - 0.5).abs() < 1e-6));
        assert!(out_r[..64].iter().all(|&s| (s + 0.25).abs() < 1e-6));
        assert!(out_r[64..].iter().all(|&s| (s + 0.5).abs() < 1e-6));
        Ok(())
    }
}
