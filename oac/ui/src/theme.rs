//! Theme & modular control-skin resolution for OAC Layer 3 (`ThemeSpec`).
//!
//! Styling is decoupled from DSP and View layout: hosts resolve a plugin's
//! modular `ThemeSpec` (mandatory on PACT v1 bundles) or fall back to a host
//! DAW theme pack when none is provided.
use egui::Color32;
use oac_spec::{ControlSkin, Emphasis, ThemeSpec};

/// Parse `#RRGGBB` or `#RRGGBBAA` into an `egui::Color32`.
pub fn parse_hex_color(hex: &str) -> Option<Color32> {
    let s = hex.strip_prefix('#').unwrap_or(hex);
    match s.len() {
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some(Color32::from_rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            let a = u8::from_str_radix(&s[6..8], 16).ok()?;
            Some(Color32::from_rgba_unmultiplied(r, g, b, a))
        }
        _ => None,
    }
}

/// Pre-parsed color palette and layout metrics derived from an OAC [`ThemeSpec`].
#[derive(Debug, Clone)]
pub struct ResolvedTheme {
    pub spec: ThemeSpec,
    pub background: Color32,
    pub background_top: Option<Color32>,
    pub panel: Color32,
    pub screen: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub accent_secondary: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub warn: Color32,
    pub meter_low: Color32,
    pub meter_mid: Color32,
    pub meter_high: Color32,
    pub glow: bool,
    pub spacing: f32,
    pub font_scale: f32,
}

impl Default for ResolvedTheme {
    fn default() -> Self {
        Self::from_spec(ThemeSpec::default())
    }
}

impl ResolvedTheme {
    pub fn from_spec(spec: ThemeSpec) -> Self {
        let p = &spec.palette;
        Self {
            background: parse_hex_color(&p.background)
                .unwrap_or(Color32::from_rgb(0x1c, 0x1d, 0x21)),
            background_top: p.background_top.as_deref().and_then(parse_hex_color),
            panel: parse_hex_color(&p.panel).unwrap_or(Color32::from_rgb(0x25, 0x27, 0x2d)),
            screen: parse_hex_color(&p.screen).unwrap_or(Color32::from_rgb(0x08, 0x0a, 0x0f)),
            border: parse_hex_color(&p.border).unwrap_or(Color32::from_rgb(0x38, 0x3b, 0x44)),
            accent: parse_hex_color(&p.accent).unwrap_or(Color32::from_rgb(0xf3, 0x9c, 0x3d)),
            accent_secondary: parse_hex_color(&p.accent_secondary)
                .unwrap_or(Color32::from_rgb(0x5e, 0xc4, 0x7a)),
            text: parse_hex_color(&p.text).unwrap_or(Color32::from_rgb(0xec, 0xee, 0xf2)),
            muted: parse_hex_color(&p.muted).unwrap_or(Color32::from_rgb(0x8f, 0x94, 0xa3)),
            warn: parse_hex_color(&p.warn).unwrap_or(Color32::from_rgb(0xe2, 0x5d, 0x5d)),
            meter_low: parse_hex_color(&p.meter_low).unwrap_or(Color32::from_rgb(0x4e, 0xc2, 0x6b)),
            meter_mid: parse_hex_color(&p.meter_mid).unwrap_or(Color32::from_rgb(0xe5, 0xb8, 0x3b)),
            meter_high: parse_hex_color(&p.meter_high)
                .unwrap_or(Color32::from_rgb(0xe2, 0x50, 0x50)),
            glow: p.glow,
            spacing: spec.spacing.clamp(2.0, 24.0),
            font_scale: spec.font_scale.clamp(0.7, 2.0),
            spec,
        }
    }

    pub fn skin(&self, slot: Option<&str>) -> &ControlSkin {
        self.spec.skin_for(slot)
    }

    pub fn skin_for_control(&self, slot: Option<&str>, param: Option<&str>) -> &ControlSkin {
        self.spec.skin_for_control(slot, param)
    }

    pub fn accent_for(&self, emphasis: Emphasis, skin: &ControlSkin) -> Color32 {
        if let Some(hex) = skin.accent_override.as_deref() {
            if let Some(c) = parse_hex_color(hex) {
                return c;
            }
        }
        match emphasis {
            Emphasis::Normal => self.accent,
            Emphasis::Accent => self.accent_secondary,
            Emphasis::Muted => self.muted,
            Emphasis::Warn => self.warn,
        }
    }

    pub fn text_for(&self, emphasis: Emphasis) -> Color32 {
        match emphasis {
            Emphasis::Normal => self.text,
            Emphasis::Accent => self.accent,
            Emphasis::Muted => self.muted,
            Emphasis::Warn => self.warn,
        }
    }
}

pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}
