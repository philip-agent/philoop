//! Explicit device-free packaging check. No batch fallback. Inject a real
//! Space key into the editor, then collect that session's stereo output.
use super::*;
use anyhow::{bail, ensure, Result};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
pub fn desktop() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let Some(workspace) = args.next() else {
        bail!("Supply a workspace or --demo")
    };
    let open = if workspace == "--demo" {
        json!({"op":"demo","playlist":false})
    } else {
        let path = PathBuf::from(workspace);
        ensure!(
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("sqlite")),
            "Supply a workspace"
        );
        json!({"op":"open","path":path})
    };
    let ctx = Context::default();
    let mut app = Studio::start(&ctx, open, philoop_music::Output::Manual)?;
    let mut play = false;
    let mut repeat: Option<[u64; 2]> = None;
    while let Some(option) = args.next() {
        if option == "--play" {
            play = true
        } else if option == "--loop" {
            let mut next = || -> Result<u64> {
                Ok(args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Supply start and stop frames"))?
                    .to_string_lossy()
                    .parse()?)
            };
            repeat = Some([next()?, next()?]);
        } else if option == "--authorize" {
            let Some(id) = args.next() else {
                bail!("Missing approved identity")
            };
            app.bridge.grants.allow(&id.to_string_lossy())?
        } else {
            bail!("Unexpected option")
        }
    }
    let frame = |app: &mut Studio, events| {
        let mut raw = RawInput {
            screen_rect: Some(rect(0., 0., 1536., 960.)),
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, &ctx, &mut raw);
        let _ = ctx.run(raw, |ctx| app.draw(ctx));
    };
    let start = Instant::now();
    while app.opening() {
        frame(&mut app, vec![]);
        if let Dialog::Error(ref e) = app.dialog {
            bail!("{e}")
        }
        ensure!(
            start.elapsed() < Duration::from_secs(90),
            "Opening timed out"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let Some(control) = app.control.as_ref() else {
        bail!("No song")
    };
    let status = control.inspect(|s| s.status());
    ensure!(
        status["playing"] == false && !control.inspect(|s| s.prepared()),
        "Unexpected playback on open"
    );
    let mut result = json!({"silent_open":true,"token":status["token"],"frames":status["frames"]});
    // Report which bundled helpers the desktop can find, without starting any.
    let helpers = philoop_engine::HELPERS.map(|name| {
        let found = philoop_engine::bundled(name).is_ok_and(|p| p.is_file());
        (name.to_owned(), json!(found))
    });
    result["helpers"] = Value::Object(helpers.into_iter().collect());
    let duration = status["frames"].as_u64().unwrap();
    let capture = if let Some([a, b]) = repeat {
        ensure!(
            play && a < b && b <= duration,
            "Use --play with a valid --loop start stop"
        );
        app.set_range(repeat);
        app.repeat = true;
        app.position = a;
        (b - a)
            .checked_mul(2)
            .ok_or_else(|| anyhow::anyhow!("Loop too long"))?
    } else {
        duration
    };
    if play {
        frame(
            &mut app,
            [true, false]
                .map(|pressed| eframe::egui::Event::Key {
                    key: Key::Space,
                    pressed,
                    physical_key: None,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .to_vec(),
        );
        let playback = app
            .control
            .as_ref()
            .unwrap()
            .inspect(move |s| -> Result<_> {
                let mut digest = Sha256::new();
                let mut peak = 0f32;
                let mut remaining = capture;
                while remaining > 0 {
                    let n = remaining.min(128);
                    for &x in s.pull(n as usize)?.iter().flatten() {
                        ensure!(x.is_finite(), "Invalid sample");
                        peak = peak.max(x.abs());
                        digest.update(x.to_le_bytes())
                    }
                    remaining -= n;
                }
                Ok((format!("{:x}", digest.finalize()), peak, s.status()))
            });
        app.receive();
        if let Dialog::Error(ref e) = app.dialog {
            bail!("{e}")
        }
        let (digest, peak, state) = playback?;
        ensure!(
            state["token"] == status["token"]
                && state["gaps"] == 0
                && state["failed"] == false
                && state["missed"] == 0
                && state["fault"].is_null(),
            "Unexpected change or gap {state}"
        );
        app.send(json!({"op":"stop"}));
        let silence = app.control.as_ref().unwrap().inspect(|s| s.pull(128))?;
        ensure!(silence == vec![[0.; 2]; 128], "Audio after Stop");
        result["captured_frames"] = json!(capture);
        result["silent_stop"] = json!(true);
        result["pcm_sha256"] = json!(digest);
        result["peak"] = json!(peak);
    }
    println!("{result}");
    Ok(())
}
