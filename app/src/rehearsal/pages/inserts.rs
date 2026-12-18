//! Independent item 136 lab. Exercise real insert controls through the desktop.
use super::motion::Film;
use super::*;

fn gui(dir: tempfile::TempDir, file: &str) -> Desktop {
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":dir.path().join(file)}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|s| !s.opening() && s.song.is_some() && !s.reloading);
    d.frame(vec![]);
    d
}
fn full(d: &Desktop) -> Value {
    philoop::snapshot(&d.app.song.as_ref().unwrap().workspace, None).unwrap()
}
fn labelclick(d: &mut Desktop, s: &str) {
    let p = scope::label(d, s);
    scope::tap(d, p)
}
fn preserve(d: Desktop, name: &str) {
    if let Some(folder) = std::env::var_os("PHILOOP_TRACE_DIR") {
        for file in std::fs::read_dir(d.dir.path()).unwrap() {
            let f = file.unwrap().path();
            if f.extension().is_some_and(|e| e == "wav")
                && !f
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("philoop-")
            {
                std::fs::copy(
                    &f,
                    PathBuf::from(&folder).join(format!(
                        "{name}-{}",
                        f.file_name().unwrap().to_string_lossy()
                    )),
                )
                .unwrap();
            }
        }
    }
}
fn lab_edit(d: &mut Desktop, changes: Value) {
    let token0 = token(d);
    d.app.page_write(json!({"op":"arrange","edits":changes}));
    saved(d);
    assert_ne!(
        token(d),
        token0,
        "failed {} / {}",
        d.app.status,
        d.app.pages.failed
    );
}
fn wavefile(d: &Desktop, name: &str, s: &[[f32; 2]]) {
    std::fs::write(
        d.dir.path().join(format!("{name}.wav")),
        philoop::listen::wav(48000, s, false).unwrap(),
    )
    .unwrap();
}
fn signal(pulse: bool) -> (Desktop, String, Vec<[f32; 2]>) {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = philoop::Desk::default();
    desk.request(
        &json!({"op":"new","path":dir.path().join("test.sqlite"),"playlist":true,"bpm":120}),
        false,
    )
    .unwrap();
    let mut d = gui(dir, "test.sqlite");
    let x: Vec<_> = (0..16384)
        .map(|i| {
            if pulse {
                if (64..96).contains(&i) {
                    [0.5, -0.25]
                } else {
                    [0.; 2]
                }
            } else {
                [
                    (i as f32 * 0.051).cos() * 0.25,
                    (i as f32 * 0.036).sin() * 0.375,
                ]
            }
        })
        .collect();
    wavefile(&d, "Probe", &x);
    let t = token(&d);
    d.app
        .send(json!({"op":"import","path":d.dir.path().join("Probe.wav"),"start":0,"lane":0}));
    settle(&mut d, &t);
    let key = full(&d)["score"]["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    let raw = d.reference();
    compare(&raw[..x.len()], &x);
    (d, key, x)
}
fn rack(d: &mut Desktop, key: &str) {
    let delay = json!({"op":"patch","graph":{"nodes":{"L":{"op":"input","channel":0},"R":{"op":"input","channel":1},"Left":{"op":"delay","input":"L","frames":512,"feedback":0.5},"Right":{"op":"delay","input":"R","frames":512,"feedback":0.5}},"outputs":["Left","Right"]}});
    let amp = json!({"op":"patch","graph":{"nodes":{"L":{"op":"input","channel":0},"R":{"op":"input","channel":1},"Gain":{"op":"control","value":0.5},"Left":{"op":"mul","a":"L","b":"Gain"},"Right":{"op":"mul","a":"R","b":"Gain"}},"outputs":["Left","Right"]}});
    lab_edit(
        d,
        json!([{"path":["effects","echo"],"value":delay},{"path":["effects","amp"],"value":amp},{"path":["tracks",key,"effects"],"value":["echo","amp"]}]),
    );
    click(d, "Graph");
    click(d, "Probe")
}
fn play_probe(d: &mut Desktop) -> Value {
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.status()["epoch"].clone()
}
fn lab_peak(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(x, y)| (x - y).abs())
        .fold(0f32, f32::max)
}
fn lab_clock(d: &Desktop, e: &Value, n: usize) {
    assert!(d.app.playing);
    let state = d.status();
    assert_eq!(state["epoch"], *e);
    assert_eq!(state["frame"], n);
    assert_eq!(state["gaps"], 0)
}
fn clicks(d: &mut Desktop, name: &str) {
    let t = token(d);
    click(d, name);
    settle(d, &t)
}
/// The rack's echo and amp over track input that runs on from pass to
/// pass, as Repeat plays it. A bypassed echo passes the dry signal and
/// rings on with silence as its input.
fn racked(input: impl IntoIterator<Item = ([f32; 2], bool)>) -> Vec<[f32; 2]> {
    let mut ring = [[0f32; 2]; 512];
    let (mut cursor, mut filled) = (0, 0);
    input
        .into_iter()
        .map(|(x, connected)| {
            let delayed = if filled == ring.len() {
                ring[cursor]
            } else {
                filled += 1;
                [0.; 2]
            };
            let heard = if connected { x } else { [0.; 2] };
            ring[cursor] = std::array::from_fn(|c| heard[c] + delayed[c] * 0.5);
            cursor = (cursor + 1) % ring.len();
            (if connected { delayed } else { x }).map(|v| v * 0.5)
        })
        .collect()
}
fn tail(i: usize) -> [f32; 2] {
    if i % 512 >= 64 && i % 512 < 96 && i >= 512 {
        let g = 0.5f32.powi((i / 512 - 1) as i32);
        [0.5 * g, -0.25 * g]
    } else {
        [0.; 2]
    }
}
#[test]
fn lab_echo() {
    let (mut d, key, _) = signal(true);
    rack(&mut d, &key);
    let e = play_probe(&mut d);
    let mut actual = d.pull(256);
    let t = token(&d);
    labelclick(&mut d, "Later");
    settle(&mut d, &t);
    assert_eq!(
        full(&d)["score"]["tracks"][&key]["effects"],
        json!(["amp", "echo"])
    );
    actual.extend(d.pull(4096 - 256));
    lab_clock(&d, &e, 4096);
    let expected: Vec<_> = (0..4096).map(tail).collect();
    let live = lab_peak(&actual, &expected);
    let offline = d.reference();
    eprintln!(
        "delay order after pulse, expected retained peak .5, live {} offline {} max err {live}",
        actual[576][0], offline[576][0]
    );
    assert_eq!(offline[576][0], 0.25);
    wavefile(&d, "moved", &actual);
    wavefile(&d, "saved", &offline[..4096]);
    preserve(d, "moved");
    assert!(live < 2e-6)
}
#[test]
fn lab_bypass() {
    let (mut d, key, _) = signal(true);
    rack(&mut d, &key);
    let e = play_probe(&mut d);
    let mut actual = d.pull(256);
    let mut movie = Film("bypass", 0);
    movie.snap(
        &mut d,
        "One pulse at frame 64   |   Now at frame 256   |   512-frame delay",
    );
    clicks(&mut d, "bypass-echo");
    movie.snap(
        &mut d,
        "Bypass at frame 256   |   Continue on silent source",
    );
    actual.extend(d.pull(1280));
    movie.snap(&mut d, "1,280 frames elapsed in bypass   |   Frame 1536");
    lab_clock(&d, &e, 1536);
    assert!(actual.iter().flatten().all(|x| *x == 0.));
    clicks(&mut d, "connect-echo");
    movie.snap(
        &mut d,
        "Reconnected at frame 1536   |   Next clocked echo at 1600",
    );
    actual.extend(d.pull(4096 - 1536));
    lab_clock(&d, &e, 4096);
    let offline = d.reference();
    let first = actual.iter().position(|s| s[0] != 0.);
    let peak = actual.iter().map(|s| s[0].abs()).fold(0f32, f32::max);
    let shifted: Vec<_> = (0..4096)
        .map(|i| if i < 1536 { [0.; 2] } else { offline[i - 1280] })
        .collect();
    let shift = lab_peak(&actual, &shifted);
    let clocked = lab_peak(&actual[1536..], &offline[1536..4096]);
    eprintln!("muted 256..1536, first nonzero after return {first:?}, peak {peak}, error vs running delay {clocked}, error vs delay shifted 1280 {shift}, expected at 1600 {}",offline[1600][0]);
    movie.snap(
        &mut d,
        &format!(
            "First output at {first:?}   |   Peak {peak:.3}   |   Error vs paused delay {shift:.6}"
        ),
    );
    wavefile(&d, "returned", &actual);
    wavefile(&d, "always", &offline[..4096]);
    preserve(d, "bypass");
    assert!(clocked < 2e-6, "old audio moved in time");
    assert_eq!(first, Some(1600));
    assert_eq!(peak, 0.0625);
}
#[test]
fn lab_automate() {
    let (mut d, key, x) = signal(false);
    rack(&mut d, &key);
    let e = play_probe(&mut d);
    let mut a = d.pull(1024);
    let mut expected = vec![[0.; 2]; 8192];
    let mut delayed = vec![[0.; 2]; 8192];
    for i in 512..8192 {
        for c in 0..2 {
            delayed[i][c] = x[i - 512][c] + delayed[i - 512][c] * 0.5;
            let amp = if i < 1536 {
                0.5
            } else if i < 3584 {
                0.5 + 0.25 * ((i - 1535).min(1024) as f32 / 1024.)
            } else {
                0.75 - 0.625 * ((i - 3583).min(512) as f32 / 512.)
            };
            expected[i][c] = delayed[i][c] * amp
        }
    }
    lab_edit(
        &mut d,
        json!([{"path":["effects","amp","graph","nodes","Gain","events"],"value":[{"frame":1536,"value":0.75,"ramp":1024},{"frame":3584,"value":0.125,"ramp":512}]}]),
    );
    a.extend(d.pull(1024));
    lab_clock(&d, &e, 2048);
    let lock = lock_writer(&d);
    for _ in 0..2 {
        click(&mut d, "bypass-amp");
        click(&mut d, "connect-amp")
    }
    drop(lock);
    saved(&mut d);
    eprintln!(
        "4 rapid edits epoch {} token {} rack {}",
        e,
        token(&d),
        full(&d)["score"]["tracks"][&key]["effects"]
    );
    a.extend(d.pull(8192 - 2048));
    lab_clock(&d, &e, 8192);
    let offline = d.reference();
    let err = lab_peak(&a, &expected);
    eprintln!("delay plus automation and rapid reroutes: max err live {err}, offline {}, live vs offline {}",lab_peak(&offline[..8192],&expected),lab_peak(&a,&offline[..8192]));
    wavefile(&d, "automation", &a);
    preserve(d, "automate");
    assert!(err < 2e-6);
    compare(&offline[..8192], &expected)
}

#[test]
fn rack_bypass_wrap_does_not_capture_the_dry_hit() {
    let (mut d, key, x) = signal(true);
    rack(&mut d, &key);
    d.app.set_range(Some([0, 2048]));
    d.app.repeat = true;
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let epoch = d.status()["epoch"].clone();
    let original = d.reference();
    compare(&d.pull(1800), &original[..1800]);
    clicks(&mut d, "bypass-echo");
    let bypass = d.pull(400);
    let mut dry = vec![[0.; 2]; 400];
    for i in 0..152 {
        dry[248 + i] = x[i].map(|v| v * 0.5);
    }
    compare(&bypass, &dry);
    lab_clock(&d, &epoch, 152);
    clicks(&mut d, "connect-echo");
    // The echo of the first pass rings on through the loop point, but the
    // hit played while the echo was bypassed never reaches it.
    let x = &x;
    let pass = |from: usize, to: usize, connected: bool| (from..to).map(move |i| (x[i], connected));
    let expected = racked(
        pass(0, 1800, true)
            .chain(pass(1800, 2048, false))
            .chain(pass(0, 152, false))
            .chain(pass(152, 2048, true))
            .chain(pass(0, 1700, true)),
    );
    compare(&expected[..1800], &original[..1800]);
    compare(&expected[1800..2200], &dry);
    let returned = d.pull(1896);
    assert!(returned.iter().flatten().any(|v| *v != 0.));
    assert!(returned[424..456].iter().all(|v| v[0].abs() < 0.02));
    compare(&returned, &expected[2200..4096]);
    compare(&d.pull(1700), &expected[4096..]);
    lab_clock(&d, &epoch, 1700);
}

#[test]
fn late_selection_refreshes_after_bypass() {
    for reconnect in [false, true] {
        let (mut d, key, x) = signal(false);
        rack(&mut d, &key);
        d.app.set_range(Some([4096, 8192]));
        d.app.repeat = true;
        let mut film = Film(
            if reconnect {
                "reconnect"
            } else {
                "bypass-late"
            },
            0,
        );
        let epoch = play_probe(&mut d);
        let full = d.reference();
        // From the song's history at frame 4096, each pass continues the
        // echo of the one before.
        let x = &x;
        let pass = |from: usize| (from..8192).map(move |i| (x[i], true));
        let looped = racked(pass(0).chain(pass(4096)).chain(pass(4096)));
        compare(&looped[..8192], &full[..8192]);
        compare(&d.pull(4096), &full[4096..8192]);
        compare(&d.pull(2791), &looped[8192..10983]);
        lab_clock(&d, &epoch, 6887);
        film.snap(
            &mut d,
            "Second pass · frame 6887 · the first pass still echoes",
        );
        clicks(&mut d, "bypass-echo");
        let dry = d.reference();
        assert_ne!(full[4096..8192], dry[4096..8192]);
        lab_clock(&d, &epoch, 6887);
        film.snap(&mut d, "Bypass echo · clock stays at frame 6887");
        if reconnect {
            clicks(&mut d, "connect-echo");
        }
        let new = d.reference();
        let remaining = d.pull(1305);
        compare(
            &remaining,
            if reconnect {
                &looped[10983..12288]
            } else {
                &dry[6887..8192]
            },
        );
        lab_clock(&d, &epoch, 4096);
        // A bypassed echo stays out of the next pass. A reconnected one
        // kept its history and rings on.
        compare(
            &d.pull(4096),
            if reconnect {
                &looped[12288..]
            } else {
                &new[4096..8192]
            },
        );
        lab_clock(&d, &epoch, 4096);
        film.snap(
            &mut d,
            "Next pass · matches the echo played straight through",
        );
    }
}

#[test]
fn private_loop_bypass_cancel_and_commit() {
    let (mut d, key, x) = signal(true);
    rack(&mut d, &key);
    let path = d.dir.path().join("test.sqlite");
    let mut desk = philoop::Desk::default();
    let opened = desk
        .request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let token = &opened["token"];
    let wet = d.reference();
    assert!(wet[4096..8192].iter().flatten().any(|x| x.abs() > 0.00001));
    // Each pass continues the echo of the one before. A cancelled
    // audition leaves the echo and its history in place.
    let x = &x;
    let pass = |from: usize| (from..8192).map(move |i| (x[i], true));
    let looped = racked(
        pass(0)
            .chain(pass(4096))
            .chain(pass(4096))
            .chain(pass(4096)),
    );
    compare(&looped[..8192], &wet[..8192]);
    desk.request(
        &json!({"op":"start_monitor","token":token,"visits":[[4096,8192]],"repeat":true}),
        false,
    )
    .unwrap();
    let pull = |desk: &mut philoop::Desk, t: &Value, n| -> Vec<[f32; 2]> {
        let v = desk
            .request(&json!({"op":"pull","token":t,"frames":n}), false)
            .unwrap();
        assert_eq!(v["state"]["epoch"], 0);
        serde_json::from_value(v["audio"].clone()).unwrap()
    };
    compare(&pull(&mut desk, token, 4096), &wet[4096..8192]);
    compare(&pull(&mut desk, token, 2791), &looped[8192..10983]);
    for action in ["cancel", "commit"] {
        desk.request(&json!({"op":"audition","gesture":action,"token":token,"edits":[{"path":["tracks",key,"effects"],"value":["amp"]}]}),false).unwrap();
        assert_eq!(full(&d)["token"], *token);
        let result = desk
            .request(&json!({"op":action,"gesture":action,"token":token}), false)
            .unwrap();
        if action == "cancel" {
            compare(&pull(&mut desk, token, 1305), &looped[10983..12288]);
            compare(&pull(&mut desk, token, 4096), &looped[12288..16384]);
            compare(&pull(&mut desk, token, 2791), &looped[16384..19175]);
        } else {
            let saved = &result["token"];
            assert_ne!(saved, token);
            let dry = philoop_music::render(
                &path,
                saved.as_str().unwrap(),
                4096,
                8192,
                desk.grants.registry(),
            )
            .unwrap();
            assert_ne!(dry, wet[4096..8192]);
            compare(&pull(&mut desk, saved, 1305), &dry[2791..]);
            compare(&pull(&mut desk, saved, 4096), &dry);
        }
    }
}

#[test]
fn musician_can_reverse_a_private_route_after_takeover() {
    let mut d = open();
    let base = full(&d);
    let path = d.dir.path().join("test.sqlite");
    let mut client = philoop::Desk::default();
    let mut call = |q: Value| client.request(&q, false).unwrap();
    call(json!({"op":"open","path":path}));
    let pair = call(json!({"op":"fork","paired":true,"token":base["token"]}));
    let peer = pair["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["role"] == "agent")
        .unwrap();
    let agent = path.with_file_name(peer["name"].as_str().unwrap());
    let before = call(json!({"op":"open","path":agent}));
    let head = &before["token"];
    call(json!({"op":"start_monitor","token":head,"visits":[[4096,8192]],"repeat":true}));
    call(
        json!({"op":"audition","token":head,"gesture":"dry","edits":[{"path":["tracks","backing","effects"],"value":[]}]}),
    );
    let dry = call(json!({"op":"commit","token":head,"gesture":"dry"}));
    call(json!({"op":"stop_monitor","token":dry["token"]}));
    assert_ne!(dry["digest"], before["digest"]);
    for (key, want) in [(Key::Z, &before), (Key::Y, &dry)] {
        d.app.send(json!({"op":"open","take":true,"path":agent}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        d.frame(vec![]);
        let prior = token(&d);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &prior);
        assert_eq!(full(&d)["digest"], want["digest"]);
        assert_eq!(
            philoop::snapshot(&path, None).unwrap()["digest"],
            base["digest"]
        );
        assert_eq!(
            philoop::snapshot(
                std::path::Path::new(pair["workspace"].as_str().unwrap()),
                None
            )
            .unwrap()["digest"],
            pair["digest"]
        );
    }
}
