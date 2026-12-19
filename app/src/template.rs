//! New songs and the demo. A new Playlist song is FL Studio's empty
//! project, and the After Hours demo is built in FL Studio's model. A plain
//! score without a Playlist, for the agent and the library, has the four
//! starter voices. All beat positions use Philoop.
use super::*;
const RATE: u32 = 48000;
/// Like an empty FL Studio project, a new Playlist song starts at 140 BPM.
/// The After Hours demo keeps its own tempo, and a plain score 108 BPM.
const NEW_BPM: u64 = 140;
const AFTER_HOURS_BPM: u64 = 120;
const PLAIN_BPM: u64 = 108;

pub fn create(path: &Path, cmd: &Value) -> Result<()> {
    music::vacant_workspace(path)?;
    let demo = cmd["op"] == "demo" || cmd["demo"] == true;
    let playlist = cmd["playlist"] != false;
    ensure!(
        playlist || !demo,
        "The demo, After Hours, is a Playlist song. Leave out playlist:false."
    );
    let bpm = match cmd.get("bpm").filter(|bpm| !bpm.is_null()) {
        Some(bpm) => tempo(bpm)?,
        None => json!(match (playlist, demo) {
            (true, true) => AFTER_HOURS_BPM,
            (true, false) => NEW_BPM,
            (false, _) => PLAIN_BPM,
        }),
    };
    let tempo = json!({"tempo":[[0,bpm]]});
    let beat = |v: f64| music::beat_frame(&tempo, RATE, &json!(v));
    // The song grows and shrinks with its content. There is no length to set.
    ensure!(
        cmd.get("seconds").is_none() && cmd.get("bars").is_none(),
        "A song has no fixed length. It ends after its last note or clip."
    );
    let mut score = json!({"tempo":tempo["tempo"],"tracks":{},"takes":{},"clips":{},"regions":{},"instruments":{},"effects":{},"notes":{}});
    let root = path.parent().unwrap();
    let original = path.with_file_name(format!(
        "{} - original.json",
        path.file_stem().unwrap().to_string_lossy()
    ));
    ensure!(
        original.symlink_metadata().is_err(),
        "Original already exists. Choose another name."
    );
    let media = format!("philoop-{}", Uuid::new_v4().simple());
    let dir = root.join(&media);
    fs::create_dir(&dir)?;
    let mut source = song_file(&dir)?;
    source.write_all(starter::SOURCE.as_bytes())?;
    source.as_file().sync_all()?;
    source.persist_noclobber(dir.join("Starter.rs"))?;
    let mut files = json!({});
    let mut pin = |name: &str| -> Result<()> {
        files[format!("{media}/{name}")] = json!(hash(&dir.join(name))?);
        Ok(())
    };
    // Every song gets Starter.rs, which the built-in voices play. A song
    // keeps its pin only while a voice plays it, so the first built-in
    // voice of an empty song writes and pins a copy of its own.
    pin("Starter.rs")?;
    if playlist && demo {
        for file in super::arrangement::after_hours(&dir, &media, &mut score, beat)? {
            pin(&file)?;
        }
    } else if playlist {
        super::arrangement::empty(&mut score)?;
    } else {
        for (id, voice, name, gain, pan) in [
            ("01", "Keys", "Glass Keys", 0.9, 0.),
            ("02", "Pad", "Velvet Pad", 0.72, -0.12),
            ("03", "Bass", "Sub Bass", 0.84, 0.),
            ("04", "Pluck", "Ripple Arp", 0.8, 0.18),
        ] {
            score["tracks"][if id == "01" { "backing" } else { id }] =
                json!({"name":name,"instruments":[id],"gain":gain,"pan":pan});
            score["instruments"][id] = json!({"op":"native","source":format!("{media}/Starter.rs"),"params":{"voice":voice,"delay":beat(0.75)?}});
        }
    }
    let view = music::project(
        path,
        json!({"op":"create","rate":RATE,"score":score,"files":files,"shared":true}),
    )?;
    publish_song(path, field(&view, "token")?, &original)?;
    Ok(())
}
