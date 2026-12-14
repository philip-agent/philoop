//! Run a trusted example score. Each compiled function is bound to the exact
//! source archived beside its score. Edits require rebuilding this producer.
use airlathe_core::batch::{
    self,
    local::{self, Block},
    Signal,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{f64::consts::TAU, fs, path::Path};
#[path = "glass/instruments.rs"]
mod instruments;
#[path = "pulse/sound.rs"]
mod pulse;
#[path = "glass/space.rs"]
mod space;
#[path = "trial/voices.rs"]
mod voices;

fn num(v: &Value) -> usize {
    v.as_u64().unwrap() as usize
}
fn x(v: &Value) -> f64 {
    v.as_f64().unwrap()
}
fn freq(key: f64) -> f64 {
    440. * 2f64.powf((key - 69.) / 12.)
}
#[path = "takes.rs"]
mod takes;
fn process(c: Block<'_>) -> Result<Signal> {
    let source = c.node["source"].as_str().unwrap();
    let compiled = match source {
        "takes.rs" => include_bytes!("takes.rs").as_slice(),
        "sound.rs" => include_bytes!("pulse/sound.rs").as_slice(),
        "instruments.rs" => include_bytes!("glass/instruments.rs").as_slice(),
        "space.rs" => include_bytes!("glass/space.rs").as_slice(),
        "voices.rs" => include_bytes!("trial/voices.rs").as_slice(),
        _ => bail!("unknown kernel {source}"),
    };
    ensure!(
        fs::read(c.root.join(source))? == compiled,
        "rebuild studio for changed {source}"
    );
    match source {
        "takes.rs" => takes::answer(c),
        "sound.rs" => pulse::render(c),
        "instruments.rs" => instruments::render(c),
        "space.rs" => space::render(c),
        _ => voices::render(c),
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let input = args
        .next()
        .context("studio SCORE.json|trial NEW_DIRECTORY")?;
    let dest = args.next().context("need new output directory")?;
    let out = Path::new(&dest);
    fs::create_dir(out)?;
    if input == "live" {
        return takes::live(
            out,
            args.next().context("need airlathe-audio path")?.as_ref(),
            args.next()
                .map(|v| v.to_string_lossy().parse())
                .transpose()?
                .unwrap_or(12),
        );
    }
    if input == "revisit" {
        takes::revisit(
            out,
            args.next().context("need WAV")?.as_ref(),
            args.next().context("need MIDI")?.as_ref(),
        )?;
        return experiment(&out.join("score.json"), out);
    }
    if input == "trial" {
        voices::prepare(out)?;
        for variant in ["straight", "swing"] {
            experiment(&out.join(format!("{variant}.json")), &out.join(variant))?;
        }
        println!(
            "{}",
            batch::media::compare(&out.join("straight/mix.wav"), &out.join("swing/mix.wav"))?
        );
        return Ok(());
    }
    experiment(Path::new(&input), out)
}
fn experiment(path: &Path, out: &Path) -> Result<()> {
    fs::create_dir_all(out)?;
    let p = batch::read_json(path)?;
    let frames = num(&p["frames"]);
    let mut request = json!({"action":"render","path":path,"store":out.join("store")});
    let (run, _) = local::run(&request, process)?;
    let m = Path::new(run["manifest"].as_str().unwrap());
    batch::verify(m, None, None)?;
    batch::export(m, &out.join("mix.wav"), None, false, false)?;
    let (warm, _) = local::run(&request, process)?;
    let name = p["output"].as_str().unwrap();
    ensure!(warm["nodes"][name]["cached"] == true, "cache missed");
    let start = frames / 3;
    let stop = (start + 12000).min(frames);
    let reference = local::audio(m, name, [start, stop])?;
    let mut preview = request.clone();
    preview["action"] = json!("preview");
    preview["fresh"] = json!(true);
    preview["start"] = json!(start);
    preview["stop"] = json!(stop);
    let (plan, clip) = local::run(&preview, process)?;
    ensure!(clip[name].data == reference.data, "preview drift");
    request["fresh"] = json!(true);
    let (cold, _) = local::run(&request, process)?;
    for (id, node) in run["nodes"].as_object().unwrap() {
        ensure!(
            node["sha256"] == cold["nodes"][id]["sha256"],
            "fresh render differs at {id}"
        );
    }
    let writable = batch::checkout(&out.join("store"), &run, &out.join("revision"))?;
    let mut revised = p.clone();
    if name == "print" {
        let data = local::audio(m, name, [0, frames])?;
        let fraction = space::bass_fraction(&data, num(&p["rate"]));
        if fraction > 0.45 {
            revised["nodes"]["harmony"]["params"]["bass"] =
                json!(x(&p["nodes"]["harmony"]["params"]["bass"]) * 0.79);
            revised["nodes"]["sum"]["params"]["h"] =
                json!(x(&p["nodes"]["sum"]["params"]["h"]) * 1.18);
        }
        revised["metadata"]["bass_fraction"] = json!(fraction);
    }
    revised["nodes"]["revision"] = json!({"op":"mix","inputs":{"bus":name},"params":{"bus":0.9}});
    revised["output"] = json!("revision");
    fs::write(&writable, serde_json::to_vec_pretty(&revised)?)?;
    let (edit, _) = local::run(
        &json!({"action":"render","path":writable,"store":out.join("store"),"base":m}),
        process,
    )?;
    batch::export(
        Path::new(edit["manifest"].as_str().unwrap()),
        &out.join("revision.wav"),
        None,
        false,
        false,
    )?;
    let report = json!({"original":run,"warm":warm,"preview":plan,"cold":cold,"revision":edit,
        "difference":batch::media::compare(&out.join("mix.wav"),&out.join("revision.wav"))?});
    fs::write(
        out.join("experiment.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!(
        "{}",
        json!({"manifest":m,"stats":run["nodes"][name]["stats"],"seconds":run["wall_seconds"],"warm":warm["wall_seconds"]})
    );
    Ok(())
}
