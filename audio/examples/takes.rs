//! File-only overdub, replay and MIDI grain experiments.
use super::*;
use std::time::Instant;
pub fn live(out: &Path, audio: &Path, seconds: usize) -> Result<()> {
    ensure!((2..=600).contains(&seconds), "expected 2 to 600 seconds");
    let frames = 48000 * seconds;
    let mut source = Signal::new(1, frames)?;
    for (i, sample) in source.row_mut(0)[..frames - 24000].iter_mut().enumerate() {
        let t = (i % 24000) as f64 / 48000.;
        if i % 24000 < 16000 {
            *sample = (0.31
                * (TAU * (55. * t + 2.1 * (1. - (-53. * t).exp()))).sin()
                * (-17. * t).exp()
                * if i % 48000 < 24000 { 1. } else { 0.62 }) as f32;
        }
    }
    batch::write_wave(&out.join("source.wav"), 48000, &source)?;
    let mut graph: Value = serde_json::from_str(include_str!("live.json"))?;
    let mut pitches = Vec::new();
    let mut amp = Vec::new();
    let mut color = Vec::new();
    for (i, frame) in (137..frames - 24000).step_by(12000).enumerate() {
        let at = frame + 901 * (i % 2);
        let note = [
            57, 64, 71, 76, 73, 69, 64, 59, 54, 61, 69, 73, 71, 64, 61, 56,
        ][i % 16]
            + 5 * (i / 16 % 2);
        pitches.push(json!({"frame":at,"value":freq(note as f64)}));
        for (off, value, ramp) in [
            (0, if i % 4 == 0 { 0.24 } else { 0.16 }, 91),
            (93, 0.048, 3187),
            (3281, 0., 7423),
        ] {
            amp.push(json!({"frame":at+off,"value":value,"ramp":ramp}));
        }
        color.push(json!({"frame":at,"value":if i%3==0{1.7}else{0.9}}));
        color.push(json!({"frame":at+1,"value":0.03,"ramp":5373}));
    }
    graph["nodes"]["pitch"]["events"] = json!(pitches);
    graph["nodes"]["amp"]["events"] = json!(amp);
    graph["nodes"]["color"]["events"] = json!(color);
    let mut score = Value::Null;
    for block in [128, 512] {
        let start = Instant::now();
        let take = format!("dry-{block}.wav");
        let monitor = out.join(format!("monitor-{block}.wav"));
        let report = batch::session::run(
            &json!({"binary":audio,"mode":"rehearse","source":out.join("source.wav"),"take":out.join(&take),
            "monitor_file":monitor,"block":block,"graph":graph}),
        )?;
        println!(
            "{}",
            json!({"block":block,"seconds":seconds,"wall":start.elapsed().as_secs_f64(),"graph":report["graph"]["nonfinite_frames"]})
        );
        ensure!(
            report["complete"] == true
                && batch::media::compare(&out.join(&take), &out.join("source.wav"))?["equal"]
                    == true,
            "dry capture mismatch"
        );
        score = batch::run(
            json!({"action":"performance_project","report":report,"source":take}),
            &mut |_| unreachable!(),
        )?;
        let file = format!("report-{block}.json");
        fs::write(out.join(&file), serde_json::to_vec_pretty(&report)?)?;
        score["attachments"] = json!({"report":file});
    }
    fs::write(out.join("score.json"), serde_json::to_vec_pretty(&score)?)?;
    experiment(&out.join("score.json"), out)?;
    for block in [128, 512] {
        ensure!(
            batch::media::compare(
                &out.join(format!("monitor-{block}.wav")),
                &out.join("mix.wav")
            )?["equal"]
                == true,
            "monitor replay mismatch"
        );
    }
    // Place a second synthetic part without shifting its dry recording.
    let mut part = Signal::new(1, frames - 137)?;
    for (i, y) in part.data.iter_mut().enumerate() {
        let t = i as f64 / 48000.;
        *y = (0.14
            * (TAU * 165. * t + 0.8 * (TAU * 3. * t).sin()).sin()
            * (TAU * 0.5 * i as f64 / (frames - 138) as f64).sin().powi(2)) as f32;
    }
    batch::write_wave(&out.join("part.wav"), 48000, &part)?;
    let report = batch::session::run(
        &json!({"binary":audio,"mode":"rehearse","source":out.join("part.wav"),"take":out.join("take.wav"),"monitor_file":out.join("overdub.wav"),"monitor_gain":0.6,"backing":out.join("mix.wav") }),
    )?;
    ensure!(report["complete"] == true, "partial take");
    score["nodes"]["overdub"] =
        json!({"op":"sample","files":{"audio":"take.wav"},"params":{"start":137}});
    score["nodes"]["bus"] = json!({"op":"mix","inputs":{"band":"monitor","part":"overdub"},"automation":{"part":{"mode":"linear","points":[[0,0.85],[48000,1.2]]}}});
    score["output"] = json!("bus");
    score["attachments"]["capture"] = json!("take.wav.json");
    fs::write(out.join("overdub.json"), serde_json::to_vec_pretty(&score)?)?;
    experiment(&out.join("overdub.json"), &out.join("overdub"))
}
pub fn revisit(out: &Path, wav: &Path, midi: &Path) -> Result<()> {
    let mut header = Value::Null;
    let mut excerpt = Vec::new();
    let info = batch::run(
        json!({"action":"media","op":"wav_info","path":wav}),
        &mut |_| unreachable!(),
    )?;
    let rate = num(&info["rate"]);
    let frames = num(&info["frames"]).min(12 * rate);
    batch::media::read_wav(wav, &json!({"start":0,"stop":frames}), |event, data| {
        if event == 0 {
            header = serde_json::from_slice(data)?;
        } else {
            excerpt.extend_from_slice(data);
        }
        Ok(())
    })?;
    ensure!(header["channels"] == 2, "expected stereo source");
    header["pcm16"] = json!(false);
    batch::media::write_wav(&out.join("excerpt.wav"), &header, &excerpt)?;
    let mut events = batch::run(
        json!({"action":"media","op":"midi_read","rate":rate,"path":midi}),
        &mut |_| unreachable!(),
    )?;
    events
        .as_array_mut()
        .context("missing events")?
        .retain(|e| num(&e["frame"]) < frames);
    let p = json!({"format":"philoop.graph/1","rate":rate,"frames":frames,"nodes":{
        "stem":{"op":"sample","files":{"audio":"excerpt.wav"}},
        "reply":{"op":"kernel","source":"takes.rs","inputs":{"source":"stem"},"events":events},
        "combined":{"op":"mix","inputs":{"lead":"stem","grains":"reply"},"params":{"grains":0.81}}
    },"output":"combined"});
    fs::write(out.join("takes.rs"), include_bytes!("takes.rs"))?;
    fs::write(out.join("score.json"), serde_json::to_vec_pretty(&p)?)?;
    Ok(())
}
pub fn answer(c: Block<'_>) -> Result<Signal> {
    let src = &c.inputs["source"];
    let mut out = Signal::new(2, c.stop)?;
    for (j, e) in c
        .events
        .iter()
        .filter(|e| num(&e["midi"][0]) >> 4 == 9 && num(&e["midi"][2]) > 0)
        .enumerate()
    {
        let at = num(&e["frame"]);
        let start = at + (0.268 * c.rate as f64) as usize;
        let n = c
            .stop
            .saturating_sub(start)
            .min((0.185 * c.rate as f64) as usize);
        for i in 0..n {
            let k = at + n - 1 - i;
            let window = if n == 1 {
                1.
            } else {
                0.5 - 0.5 * (TAU * i as f64 / (n - 1) as f64).cos()
            };
            out.row_mut(j % 2)[start + i] += 0.5 * (src.row(0)[k] + src.row(1)[k]) * window as f32;
        }
    }
    Ok(out)
}
