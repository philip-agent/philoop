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

fn launch(
    mut cmd: Command,
    dir: &Path,
    request: Value,
    timeout: Duration,
    memory: Option<usize>,
) -> Result<Value> {
    ensure!(
        !timeout.is_zero() && memory != Some(0),
        "limits must be positive"
    );
    serde_json::to_writer(fs::File::create_new(dir.join("request.json"))?, &request)?;
    cmd.arg(dir);
    let (status, bytes) = supervise(cmd, timeout, memory)?;
    let tail = String::from_utf8_lossy(&bytes);
    let stage = fs::read_to_string(dir.join("stage")).unwrap_or_else(|_| "startup".into());
    let Some(status) = status else {
        bail!(
            "{stage}: worker timeout after {}s (deadline exceeded)\n{tail}",
            timeout.as_secs_f64()
        );
    };
    if !status.success() {
        let code = status
            .code()
            .map_or_else(|| status.to_string(), |x| x.to_string());
        if request["standalone"] == true {
            bail!("{stage}: Batch worker exited with {code}\n{tail}");
        }
        bail!("{stage}: worker exit {code}\n{tail}");
    }
    let mut response = read_request(&dir.join("result.json"))
        .with_context(|| format!("{stage}: worker exited without a complete result\n{tail}"))?;
    if let Some(error) = response["error"].as_str() {
        bail!("{stage}: {error}\n{tail}");
    }
    let mut result = response["result"].take();
    ensure!(result.is_object(), "invalid worker response");
    if !bytes.is_empty() {
        result["log_tail"] = json!(tail);
    }
    Ok(result)
}

#[derive(Debug)]
pub struct Failure;

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("worker failed")
    }
}
impl std::error::Error for Failure {}

fn selected(req: &Value) -> Result<Vec<String>> {
    let p = &req["project"];
    let targets = if req["targets"].is_null() {
        vec![text(p, "output").to_owned()]
    } else {
        serde_json::from_value(req["targets"].clone())?
    };
    project::validate(p, &targets)
}

pub(super) fn prepare(req: &mut Value) -> Result<()> {
    let config = &req["_host"];
    let mut patch = None;
    if req["action"] != "plugin_probe"
        && selected(req)?
            .iter()
            .any(|n| req["project"]["nodes"][n]["op"] == "patch")
    {
        patch = Some(sha(Path::new(text(config, "patch_binary")))?);
    }
    req["vst3"] = config["vst3"].clone();
    if let Some(hash) = patch {
        req["environment"]["patch_sha256"] = json!(hash);
    }
    Ok(())
}

pub fn needs_python(req: &Value) -> Result<bool> {
    if req["action"] == "plugin_probe" {
        return Ok(false);
    }
    let numpy = req["environment"]["mix"]["backend"] == "numpy";
    Ok(selected(req)?.iter().any(|name| {
        let op = text(&req["project"]["nodes"][name], "op");
        op == "python" || (op == "mix" && numpy)
    }))
}

pub(super) fn limits(config: &Value) -> Result<(Duration, Option<usize>)> {
    if config["python"].is_string() {
        ensure!(
            !config["timeout"].is_null() && !config["memory_mb"].is_null(),
            "timeout and memory_mb must be positive"
        );
    }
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

/// Resolve a worker based on the selected dependency closure. The host
/// configuration is removed before writing the request to the private job.
pub(super) fn host(mut request: Value) -> Result<Value> {
    let (timeout, memory) = limits(&request["_host"])?;
    prepare(&mut request)?;
    let python = needs_python(&request)?;
    let config = request
        .as_object_mut()
        .and_then(|m| m.remove("_host"))
        .context("missing host")?;
    let dir = tempfile::tempdir()?;
    // The standalone CLI may execute pure native graphs directly unless
    // explicit limits were requested. A plugin always needs crash containment.
    if request["standalone"] == true
        && config["timeout"].is_null()
        && memory.is_none()
        && request["action"] != "plugin_probe"
        && !python
        && !selected(&request)?
            .iter()
            .any(|n| request["project"]["nodes"][n]["op"] == "plugin")
    {
        request["job"] = json!(dir.path());
        return super::run(request, &mut |_| bail!("processor host unavailable"));
    }
    let mut cmd = if python {
        let mut cmd = crate::helper(
            config["python"]
                .as_str()
                .context("selected nodes require a Python processor host")?,
        );
        cmd.args(["-P", text(&config, "script")]);
        cmd
    } else {
        let binary = Path::new(text(&config, "binary"));
        ensure!(
            request["environment"]["worker_sha256"] == sha(binary)?,
            "Batch worker binary changed"
        );
        let mut cmd = crate::helper(binary);
        cmd.arg("--batch-worker");
        cmd
    };
    request["job"] = json!(dir.path());
    for (name, value) in fields(&config["env"]) {
        cmd.env(name, value.as_str().context("invalid worker environment")?);
    }
    launch(cmd, dir.path(), request, timeout, memory).context(Failure)
}
