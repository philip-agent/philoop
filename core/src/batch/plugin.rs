//! Native offline effect dispatch. Only enter from a disposable trusted worker.
use super::*;
use audio::Signal;
use store::Product;

pub(super) const MAX_STATE: usize = 64 << 20;
pub(super) type Change = (usize, u32, f64);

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

pub fn process(j: &Job, n: &Value, source: &Path, input: &Signal) -> Result<Product> {
    let path = Path::new(text(n, "path"));
    ensure!(
        sha(path)? == text(n, "binary_sha256"),
        "plugin binary changed"
    );
    let state = if let Some(rel) = n["files"]["state"].as_str() {
        let file = source.join(rel);
        ensure!(
            file.metadata()?.len() <= MAX_STATE as u64,
            "plugin state exceeds 64 MiB"
        );
        Some(fs::read(file)?)
    } else {
        None
    };
    let changes = changes(n)?;
    let index = u32::try_from(num(&n["index"]))?;
    let (signal, state) = if path.extension().unwrap().eq_ignore_ascii_case("clap") {
        super::clap::render(path, index, input, j.rate, &changes, state.as_deref())?
    } else {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            vst3(j, path, index, input, &changes, state.as_deref())?
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
        bail!("VST3 needs Windows x64 and native/build_vst3.py")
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
fn vst3(
    j: &Job,
    path: &Path,
    index: u32,
    input: &Signal,
    changes: &[Change],
    state: Option<&[u8]>,
) -> Result<(Signal, Option<Vec<u8>>)> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt};
    // Mirrors native/vst3.cpp. The SDK remains behind that adapter's C ABI.
    #[repr(C)]
    struct Point {
        frame: i32,
        id: u32,
        value: f64,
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
        params: *mut c_void,
        state: *const u8,
        size: i32,
    }
    const _: () = assert!(size_of::<Output>() == 520 && size_of::<Point>() == 16);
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
    let host = Path::new(text(&j.request, "vst3"));
    ensure!(
        host.is_absolute() && host.is_file(),
        "VST3 needs Windows x64 and native/build_vst3.py"
    );
    ensure!(
        sha(host)? == text(&j.environment, "vst3_sha256"),
        "VST3 adapter changed"
    );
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
    let mut data = input.data.clone();
    let mut out = Signal::new(input.channels, input.frames)?;
    // SAFETY: The trusted adapter owns its return buffer until airlathe_free.
    // All pointer arguments are backed by storage lasting through the call.
    unsafe {
        let lib = libloading::Library::new(host)?;
        let run = lib.get::<Run>(b"airlathe_run\0")?;
        let free = lib.get::<Free>(b"airlathe_free\0")?;
        let raw = run(
            path.as_ptr(),
            index.try_into()?,
            data.as_mut_ptr(),
            out.data.as_mut_ptr(),
            input.channels.try_into()?,
            input.frames.try_into()?,
            j.rate.try_into()?,
            points.as_ptr(),
            points.len().try_into()?,
            state.map_or(std::ptr::null(), |s| s.as_ptr()),
            state.map_or(0, |s| s.len() as i32),
        );
        let result = raw.as_ref().context("cannot allocate VST3 result")?;
        scopeguard::defer! {free(raw);}
        let error = result.error.split(|&x| x == 0).next().unwrap();
        ensure!(error.is_empty(), "{}", String::from_utf8_lossy(error));
        let saved = if result.size > 0 {
            ensure!(
                !result.state.is_null() && result.size as usize <= MAX_STATE,
                "invalid VST3 state"
            );
            Some(std::slice::from_raw_parts(result.state, result.size as usize).to_vec())
        } else {
            None
        };
        Ok((out, saved))
    }
}
