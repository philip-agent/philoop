//! Disposable workers for trusted Render, Preview and Probe calls.
//! Keep native modules and custom code behind the same resource limits.
use super::*;
use std::{
    io,
    process::{Child, Command, Stdio},
    time::Duration,
};

#[cfg(windows)]
fn assign(child: &Child, memory: Option<usize>) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: unnamed, non-inheritable handle. The OwnedHandle is its sole owner.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if let Some(bytes) = memory {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
        limits.JobMemoryLimit = bytes;
    }
    // SAFETY: the limits buffer and both handles live through both Win32 calls.
    unsafe {
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(handle)
}

#[cfg(unix)]
fn configure(cmd: &mut Command, _memory: Option<usize>) {
    use std::os::unix::process::CommandExt;
    // SAFETY: only async-signal-safe operations between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0
                || libc::setrlimit(
                    libc::RLIMIT_CORE,
                    &libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    },
                ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            if let Some(bytes) = _memory {
                let bytes = bytes as libc::rlim_t;
                if libc::setrlimit(
                    libc::RLIMIT_AS,
                    &libc::rlimit {
                        rlim_cur: bytes,
                        rlim_max: bytes,
                    },
                ) != 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

fn wait(
    child: Child,
    start: Instant,
    timeout: Duration,
    _memory: Option<usize>,
) -> Result<Option<std::process::ExitStatus>> {
    let mut child = scopeguard::guard(child, |mut child| {
        #[cfg(unix)]
        // SAFETY: setsid made the child's PID its new process group ID.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    });
    #[cfg(windows)]
    let _job = assign(&child, _memory)?;
    // Both entry points wait for EOF before loading any processor or plugin.
    drop(child.stdin.take());
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if start.elapsed() >= timeout {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn drain(mut reader: io::PipeReader) -> io::Result<Vec<u8>> {
    let mut tail = Vec::with_capacity(16384);
    let mut buf = [0; 8192];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(tail);
        }
        tail.extend_from_slice(&buf[..n]);
        tail.drain(..tail.len().saturating_sub(buf.len()));
    }
}

/// Run a trusted worker or compiler with a bounded log and deadline.
pub(crate) fn supervise(
    mut cmd: Command,
    timeout: Duration,
    memory: Option<usize>,
) -> Result<(Option<std::process::ExitStatus>, Vec<u8>)> {
    let (reader, writer) = io::pipe()?;
    cmd.stdin(Stdio::piped())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    #[cfg(unix)]
    configure(&mut cmd, memory);
    // A descendant can inherit a log descriptor and start a new session.
    // A pipe left open by that process must never hold the supervisor forever.
    let (writer_done, logs) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new().spawn(move || {
        let _ = writer_done.send(drain(reader));
    })?;
    let start = Instant::now();
    let child = cmd.spawn()?;
    drop(cmd);
    let status = wait(child, start, timeout, memory)?;
    let bytes = logs
        .recv_timeout(Duration::from_secs(1))
        .context("worker exited with an open log pipe")??;
    Ok((status, bytes))
}

pub(super) fn selected(req: &Value) -> Result<Vec<String>> {
    let p = &req["project"];
    let targets = if req["targets"].is_null() {
        vec![text(p, "output").to_owned()]
    } else {
        serde_json::from_value(req["targets"].clone())?
    };
    project::validate(p, &targets)
}

pub(super) fn prepare(req: &mut Value) -> Result<()> {
    let vst3 = req["_host"]["vst3"].clone();
    if req["action"] != "plugin_probe"
        && selected(req)?
            .iter()
            .any(|n| req["project"]["nodes"][n]["op"] == "patch")
    {
        let binary = req["_host"]["patch_binary"]
            .as_str()
            .map(PathBuf::from)
            .map(Ok)
            .unwrap_or_else(std::env::current_exe)?;
        req["environment"]["patch_sha256"] = json!(sha(&binary)?);
    }
    req["vst3"] = vst3;
    Ok(())
}

pub fn needs_kernel(req: &Value) -> Result<bool> {
    Ok(selected(req)?
        .iter()
        .any(|name| req["project"]["nodes"][name]["op"] == "kernel"))
}

pub(super) fn limits(config: &Value) -> Result<(Duration, Option<usize>)> {
    let seconds = if config["timeout"].is_null() {
        120.0
    } else {
        config["timeout"]
            .as_f64()
            .context("timeout must be positive")?
    };
    let timeout = Duration::try_from_secs_f64(seconds).context("timeout must be positive")?;
    ensure!(!timeout.is_zero(), "timeout must be positive");
    let memory = if config["memory_mb"].is_null() {
        None
    } else {
        let mb = num(&config["memory_mb"]);
        ensure!(mb > 0, "memory_mb must be positive");
        Some(
            mb.checked_mul(1024 * 1024)
                .context("invalid memory limit")?,
        )
    };
    Ok((timeout, memory))
}

/// Execute a native Batch job in-process.
pub(super) fn host(mut request: Value, base: Option<planning::Baseline>) -> Result<Value> {
    let _ = limits(&request["_host"])?;
    prepare(&mut request)?;
    request.as_object_mut().and_then(|m| m.remove("_host"));
    let dir = tempfile::tempdir()?;
    request["job"] = json!(dir.path());
    super::run_with_base(request, &mut |_| bail!("processor host unavailable"), base)
}
