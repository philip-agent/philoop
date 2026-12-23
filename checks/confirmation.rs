use super::*;
use std::io::{self, Write};

fn release_fader(d: &mut Desktop) -> Duration {
    d.saved();
    let token = pages::token(d);
    let (id, revision) = token.rsplit_once('.').unwrap();
    let next = revision.parse::<u64>().unwrap() + 1;
    let gain = if next % 2 == 1 { 0.5 } else { 0.75 };
    d.grab();
    d.ride("backing", gain);
    d.pull(128);

    let start = Instant::now();
    d.let_go("backing", gain);
    while d.app.pending() || d.app.reloading || d.app.bridge.unsettled() {
        d.frame(vec![]);
        d.check();
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "Fader edit did not settle: {}",
            d.app.status
        );
        thread::sleep(Duration::from_millis(2));
    }
    let elapsed = start.elapsed();
    d.check();
    assert!(d.app.unconfirmed.is_empty());
    assert_eq!(pages::token(d), format!("{id}.{next}"));
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, gain as f32);
    fixtures::verify_gain(&d.workspace(), gain, &next.to_string());
    elapsed
}

#[test]
#[ignore = "paired desktop measurements driven by cargo xtask verify"]
fn desktop_edit_confirmation() {
    if std::env::var_os("PHILOOP_PAIRED_EDITS").is_some() {
        run_edits(io::stdin().lines().map(|line| line.unwrap()));
    } else {
        run_edits(["1000", "10000", "50000"].map(String::from));
    }
}

fn run_edits(sizes: impl IntoIterator<Item = String>) {
    let mut current_size = String::new();
    let mut desktop = None;
    println!();
    for size in sizes {
        assert!(matches!(size.as_str(), "1000" | "10000" | "50000"));
        if size != current_size {
            drop(desktop.take());
            let mut d = Desktop::open(&size, Output::Manual);
            d.app.set_range(Some([0, 4096]));
            d.space();
            d.pull(128);
            desktop = Some(d);
            current_size = size;
        }
        let elapsed = release_fader(desktop.as_mut().unwrap());
        println!(
            "confirmed {current_size} {:.6}",
            elapsed.as_secs_f64() * 1000.
        );
        io::stdout().flush().unwrap();
    }
}
