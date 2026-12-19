//! File-only artist and agent regressions, with no compiler or output device.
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
fn take_is_independent_and_preserves_starter_pins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 2)?;
    assert_eq!(v["frames"], 96000);
    assert_eq!(v["score"]["regions"], json!({}));
    let original = d.path()?.to_owned();
    for name in v["files"].as_object().unwrap().keys() {
        assert!(name.ends_with("Starter.rs"));
        assert_eq!(
            fs::read_to_string(root.join(name))?,
            philoop::starter::SOURCE
        );
    }
    let a = d.request(
        &json!({"op":"section","token":v["token"],"name":"Late","span":[16000,49000]}),
        false,
    )?;
    let b = d.request(
        &json!({"op":"section","token":a["token"],"name":"Early","span":[0,17000]}),
        false,
    )?;
    let fork = d.request(
        &json!({"op":"fork","path":root.join("alternate.sqlite"),"token":b["token"]}),
        false,
    )?;
    assert_eq!(fork["score"], b["score"]);
    assert_eq!(fork["files"], v["files"]);
    d.request(&json!({"op":"edit","token":fork["token"],"edits":[{"path":["tracks","backing","pan"],"value":0.9}]}),false)?;
    assert_eq!(philoop::snapshot(&original, None)?["score"], b["score"]);
    assert!(d
        .request(
            &json!({"op":"section","token":fork["token"],"name":"Early","remove":true}),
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
    let approved = root.join("suggestion.song.json");
    let before = fs::read(&approved)?;
    harness::verify_request(&approved, &task)?;
    assert_eq!(task["spans"], json!([[200, 900], [200, 900]]));
    task["spans"][0][0] = json!(0);
    assert!(harness::verify_request(&approved, &task).is_err());
    assert!(d.request(&cmd, false).is_err());
    assert_eq!(bytes, fs::read(out)?);
    assert_eq!(before, fs::read(approved)?);
    Ok(())
}

#[test]
fn checkout_and_free_preview_preserve_original_and_match_export() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, _) = song(root, 1)?;
    let original = root.join("song - original.json");
    let bytes = fs::read(&original)?;
    let report = d.request(&json!({"op":"inspect","path":original}), false)?;
    assert!(!report["report"]["executable"]["native"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(d
        .request(
            &json!({"op":"open","path":original,"digest":"unreviewed"}),
            false
        )
        .is_err());
    let copy = d.request(
        &json!({"op":"open","path":original,"digest":report["report"]["project_sha256"]}),
        false,
    )?;
    let changed=d.request(&json!({"op":"edit","token":copy["token"],"edits":[{"path":["notes","n"],"value":{"instrument":"01","pitch":62,"velocity":73,"span":[0,2400]}}]}),false)?;
    let span = json!([2489, 7201]);
    let preview = d.preview(changed["token"].as_str().unwrap(), &span)?;
    assert!(preview.iter().flatten().any(|v| v.abs() > 0.05));
    assert!(d.preview(copy["token"].as_str().unwrap(), &span).is_err());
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
    assert_eq!(fs::read(original)?, bytes);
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

#[test]
fn note_clip_and_fixed_windows_follow_distinct_edits() -> Result<()> {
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
    let original=d.request(&json!({"op":"edit","token":imported["token"],"edits":[
 {"path":["notes",id],"value":{"instrument":"01","pitch":60,"velocity":99,"span":[{"beat":1},{"beat":2}]}}]}),false)?;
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
    let args = json!({"windows":[{"note":id,"after":128},{"clip":id,"before":20,"after":100},{"start":320,"stop":420}]});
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
    // After Hours with its media, or a plain score with its Starter.rs.
    let created = d.request(
        &json!({"op":"new","demo":playlist,"playlist":playlist,"path":root.join("song.sqlite")}),
        false,
    )?;
    let input = tempfile::NamedTempFile::new_in(root)?;
    fs::write(input.path(), listen::wav(48000, &[[0.125; 2]; 500], false)?)?;
    let before = input.as_file().metadata()?.permissions();
    let v = d.request(
        &json!({"op":"import","path":input.path(),"token":created["token"],"start":240}),
        false,
    )?;
    assert_eq!(input.as_file().metadata()?.permissions(), before);
    drop(input);
    let version = root.join("edited.json");
    d.request(
        &json!({"op":"publish","path":version,"token":v["token"]}),
        false,
    )?;
    d.request(
        &json!({"op":"fork","path":root.join("take.sqlite"),"token":v["token"]}),
        false,
    )?;
    let draft = root.join("draft.json");
    fs::write(&draft, serde_json::to_vec(&v["project"])?)?;
    let mut paths = vec![root.join("song.sqlite"), root.join("take.sqlite")];
    for original in [root.join("song - original.json"), version, draft] {
        let before = fs::read(&original)?;
        let rights = fs::metadata(&original)?.permissions();
        let reviewed = d.request(&json!({"op":"inspect","path":original}), false)?;
        d.request(
            &json!({"op":"open","path":original,"digest":reviewed["report"]["project_sha256"]}),
            false,
        )?;
        assert_eq!(fs::read(&original)?, before);
        assert_eq!(fs::metadata(&original)?.permissions(), rights);
        paths.push(d.path()?.to_owned());
    }
    for path in paths {
        let current = philoop::snapshot(&path, None)?;
        let db = rusqlite::Connection::open(&path)?;
        let origin: String = db.query_row("SELECT origin FROM workspace", [], |r| r.get(0))?;
        let mut files = vec![path.clone(), root.join(origin)];
        files.extend(
            current["files"]
                .as_object()
                .unwrap()
                .keys()
                .map(|s| root.join(s)),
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
    }
    #[cfg(windows)]
    check_windows_acl(root)?;
    Ok(())
}

#[cfg(windows)]
fn check_windows_acl(root: &Path) -> Result<()> {
    let ps_home = Path::new(&std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0");
    let script = r#"$ErrorActionPreference='Stop'
        $acl=(Get-Acl -LiteralPath sibling.txt).GetSecurityDescriptorSddlForm('Access')
        if (@(Get-ChildItem -Filter *.sqlite).Count -ne 5) { throw 'missing song' }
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
    assert!(philoop_music::link_take(
        d.path()?,
        v["token"].as_str().unwrap(),
        &path,
        v["token"].as_str().unwrap()
    )
    .is_err());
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
        assert!(d
            .request(&json!({"op":"inspect","path":path}), false)
            .is_err());
        assert!(d
            .request(&json!({"op":"open","path":path,"digest":"bad"}), true)
            .is_err());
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
        for op in ["new", "fork", "branch_take"] {
            assert!(d
                .request(&json!({"op":op,"path":path,"token":v["token"]}), false)
                .is_err());
            assert_eq!(count, fs::read_dir(dir.path())?.count());
            assert_eq!(fs::read(&file)?, b"retain");
        }
        fs::remove_file(file)?;
    }
    d.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    Ok(())
}
