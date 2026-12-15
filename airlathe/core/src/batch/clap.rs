//! Trusted CLAP 1.x offline host. All module calls run serially in the job
//! process. The device callback never loads or calls this code.
use super::{
    audio::Signal,
    plugin::{Change, MAX_STATE},
};
use anyhow::{ensure, Context, Result};
use clap_sys::{
    audio_buffer::clap_audio_buffer,
    entry::clap_plugin_entry,
    events::*,
    ext::{audio_ports::*, params::*, render::*, state::*},
    factory::plugin_factory::*,
    host::clap_host,
    plugin::{clap_plugin, clap_plugin_descriptor},
    process::clap_process,
    stream::*,
    version::CLAP_VERSION,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr, CString},
    path::Path,
    ptr,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

const BLOCK: usize = 512;

#[derive(Default)]
struct Requests {
    restart: AtomicBool,
    callback: AtomicBool,
}
unsafe extern "C" fn no_extension(_: *const clap_host, _: *const c_char) -> *const c_void {
    ptr::null()
}
unsafe extern "C" fn wake(_: *const clap_host) {}
unsafe extern "C" fn restart(h: *const clap_host) {
    (*(*h).host_data.cast::<Requests>())
        .restart
        .store(true, Ordering::Release);
}
unsafe extern "C" fn callback(h: *const clap_host) {
    (*(*h).host_data.cast::<Requests>())
        .callback
        .store(true, Ordering::Release);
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
struct State {
    bytes: Vec<u8>,
    overflow: bool,
}
unsafe extern "C" fn write_state(s: *const clap_ostream, src: *const c_void, count: u64) -> i64 {
    let state = &mut *(*s).ctx.cast::<State>();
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
unsafe extern "C" fn event_count(list: *const clap_input_events) -> u32 {
    let events = &*(*list).ctx.cast::<Vec<clap_event_param_value>>();
    events.len() as u32
}
unsafe extern "C" fn event(list: *const clap_input_events, i: u32) -> *const clap_event_header {
    let events = &*(*list).ctx.cast::<Vec<clap_event_param_value>>();
    events
        .get(i as usize)
        .map_or(ptr::null(), |e| ptr::from_ref(e).cast())
}
unsafe extern "C" fn reject(_: *const clap_output_events, _: *const clap_event_header) -> bool {
    false
}

struct Buses {
    widths: Vec<usize>,
    planes: Vec<*mut f32>,
    data: Vec<f32>,
    buffers: Vec<clap_audio_buffer>,
}
impl Buses {
    unsafe fn new(
        plugin: &clap_plugin,
        ports: &clap_plugin_audio_ports,
        input: bool,
        channels: usize,
    ) -> Result<Self> {
        let count = ports.count.context("missing port count")?(plugin, input);
        ensure!(count > 0, "missing CLAP audio ports");
        let mut widths = Vec::new();
        let mut main = false;
        for i in 0..count {
            let mut port: clap_audio_port_info = std::mem::zeroed();
            ensure!(
                ports.get.context("missing port info")?(plugin, i, input, &mut port)
                    && port.channel_count > 0,
                "invalid CLAP port {i}"
            );
            if i == 0 {
                main = port.flags & CLAP_AUDIO_PORT_IS_MAIN != 0;
            }
            widths.push(port.channel_count as usize);
        }
        let total = widths.iter().sum::<usize>();
        ensure!(
            total == channels || (main && widths[0] == channels),
            "incompatible CLAP layout {widths:?}"
        );
        let data = vec![0.; total.checked_mul(BLOCK).context("CLAP layout too large")?];
        Ok(Self {
            widths,
            planes: Vec::with_capacity(total),
            data,
            buffers: Vec::new(),
        })
    }
    // Pointers refer only to this block's private scratch space. Populate
    // every plane before lending a pointer into the planes vector to CLAP.
    fn bind(&mut self) {
        self.planes.clear();
        self.planes
            .extend(self.data.chunks_mut(BLOCK).map(|s| s.as_mut_ptr()));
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

unsafe fn parameter_info(plugin: &clap_plugin) -> Result<BTreeMap<u32, clap_param_info>> {
    let mut params = BTreeMap::new();
    let ext =
        plugin.get_extension.context("missing get_extension")?(plugin, CLAP_EXT_PARAMS.as_ptr());
    if let Some(table) = ext.cast::<clap_plugin_params>().as_ref() {
        for i in 0..table.count.context("missing parameter count")?(plugin) {
            let mut param: clap_param_info = std::mem::zeroed();
            ensure!(
                table.get_info.context("missing parameter info")?(plugin, i, &mut param),
                "cannot inspect CLAP parameter"
            );
            params.insert(param.id, param);
        }
    }
    Ok(params)
}

// Keep the library and the host tables alive through the last destroy call.
// The callback context and host have stable addresses even as a session moves.
struct Module {
    _library: libloading::Library,
    deinit: unsafe extern "C" fn(),
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { (self.deinit)() };
    }
}

struct Instance {
    plugin: *const clap_plugin,
    destroy: unsafe extern "C" fn(*const clap_plugin),
    desc: clap_plugin_descriptor,
    count: u32,
    _module: Module,
    _host: Rc<clap_host>,
    requests: Rc<Requests>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.plugin) };
    }
}

impl Instance {
    fn open(path: &Path, index: u32) -> Result<Self> {
        let name = CString::new(path.to_str().context("invalid module path")?)?;
        let requests = Rc::new(Requests::default());
        let host = Rc::new(clap_host {
            clap_version: CLAP_VERSION,
            host_data: Rc::as_ptr(&requests).cast_mut().cast(),
            name: c"Airlathe".as_ptr(),
            vendor: c"Airlathe".as_ptr(),
            url: c"".as_ptr(),
            version: c"1".as_ptr(),
            get_extension: Some(no_extension),
            request_restart: Some(restart),
            request_process: Some(wake),
            request_callback: Some(callback),
        });
        // SAFETY: Only trusted CLAP v1 modules are loaded in this worker.
        // The module owns its descriptors, plugin and extension tables.
        unsafe {
            let lib = libloading::Library::new(path)?;
            let entry = (*lib.get::<*const clap_plugin_entry>(b"clap_entry\0")?)
                .as_ref()
                .context("missing CLAP entry")?;
            let deinit = entry.deinit.context("missing CLAP deinit")?;
            ensure!(
                entry.clap_version.major == 1
                    && entry.init.context("missing CLAP init")?(name.as_ptr()),
                "CLAP module initialization failed"
            );
            let module = Module {
                _library: lib,
                deinit,
            };
            let factory =
                entry.get_factory.context("missing factory")?(CLAP_PLUGIN_FACTORY_ID.as_ptr())
                    .cast::<clap_plugin_factory>()
                    .as_ref()
                    .context("missing CLAP factory")?;
            let count = factory.get_plugin_count.context("missing class count")?(factory);
            ensure!(index < count, "invalid CLAP index");
            let desc = *factory
                .get_plugin_descriptor
                .context("missing descriptor")?(factory, index)
            .as_ref()
            .context("invalid CLAP descriptor")?;
            ensure!(!desc.id.is_null(), "missing CLAP plugin ID");
            let plugin = factory.create_plugin.context("missing create")?(
                factory,
                Rc::as_ptr(&host),
                desc.id,
            )
            .as_ref()
            .context("cannot create CLAP plugin")?;
            let instance = Self {
                plugin,
                destroy: plugin.destroy.context("missing destroy")?,
                desc,
                count,
                _module: module,
                _host: host,
                requests,
            };
            ensure!(
                plugin.init.context("missing init")?(plugin),
                "CLAP initialization failed"
            );
            instance.poll()?;
            Ok(instance)
        }
    }

    fn plugin(&self) -> &clap_plugin {
        // SAFETY: Creation checked this pointer and destruction happens on drop.
        unsafe { &*self.plugin }
    }

    fn poll(&self) -> Result<()> {
        if self.requests.callback.swap(false, Ordering::AcqRel) {
            unsafe { self.plugin().on_main_thread.context("missing callback")?(self.plugin) };
        }
        ensure!(
            !self.requests.restart.load(Ordering::Acquire),
            "dynamic CLAP restart requested"
        );
        Ok(())
    }

    unsafe fn extension<T>(&self, id: &CStr) -> Result<Option<&T>> {
        Ok(self
            .plugin()
            .get_extension
            .context("missing extension table")?(self.plugin, id.as_ptr())
        .cast::<T>()
        .as_ref())
    }
}

fn label(field: &[c_char]) -> String {
    let bytes = bytemuck::cast_slice(field);
    String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap()).into_owned()
}

pub(super) fn probe(path: &Path, index: u32) -> Result<Value> {
    let instance = Instance::open(path, index)?;
    let plugin = instance.plugin();
    let desc = &instance.desc;
    // SAFETY: Inspect only while the descriptor and extension tables are live.
    unsafe {
        let string = |s: *const c_char| {
            if s.is_null() {
                String::new()
            } else {
                CStr::from_ptr(s).to_string_lossy().into_owned()
            }
        };
        let mut info = json!({"name":string(desc.name),"id":string(desc.id),"vendor":string(desc.vendor),
            "version":string(desc.version),"index":index,"count":instance.count,
            "params":{},"state":instance.extension::<clap_plugin_state>(CLAP_EXT_STATE)?.is_some()});
        for (input, field, ports) in [
            (true, "inputs", "input_ports"),
            (false, "outputs", "output_ports"),
        ] {
            let mut total = 0u64;
            let mut items = Vec::new();
            if let Some(table) =
                instance.extension::<clap_plugin_audio_ports>(CLAP_EXT_AUDIO_PORTS)?
            {
                for i in 0..table.count.context("missing port count")?(plugin, input) {
                    let mut port: clap_audio_port_info = std::mem::zeroed();
                    ensure!(
                        table.get.context("missing port info")?(plugin, i, input, &mut port),
                        "cannot inspect CLAP port {i}"
                    );
                    items.push(
                        json!({"name":label(&port.name),"channels":port.channel_count,
                        "id":port.id,"main":port.flags & CLAP_AUDIO_PORT_IS_MAIN != 0}),
                    );
                    total += u64::from(port.channel_count);
                }
            }
            info[field] = json!(total);
            info[ports] = Value::Array(items);
        }
        if let Some(table) = instance.extension::<clap_plugin_params>(CLAP_EXT_PARAMS)? {
            for (id, param) in parameter_info(plugin)? {
                let mut value = 0.0;
                let present =
                    table.get_value.context("missing parameter value")?(plugin, id, &mut value);
                info["params"][id.to_string()] = json!({"name":label(&param.name),"module":label(&param.module),
                    "flags":param.flags,"min":param.min_value,"max":param.max_value,
                    "default":param.default_value,"value":present.then_some(value)});
            }
        }
        Ok(info)
    }
}

pub(super) struct Stream {
    instance: Instance,
    active: bool,
    channels: usize,
    frames: usize,
    ins: Buses,
    outs: Buses,
    changes: Vec<Change>,
    cookies: BTreeMap<u32, *mut c_void>,
    clock: usize,
    cursor: usize,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Stream {
    pub(super) fn open(
        path: &Path,
        index: u32,
        channels: usize,
        frames: usize,
        rate: usize,
        changes: Vec<Change>,
        state: Option<&[u8]>,
    ) -> Result<Self> {
        ensure!(
            channels > 0 && frames > 0 && rate > 0,
            "invalid CLAP input dimensions"
        );
        let instance = Instance::open(path, index)?;
        let p = instance.plugin();
        // SAFETY: The instance holds all extension and parameter data until teardown.
        unsafe {
            if let Some(mut bytes) = state {
                let load = instance
                    .extension::<clap_plugin_state>(CLAP_EXT_STATE)?
                    .context("CLAP state unsupported")?
                    .load
                    .context("missing state load")?;
                let stream = clap_istream {
                    ctx: ptr::from_mut(&mut bytes).cast(),
                    read: Some(read_state),
                };
                ensure!(load(p, &stream), "CLAP state rejected");
                instance.poll()?;
            }
            let ports = instance
                .extension::<clap_plugin_audio_ports>(CLAP_EXT_AUDIO_PORTS)?
                .context("missing CLAP audio ports")?;
            let ins = Buses::new(p, ports, true, channels)?;
            let outs = Buses::new(p, ports, false, channels)?;
            let mut cookies = BTreeMap::new();
            if !changes.is_empty() {
                let params = parameter_info(p)?;
                for &(at, id, value) in &changes {
                    let param = params.get(&id).context("unknown CLAP parameter")?;
                    ensure!(
                        at < frames
                            && param.flags & CLAP_PARAM_IS_READONLY == 0
                            && (param.min_value..=param.max_value).contains(&value)
                            && (param.flags & CLAP_PARAM_IS_STEPPED == 0 || value.fract() == 0.),
                        "invalid or read-only CLAP parameter {id}"
                    );
                    cookies.insert(id, param.cookie);
                }
            }
            if let Some(mode) = instance.extension::<clap_plugin_render>(CLAP_EXT_RENDER)? {
                ensure!(
                    !mode
                        .has_hard_realtime_requirement
                        .context("missing render mode")?(p)
                        && mode.set.context("missing render setter")?(p, CLAP_RENDER_OFFLINE),
                    "CLAP plugin does not accept offline processing"
                );
            }
            let deactivate = p.deactivate.context("missing deactivate")?;
            p.stop_processing.context("missing stop")?;
            p.process.context("missing process")?;
            let start = p.start_processing.context("missing start")?;
            ensure!(
                p.activate.context("missing activate")?(p, rate as f64, 1, BLOCK as u32),
                "CLAP activation failed"
            );
            if !start(p) {
                deactivate(p);
                anyhow::bail!("CLAP processing start failed");
            }
            Ok(Self {
                instance,
                active: true,
                channels,
                frames,
                ins,
                outs,
                changes,
                cookies,
                clock: 0,
                cursor: 0,
            })
        }
    }

    fn stop(&mut self) {
        if self.active {
            let p = self.instance.plugin();
            // SAFETY: Both functions were required before activation. Stop exactly once.
            unsafe {
                p.stop_processing.unwrap()(p);
                p.deactivate.unwrap()(p);
            }
            self.active = false;
        }
    }

    pub(super) fn process(&mut self, input: &Signal) -> Result<Signal> {
        ensure!(
            input.channels == self.channels && input.frames <= self.frames - self.clock,
            "invalid CLAP input dimensions"
        );
        let mut output = Signal::new(input.channels, input.frames)?;
        let p = self.instance.plugin();
        let (ins, outs) = (&mut self.ins, &mut self.outs);
        let mut events = Vec::new();
        let outgoing = clap_output_events {
            ctx: ptr::null_mut(),
            try_push: Some(reject),
        };
        for a in (0..input.frames).step_by(BLOCK) {
            let b = (a + BLOCK).min(input.frames);
            ins.data.fill(0.);
            outs.data.fill(0.);
            for ch in 0..input.channels {
                ins.data[ch * BLOCK..ch * BLOCK + b - a].copy_from_slice(&input.row(ch)[a..b]);
            }
            ins.bind();
            outs.bind();
            events.clear();
            let end = self.clock + (b - a);
            while let Some(&(at, id, value)) = self.changes.get(self.cursor).filter(|c| c.0 < end) {
                events.push(clap_event_param_value {
                    header: clap_event_header {
                        size: size_of::<clap_event_param_value>() as u32,
                        time: (at - self.clock) as u32,
                        space_id: CLAP_CORE_EVENT_SPACE_ID,
                        type_: CLAP_EVENT_PARAM_VALUE,
                        flags: 0,
                    },
                    param_id: id,
                    cookie: self.cookies[&id],
                    note_id: -1,
                    port_index: -1,
                    channel: -1,
                    key: -1,
                    value,
                });
                self.cursor += 1;
            }
            let incoming = clap_input_events {
                ctx: ptr::from_mut(&mut events).cast(),
                size: Some(event_count),
                get: Some(event),
            };
            let block = clap_process {
                steady_time: self.clock as i64,
                frames_count: (b - a) as u32,
                transport: ptr::null(),
                audio_inputs: ins.buffers.as_ptr(),
                audio_outputs: outs.buffers.as_mut_ptr(),
                audio_inputs_count: ins.buffers.len() as u32,
                audio_outputs_count: outs.buffers.len() as u32,
                in_events: &incoming,
                out_events: &outgoing,
            };
            // SAFETY: All event and audio buffers are owned by this call.
            ensure!(
                unsafe { p.process.unwrap()(p, &block) } > 0,
                "CLAP processing failed at frame {}",
                self.clock
            );
            self.instance.poll()?;
            self.clock = end;
            for ch in 0..input.channels {
                output.row_mut(ch)[a..b]
                    .copy_from_slice(&outs.data[ch * BLOCK..ch * BLOCK + b - a]);
            }
        }
        Ok(output)
    }

    fn save(mut self) -> Result<Option<Vec<u8>>> {
        self.stop();
        // SAFETY: No processing is active while the component writes the private state stream.
        unsafe {
            let Some(ext) = self
                .instance
                .extension::<clap_plugin_state>(CLAP_EXT_STATE)?
            else {
                return Ok(None);
            };
            let mut state = State::default();
            let stream = clap_ostream {
                ctx: ptr::from_mut(&mut state).cast(),
                write: Some(write_state),
            };
            ensure!(
                ext.save.context("missing state save")?(self.instance.plugin(), &stream)
                    && !state.overflow,
                "failed to save CLAP state within 64 MiB"
            );
            Ok(Some(state.bytes))
        }
    }
}

pub(super) fn render(
    path: &Path,
    index: u32,
    input: &Signal,
    rate: usize,
    changes: Vec<Change>,
    state: Option<&[u8]>,
) -> Result<(Signal, Option<Vec<u8>>)> {
    let mut stream = Stream::open(
        path,
        index,
        input.channels,
        input.frames,
        rate,
        changes,
        state,
    )?;
    let output = stream.process(input)?;
    Ok((output, stream.save()?))
}
