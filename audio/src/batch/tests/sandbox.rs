//! No daemon, interpreter, network or audio hardware is needed here.
use super::*;

fn limits() -> Limits {
    Limits::from_request(&json!({"image":format!("sha256:{}","3".repeat(64))})).unwrap()
}

fn fixture() -> Result<Value> {
    intake::sandbox_request(&json!({
        "project":{"format":"philoop.graph/1","rate":48000,"frames":16,"output":"mix",
            "metadata":{"private":"text"},"attachments":{"private":"sibling"},
            "nodes":{"src":{"op":"patch","graph":{"nodes":{"x":{"op":"control","value":0.125}},"outputs":["x"]}},
            "mix":{"op":"mix","inputs":{"main":"src"},"params":{"main":0.25}},
            "unused":{"op":"kernel","source":"absent.rs"}}},
        "targets":["mix","src"],"start":3,"stop":11
    }))
}

#[test]
fn native_guest_receives_only_authorized_inputs_and_returns_bounded_signals() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let header = fixture()?;
    let mut wire = Vec::new();
    let hashes = packet(&header, &Value::Null, &mut wire)?;
    assert_eq!(hashes, json!({}));
    let payload = std::str::from_utf8(&wire[4..])?;
    assert!(
        !payload.contains("private") && !payload.contains("sibling") && !payload.contains("unused")
    );
    let mut response = Vec::new();
    container::process(&wire[..], &mut response, tmp.path())?;
    assert!(response.len() as u64 <= output_limit(&header));
    let result = receive(
        &response[..],
        &header,
        &limits(),
        hashes,
        destination.path(),
    )?;
    assert_eq!(result["stats"]["mix"]["frames"], 8);
    assert_eq!(result["execution"], "sandboxed");
    assert_eq!(result["files"], json!({}));
    for (i, value) in [0.03125, 0.125].into_iter().enumerate() {
        let audio = store::read_npy(&destination.path().join(format!("{i}.npy")), 1, 8, [0, 8])?;
        assert_eq!(audio.data, [value; 8]);
    }
    assert!(!tmp.path().join("store").exists());
    Ok(())
}

#[test]
fn dependency_bytes_are_counted_and_hashed_before_guest_execution() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let signal = audio::Signal {
        channels: 1,
        frames: 16,
        data: (0..16).map(|n| n as f32 / 16.).collect(),
    };
    let wav = root.join("src.wav");
    audio::write_wave(&wav, 48000, &signal)?;
    fs::write(root.join("private"), b"unrelated")?;
    let mut req = fixture()?;
    req["project"]["nodes"]["src"] = json!({"op":"sample","files":{"audio":"src.wav"}});
    req["root"] = json!(root);
    let header = intake::sandbox_request(&req)?;
    let mut input = Vec::new();
    let hashes = packet(&header, &req["root"], &mut input)?;
    assert_eq!(hashes, json!({"src.wav":sha(&wav)?}));
    let job = tempfile::tempdir()?;
    let mut response = Vec::new();
    container::process(&input[..], &mut response, job.path())?;
    assert!(!job.path().join("source/private").exists());
    assert_eq!(sha(&job.path().join("source/src.wav"))?, sha(&wav)?);
    let result = tempfile::tempdir()?;
    receive(&response[..], &header, &limits(), hashes, result.path())?;
    let src = store::read_npy(&result.path().join("1.npy"), 1, 8, [0, 8])?;
    assert_eq!(src.data, &signal.data[3..11]);
    let short = tempfile::tempdir()?;
    assert!(container::process(&input[..input.len() - 1], io::sink(), short.path()).is_err());
    let mut incomplete = vec![0u8; input.len() - 1];
    assert!(packet(&header, &req["root"], &mut incomplete.as_mut_slice()).is_err());
    Ok(())
}

#[test]
fn reject_bad_magic_truncation_bad_width_nonfinite_or_trailing_payload() -> Result<()> {
    let mut header = fixture()?;
    header["targets"] = json!(["src"]);
    let mut good = b"EPS1\x01\x00".to_vec();
    good.extend([0u8; 32]);
    let mut extra = good.clone();
    extra.push(1);
    let mut nonfinite = good.clone();
    nonfinite[6..10].copy_from_slice(&f32::NAN.to_le_bytes());
    for data in [
        b"bad!".as_slice(),
        b"EPS1",
        b"EPS1\0\0",
        b"EPS1\x01\x01",
        &good[..37],
        &nonfinite,
        &extra,
    ] {
        let tmp = tempfile::tempdir()?;
        assert!(receive(data, &header, &limits(), json!({}), tmp.path()).is_err());
    }
    Ok(())
}

#[test]
fn invalid_configuration_fails_before_launch() {
    for image in [
        "",
        ".:latest",
        "--privileged",
        &format!("{}\n", limits().image),
        &limits().image.to_uppercase(),
    ] {
        assert!(Limits::from_request(&json!({"image":image})).is_err());
    }
    for (name, value) in [
        ("memory_mb", json!(63)),
        ("memory_mb", json!(1_048_577)),
        ("timeout", json!(false)),
        ("timeout", json!(86401)),
        ("timeout", json!(0)),
    ] {
        assert!(Limits::from_request(&json!({"image":limits().image,(name):value})).is_err());
    }
    let header = fixture().unwrap();
    for (name, value) in [
        ("targets", json!(["mix", "mix"])),
        ("start", json!(12)),
        ("stop", json!(null)),
        ("start", json!(-1)),
    ] {
        let mut bad = header.clone();
        bad[name] = value;
        assert!(intake::sandbox_request(&bad).is_err());
    }
    let mut project = header;
    let path = env::current_dir().unwrap().join("unloaded.clap");
    project["project"]["nodes"]["unused"] =
        json!({"op":"plugin","path":path,"inputs":{"audio":"src"}});
    assert!(intake::sandbox_request(&project)
        .unwrap_err()
        .to_string()
        .contains("plugin"));
}

#[test]
fn docker_receives_local_socket_private_settings_and_no_mounts() {
    let limits = limits();
    let (run, cleanup) = commands(
        Path::new("docker"),
        Path::new("/config"),
        "philoop-test",
        &limits,
    );
    let args: Vec<_> = run.get_args().map(|v| v.to_str().unwrap()).collect();
    for arg in [
        "--network=none",
        "--read-only",
        "--pull=never",
        "--cap-drop=ALL",
        "--user=65534:65534",
        "--pids-limit=64",
        "--memory=2048m",
        "--memory-swap=2048m",
        "--security-opt=no-new-privileges=true",
        "--security-opt=seccomp=builtin",
        "--log-driver=none",
        "--config",
        "--cgroupns=private",
        "--philoop-sandbox-v1",
        "--signal=KILL",
        &limits.image,
    ] {
        assert!(args.contains(&arg), "missing {arg}");
    }
    for arg in [
        "--mount",
        "--volume",
        "-v",
        "--privileged",
        "--device",
        "--env",
    ] {
        assert!(args.iter().all(|v| !v.starts_with(arg)));
    }
    assert!(args.windows(2).any(|w| w[0] == "--host"
        && matches!(
            w[1],
            "npipe:////./pipe/docker_engine" | "unix:///var/run/docker.sock"
        )));
    assert!(run.get_envs().all(|(k, _)| matches!(
        k.to_str().unwrap(),
        "SystemRoot" | "HOME" | "USERPROFILE" | "TMP" | "TEMP" | "TMPDIR"
    )));
    let cleanup: Vec<_> = cleanup.get_args().map(|v| v.to_str().unwrap()).collect();
    assert!(cleanup.ends_with(&["rm", "--force", "philoop-test"]));
}

#[test]
fn cli_overflow_timeout_and_failure_close_without_retry() -> Result<()> {
    let exe = env::current_exe()?;
    let command = |flag: &str| {
        let mut cmd = crate::helper(&exe);
        cmd.arg(flag).stderr(Stdio::null()).stdout(Stdio::null());
        cmd
    };
    let normal = Duration::from_secs(10);
    for (flag, timeout, limit, error) in [
        ("--list", normal, 2, "limit"),
        ("--list", Duration::from_nanos(1), 4096, "timed out"),
        ("--invalid-fixture-option", normal, 4096, "sandbox failed"),
    ] {
        let err = launch(
            command(flag),
            command("--list"),
            tempfile::tempfile()?,
            timeout,
            limit,
        )
        .unwrap_err();
        assert!(err.to_string().contains(error), "{err:#}");
    }
    Ok(())
}

#[test]
fn no_packet_with_short_writes_or_truncated_input() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let header = fixture()?;
    assert!(packet(&header, &Value::Null, &mut &mut [0u8; 8][..]).is_err());
    for v in [b"".as_slice(), b"\x01\0\0\0", b"\xff\xff\xff\xff"] {
        assert!(container::process(v, io::sink(), tmp.path()).is_err());
    }
    Ok(())
}

#[test]
fn cgroups_must_bound_memory_swap_cpu_and_processes() -> Result<()> {
    for unified in [false, true] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let (memory, pids, swap, cpu) = if unified {
            fs::write(root.join("cgroup.controllers"), "")?;
            ("memory.max", "pids.max", "memory.swap.max", "cpu.max")
        } else {
            for dir in ["memory", "pids", "cpu"] {
                fs::create_dir(root.join(dir))?;
            }
            fs::write(root.join("cpu/cpu.cfs_period_us"), "100000")?;
            (
                "memory/memory.limit_in_bytes",
                "pids/pids.max",
                "memory/memory.memsw.limit_in_bytes",
                "cpu/cpu.cfs_quota_us",
            )
        };
        fs::write(root.join(memory), "536870912\n")?;
        fs::write(root.join(swap), if unified { "0" } else { "536870912" })?;
        fs::write(
            root.join(cpu),
            if unified { "200000 100000" } else { "200000" },
        )?;
        assert!(container::controllers(root, 512).is_err());
        fs::write(root.join(pids), "64\n")?;
        container::controllers(root, 512)?;
        for (path, invalid) in [
            (swap, "max"),
            (cpu, if unified { "300000 100000" } else { "-1" }),
            (memory, "max"),
            (memory, "9223372036854771712"),
            (memory, "0"),
            (pids, "65"),
            (pids, "max"),
            (pids, "-1"),
        ] {
            let path = root.join(path);
            let old = fs::read(&path)?;
            fs::write(&path, invalid)?;
            assert!(
                container::controllers(root, 512).is_err(),
                "{}={invalid}",
                path.display()
            );
            fs::write(path, old)?;
        }
    }
    Ok(())
}

#[test]
fn guest_requires_zero_capabilities_no_new_privileges_and_seccomp_filter() -> Result<()> {
    let status = "Name:\tphiloop\nCapEff:\t0000000000000000\nNoNewPrivs:\t1\nSeccomp:\t2\n";
    container::restrictions(status)?;
    for (field, value) in [("CapEff", "80"), ("NoNewPrivs", "0"), ("Seccomp", "1")] {
        let incomplete = status
            .lines()
            .filter(|line| !line.starts_with(field))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(container::restrictions(&incomplete).is_err());
        assert!(container::restrictions(&format!("{incomplete}\n{field}:\t{value}")).is_err());
    }
    Ok(())
}
