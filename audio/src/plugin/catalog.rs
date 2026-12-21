//! Crash-safe out-of-process plugin scanner and persistent catalog cache.
//!
//! Each discovered `.clap` or `.vst3` binary is probed inside a disposable
//! `philoop-output` worker subprocess with timeout and memory limits so a
//! crashing or misbehaving third-party plugin never takes down Philoop.
use super::{scan_paths, PluginCapabilities, PluginCategory, PluginDescriptor, PluginFormat};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

pub const CATALOG_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub format: PluginFormat,
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub index: u32,
    pub category: PluginCategory,
    pub capabilities: PluginCapabilities,
    pub path: PathBuf,
    pub binary_sha256: String,
    pub file_len: u64,
    pub modified_unix_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedModule {
    pub path: PathBuf,
    pub file_len: u64,
    pub modified_unix_secs: u64,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSummary {
    pub scanned: usize,
    pub cached: usize,
    pub probed: usize,
    pub failed: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCatalog {
    pub version: u32,
    pub plugins: Vec<CatalogEntry>,
    #[serde(default)]
    pub failed: Vec<FailedModule>,
}

impl Default for PluginCatalog {
    fn default() -> Self {
        Self {
            version: CATALOG_VERSION,
            plugins: Vec::new(),
            failed: Vec::new(),
        }
    }
}

fn file_stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some((meta.len(), mtime))
}

impl PluginCatalog {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let bytes = fs::read(path)?;
        let parsed = match serde_json::from_slice::<Self>(&bytes) {
            Ok(cat) if cat.version == CATALOG_VERSION => cat,
            _ => Self::default(),
        };
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self)?;
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Resolve a portable plugin reference `(format, plugin_id)` to a locally
    /// installed binary on this machine.
    pub fn resolve(&self, format: PluginFormat, id: &str) -> Option<&CatalogEntry> {
        self.plugins
            .iter()
            .find(|e| e.format == format && e.id == id && e.path.is_file())
    }

    pub fn instruments(&self) -> Vec<&CatalogEntry> {
        self.plugins
            .iter()
            .filter(|e| e.capabilities.is_instrument)
            .collect()
    }

    pub fn effects(&self) -> Vec<&CatalogEntry> {
        self.plugins
            .iter()
            .filter(|e| e.capabilities.is_effect)
            .collect()
    }

    /// Incrementally scan `directories` (or standard OS plugin dirs when empty),
    /// probing only new or modified binaries inside bounded worker subprocesses.
    pub fn scan_with_worker(
        &mut self,
        directories: &[PathBuf],
        worker_binary: &Path,
        timeout_secs: f64,
        memory_mb: Option<u64>,
    ) -> Result<ScanSummary> {
        let paths = scan_paths(directories)?;
        let live: BTreeSet<PathBuf> = paths.iter().cloned().collect();
        let before = self.plugins.len() + self.failed.len();

        // Keep existing cached entries grouped by binary path if still present on disk.
        let mut cached_ok: BTreeMap<PathBuf, Vec<CatalogEntry>> = BTreeMap::new();
        for entry in std::mem::take(&mut self.plugins) {
            if live.contains(&entry.path) {
                cached_ok.entry(entry.path.clone()).or_default().push(entry);
            }
        }
        let mut cached_err: BTreeMap<PathBuf, FailedModule> = BTreeMap::new();
        for fail in std::mem::take(&mut self.failed) {
            if live.contains(&fail.path) {
                cached_err.insert(fail.path.clone(), fail);
            }
        }
        let kept = cached_ok.values().map(Vec::len).sum::<usize>() + cached_err.len();
        let mut summary = ScanSummary {
            scanned: paths.len(),
            removed: before.saturating_sub(kept),
            ..Default::default()
        };

        for path in paths {
            let Some((len, mtime)) = file_stamp(&path) else {
                continue;
            };
            if let Some(entries) = cached_ok.get(&path) {
                if entries
                    .first()
                    .is_some_and(|e| e.file_len == len && e.modified_unix_secs == mtime)
                {
                    self.plugins.extend(entries.iter().cloned());
                    summary.cached += 1;
                    continue;
                }
            }
            if let Some(fail) = cached_err.get(&path) {
                if fail.file_len == len && fail.modified_unix_secs == mtime {
                    self.failed.push(fail.clone());
                    summary.cached += 1;
                    continue;
                }
            }

            summary.probed += 1;
            match probe_module_isolated(&path, worker_binary, timeout_secs, memory_mb) {
                Ok(descriptors) => {
                    for desc in descriptors {
                        self.plugins
                            .push(entry_from_descriptor(desc, &path, len, mtime));
                    }
                }
                Err(err) => {
                    summary.failed += 1;
                    self.failed.push(FailedModule {
                        path,
                        file_len: len,
                        modified_unix_secs: mtime,
                        error: err.to_string(),
                    });
                }
            }
        }

        self.plugins.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.format.cmp(&b.format))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(summary)
    }
}

fn entry_from_descriptor(
    desc: PluginDescriptor,
    path: &Path,
    file_len: u64,
    modified_unix_secs: u64,
) -> CatalogEntry {
    CatalogEntry {
        format: desc.format,
        id: desc.id,
        name: desc.name,
        vendor: desc.vendor,
        version: desc.version,
        index: desc.index,
        category: desc.category,
        capabilities: desc.capabilities,
        path: desc.path.unwrap_or_else(|| path.to_path_buf()),
        binary_sha256: desc.binary_sha256.unwrap_or_default(),
        file_len,
        modified_unix_secs,
    }
}

fn probe_module_isolated(
    path: &Path,
    worker_binary: &Path,
    timeout_secs: f64,
    memory_mb: Option<u64>,
) -> Result<Vec<PluginDescriptor>> {
    let timeout = Duration::try_from_secs_f64(timeout_secs)
        .ok()
        .filter(|d| !d.is_zero())
        .context("scan timeout must be positive")?;
    let memory = memory_mb
        .map(|mb| {
            (mb as usize)
                .checked_mul(1024 * 1024)
                .context("invalid scan memory limit")
        })
        .transpose()?;
    let probe_index = |index: u32| -> Result<PluginDescriptor> {
        descriptor_from_probe_json(probe_reply(
            worker_binary,
            "plugin-probe",
            path,
            index,
            timeout,
            memory,
        )?)
    };
    let first = probe_index(0)?;
    let count = first.count.min(64);
    let mut all = Vec::with_capacity(count as usize);
    all.push(first);
    for idx in 1..count {
        if let Ok(desc) = probe_index(idx) {
            all.push(desc);
        }
    }
    Ok(all)
}

fn descriptor_from_probe_json(raw: serde_json::Value) -> Result<PluginDescriptor> {
    let format: PluginFormat =
        serde_json::from_value(raw["format"].clone()).context("missing plugin format")?;
    let category: PluginCategory =
        serde_json::from_value(raw["category"].clone()).context("missing plugin category")?;
    let capabilities: PluginCapabilities =
        serde_json::from_value(raw["capabilities"].clone()).context("missing capabilities")?;
    let input_ports = serde_json::from_value(raw["input_ports"].clone()).unwrap_or_default();
    let output_ports = serde_json::from_value(raw["output_ports"].clone()).unwrap_or_default();
    let note_inputs = serde_json::from_value(raw["note_inputs"].clone()).unwrap_or_default();
    let presets = serde_json::from_value(raw["presets"].clone()).unwrap_or_default();
    Ok(PluginDescriptor {
        format,
        id: raw["id"].as_str().unwrap_or_default().to_owned(),
        name: raw["name"].as_str().unwrap_or_default().to_owned(),
        vendor: raw["vendor"].as_str().unwrap_or_default().to_owned(),
        version: raw["version"].as_str().unwrap_or_default().to_owned(),
        index: raw["index"].as_u64().unwrap_or(0) as u32,
        count: raw["count"].as_u64().unwrap_or(1) as u32,
        category,
        capabilities,
        inputs: raw["inputs"].as_u64().unwrap_or(0),
        outputs: raw["outputs"].as_u64().unwrap_or(0),
        input_ports,
        output_ports,
        note_inputs,
        params: Vec::new(),
        presets,
        path: raw["path"].as_str().map(PathBuf::from),
        binary_sha256: raw["binary_sha256"].as_str().map(str::to_owned),
    })
}

fn probe_reply(
    worker_binary: &Path,
    mode: &str,
    path: &Path,
    index: u32,
    timeout: Duration,
    memory: Option<usize>,
) -> Result<serde_json::Value> {
    let work = tempfile::tempdir()?;
    let out_file = work.path().join(format!("probe-{index}.json"));
    let mut cmd = crate::helper(worker_binary);
    cmd.arg(mode)
        .arg(path)
        .arg(index.to_string())
        .arg(&out_file);
    let (status, logs) = crate::batch::worker::supervise(cmd, timeout, memory)?;
    let Some(status) = status else {
        bail!("plugin probe timed out after {timeout:?}");
    };
    if !status.success() {
        let tail = String::from_utf8_lossy(&logs);
        bail!("plugin probe worker failed ({status}): {tail}");
    }
    let body = fs::read(&out_file).context("plugin probe produced no result")?;
    let reply: serde_json::Value =
        serde_json::from_slice(&body).context("invalid plugin probe result")?;
    if let Some(err) = reply["error"].as_str() {
        bail!("{err}");
    }
    ensure!(reply["ok"].is_object(), "missing plugin probe payload");

    Ok(reply["ok"].clone())
}

/// Run the single-module inspector in a bounded copy of the calling
/// program. stdout and stderr are diagnostic logs, never protocol data.
pub fn inspect_isolated(path: &Path, index: u32) -> Result<PluginDescriptor> {
    let reply = probe_reply(
        &std::env::current_exe()?,
        "--inspect-native",
        path,
        index,
        Duration::from_secs(15),
        Some(1024 * 1024 * 1024),
    )?;
    Ok(serde_json::from_value(reply)?)
}

/// Entry point shared by the standalone agent and desktop.
pub fn inspect_worker() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let path = PathBuf::from(args.next().context("missing plugin path")?);
    let index = args
        .next()
        .context("missing index")?
        .to_string_lossy()
        .parse()?;
    let output = PathBuf::from(args.next().context("missing output")?);
    // Wait for the supervisor to install limits and close stdin.
    std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())?;
    let reply = match super::probe(&path, index) {
        Ok(desc) => serde_json::json!({"ok":desc}),
        Err(err) => serde_json::json!({"error":format!("{err:#}")}),
    };
    let out = fs::File::create_new(output)?;
    Ok(serde_json::to_writer(out, &reply)?)
}
