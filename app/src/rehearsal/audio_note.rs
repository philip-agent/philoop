//! Record an audio note from a synthetic file through the real audio helper,
//! hear it on Manual output and save it beside a request. No device opens.
use super::pages::{click, open, saved};
use super::*;
use philoop::note::Note;

/// The workspace build places the audio helper in Cargo's profile folder,
/// somewhere above the folder this test runs from.
fn helper() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = format!("philoop-output{}", std::env::consts::EXE_SUFFIX);
    above(&exe, &name).unwrap_or_else(|| {
        panic!(
            "Build the workspace first. Missing {name} above {}",
            exe.display()
        )
    })
}

// The nearest file called `name` in a folder above `exe`.
fn above(exe: &std::path::Path, name: &str) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

#[test]
fn the_helper_is_found_from_either_cargo_layout() {
    let target = tempfile::tempdir().unwrap();
    let release = target.path().join("release");
    let name = format!("philoop-output{}", std::env::consts::EXE_SUFFIX);
    // Older Cargo runs this test from deps, newer Cargo from deeper inside
    // build. Both put the workspace programs in the profile folder.
    let tests = [
        release.join("deps/philoop-0123"),
        release.join("build/philoop/0123/out/philoop-0123"),
    ];
    for test in &tests {
        std::fs::create_dir_all(test.parent().unwrap()).unwrap();
    }
    std::fs::write(release.join(&name), b"").unwrap();
    for test in &tests {
        assert_eq!(above(test, &name), Some(release.join(&name)));
    }
}

// A stereo hum, louder on the left, so mixing to mono is audible.
fn hum(path: &std::path::Path) {
    let mut wav = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    for i in 0..96000 {
        let x = (i as f32 * 220. * std::f32::consts::TAU / 48000.).sin() * 0.5;
        wav.write_sample(x).unwrap();
        wav.write_sample(x * 0.25).unwrap();
    }
    wav.finalize().unwrap();
}

// Record into note `i` until live bars appear, then stop. Returns the frames added.
fn take(d: &mut Desktop, control: &str, i: usize) -> usize {
    let length = |a: &Studio| a.agent.notes.get(i).map_or(0, |n| n.note.samples.len());
    let before = length(&d.app);
    click(d, control);
    // The microphone never hands the press to the request box underneath.
    assert!(d.app.ctx.memory(|m| m.focused()).is_none());
    // Live bars show the paced helper delivering audio before Stop.
    d.wait(|a| {
        a.agent
            .notes
            .get(i)
            .is_some_and(|n| n.bars().len() > before / 2400 + 2)
    });
    click(d, &format!("note-right-{i}"));
    d.wait(|a| a.agent.notes.get(i).is_some_and(|n| !n.recording()));
    let after = length(&d.app);
    assert!(after > before);
    after - before
}

fn text_at(d: &mut Desktop, s: &str) -> Pos2 {
    d.frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|shape| match shape.shape {
            Shape::Text(t) if t.galley.text() == s => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {s}"))
}

#[test]
fn audio_notes_record_continue_play_and_save_with_a_request() {
    let mut d = open();
    let source = d.dir.path().join("hum.wav");
    hum(&source);
    let expected = Note::read(&source).unwrap();
    d.app.agent.input = agent::Input::Rehearsal {
        helper: helper(),
        source: source.clone(),
    };
    // Each take replays the hum from its start. Continuing adds to the
    // first note. The microphone then starts a second, separate note.
    let first = take(&mut d, "record-note", 0);
    let more = take(&mut d, "note-continue-0", 0);
    let second = take(&mut d, "record-note", 1);
    let notes: Vec<Note> = d.app.agent.notes.iter().map(|n| n.note.clone()).collect();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].samples[..first], expected.samples[..first]);
    assert_eq!(notes[0].samples[first..], expected.samples[..more]);
    assert_eq!(notes[1].samples, expected.samples[..second]);
    eprintln!("Recorded {first} + {more} and {second} mono frames");
    // Play sends one note alone to Manual output, in both channels.
    click(&mut d, "note-left-1");
    assert!(d.app.playing_file);
    let heard = d.pull(4800);
    for (frame, s) in heard.iter().zip(&notes[1].samples) {
        assert_eq!(*frame, [*s as f32 / 32768.; 2]);
    }
    click(&mut d, "note-left-1");
    assert!(!d.app.playing);
    // Without text, the notes alone make the request. Save file keeps them
    // in order beside the request and the published version, outside the song.
    let save = text_at(&mut d, "Save file");
    click_at(&mut d, save);
    saved(&mut d);
    let root = d.dir.path();
    let request: Value =
        serde_json::from_slice(&std::fs::read(root.join("request.json")).unwrap()).unwrap();
    assert_eq!(request["request"], "");
    for (i, note) in notes.iter().enumerate() {
        let name = format!("request.note-{}.wav", i + 1);
        let bytes = std::fs::read(root.join(&name)).unwrap();
        assert_eq!(bytes, note.wav().unwrap());
        assert_eq!(
            request["audio_notes"][i],
            json!({"file":name,"sha256":philoop::hash(&root.join(&name)).unwrap(),
                "seconds":(note.samples.len() as u64 * 1000 / 48000) as f64 / 1000.})
        );
    }
    philoop::harness::verify_request(&root.join("request.song.json"), &request).unwrap();
    let song = philoop::snapshot(&root.join("test.sqlite"), None).unwrap();
    assert!(song["files"]
        .as_object()
        .unwrap()
        .keys()
        .all(|f| !f.contains(".note-")));
    // Delete removes only that note's private recording.
    let folder = d.app.agent.notes[0].file.parent().unwrap().to_owned();
    let kept = d.app.agent.notes[1].file.clone();
    click(&mut d, "note-right-0");
    assert_eq!(d.app.agent.notes.len(), 1);
    assert!(!folder.exists() && kept.exists());
}

fn click_at(d: &mut Desktop, at: Pos2) {
    d.motion(at);
    d.button(at, true);
    d.button(at, false);
    d.frame(vec![]);
    d.check();
}

// Draw frames until an error shows, then dismiss it and return its text.
fn error(d: &mut Desktop) -> String {
    let start = Instant::now();
    loop {
        if let Dialog::Error(e) = std::mem::replace(&mut d.app.dialog, Dialog::None) {
            return e;
        }
        d.frame(vec![]);
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn send_runs_a_checked_message_at_once_and_a_refused_run_returns_it() {
    let mut d = open();
    let save = text_at(&mut d, "Save file");
    click_at(&mut d, save - vec2(0., 80.));
    d.frame(vec![Input::Text("Widen the chorus".into())]);
    assert_eq!(d.app.agent.draft(), ("Widen the chorus", 0));
    // Send has no review step. The worker checks the message first. This
    // harness is not installed, so the check fails, nothing runs and the
    // words stay in the composer.
    d.app.agent.choose(bridge::Provider {
        id: "codex".into(),
        name: "Codex".into(),
        model: "gpt-6.3-astra".into(),
        model_name: "GPT-6.3 Astra".into(),
        install_note: None,
        package: "@openai/codex".into(),
        entry: Some(d.dir.path().join("missing.js").display().to_string()),
        managed: false,
        occupied: false,
    });
    let send = text_at(&mut d, "Send");
    click_at(&mut d, send);
    assert!(d.app.agent.sending);
    assert!(error(&mut d).contains("Choose the harness again"));
    assert!(!d.app.agent.sending);
    assert_eq!(d.app.agent.draft(), ("Widen the chorus", 0));
    // A checked message runs as soon as it arrives. It joins the
    // conversation at once. This one is unknown to the worker, so the run is
    // refused and the words return to the composer.
    let checked = || {
        let mut ev = Event::default();
        ev.reviewed = true;
        ev.review = Some(
            json!({"id":"gone","harness":"Codex","model":"GPT-6.3 Astra",
            "cwd":"","argv":[],"stdin":json!({"request":"Widen the chorus"}).to_string(),
            "listening":{"rate":48000,"spans":[[0,48000]],"seconds":15}}),
        );
        ev
    };
    d.app.agent.sending = true;
    d.app.event(checked());
    assert_eq!(d.app.agent.draft(), ("", 2));
    assert!(error(&mut d).contains("Send the message again"));
    assert_eq!(d.app.agent.draft(), ("Widen the chorus", 0));
    // Without a pending send, for example after a failed check, nothing runs.
    d.app.event(checked());
    d.frame(vec![]);
    assert_eq!(d.app.agent.draft(), ("Widen the chorus", 0));
    assert!(matches!(d.app.dialog, Dialog::None));
}

// One frame with files dragged over or dropped on the window. A position of
// None means the system reported no pointer, as Windows does during a drag.
fn files(d: &mut Desktop, at: Option<Pos2>, paths: &[PathBuf], dropped: bool) -> FullOutput {
    let ctx = d.app.ctx.clone();
    let mut raw = RawInput {
        screen_rect: Some(rect(0., 0., 1536., 960.)),
        events: vec![at.map_or(Input::PointerGone, Input::PointerMoved)],
        ..Default::default()
    };
    for path in paths {
        if dropped {
            raw.dropped_files.push(DroppedFile {
                path: Some(path.clone()),
                ..Default::default()
            });
        } else {
            raw.hovered_files.push(HoveredFile {
                path: Some(path.clone()),
                ..Default::default()
            });
        }
    }
    eframe::App::raw_input_hook(&mut d.app, &ctx, &mut raw);
    ctx.run(raw, |ctx| d.app.draw(ctx))
}

fn shows(output: &FullOutput, s: &str) -> bool {
    output
        .shapes
        .iter()
        .any(|shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text() == s))
}

#[test]
fn audio_files_attach_by_picker_or_drop_and_travel_with_a_request() {
    let mut d = open();
    let root = d.dir.path().to_owned();
    let groove = root.join("Groove.wav");
    let tail = root.join("Tail.wav");
    hum(&groove);
    hum(&tail);
    let pane = pos2(1380., 300.);
    let playlist = pos2(700., 420.);
    let names = |d: &Desktop| -> Vec<Option<String>> {
        d.app.agent.notes.iter().map(|n| n.name.clone()).collect()
    };
    // The paperclip opens the system picker, supplied here.
    d.app.probes.wav_path = Some(groove.clone());
    click(&mut d, "attach-note");
    assert_eq!(names(&d), [Some("Groove.wav".into())]);
    // Dragging over the pane shows where the files will go.
    let hint = "Drop audio to attach it to your message";
    assert!(shows(
        &files(&mut d, Some(pane), std::slice::from_ref(&tail), false),
        hint
    ));
    assert!(!shows(
        &files(&mut d, Some(playlist), std::slice::from_ref(&tail), false),
        hint
    ));
    // A drop over the Playlist stays with the Playlist.
    files(&mut d, Some(playlist), std::slice::from_ref(&tail), true);
    assert_eq!(d.app.agent.notes.len(), 1);
    saved(&mut d);
    // A drop on the pane, or one with no known position, attaches every file.
    files(&mut d, Some(pane), &[tail.clone(), groove.clone()], true);
    files(&mut d, None, std::slice::from_ref(&tail), true);
    assert_eq!(
        names(&d),
        ["Groove.wav", "Tail.wav", "Groove.wav", "Tail.wav"].map(|n| Some(n.into()))
    );
    // Unsupported files are refused without touching them.
    let mp3 = root.join("Idea.mp3");
    std::fs::write(&mp3, b"ID3").unwrap();
    files(&mut d, Some(pane), std::slice::from_ref(&mp3), true);
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Idea.mp3")));
    d.app.dialog = Dialog::None;
    assert_eq!(std::fs::read(&mp3).unwrap(), b"ID3");
    assert_eq!(d.app.agent.notes.len(), 4);
    // Attached audio travels like a recording, as a mono copy beside the request.
    let save = text_at(&mut d, "Save file");
    click_at(&mut d, save);
    saved(&mut d);
    let request: Value =
        serde_json::from_slice(&std::fs::read(root.join("request.json")).unwrap()).unwrap();
    assert_eq!(request["audio_notes"].as_array().unwrap().len(), 4);
    let expected = Note::read(&groove).unwrap().wav().unwrap();
    assert_eq!(
        std::fs::read(root.join("request.note-1.wav")).unwrap(),
        expected
    );
    philoop::harness::verify_request(&root.join("request.song.json"), &request).unwrap();
}

#[test]
fn replies_show_their_markdown_formatted() {
    let mut d = open();
    d.app
        .agent
        .post(&json!({"harness":"Codex","model":"GPT-6.3 Astra",
        "stdin":json!({"request":"Round the bass"}).to_string(),"listening":{}}));
    d.app.agent.started();
    d.app.agent.finished(agent::Finished {
        reply: Some("I set **Bass Synth** to `900 Hz`.\n\n- Softer attack".into()),
        success: Some(true),
        ..Default::default()
    });
    let texts = texts(&mut d);
    assert!(
        texts.iter().any(|t| t == "I set Bass Synth to 900 Hz."),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "Softer attack"), "{texts:?}");
    assert!(texts.iter().all(|t| !t.contains("**") && !t.contains('`')));
}

#[test]
fn replies_stream_in_while_the_harness_works() {
    let mut d = open();
    d.app
        .agent
        .post(&json!({"harness":"Gemini","model":"Gemini 3.8 Flash",
        "stdin":json!({"request":"Widen the chorus"}).to_string(),"listening":{}}));
    d.app.agent.started();
    let step = Some("Listening to the song".into());
    d.app
        .agent
        .streamed(Some("I'll hear the **chorus** first.".into()), None, step);
    let partial = texts(&mut d);
    assert!(
        partial.contains(&"I'll hear the chorus first.".into()),
        "{partial:?}"
    );
    assert!(partial.contains(&"Listening to the song…".into()));
    // Each update replaces the reply so far. The step ends with the run.
    d.app
        .agent
        .streamed(Some("I'll hear the chorus first.\n\nIt".into()), None, None);
    assert!(texts(&mut d).contains(&"It".into()));
    d.app.agent.finished(agent::Finished {
        reply: Some("I'll hear the chorus first.\n\nIt is wider.".into()),
        success: Some(true),
        ..Default::default()
    });
    let done = texts(&mut d);
    assert!(done.contains(&"It is wider.".into()), "{done:?}");
    assert!(!done.iter().any(|t| t.contains("Listening") || t == "It"));
}

// Every text the next frame paints.
fn texts(d: &mut Desktop) -> Vec<String> {
    d.frame_output(vec![], false)
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}
