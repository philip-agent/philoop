//! Layer 3: Modular Themes & Control Skins (`ThemeSpec`).
//!
//! Styling is completely decoupled from both DSP (`.wasm`) and layout (`ViewSpec`).
//! Hosts provide a native DAW theme by default, users can swap modular theme
//! packs or individual control skins, and monolith plugin devs may optionally
//! attach a theme hint that the host/user can honor or override.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    pub background: String,
    pub panel: String,
    pub border: String,
    pub accent: String,
    pub accent_secondary: String,
    pub text: String,
    pub muted: String,
    pub warn: String,
    pub meter_low: String,
    pub meter_mid: String,
    pub meter_high: String,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            background: "#1c1d21".into(),
            panel: "#25272d".into(),
            border: "#383b44".into(),
            accent: "#f39c3d".into(),
            accent_secondary: "#5ec47a".into(),
            text: "#eceef2".into(),
            muted: "#8f94a3".into(),
            warn: "#e25d5d".into(),
            meter_low: "#4ec26b".into(),
            meter_mid: "#e5b83b".into(),
            meter_high: "#e25050".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapStyle {
    #[default]
    Flat,
    Beveled,
    RingOnly,
    Hardware,
}

/// Modular styling for how individual controls (knobs, faders, switches) look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlSkin {
    #[serde(default)]
    pub cap: CapStyle,
    /// Knob sweep angle in degrees (e.g. 270.0).
    #[serde(default = "default_sweep")]
    pub sweep_degrees: f32,
    #[serde(default = "default_arc_width")]
    pub arc_width: f32,
    #[serde(default)]
    pub tick_marks: bool,
    #[serde(default = "default_radius")]
    pub corner_radius: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_override: Option<String>,
}

fn default_sweep() -> f32 {
    270.0
}
fn default_arc_width() -> f32 {
    3.0
}
fn default_radius() -> f32 {
    4.0
}

impl Default for ControlSkin {
    fn default() -> Self {
        Self {
            cap: CapStyle::Flat,
            sweep_degrees: default_sweep(),
            arc_width: default_arc_width(),
            tick_marks: false,
            corner_radius: default_radius(),
            accent_override: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub palette: Palette,
    #[serde(default = "default_spacing")]
    pub spacing: f32,
    #[serde(default = "default_font_scale")]
    pub font_scale: f32,
    #[serde(default)]
    pub default_control: ControlSkin,
    /// Optional named modular control skins (e.g. `"knob"`, `"fader"`, `"vintage_knob"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub control_skins: BTreeMap<String, ControlSkin>,
}

fn default_spacing() -> f32 {
    8.0
}
fn default_font_scale() -> f32 {
    1.0
}

impl Default for ThemeSpec {
    fn default() -> Self {
        Self {
            id: "openplug.default".into(),
            name: "OpenPlug Neutral Dark".into(),
            palette: Palette::default(),
            spacing: default_spacing(),
            font_scale: default_font_scale(),
            default_control: ControlSkin::default(),
            control_skins: BTreeMap::new(),
        }
    }
}

impl ThemeSpec {
    /// Resolve the modular skin for a named slot, falling back to `default_control`.
    pub fn skin_for(&self, slot: Option<&str>) -> &ControlSkin {
        slot.and_then(|k| self.control_skins.get(k))
            .unwrap_or(&self.default_control)
    }
}
