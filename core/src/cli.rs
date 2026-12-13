//! Standalone CLI for trusted v1 projects. No Python interpreter or device is required.
use airlathe_core::batch::{self, project};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const USAGE: &str = "airlathe check PROJECT
airlathe plan PROJECT [--start FRAME --stop FRAME] [OPTIONS]
airlathe preview PROJECT --start FRAME --stop FRAME [--wav NEW.wav] [OPTIONS]
airlathe render PROJECT [--wav NEW.wav] [OPTIONS]
airlathe verify MANIFEST
airlathe export MANIFEST NEW.wav [--node NODE]

Options: --store DIR  --target NODE (repeatable)  --base MANIFEST
         --fresh  --retain all|targets|metrics  --pretty
         --timeout SECONDS (render or preview, defaults to 120 with plugins)

Only render trusted projects. Use the Python API for custom processors.";

fn lock(root: &Path, create: bool) -> Result<Option<fs::File>> {
    if create {
        fs::create_dir_all(root)?;
    }
    // Share the lock with older v1 binaries and the Python API.
    let path = root.join(".endpin.lock");
    if !create && !path.try_exists()? {
        return Ok(None);
    }
    ensure!(!path.is_symlink(), "invalid store lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .open(path)?;
    ensure!(file.metadata()?.len() == 0, "invalid store lock");
    file.try_lock_shared()
        .context("Airlathe store busy, retry when jobs finish")?;
    Ok(Some(file))
}

fn job_locks(request: &Value) -> Result<(Option<fs::File>, Option<fs::File>)> {
    let prior = if let Some(base) = request["base"].as_str() {
        lock(
            Path::new(base)
                .parent()
                .and_then(Path::parent)
                .context("invalid baseline path")?,
            false,
        )?
    } else {
        None
    };
    let store = Path::new(request["store"].as_str().context("missing store")?);
    Ok((prior, lock(store, request["action"] == "render")?))
}

fn execute(request: Value) -> Result<Value> {
    batch::run(request, &mut |_| bail!("processor host unavailable"))
}

// A module can write to stdout or exit without unwinding. Only the parent
// publishes a manifest, and only after a successful exit and complete result.
fn worker(dir: &Path) -> Result<()> {
    let request = batch::read_request(&dir.join("request.json"))?;
    ensure!(
        request["job"] == json!(dir)
            && matches!(request["action"].as_str(), Some("preview" | "render")),
        "invalid worker request"
    );
    let result = match job_locks(&request) {
        Ok(_guards) => execute(request),
        Err(error) => Err(error),
    };
    let mut file = fs::File::create_new(dir.join("result.json"))?;
    let response = match result {
        Ok(value) => json!({"result":value}),
        Err(error) => json!({"error":format!("{error:#}")}),
    };
    serde_json::to_writer(&mut file, &response)?;
    Ok(())
}

fn supervised(dir: &Path, request: Value, timeout: Duration) -> Result<Value> {
    serde_json::to_writer(fs::File::create_new(dir.join("request.json"))?, &request)?;
    let start = Instant::now();
    let mut child = Command::new(env::current_exe()?)
        .arg("--batch-worker")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Batch worker exited with {status}");
            break;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            child.wait()?;
            bail!("Batch worker exceeded {} seconds", timeout.as_secs_f64());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut response = batch::read_json(&dir.join("result.json"))
        .context("Batch worker exited without a complete result")?;
    if let Some(error) = response["error"].as_str() {
        bail!("{error}");
    }
    ensure!(response["result"].is_object(), "invalid worker response");
    Ok(response["result"].take())
}

fn command(mut args: impl Iterator<Item = String>, pretty: &mut bool) -> Result<Value> {
    let started = Instant::now();
    let mut action = args.next().context(USAGE)?;
    if action == "--pretty" {
        *pretty = true;
        action = args.next().context(USAGE)?;
    }
    let file = PathBuf::from(args.next().context(USAGE)?);
    if matches!(action.as_str(), "verify" | "export") {
        let path = std::path::absolute(&file)?;
        let _guard = lock(
            path.parent()
                .and_then(Path::parent)
                .context("invalid manifest")?,
            false,
        )?;
        let mut output = None;
        let mut node = None;
        if action == "export" {
            output = Some(PathBuf::from(args.next().context(USAGE)?));
        }
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--pretty" => *pretty = true,
                "--node" if action == "export" && node.is_none() => {
                    node = Some(args.next().context("missing node")?);
                }
                _ => bail!("unsupported argument {flag}"),
            }
        }
        batch::verify(&path, output.as_deref(), node.as_deref())?;
        return Ok(if let Some(wav) = output {
            json!({"wav":wav})
        } else {
            json!({"verified":true})
        });
    }
    ensure!(
        matches!(action.as_str(), "check" | "plan" | "preview" | "render"),
        "{USAGE}"
    );
    let mut request = json!({"action":action, "standalone":true});
    let mut store = PathBuf::from(".airlathe");
    let mut targets = Vec::new();
    let mut wav = None;
    let mut timeout = None;
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("missing value after {arg}"))
        };
        match arg.as_str() {
            "--pretty" => *pretty = true,
            "--store" => store = PathBuf::from(value()?),
            "--target" => targets.push(value()?),
            "--base" => request["base"] = json!(std::path::absolute(value()?)?),
            "--retain" => request["retain"] = json!(value()?),
            "--start" | "--stop" => request[&arg[2..]] = json!(value()?.parse::<usize>()?),
            "--fresh" => request["fresh"] = json!(true),
            "--timeout" if matches!(action.as_str(), "preview" | "render") => {
                let duration = Duration::try_from_secs_f64(value()?.parse()?)?;
                ensure!(!duration.is_zero(), "timeout must be positive");
                timeout = Some(duration);
            }
            "--wav" if action == "render" || action == "preview" => {
                wav = Some(PathBuf::from(value()?))
            }
            _ => bail!("unsupported argument {arg}"),
        }
    }
    if let Some(path) = &wav {
        ensure!(
            request["retain"] != "metrics",
            "--wav requires retained audio"
        );
        ensure!(!path.try_exists()?, "WAV destination already exists");
    }
    let path = std::path::absolute(&file)?;
    let p = batch::read_json(&path)?;
    if targets.is_empty() {
        targets.push(p["output"].as_str().context("missing output")?.to_owned());
    }
    let order = project::validate(&p, &targets)?;
    if action == "check" {
        return Ok(json!({"order":order}));
    }
    if action != "plan" {
        for id in &order {
            if p["nodes"][id]["op"] == "plugin" {
                timeout.get_or_insert(Duration::from_secs(120));
            }
            ensure!(
                p["nodes"][id]["op"] != "python",
                "{id} requires the isolated Python worker. Run python -m airlathe {action}"
            );
        }
    }
    let binary = batch::sha(&env::current_exe()?)?;
    let mut environment = json!({"runtime":binary,"system":env::consts::OS,"machine":env::consts::ARCH,
        "mix":{"backend":"rust","sha256":binary},"core_sha256":binary});
    if order.iter().any(|id| p["nodes"][id]["op"] == "patch") {
        environment["patch_sha256"] = json!(binary);
    }
    if let Some(adapter) = env::var_os("AIRLATHE_VST3_ADAPTER") {
        let path = std::path::absolute(adapter)?;
        environment["vst3_sha256"] = json!(batch::sha(&path)?);
        request["vst3"] = json!(path);
    }
    let store = std::path::absolute(store)?;
    let temp = tempfile::tempdir()?;
    request["environment"] = environment;
    request["job"] = json!(temp.path());
    request["destination"] = json!(temp.path());
    request["root"] = json!(path.parent());
    request["store"] = json!(store);
    request["targets"] = json!(targets);
    request["project"] = p;
    if request["fresh"] == true && action != "plan" {
        request["base"] = Value::Null;
    }
    let _guards = job_locks(&request)?;
    let mut result = if let Some(timeout) = timeout {
        supervised(temp.path(), request, timeout)?
    } else {
        execute(request)?
    };
    if action == "plan" {
        return Ok(result);
    }
    result["wall_seconds"] = json!(started.elapsed().as_secs_f64());
    if action == "render" {
        let runs = store.join("runs");
        fs::create_dir_all(&runs)?;
        let path = runs.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
        let mut tmp = tempfile::Builder::new()
            .prefix(".")
            .suffix(".tmp")
            .tempfile_in(&runs)?;
        tmp.write_all(&serde_json::to_vec(&result)?)?;
        tmp.persist_noclobber(&path)?;
        if let Some(dest) = wav {
            batch::verify(&path, Some(&dest), None)?;
        }
        result["project"] = json!(store
            .join("projects")
            .join(result["snapshot"].as_str().unwrap())
            .join("project.json"));
        result["manifest"] = json!(path);
    } else if let Some(dest) = wav {
        batch::export_preview(&result, &temp.path().join("0.npy"), &dest)?;
    }
    Ok(result)
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() == 2 && args[0] == "--batch-worker" {
        if worker(Path::new(&args[1])).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if args.is_empty() || args[0] == "--help" {
        println!("{USAGE}");
        return;
    }
    let mut pretty = false;
    match command(args.into_iter(), &mut pretty) {
        Ok(v) if pretty => println!("{v:#}"),
        Ok(v) => println!("{v}"),
        Err(e) => {
            eprintln!("{}", json!({"error":"Airlathe","message":format!("{e:#}")}));
            std::process::exit(1);
        }
    }
}
