//! File-only artist and agent regressions, with no compiler or output device.
use anyhow::Result;
use roomful::{
    harness,
    listen::{self, Listener},
    Desk,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn song(root: &Path, seconds: u64) -> Result<(Desk, Value)> {
    let mut desk = Desk::default();
    let opened = desk.request(
        &json!({"op":"new","seconds":seconds,"bpm":120,"path":root.join("song.sqlite")}),
        false,
    )?;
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
            roomful::starter::SOURCE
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
    assert_eq!(roomful::snapshot(&original, None)?["score"], b["score"]);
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
        assert_eq!(roomful::snapshot(d.path()?, None)?["token"], v["token"]);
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
    let cmd = json!({"op":"export","regions":[span],"path":out,"token":changed["token"]});
    d.request(&cmd, false)?;
    let saved = fs::read(&out)?;
    assert_eq!(saved, listen::wav(48000, &preview, false)?);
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

#[cfg(windows)]
#[test]
fn windows_workspaces_inherit_the_sibling_acl() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut d, v) = song(root, 1)?;
    d.request(
        &json!({"op":"fork","path":root.join("take.sqlite"),"token":v["token"]}),
        false,
    )?;
    let original = root.join("song - original.json");
    let reviewed = d.request(&json!({"op":"inspect","path":original}), false)?;
    d.request(
        &json!({"op":"open","path":original,"digest":reviewed["report"]["project_sha256"]}),
        false,
    )?;
    fs::write(root.join("sibling.txt"), b"")?;
    let powershell = Path::new(&std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output=airlathe_core::helper(powershell).current_dir(root)
    .args(["-NoProfile","-NonInteractive","-Command",r#"$ErrorActionPreference='Stop'
        $acl=(Get-Acl -LiteralPath sibling.txt).GetSecurityDescriptorSddlForm('Access')
        $songs=@(Get-ChildItem -Filter *.sqlite)
        if ($songs.Count -ne 3) { throw 'missing song' }
        foreach ($song in $songs) {
            if ((Get-Acl -LiteralPath $song.FullName).GetSecurityDescriptorSddlForm('Access') -ne $acl) { throw $song.Name }
        }"#]).output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
