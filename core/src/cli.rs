//! Command grammar and dispatch for both the native and Python entry points.
use airlathe_core::batch;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

const USAGE: &str = "airlathe describe [--section SECTION] [--pretty]
airlathe processor-inspect SPEC_OR_CHAIN
airlathe processor-build SPEC --authorize SPEC_DIGEST
airlathe processor-render CHAIN --authorize CHAIN_DIGEST --wav NEW.wav
airlathe inspect PROJECT [--target NODE]
airlathe check PROJECT
airlathe plan PROJECT [--start FRAME --stop FRAME] [OPTIONS]
airlathe preview PROJECT --start FRAME --stop FRAME [--wav NEW.wav] [OPTIONS]
airlathe plan PROJECT --window START STOP [--window START STOP]... [OPTIONS]
airlathe preview PROJECT --window START STOP [--window START STOP]... [--wav NEW.wav]... [OPTIONS]
airlathe render PROJECT [--wav NEW.wav] [OPTIONS]
airlathe batch PROJECT... [--jobs N] [OPTIONS]
airlathe sandbox PROJECT [--image sha256:ID] [--target NODE] [--start N --stop N] [--wav FILE]
airlathe analyze WAV
airlathe compare LEFT.wav RIGHT.wav
airlathe scan [DIR...]
airlathe probe MODULE [--index N] [--timeout SECONDS] [--memory-mb N]
airlathe checkout MANIFEST NEW_DIRECTORY
airlathe verify MANIFEST
airlathe export MANIFEST NEW.wav [--node NODE] [--pcm16]
airlathe inventory [--store DIR] [--budget-bytes N]
airlathe collect [--store DIR] [--budget-bytes N] [--retire MANIFEST]... [--apply]
airlathe devices
airlathe perform GRAPH --frames N [--rate HZ] [--output-device ID] [--output-channels N]
airlathe play WAV [--gain X] [--output-device ID] [--output-channels N]
airlathe record TAKE --frames N [--rate HZ] [--channels N] [--input-device ID] [--output-device ID]
airlathe rehearse SOURCE TAKE [--monitor-file FILE] [--paced]

Batch options: --store DIR  --target NODE (repeatable)  --base MANIFEST
               --fresh  --retain all|targets|metrics  --pretty
               --timeout SECONDS  --memory-mb N (render, batch, preview, sandbox)
Preview WAVs:  provide one path per window in request order for the first target
Live options:  --graph FILE (play, record, rehearse)  --tap NAME (repeatable)
Capture:       --backing WAV  --backing-gain X  --monitor-gain X
               --output-channels N  --block N  --slots N
Only render trusted projects. Use python -m airlathe for custom processors.";

fn get<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().with_context(|| format!("missing {k}"))
}

fn direct(request: Value) -> Result<Value> {
    batch::run(request, &mut |_| bail!("processor host unavailable"))
}

// A module can write to stdout or exit without unwinding. Only the parent
// publishes a manifest, and only after a successful exit and complete result.
fn worker(dir: &Path) -> Result<()> {
    ensure!(
        std::io::stdin().read(&mut [0u8])? == 0,
        "unexpected worker input"
    );
    #[cfg(windows)]
    unsafe {
        // Suppress crash dialogs in disposable workers.
        windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(0x8003);
    }
    let request = batch::read_request(&dir.join("request.json"))?;
    ensure!(
        request["job"] == json!(dir)
            && matches!(
                request["action"].as_str(),
                Some("preview" | "render" | "plugin_probe")
            ),
        "invalid worker request"
    );
    if let Some(expected) = request["environment"].get("worker_sha256") {
        ensure!(
            *expected == batch::sha(&env::current_exe()?)?,
            "Batch worker binary changed"
        );
    }
    let result = if request["action"] == "plugin_probe" {
        fs::write(dir.join("stage"), format!("probe {}", request["path"]))?;
        direct(request)
    } else {
        match batch::iteration::locks(&request, request["action"] == "render") {
            Ok(_guards) => direct(request),
            Err(error) => Err(error),
        }
    };
    let mut file = fs::File::create_new(dir.join("result.json"))?;
    let response = match result {
        Ok(value) => json!({"result":value}),
        Err(error) => json!({"error":format!("{error:#}")}),
    };
    serde_json::to_writer(&mut file, &response)?;
    Ok(())
}

fn options(op: &str) -> Result<&'static str> {
    Ok(match op {
        "describe"=>"section",
        "processor-inspect"=>"",
        "processor-build"=>"authorize",
        "processor-render"=>"authorize wav",
        "verify"|"checkout"|"analyze"|"compare"|"scan"|"devices"=>"",
        "check"|"inspect"=>"target",
        "inventory"=>"store budget-bytes",
        "collect"=>"store budget-bytes retire apply",
        "export"=>"node pcm16",
        "probe"=>"index timeout memory-mb",
        "plan"=>"target start stop window base retain store fresh",
        "render"=>"target base retain store fresh wav timeout memory-mb",
        "preview"=>"target start stop window base retain store fresh wav timeout memory-mb",
        "batch"=>"target retain store fresh jobs timeout memory-mb",
        "sandbox"=>"image start stop target wav timeout memory-mb",
        "perform"=>"tap frames rate output-device output-channels",
        "play"=>"graph tap gain output-device output-channels",
        "record"=>"graph tap frames rate channels input-device output-device output-channels backing monitor-gain backing-gain block slots",
        "rehearse"=>"graph tap monitor-file paced output-channels backing monitor-gain backing-gain block slots",
        _=>bail!("unknown command {op}\n{USAGE}")
    })
}

fn parse(
    op: &str,
    args: impl Iterator<Item = String>,
    pretty: &mut bool,
) -> Result<(Value, Vec<String>)> {
    let mut args = args.peekable();
    let leading_pretty = args.peek().is_some_and(|s| s == "--pretty");
    let mut pretty_count = 0;
    let allowed = options(op)?;
    let mut r = json!({});
    let mut paths = vec![];
    while let Some(arg) = args.next() {
        if arg == "--" {
            paths.extend(args);
            break;
        }
        if arg == "--pretty" {
            pretty_count += 1;
            continue;
        }
        let Some(flag) = arg.strip_prefix("--") else {
            ensure!(!arg.starts_with('-'), "unsupported argument {arg}");
            paths.push(arg);
            continue;
        };
        let (key, inline) = flag
            .split_once('=')
            .map_or((flag, None), |(a, b)| (a, Some(b.to_owned())));
        ensure!(
            allowed.split_whitespace().any(|s| s == key),
            "unsupported argument {arg}"
        );
        let name = key.replace('-', "_");
        if matches!(key, "apply" | "fresh" | "paced" | "pcm16") {
            ensure!(inline.is_none(), "unexpected value for {arg}");
            r[&name] = json!(true);
            continue;
        }
        let value = inline
            .or_else(|| args.next())
            .with_context(|| format!("missing value after {arg}"))?;
        match key {
            "wav" if op != "preview" => r["wav"] = json!([value]),
            "retire" | "tap" | "target" | "wav" | "window" => {
                let list = match key {
                    "tap" => "taps",
                    "target" => "targets",
                    "window" => "windows",
                    _ => key,
                };
                let item = if key == "window" {
                    let start = value.parse::<u64>().context("invalid --window start")?;
                    let stop = args
                        .next()
                        .context("missing --window stop")?
                        .parse::<u64>()
                        .context("invalid --window stop")?;
                    json!([start, stop])
                } else {
                    json!(value)
                };
                if r[list].is_null() {
                    r[list] = json!([]);
                }
                r[list].as_array_mut().unwrap().push(item);
            }
            "frames" | "rate" | "channels" | "output-channels" | "slots" | "block"
            | "memory-mb" | "budget-bytes" | "jobs" | "index" | "start" | "stop" => {
                r[&name] = json!(value
                    .parse::<u64>()
                    .with_context(|| format!("invalid {arg}"))?)
            }
            "timeout" | "monitor-gain" | "gain" | "backing-gain" => {
                let number = value.parse::<f64>()?;
                ensure!(number.is_finite(), "invalid {arg}");
                r[&name] = json!(number);
            }
            _ => r[&name] = json!(value),
        }
    }
    let count = match op {
        "devices" | "collect" | "inventory" | "describe" => 0,
        "compare" | "checkout" | "export" | "rehearse" => 2,
        "batch" => paths.len().max(1),
        "scan" => paths.len(),
        _ => 1,
    };
    // The original native grammar took the first argument as a path even
    // when it was named "--pretty". Prefer an explicit path in any position.
    if leading_pretty
        && paths.len() + 1 == count
        && matches!(
            op,
            "render" | "plan" | "preview" | "inspect" | "check" | "verify" | "export" | "checkout"
        )
    {
        paths.insert(0, "--pretty".into());
        pretty_count -= 1;
    }
    *pretty |= pretty_count > 0;
    ensure!(
        paths.len() == count,
        "{op} expects {count} positional arguments\n{USAGE}"
    );
    Ok((r, paths))
}

fn audio_binary() -> Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(format!("airlathe-audio{}", env::consts::EXE_SUFFIX)))
}

fn describe(options: &Value, checkout: bool) -> Result<Value> {
    let mut info: Value = serde_json::from_str(include_str!("../../airlathe/capabilities.json"))?;
    info["schema"] = serde_json::from_str(include_str!("../../airlathe/project.schema.json"))?;
    info["execution"]["core"]["present"] = json!(true);
    info["transport"]["binary_present"] = json!(audio_binary()?.is_file());
    info["transport"]["mixer"] = json!("rust");
    info["plugins"]["vst3_build_present"] =
        json!(env::var_os("AIRLATHE_VST3_ADAPTER").is_some_and(|p| Path::new(&p).is_file()));
    info["example"] = json!({"version":1,"rate":48000,"frames":48000,"output":"osc",
        "nodes":{"osc":{"op":"patch","graph":info["live"]["example"]}}});
    info["example_files"] = json!({});
    info["usage"] = json!(USAGE);
    let tools = airlathe_core::processor::Toolchain::discover();
    info["processors"] = json!({
        "abi":1,"languages":["c","cpp","rust","faust","cmajor","python"],
        "tools":tools,
        "archive_playback":true,
        "python":{"profile":"typed scalar floats, independent stereo effect state",
                  "compiler_found":tools.python_compiler.as_ref().is_some_and(|p|p.is_absolute() && p.is_file()),
                  "interpreter_required":false},
        "execution":"isolated wasm32; explicit trusted builds only",
        "chain":"one stereo instrument then up to 15 effects; independent of Batch v1",
        "controls":32,"latency":0,"events_per_frame":64,"memory_bytes":131072,
        "example":serde_json::from_str::<Value>(include_str!("../examples/processors/reed.json"))?
    });
    let section = options["section"].as_str();
    if checkout {
        let mode = env::var("AIRLATHE_MIX").unwrap_or_else(|_| "auto".into());
        info["transport"]["mixer"] = match mode.as_str() {
            "auto" | "rust" => json!("rust"),
            "numpy" => json!("numpy"),
            _ => Value::Null,
        };
        // Only installed Python callables need introspection. A native checkout
        // still has a complete native catalog when there is no interpreter.
        if matches!(section, None | Some("api")) {
            match checkout_python(&["describe", "--section", "api"]) {
                Ok(api) => info["api"] = api,
                Err(e)
                    if section.is_none()
                        && e.downcast_ref::<std::io::Error>()
                            .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
    }
    if let Some(section) = section {
        ensure!(info.get(section).is_some(),"unknown section {section}. Python callable signatures are available through python -m airlathe describe --section api");
        return Ok(info[section].take());
    }
    Ok(info)
}

fn live_request(op: &str, mut r: Value, paths: &[String], host: &Value) -> Result<Value> {
    r["mode"] = json!(op);
    r["wait"] = json!(true);
    r["binary"] = json!(audio_binary()?);
    for key in ["env", "python"] {
        if let Some(value) = host.get(key) {
            r[key] = value.clone();
        }
    }
    if let Some(script) = host["script"].as_str() {
        r["script"] = json!(Path::new(script).with_file_name("_monitor.py"));
    }
    match op {
        "perform" => r["graph"] = json!(paths[0]),
        "play" => r["wav"] = json!(paths[0]),
        "record" => r["take"] = json!(paths[0]),
        "rehearse" => {
            r["source"] = json!(paths[0]);
            r["take"] = json!(paths[1]);
        }
        _ => (),
    }
    if matches!(op, "record" | "perform") {
        ensure!(
            r["frames"].as_u64().is_some_and(|f| f > 0),
            "--frames must be positive"
        );
    }
    if let Some(graph) = r["graph"].as_str() {
        let graph = batch::read_json(Path::new(graph))?;
        ensure!(graph.is_object(), "expected a Live graph JSON object");
        r["graph"] = graph;
    }
    Ok(r)
}

fn configure(r: &mut Value, host: &Value, probe: bool) -> Result<()> {
    if host.is_null() {
        let binary = env::current_exe()?;
        let hash = batch::sha(&binary)?;
        r["standalone"] = json!(true);
        r["_host"] = json!({"binary":binary,"patch_binary":binary});
        r["environment"] = json!({"runtime":hash,"system":env::consts::OS,"machine":env::consts::ARCH,
            "mix":{"backend":"rust","sha256":hash},"core_sha256":hash,"worker_sha256":hash});
        if let Some(adapter) = env::var_os("AIRLATHE_VST3_ADAPTER") {
            let path = std::path::absolute(adapter)?;
            r["environment"]["vst3_sha256"] = json!(batch::sha(&path)?);
            r["_host"]["vst3"] = json!(path);
        }
    } else {
        r["_host"] = host["_host"].clone();
        r["environment"] = host["environment"].clone();
    }
    if probe {
        r["_host"]["timeout"] = json!(15);
        if host.is_null() {
            r["_host"]["memory_mb"] = json!(1024);
        }
        if r["index"].is_null() {
            r["index"] = json!(0);
        }
    }
    for opt in ["timeout", "memory_mb"] {
        if let Some(value) = r.as_object_mut().unwrap().remove(opt) {
            r["_host"][opt] = value;
        }
    }
    Ok(())
}

fn checkout_python(args: &[&str]) -> Result<Value> {
    let python = env::var_os("AIRLATHE_PYTHON").context("missing checkout Python host")?;
    let output = airlathe_core::helper(python)
        .args(["-m", "airlathe"])
        .args(args)
        .output()
        .context("this request requires Python")?;
    ensure!(
        output.status.success(),
        "Python host failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

// The checkout launcher knows how to find Python, but a native graph can
// run without it. Decide before scheduling any jobs, including a mixed batch.
// Inspection and sandbox requests never enter this trusted selection path.
fn checkout_host(r: &Value, paths: &[String]) -> Result<Value> {
    let mode = env::var("AIRLATHE_MIX").unwrap_or_else(|_| "auto".into());
    ensure!(
        matches!(mode.as_str(), "auto" | "numpy" | "rust"),
        "AIRLATHE_MIX must be auto, numpy or rust"
    );
    for path in paths {
        let p = batch::read_json(Path::new(path))?;
        let job =
            json!({"project":p,"targets":r["targets"],"environment":{"mix":{"backend":mode}}});
        if batch::worker::needs_python(&job)? {
            return checkout_python(&["--host-info"]);
        }
    }
    Ok(Value::Null)
}

// Resolve directory aliases before running any trusted code. A Python host
// may create missing output directories, so allow the new suffix to be absent.
fn wav_key(dest: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(dest)?;
    let parent = path.parent().context("missing WAV parent")?;
    let existing = parent
        .ancestors()
        .find(|p| p.exists())
        .context("missing WAV root")?;
    let mut key = existing.canonicalize()?;
    for part in parent.strip_prefix(existing)?.components() {
        if part == std::path::Component::ParentDir {
            key.pop();
        } else {
            key.push(part);
        }
    }
    key.push(path.file_name().context("missing WAV filename")?);
    #[cfg(windows)]
    let key = PathBuf::from(key.to_string_lossy().to_lowercase());
    Ok(key)
}

fn command(
    mut args: impl Iterator<Item = String>,
    pretty: &mut bool,
    host: Value,
) -> Result<Value> {
    let mut op = args.next().context(USAGE)?;
    if op == "--pretty" {
        *pretty = true;
        op = args.next().context(USAGE)?;
    }
    let op = op.as_str();
    let (mut r, paths) = parse(op, args, pretty)?;
    let replace = !host.is_null();
    let checkout = host["checkout"] == true;
    let host = if checkout {
        if matches!(op, "render" | "plan" | "preview" | "batch") {
            if op != "plan" {
                let opts = r.as_object_mut().unwrap();
                opts.entry("timeout").or_insert(json!(120));
                opts.entry("memory_mb").or_insert(json!(2048));
            }
            checkout_host(&r, &paths)?
        } else {
            Value::Null
        }
    } else {
        host
    };
    let wavs: Vec<PathBuf> = r
        .as_object_mut()
        .unwrap()
        .remove("wav")
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    if !wavs.is_empty() {
        ensure!(r["retain"] != "metrics", "--wav requires retained audio");
        ensure!(
            wavs.len() == r["windows"].as_array().map_or(1, Vec::len),
            "provide one --wav per window"
        );
        let mut seen = BTreeSet::new();
        for dest in &wavs {
            ensure!(
                replace || !dest.try_exists()?,
                "WAV destination already exists"
            );
            if wavs.len() > 1 {
                ensure!(
                    seen.insert(wav_key(dest)?),
                    "use a different --wav path for each window"
                );
            }
        }
    }
    match op {
        "describe" => describe(&r, checkout),
        "processor-inspect" | "processor-build" | "processor-render" => {
            use airlathe_core::processor::{Chain, Spec, Toolchain};
            let mut bytes = Vec::new();
            fs::File::open(&paths[0])?
                .take(16_777_217)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 16_777_216, "processor JSON exceeds 16 MiB");
            let bytes = bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes);
            if op == "processor-render"
                || (op == "processor-inspect"
                    && serde_json::from_slice::<Value>(bytes)?
                        .get("chain")
                        .is_some())
            {
                let chain: Chain = serde_json::from_slice(bytes)?;
                let digest = chain.inspect()?;
                if op == "processor-render" {
                    let path = wavs.first().context("missing --wav")?;
                    chain.export(get(&r, "authorize")?, path)?;
                    return Ok(
                        json!({"digest":digest,"frames":chain.frames,"rate":chain.rate,"wav":path}),
                    );
                }
                Ok(json!({"digest":digest,"document":chain}))
            } else {
                let spec: Spec = serde_json::from_slice(bytes)?;
                spec.validate()?;
                if op == "processor-build" {
                    let p = Toolchain::discover().compile(&spec, get(&r, "authorize")?)?;
                    return Ok(json!({"spec":spec,"artifact":p.archive()?,"events":[]}));
                }
                Ok(json!({"digest":spec.digest(),"document":spec}))
            }
        }
        "devices" | "record" | "play" | "perform" | "rehearse" => {
            batch::session::run_cli(&live_request(op, r, &paths, &host["_host"])?)
        }
        "inventory" | "collect" => {
            r["action"] = json!(op);
            if r["store"].is_null() {
                r["store"] = json!(".airlathe");
            }
            if r["retire"].is_null() {
                r["retire"] = json!([]);
            }
            batch::collection::run(&r)
        }
        "analyze" => batch::media::analyze(Path::new(&paths[0])),
        "compare" => batch::media::compare(Path::new(&paths[0]), Path::new(&paths[1])),
        "scan" => direct(json!({"action":"scan","directories":paths})),
        "probe" => {
            configure(&mut r, &host, true)?;
            r["path"] = json!(paths[0]);
            batch::jobs::probe(r)
        }
        "inspect" => direct(
            json!({"action":"declarations","project":batch::intake::read_project(Path::new(&paths[0]))?,"targets":r["targets"]}),
        ),
        "check" => Ok(
            json!({"order":direct(json!({"action":"validate","project":batch::read_json(Path::new(&paths[0]))?,"targets":r["targets"]}))?}),
        ),
        "verify" | "export" | "checkout" => {
            let path = std::path::absolute(&paths[0])?;
            let store = path
                .parent()
                .and_then(Path::parent)
                .context("invalid manifest")?;
            let _guard = batch::collection::lock(store, false, false)?;
            match op {
                "checkout" => Ok(
                    json!({"project":batch::checkout(store,&batch::read_json(&path)?,Path::new(&paths[1]))?}),
                ),
                "export" => {
                    batch::export(
                        &path,
                        Path::new(&paths[1]),
                        r["node"].as_str(),
                        r["pcm16"] == true,
                        replace,
                    )?;
                    Ok(json!({"wav":paths[1]}))
                }
                _ => {
                    batch::verify(&path, None, None)?;
                    Ok(json!({"verified":true}))
                }
            }
        }
        "batch" => {
            configure(&mut r, &host, false)?;
            let jobs = r["jobs"].as_u64().unwrap_or(2).try_into()?;
            let inputs = paths.into_iter().map(|path| json!({"path":path})).collect();
            Ok(Value::Array(batch::jobs::batch(r, inputs, jobs)?))
        }
        "render" | "plan" | "preview" | "sandbox" => {
            if op == "sandbox" {
                r["project"] = json!(paths[0]);
            } else {
                configure(&mut r, &host, false)?;
                r["path"] = json!(paths[0]);
            }
            r["action"] = json!(format!("host_{op}"));
            if op == "render" {
                let result = batch::jobs::render(&r)?;
                if let Some(dest) = wavs.first() {
                    let path = Path::new(get(&result, "manifest")?);
                    let _guard = batch::collection::lock(
                        path.parent()
                            .and_then(Path::parent)
                            .context("invalid manifest")?,
                        false,
                        false,
                    )?;
                    batch::export(path, dest, None, false, replace)?;
                }
                Ok(result)
            } else {
                let mut result = batch::iteration::dispatch(&r, &mut |clip| {
                    if !wavs.is_empty() && clip["index"] == 0 {
                        batch::export_clips(clip, &wavs, replace)?;
                    }
                    Ok(())
                })?;
                if op == "plan" {
                    Ok(result)
                } else {
                    Ok(result["manifest"].take())
                }
            }
        }
        _ => bail!("{USAGE}"),
    }
}

fn entry() -> Result<()> {
    let mut args: Vec<_> = env::args().skip(1).collect();
    if args.len() == 2 {
        match args[0].as_str() {
            "--batch-worker" => return worker(Path::new(&args[1])),
            "--sandbox-worker" => return batch::sandbox::guest(args[1].parse()?),
            _ => (),
        }
    }
    // A Python installation supplies interpreter paths and cache identity on a
    // private pipe. Only the explicit entry point reads this configuration.
    let host = if args.first().is_some_and(|s| s == "--python-host") {
        args.remove(0);
        serde_json::from_reader(std::io::stdin().lock())?
    } else if args.first().is_some_and(|s| s == "--from-checkout") {
        args.remove(0);
        json!({"checkout":true})
    } else {
        Value::Null
    };
    if args.is_empty()
        || args.first().is_some_and(|s| s == "--help" || s == "-h")
        || (args.len() == 2 && matches!(args[1].as_str(), "--help" | "-h"))
    {
        println!("{USAGE}");
        return Ok(());
    }
    let mut pretty = false;
    let result = command(args.into_iter(), &mut pretty, host)?;
    if pretty {
        println!("{result:#}");
    } else {
        println!("{result}");
    }
    Ok(())
}

fn main() {
    if let Err(e) = entry() {
        let kind = if e.is::<batch::worker::Failure>() {
            "WorkerError"
        } else {
            "Airlathe"
        };
        eprintln!("{}", json!({"error":kind,"message":format!("{e:#}")}));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatting_flag_can_precede_other_options_and_the_project_path() -> Result<()> {
        for op in ["plan", "preview"] {
            let mut pretty = false;
            let args = ["--pretty", "--start", "10", "--stop", "20", "score.json"];
            let (options, paths) = parse(op, args.into_iter().map(str::to_owned), &mut pretty)?;
            assert!(pretty);
            assert_eq!(paths, ["score.json"]);
            assert_eq!(options, json!({"start":10,"stop":20}));
        }
        let mut pretty = false;
        let args = ["--pretty", "--target", "--pretty", "--pretty"];
        let (options, paths) = parse("render", args.into_iter().map(str::to_owned), &mut pretty)?;
        assert!(pretty);
        assert_eq!(paths, ["--pretty"]);
        assert_eq!(options["targets"], json!(["--pretty"]));
        Ok(())
    }

    #[test]
    fn live_cli_routes_graph_and_repeated_taps_without_starting_devices() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let g = temp.path().join("g.json");
        let graph = json!({"nodes":{"amp":{"op":"control","value":0.5}},"outputs":["amp"]});
        fs::write(&g, serde_json::to_vec(&graph)?)?;
        for (op, line) in [
            ("perform", "G --frames 12"),
            ("record", "take.wav --frames 4 --graph G"),
            ("play", "in.wav --graph G"),
            (
                "rehearse",
                "in.wav take.wav --monitor-file mix.wav --graph G",
            ),
        ] {
            let args = line
                .split_whitespace()
                .chain(["--tap", "amp", "--tap", "second"])
                .map(|s| {
                    if s == "G" {
                        g.to_string_lossy().into_owned()
                    } else {
                        s.to_owned()
                    }
                });
            let (body, paths) = parse(op, args, &mut false)?;
            let r = live_request(op, body, &paths, &Value::Null)?;
            assert_eq!(r["graph"], graph);
            assert_eq!(r["taps"], json!(["amp", "second"]));
            assert_eq!(r["mode"], op);
        }
        fs::write(&g, "null")?;
        assert!(live_request("play", json!({"graph":g}), &["x.wav".into()], &Value::Null).is_err());
        Ok(())
    }
}
