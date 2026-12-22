//! Format-agnostic self-describing audio plugin manifest (OAC v1).
//! Used natively by PACT cores and bridged from VST3 / CLAP / AU plugins.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// Maximum audio channels per direction (in or out) across OAC manifests.
pub const MAX_CHANNELS: u32 = 64;
/// Maximum telemetry floats per readout call across OAC manifests.
pub const MAX_TELEMETRY_FLOATS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCategory {
    Instrument,
    Effect,
    Utility,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusSpec {
    pub name: String,
    pub channels: u32,
    #[serde(default)]
    pub main: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamKind {
    #[default]
    Float,
    Int,
    Bool,
    Enum,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamCurve {
    #[default]
    Linear,
    Log,
    Exp,
    /// Power skew exponent encoded via `skew` on `ParamSpec`.
    Skew,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamSpec {
    pub id: u32,
    /// Stable identifier path (e.g., `"filter/cutoff"`).
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub kind: ParamKind,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    #[serde(default)]
    pub curve: ParamCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skew: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default = "default_true")]
    pub automatable: bool,
    #[serde(default)]
    pub modulatable: bool,
    #[serde(default)]
    pub readonly: bool,
}

fn default_true() -> bool {
    true
}

impl ParamSpec {
    /// Map a normalized `[0, 1]` UI value to a plain parameter value using the declared curve.
    pub fn denormalize(&self, norm: f64) -> f64 {
        let t = norm.clamp(0.0, 1.0);
        let raw = match self.curve {
            ParamCurve::Linear => self.min + (self.max - self.min) * t,
            ParamCurve::Log if self.min > 0.0 && self.max > self.min => {
                self.min * (self.max / self.min).powf(t)
            }
            ParamCurve::Exp if self.min > 0.0 && self.max > self.min => {
                let ratio = (self.max / self.min).ln();
                self.min * (ratio * t * t).exp()
            }
            ParamCurve::Skew => {
                let exp = self.skew.unwrap_or(1.0).max(0.05);
                self.min + (self.max - self.min) * t.powf(exp)
            }
            _ => self.min + (self.max - self.min) * t,
        };
        match self.kind {
            ParamKind::Int | ParamKind::Enum => raw.round().clamp(self.min, self.max),
            ParamKind::Bool => {
                if t >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            ParamKind::Float => raw.clamp(self.min, self.max),
        }
    }

    /// Map a plain parameter value to normalized `[0, 1]` UI travel.
    pub fn normalize(&self, value: f64) -> f64 {
        let v = value.clamp(self.min, self.max);
        if (self.max - self.min).abs() < f64::EPSILON {
            return 0.0;
        }
        match self.curve {
            ParamCurve::Linear => ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0),
            ParamCurve::Log if self.min > 0.0 && self.max > self.min => {
                ((v / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0)
            }
            ParamCurve::Exp if self.min > 0.0 && self.max > self.min => {
                let norm_log = ((v / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0);
                norm_log.sqrt()
            }
            ParamCurve::Skew => {
                let exp = self.skew.unwrap_or(1.0).max(0.05);
                ((v - self.min) / (self.max - self.min))
                    .clamp(0.0, 1.0)
                    .powf(1.0 / exp)
            }
            _ => ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0),
        }
    }

    /// Default human-readable formatting when the plugin does not export `op_format_param`.
    pub fn format_default(&self, value: f64) -> String {
        match self.kind {
            ParamKind::Bool => {
                if value >= 0.5 {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            ParamKind::Enum => {
                let idx = (value.round() as isize).max(0) as usize;
                self.labels
                    .get(idx)
                    .cloned()
                    .unwrap_or_else(|| idx.to_string())
            }
            ParamKind::Int => {
                let n = value.round() as i64;
                if self.unit.is_empty() {
                    format!("{n}")
                } else {
                    format!("{n} {}", self.unit)
                }
            }
            ParamKind::Float => {
                if self.unit.eq_ignore_ascii_case("hz") && value.abs() >= 1000.0 {
                    format!("{:.2} kHz", value / 1000.0)
                } else if self.unit == "%" {
                    format!("{:.1}%", value * 100.0)
                } else if self.unit.is_empty() {
                    format!("{value:.3}")
                } else {
                    format!("{value:.2} {}", self.unit)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryKind {
    Meter,
    Curve,
    Scope,
    Spectrum,
    Voices,
    Scalar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetrySpec {
    pub id: u32,
    pub key: String,
    pub name: String,
    pub kind: TelemetryKind,
    /// Fixed number of `f32` elements (e.g., 2 for stereo peak meter, 64 for curve).
    pub len: u32,
}

/// An optional semantic action a plugin exposes directly to AI agents / MCP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema describing the arguments object.
    #[serde(default)]
    pub input_schema: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    #[serde(default)]
    pub note_input: bool,
    #[serde(default)]
    pub poly_expression: bool,
    #[serde(default)]
    pub structured_state: bool,
    #[serde(default)]
    pub custom_tools: bool,
    #[serde(default)]
    pub transport: bool,
    #[serde(default)]
    pub sidechain: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub version: String,
    pub category: PluginCategory,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub audio_inputs: Vec<BusSpec>,
    #[serde(default)]
    pub audio_outputs: Vec<BusSpec>,
    #[serde(default)]
    pub latency_samples: u32,
    #[serde(default)]
    pub tail_samples: u32,
    #[serde(default)]
    pub voices: u32,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    #[serde(default)]
    pub telemetry: Vec<TelemetrySpec>,
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_schema: Option<Value>,
}

impl Manifest {
    pub fn total_input_channels(&self) -> u32 {
        self.audio_inputs.iter().map(|b| b.channels).sum()
    }

    pub fn total_output_channels(&self) -> u32 {
        self.audio_outputs.iter().map(|b| b.channels).sum()
    }

    pub fn param_by_id(&self, id: u32) -> Option<&ParamSpec> {
        self.params.iter().find(|p| p.id == id)
    }

    pub fn param_by_key(&self, key: &str) -> Option<&ParamSpec> {
        self.params.iter().find(|p| p.key == key)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("manifest id must not be empty".into());
        }
        if self.name.trim().is_empty() {
            return Err("manifest name must not be empty".into());
        }
        let in_ch = self.total_input_channels();
        let out_ch = self.total_output_channels();
        if in_ch > MAX_CHANNELS {
            return Err(format!(
                "input channels {in_ch} exceed limit {MAX_CHANNELS}"
            ));
        }
        if out_ch == 0 || out_ch > MAX_CHANNELS {
            return Err(format!(
                "output channels {out_ch} must be in 1..={MAX_CHANNELS}"
            ));
        }
        let mut param_ids = BTreeSet::new();
        let mut param_keys = BTreeSet::new();
        for p in &self.params {
            if !param_ids.insert(p.id) {
                return Err(format!("duplicate parameter id {}", p.id));
            }
            if p.key.trim().is_empty() || !param_keys.insert(p.key.as_str()) {
                return Err(format!("invalid or duplicate parameter key {:?}", p.key));
            }
            if !p.min.is_finite() || !p.max.is_finite() || !p.default.is_finite() {
                return Err(format!("non-finite bounds on parameter {}", p.key));
            }
            if p.min > p.max {
                return Err(format!(
                    "parameter {} min ({}) > max ({})",
                    p.key, p.min, p.max
                ));
            }
            if p.default < p.min || p.default > p.max {
                return Err(format!(
                    "parameter {} default ({}) outside {}..={}",
                    p.key, p.default, p.min, p.max
                ));
            }
        }
        let mut tel_ids = BTreeSet::new();
        for t in &self.telemetry {
            if !tel_ids.insert(t.id) {
                return Err(format!("duplicate telemetry id {}", t.id));
            }
            if t.len == 0 || t.len as usize > MAX_TELEMETRY_FLOATS {
                return Err(format!("invalid telemetry length {} for {}", t.len, t.key));
            }
        }
        let mut tool_names = BTreeSet::new();
        for tool in &self.tools {
            if tool.name.trim().is_empty() || !tool_names.insert(tool.name.as_str()) {
                return Err(format!("invalid or duplicate tool {:?}", tool.name));
            }
        }
        Ok(())
    }
}
