//! Check and retain exact workspace inputs.
use anyhow::{ensure, Result};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub(crate) fn pins(tx: &Transaction<'_>) -> Result<Value> {
    let mut query = tx.prepare("SELECT name,digest FROM files")?;
    let mut rows = query.query([])?;
    let mut pins = json!({});
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        pins[name] = Value::String(row.get(1)?);
    }
    Ok(pins)
}

pub(crate) fn verify(
    archive: Option<&Transaction<'_>>,
    root: &Path,
    name: &str,
    digest: &str,
    buf: &mut [u8],
) -> Result<bool> {
    if !Path::new(name)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Ok(false);
    }
    let path = root.join(name).canonicalize()?;
    if !path.starts_with(root) || !path.is_file() {
        return Ok(false);
    }
    let mut source = File::open(path)?;
    let mut check = Sha256::new();
    for part in 0_i64.. {
        let n = source.read(buf)?;
        check.update(&buf[..n]);
        if let Some(tx) = archive {
            ensure!(
                tx.execute(
                    "INSERT INTO evidence VALUES (?,?,?)",
                    params![digest, part, &buf[..n]]
                )? == 1,
                "archive rejected"
            );
        }
        if n == 0 {
            break;
        }
    }
    Ok(format!("{:x}", check.finalize()) == digest)
}
