//! Input can arrive faster than either the desktop frame or the session owner.
use super::*;
use std::sync::mpsc::{channel, Receiver, Sender};

fn taps(keys: &[(Key, Modifiers)]) -> Vec<Input> {
    keys.iter()
        .flat_map(|&(key, modifiers)| {
            [true, false].map(|pressed| Input::Key {
                key,
                pressed,
                modifiers,
                physical_key: Some(key),
                repeat: false,
            })
        })
        .collect()
}

fn selected() -> Desktop {
    let mut d = Desktop::open("0", Output::Manual);
    d.click(d.app.probes.note);
    assert!(d.app.canvas.ids.contains("hit"));
    d
}

fn listening() -> Desktop {
    let mut d = selected();
    d.click(d.app.probes.headphones);
    assert!(d.app.pitches);
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
    d
}

fn stopped(d: &mut Desktop) {
    d.inspect(|_| ());
    d.frame(vec![]);
    assert!(d.pull(128).iter().all(|frame| *frame == [0.; 2]));
    d.saved();
    assert!(d.pull(9600).iter().all(|frame| *frame == [0.; 2]));
    assert_eq!(d.status()["playing"], false);
    assert!(!d.app.playing);
    assert_eq!(d.app.status, "Stopped");
    assert_eq!(d.app.position, 0);
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["value"]["pitch"].clone()),
        61
    );
}

fn stop_around_reply(button: bool, before: bool) {
    let mut d = listening();
    let gate = before.then(|| d.pause_control());
    d.key(Key::ArrowUp, Modifiers::NONE);
    if !before {
        // FIFO barrier. The response is ready but no frame has read it.
        d.inspect(|_| ());
    }
    if button {
        let p = d.app.play_rect.center();
        d.button(p, true);
        d.button(p, false);
    } else {
        d.space();
    }
    if let Some(resume) = gate {
        resume.send(()).unwrap();
    }
    stopped(&mut d);
    // A new keypress is still allowed to audition a reference while stopped.
    d.key(Key::A, Modifiers::NONE);
    assert!(d.pull(128).iter().any(|a| a[0].abs() > 0.01));
    let path = d.dir.path().join("test.sqlite");
    d.app.send(json!({"op":"open","path":path}));
    d.wait(|app| !app.opening());
    assert!(d.status()["token"].as_str().unwrap().ends_with(".1"));
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["value"]["pitch"].clone()),
        61
    );
}

#[test]
fn space_before_pitch_reply() {
    stop_around_reply(false, true);
}
#[test]
fn space_after_pitch_reply() {
    stop_around_reply(false, false);
}
#[test]
fn button_before_pitch_reply() {
    stop_around_reply(true, true);
}
#[test]
fn button_after_pitch_reply() {
    stop_around_reply(true, false);
}

#[test]
fn pitch_and_stop_in_the_same_input_batch() {
    let mut d = listening();
    d.frame(taps(&[
        (Key::ArrowUp, Modifiers::NONE),
        (Key::Space, Modifiers::NONE),
    ]));
    stopped(&mut d);
}

#[test]
fn stop_invalidates_a_queued_reference_without_losing_the_nudge() {
    let mut d = listening();
    d.space();
    assert!(d.pull(128).iter().all(|frame| *frame == [0.; 2]));
    let gate = d.pause_control();
    // The adjustment really did request a tone. Stop must invalidate both
    // that request and the pending song start, but still save the note.
    d.key(Key::ArrowUp, Modifiers::NONE);
    d.space();
    d.space();
    gate.send(()).unwrap();
    stopped(&mut d);
}

#[test]
fn arrow_repeat_is_a_step_and_release_is_not() {
    let mut d = selected();
    let mut events = taps(&[(Key::ArrowRight, Modifiers::NONE)]);
    events.insert(
        1,
        Input::Key {
            key: Key::ArrowRight,
            physical_key: Some(Key::ArrowRight),
            pressed: true,
            repeat: true,
            modifiers: Modifiers::SHIFT,
        },
    );
    d.frame(events);
    d.saved();
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["span"][0].clone()),
        24481
    );
    assert!(d.status()["token"].as_str().unwrap().ends_with(".2"));
}

#[test]
fn batched_keys_keep_each_press_modifier_and_direction() {
    let mut d = selected();
    let gate = d.pause_control();
    d.frame(taps(&[(Key::ArrowRight, Modifiers::NONE); 3]));
    gate.send(()).unwrap();
    d.saved();
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["span"][0].clone()),
        24003
    );
    d.frame(taps(&[
        (Key::ArrowRight, Modifiers::COMMAND),
        (Key::ArrowLeft, Modifiers::NONE),
        (Key::ArrowRight, Modifiers::SHIFT),
        (Key::ArrowUp, Modifiers::NONE),
        (Key::ArrowDown, Modifiers::NONE),
        (Key::ArrowUp, Modifiers::NONE),
    ]));
    d.saved();
    let note = d.inspect(|s| s.object("notes", "hit"));
    assert_eq!(note["span"][0], 24482);
    assert_eq!(note["value"]["pitch"], 61);
    assert!(note["value"]["span"][0]["beat"].is_string());
    assert!(d.status()["token"].as_str().unwrap().ends_with(".8"));

    d.click(d.app.probes.clip);
    d.frame(taps(&[
        (Key::ArrowLeft, Modifiers::NONE),
        (Key::ArrowRight, Modifiers::SHIFT),
        (Key::ArrowLeft, Modifiers::SHIFT),
        (Key::ArrowLeft, Modifiers::SHIFT),
        (Key::ArrowRight, Modifiers::NONE),
    ]));
    d.saved();
    assert_eq!(
        d.inspect(|s| s.object("clips", "moving")["span"][0].clone()),
        1
    );
}

/// Deliver status from a stand-in for the session, which can report
/// dropouts. The session's own updates wait until `resume`.
fn intercept(d: &mut Desktop) -> (Sender<session::Update>, Receiver<session::Update>) {
    let (tx, rx) = channel();
    let own = std::mem::replace(&mut d.app.control.as_mut().unwrap().events, rx);
    (tx, own)
}
fn resume(d: &mut Desktop, own: Receiver<session::Update>) {
    d.app.control.as_mut().unwrap().events = own;
}
/// The session's status during this playback, with its dropout count since
/// the audio route opened.
fn report(d: &mut Desktop, stand_in: &Sender<session::Update>, missed: u64) {
    let control = d.app.control.as_ref().unwrap();
    stand_in
        .send(session::Update {
            generation: control.generation,
            serial: control.received,
            transport: Some(control.epoch()),
            status: json!({"playing":true,"realtime":true,"pending":0,"missed":missed}),
            ..Default::default()
        })
        .unwrap();
    d.app.receive();
}

#[test]
fn each_playback_counts_only_its_own_dropouts() {
    let mut d = selected();
    d.space();
    d.wait(|a| a.playing && !a.control.as_ref().unwrap().preparing());
    d.pull(128);
    let (stand_in, own) = intercept(&mut d);
    report(&mut d, &stand_in, 0);
    assert_eq!(d.app.status, "Playing");
    report(&mut d, &stand_in, 1);
    assert_eq!(d.app.status, "Playing · 1 dropout");
    // Drag the playhead along the ruler, and nudge the selected note up
    // while that start is still being prepared. The nudge stops playback.
    let gate = d.pause_control();
    let field = d.app.probes.field;
    let from = field.left_top() + vec2(field.width() / 48., 14.);
    let to = from + vec2(field.width() / 48., 0.);
    d.button(from, true);
    d.motion(to);
    d.button(to, false);
    assert!(d.app.control.as_ref().unwrap().preparing());
    d.key(Key::ArrowUp, Modifiers::NONE);
    assert!(!d.app.playing);
    gate.send(()).unwrap();
    resume(&mut d, own);
    d.saved();
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["value"]["pitch"].clone()),
        61
    );
    // Space plays again. The session's count still holds the dropout from
    // before, but this playback has heard none.
    let (stand_in, own) = intercept(&mut d);
    d.space();
    d.wait(|a| a.playing && !a.control.as_ref().unwrap().preparing());
    report(&mut d, &stand_in, 1);
    assert_eq!(d.app.status, "Playing");
    report(&mut d, &stand_in, 2);
    assert_eq!(d.app.status, "Playing · 1 dropout");
    // A playback after an ordinary Stop starts its count again too.
    d.space();
    assert!(!d.app.playing);
    d.space();
    d.wait(|a| a.playing && !a.control.as_ref().unwrap().preparing());
    report(&mut d, &stand_in, 2);
    assert_eq!(d.app.status, "Playing");
    d.space();
    resume(&mut d, own);
}

#[test]
fn stopped_nudge_auditions_only_when_originally_requested() {
    let mut d = selected();
    d.space();
    assert_eq!(d.pull(128)[0][0], 0.25);
    d.space();
    d.pull(128);
    let gate = d.pause_control();
    d.key(Key::ArrowUp, Modifiers::NONE);
    d.click(d.app.probes.headphones);
    gate.send(()).unwrap();
    d.saved();
    assert!(d.pull(9600).iter().all(|frame| *frame == [0.; 2]));
    assert_eq!(d.status()["playing"], false);
    d.key(Key::ArrowUp, Modifiers::NONE);
    d.saved();
    assert!(d.pull(128).iter().any(|a| a[0].abs() > 0.01));
    assert_eq!(
        d.inspect(|s| s.object("notes", "hit")["value"]["pitch"].clone()),
        62
    );
}
