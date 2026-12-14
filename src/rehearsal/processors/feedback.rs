//! Deterministically deliver real authoring replies together with Escape
//! and a native Close, without relying on export or disk speed.
use super::*;

fn new_song() -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    request(
        &mut Desk::default(),
        json!({"op":"new","seconds":1,"path":dir.path().join("test.sqlite")}),
    );
    desktop(dir)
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

#[test]
fn failed_export_survives_source_and_another_failure_in_one_frame() {
    let mut d = new_song();
    let path = d.dir.path().join("occupied.wav");
    fs::write(&path, b"original").unwrap();
    d.app.probes.wav_path = Some(path.clone());
    d.key(Key::E, Modifiers::COMMAND);
    assert!(d.app.exporting);
    let version = d.dir.path().join("occupied.json");
    fs::write(&version, b"previous version").unwrap();
    d.app.send(json!({"op":"publish","path":version}));
    d.app.send(json!({"op":"source"}));
    batch(&mut d, 3);
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("WAV export failed")));
    assert!(!d.app.status.contains("Exporting"));
    assert!(d.draw_frame(vec![], true));
    d.frame(escape());
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save version failed")));
    assert!(d.draw_frame(escape(), true));
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save version failed")));
    d.frame(escape());
    assert!(d.app.dialog == Dialog::Sources);
    assert!(!d.app.bench.source.is_empty());
    assert_eq!(fs::read(path).unwrap(), b"original");
    assert_eq!(fs::read(version).unwrap(), b"previous version");
}

#[test]
fn failed_save_and_draft_cannot_be_dismissed_by_prior_input() {
    let mut d = new_song();
    let path = d.dir.path().join("occupied.json");
    fs::write(&path, b"original").unwrap();
    d.app.send(json!({"op":"publish","path":path}));
    batch(&mut d, 1);
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("Save version failed")));
    assert_eq!(fs::read(path).unwrap(), b"original");
    d.frame(escape());
    d.app.send(json!({"op":"source"}));
    d.saved();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.python_instrument.unwrap().center());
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
