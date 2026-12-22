//! New songs. A new Playlist song is FL Studio's empty project in track form:
//! one instrument track named Sampler holding an empty Sampler, and Master.
//! A plain score without a Playlist, for the agent and the library, starts
//! empty.
use super::*;
const RATE: u32 = 48000;
/// Like an empty FL Studio project, a new Playlist song starts at 140 BPM,
/// and a plain score at 108 BPM.
const NEW_BPM: u64 = 140;
const PLAIN_BPM: u64 = 108;

pub fn create(path: &Path, cmd: &Value) -> Result<()> {
    music::vacant_workspace(path)?;
    let playlist = cmd["playlist"] != false;
    let bpm = match cmd.get("bpm").filter(|bpm| !bpm.is_null()) {
        Some(bpm) => tempo(bpm)?,
        None => json!(if playlist { NEW_BPM } else { PLAIN_BPM }),
    };
    // The song grows and shrinks with its content. There is no length to set.
    ensure!(
        cmd.get("seconds").is_none() && cmd.get("bars").is_none(),
        "A song has no fixed length. It ends after its last note or clip."
    );
    ensure!(
        cmd.get("demo").is_none(),
        "Philoop has no demo song. Leave out demo."
    );
    let mut score = json!({"tempo":[[0,bpm]],"tracks":{},"takes":{},"clips":{},"regions":{},"instruments":{},"effects":{},"notes":{}});
    if playlist {
        super::arrangement::empty(&mut score)?;
    }
    music::project(
        path,
        json!({"op":"create","rate":RATE,"score":score,"files":{},"shared":true}),
    )?;
    Ok(())
}
