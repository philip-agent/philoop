//! PACT (Portable Audio Core Technology) ABI v1 specification, packed
//! real-time event codec, and portable `.pact` bundle format.
//!
//! PACT natively implements OAC (`oac-spec`) and re-exports its manifest,
//! view, and theme types for convenience.
pub mod abi;
pub mod bundle;
pub mod events;
pub mod ui;

pub use abi::ABI_VERSION;
pub use bundle::{BundleAsset, CoreRef, PluginBundle};
pub use events::{
    track_flags, transport_flags, Event, EventKind, NoteExpression, TrackInfo, TrackKind,
    TrackLocation, Transport, EVENT_SIZE,
};
pub use oac_spec::{
    self as oac, manifest, theme, view, BusSpec, CapStyle, Capabilities, ControlKind, ControlSize,
    ControlSkin, Emphasis, LayoutKind, Manifest, Palette, ParamCurve, ParamKind, ParamSpec,
    PluginCategory, TelemetryKind, TelemetrySpec, ThemeSpec, ToolSpec, ViewNode, ViewSpec,
    VisualizerKind,
};
pub use ui::{DisplayKind, FaceplateHeader, FaceplateNode, FaceplateSpec, KnobStyle};
