//! OAC (Open Audio Control) — format-agnostic specification for AI-native
//! control surfaces, typed parameters, live telemetry, structured state,
//! semantic tools, modular Views (`ViewSpec`), and host-native Themes (`ThemeSpec`).
//!
//! Works identically across VST3, CLAP, AU, and PACT audio plugins. Zero Wasm,
//! audio-device, or GUI-framework dependencies.
pub mod manifest;
pub mod theme;
pub mod view;

pub use manifest::{
    BusSpec, Capabilities, Manifest, ParamCurve, ParamKind, ParamSpec, PluginCategory,
    TelemetryKind, TelemetrySpec, ToolSpec, MAX_CHANNELS, MAX_TELEMETRY_FLOATS,
};
pub use theme::{CapStyle, ControlSkin, Palette, ThemeSpec};
pub use view::{
    ControlKind, ControlSize, Emphasis, LayoutKind, ViewNode, ViewSpec, VisualizerKind,
};
