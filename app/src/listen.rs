//! One approved, revocable MCP session. Renders use verified Philoop inputs.
//! Original audio is cached by event identity, even when two notes coincide.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::VecDeque,
    io::{BufRead, Cursor},
};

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
    grants: Grants,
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
    pub fn new(path: &Path, view: &Value, spans: Value, grants: Grants) -> Self {
        let scope = json!({"workspace":path,"token":view["token"],"digest":view["digest"],"rate":view["rate"],"spans":spans,"authorized":grants.identities()});
        Self {
            path: path.into(),
            scope,
            grants,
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
        let permitted = || -> Result<()> {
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
        };
        permitted()?;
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
            let (key, bounds) = if batch && w.get("placement").is_some() {
                keys(w, &["visit", "placement", "event", "before", "after"])?;
                let placement = field(w, "placement")?;
                let event = field(w, "event")?;
                let before = number(w, "before", 0)?;
                let after = number(w, "after", 0)?;
                ensure!(after > 0, "Supply after in frames");
                let list = music::playlist::Playlist::read(&view["score"])?;
                info["placement"] = json!(placement);
                info["event"] = json!(event);
                let bounds = list
                    .placements
                    .get(placement)
                    .and_then(|p| {
                        list.patterns
                            .get(&p.pattern)?
                            .events
                            .get(event)
                            .map(|n| (p, n))
                    })
                    .map(|(p, n)| -> Result<_> {
                        let tick = p
                            .tick
                            .checked_add(n.tick)
                            .context("Event position overflow")?;
                        let a = music::playlist::frame(&view["score"], rate.try_into()?, tick)?;
                        Ok([
                            a.checked_sub(before).context("Before song")?,
                            a.checked_add(after).context("After song")?,
                        ])
                    })
                    .transpose()?;
                (
                    json!([visit, "hit", placement, event, before, after]),
                    bounds,
                )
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
        let mut content = vec![];
        let mut originals = Vec::new();
        let mut pairs = 0;
        let mut n = 0;
        for (key, bounds, mut info) in plan {
            let Some([a, b]) = bounds else {
                info["missing"] = json!(true);
                info["audio"] = json!([]);
                content.push(text(&info));
                continue;
            };
            let samples = render(&self.path, token, a, b, self.grants.registry())?;
            ensure!(samples.len() as u64 == b - a, "Unexpected audio length");
            let bytes = wav(rate as u32, &samples, true)?;
            n += 1;
            let cached = self.cache.iter().find(|c| !original && c.key == key);
            if let Some(previous) = cached {
                pairs += 1;
                info["original_frames"] = json!(previous.frames);
                info["audio"] = json!(["original", "current"]);
                content.push(text(&info));
                content.push(audio(&previous.bytes));
            } else {
                info["audio"] = if original {
                    json!(["original"])
                } else {
                    json!(["current"])
                };
                content.push(text(&info));
            }
            content.push(audio(&bytes));
            if original {
                originals.push(Original {
                    key,
                    frames: [a, b],
                    bytes,
                });
            }
        }
        snapshot(&self.path, Some(token))?;
        permitted()?;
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
    let path = dir.path().join("song.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    let view = desk.request(&json!({"op":"edit","token":v["token"],"edits":[
        {"path":["notes","n"],"value":{"instrument":"01","pitch":60,"velocity":96,"span":[0,12000]}}
    ]}),false)?;
    let mut listener = Listener::new(&path, &view, json!([[555, 795]]), Default::default());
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
                        "edits":[{"path":["notes","n","pitch"],"value":64}]}),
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
    assert!(harness::final_preview(&path, &progress).contains("did not preview the final edit"));
    let (_, report) = listener.call(&batch, Some(&file), None)?;
    assert_eq!(report["pairs"], 0);
    let (paired, report) = listener.call(&json!({}), Some(&file), None)?;
    assert_eq!(report["pairs"], 1);
    assert_eq!(paired["content"][1], heard["content"][1]);
    assert_ne!(paired["content"][1], paired["content"][2]);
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
    let grants = Grants::default();
    for id in serde_json::from_value::<Vec<String>>(scope["authorized"].clone())? {
        grants.allow(&id)?
    }
    let mut listener = Listener {
        path: field(&scope, "workspace")?.into(),
        scope,
        grants,
        cache: VecDeque::new(),
        count: 0,
    };
    let mut ready = false;
    let tool: Value = serde_json::from_str(include_str!("listen.json"))?;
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
        let mut progress = None;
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
            Some("tools/list") if ready => reply["result"] = json!({"tools":[tool]}),
            Some("tools/call") if ready && params["name"] == "listen" => match listener.call(
                params.get("arguments").unwrap_or(&json!({})),
                Some(&file),
                None,
            ) {
                Ok((result, p)) => {
                    reply["result"] = result;
                    progress = Some(p)
                }
                Err(e) => {
                    reply["result"] =
                        json!({"isError":true,"content":[{"type":"text","text":format!("{e:#}")}]})
                }
            },
            _ => reply["error"] = json!({"code":-32601,"message":"Unknown method or tool"}),
        }
        println!("{reply}");
        std::io::stdout().flush()?;
        if let Some(p) = progress.filter(|p| p["excerpts"] != 0 && file.exists()) {
            let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
            serde_json::to_writer(&mut tmp, &p)?;
            tmp.persist(folder.join("progress.json"))?;
        }
    }
    Ok(())
}
