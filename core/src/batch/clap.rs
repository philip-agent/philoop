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
    plugin::clap_plugin,
    process::clap_process,
    stream::*,
    version::CLAP_VERSION,
};
use scopeguard::defer;
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CString},
    path::Path,
    ptr,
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

unsafe fn parameters(
    plugin: &clap_plugin,
    changes: &[Change],
) -> Result<BTreeMap<u32, *mut c_void>> {
    let mut params = BTreeMap::new();
    if changes.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ext =
        plugin.get_extension.context("missing get_extension")?(plugin, CLAP_EXT_PARAMS.as_ptr());
    let table = ext
        .cast::<clap_plugin_params>()
        .as_ref()
        .context("missing CLAP parameters")?;
    for i in 0..table.count.context("missing parameter count")?(plugin) {
        let mut param: clap_param_info = std::mem::zeroed();
        ensure!(
            table.get_info.context("missing parameter info")?(plugin, i, &mut param),
            "cannot inspect CLAP parameter"
        );
        params.insert(param.id, param);
    }
    for &(_, id, value) in changes {
        let p = params.get(&id).context("unknown CLAP parameter")?;
        ensure!(
            p.flags & CLAP_PARAM_IS_READONLY == 0
                && (p.min_value..=p.max_value).contains(&value)
                && (p.flags & CLAP_PARAM_IS_STEPPED == 0 || value.fract() == 0.),
            "invalid or read-only CLAP parameter {id}"
        );
    }
    Ok(params.into_iter().map(|(k, v)| (k, v.cookie)).collect())
}

pub(super) fn render(
    path: &Path,
    index: u32,
    input: &Signal,
    rate: usize,
    changes: &[Change],
    state: Option<&[u8]>,
) -> Result<(Signal, Option<Vec<u8>>)> {
    let name = CString::new(path.to_str().context("invalid module path")?)?;
    let requests = Requests::default();
    let host = clap_host {
        clap_version: CLAP_VERSION,
        host_data: ptr::from_ref(&requests).cast_mut().cast(),
        name: c"Airlathe".as_ptr(),
        vendor: c"Airlathe".as_ptr(),
        url: c"".as_ptr(),
        version: c"1".as_ptr(),
        get_extension: Some(no_extension),
        request_restart: Some(restart),
        request_process: Some(wake),
        request_callback: Some(callback),
    };
    // SAFETY: A trusted module supplies the CLAP v1 function tables. The host
    // and request flags outlive the plugin. Guards unwind the CLAP lifecycle
    // before unloading the library, including when any extension fails.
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
        defer! {deinit();}
        let factory =
            entry.get_factory.context("missing factory")?(CLAP_PLUGIN_FACTORY_ID.as_ptr())
                .cast::<clap_plugin_factory>()
                .as_ref()
                .context("missing CLAP factory")?;
        ensure!(
            index < factory.get_plugin_count.context("missing class count")?(factory),
            "invalid CLAP index"
        );
        let desc = factory
            .get_plugin_descriptor
            .context("missing descriptor")?(factory, index)
        .as_ref()
        .context("invalid CLAP descriptor")?;
        let p = factory.create_plugin.context("missing create")?(factory, &host, desc.id)
            .as_ref()
            .context("cannot create CLAP plugin")?;
        let destroy = p.destroy.context("missing destroy")?;
        defer! {destroy(p);}
        ensure!(
            p.init.context("missing init")?(p),
            "CLAP initialization failed"
        );
        let poll = || -> Result<()> {
            if requests.callback.swap(false, Ordering::AcqRel) {
                p.on_main_thread.context("missing callback")?(p);
            }
            ensure!(
                !requests.restart.load(Ordering::Acquire),
                "dynamic CLAP restart requested"
            );
            Ok(())
        };
        poll()?;
        let extension = p.get_extension.context("missing extension table")?;
        let states = extension(p, CLAP_EXT_STATE.as_ptr())
            .cast::<clap_plugin_state>()
            .as_ref();
        if let Some(mut bytes) = state {
            let load = states
                .context("CLAP state unsupported")?
                .load
                .context("missing state load")?;
            let stream = clap_istream {
                ctx: ptr::from_mut(&mut bytes).cast(),
                read: Some(read_state),
            };
            ensure!(load(p, &stream), "CLAP state rejected");
            poll()?;
        }
        let ports = extension(p, CLAP_EXT_AUDIO_PORTS.as_ptr())
            .cast::<clap_plugin_audio_ports>()
            .as_ref()
            .context("missing CLAP audio ports")?;
        let mut ins = Buses::new(p, ports, true, input.channels)?;
        let mut outs = Buses::new(p, ports, false, input.channels)?;
        let cookies = parameters(p, changes)?;
        if let Some(mode) = extension(p, CLAP_EXT_RENDER.as_ptr())
            .cast::<clap_plugin_render>()
            .as_ref()
        {
            ensure!(
                !mode
                    .has_hard_realtime_requirement
                    .context("missing render mode")?(p)
                    && mode.set.context("missing render setter")?(p, CLAP_RENDER_OFFLINE),
                "CLAP plugin does not accept offline processing"
            );
        }
        let mut output = Signal::new(input.channels, input.frames)?;
        let deactivate = p.deactivate.context("missing deactivate")?;
        let stop = p.stop_processing.context("missing stop")?;
        let process = p.process.context("missing process")?;
        {
            ensure!(
                p.activate.context("missing activate")?(p, rate as f64, 1, BLOCK as u32),
                "CLAP activation failed"
            );
            defer! {deactivate(p);}
            ensure!(
                p.start_processing.context("missing start")?(p),
                "CLAP processing start failed"
            );
            defer! {stop(p);}
            let mut events = Vec::new();
            let mut cursor = 0;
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
                while let Some(&(at, id, value)) = changes.get(cursor).filter(|c| c.0 < b) {
                    events.push(clap_event_param_value {
                        header: clap_event_header {
                            size: size_of::<clap_event_param_value>() as u32,
                            time: (at - a) as u32,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            type_: CLAP_EVENT_PARAM_VALUE,
                            flags: 0,
                        },
                        param_id: id,
                        cookie: cookies[&id],
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value,
                    });
                    cursor += 1;
                }
                let incoming = clap_input_events {
                    ctx: ptr::from_mut(&mut events).cast(),
                    size: Some(event_count),
                    get: Some(event),
                };
                let block = clap_process {
                    steady_time: a as i64,
                    frames_count: (b - a) as u32,
                    transport: ptr::null(),
                    audio_inputs: ins.buffers.as_ptr(),
                    audio_outputs: outs.buffers.as_mut_ptr(),
                    audio_inputs_count: ins.buffers.len() as u32,
                    audio_outputs_count: outs.buffers.len() as u32,
                    in_events: &incoming,
                    out_events: &outgoing,
                };
                ensure!(
                    process(p, &block) > 0,
                    "CLAP processing failed at frame {a}"
                );
                poll()?;
                for ch in 0..input.channels {
                    output.row_mut(ch)[a..b]
                        .copy_from_slice(&outs.data[ch * BLOCK..ch * BLOCK + b - a]);
                }
            }
        }
        let saved = if let Some(ext) = states {
            let mut state = State::default();
            let stream = clap_ostream {
                ctx: ptr::from_mut(&mut state).cast(),
                write: Some(write_state),
            };
            ensure!(
                ext.save.context("missing state save")?(p, &stream) && !state.overflow,
                "failed to save CLAP state within 64 MiB"
            );
            Some(state.bytes)
        } else {
            None
        };
        Ok((output, saved))
    }
}
