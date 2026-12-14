//! Controller tests use real OS pipes and an in-process peer to force
//! backpressure and process-exit races. They never open an audio device.
use super::*;
use std::io::{pipe, PipeReader, PipeWriter};

const DEADLINE: Duration = Duration::from_secs(5);

fn peer(
    graph: bool,
    mut program: impl FnMut(BufReader<PipeReader>, PipeWriter) -> Result<()> + Send + 'static,
) -> Result<Session> {
    let (input, tx) = pipe()?;
    let (rx, output) = pipe()?;
    let server = thread::spawn(move || {
        let mut reader = BufReader::new(input);
        let mut first = String::new();
        reader.read_line(&mut first)?;
        ensure!(first == "start\n", "missing initial request");
        program(reader, output)
    });
    Session::connect(tx, rx, b"start\n".to_vec(), graph, move || {
        server.join().unwrap()
    })
}

#[test]
fn defaults_and_routing_cover_all_modes_without_starting_audio() -> Result<()> {
    let graph = json!({"nodes":{"amp":{"op":"control","value":0.5},"second":{"op":"abs","input":"amp"}},"outputs":["amp","second"]});
    for mode in ["perform", "play", "record", "rehearse"] {
        let mut request = json!({"mode":mode,"graph":graph,"taps":["amp","second"],"token":"unused","wait":false});
        if mode == "rehearse" {
            request["monitor_file"] = json!("wet.wav");
        }
        let body = prepare(&request)?;
        assert_eq!(body["mode"], mode);
        assert_eq!(body["graph"], graph);
        assert_eq!(body["taps"], json!(["amp", "second"]));
        assert_eq!(body["monitor_gain"], 0.);
        assert_eq!(body["backing_gain"], 1.);
        assert!(body.get("token").is_none());
        assert!(body.get("wait").is_none());
    }
    let ordinary =
        prepare(&json!({"mode":"rehearse","monitor_file":"m.wav","graph":null,"taps":null}))?;
    assert_eq!(ordinary["monitor_gain"], 1.);
    assert!(ordinary.get("graph").is_none());
    assert!(ordinary.get("taps").is_none());
    let play = prepare(&json!({"mode":"play","wav":"input.wav","gain":0.5}))?;
    assert_eq!(play["backing"], "input.wav");
    assert_eq!(play["backing_gain"], 0.5);
    for request in [
        json!({"mode":"rehearse","graph":graph}),
        json!({"mode":"play","taps":["amp"]}),
        json!({"mode":"play","graph":graph,"gain":0.5}),
        json!({"mode":"record","graph":graph,"monitor_gain":1}),
        json!({"mode":"perform","graph":null}),
        json!({"mode":"record","root":"."}),
        json!({"mode":"record","effects":[]}),
        json!({"mode":"play","graph":graph,"taps":[""]}),
    ] {
        assert!(prepare(&request).is_err(), "{request}");
    }
    Ok(())
}

#[test]
fn concurrent_commands_and_waiters_get_their_own_replies() -> Result<()> {
    let session = peer(true, |input, mut output| {
        for line in input.lines() {
            let line = line?;
            if line == "stop" {
                break;
            }
            let cmd: Value = serde_json::from_str(&line)?;
            if cmd["node"] == "invalid" {
                writeln!(output, "{}", json!({"error":"bad node"}))?;
            } else {
                writeln!(output, "{}", json!({"reply":cmd}))?;
            }
        }
        writeln!(output, "{}", json!({"mode":"interactive"}))?;
        Ok(())
    })?;
    assert_eq!(
        session
            .command(&json!({"node":"invalid"}), DEADLINE)
            .unwrap_err()
            .to_string(),
        "bad node"
    );
    thread::scope(|s| -> Result<()> {
        let wait = s.spawn(|| session.wait(Some(DEADLINE)));
        let mixed: Vec<_> = (0..5)
            .map(|k| {
                let session = &session;
                s.spawn(move || -> Result<()> {
                    for i in 0..16 {
                        let edit = json!({"op":"set","node":"amp","value":k*16+i});
                        assert_eq!(session.command(&edit, DEADLINE)?, Some(edit));
                    }
                    Ok(())
                })
            })
            .collect();
        for edit in mixed {
            edit.join().unwrap()?;
        }
        session.stop();
        let report = session.wait(Some(DEADLINE))?;
        assert_eq!(report, wait.join().unwrap()?);
        session.stop();
        assert_eq!(session.wait(Some(Duration::ZERO))?, report);
        assert_eq!(report, Some(json!({"mode":"interactive"})));
        assert!(session.command(&json!({"op":"status"}), DEADLINE).is_err());
        Ok(())
    })
}

#[test]
fn stop_queues_behind_a_blocked_write_without_waiting_for_the_pipe() -> Result<()> {
    let (signal, writing) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let session = peer(true, move |mut input, mut output| {
        let mut first = [0u8];
        input.read_exact(&mut first)?;
        signal.send(())?;
        resume.recv_timeout(DEADLINE)?;
        let mut cmd = vec![first[0]];
        input.read_until(b'\n', &mut cmd)?;
        let cmd: Value = serde_json::from_slice(&cmd)?;
        ensure!(cmd["op"] == "replace", "out-of-order command");
        writeln!(output, "{}", json!({"reply":{}}))?;
        let mut stop = String::new();
        input.read_line(&mut stop)?;
        ensure!(stop == "stop\n", "expected replacement then stop");
        writeln!(output, "{}", json!({"mode":"slow"}))?;
        Ok(())
    })?;
    thread::scope(|s| -> Result<()> {
        let command = s.spawn(|| {
            session.command(
                &json!({"op":"replace","graph":"X".repeat(2*1024*1024)}),
                Duration::from_millis(100),
            )
        });
        writing.recv_timeout(DEADLINE)?;
        session.stop();
        assert!(session.wait(Some(Duration::from_millis(15)))?.is_none());
        assert!(command.join().unwrap()?.is_none());
        assert!(session.command(&json!({"op":"status"}), DEADLINE).is_err());
        release.send(())?;
        assert_eq!(session.wait(Some(DEADLINE))?, Some(json!({"mode":"slow"})));
        Ok(())
    })
}

#[test]
fn missing_and_malformed_replies_wake_commands_and_fail_wait() -> Result<()> {
    for (response, reason) in [
        ("", "missing final Live report"),
        ("{\"reply\":4}\n", "invalid audio process response"),
    ] {
        let session = peer(true, move |mut input, mut output| {
            let mut cmd = String::new();
            input.read_line(&mut cmd)?;
            output.write_all(response.as_bytes())?;
            Ok(())
        })?;
        let command = session
            .command(&json!({"op":"status"}), DEADLINE)
            .unwrap_err();
        assert!(command.to_string().contains(reason), "{command}");
        assert!(session
            .wait(Some(DEADLINE))
            .unwrap_err()
            .to_string()
            .contains(reason));
    }
    Ok(())
}

#[test]
fn final_report_survives_partial_write_and_controller_eof() -> Result<()> {
    let session = peer(true, |mut input, mut output| {
        input.read_exact(&mut [0u8])?;
        drop(input);
        writeln!(
            output,
            "{}",
            json!({"mode":"cut","payload":"y".repeat(262144)})
        )?;
        Ok(())
    })?;
    assert!(session
        .command(
            &json!({"op":"replace","graph":"x".repeat(2*1024*1024)}),
            DEADLINE
        )
        .is_err());
    assert_eq!(
        session.wait(Some(DEADLINE))?.unwrap()["payload"]
            .as_str()
            .unwrap()
            .len(),
        262144
    );

    let (done, drained) = mpsc::channel();
    let abandoned = peer(true, move |mut input, mut output| {
        let mut cmd = String::new();
        ensure!(
            input.read_line(&mut cmd)? == 0,
            "closing a controller must not stop the take"
        );
        writeln!(
            output,
            "{}",
            json!({"mode":"eof","payload":"x".repeat(262144)})
        )?;
        done.send(())?;
        Ok(())
    })?;
    drop(abandoned);
    drained.recv_timeout(DEADLINE)?;
    Ok(())
}

#[test]
fn startup_failure_and_large_report_persist_across_repeated_waits() -> Result<()> {
    for graph in [true, false] {
        let session = peer(graph, |_, mut output| {
            writeln!(
                output,
                "{}",
                json!({"mode":"finite","payload":"y".repeat(262144)})
            )?;
            Ok(())
        })?;
        assert_eq!(
            session.wait(Some(DEADLINE))?.unwrap()["payload"]
                .as_str()
                .unwrap()
                .len(),
            262144
        );
        let failed = peer(graph, |_, _| bail!("startup failed"))?;
        for _ in 0..2 {
            assert_eq!(
                failed.wait(Some(DEADLINE)).unwrap_err().to_string(),
                "startup failed"
            );
        }
    }
    Ok(())
}
