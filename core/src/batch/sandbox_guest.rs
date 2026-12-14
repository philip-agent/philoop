//! This module's only production entrypoint is the Linux container worker.
//! No packet is consumed until all confinement checks have passed.
use super::*;

pub(super) fn controllers(root: &Path, memory_mb: u64) -> Result<()> {
    let file = |name: &str| fs::read_to_string(root.join(name));
    let number = |name: &str| -> Result<u64> { Ok(file(name)?.trim().parse()?) };
    let max = memory_mb * 1024 * 1024;
    let unified = root.join("cgroup.controllers").is_file();
    let (memory, quota, period, swap_ok) = if unified {
        let cpu = file("cpu.max")?;
        let mut fields = cpu.split_whitespace();
        let quota = fields.next().context("no CPU quota")?.parse::<u64>()?;
        let period = fields.next().context("no CPU period")?.parse::<u64>()?;
        ensure!(fields.next().is_none(), "invalid CPU limit");
        (
            number("memory.max")?,
            quota,
            period,
            number("memory.swap.max")? == 0,
        )
    } else {
        (
            number("memory/memory.limit_in_bytes")?,
            number("cpu/cpu.cfs_quota_us")?,
            number("cpu/cpu.cfs_period_us")?,
            (1..=max).contains(&number("memory/memory.memsw.limit_in_bytes")?),
        )
    };
    let pids = if unified { "pids.max" } else { "pids/pids.max" };
    ensure!(
        swap_ok
            && (1..=max).contains(&memory)
            && (1..=64).contains(&number(pids)?)
            && quota > 0
            && quota <= period.checked_mul(2).context("invalid CPU limit")?,
        "sandbox cgroup limits not enforced"
    );
    Ok(())
}

pub(super) fn restrictions(status: &str) -> Result<()> {
    let fields: BTreeMap<_, _> = status
        .lines()
        .filter_map(|line| line.split_once(':'))
        .collect();
    let field =
        |name: &str| -> Result<&str> { Ok(fields.get(name).context("no sandbox status")?.trim()) };
    ensure!(
        u64::from_str_radix(field("CapEff")?, 16)? == 0
            && field("NoNewPrivs")? == "1"
            && field("Seccomp")? == "2",
        "sandbox process restrictions not enforced"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn preflight(memory_mb: u64) -> Result<()> {
    ensure!(
        (64..=1_048_576).contains(&memory_mb),
        "invalid sandbox budget"
    );
    controllers(Path::new("/sys/fs/cgroup"), memory_mb)?;
    let status = fs::read_to_string("/proc/self/status")?;
    restrictions(&status)?;
    let interfaces = fs::read_dir("/sys/class/net")?
        .map(|e| e.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is NUL-terminated. statvfs initializes the output on
    // success. The UID and GID calls have no pointer arguments.
    let read_only_and_unprivileged = unsafe {
        libc::statvfs(c"/".as_ptr(), stats.as_mut_ptr()) == 0
            && stats.assume_init().f_flag & libc::ST_RDONLY != 0
            && libc::getuid() == 65534
            && libc::geteuid() == 65534
            && libc::getgid() == 65534
            && libc::getegid() == 65534
    };
    ensure!(
        read_only_and_unprivileged && interfaces.len() == 1 && interfaces[0] == "lo",
        "sandbox isolation requirements not met"
    );
    Ok(())
}

fn size(reader: &mut impl Read) -> Result<u64> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from(u32::from_le_bytes(bytes)))
}

fn unpack(mut packet: impl Read, source: &Path) -> Result<Value> {
    let length = size(&mut packet)?;
    ensure!(length <= MAX_JSON, "sandbox request exceeds 16 MiB");
    let mut json = vec![0; length as usize];
    packet.read_exact(&mut json)?;
    let mut header = decode(&json, true)?;
    normalize(&mut header)?;
    ensure!(header.is_object(), "invalid sandbox header");
    header["root"] = json!(source);
    let request = intake::sandbox_request(&header)?;
    ensure!(
        request["files"] == header["files"],
        "invalid sandbox dependencies"
    );
    let mut remaining = intake::MAX_INPUT;
    fs::create_dir(source)?;
    // Only join paths returned by the validated project, never names copied
    // directly from an incoming file table.
    for name in list(&request["files"]) {
        let path = source.join(name.as_str().unwrap());
        fs::create_dir_all(path.parent().unwrap())?;
        let count = size(&mut packet)?;
        ensure!(count <= remaining, "sandbox inputs exceed 256 MiB");
        remaining -= count;
        let mut dst = fs::File::create_new(path)?;
        ensure!(
            io::copy(&mut packet.by_ref().take(count), &mut dst)? == count,
            "truncated sandbox input"
        );
    }
    ensure!(packet.read(&mut [0])? == 0, "trailing sandbox input");
    Ok(request)
}

pub(super) fn process(packet: impl Read, mut output: impl Write, job: &Path) -> Result<()> {
    let source = job.join("source");
    let mut header = unpack(packet, &source)?;
    let mut req = json!({"action":"preview","root":source,"store":job.join("store"),
        "targets":header["targets"],"start":header["start"],"stop":header["stop"],
        "fresh":true,"retain":"targets","destination":job});
    req["project"] = header["project"].take();
    // Guest runs are always fresh, with no shared cache or published identity.
    req["job"] = json!(job);
    req["environment"] = json!({"mix":{"backend":"rust"}});
    if worker::needs_python(&req)? {
        serde_json::to_writer(fs::File::create_new(job.join("request.json"))?, &req)?;
        let status = crate::helper("/usr/local/bin/python")
            .args(["-I", "-B", "/opt/airlathe/airlathe/_sandbox_worker.py"])
            .arg(job)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        ensure!(status.success(), "Python processor failed");
    } else {
        super::super::run(req, &mut |_| bail!("unexpected foreign processor"))?;
    }
    // This process is also untrusted by the host. It exports no executable
    // files, manifests, metadata or plugin state.
    let frames = num(&header["stop"]) - num(&header["start"]);
    output.write_all(b"EPS1")?;
    let mut remaining = MAX_AUDIO as u64;
    for i in 0..list(&header["targets"]).len() {
        let path = job.join(format!("{i}.npy"));
        let size = fs::metadata(&path)?
            .len()
            .checked_sub(128)
            .context("short guest signal")?;
        ensure!(size <= remaining, "sandbox output too large");
        remaining -= size;
        let width = (size as usize) / (frames * 4);
        ensure!((1..=256).contains(&width), "invalid output width");
        let signal = store::read_npy(&path, width, frames, [0, frames])?;
        output.write_all(&(width as u16).to_le_bytes())?;
        output.write_all(bytemuck::cast_slice(&signal.data))?;
    }
    output.flush()?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn guest(memory_mb: u64) -> Result<()> {
    preflight(memory_mb)?;
    let job = tempfile::tempdir_in("/tmp")?;
    process(io::stdin().lock(), io::stdout().lock(), job.path())
}
