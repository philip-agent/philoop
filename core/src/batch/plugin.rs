//! Native effect dispatch. Only enter from a trusted worker or a direct host call.
use super::*;
use audio::Signal;
use store::Product;

pub(super) const MAX_STATE: usize = 64 << 20;
pub(super) type Change = (usize, u32, f64);

#[path = "insert.rs"]
mod insert;

fn index(n: &Value) -> Result<u32> {
    Ok(serde_json::from_value(
        n.get("index").cloned().unwrap_or_else(|| json!(0)),
    )?)
}

fn module(n: &Value) -> Result<&Path> {
    let path = Path::new(text(n, "path"));
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("clap") || s.eq_ignore_ascii_case("vst3")),
        "expected an absolute .clap or .vst3 file path"
    );
    Ok(path)
}

/// Called only by a trusted worker or a client opting into in-process probing.
pub(super) fn dispatch(request: &Value) -> Result<Value> {
    let path = module(request)?;
    let index = index(request)?;
    let hash = sha(path)?;
    let mut info = if path.extension().unwrap().eq_ignore_ascii_case("clap") {
        super::clap::probe(path, index)?
    } else {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            let adapter = Adapter::new(request, &request["environment"])?;
            adapter.call(path, index, None, 0, &[], None)?.info
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
        bail!("VST3 needs Windows x64 and the native adapter. See docs/vst3.md")
    };
    ensure!(sha(path)? == hash, "plugin binary changed during probe");
    info["path"] = json!(path);
    info["binary_sha256"] = json!(hash);
    Ok(info)
}

fn changes(n: &Value) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for (k, value) in fields(&n["params"]) {
        if n["automation"].get(k).is_none() {
            changes.push((
                0,
                k.parse()?,
                value.as_f64().context("invalid plugin value")?,
            ));
        }
    }
    for (k, curve) in fields(&n["automation"]) {
        let id = k.parse()?;
        for (i, p) in list(&curve["points"]).iter().enumerate() {
            let frame = num(&p[0]);
            let value = p[1].as_f64().context("invalid plugin value")?;
            if i == 0 && frame != 0 {
                changes.push((0, id, value));
            }
            changes.push((frame, id, value));
        }
    }
    changes.sort_by_key(|&(frame, id, _)| (frame, id));
    Ok(changes)
}

fn read_state(file: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(file)?
        .take(MAX_STATE as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_STATE, "plugin state exceeds 64 MiB");
    Ok(data)
}

fn open_insert(
    node: &Value,
    root: &Path,
    channels: usize,
    frames: usize,
    rate: usize,
) -> Result<super::clap::Stream> {
    let path = module(node)?;
    ensure!(
        path.extension().unwrap().eq_ignore_ascii_case("clap"),
        "invalid CLAP insert"
    );
    ensure!(
        sha(path)? == text(node, "binary_sha256"),
        "plugin binary changed"
    );
    let state = node["files"]["state"]
        .as_str()
        .map(|name| read_state(&store::input(root, name)?))
        .transpose()?;
    super::clap::Stream::open(
        path,
        index(node)?,
        channels,
        frames,
        rate,
        changes(node)?,
        state.as_deref(),
    )
}

/// Called only in the explicitly launched CLAP worker, after detaching stdio.
/// Reuse Batch validation, dependency resolution and the stateful CLAP host.
pub fn serve_clap(source: impl std::io::BufRead, sink: impl Write) -> Result<()> {
    serve(source, sink, None)
}

type MonitorCallback = extern "C" fn(u32, usize, usize, *mut u8, usize) -> i32;

enum Insert {
    Clap(Box<super::clap::Stream>),
    Python(usize, MonitorCallback),
}

// The same worker protocol, validation and block clock drive both kinds of
// monitor. The only foreign calls prepare and execute custom Python nodes.
fn serve(
    mut source: impl std::io::BufRead,
    mut sink: impl Write,
    host: Option<MonitorCallback>,
) -> Result<()> {
    use std::io::BufRead;

    let mut line = Vec::new();
    // The parent builds the config envelope around the original request's chain.
    source
        .by_ref()
        .take(2 * crate::LINE_LIMIT as u64)
        .read_until(b'\n', &mut line)?;
    ensure!(line.last() == Some(&b'\n'), "invalid monitor configuration");
    let mut config = decode(&line, true)?;
    if host.is_some() {
        // Recheck every pin before running user Python. The native worker
        // always requires a controller-supplied pin at open_insert.
        let nodes = config["chain"].take();
        config["chain"] = replay::dispatch(&json!({"action":"pin_effects","chain":nodes}))?;
    } else {
        ensure!(
            list(&config["chain"])
                .iter()
                .all(|node| node["op"] == "plugin"),
            "expected a CLAP-only monitor chain"
        );
    }
    let project = replay::monitor(&config, &json!("dry.wav"))?;
    let root = Path::new(text(&config, "root")).canonicalize()?;
    let channels = num(&config["channels"]);
    let frames = num(&project["frames"]);
    let rate = num(&project["rate"]);
    let mut chain = Vec::new();
    for i in 1..=list(&config["chain"]).len() {
        let name = format!("fx{i}");
        let node = &project["nodes"][&name];
        let step = if node["op"] == "python" {
            let callback = host.context("missing Python host")?;
            for input in project::dependencies(node) {
                store::input(&root, input)?;
            }
            let mut spec =
                serde_json::to_vec(&json!({"name":name,"node":node,"root":config["root"],
                "frames":frames,"rate":rate,"channels":channels}))?;
            ensure!(
                callback(0, i, 0, spec.as_mut_ptr(), spec.len()) == 0,
                "cannot open {name}"
            );
            Insert::Python(i, callback)
        } else {
            Insert::Clap(Box::new(open_insert(node, &root, channels, frames, rate)?))
        };
        chain.push(step);
    }
    let mut bytes = vec![0; 512 * channels * 4];
    sink.write_all(b"ready\n")?;
    sink.flush()?;
    for start in (0..frames).step_by(512) {
        // EOF at a block boundary is a normal early stop. Partial blocks fail.
        if source.fill_buf()?.is_empty() {
            break;
        }
        let count = (frames - start).min(512);
        let buf = &mut bytes[..count * channels * 4];
        source.read_exact(buf)?;
        let mut signal = Signal::new(channels, count)?;
        for (i, sample) in buf.as_chunks::<4>().0.iter().enumerate() {
            signal.row_mut(i % channels)[i / channels] = f32::from_le_bytes(*sample);
        }
        signal.check()?;
        for step in &mut chain {
            match step {
                Insert::Clap(stream) => signal = stream.process(&signal)?,
                Insert::Python(index, call) => {
                    let data: &mut [u8] = bytemuck::cast_slice_mut(&mut signal.data);
                    ensure!(
                        call(4, *index, start, data.as_mut_ptr(), data.len()) == 0,
                        "fx{index} failed"
                    );
                }
            }
            signal.check()?;
        }
        for (i, sample) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *sample = signal.row(i % channels)[i / channels].to_le_bytes();
        }
        sink.write_all(buf)?;
        sink.flush()?;
    }
    Ok(())
}

/// Drive the trusted mixed monitor from Python, after redirecting its stdio.
/// The callback gets node setup JSON (0), errors (1) or one mutable planar
/// native float32 block (4). The extra arguments are effect index and frame.
///
/// # Safety
/// Both handles must remain open throughout the call. The callback must not
/// unwind, retain any pointer, or write outside the supplied block.
#[no_mangle]
pub unsafe extern "C" fn airlathe_monitor_v1(
    input: isize,
    output: isize,
    callback: MonitorCallback,
) -> i32 {
    fn duplicate(handle: isize) -> Result<fs::File> {
        // SAFETY: the caller keeps its private pipe open until we return.
        #[cfg(unix)]
        let file = unsafe { std::os::fd::BorrowedFd::borrow_raw(handle.try_into()?) };
        #[cfg(windows)]
        let file = unsafe { std::os::windows::io::BorrowedHandle::borrow_raw(handle as _) };
        Ok(fs::File::from(file.try_clone_to_owned()?))
    }
    let result = std::panic::catch_unwind(|| -> Result<()> {
        serve(
            std::io::BufReader::new(duplicate(input)?),
            duplicate(output)?,
            Some(callback),
        )
    });
    let mut message = match result {
        Ok(Ok(())) => return 0,
        Ok(Err(err)) => format!("{err:#}").into_bytes(),
        Err(_) => b"internal monitor error".to_vec(),
    };
    callback(1, 0, 0, message.as_mut_ptr(), message.len());
    1
}

pub fn process(j: &Job, n: &Value, source: &Path, input: &Signal) -> Result<Product> {
    let path = module(n)?;
    ensure!(
        sha(path)? == text(n, "binary_sha256"),
        "plugin binary changed"
    );
    let state = if let Some(rel) = n["files"]["state"].as_str() {
        Some(read_state(&source.join(rel))?)
    } else {
        None
    };
    let changes = changes(n)?;
    let index = index(n)?;
    let (signal, state) = if path.extension().unwrap().eq_ignore_ascii_case("clap") {
        super::clap::render(path, index, input, j.rate, changes, state.as_deref())?
    } else {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            let adapter = Adapter::new(&j.request, &j.environment)?;
            adapter.render(path, index, input, j.rate, &changes, state.as_deref())?
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
        bail!("VST3 needs Windows x64 and the native adapter. See docs/vst3.md")
    };
    ensure!(
        sha(path)? == text(n, "binary_sha256"),
        "plugin binary changed during processing"
    );
    Ok(Product {
        signal,
        state,
        checkpoints: None,
    })
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
struct Adapter<'a>(&'a Path);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
struct VstResult {
    info: Value,
    signal: Option<Signal>,
    state: Option<Vec<u8>>,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
impl<'a> Adapter<'a> {
    fn new(req: &'a Value, env: &Value) -> Result<Self> {
        let host = Path::new(text(req, "vst3"));
        ensure!(
            host.is_absolute() && host.is_file(),
            "VST3 needs Windows x64 and the native adapter. See docs/vst3.md"
        );
        ensure!(
            sha(host)? == text(env, "vst3_sha256"),
            "VST3 adapter changed"
        );
        Ok(Self(host))
    }

    fn render(
        &self,
        path: &Path,
        index: u32,
        input: &Signal,
        rate: usize,
        changes: &[Change],
        state: Option<&[u8]>,
    ) -> Result<(Signal, Option<Vec<u8>>)> {
        let result = self.call(path, index, Some(input), rate, changes, state)?;
        Ok((result.signal.context("missing VST3 output")?, result.state))
    }

    fn call(
        &self,
        path: &Path,
        index: u32,
        input: Option<&Signal>,
        rate: usize,
        changes: &[Change],
        state: Option<&[u8]>,
    ) -> Result<VstResult> {
        use std::os::windows::ffi::OsStrExt;
        // Mirrors native/vst3.cpp. The SDK remains behind that adapter's C ABI.
        #[repr(C)]
        struct Point {
            frame: i32,
            id: u32,
            value: f64,
        }
        #[repr(C)]
        struct Parameter {
            id: u32,
            steps: i32,
            flags: i32,
            initial: f64,
            value: f64,
            name: [u16; 128],
            unit: [u16; 128],
        }
        #[repr(C)]
        struct Output {
            error: [u8; 256],
            name: [u8; 64],
            vendor: [u8; 64],
            version: [u8; 64],
            cid: [u8; 16],
            classes: i32,
            inputs: i32,
            outputs: i32,
            input_buses: i32,
            output_buses: i32,
            latency: u32,
            tail: u32,
            count: i32,
            params: *const Parameter,
            state: *const u8,
            size: i32,
        }
        const _: () = assert!(
            size_of::<Parameter>() == 544 && size_of::<Output>() == 520 && size_of::<Point>() == 16
        );
        type Run = unsafe extern "C" fn(
            *const u16,
            i32,
            *mut f32,
            *mut f32,
            i32,
            i32,
            i32,
            *const Point,
            i32,
            *const u8,
            i32,
        ) -> *mut Output;
        type Free = unsafe extern "C" fn(*mut Output);
        let points = changes
            .iter()
            .map(|&(frame, id, value)| {
                ensure!(
                    (0.0..=1.0).contains(&value),
                    "VST3 parameter {id} must be normalized"
                );
                Ok(Point {
                    frame: frame.try_into()?,
                    id,
                    value,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut data = input.map(|s| s.data.clone());
        let mut out = input
            .map(|s| Signal::new(s.channels, s.frames))
            .transpose()?;
        // SAFETY: The trusted adapter owns its return buffer until airlathe_free.
        // All pointer arguments are backed by storage lasting through the call.
        unsafe {
            let lib = libloading::Library::new(self.0)?;
            let run = lib.get::<Run>(b"airlathe_run\0")?;
            let free = lib.get::<Free>(b"airlathe_free\0")?;
            let raw = run(
                path.as_ptr(),
                index.try_into()?,
                data.as_mut()
                    .map_or(std::ptr::null_mut(), |d| d.as_mut_ptr()),
                out.as_mut()
                    .map_or(std::ptr::null_mut(), |s| s.data.as_mut_ptr()),
                input.map_or(0, |s| s.channels).try_into()?,
                input.map_or(0, |s| s.frames).try_into()?,
                rate.try_into()?,
                points.as_ptr(),
                points.len().try_into()?,
                state.map_or(std::ptr::null(), |s| s.as_ptr()),
                state.map_or(0, |s| s.len() as i32),
            );
            let result = raw.as_ref().context("cannot allocate VST3 result")?;
            scopeguard::defer! {free(raw);}
            let error = result.error.split(|&x| x == 0).next().unwrap();
            ensure!(error.is_empty(), "{}", String::from_utf8_lossy(error));
            if input.is_none() {
                let label = |field: &[u8]| {
                    String::from_utf8_lossy(field.split(|&b| b == 0).next().unwrap()).into_owned()
                };
                let wide = |field: &[u16]| {
                    String::from_utf16_lossy(field.split(|&b| b == 0).next().unwrap())
                };
                let mut params = json!({});
                ensure!(
                    (0..=100_000).contains(&result.count),
                    "invalid VST3 parameter count"
                );
                if result.count > 0 {
                    ensure!(!result.params.is_null(), "missing VST3 parameters");
                    for p in std::slice::from_raw_parts(result.params, result.count as usize) {
                        params[p.id.to_string()] = json!({"name":wide(&p.name),"unit":wide(&p.unit),"steps":p.steps,
                        "flags":p.flags,"min":0.0,"max":1.0,"default":p.initial,"value":p.value,"readonly":p.flags&2!=0});
                    }
                }
                let info = json!({"name":label(&result.name),"vendor":label(&result.vendor),"version":label(&result.version),
                "id":format!("{:X}",uuid::Uuid::from_bytes_le(result.cid).simple()),"index":index,"count":result.classes,
                "inputs":result.inputs,"outputs":result.outputs,"input_buses":result.input_buses,
                "output_buses":result.output_buses,"latency_samples":result.latency,"tail_samples":result.tail,
                "state":result.size>=0,"params":params});
                return Ok(VstResult {
                    info,
                    signal: None,
                    state: None,
                });
            }
            let saved = if result.size > 0 {
                ensure!(
                    !result.state.is_null() && result.size as usize <= MAX_STATE,
                    "invalid VST3 state"
                );
                Some(std::slice::from_raw_parts(result.state, result.size as usize).to_vec())
            } else {
                None
            };
            Ok(VstResult {
                info: Value::Null,
                signal: out,
                state: saved,
            })
        }
    }
}
