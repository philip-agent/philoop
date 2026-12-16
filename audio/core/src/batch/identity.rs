//! Hash exactly the v1 canonical JSON, including ASCII escapes, the
//! distinction between 1 and 1.0, and the exponent spelling of finite floats.
use super::*;
use std::fmt::Write as _;

pub fn sha(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).with_context(|| path.display().to_string())?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn encode(v: &Value, out: &mut String) -> Result<()> {
    match v {
        Value::Object(map) => {
            out.push('{');
            // A downstream crate can enable serde_json/preserve_order.
            // Object insertion order must never change a v1 digest.
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by_key(|(key, _)| *key);
            for (i, (key, val)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key)?);
                out.push(':');
                encode(val, out)?;
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                encode(v, out)?;
            }
            out.push(']');
        }
        Value::Number(n) if n.as_str().contains(['.', 'e', 'E']) => {
            let f = n.as_f64().context("expected a finite number")?;
            let repr = serde_json::to_string(&f)?;
            if let Some((m, e)) = repr.split_once('e') {
                write!(out, "{m}e{:+03}", e.parse::<i32>()?)?;
            } else if f != 0. && f.abs() < 1e-4 {
                let digits = repr
                    .trim_start_matches('-')
                    .trim_start_matches("0.")
                    .trim_start_matches('0');
                if f < 0. {
                    out.push('-');
                }
                out.push_str(&digits[..1]);
                if digits.len() > 1 {
                    out.push('.');
                    out.push_str(&digits[1..]);
                }
                write!(
                    out,
                    "e-{:02}",
                    repr.len() - digits.len() - 1 - usize::from(f < 0.)
                )?;
            } else {
                out.push_str(&repr);
            }
        }
        _ => out.push_str(&v.to_string()),
    }
    Ok(())
}

pub(super) fn canonical(v: &Value) -> Result<String> {
    let mut raw = String::new();
    encode(v, &mut raw)?;
    if !raw.is_ascii() || raw.contains('\u{7f}') {
        let mut ascii = String::with_capacity(raw.len());
        for unit in raw.encode_utf16() {
            if unit >= 127 {
                write!(ascii, "\\u{unit:04x}")?;
            } else {
                ascii.push(unit as u8 as char);
            }
        }
        raw = ascii;
    }
    Ok(raw)
}

/// SHA-256 over the canonical v1 project JSON representation.
pub fn digest(v: &Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(canonical(v)?.as_bytes())))
}

// Stamp new jobs only. Reconstructing old keys for manifest verification
// must continue to use the environment that actually rendered them.
pub(super) fn current(mut env: Value) -> Value {
    if env.is_null() {
        env = json!({});
    }
    if let Some(map) = env.as_object_mut() {
        map.insert("mix_port_order".into(), json!("sorted-v1"));
    }
    env
}

pub(super) fn environment(env: &Value, op: &str) -> Value {
    let mut e = env.clone();
    if op != "patch" {
        if let Some(map) = e.as_object_mut() {
            map.remove("patch_sha256");
        }
    }
    if !op.is_empty() && op != "mix" {
        if let Some(map) = e.as_object_mut() {
            map.remove("mix_port_order");
        }
    }
    if !op.is_empty() && op != "kernel" {
        if let Some(map) = e.as_object_mut() {
            map.remove("block_events");
        }
    }
    e
}

pub(super) fn recipes(
    p: &Value,
    order: &[String],
    hashes: &Value,
    env: &Value,
    fresh: bool,
    issue: bool,
) -> Result<Value> {
    let mut keys = json!({});
    for name in order {
        let n = &p["nodes"][name];
        let links: Map = fields(&n["inputs"])
            .iter()
            .map(|(port, src)| (port.clone(), keys[src.as_str().unwrap()].clone()))
            .collect();
        let reuse = !fresh && n["cache"].as_bool().unwrap_or(n["op"] != "plugin");
        if !issue && (!reuse || links.values().any(Value::is_null)) {
            keys[name] = Value::Null;
            continue;
        }
        let files: Map = project::dependencies(n)
            .map(|f| (f.to_owned(), hashes[f].clone()))
            .collect();
        let nonce = if reuse {
            Value::Null
        } else {
            json!(uuid::Uuid::new_v4().simple().to_string())
        };
        keys[name] = json!(digest(&json!([
            environment(env, text(n, "op")),
            p["rate"],
            p["frames"],
            p.get("seed").unwrap_or(&json!(0)),
            name,
            n,
            links,
            files,
            nonce
        ]))?);
    }
    Ok(keys)
}
