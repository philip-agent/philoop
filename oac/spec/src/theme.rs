//! Layer 3: Modular Themes & Control Skins (`ThemeSpec`).
//!
//! Styling is decoupled from both DSP (`.wasm`) and layout (`ViewSpec`).
//! PACT v1 plugins MUST ship a valid modular `ThemeSpec` so any OAC-compatible
//! host can render agent-composed dynamic Views (`ViewSpec`) in the plugin's
//! own visual identity, while hosts can also supply a fallback DAW theme or
//! user theme pack.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    pub background: String,
    /// Optional top stop for vertical chassis gradients (`background_top -> background`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_top: Option<String>,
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
    /// Subtle LED/accent glow on active arcs and indicators.
    #[serde(default)]
    pub glow: bool,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            background: "#1c1d21".into(),
            background_top: None,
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
            glow: false,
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
            id: "oac.default".into(),
            name: "OAC Neutral Dark".into(),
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

    /// Resolve a control's modular skin: explicit named `slot`, else an automatic
    /// per-parameter skin (`"param:<key>"`), else `default_control`.
    pub fn skin_for_control(&self, slot: Option<&str>, param: Option<&str>) -> &ControlSkin {
        if let Some(skin) = slot.and_then(|k| self.control_skins.get(k)) {
            return skin;
        }
        if let Some(p) = param {
            let key = format!("param:{p}");
            if let Some(skin) = self.control_skins.get(&key) {
                return skin;
            }
        }
        &self.default_control
    }

    /// Validate that this modular OAC Layer 3 theme has well-formed hex colors
    /// and bounded layout/control metrics.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("theme id must not be empty".into());
        }
        if self.name.trim().is_empty() {
            return Err("theme name must not be empty".into());
        }
        if !self.spacing.is_finite() || !(0.0..=64.0).contains(&self.spacing) {
            return Err(format!("invalid theme spacing {}", self.spacing));
        }
        if !self.font_scale.is_finite() || !(0.5..=3.0).contains(&self.font_scale) {
            return Err(format!("invalid theme font_scale {}", self.font_scale));
        }
        let p = &self.palette;
        for (field, val) in [
            ("background", p.background.as_str()),
            ("panel", p.panel.as_str()),
            ("border", p.border.as_str()),
            ("accent", p.accent.as_str()),
            ("accent_secondary", p.accent_secondary.as_str()),
            ("text", p.text.as_str()),
            ("muted", p.muted.as_str()),
            ("warn", p.warn.as_str()),
            ("meter_low", p.meter_low.as_str()),
            ("meter_mid", p.meter_mid.as_str()),
            ("meter_high", p.meter_high.as_str()),
        ] {
            check_hex(field, val)?;
        }
        if let Some(top) = p.background_top.as_deref() {
            check_hex("background_top", top)?;
        }
        validate_skin("default_control", &self.default_control)?;
        for (k, skin) in &self.control_skins {
            if k.trim().is_empty() {
                return Err("control_skins key must not be empty".into());
            }
            validate_skin(k, skin)?;
        }
        Ok(())
    }
}

fn check_hex(field: &str, value: &str) -> Result<(), String> {
    let raw = value.strip_prefix('#').unwrap_or(value);
    if !matches!(raw.len(), 6 | 8) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "theme palette.{field} must be #RRGGBB or #RRGGBBAA hex, got {value:?}"
        ));
    }
    Ok(())
}

fn validate_skin(name: &str, skin: &ControlSkin) -> Result<(), String> {
    if !skin.sweep_degrees.is_finite() || !(30.0..=360.0).contains(&skin.sweep_degrees) {
        return Err(format!(
            "control skin {name:?} has invalid sweep_degrees {}",
            skin.sweep_degrees
        ));
    }
    if !skin.arc_width.is_finite() || !(0.5..=16.0).contains(&skin.arc_width) {
        return Err(format!(
            "control skin {name:?} has invalid arc_width {}",
            skin.arc_width
        ));
    }
    if !skin.corner_radius.is_finite() || !(0.0..=32.0).contains(&skin.corner_radius) {
        return Err(format!(
            "control skin {name:?} has invalid corner_radius {}",
            skin.corner_radius
        ));
    }
    if let Some(hex) = skin.accent_override.as_deref() {
        check_hex(&format!("control_skins.{name}.accent_override"), hex)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_validates_palette_and_resolves_per_param_skins() {
        let mut theme = ThemeSpec::default();
        theme.palette.background_top = Some("#0f1219".into());
        theme.palette.glow = true;
        theme.control_skins.insert(
            "param:tone/drive".into(),
            ControlSkin {
                cap: CapStyle::RingOnly,
                accent_override: Some("#ffc145".into()),
                ..ControlSkin::default()
            },
        );
        theme.validate().unwrap();
        assert_eq!(
            theme.skin_for_control(None, Some("tone/drive")).cap,
            CapStyle::RingOnly
        );
        assert_eq!(
            theme.skin_for_control(None, Some("other/param")).cap,
            CapStyle::Flat
        );

        theme.palette.accent = "not-a-color".into();
        assert!(theme.validate().is_err());
    }
}
