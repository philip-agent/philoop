//! File-only artist and agent regressions, with no compiler or output device.
mod fixture;

use anyhow::Result;
use philoop::{
    harness,
    listen::{self, Listener},
    Desk,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

/// A song at least `seconds` long. A section holds it open like any content.
fn song(root: &Path, seconds: u64) -> Result<(Desk, Value)> {
    let mut desk = Desk::default();
    let mut opened = desk.request(
        &json!({"op":"new","playlist":false,"bpm":120,"path":root.join("song.sqlite")}),
        false,
    )?;
    if seconds * 48000 > opened["frames"].as_u64().unwrap() {
        opened = desk.request(
            &json!({"op":"section","token":opened["token"],"name":"Length","span":[0,seconds * 48000]}),
            false,
        )?;
    }
    Ok((desk, opened))
}
fn meta(v: &Value, n: usize) -> Value {
    serde_json::from_str(v["content"][n]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn rejects_wrong_destination_and_keeps_the_open_workspace() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 1)?;
    let entries = || fs::read_dir(root).unwrap().count();
    let n = entries();
    for name in ["song.sqlite", "bad.wav", "missing.sqlite"] {
        let op = if name == "missing.sqlite" {
            "open"
        } else {
            "new"
        };
        assert!(d
            .request(&json!({"op":op,"path":root.join(name)}), false)
            .is_err());
        assert_eq!(entries(), n);
        assert_eq!(
            d.request(&json!({"op":"inspect"}), false)?["token"],
            v["token"]
        );
    }
    for action in [
        "play",
        "run_harness",
        "commit",
        "audition",
        "listen_device",
        "install_harness",
    ] {
        assert!(d
            .request(&json!({"op":action,"token":v["token"]}), false)
            .is_err());
    }
    Ok(())
}

#[test]
fn save_workspace_is_independent_and_preserves_pins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, empty) = song(root, 2)?;
    assert_eq!(empty["frames"], 96000);
    assert_eq!(empty["score"]["regions"], json!({}));
    assert_eq!(empty["files"], json!({}));
    let original = d.path()?.to_owned();
    // A recording is the song's one pinned file.
    let tap = root.join("tap.wav");
    fixture::write_sound(&tap, "Hat")?;
    let v = d.request(
        &json!({"op":"import","token":empty["token"],"path":tap,"start":0}),
        false,
    )?;
    let pins = v["files"].as_object().unwrap();
    assert_eq!(pins.len(), 1);
    for (name, pin) in pins {
        assert_eq!(philoop::hash(&root.join(name))?, *pin);
    }
    let a = d.request(
        &json!({"op":"section","token":v["token"],"name":"Late","span":[16000,49000]}),
        false,
    )?;
    let b = d.request(
        &json!({"op":"section","token":a["token"],"name":"Early","span":[0,17000]}),
        false,
    )?;
    let dest = tempfile::tempdir()?;
    let alt_path = dest.path().join("alternate.sqlite");
    philoop::untitled::save(&original, &alt_path, false)?;
    let alt = d.request(&json!({"op":"open","path":alt_path}), false)?;
    assert_eq!(alt["score"], b["score"]);
    assert_eq!(alt["files"], v["files"]);
    d.request(&json!({"op":"edit","token":alt["token"],"edits":[{"path":["tracks","backing","pan"],"value":0.9}]}),false)?;
    assert_eq!(philoop::snapshot(&original, None)?["score"], b["score"]);
    assert!(d
        .request(
            &json!({"op":"section","token":alt["token"],"name":"Early","remove":true}),
            false
        )
        .is_err());
    Ok(())
}

#[test]
fn malformed_media_leave_no_private_copy_or_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 1)?;
    let mut truncated = listen::wav(48000, &[[0.; 2]; 256], false)?;
    truncated.truncate(truncated.len() - 9);
    let mut invalid = listen::wav(48000, &[[0.; 2]; 256], false)?;
    let n = invalid.len();
    invalid[n - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
    let path = root.join("input.wav");
    for data in [
        b"not audio".to_vec(),
        truncated,
        invalid,
        listen::wav(24000, &[[0.; 2]; 16], true)?,
    ] {
        fs::write(&path, &data)?;
        let files = || {
            fs::read_dir(root)
                .unwrap()
                .map(|p| p.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let before = files();
        assert!(d
            .request(
                &json!({"op":"import","path":path,"token":v["token"],"start":0}),
                false
            )
            .is_err());
        assert_eq!(fs::read(&path)?, data);
        assert_eq!(files(), before);
        assert_eq!(philoop::snapshot(d.path()?, None)?["token"], v["token"]);
    }
    Ok(())
}

#[test]
fn handoff_is_literal_checked_and_non_overwriting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 1)?;
    let saved = d.request(
        &json!({"op":"section","name":"Bridge","span":[200,900],"token":v["token"]}),
        false,
    )?;
    let out = root.join("suggestion.json");
    let cmd = json!({"op":"handoff","path":out,"token":saved["token"],"regions":["Bridge","Bridge"],"text":"  \"keep\" &\n $music "});
    d.request(&cmd, false)?;
    let bytes = fs::read(&out)?;
    let mut task: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(task["request"], cmd["text"]);
    assert!(task.get("listening").is_none());
    let approved = d.path()?.to_owned();
    assert!(!root.join("suggestion.song.json").exists());
    harness::verify_request(&approved, &task)?;
    assert_eq!(task["spans"], json!([[200, 900], [200, 900]]));
    task["spans"][0][0] = json!(0);
    assert!(harness::verify_request(&approved, &task).is_err());
    assert!(d.request(&cmd, false).is_err());
    assert_eq!(bytes, fs::read(out)?);
    Ok(())
}

#[test]
fn free_preview_matches_export_and_never_overwrites() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 1)?;
    assert!(!root.join("song - original.json").exists());
    let tone = root.join("tone.wav");
    fixture::write_sound(&tone, "Keys")?;
    let changed = d.request(
        &json!({"op":"import","token":v["token"],"path":tone,"start":0}),
        false,
    )?;
    let span = json!([2489, 7201]);
    let preview = d.preview(changed["token"].as_str().unwrap(), &span)?;
    assert!(preview.iter().flatten().any(|v| v.abs() > 0.05));
    assert!(d.preview(v["token"].as_str().unwrap(), &span).is_err());
    let out = root.join("portion.wav");
    let cmd =
        json!({"op":"export","regions":[span],"path":out,"token":changed["token"],"tail":"cut"});
    d.request(&cmd, false)?;
    let saved = fs::read(&out)?;
    let exported = hound::WavReader::new(std::io::Cursor::new(&saved))?
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        exported,
        preview.iter().flatten().copied().collect::<Vec<_>>()
    );
    assert!(d.request(&cmd, false).is_err());
    assert_eq!(fs::read(out)?, saved);
    Ok(())
}

#[test]
fn visits_short_windows_and_duration_limits_are_checked_before_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (d, v) = song(dir.path(), 16)?;
    let mut l = Listener::new(
        d.path()?,
        &v,
        json!([[80, 90], [0, 768000], [80, 90]]),
        Default::default(),
    );
    for bad in [
        json!({"visit":0}),
        json!({"visit":4}),
        json!({"start":79}),
        json!({"stop":89}),
        json!({"visit":2,"start":0,"stop":100}),
        json!({"visit":2,"stop":720001}),
        json!({"windows":[]}),
        json!({"windows":[{"start":81,"stop":82},{"start":79,"stop":80}]}),
        json!({"windows":[{"visit":2,"start":0,"stop":360001},{"visit":2,"start":0,"stop":360001}]}),
        json!({"windows":vec![json!({"start":80,"stop":81});65]}),
        json!({"expected_token":"expired"}),
        json!({"windows":[{"note":"n","clip":"n","after":8}]}),
    ] {
        assert!(l.call(&bad, None, None).is_err(), "{bad}");
    }
    let (a, stat) = l.call(&json!({"visit":3}), None, None)?;
    assert_eq!(meta(&a, 0)["frames"], json!([80, 90]));
    assert_eq!(stat["count"], 1);
    let q =
        json!({"windows":[{"start":82,"stop":83},{"start":80,"stop":84},{"start":82,"stop":83}]});
    let (b, stat) = l.call(&q, None, None)?;
    assert_eq!(stat["excerpts"], 3);
    assert_eq!(b["content"][1], b["content"][5]);
    assert_eq!(meta(&b, 2)["frames"], json!([80, 84]));
    Ok(())
}

/// A clip on a beat, a clip on a frame and a fixed window each follow
/// their own edits.
#[test]
fn clip_and_fixed_windows_follow_distinct_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut d, v) = song(dir.path(), 2)?;
    let input = dir.path().join("tap.wav");
    fs::write(&input, listen::wav(48000, &[[0.25, -0.25]; 500], false)?)?;
    let imported = d.request(
        &json!({"op":"import","token":v["token"],"path":input,"start":320}),
        false,
    )?;
    let id = imported["score"]["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    // The same recording again from beat 1 to beat 2, which moves with the
    // tempo.
    let mut beat = imported["score"]["clips"][id].clone();
    beat["span"] = json!([{"beat":1},{"beat":2}]);
    let original = d.request(
        &json!({"op":"edit","token":imported["token"],"edits":[
            {"path":["clips","beat"],"value":beat}]}),
        false,
    )?;
    let mut l = Listener::new(
        d.path()?,
        &original,
        json!([[0, 96000]]),
        Default::default(),
    );
    let mut stale = Listener::new(
        d.path()?,
        &original,
        json!([[0, 96000]]),
        Default::default(),
    );
    let args = json!({"windows":[{"clip":"beat","after":128},{"clip":id,"before":20,"after":100},{"start":320,"stop":420}]});
    let (a, _) = l.call(&args, None, None)?;
    assert_eq!(meta(&a, 0)["frames"], json!([24000, 24128]));
    let updated = d.request(
        &json!({"op":"edit","token":original["token"],"edits":[
 {"path":["tempo"],"value":[[0,100]]},{"path":["clips",id,"span"],"value":[4500,5000]}]}),
        false,
    )?;
    assert!(stale.call(&args, None, None).is_err());
    assert!(l.call(&args, None, original["token"].as_str()).is_err());
    let (b, stat) = l.call(&args, None, None)?;
    assert_eq!(stat["pairs"], 3);
    assert_eq!(meta(&b, 0)["frames"], json!([28800, 28928]));
    assert_eq!(meta(&b, 3)["original_frames"], json!([300, 420]));
    assert_eq!(meta(&b, 3)["frames"], json!([4480, 4600]));
    assert_eq!(meta(&b, 6)["frames"], json!([320, 420]));
    assert_eq!(a["content"][5], b["content"][7]);
    assert_ne!(b["content"][7], b["content"][8]);
    d.request(
        &json!({"op":"edit","token":updated["token"],"edits":[{"path":["clips",id]}]}),
        false,
    )?;
    let (c, stat) = l.call(&args, None, None)?;
    assert_eq!(stat["missing"], 1);
    assert_eq!(meta(&c, 3)["audio"], json!([]));
    assert_eq!(stat["pairs"], 2);
    Ok(())
}

#[test]
fn workspaces_and_required_assets_inherit_sibling_access() -> Result<()> {
    // Run with two real umasks without changing any sibling test's process.
    #[cfg(unix)]
    if std::env::var_os("PHILOOP_TEST_MASK").is_none() {
        for mask in ["0002", "0077"] {
            let status = std::process::Command::new("/bin/sh")
                .env("PHILOOP_TEST_MASK", mask)
                .args(["-c", r#"umask "$PHILOOP_TEST_MASK" && exec "$@""#, "sh"])
                .arg(std::env::current_exe()?)
                .args([
                    "--exact",
                    "workspaces_and_required_assets_inherit_sibling_access",
                ])
                .status()?;
            assert!(status.success(), "umask {mask}");
        }
        return Ok(());
    }
    for playlist in [false, true] {
        verify_sibling_access(playlist)?;
    }
    Ok(())
}

fn verify_sibling_access(playlist: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("sibling.txt"), b"")?;
    let mut d = Desk::default();
    // The test song with its media, or an empty plain score whose only
    // media is the recording below.
    let path = root.join("song.sqlite");
    let created = if playlist {
        fixture::create(&path)?;
        d.request(&json!({"op":"open","path":path}), false)?
    } else {
        d.request(&json!({"op":"new","playlist":false,"path":path}), false)?
    };
    let input = tempfile::NamedTempFile::new_in(root)?;
    fs::write(input.path(), listen::wav(48000, &[[0.125; 2]; 500], false)?)?;
    let before = input.as_file().metadata()?.permissions();
    let _v = d.request(
        &json!({"op":"import","path":input.path(),"token":created["token"],"start":240}),
        false,
    )?;
    assert_eq!(input.as_file().metadata()?.permissions(), before);
    drop(input);
    let copy_dir = tempfile::tempdir()?;
    fs::write(copy_dir.path().join("sibling.txt"), b"")?;
    let copy = copy_dir.path().join("copy.sqlite");
    philoop::untitled::save(&root.join("song.sqlite"), &copy, false)?;
    for (folder, path) in [(root, root.join("song.sqlite")), (copy_dir.path(), copy)] {
        let current = philoop::snapshot(&path, None)?;
        let db = rusqlite::Connection::open(&path)?;
        let mut files = vec![path.clone()];
        files.extend(
            current["files"]
                .as_object()
                .unwrap()
                .keys()
                .map(|s| folder.join(s)),
        );
        // Exercise creation of the SQLite journal, then a separate writer.
        db.execute_batch("BEGIN IMMEDIATE; CREATE TABLE journal_probe(x);")?;
        files.push(path.with_extension("sqlite-journal"));
        for file in files {
            assert!(file.is_file(), "{file:?}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
                let sibling = file.with_file_name("sibling.txt");
                if !sibling.exists() {
                    fs::File::create_new(&sibling)?;
                }
                assert_eq!(mode(&file), mode(&sibling), "{file:?}");
            }
        }
        db.execute_batch("ROLLBACK")?;
        drop(db);
        let other = philoop_music::project(
            &path,
            json!({"op":"edit","actor":"other","expected":current["token"],
            "edits":[{"path":["tracks","backing","gain"],"value":0.37}]}),
        )?;
        assert_ne!(other["token"], current["token"]);
        assert_eq!(
            philoop::snapshot(&path, None)?["score"]["tracks"]["backing"]["gain"],
            0.37
        );
        #[cfg(windows)]
        check_windows_acl(folder)?;
    }
    Ok(())
}

#[cfg(windows)]
fn check_windows_acl(root: &Path) -> Result<()> {
    let ps_home = Path::new(&std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0");
    let script = r#"$ErrorActionPreference='Stop'
        $acl=(Get-Acl -LiteralPath sibling.txt).GetSecurityDescriptorSddlForm('Access')
        if (@(Get-ChildItem -Filter *.sqlite).Count -ne 1) { throw 'missing song' }
        foreach ($song in (Get-ChildItem -Recurse -File)) {
            if ((Get-Acl -LiteralPath $song.FullName).GetSecurityDescriptorSddlForm('Access') -ne $acl) { throw $song.Name }
        }"#;
    let output = philoop_engine::helper(ps_home.join("powershell.exe"))
        .current_dir(root)
        // A pwsh parent can put its incompatible modules ahead of Windows PowerShell's.
        .env("PSModulePath", ps_home.join("Modules"))
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn foreign_workspace_and_graph_leave_song_and_sidecars_intact() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 1)?;
    let path = root.join("unknown.sqlite");
    fs::copy(d.path()?, &path)?;
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("PRAGMA application_id=0; PRAGMA user_version=2;")?;
    drop(db);
    let input = fs::read(&path)?;
    let open = json!({"op":"open","path":path});
    assert!(
        d.request(&open, true).is_err(),
        "accepted a foreign workspace"
    );
    for suffix in ["-journal", "-wal", "-shm"] {
        fs::write(root.join(format!("unknown.sqlite{suffix}")), b"keep")?;
    }
    assert!(d.request(&open, false).is_err());
    for suffix in ["-journal", "-wal", "-shm"] {
        assert_eq!(
            fs::read(root.join(format!("unknown.sqlite{suffix}")))?,
            b"keep"
        );
    }
    assert_eq!(fs::read(path)?, input);
    let path = root.join("old.json");
    for graph in [
        json!({"format":"philoop.graph/1","frames":32,"rate":48000,"nodes":{"out":{"op":"sum"}},"output":"out"}),
        json!({"format":"philoop.graph/1","nodes":{}}),
    ] {
        fs::write(&path, graph.to_string())?;
        let before = fs::read_dir(root)?.count();
        assert!(d.request(&json!({"op":"open","path":path}), false).is_err());
        assert!(d.request(&json!({"op":"open","path":path}), true).is_err());
        assert_eq!(fs::read_dir(root)?.count(), before);
        assert_eq!(fs::read_to_string(&path)?, graph.to_string());
    }
    assert_eq!(
        d.request(&json!({"op":"inspect"}), false)?["token"],
        v["token"]
    );
    Ok(())
}

#[test]
fn occupied_sidecars_prevent_partial_song_creation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut d, v) = song(dir.path(), 2)?;
    let path = dir.path().join("new.sqlite");
    for suffix in ["-journal", "-shm", "-wal"] {
        let file = dir.path().join(format!("new.sqlite{suffix}"));
        fs::write(&file, b"retain")?;
        let count = fs::read_dir(dir.path())?.count();
        assert!(d
            .request(&json!({"op":"new","path":path,"token":v["token"]}), false)
            .is_err());
        assert_eq!(count, fs::read_dir(dir.path())?.count());
        assert_eq!(fs::read(&file)?, b"retain");
        let dest = tempfile::tempdir()?;
        let copy = dest.path().join("new.sqlite");
        let sidecar = dest.path().join(format!("new.sqlite{suffix}"));
        fs::write(&sidecar, b"retain")?;
        assert!(philoop::untitled::save(d.path()?, &copy, false).is_err());
        assert_eq!(fs::read(&sidecar)?, b"retain");
        assert!(!copy.exists());
        fs::remove_file(file)?;
    }
    d.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    Ok(())
}
