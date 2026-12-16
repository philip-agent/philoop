use anyhow::{bail, ensure, Context, Result};
use philoop_engine::batch;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

const USAGE: &str = "philoop-render describe [--section SECTION] [--pretty]
philoop-render processor-inspect SPEC_OR_CHAIN
philoop-render processor-build SPEC --authorize SPEC_DIGEST
philoop-render processor-render CHAIN --authorize CHAIN_DIGEST --wav NEW.wav
philoop-render inspect PROJECT [--target NODE]
philoop-render check PROJECT
philoop-render plan PROJECT [--start FRAME --stop FRAME] [OPTIONS]
philoop-render preview PROJECT --start FRAME --stop FRAME [--wav NEW.wav] [OPTIONS]
philoop-render plan PROJECT --window START STOP [--window START STOP]... [OPTIONS]
philoop-render preview PROJECT --window START STOP [--window START STOP]... [--wav NEW.wav]... [OPTIONS]
philoop-render render PROJECT [--wav NEW.wav] [OPTIONS]
philoop-render batch PROJECT... [--authorize PROJECT_DIGEST]... [--jobs N] [OPTIONS]
philoop-render sandbox PROJECT [--authorize PROJECT_DIGEST] [--image sha256:ID] [--target NODE] [--start N --stop N] [--wav FILE]
philoop-render analyze WAV
philoop-render compare LEFT.wav RIGHT.wav
philoop-render scan [DIR...]
philoop-render probe MODULE [--index N] [--timeout SECONDS] [--memory-mb N]
philoop-render checkout MANIFEST NEW_DIRECTORY
philoop-render verify MANIFEST
philoop-render export MANIFEST NEW.wav [--node NODE] [--pcm16]
philoop-render inventory [--store DIR] [--budget-bytes N]
philoop-render collect [--store DIR] [--budget-bytes N] [--retire MANIFEST]... [--apply]
philoop-render devices
philoop-render perform GRAPH --frames N [--rate HZ] [--output-device ID] [--output-channels N]
philoop-render play WAV [--gain X] [--output-device ID] [--output-channels N]
philoop-render record TAKE --frames N [--rate HZ] [--channels N] [--input-device ID] [--output-device ID]
philoop-render rehearse SOURCE TAKE [--monitor-file FILE] [--paced]

Batch options: --store DIR  --target NODE (repeatable)  --base MANIFEST
               --fresh  --retain all|targets|metrics  --pretty
               --timeout SECONDS  --memory-mb N (render, batch, preview, sandbox)
Preview WAVs:  provide one path per window in request order for the first target
Live options:  --graph FILE (play, record, rehearse)  --tap NAME (repeatable)
Capture:       --backing WAV  --backing-gain X  --monitor-gain X
               --output-channels N  --block N  --slots N
Only render trusted projects. Archived Batch stages require --authorize PROJECT_DIGEST.
philoop-render request FILE [--authorize REQUEST_DIGEST]  (see describe --section api)
philoop-render digest FILE";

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
                Some("preview" | "render" | "plugin_probe" | "plugin_insert")
            ),
        "invalid worker request"
    );
    if let Some(expected) = request["environment"].get("worker_sha256") {
        ensure!(
            *expected == batch::sha(&env::current_exe()?)?,
            "Batch worker binary changed"
        );
    }
    let result = if request["action"] == "plugin_insert" {
        direct(request)
    } else if request["action"] == "plugin_probe" {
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
        "request"=>"authorize",
        "digest"|"processor-inspect"=>"",
        "processor-build"=>"authorize",
        "processor-render"=>"authorize wav",
        "verify"|"checkout"|"analyze"|"compare"|"scan"|"devices"=>"",
        "check"|"inspect"=>"target",
        "inventory"=>"store budget-bytes",
        "collect"=>"store budget-bytes retire apply",
        "export"=>"node pcm16",
        "probe"=>"index timeout memory-mb",
        "plan"=>"target start stop window base retain store fresh",
        "render"=>"authorize target base retain store fresh wav timeout memory-mb",
        "preview"=>"authorize target start stop window base retain store fresh wav timeout memory-mb",
        "batch"=>"authorize target retain store fresh jobs timeout memory-mb",
        "sandbox"=>"authorize image start stop target wav timeout memory-mb",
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
            "authorize" if op != "batch" => r["authorize"] = json!(value),
            "retire" | "tap" | "target" | "wav" | "window" | "authorize" => {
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
    Ok(env::current_exe()?.with_file_name(format!("philoop-output{}", env::consts::EXE_SUFFIX)))
}

fn describe(options: &Value) -> Result<Value> {
    let mut info: Value = serde_json::from_str(include_str!("../../schema/capabilities.json"))?;
    info["schema"] = serde_json::from_str(include_str!("../../schema/project.schema.json"))?;
    info["execution"]["core"]["present"] = json!(true);
    info["transport"]["binary_present"] = json!(audio_binary()?.is_file());
    info["transport"]["device_support"] = json!(cfg!(feature = "devices"));
    if !cfg!(feature = "devices") {
        info["transport"]["commands"] = json!(["rehearse"]);
        info["transport"]["device_access"] = json!("Built without audio device support");
        info["transport"]["build"] =
            json!("cargo build -p philoop-engine --release --locked --no-default-features --target-dir target/file-only");
        info["transport"]["build_working_directory"] =
            json!("Philoop workspace root (parent of audio/)");
        info["transport"]["timing"] = json!("rehearse follows the source WAV, optionally paced");
        info["transport"]["route"] = json!("1 to 65536 backing frame pairs for rehearse");
        info["live"]["hardware"] = json!("File rehearsal only");
    }
    info["transport"]["mixer"] = json!("rust");
    info["plugins"]["vst3_build_present"] =
        json!(env::var_os("PHILOOP_VST3_ADAPTER").is_some_and(|p| Path::new(&p).is_file()));
    info["example"] = json!({"format":"philoop.graph/1","rate":48000,"frames":48000,"output":"osc",
        "nodes":{"osc":{"op":"patch","graph":info["live"]["example"]}}});
    info["example_files"] = json!({});
    info["usage"] = json!(USAGE);
    let tools = philoop_engine::processor::Toolchain::discover();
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
    if let Some(section) = section {
        ensure!(info.get(section).is_some(), "unknown section {section}");
        return Ok(info[section].take());
    }
    Ok(info)
}

fn live_request(op: &str, mut r: Value, paths: &[String]) -> Result<Value> {
    r["mode"] = json!(op);
    r["wait"] = json!(true);
    r["binary"] = json!(audio_binary()?);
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

fn configure(r: &mut Value, probe: bool) -> Result<()> {
    batch::jobs::configure(r, &env::current_exe()?, probe)
}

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

fn command(mut args: impl Iterator<Item = String>, pretty: &mut bool) -> Result<Value> {
    let mut op = args.next().context(USAGE)?;
    if op == "--pretty" {
        *pretty = true;
        op = args.next().context(USAGE)?;
    }
    let op = op.as_str();
    let (mut r, paths) = parse(op, args, pretty)?;
    let replace = false;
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
        "describe" => describe(&r),
        "digest" => Ok(json!({"digest":batch::digest(&batch::read_json(Path::new(&paths[0]))?)?})),
        "request" => {
            let mut q = batch::read_json(Path::new(&paths[0]))?;
            match get(&q, "action")? {
                "session" => {
                    ensure!(
                        r["authorize"] == batch::digest(&q)?,
                        "session request not authorized"
                    );
                    ensure!(
                        q["wait"] != false && q.get("control").is_none(),
                        "use Rust session API for asynchronous control"
                    );
                    let chain = if q["effects"].is_object() {
                        &q["effects"]["chain"]
                    } else {
                        &q["effects"]
                    };
                    if chain.is_array() {
                        q["authorize"] = json!(batch::digest(chain)?);
                    }
                    q["binary"] = json!(audio_binary()?);
                    batch::session::run_cli(&q)
                }
                "media"
                | "backing_slices"
                | "performance_project"
                | "monitor_project"
                | "network_plan"
                | "validate"
                | "declarations"
                | "load_project"
                | "project_files"
                | "project_dependencies"
                | "open_run" => direct(q),
                _ => bail!("unsupported action, see describe --section api"),
            }
        }
        "processor-inspect" | "processor-build" | "processor-render" => {
            use philoop_engine::processor::{Chain, Spec, Toolchain};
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
            batch::session::run_cli(&live_request(op, r, &paths)?)
        }
        "inventory" | "collect" => {
            r["action"] = json!(op);
            if r["store"].is_null() {
                r["store"] = json!(".philoop");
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
            configure(&mut r, true)?;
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
            configure(&mut r, false)?;
            let jobs = r["jobs"].as_u64().unwrap_or(2).try_into()?;
            let inputs = paths.into_iter().map(|path| json!({"path":path})).collect();
            Ok(Value::Array(batch::jobs::batch(r, inputs, jobs)?))
        }
        "render" | "plan" | "preview" | "sandbox" => {
            if op == "sandbox" {
                r["project"] = json!(paths[0]);
            } else {
                configure(&mut r, false)?;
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
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() == 2 {
        match args[0].as_str() {
            "--philoop-render-worker-v1" => return worker(Path::new(&args[1])),
            "--philoop-sandbox-v1" => return batch::sandbox::guest(args[1].parse()?),
            _ => (),
        }
    }
    if args.is_empty()
        || args.first().is_some_and(|s| s == "--help" || s == "-h")
        || (args.len() == 2 && matches!(args[1].as_str(), "--help" | "-h"))
    {
        println!("{USAGE}");
        return Ok(());
    }
    let mut pretty = false;
    let result = command(args.into_iter(), &mut pretty)?;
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
            "Philoop"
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
            let r = live_request(op, body, &paths)?;
            assert_eq!(r["graph"], graph);
            assert_eq!(r["taps"], json!(["amp", "second"]));
            assert_eq!(r["mode"], op);
        }
        fs::write(&g, "null")?;
        assert!(live_request("play", json!({"graph":g}), &["x.wav".into()]).is_err());
        Ok(())
    }
}
