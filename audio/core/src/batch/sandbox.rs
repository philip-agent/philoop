//! Preview untrusted projects in a pinned Linux image. Only a checked packet
//! crosses into the container. Only bounded planar samples come back.
use super::*;
use intake::{MAX_AUDIO, MAX_JSON};
#[cfg(test)]
#[path = "tests/sandbox.rs"]
mod tests;
use std::{
    env,
    io::{self, Seek},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

#[cfg(any(target_os = "linux", test))]
#[path = "sandbox_guest.rs"]
mod container;
#[cfg(target_os = "linux")]
pub use container::guest;
#[cfg(not(target_os = "linux"))]
pub fn guest(_memory_mb: u64) -> Result<()> {
    bail!("the sandbox worker requires a Linux container")
}

struct Limits {
    image: String,
    timeout: Duration,
    memory_mb: u64,
}

impl Limits {
    fn from_request(req: &Value) -> Result<Self> {
        let image = if req["image"].is_null() {
            env::var("PHILOOP_SANDBOX_IMAGE").unwrap_or_default()
        } else {
            text(req, "image").to_owned()
        };
        ensure!(
            image.strip_prefix("sha256:").is_some_and(is_hash),
            "set image or PHILOOP_SANDBOX_IMAGE to a trusted local sha256: image ID"
        );
        let memory_mb = req
            .get("memory_mb")
            .map_or(Some(2048), Value::as_u64)
            .unwrap_or(0);
        let timeout = req
            .get("timeout")
            .map_or(Some(120.), Value::as_f64)
            .unwrap_or(0.);
        ensure!(
            (64..=1_048_576).contains(&memory_mb) && timeout > 0. && timeout <= 86_400.,
            "invalid sandbox timeout or memory limit"
        );
        Ok(Self {
            image,
            timeout: Duration::try_from_secs_f64(timeout)?.max(Duration::from_nanos(1)),
            memory_mb,
        })
    }
}

// Read no profile, proxy settings or remote Docker credentials. Never search
// relative PATH entries or resolve the Docker executable in the current folder.
fn docker() -> Result<PathBuf> {
    let cwd = env::current_dir()?.canonicalize()?;
    let name = if cfg!(windows) {
        "docker.exe"
    } else {
        "docker"
    };
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        if !dir.is_absolute() || dir.canonicalize().ok().as_ref() == Some(&cwd) {
            continue;
        }
        let Ok(path) = dir.join(name).canonicalize() else {
            continue;
        };
        if path.parent() == Some(&cwd) || !path.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if path.metadata()?.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        return Ok(path);
    }
    bail!("sandbox requires a local Docker CLI and Linux engine")
}

fn commands(cli: &Path, config: &Path, name: &str, limits: &Limits) -> (Command, Command) {
    let host = if cfg!(windows) {
        "npipe:////./pipe/docker_engine"
    } else {
        "unix:///var/run/docker.sock"
    };
    let command = || {
        let mut cmd = crate::helper(cli);
        cmd.arg("--config")
            .arg(config)
            .args(["--host", host])
            .current_dir(config)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in ["HOME", "USERPROFILE", "TMP", "TEMP", "TMPDIR"] {
            cmd.env(key, config);
        }
        #[cfg(windows)]
        if let Some(system) = env::var_os("SystemRoot") {
            cmd.env("SystemRoot", system);
        }
        cmd
    };
    let memory = limits.memory_mb;
    let mut run = command();
    run.args([
        "run",
        "--name",
        name,
        "--rm",
        "--pull=never",
        "--interactive",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--user=65534:65534",
        "--security-opt=no-new-privileges=true",
        "--security-opt=seccomp=builtin",
        "--cgroupns=private",
        "--ipc=none",
        "--pids-limit=64",
        "--cpus=2",
        "--ulimit=core=0:0",
        "--ulimit=nofile=256:256",
        "--log-driver=none",
        "--no-healthcheck",
        &format!("--memory={memory}m"),
        &format!("--memory-swap={memory}m"),
        "--tmpfs",
        &format!("/tmp:rw,nosuid,nodev,noexec,mode=1777,size={memory}m"),
        "--workdir=/tmp",
        "--entrypoint=/usr/bin/timeout",
        &limits.image,
        "--signal=KILL",
        &limits.timeout.as_secs_f64().ceil().to_string(),
        "/opt/audio/core/target/release/philoop-render",
        "--philoop-sandbox-v1",
        &memory.to_string(),
    ]);
    let mut cleanup = command();
    cleanup.args(["rm", "--force", name]);
    (run, cleanup)
}

fn remove(cleanup: &mut Command) {
    // --rm and the independent in-container deadline also bound abandoned jobs.
    if let Ok(mut child) = cleanup.spawn() {
        let started = Instant::now();
        while let Ok(None) = child.try_wait() {
            if started.elapsed() >= Duration::from_secs(5) {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn capture(mut reader: impl Read, limit: u64) -> Result<fs::File> {
    let mut file = tempfile::tempfile()?;
    let size = io::copy(&mut reader.by_ref().take(limit + 1), &mut file)?;
    ensure!(size <= limit, "sandbox output exceeded its limit");
    file.rewind()?;
    Ok(file)
}

fn launch(
    mut run: Command,
    mut cleanup: Command,
    packet: fs::File,
    timeout: Duration,
    limit: u64,
) -> Result<fs::File> {
    let start = Instant::now();
    let child = run
        .stdin(packet)
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot start the sandbox Docker CLI")?;
    let mut child = scopeguard::guard(child, |mut child| {
        let _ = child.kill();
        let _ = child.wait();
        remove(&mut cleanup);
    });
    let stdout = child.stdout.take().context("missing sandbox pipe")?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let _ = tx.send(capture(stdout, limit));
    })?;
    let mut result = None;
    loop {
        if start.elapsed() >= timeout {
            bail!("sandbox timed out");
        }
        if result.is_none() {
            match rx.try_recv() {
                Ok(Ok(file)) => result = Some(file),
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("sandbox output exceeded its limit or could not be saved")
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(),"sandbox failed ({status}). Check the local Linux Docker engine, pinned image, limits and project");
            if let Some(file) = result {
                // try_wait already reaped Docker and --rm owns a successful job.
                drop(scopeguard::ScopeGuard::into_inner(child));
                return Ok(file);
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
}

// File dependencies are length-prefixed, bounded and hashed. Root, store,
// environment and action are never part of the wire format.
fn packet(header: &Value, root: &Value, out: &mut impl Write) -> Result<Value> {
    let json = identity::canonical(header)?;
    ensure!(
        json.len() as u64 <= MAX_JSON,
        "sandbox request exceeds 16 MiB"
    );
    out.write_all(&(json.len() as u32).to_le_bytes())?;
    out.write_all(json.as_bytes())?;
    let mut selected = header.clone();
    selected["root"] = root.clone();
    intake::stream_inputs(&selected, |chunk| Ok(out.write_all(chunk)?))
}

fn output_limit(header: &Value) -> u64 {
    let frames = num(&header["stop"]) - num(&header["start"]);
    let count = list(&header["targets"]).len();
    let bytes = frames
        .saturating_mul(count)
        .saturating_mul(256 * 4)
        .min(MAX_AUDIO);
    (4 + 2 * count + bytes) as u64
}

fn receive(
    mut data: impl Read,
    header: &Value,
    limits: &Limits,
    hashes: Value,
    destination: &Path,
) -> Result<Value> {
    let mut magic = [0; 4];
    data.read_exact(&mut magic)
        .context("truncated sandbox result")?;
    ensure!(&magic == b"EPS1", "invalid sandbox response");
    let rate = num(&header["project"]["rate"]);
    let frames = num(&header["stop"]) - num(&header["start"]);
    let mut stats = json!({});
    let mut remaining = MAX_AUDIO;
    for (index, name) in list(&header["targets"]).iter().enumerate() {
        let mut width = [0; 2];
        data.read_exact(&mut width)
            .context("truncated sandbox result")?;
        let width = usize::from(u16::from_le_bytes(width));
        ensure!(
            (1..=256).contains(&width) && frames <= remaining / (width * 4),
            "invalid sandbox output dimensions"
        );
        remaining -= width * frames * 4;
        let mut signal = audio::Signal::new(width, frames)?;
        data.read_exact(bytemuck::cast_slice_mut(&mut signal.data))
            .context("truncated sandbox result")?;
        #[cfg(target_endian = "big")]
        for value in &mut signal.data {
            *value = f32::from_le_bytes(value.to_ne_bytes());
        }
        signal.check().context("nonfinite sandbox result")?;
        stats[name.as_str().unwrap()] = signal.stats(rate);
        store::write_npy(&destination.join(format!("{index}.npy")), &signal)?;
    }
    ensure!(data.read(&mut [0])? == 0, "trailing sandbox data");
    Ok(
        json!({"execution":"sandboxed","image":limits.image,"files":hashes,"targets":header["targets"],
        "stats":stats,"start":header["start"],"stop":header["stop"],"rate":rate,"frames":frames,
        "project_frames":header["project"]["frames"],"retain":"targets"}),
    )
}

/// The trusted caller owns a private empty destination directory for the
/// lifetime of this preview. A failure never enters any trusted host callback.
pub fn run(req: &Value) -> Result<Value> {
    let started = Instant::now();
    let limits = Limits::from_request(req)?;
    let destination = Path::new(
        req["destination"]
            .as_str()
            .context("missing sandbox destination")?,
    );
    let mut selected = req.clone();
    if let Some(path) = req["project"].as_str() {
        let path = Path::new(path);
        selected["project"] = intake::read_project(path)?;
        if selected["root"].is_null() {
            selected["root"] = json!(path.parent().context("invalid project path")?);
        }
    }
    let mut header = intake::sandbox_request(&selected)?;
    // Bind explicit approval of the complete document to the redacted subset.
    if fields(&header["project"]["nodes"])
        .values()
        .any(|n| n["op"] == "processor")
    {
        ensure!(
            req["authorize"] == digest(&selected["project"])?,
            "sandbox processor project not authorized"
        );
        header["authorize"] = json!(digest(&header["project"])?);
    }
    let mut input = tempfile::tempfile()?;
    let hashes = packet(&header, &selected["root"], &mut input)?;
    input.rewind()?;
    let sandbox = || -> Result<Value> {
        let config = tempfile::tempdir()?;
        let name = format!("philoop-{}", uuid::Uuid::new_v4().simple());
        let (cmd, cleanup) = commands(&docker()?, config.path(), &name, &limits);
        let data = launch(cmd, cleanup, input, limits.timeout, output_limit(&header))?;
        receive(data, &header, &limits, hashes, destination)
    };
    let mut manifest = sandbox().context(worker::Failure)?;
    manifest["wall_seconds"] = json!(started.elapsed().as_secs_f64());
    Ok(manifest)
}
