//! OpenPlug ABI v1 specification, decoupled contracts (Headless DSP Core,
//! Modular Views, Modular Themes/Skins), packed real-time event codec, and
//! portable bundle format.
//!
//! This crate has zero runtime, audio-device, or GUI-framework dependencies so
//! DAWs, compilers, plugin SDKs, and AI agents can share one exact contract.
pub mod abi;
pub mod bundle;
pub mod events;
pub mod manifest;
pub mod theme;
pub mod view;

pub use abi::ABI_VERSION;
pub use bundle::{BundleAsset, PluginBundle};
pub use events::{Event, EventKind, NoteExpression, Transport, EVENT_SIZE};
pub use manifest::{
    BusSpec, Capabilities, Manifest, ParamCurve, ParamKind, ParamSpec, PluginCategory,
    TelemetryKind, TelemetrySpec, ToolSpec,
};
pub use theme::{CapStyle, ControlSkin, Palette, ThemeSpec};
pub use view::{
    ControlKind, ControlSize, Emphasis, LayoutKind, ViewNode, ViewSpec, VisualizerKind,
};
