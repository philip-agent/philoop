//! Optional ctypes interface. Only JSON crosses the control boundary.
//! Python never runs inside the scheduler or an audio callback.
use super::*;
use std::{
    collections::HashMap,
    ffi::{c_char, CStr, CString},
    sync::{
        atomic::{AtomicU64, Ordering},
        LazyLock, Mutex,
    },
};
struct Handle {
    session: Mutex<Session>,
    stop: Stop,
}
static NEXT: AtomicU64 = AtomicU64::new(1);
static HANDLES: LazyLock<Mutex<HashMap<u64, Arc<Handle>>>> = LazyLock::new(Default::default);

fn dispatch(v: Value) -> Result<Value> {
    let op = v["method"].as_str().context("missing method")?;
    let id = v["id"].as_u64().unwrap_or_default();
    if op == "open" {
        let path = v["path"].as_str().context("workspace")?;
        let python = v["python"].as_str().context("python")?;
        let session = Session::open(
            Path::new(path),
            Path::new(python),
            v["actor"].as_str().context("actor")?,
        )?;
        let stop = session.stop_handle();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        HANDLES.lock().unwrap().insert(
            id,
            Arc::new(Handle {
                session: Mutex::new(session),
                stop,
            }),
        );
        return Ok(json!(id));
    }
    if op == "close" {
        let handle = HANDLES.lock().unwrap().remove(&id);
        if let Some(h) = handle {
            h.stop.stop();
        }
        return Ok(Value::Null);
    }
    let h = HANDLES
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .context("closed session")?;
    if op == "stop" {
        return Ok(json!(h.stop.stop()));
    }
    let mut s = h
        .session
        .lock()
        .map_err(|_| anyhow::anyhow!("session failed"))?;
    let result = match op {
        "preflight" => s.preflight()?,
        "authorize_upgrade" => {
            s.authorize_upgrade(&v["preflight"])?;
            Value::Null
        }
        "prepare" | "prepare_audition" => {
            let output = match v["output"].as_str() {
                Some("manual") => Output::Manual,
                Some("paced") => Output::Paced,
                Some("device") => Output::Device,
                _ => bail!("unknown output"),
            };
            let block = serde_json::from_value(v["block"].clone())?;
            if op == "prepare_audition" {
                s.prepare_audition(block, output)?
            } else {
                s.prepare(block, output, Registry::default())?
            }
            Value::Null
        }
        "audition_wav" => {
            s.audition_wav(
                v["epoch"].as_u64().context("stop epoch")?,
                Path::new(v["path"].as_str().context("WAV path")?),
            )?;
            Value::Null
        }
        "command" => s.command(v["command"].clone())?,
        "poll" => Value::Array(s.poll()),
        "status" => s.status(),
        "timing" => json!(s.timing()),
        "snapshot" => s.snapshot(),
        "object" => s.object(
            v["kind"].as_str().context("kind")?,
            v["key"].as_str().context("key")?,
        ),
        "retime" => s.retime(&v["span"], serde_json::from_value(v["frames"].clone())?)?,
        "pull" => json!(s.pull(serde_json::from_value(v["frames"].clone())?)?),
        "capture" => json!(s.capture()),
        "operation_id" => json!(s.operation_id(v["gesture"].as_str().context("gesture")?)),
        _ => bail!("unknown method"),
    };
    Ok(result)
}

/// # Safety
/// The caller supplies a NUL-terminated UTF-8 JSON request and releases the
/// returned pointer once with endpin_free_v1.
#[no_mangle]
pub unsafe extern "C" fn endpin_session_v1(request: *const c_char) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> Result<Value> {
        dispatch(serde_json::from_slice(CStr::from_ptr(request).to_bytes())?)
    });
    let reply = match result {
        Ok(Ok(data)) => json!({"result":data}),
        Ok(Err(e)) => {
            json!({"error":format!("{e:#}"),"upgrade_required":e.is::<UpgradeRequired>()})
        }
        Err(_) => json!({"error":"native session panic"}),
    };
    CString::new(reply.to_string()).unwrap().into_raw()
}

/// # Safety
/// Only accepts a live result of endpin_session_v1, exactly once.
#[no_mangle]
pub unsafe extern "C" fn endpin_free_v1(reply: *mut c_char) {
    drop(CString::from_raw(reply));
}
