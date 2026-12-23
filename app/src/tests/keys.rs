use super::*;
use std::sync::mpsc::{channel, Receiver, Sender};

fn intercept(d: &mut Desktop) -> (Sender<session::Update>, Receiver<session::Update>) {
    let (tx, rx) = channel();
    let own = std::mem::replace(&mut d.app.control.as_mut().unwrap().events, rx);
    (tx, own)
}
fn resume(d: &mut Desktop, own: Receiver<session::Update>) {
    d.app.control.as_mut().unwrap().events = own;
}
fn report(d: &mut Desktop, stand_in: &Sender<session::Update>, missed: u64) {
    let control = d.app.control.as_ref().unwrap();
    stand_in
        .send(session::Update {
            generation: control.generation,
            serial: control.received,
            playback_epoch: Some(control.epoch()),
            status: json!({"playing":true,"realtime":true,"pending":0,"missed":missed}),
            ..Default::default()
        })
        .unwrap();
    d.app.receive();
}

#[test]
fn each_playback_counts_only_its_own_dropouts() {
    let mut d = Desktop::open("0", Output::Manual);
    d.space();
    d.wait(|a| a.playing());
    d.pull(128);
    let (stand_in, own) = intercept(&mut d);
    report(&mut d, &stand_in, 0);
    assert_eq!(d.app.status, "Playing");
    report(&mut d, &stand_in, 1);
    assert_eq!(d.app.status, "Playing · 1 dropout");
    d.space();
    assert!(!d.app.playing());
    resume(&mut d, own);
    let (stand_in, own) = intercept(&mut d);
    d.space();
    d.wait(|a| a.playing());
    report(&mut d, &stand_in, 1);
    assert_eq!(d.app.status, "Playing");
    report(&mut d, &stand_in, 2);
    assert_eq!(d.app.status, "Playing · 1 dropout");
    d.space();
    assert!(!d.app.playing());
    d.space();
    d.wait(|a| a.playing());
    report(&mut d, &stand_in, 2);
    assert_eq!(d.app.status, "Playing");
    d.space();
    resume(&mut d, own);
}
