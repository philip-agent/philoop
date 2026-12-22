//! One approved, revocable MCP session. Renders use verified Philoop inputs.
//! Original audio is cached by event identity, even when two notes coincide.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::VecDeque,
    io::{BufRead, Cursor},
};

pub(crate) fn describe() -> Value {
    let tool: Value = serde_json::from_str(include_str!("listen.json")).expect("valid listen tool");
    json!({
        "summary": "Supply the current token and optional arguments to hear the mix without a device. Listen before editing, then repeat the same windows with the new token.",
        "example": {"op":"listen","token":"T","arguments":{"windows":[{"start":0,"stop":2400}]}},
        "arguments": tool["inputSchema"],
        "ranges": format!("Direct listening has one visit from frame 0 through the song plus {} seconds. Use absolute frames with an exclusive stop. Without windows, default to the first 15 seconds and resume at next_start. Minimum 25 ms or the whole visit if shorter.", music::length::MAX_TAIL_SECONDS),
        "windows": "Use 1 to 64 windows totaling at most 15 seconds per version. Each needs both start and stop, or a positive after with clip (audio), note (score), or clip and event (MIDI). Event windows follow the onset across edits. Keep each window inside its visit.",
        "reply": "Each excerpt in content starts with text containing JSON metadata (token, rate, visit, frames, audio). Base64 stereo PCM16 WAV blocks follow in audio order. Missing IDs give missing:true and no audio.",
        "comparison": "The first call returning audio sets the original revision. Cache windows on that revision before editing. Matching windows later return original then current with original_frames. Uncached windows return current only. Reopening resets the cache. On a stale token inspect and review the change before retrying.",
        "desktop_mcp": "The temporary listen tool takes arguments directly, restricted to approved visits. The approved token and digest must match until audio is returned. Some harnesses get staged WAV paths in files. Only attached notes enable audio_note with a one-based number."
    })
}

/// A reviewed audio note, staged in the run's private folder. Numbers start at 1.
pub fn note_file(number: usize) -> String {
    format!("audio-note-{number}.wav")
}

pub fn wav(rate: u32, audio: &[[f32; 2]], pcm: bool) -> Result<Vec<u8>> {
    use hound::{SampleFormat, WavSpec, WavWriter};
    let mut buf = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(
        &mut buf,
        WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: if pcm { 16 } else { 32 },
            sample_format: if pcm {
                SampleFormat::Int
            } else {
                SampleFormat::Float
            },
        },
    )?;
    for &s in audio.iter().flatten() {
        ensure!(s.is_finite(), "Non-finite signal");
        if pcm {
            writer.write_sample((s * 32768.).round() as i16)?
        } else {
            writer.write_sample(s)?
        }
    }
    writer.finalize()?;
    Ok(buf.into_inner())
}

struct Original {
    key: Value,
    frames: [u64; 2],
    bytes: Vec<u8>,
}
pub struct Listener {
    path: PathBuf,
    scope: Value,
    cache: VecDeque<Original>,
    count: u64,
}
fn keys(args: &Value, allowed: &[&str]) -> Result<()> {
    ensure!(
        args.as_object()
            .is_some_and(|m| m.keys().all(|k| allowed.contains(&k.as_str()))),
        "Unexpected listening arguments"
    );
    Ok(())
}
fn number(v: &Value, k: &str, d: u64) -> Result<u64> {
    v.get(k)
        .unwrap_or(&json!(d))
        .as_u64()
        .with_context(|| format!("Invalid {k}"))
}
fn text(v: &Value) -> Value {
    json!({"type":"text","text":v.to_string()})
}
fn audio(v: &[u8]) -> Value {
    json!({"type":"audio","mimeType":"audio/wav","data":STANDARD.encode(v)})
}

/// Optional per-run audio staging directory (used by harnesses such as
/// Antigravity that read WAV files directly instead of inline MCP audio).
/// Must always live inside the active lease's private staging folder.
fn audio_dir(scope: &Value, permission: Option<&Path>) -> Result<Option<PathBuf>> {
    let Some(raw) = scope.get("audio_dir") else {
        return Ok(None);
    };
    let dir = PathBuf::from(raw.as_str().context("Invalid audio folder")?);
    let root = permission
        .and_then(Path::parent)
        .context("Audio staging requires an active lease")?;
    ensure!(
        dir.is_absolute() && dir.starts_with(root),
        "Audio folder outside lease"
    );
    Ok(Some(dir))
}

fn stage_wav(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let target = dir.join(name);
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&target).map_err(|e| e.error)?;
    Ok(target)
}

fn check_owner(scope: &Path) -> Result<()> {
    let owner = fs::File::open(scope.with_file_name("owner.lock")).context("Listening ended")?;
    ensure!(
        matches!(owner.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        "Listening ended"
    );
    Ok(())
}

// Also check the actual selected process before and after producing audio.
// Even a request arriving before the desktop's exit watcher runs must fail.
#[cfg(windows)]
fn check_harness(scope: &Value) -> Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    let pid = scope["harness_pid"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
        .context("Missing harness")?;
    // SAFETY: only request synchronization rights. OpenProcess returns
    // either null or a newly owned handle, kept alive through the wait.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    ensure!(!raw.is_null(), "Listening ended");
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    ensure!(
        unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_TIMEOUT,
        "Listening ended"
    );
    Ok(())
}

impl Listener {
    pub fn new(path: &Path, view: &Value, spans: Value) -> Self {
        let scope = json!({"workspace":path,"token":view["token"],"digest":view["digest"],"rate":view["rate"],"spans":spans});
        Self {
            path: path.into(),
            scope,
            cache: VecDeque::new(),
            count: 0,
        }
    }
    pub fn scope(&self) -> &Value {
        &self.scope
    }
    pub(super) fn has_audio(&self) -> bool {
        self.count != 0
    }
    /// Direct listening follows the song as it grows and shrinks, keeping
    /// the original it has heard. A lease keeps its reviewed visits.
    pub(super) fn follow(&mut self, spans: Value) {
        self.scope["spans"] = spans;
    }
    fn permitted(&self, permission: Option<&Path>) -> Result<()> {
        if let Some(p) = permission {
            check_owner(p)?;
            #[cfg(windows)]
            check_harness(&self.scope)?;
            ensure!(
                serde_json::from_slice::<Value>(&fs::read(p)?)? == self.scope,
                "Listening ended"
            )
        }
        Ok(())
    }
    /// Return one of the musician's reviewed notes from the approved run's
    /// folder. The number follows the order they were recorded, from 1.
    pub fn note(&self, permission: &Path, args: &Value) -> Result<(Value, usize)> {
        keys(args, &["number"])?;
        let notes = self.scope["audio_notes"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let n = number(args, "number", 1)? as usize;
        let entry = notes
            .get(n.wrapping_sub(1))
            .with_context(|| format!("Choose a note from 1 to {}", notes.len()))?;
        let expected = field(entry, "sha256")?;
        self.permitted(Some(permission))?;
        let bytes = fs::read(permission.with_file_name(note_file(n)))?;
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)) == expected,
            "Audio note {n} changed after it was sent"
        );
        self.permitted(Some(permission))?;
        let mut info =
            json!({"number":n,"of":notes.len(),"seconds":entry["seconds"],"audio":["note"]});
        if let Some(dir) = audio_dir(&self.scope, Some(permission))? {
            let file = stage_wav(&dir, &note_file(n), &bytes)?;
            if let Err(e) = self.permitted(Some(permission)) {
                let _ = fs::remove_file(&file);
                return Err(e);
            }
            info["file"] = json!(file);
            return Ok((json!({"content":[text(&info)]}), n));
        }
        Ok((json!({"content":[text(&info), audio(&bytes)]}), n))
    }
    pub fn call(
        &mut self,
        args: &Value,
        permission: Option<&Path>,
        expected: Option<&str>,
    ) -> Result<(Value, Value)> {
        self.call_with(args, permission, expected, music::render)
    }
    fn call_with(
        &mut self,
        args: &Value,
        permission: Option<&Path>,
        expected: Option<&str>,
        mut render: impl FnMut(&Path, &str, u64, u64, music::Registry) -> Result<Vec<[f32; 2]>>,
    ) -> Result<(Value, Value)> {
        self.permitted(permission)?;
        let view = snapshot(&self.path, expected)?;
        let token = field(&view, "token")?;
        let original = self.scope["token"] == token;
        ensure!(
            self.count > 0 || original && self.scope["digest"] == view["digest"],
            "Review the changed song before listening"
        );
        if !original {
            // Ask Philoop to verify continuity. A different song at the same
            // path must never inherit an earlier listening permission.
            let history = music::project(
                &self.path,
                json!({"op":"changes","since":self.scope["token"]}),
            )?;
            ensure!(history["token"] == token, "Review the changed workspace");
        }
        ensure!(
            args.get("expected_token").is_none_or(|v| v == token),
            "Unexpected revision"
        );
        let rate = view["rate"].as_u64().context("Missing rate")?;
        ensure!(self.scope["rate"] == rate, "Rate changed");
        let batch = args.get("windows").is_some();
        let windows = if batch {
            keys(args, &["windows", "expected_token"])?;
            args["windows"]
                .as_array()
                .context("Expected windows")?
                .as_slice()
        } else {
            keys(args, &["visit", "start", "stop", "expected_token"])?;
            std::slice::from_ref(args)
        };
        ensure!((1..=64).contains(&windows.len()), "Choose 1–64 windows");
        let mut total = 0;
        let mut plan = vec![];
        for w in windows {
            let visit = number(w, "visit", 1)?;
            ensure!(visit > 0, "Visits are one-based");
            let [left, right]: [u64; 2] =
                serde_json::from_value(self.scope["spans"][visit as usize - 1].clone())
                    .context("Choose a reviewed visit")?;
            // The song can shrink under an approved visit. Its tail and the
            // silence after it stay audible up to the horizon.
            ensure!(
                left < right && right <= music::length::horizon(rate.try_into()?),
                "Invalid listening scope"
            );
            let mut info = json!({"token":token,"rate":rate,"visit":visit});
            // A note of a MIDI clip, followed where the clip plays it. A note
            // the clip's trim leaves out is missing.
            let (key, bounds) = if batch && w.get("event").is_some() {
                keys(w, &["visit", "clip", "event", "before", "after"])?;
                let clip = field(w, "clip")?;
                let event = field(w, "event")?;
                let before = number(w, "before", 0)?;
                let after = number(w, "after", 0)?;
                ensure!(after > 0, "Supply after in frames");
                let score = &view["score"];
                let list = music::playlist::Playlist::read(score)?;
                let meter = music::Meter::read(score)?;
                info["clip"] = json!(clip);
                info["event"] = json!(event);
                let heard = list.placements.get(clip).and_then(|p| {
                    let n = list.patterns.get(&p.pattern)?.events.get(event)?;
                    let length = list.clip_length(clip, meter).ok()?;
                    let mix = music::playlist::track_row(score, &p.track).ok()?.swing_mix;
                    // Swing moves the note as playback does.
                    let at = music::playlist::swing_tick(n.tick, list.swing, mix);
                    (at >= p.offset && at - p.offset < length).then_some((p, at - p.offset))
                });
                let bounds = heard
                    .map(|(p, delta)| -> Result<_> {
                        let tick = p
                            .tick
                            .checked_add(delta)
                            .context("Event position overflow")?;
                        let a = music::playlist::frame(score, rate.try_into()?, tick)?;
                        Ok([
                            a.checked_sub(before).context("Before song")?,
                            a.checked_add(after).context("After song")?,
                        ])
                    })
                    .transpose()?;
                (json!([visit, "hit", clip, event, before, after]), bounds)
            } else if batch && (w.get("clip").is_some() || w.get("note").is_some()) {
                let kind = if w.get("clip").is_some() {
                    "clip"
                } else {
                    "note"
                };
                keys(w, &["visit", kind, "before", "after"])?;
                let id = field(w, kind)?;
                let before = number(w, "before", 0)?;
                let after = number(w, "after", 0)?;
                ensure!(after > 0, "Supply after in frames");
                info[kind] = json!(id);
                info["before"] = json!(before);
                info["after"] = json!(after);
                let node = &view["score"][format!("{kind}s")][id];
                let bounds = if node.is_null() {
                    None
                } else {
                    let [a, _] = span(&view, &node["span"])?;
                    Some([
                        a.checked_sub(before).context("Before song")?,
                        a.checked_add(after).context("After song")?,
                    ])
                };
                (json!([visit, kind, id, before, after]), bounds)
            } else {
                if batch {
                    keys(w, &["visit", "start", "stop"])?;
                    ensure!(
                        w.get("start").is_some() && w.get("stop").is_some(),
                        "Supply start and stop"
                    );
                }
                let a = number(w, "start", left)?;
                let b = number(w, "stop", right.min(a.saturating_add(15 * rate)))?;
                if !batch {
                    let min = (right - left).min(rate.div_ceil(40));
                    ensure!(b.saturating_sub(a) >= min, "Choose at least {min} frames");
                    info["next_start"] = if b < right {
                        json!(b.min(right - min))
                    } else {
                        Value::Null
                    };
                }
                (json!([a, b]), Some([a, b]))
            };
            if let Some([a, b]) = bounds {
                ensure!(
                    left <= a && a < b && b <= right,
                    "Stay inside the approved visit"
                );
                total += b - a;
                ensure!(total <= 15 * rate, "At most 15 seconds per version");
            }
            info["frames"] = json!(bounds);
            plan.push((key, bounds, info));
        }
        let stage_dir = audio_dir(&self.scope, permission)?;
        let mut rendered = vec![];
        let mut originals = Vec::new();
        let mut pairs = 0;
        let mut n = 0;
        for (key, bounds, mut info) in plan {
            let Some([a, b]) = bounds else {
                info["missing"] = json!(true);
                info["audio"] = json!([]);
                rendered.push((info, vec![]));
                continue;
            };
            let samples = render(&self.path, token, a, b, philoop_music::Registry::default())?;
            ensure!(samples.len() as u64 == b - a, "Unexpected audio length");
            let bytes = wav(rate as u32, &samples, true)?;
            n += 1;
            let cached = self.cache.iter().find(|c| !original && c.key == key);
            let mut clips = vec![];
            if let Some(previous) = cached {
                pairs += 1;
                info["original_frames"] = json!(previous.frames);
                info["audio"] = json!(["original", "current"]);
                clips.push(("original", previous.bytes.clone()));
                clips.push(("current", bytes));
            } else {
                let role = if original { "original" } else { "current" };
                info["audio"] = json!([role]);
                if original {
                    originals.push(Original {
                        key,
                        frames: [a, b],
                        bytes: bytes.clone(),
                    });
                }
                clips.push((role, bytes));
            }
            rendered.push((info, clips));
        }
        snapshot(&self.path, Some(token))?;
        self.permitted(permission)?;
        let mut content = vec![];
        if let Some(dir) = stage_dir {
            let call = self.count + 1;
            let mut staged = vec![];
            let stage_all = || -> Result<()> {
                for (i, (mut info, clips)) in rendered.into_iter().enumerate() {
                    if !clips.is_empty() {
                        let mut files = vec![];
                        for (role, bytes) in clips {
                            let name = format!("listen-{call}-{}-{role}.wav", i + 1);
                            let path = stage_wav(&dir, &name, &bytes)?;
                            staged.push(path.clone());
                            files.push(json!({"role":role,"path":path}));
                        }
                        info["files"] = json!(files);
                    }
                    content.push(text(&info));
                }
                self.permitted(permission)
            };
            if let Err(e) = stage_all() {
                for path in staged {
                    let _ = fs::remove_file(path);
                }
                return Err(e);
            }
        } else {
            for (info, clips) in rendered {
                content.push(text(&info));
                for (_, bytes) in clips {
                    content.push(audio(&bytes));
                }
            }
        }
        // Commit the whole batch together. Failed, stale or revoked calls
        // must neither add unheard originals nor evict previously heard ones.
        for entry in originals {
            self.cache.retain(|c| c.key != entry.key);
            self.cache.push_back(entry);
            while self.cache.len() > 1024
                || self.cache.iter().map(|c| c.bytes.len()).sum::<usize>() > 32 * 1024 * 1024
            {
                self.cache.pop_front();
            }
        }
        if n > 0 {
            self.count += 1
        }
        Ok((
            json!({"content":content}),
            json!({"token":token,"count":self.count,"excerpts":n,"missing":windows.len()-n,"pairs":pairs}),
        ))
    }
}

#[test]
fn revoked_and_superseded_batches_leave_only_heard_originals() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.phlp");
    let take = dir.path().join("tone.wav");
    fs::write(&take, wav(48000, &vec![[0.5, 0.5]; 12000], false)?)?;
    let mut desk = Desk::default();
    let v = desk.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    let view = desk.request(
        &json!({"op":"import","token":v["token"],"path":take,"start":0}),
        false,
    )?;
    let clip = view["score"]["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    let mut listener = Listener::new(&path, &view, json!([[555, 795]]));
    let file = dir.path().join("scope.json");
    let owner = fs::File::create_new(dir.path().join("owner.lock"))?;
    owner.try_lock()?;
    listener.scope["harness_pid"] = json!(std::process::id());
    fs::write(&file, serde_json::to_vec(&listener.scope)?)?;
    let (heard, progress) = listener.call(&json!({}), Some(&file), None)?;
    let bytes = wav(
        48000,
        &desk.preview(field(&view, "token")?, &json!([555, 795]))?,
        true,
    )?;
    assert_eq!(heard["content"][1], audio(&bytes));
    assert_eq!(listener.cache[0].bytes, bytes);
    let batch = json!({"windows":[{"start":556,"stop":700},{"start":710,"stop":794}]});
    // Interrupt the final render after the first window has been staged.
    // Both the captured audio and the lease checks use the production path.
    for revoke in [true, false] {
        let err = listener
            .call_with(&batch, Some(&file), None, |p, t, a, b, registry| {
                let samples = music::render(p, t, a, b, registry)?;
                if a == 710 {
                    if revoke {
                        fs::remove_file(&file)?;
                    } else {
                        music::project(
                            p,
                            json!({"op":"edit","expected":t,"actor":"peer",
                        "edits":[{"path":["clips",&clip,"gain"],"value":0.25}]}),
                        )?;
                    }
                }
                Ok(samples)
            })
            .unwrap_err();
        if revoke {
            assert!(err.downcast_ref::<std::io::Error>().is_some());
            fs::write(&file, serde_json::to_vec(&listener.scope)?)?;
        } else {
            assert!(err.to_string().contains("workspace changed"), "{err:#}");
        }
        assert_eq!(listener.count, 1);
        assert_eq!(listener.cache.len(), 1);
        assert_eq!(listener.cache[0].frames, [555, 795]);
        assert_eq!(listener.cache[0].bytes, bytes);
    }
    assert!(harness::final_preview(&path, &progress, 0).contains("did not preview the final edit"));
    let (_, report) = listener.call(&batch, Some(&file), None)?;
    assert_eq!(report["pairs"], 0);
    let (paired, report) = listener.call(&json!({}), Some(&file), None)?;
    assert_eq!(report["pairs"], 1);
    assert_eq!(paired["content"][1], heard["content"][1]);
    assert_ne!(paired["content"][1], paired["content"][2]);
    Ok(())
}

#[test]
fn audio_notes_require_the_reviewed_bytes_and_a_live_lease() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.phlp");
    let mut desk = Desk::default();
    let view = desk.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    let hum = note::Note {
        rate: 24000,
        samples: vec![0, 4096, -4096, 32767],
    };
    let tap = note::Note {
        rate: 48000,
        samples: vec![100; 4800],
    };
    let notes = [hum.wav()?, tap.wav()?];
    let mut listener = Listener::new(&path, &view, json!([[0, 4800]]));
    let file = dir.path().join("scope.json");
    let owner = fs::File::create_new(dir.path().join("owner.lock"))?;
    owner.try_lock()?;
    // A request without notes offers none to return.
    listener.scope["harness_pid"] = json!(std::process::id());
    fs::write(&file, serde_json::to_vec(&listener.scope)?)?;
    assert!(listener.note(&file, &json!({})).is_err());
    listener.scope["audio_notes"] = json!([
        note::describe(&hum, &notes[0]),
        note::describe(&tap, &notes[1])
    ]);
    fs::write(&file, serde_json::to_vec(&listener.scope)?)?;
    for (i, bytes) in notes.iter().enumerate() {
        fs::write(dir.path().join(note_file(i + 1)), bytes)?;
    }
    // Without a number the agent hears the first note and learns the count.
    let (first, n) = listener.note(&file, &json!({}))?;
    assert_eq!((first["content"][1].clone(), n), (audio(&notes[0]), 1));
    let (second, n) = listener.note(&file, &json!({"number":2}))?;
    assert_eq!((second["content"][1].clone(), n), (audio(&notes[1]), 2));
    let info: Value = serde_json::from_str(second["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(
        info,
        json!({"number":2,"of":2,"seconds":0.1,"audio":["note"]})
    );
    for wrong in [
        json!({"number":0}),
        json!({"number":3}),
        json!({"clip":"a"}),
    ] {
        assert!(listener.note(&file, &wrong).is_err(), "{wrong}");
    }
    // A replaced recording or an ended run never reaches the agent.
    fs::write(dir.path().join(note_file(2)), notes[0].repeat(2))?;
    assert!(listener
        .note(&file, &json!({"number":2}))
        .unwrap_err()
        .to_string()
        .contains("changed"));
    fs::write(dir.path().join(note_file(2)), &notes[1])?;
    drop(owner);
    assert!(listener.note(&file, &json!({})).is_err());
    Ok(())
}

#[test]
fn audio_dir_stages_verified_wavs_for_listen_and_notes_and_leaves_nothing_on_revocation(
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.phlp");
    let take = dir.path().join("tone.wav");
    fs::write(&take, wav(48000, &vec![[0.5, 0.5]; 12000], false)?)?;
    let mut desk = Desk::default();
    let v = desk.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    let view = desk.request(
        &json!({"op":"import","token":v["token"],"path":take,"start":0}),
        false,
    )?;
    let staged_dir = dir.path().join("mcp/audio");
    let hum = note::Note {
        rate: 24000,
        samples: vec![0, 4096, -4096, 32767],
    };
    let hum_bytes = hum.wav()?;
    let mut listener = Listener::new(&path, &view, json!([[555, 795]]));
    let file = dir.path().join("scope.json");
    let owner = fs::File::create_new(dir.path().join("owner.lock"))?;
    owner.try_lock()?;
    listener.scope["harness_pid"] = json!(std::process::id());
    listener.scope["audio_dir"] = json!(&staged_dir);
    listener.scope["audio_notes"] = json!([note::describe(&hum, &hum_bytes)]);
    fs::write(&file, serde_json::to_vec(&listener.scope)?)?;
    fs::write(dir.path().join(note_file(1)), &hum_bytes)?;
    // Unrequested notes are never pre-staged into audio_dir.
    assert!(!staged_dir.exists());
    // Calling audio_note stages only the verified note and returns its path.
    let (heard_note, n) = listener.note(&file, &json!({"number":1}))?;
    assert_eq!(n, 1);
    assert_eq!(heard_note["content"].as_array().unwrap().len(), 1);
    let note_info: Value =
        serde_json::from_str(heard_note["content"][0]["text"].as_str().unwrap())?;
    let note_path = PathBuf::from(note_info["file"].as_str().unwrap());
    assert!(note_path.starts_with(&staged_dir));
    assert_eq!(fs::read(&note_path)?, hum_bytes);
    // Repeated note calls overwrite cleanly.
    let (again, _) = listener.note(&file, &json!({"number":1}))?;
    assert_eq!(again, heard_note);
    // Calling listen stages the rendered WAV and pairs originals after edits.
    let (heard, _) = listener.call(&json!({}), Some(&file), None)?;
    assert_eq!(heard["content"].as_array().unwrap().len(), 1);
    let info: Value = serde_json::from_str(heard["content"][0]["text"].as_str().unwrap())?;
    let expected = wav(
        48000,
        &desk.preview(field(&view, "token")?, &json!([555, 795]))?,
        true,
    )?;
    let orig_path = PathBuf::from(info["files"][0]["path"].as_str().unwrap());
    assert_eq!(info["files"][0]["role"], "original");
    assert_eq!(fs::read(&orig_path)?, expected);
    // A revoked batch writes no new WAV files to audio_dir.
    let before: usize = fs::read_dir(&staged_dir)?.count();
    let err = listener
        .call_with(
            &json!({"windows":[{"start":556,"stop":700},{"start":710,"stop":794}]}),
            Some(&file),
            None,
            |p, t, a, b, registry| {
                let samples = music::render(p, t, a, b, registry)?;
                if a == 710 {
                    fs::remove_file(&file)?;
                }
                Ok(samples)
            },
        )
        .unwrap_err();
    assert!(err.downcast_ref::<std::io::Error>().is_some());
    assert_eq!(fs::read_dir(&staged_dir)?.count(), before);
    // An audio_dir outside the lease folder is rejected.
    listener.scope["audio_dir"] = json!(dir.path().parent().unwrap());
    fs::write(&file, serde_json::to_vec(&listener.scope)?)?;
    assert!(listener.call(&json!({}), Some(&file), None).is_err());
    Ok(())
}

#[test]
fn progress_waits_out_a_reader_instead_of_ending_the_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("progress.json");
    fs::write(&file, b"{}")?;
    // The desktop holds the file open while it polls.
    let reader = fs::File::open(&file)?;
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(reader);
    });
    progress(dir.path(), &json!({"notes":[1, 2]}));
    release.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&file)?)?,
        json!({"notes":[1, 2]})
    );
    Ok(())
}

pub fn serve(folder: &Path) -> Result<()> {
    let file = folder.join("scope.json");
    // The desktop publishes the scope atomically after the child has a PID.
    // An immediately launched listener can beat that publication.
    let start = std::time::Instant::now();
    let scope: Value = loop {
        match fs::read(&file) {
            Ok(bytes) => break serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && start.elapsed().as_secs() < 1 => {
                check_owner(&file)?;
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(e) => return Err(e.into()),
        }
    };
    let mut listener = Listener {
        path: field(&scope, "workspace")?.into(),
        scope,
        cache: VecDeque::new(),
        count: 0,
    };
    let mut ready = false;
    let mut tools = vec![serde_json::from_str::<Value>(include_str!("listen.json"))?];
    let notes = listener.scope["audio_notes"].as_array().map_or(0, Vec::len);
    if notes > 0 {
        tools.push(serde_json::from_str(include_str!("audio_note.json"))?);
    }
    // The latest mix report, and which notes were returned.
    let mut report = json!({});
    let mut returned = BTreeSet::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(req) = serde_json::from_str::<Value>(&line?) else {
            println!(
                "{}",
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}})
            );
            continue;
        };
        if req.get("id").is_none() {
            continue;
        }
        let mut reply = json!({"jsonrpc":"2.0","id":req["id"]});
        let params = &req["params"];
        let failed = |e: anyhow::Error| json!({"isError":true,"content":[{"type":"text","text":format!("{e:#}")}]});
        let mut changed = false;
        match req["method"].as_str() {
            Some("initialize") => {
                ready = true;
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|v| matches!(*v, "2025-03-26" | "2025-06-18"))
                    .unwrap_or("2025-11-25");
                reply["result"] = json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"philoop","version":"1.0"}})
            }
            Some("ping") => reply["result"] = json!({}),
            Some("tools/list") if ready => reply["result"] = json!({"tools":tools}),
            Some("tools/call") if ready && params["name"] == "listen" => match listener.call(
                params.get("arguments").unwrap_or(&json!({})),
                Some(&file),
                None,
            ) {
                Ok((result, mut p)) => {
                    reply["result"] = result;
                    if p["excerpts"] != 0 {
                        if let Some(heard) = report.get("notes") {
                            p["notes"] = heard.clone();
                        }
                        report = p;
                        changed = true;
                    }
                }
                Err(e) => reply["result"] = failed(e),
            },
            Some("tools/call") if ready && notes > 0 && params["name"] == "audio_note" => {
                match listener.note(&file, params.get("arguments").unwrap_or(&json!({}))) {
                    Ok((result, n)) => {
                        reply["result"] = result;
                        changed = returned.insert(n);
                        report["notes"] = json!(returned);
                    }
                    Err(e) => reply["result"] = failed(e),
                }
            }
            _ => reply["error"] = json!({"code":-32601,"message":"Unknown method or tool"}),
        }
        println!("{reply}");
        std::io::stdout().flush()?;
        if changed && file.exists() {
            progress(folder, &report);
        }
    }
    Ok(())
}

/// Progress only informs the desktop's summary. Windows refuses to replace
/// the file while the desktop reads it, so retry briefly, then skip. Listening
/// must never end over it.
fn progress(folder: &Path, report: &Value) {
    let save = || -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut tmp, report)?;
        tmp.persist(folder.join("progress.json"))?;
        Ok(())
    };
    for wait in [5, 10, 20, 40, 80, 0] {
        if save().is_ok() || wait == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
}
