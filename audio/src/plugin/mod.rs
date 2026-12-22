//! Unified native CLAP 1.x and VST3 plugin host (instruments and effects).
//!
//! All plugin hosting runs either in a disposable worker subprocess (scanning,
//! probing, Batch renders) or on the `Session` render/UI thread — never inside
//! the hardware audio device callback (`philoop-output`).
pub mod catalog;
pub mod clap;
pub mod vst3;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
};

/// Maximum serialized plugin state size (64 MiB), shared across CLAP, VST3, and Batch.
pub const MAX_STATE: usize = 64 << 20;

/// Supported native plugin standards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginFormat {
    Clap,
    Vst3,
}

impl PluginFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clap => "clap",
            Self::Vst3 => "vst3",
        }
    }
}

/// Primary musical role reported by the plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCategory {
    Instrument,
    Effect,
    Other,
}

/// Honest advertisement of what a plugin supports headlessly vs. behind its GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCapabilities {
    pub is_instrument: bool,
    pub is_effect: bool,
    pub has_params: bool,
    pub param_count: usize,
    pub has_state: bool,
    pub has_presets: bool,
    pub has_gui: bool,
    pub supports_note_input: bool,
    pub audio_inputs: usize,
    pub audio_outputs: usize,
    pub latency_samples: u32,
    pub tail_samples: u32,
    /// True only for plugins exposing a readable structured state document.
    /// Standard CLAP/VST3 plugins use opaque binary state blobs (`false`).
    pub structured_state: bool,
    /// True only for plugins exposing high-level semantic/MCP actions directly.
    /// Standard CLAP/VST3 plugins expose flat parameters only (`false`).
    pub custom_tools: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPortInfo {
    pub id: u32,
    pub name: String,
    pub channels: u32,
    pub main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePortInfo {
    pub id: u32,
    pub name: String,
    pub supports_clap: bool,
    pub supports_midi: bool,
}

/// Unified metadata for one host-exposed plugin parameter.
///
/// CLAP parameters use plain values in `[min, max]`. VST3 parameters use
/// normalized values in `[0.0, 1.0]`. Both expose human-readable strings in
/// `display` via `value_to_text` / `getParamStringByValue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamInfo {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub module: String,
    #[serde(default)]
    pub unit: String,
    pub flags: u32,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default)]
    pub steps: u32,
    pub readonly: bool,
    pub automatable: bool,
    pub stepped: bool,
    pub bypass: bool,
}

/// One standard host-discoverable preset (CLAP preset discovery or VST3 program list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetInfo {
    pub index: usize,
    pub list_id: i32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_key: Option<String>,
}

/// Complete probe metadata for one class inside a `.clap` or `.vst3` module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub format: PluginFormat,
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub index: u32,
    pub count: u32,
    pub category: PluginCategory,
    pub capabilities: PluginCapabilities,
    pub inputs: u64,
    pub outputs: u64,
    pub input_ports: Vec<AudioPortInfo>,
    pub output_ports: Vec<AudioPortInfo>,
    pub note_inputs: Vec<NotePortInfo>,
    pub params: Vec<ParamInfo>,
    pub presets: Vec<PresetInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
}

impl PluginDescriptor {
    /// Search parameters by case-insensitive substring across name, module, and
    /// unit, optionally filtered by module/group prefix.
    pub fn search_params(&self, query: &str, group: Option<&str>, limit: usize) -> Vec<&ParamInfo> {
        let q = query.trim().to_ascii_lowercase();
        let g = group.map(|s| s.trim().to_ascii_lowercase());
        self.params
            .iter()
            .filter(|p| {
                if let Some(ref group_q) = g {
                    if !group_q.is_empty()
                        && !p.module.to_ascii_lowercase().starts_with(group_q.as_str())
                    {
                        return false;
                    }
                }
                if q.is_empty() {
                    return true;
                }
                p.name.to_ascii_lowercase().contains(&q)
                    || p.module.to_ascii_lowercase().contains(&q)
                    || p.unit.to_ascii_lowercase().contains(&q)
                    || p.id.to_string() == q
            })
            .take(if limit == 0 { usize::MAX } else { limit })
            .collect()
    }

    /// Count exposed parameters grouped by module/unit path.
    pub fn param_groups(&self) -> BTreeMap<String, usize> {
        let mut groups = BTreeMap::new();
        for p in &self.params {
            let key = if p.module.is_empty() {
                "General".to_owned()
            } else {
                p.module.clone()
            };
            *groups.entry(key).or_insert(0) += 1;
        }
        groups
    }

    /// Convert to the `philoop-render probe` JSON shape, keeping all legacy
    /// keys intact while adding `format`, `category`, `capabilities`,
    /// `note_inputs`, `presets`, `latency_samples`, and `tail_samples`.
    pub fn to_probe_json(&self) -> Value {
        let mut params = serde_json::Map::new();
        for p in &self.params {
            let mut row = json!({
                "name": p.name,
                "module": p.module,
                "unit": p.unit,
                "flags": p.flags,
                "min": p.min,
                "max": p.max,
                "default": p.default,
                "value": p.value,
                "steps": p.steps,
                "readonly": p.readonly,
                "automatable": p.automatable,
                "stepped": p.stepped,
                "bypass": p.bypass,
            });
            if let Some(ref display) = p.display {
                row["display"] = json!(display);
            }
            params.insert(p.id.to_string(), row);
        }
        let mut out = json!({
            "format": self.format,
            "name": self.name,
            "id": self.id,
            "vendor": self.vendor,
            "version": self.version,
            "index": self.index,
            "count": self.count,
            "category": self.category,
            "capabilities": self.capabilities,
            "inputs": self.inputs,
            "outputs": self.outputs,
            "input_buses": self.input_ports.len(),
            "output_buses": self.output_ports.len(),
            "input_ports": self.input_ports,
            "output_ports": self.output_ports,
            "note_inputs": self.note_inputs,
            "latency_samples": self.capabilities.latency_samples,
            "tail_samples": self.capabilities.tail_samples,
            "state": self.capabilities.has_state,
            "presets": self.presets,
            "params": Value::Object(params),
        });
        if let Some(ref path) = self.path {
            out["path"] = json!(path);
        }
        if let Some(ref hash) = self.binary_sha256 {
            out["binary_sha256"] = json!(hash);
        }
        out
    }
}

/// Sample-accurate event delivered inside a single `process()` block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PluginEvent {
    NoteOn {
        frame: u32,
        channel: u8,
        key: u8,
        /// Velocity in `0.0..=1.0`.
        velocity: f32,
        /// Optional unique voice identifier (`-1` if unassigned).
        note_id: i32,
    },
    NoteOff {
        frame: u32,
        channel: u8,
        key: u8,
        /// Release velocity in `0.0..=1.0`.
        velocity: f32,
        note_id: i32,
    },
    NoteChoke {
        frame: u32,
        channel: u8,
        key: u8,
        note_id: i32,
    },
    MidiCc {
        frame: u32,
        channel: u8,
        cc: u8,
        value: u8,
    },
    PitchBend {
        frame: u32,
        channel: u8,
        /// Signed 14-bit pitch bend (`-8192..=8191`, `0` = center).
        value: i16,
    },
    ParamChange {
        frame: u32,
        id: u32,
        /// Plain value for CLAP; normalized `0.0..=1.0` for VST3.
        value: f64,
    },
}

impl PluginEvent {
    pub fn frame(&self) -> u32 {
        match *self {
            Self::NoteOn { frame, .. }
            | Self::NoteOff { frame, .. }
            | Self::NoteChoke { frame, .. }
            | Self::MidiCc { frame, .. }
            | Self::PitchBend { frame, .. }
            | Self::ParamChange { frame, .. } => frame,
        }
    }
}

/// Musical transport snapshot at the start of a processing block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransportInfo {
    pub playing: bool,
    /// The host records during this block.
    pub recording: bool,
    pub sample_pos: i64,
    pub tempo: f64,
    pub ppq_pos: f64,
    pub bar_start_ppq: f64,
    pub bar_number: i32,
    pub time_sig_num: i32,
    pub time_sig_den: i32,
    /// The range Repeat plays over and over, if it is on.
    pub looping: Option<LoopRange>,
}

/// A loop in samples and in quarter notes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoopRange {
    pub start_sample: i64,
    pub end_sample: i64,
    pub start_ppq: f64,
    pub end_ppq: f64,
}

impl Default for TransportInfo {
    fn default() -> Self {
        Self {
            playing: false,
            recording: false,
            sample_pos: 0,
            tempo: 120.0,
            ppq_pos: 0.0,
            bar_start_ppq: 0.0,
            bar_number: 0,
            time_sig_num: 4,
            time_sig_den: 4,
            looping: None,
        }
    }
}

impl From<&pact_spec::Transport> for TransportInfo {
    /// The same transport a PACT plugin hears, for a CLAP or VST3 plugin.
    /// A value the PACT host doesn't give keeps its default.
    fn from(t: &pact_spec::Transport) -> Self {
        use pact_spec::transport_flags as f;
        let base = Self::default();
        let has = |flag| t.flags & flag == flag;
        Self {
            playing: has(f::IS_PLAYING),
            recording: has(f::IS_RECORDING),
            sample_pos: t.sample_pos,
            tempo: if has(f::HAS_TEMPO) {
                t.tempo
            } else {
                base.tempo
            },
            ppq_pos: if has(f::HAS_BEATS_TIMELINE) {
                t.ppq_pos
            } else {
                base.ppq_pos
            },
            bar_start_ppq: if has(f::HAS_BAR_POSITION) {
                t.bar_start_ppq
            } else {
                base.bar_start_ppq
            },
            bar_number: if has(f::HAS_BAR_POSITION) {
                t.bar_number
            } else {
                base.bar_number
            },
            time_sig_num: if has(f::HAS_TIME_SIGNATURE) {
                t.time_sig_num as i32
            } else {
                base.time_sig_num
            },
            time_sig_den: if has(f::HAS_TIME_SIGNATURE) {
                t.time_sig_den as i32
            } else {
                base.time_sig_den
            },
            looping: has(f::IS_LOOP_ACTIVE).then_some(LoopRange {
                start_sample: t.loop_start_sample,
                end_sample: t.loop_end_sample,
                start_ppq: t.loop_start_ppq,
                end_ppq: t.loop_end_ppq,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessMode {
    Realtime,
    Offline,
}

/// Native OS parent window handle for embedding plugin editors (Phase 3).
#[derive(Debug, Clone, Copy)]
pub enum NativeWindow {
    Win32(*mut c_void),
    Cocoa(*mut c_void),
    X11(u64),
}

// SAFETY: OS window identifiers are opaque numeric/handle values passed across
// the host boundary; native GUI calls are always dispatched on the UI thread.
unsafe impl Send for NativeWindow {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuiSize {
    pub width: u32,
    pub height: u32,
}

/// Persistent, stateful native plugin instance shared across CLAP and VST3.
pub trait PluginInstance: Send {
    fn descriptor(&self) -> &PluginDescriptor;

    fn capabilities(&self) -> &PluginCapabilities {
        &self.descriptor().capabilities
    }

    /// Prepare audio/event buffers and transition the plugin to active processing.
    fn activate(&mut self, sample_rate: f64, max_block: usize, mode: ProcessMode) -> Result<()>;

    /// Stop processing and deactivate the plugin (keeps state intact).
    fn deactivate(&mut self);

    /// Clear active voices and delay tails without losing parameters or state.
    fn reset(&mut self);

    /// Process one planar `f32` block of `frames` samples.
    ///
    /// `inputs` may be empty for 0-input instruments; `outputs` receives main
    /// stereo (or plugin-native channel count) output. Returns any outgoing
    /// parameter changes emitted by the plugin during the block.
    fn process(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        frames: usize,
        events: &[PluginEvent],
        transport: &TransportInfo,
    ) -> Result<Vec<PluginEvent>>;

    /// Snapshot current metadata and values for all host-exposed parameters.
    fn params(&mut self) -> Result<Vec<ParamInfo>>;

    /// Read one parameter's current value (plain for CLAP, normalized for VST3).
    fn get_param(&mut self, id: u32) -> Result<f64>;

    /// Set one parameter immediately outside or between audio blocks.
    fn set_param(&mut self, id: u32, value: f64) -> Result<()>;

    /// Format a parameter value into human-readable units (e.g. `"800.0 Hz"`).
    fn format_param(&mut self, id: u32, value: f64) -> Option<String>;

    /// Parse human-readable text (e.g. `"800 Hz"`) into a parameter value.
    fn parse_param(&mut self, id: u32, text: &str) -> Option<f64>;

    /// Capture opaque plugin state (for CLAP: single stream; for VST3:
    /// combined component + controller envelope).
    fn save_state(&mut self) -> Result<Option<Vec<u8>>>;

    /// Restore a previously captured state blob.
    fn load_state(&mut self, bytes: &[u8]) -> Result<()>;

    /// List standard host-discoverable presets (empty if plugin uses its own GUI browser).
    fn list_presets(&mut self) -> Vec<PresetInfo>;

    /// Load a preset previously returned by `list_presets`.
    fn load_preset(&mut self, preset: &PresetInfo) -> Result<()>;

    fn latency_samples(&self) -> u32 {
        self.descriptor().capabilities.latency_samples
    }

    fn tail_samples(&self) -> u32 {
        self.descriptor().capabilities.tail_samples
    }

    /// Service pending plugin main-thread callbacks (required for GUI and async updates).
    fn poll_main_thread(&mut self) -> Result<()> {
        Ok(())
    }

    /// Attach the plugin's native editor view to `parent` and return its initial size.
    fn open_gui(&mut self, _parent: NativeWindow) -> Result<GuiSize> {
        bail!("plugin does not expose a native GUI")
    }

    /// Detach and destroy the plugin's native editor view without resetting DSP state.
    fn close_gui(&mut self) {}

    /// Request a new editor size (used when the wrapper window is resized).
    fn resize_gui(&mut self, _width: u32, _height: u32) -> Result<GuiSize> {
        bail!("plugin GUI is not open")
    }
}

/// Detect plugin format and resolve a `.clap` or `.vst3` file or bundle path
/// to the loadable native binary on the current OS.
pub fn resolve_module_binary(path: &Path) -> Result<(PluginFormat, PathBuf)> {
    ensure!(
        path.exists(),
        "plugin path does not exist: {}",
        path.display()
    );
    let abs = std::path::absolute(path)?;
    if abs.is_file() {
        let ext = abs
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        return match ext.as_str() {
            "clap" => Ok((PluginFormat::Clap, abs)),
            "vst3" => Ok((PluginFormat::Vst3, abs)),
            "so" => {
                // Linux VST3 bundles store `<Name>.so` inside `<Name>.vst3/Contents/<arch>-linux/`.
                if abs.ancestors().any(|a| {
                    a.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("vst3"))
                }) {
                    Ok((PluginFormat::Vst3, abs))
                } else {
                    bail!("unrecognized plugin file {}", abs.display())
                }
            }
            _ => {
                // macOS `.clap` / `.vst3` bundles store an extensionless Mach-O inside `Contents/MacOS/`.
                if let Some(bundle) = abs.ancestors().find(|a| {
                    a.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("clap") || e.eq_ignore_ascii_case("vst3")
                    })
                }) {
                    let format = if bundle
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("clap"))
                    {
                        PluginFormat::Clap
                    } else {
                        PluginFormat::Vst3
                    };
                    return Ok((format, abs));
                }
                bail!("expected a .clap or .vst3 module: {}", abs.display())
            }
        };
    }

    // Directory bundle resolution (`Foo.vst3/` or `Foo.clap/`).
    let ext = abs
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let format = match ext.as_str() {
        "clap" => PluginFormat::Clap,
        "vst3" => PluginFormat::Vst3,
        _ => bail!(
            "expected a .clap or .vst3 bundle or file: {}",
            abs.display()
        ),
    };
    let stem = abs
        .file_stem()
        .and_then(|s| s.to_str())
        .context("invalid bundle name")?;

    #[cfg(target_os = "windows")]
    let subdir = {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64-win"
        } else {
            "x86_64-win"
        };
        abs.join("Contents").join(arch)
    };
    #[cfg(target_os = "macos")]
    let subdir = abs.join("Contents").join("MacOS");
    #[cfg(all(unix, not(target_os = "macos")))]
    let subdir = {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64-linux"
        } else {
            "x86_64-linux"
        };
        abs.join("Contents").join(arch)
    };

    ensure!(
        subdir.is_dir(),
        "bundle {} has no binary directory {}",
        abs.display(),
        subdir.display()
    );

    // Prefer exact stem match first, then fall back to the first matching binary file.
    #[cfg(target_os = "windows")]
    let exact = subdir.join(format!("{stem}.{ext}"));
    #[cfg(target_os = "macos")]
    let exact = subdir.join(stem);
    #[cfg(all(unix, not(target_os = "macos")))]
    let exact = subdir.join(if format == PluginFormat::Vst3 {
        format!("{stem}.so")
    } else {
        format!("{stem}.clap")
    });

    if exact.is_file() {
        return Ok((format, exact));
    }

    for entry in fs::read_dir(&subdir)?.flatten() {
        let candidate = entry.path();
        if !candidate.is_file() {
            continue;
        }
        #[cfg(target_os = "windows")]
        let matches = candidate
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(&ext));
        #[cfg(target_os = "macos")]
        let matches = true;
        #[cfg(all(unix, not(target_os = "macos")))]
        let matches = candidate.extension().is_some_and(|e| {
            if format == PluginFormat::Vst3 {
                e.eq_ignore_ascii_case("so")
            } else {
                e.eq_ignore_ascii_case("clap")
            }
        });
        if matches {
            return Ok((format, candidate));
        }
    }
    bail!(
        "no loadable binary found inside bundle {} ({})",
        abs.display(),
        subdir.display()
    )
}

/// Default OS search directories for CLAP and VST3 plugins.
pub fn default_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::home_dir();
    if cfg!(windows) {
        let common = std::env::var_os("COMMONPROGRAMFILES")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:/Program Files/Common Files"));
        for base in
            std::iter::once(common).chain(home.map(|h| h.join("AppData/Local/Programs/Common")))
        {
            dirs.extend([base.join("CLAP"), base.join("VST3")]);
        }
    } else if cfg!(target_os = "macos") {
        for base in std::iter::once(PathBuf::from("/")).chain(home) {
            let root = base.join("Library/Audio/Plug-Ins");
            dirs.extend([root.join("CLAP"), root.join("VST3")]);
        }
    } else {
        if let Some(home) = home {
            dirs.extend([home.join(".clap"), home.join(".vst3")]);
        }
        for root in [Path::new("/usr/lib"), Path::new("/usr/local/lib")] {
            dirs.extend([root.join("clap"), root.join("vst3")]);
        }
    }
    dirs
}

/// Discover loadable `.clap` and `.vst3` binary paths across standard OS folders
/// (or custom directories if `directories` is non-empty).
pub fn scan_paths(directories: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut dirs: Vec<PathBuf> = if directories.is_empty() {
        default_search_dirs()
    } else {
        directories.to_vec()
    };
    let mut found = BTreeSet::new();
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if entry.metadata()?.file_attributes() & 0x400 != 0 {
                        continue;
                    }
                }
                let is_bundle = path.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("vst3") || e.eq_ignore_ascii_case("clap")
                });
                if is_bundle {
                    if let Ok((_, binary)) = resolve_module_binary(&path) {
                        found.insert(binary);
                    }
                    continue;
                }
                dirs.push(path);
            } else if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("vst3") || s.eq_ignore_ascii_case("clap"))
                && path.is_file()
            {
                found.insert(std::path::absolute(path)?);
            }
        }
    }
    Ok(found.into_iter().collect())
}

/// Open a live, persistent CLAP or VST3 plugin instance at factory class `index`.
pub fn open(path: &Path, index: u32) -> Result<Box<dyn PluginInstance>> {
    let (format, binary) = resolve_module_binary(path)?;
    match format {
        PluginFormat::Clap => Ok(Box::new(clap::ClapPlugin::open(&binary, index)?)),
        PluginFormat::Vst3 => Ok(Box::new(vst3::Vst3Plugin::open(&binary, index)?)),
    }
}

/// Probe one class inside a `.clap` or `.vst3` module and return its unified descriptor.
pub fn probe(path: &Path, index: u32) -> Result<PluginDescriptor> {
    let (format, binary) = resolve_module_binary(path)?;
    let hash = crate::batch::sha(&binary)?;
    let mut desc = match format {
        PluginFormat::Clap => clap::probe(&binary, index)?,
        PluginFormat::Vst3 => vst3::probe(&binary, index)?,
    };
    ensure!(
        crate::batch::sha(&binary)? == hash,
        "plugin binary changed during probe"
    );
    desc.path = Some(binary);
    desc.binary_sha256 = Some(hash);
    Ok(desc)
}

/// Probe every class exposed by a `.clap` or `.vst3` module.
pub fn probe_all(path: &Path) -> Result<Vec<PluginDescriptor>> {
    let first = probe(path, 0)?;
    let count = first.count;
    let mut all = Vec::with_capacity(count as usize);
    all.push(first);
    for idx in 1..count {
        all.push(probe(path, idx)?);
    }
    Ok(all)
}
