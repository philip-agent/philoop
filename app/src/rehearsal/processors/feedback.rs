//! Deterministically deliver real authoring replies together with Escape
//! and a native Close, without relying on export or disk speed.
use super::*;

/// A new song with a lowpass on Master, which Sound source and controls
/// shows.
fn new_song() -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    let mut agent = Desk::default();
    let new = request(
        &mut agent,
        json!({"op":"new","path":dir.path().join("test.sqlite")}),
    );
    request(
        &mut agent,
        json!({"op":"add_effect","token":new["token"],"insert":"master","kind":"lowpass"}),
    );
    desktop(dir)
}

/// Clicks each label in turn where the next frame paints it, as a hand
/// opens a menu and picks an item.
fn click_texts(d: &mut Desktop, labels: &[&str]) {
    for label in labels {
        for _ in 0..4 {
            d.frame(vec![]);
        }
        let at = d
            .frame_output(vec![], false)
            .shapes
            .into_iter()
            .find_map(|s| match s.shape {
                Shape::Text(t) if t.galley.text().starts_with(label) => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        d.click(at);
    }
}

fn batch(d: &mut Desktop, n: usize) {
    let (send, events) = std::sync::mpsc::channel();
    for _ in 0..n {
        let result = d
            .app
            .bridge
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        send.send(result).unwrap();
    }
    let original = std::mem::replace(&mut d.app.bridge.events, events);
    assert!(d.draw_frame(escape(), true));
    d.app.bridge.events = original;
    assert!(!d.app.bridge.unsettled() && !d.app.exporting && !d.app.bench.busy);
}

fn escape() -> Vec<Input> {
    [true, false]
        .map(|pressed| Input::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .to_vec()
}

// Read what the musician sees in the toolbar's hint bar, under the menus.
fn footer(d: &mut Desktop) -> String {
    d.frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|s| match s.shape {
            Shape::Text(t) if (32.0..64.).contains(&t.pos.y) && (13.0..16.).contains(&t.pos.x) => {
                Some(t.galley.text().to_owned())
            }
            _ => None,
        })
        .expect("missing hint bar")
}

// Withhold real results until Close has been deferred, then release up to
// one frame's worth at a time. No more input until the wait has cleared.
fn finish_after_close(d: &mut Desktop, count: usize, close: impl FnOnce(&mut Desktop) -> bool) {
    let (send, events) = std::sync::mpsc::channel();
    let original = std::mem::replace(&mut d.app.bridge.events, events);
    assert!(close(d));
    for start in (0..count).step_by(8) {
        assert!(d.app.closing && d.app.bridge.unsettled());
        let waiting = footer(d);
        assert!(waiting.starts_with("Waiting for"), "{waiting}");
        if d.app.bench.busy {
            assert!(waiting.contains("sound request"), "{waiting}");
        }
        for _ in start..(start + 8).min(count) {
            send.send(original.recv_timeout(Duration::from_secs(10)).unwrap())
                .unwrap();
        }
        d.frame(vec![]);
    }
    d.app.bridge.events = original;
    assert!(!d.app.closing && !d.app.close_pending());
    let idle = footer(d);
    assert!(
        !idle.contains("Waiting") && !idle.contains("Close again"),
        "{idle}"
    );
    assert_eq!(idle, d.app.status);
}

#[test]
fn close_during_read_only_source_preserves_completed_save_path() {
    let mut d = new_song();
    let path = d.dir.path().join("copy.sqlite");
    d.app
        .send(json!({"op":"save_song","path":path,"overwrite":false}));
    finish_after_close(&mut d, 1, |d| d.draw_frame(vec![], true));
    let saved = footer(&mut d);
    assert!(path.exists() && saved.contains("copy.sqlite"), "{saved}");
    d.app.send(json!({"op":"source"}));
    finish_after_close(&mut d, 1, |d| d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Sources);
    d.frame(escape());
    assert_eq!(footer(&mut d), saved);
    assert!(!d.draw_frame(vec![], true));
}

#[test]
fn close_during_failed_save_or_multiple_reply_batches() {
    for count in [1, 11] {
        let mut d = new_song();
        let path = d.dir.path().join("occupied.sqlite");
        fs::write(&path, b"original").unwrap();
        let mut expected = Vec::new();
        for i in 0..count {
            if count == 1 || i % 2 == 1 {
                d.app
                    .send(json!({"op":"save_song","path":path,"overwrite":false}));
                expected.push("Save song failed");
            } else {
                d.app
                    .send(json!({"op":"section","name":"missing","remove":true}));
                expected.push("Section missing");
            }
        }
        if count > 1 {
            d.app.send(json!({"op":"source"}));
        }
        finish_after_close(&mut d, count + usize::from(count > 1), |d| {
            d.draw_frame(vec![], true)
        });
        for &message in &expected {
            assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains(message)));
            d.frame(vec![]);
            d.frame(escape());
        }
        if count > 1 {
            assert!(d.app.dialog == Dialog::Sources);
            d.frame(escape());
        }
        assert!(d.app.dialog == Dialog::None);
        assert_eq!(footer(&mut d), *expected.last().unwrap());
        assert_eq!(fs::read(path).unwrap(), b"original");
        assert!(!d.draw_frame(vec![], true));
    }
}

/// A C++ insert draft on Master, its build released as the window closes.
fn failed_draft_on_close(text: &str) {
    let mut d = new_song();
    let token = d.app.song.as_ref().unwrap().token.clone();
    d.app.send(json!({"op":"source"}));
    d.saved();
    click_texts(&mut d, &["More insert drafts", "Lift (C++)"]);
    d.app.bench.source = text.into();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let build = d.app.bench.save.unwrap().center();
    d.motion(build);
    d.button(build, true);
    finish_after_close(&mut d, 1, |d| d.close_and_release(build));
    assert!(d.app.dialog == Dialog::Sources);
    assert!(
        d.app.bench.error.contains("Draft retained"),
        "{}",
        d.app.bench.error
    );
    if !text.is_empty() {
        assert!(
            d.app.bench.error.contains("error:"),
            "{}",
            d.app.bench.error
        );
    }
    assert_eq!(d.app.bench.source, text);
    assert_eq!(d.app.song.as_ref().unwrap().token, token);
    d.frame(escape());
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(footer(&mut d), "Sound change failed");
    assert!(!d.draw_frame(vec![], true));
}

#[test]
fn close_on_empty_draft_release_clears_the_wait() {
    failed_draft_on_close("");
}

#[test]
#[ignore = "compile a deliberately malformed C++ fixture with approved tools"]
fn close_on_failed_compile_release_clears_the_wait() {
    failed_draft_on_close("this is a malformed C++ draft");
}

#[test]
fn failed_export_survives_source_and_another_failure_in_one_frame() {
    let mut d = new_song();
    let path = d.dir.path().join("occupied.wav");
    fs::write(&path, b"original").unwrap();
    d.export_wav(path.clone());
    assert!(d.app.exporting);
    let occupied = d.dir.path().join("occupied.sqlite");
    fs::write(&occupied, b"previous song").unwrap();
    d.app
        .send(json!({"op":"save_song","path":occupied,"overwrite":false}));
    d.app.send(json!({"op":"source"}));
    batch(&mut d, 3);
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("WAV export failed")));
    assert!(!d.app.status.contains("Exporting"));
    assert!(d.draw_frame(vec![], true));
    d.frame(escape());
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save song failed")));
    assert!(d.draw_frame(escape(), true));
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save song failed")));
    d.frame(escape());
    assert!(d.app.dialog == Dialog::Sources);
    assert!(!d.app.bench.source.is_empty());
    assert_eq!(fs::read(path).unwrap(), b"original");
    assert_eq!(fs::read(occupied).unwrap(), b"previous song");
}

#[test]
fn failed_save_and_draft_cannot_be_dismissed_by_prior_input() {
    let mut d = new_song();
    let path = d.dir.path().join("occupied.sqlite");
    fs::write(&path, b"original").unwrap();
    d.app
        .send(json!({"op":"save_song","path":path,"overwrite":false}));
    batch(&mut d, 1);
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save song failed")));
    assert_eq!(fs::read(path).unwrap(), b"original");
    d.frame(escape());
    d.app.send(json!({"op":"source"}));
    d.saved();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.python_insert.unwrap().center());
    d.app.bench.source.clear();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.save.unwrap().center());
    batch(&mut d, 1);
    assert!(d.app.dialog == Dialog::Sources);
    assert!(d.app.bench.error.contains("Draft retained"));
    assert!(d.app.bench.source.is_empty());
    d.frame(escape());
    assert!(d.app.dialog == Dialog::None);
    assert!(!d.draw_frame(vec![], true));
}
