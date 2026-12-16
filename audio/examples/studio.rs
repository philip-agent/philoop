//! Run a trusted example score. Each compiled function is bound to the exact
//! source archived beside its score. Edits require rebuilding this producer.
use anyhow::{bail, ensure, Context, Result};
use philoop_engine::batch::{
    self,
    local::{self, Block},
    Signal,
};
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
        .context("studio SCORE.json|glass|trial|live|revisit NEW_DIRECTORY")?;
    let dest = args.next().context("need new output directory")?;
    let out = Path::new(&dest);
    fs::create_dir(out)?;
    if input == "glass" {
        return glass(Path::new("examples/glass"), out);
    }
    if input == "live" {
        return takes::live(
            out,
            args.next().context("need philoop-output path")?.as_ref(),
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

fn glass(scores: &Path, out: &Path) -> Result<()> {
    let mut kick = None;
    for variant in ["project", "sparse", "woven"] {
        let destination = out.join(variant);
        experiment(&scores.join(format!("{variant}.json")), &destination)?;
        let result = batch::read_json(&destination.join("experiment.json"))?;
        let nodes = &result["original"]["nodes"];
        let hash = nodes["kick"]["sha256"].as_str().context("missing kick")?;
        ensure!(
            kick.get_or_insert_with(|| hash.to_owned()) == hash,
            "kick changed in {variant}"
        );
        ensure!(
            nodes[if variant == "project" {
                "print"
            } else {
                "preview"
            }]["stats"]["over"]
                == 0,
            "clipped {variant} mix"
        );
    }
    let diff = batch::media::compare(&out.join("sparse/mix.wav"), &out.join("woven/mix.wav"))?;
    ensure!(
        diff["equal"] == false,
        "sparse and woven mixes are identical"
    );
    let result = json!({"kick_sha256":kick,"sparse_vs_woven":diff});
    fs::write(
        out.join("comparison.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    println!("{result}");
    Ok(())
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
    // Work on a private copy. Only publish an editable checkout after
    // the complete edit, its fresh comparison and WAV export succeed.
    let work = tempfile::tempdir_in(out)?;
    let writable = batch::checkout(&out.join("store"), &run, &work.path().join("candidate"))?;
    let mut revised = p.clone();
    let orchard = name == "print" && p["metadata"]["title"] == "Glass Orchard";
    let mut gain = 0.9;
    if orchard {
        let data = local::audio(m, name, [0, frames])?;
        let fraction = space::bass_fraction(&data, num(&p["rate"]));
        if fraction > 0.45 {
            revised["nodes"]["harmony"]["params"]["bass"] =
                json!(x(&p["nodes"]["harmony"]["params"]["bass"]) * 0.79);
            revised["nodes"]["sum"]["params"]["h"] =
                json!(x(&p["nodes"]["sum"]["params"]["h"]) * 1.18);
        }
        revised["metadata"]["bass_fraction"] = json!(fraction);
        // Measure after rebalancing. Keep the editable print envelope and
        // apply the correction on its own bus so reversing it is trivial.
        let (measured, _) = local::run(
            &json!({"action":"render","project":revised,"root":writable.parent(),
                "store":out.join("store"),"base":m}),
            process,
        )?;
        let peak = x(&measured["nodes"][name]["stats"]["peak"]);
        ensure!(peak > 0., "silent Glass print");
        gain = (860_000. / peak).round() / 1_000_000.;
        revised["metadata"]["print_peak_before_gain"] = json!(peak);
    }
    let mut id = "revision".to_owned();
    let mut number = 1;
    while revised["nodes"].get(&id).is_some() {
        number += 1;
        id = format!("revision-{number}");
    }
    revised["nodes"][&id] = json!({"op":"mix","inputs":{"bus":name},"params":{"bus":gain}});
    revised["output"] = json!(id);
    fs::write(&writable, serde_json::to_vec_pretty(&revised)?)?;
    let mut revision =
        json!({"action":"render","path":writable,"store":out.join("store"),"base":m});
    let (edit, _) = local::run(&revision, process)?;
    if orchard {
        let stats = &edit["nodes"][&id]["stats"];
        let peak = x(&stats["peak"]);
        ensure!(
            stats["over"] == 0 && peak > 0.859 && peak < 0.861,
            "Glass print missed peak target: {peak}"
        );
    }
    revision["fresh"] = json!(true);
    let (replay, _) = local::run(&revision, process)?;
    for (id, node) in edit["nodes"].as_object().unwrap() {
        ensure!(
            node["sha256"] == replay["nodes"][id]["sha256"],
            "revision drift at {id}"
        );
    }
    batch::export(
        Path::new(edit["manifest"].as_str().unwrap()),
        &out.join("revision.wav"),
        None,
        false,
        false,
    )?;
    batch::verify(Path::new(edit["manifest"].as_str().unwrap()), None, None)?;
    let report = json!({"original":run,"warm":warm,"preview":plan,"cold":cold,"revision":edit,"revision_fresh":replay,
        "difference":batch::media::compare(&out.join("mix.wav"),&out.join("revision.wav"))?});
    fs::write(
        out.join("experiment.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    let destination = out.join("revision");
    ensure!(!destination.try_exists()?, "revision already exists");
    fs::rename(work.path().join("candidate"), destination)?;
    println!(
        "{}",
        json!({"manifest":m,"stats":run["nodes"][name]["stats"],"seconds":run["wall_seconds"],"warm":warm["wall_seconds"]})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successive_edits_keep_existing_routes_and_match_fresh_audio() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut path = root.path().join("project.json");
        let mut score: Value = serde_json::from_str(include_str!("pulse/project.json"))?;
        score["nodes"]["revision"] = json!({"op":"mix","inputs":{"other":"voice"}});
        fs::write(&path, serde_json::to_vec(&score)?)?;
        fs::write(
            root.path().join("sound.rs"),
            include_bytes!("pulse/sound.rs"),
        )?;
        for id in ["revision-2", "revision-3"] {
            let out = root.path().join(id);
            experiment(&path, &out)?;
            assert_eq!(batch::read_json(&path)?, score);
            path = out.join("revision/project.json");
            let revised = batch::read_json(&path)?;
            for (name, node) in score["nodes"].as_object().unwrap() {
                assert_eq!(&revised["nodes"][name], node);
            }
            assert_eq!(revised["output"], id);
            assert_eq!(revised["nodes"][id]["inputs"]["bus"], score["output"]);
            let (fresh, _) = local::run(
                &json!({"action":"render","path":path,
                "store":out.join("other"),"fresh":true}),
                process,
            )?;
            let answer = out.join("answer.wav");
            batch::export(
                Path::new(fresh["manifest"].as_str().unwrap()),
                &answer,
                None,
                false,
                false,
            )?;
            assert_eq!(
                batch::media::compare(&out.join("revision.wav"), &answer)?["equal"],
                true
            );
            score = revised;
        }
        let out = root.path().join("interrupted");
        fs::create_dir(&out)?;
        fs::write(out.join("revision.wav"), b"existing")?;
        assert!(experiment(&path, &out).is_err());
        assert!(!out.join("revision").exists());
        assert_eq!(fs::read(out.join("revision.wav"))?, b"existing");
        Ok(())
    }
}
