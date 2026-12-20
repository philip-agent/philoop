//! Layer 2: Modular, composable UI Views (`ViewSpec`).
//!
//! Views are completely decoupled from both the DSP `.wasm` core and visual
//! styling (`ThemeSpec`). A plugin may ship zero Views (leaving the host to
//! render its own stock UI), ship multiple modular Views (`"macro"`, `"full"`),
//! or let an AI agent synthesize a temporary just-in-time View on the fly.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    Row,
    Column,
    Grid,
    Group,
    Tabs,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    Knob,
    Fader,
    Toggle,
    Select,
    XyPad,
    Envelope,
    EqCurve,
    Button,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualizerKind {
    Meter,
    Scope,
    Spectrum,
    ResponseCurve,
    VoiceLeds,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlSize {
    Sm,
    #[default]
    Md,
    Lg,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Emphasis {
    #[default]
    Normal,
    Accent,
    Muted,
    Warn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
pub enum ViewNode {
    Layout {
        kind: LayoutKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<u32>,
        #[serde(default)]
        children: Vec<ViewNode>,
    },
    Control {
        kind: ControlKind,
        /// Parameter key (`ParamSpec::key`) or state JSON pointer when bound to a single control.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        param: Option<String>,
        /// Secondary parameter key (e.g., Y-axis on `XyPad`, or `[a, d, s, r]` on `Envelope`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        params: Vec<String>,
        /// Semantic tool name triggered by `Button`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_args: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default)]
        size: ControlSize,
        #[serde(default)]
        emphasis: Emphasis,
        /// Optional skin slot override (e.g., `"vintage_knob"`), resolved against active ThemeSpec.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skin: Option<String>,
    },
    Visualizer {
        kind: VisualizerKind,
        /// Telemetry key (`TelemetrySpec::key`).
        telemetry: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
    },
    Label {
        text: String,
        #[serde(default)]
        emphasis: Emphasis,
    },
    Spacer {
        #[serde(default)]
        size: ControlSize,
    },
}

/// A named modular UI surface bound purely to a plugin's parameters, state,
/// telemetry streams, and tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewSpec {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_height: Option<f32>,
    /// Optional theme hint ID; hosts may ignore or let the user override with DAW theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_hint: Option<String>,
    pub root: ViewNode,
}
