//! Optional portable monolithic UI (`FaceplateSpec`) embedded inside a `.pact`
//! bundle and loaded deterministically by the host when opening a plugin.
//!
//! Architectural separation:
//! - **`FaceplateSpec` (this module, PACT)** is plugin-owned monolithic UI: the
//!   plugin controls its own palette, gradients, recessed displays (envelope,
//!   waveshaper, filter curve, meters), custom knobs, and layout, carried inside
//!   the `.pact` bundle so it looks and feels like a bespoke instrument on every OS.
//! - **OAC (`oac_spec::ViewSpec`)** is strictly for AI agents to inspect/control
//!   plugins and synthesize temporary focused task surfaces on demand.
use oac_spec::{CapStyle, ControlSkin, Manifest, Palette as OacPalette, ThemeSpec};
use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

fn default_true() -> bool {
    true
}
fn default_corner_radius() -> f32 {
    8.0
}
fn default_gap() -> f32 {
    10.0
}
fn default_knob_radius() -> f32 {
    24.0
}
fn default_fader_height() -> f32 {
    92.0
}
fn default_display_height() -> f32 {
    88.0
}
fn default_xy_size() -> f32 {
    120.0
}
fn default_text_size() -> f32 {
    12.0
}
fn default_spacer() -> f32 {
    8.0
}

/// Plugin-owned faceplate color palette and finish.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceplateStyle {
    #[serde(default = "default_bg_top")]
    pub bg_top: String,
    #[serde(default = "default_bg_bottom")]
    pub bg_bottom: String,
    #[serde(default = "default_surface")]
    pub surface: String,
    #[serde(default = "default_screen")]
    pub screen: String,
    #[serde(default = "default_border")]
    pub border: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default = "default_accent_alt")]
    pub accent_alt: String,
    #[serde(default = "default_text")]
    pub text: String,
    #[serde(default = "default_muted")]
    pub muted: String,
    #[serde(default = "default_corner_radius")]
    pub corner_radius: f32,
    #[serde(default = "default_true")]
    pub glow: bool,
}

fn default_bg_top() -> String {
    "#11141b".into()
}
fn default_bg_bottom() -> String {
    "#1a1f29".into()
}
fn default_surface() -> String {
    "#1f2531".into()
}
fn default_screen() -> String {
    "#080a0f".into()
}
fn default_border() -> String {
    "#323a4a".into()
}
fn default_accent() -> String {
    "#ff6b2b".into()
}
fn default_accent_alt() -> String {
    "#ffc145".into()
}
fn default_text() -> String {
    "#eef2f8".into()
}
fn default_muted() -> String {
    "#8e98ab".into()
}

impl Default for FaceplateStyle {
    fn default() -> Self {
        Self {
            bg_top: default_bg_top(),
            bg_bottom: default_bg_bottom(),
            surface: default_surface(),
            screen: default_screen(),
            border: default_border(),
            accent: default_accent(),
            accent_alt: default_accent_alt(),
            text: default_text(),
            muted: default_muted(),
            corner_radius: default_corner_radius(),
            glow: true,
        }
    }
}

/// Optional branded faceplate header strip rendered inside the plugin canvas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaceplateHeader {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<String>,
}

/// Visual dial style for monolithic plugin knobs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnobStyle {
    #[default]
    Beveled,
    Hardware,
    NeonRing,
    Vintage,
    Flat,
}

/// Interactive/reactive screen display types rendered on a recessed dark faceplate screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayKind {
    /// Reactive envelope / decay / pitch-punch shape driven by bound `params`.
    Envelope,
    /// Reactive nonlinear saturation transfer curve driven by `[drive, grit?]`.
    Waveshaper,
    /// Reactive resonant filter magnitude response driven by `[cutoff, res?]`.
    Filter,
    /// Multi-channel bar meter driven by `telemetry`.
    Meter,
    /// Waveform scope driven by `telemetry`.
    Scope,
    /// Frequency bar analyzer driven by `telemetry`.
    Spectrum,
    /// Status/clip/activity LED driven by `param` or `telemetry`.
    Led,
}

/// Declarative node inside a plugin's monolithic [`FaceplateSpec`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FaceplateNode {
    Row {
        #[serde(default = "default_gap")]
        gap: f32,
        #[serde(default)]
        children: Vec<FaceplateNode>,
    },
    Column {
        #[serde(default = "default_gap")]
        gap: f32,
        #[serde(default)]
        children: Vec<FaceplateNode>,
    },
    Grid {
        #[serde(default = "default_grid_cols")]
        columns: u32,
        #[serde(default = "default_gap")]
        gap: f32,
        #[serde(default)]
        children: Vec<FaceplateNode>,
    },
    /// Styled module bay with a crisp title header and vertical interior layout.
    Section {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<String>,
        #[serde(default)]
        children: Vec<FaceplateNode>,
    },
    /// Recessed glossy display screen for reactive DSP curves or live telemetry.
    Display {
        kind: DisplayKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        params: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        telemetry: Option<String>,
        #[serde(default = "default_display_height")]
        height: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Knob {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default = "default_knob_radius")]
        radius: f32,
        #[serde(default)]
        style: KnobStyle,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default)]
        ticks: bool,
        #[serde(default)]
        bipolar: bool,
    },
    Fader {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default = "default_fader_height")]
        height: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Toggle {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Select {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    XyPad {
        x_param: String,
        y_param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default = "default_xy_size")]
        size: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Button {
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Text {
        text: String,
        #[serde(default = "default_text_size")]
        size: f32,
        #[serde(default)]
        bold: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Divider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Spacer {
        #[serde(default = "default_spacer")]
        size: f32,
    },
}

fn default_grid_cols() -> u32 {
    3
}

/// Custom `Deserialize` avoids serde's internally-tagged `Content` buffering,
/// keeping all numeric fields safe when `serde_json/arbitrary_precision` is active.
impl<'de> Deserialize<'de> for FaceplateNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(rename = "type")]
            kind_tag: String,
            gap: Option<f32>,
            #[serde(default)]
            children: Vec<FaceplateNode>,
            columns: Option<u32>,
            title: Option<String>,
            accent: Option<String>,
            fill: Option<String>,
            kind: Option<String>,
            #[serde(default)]
            params: Vec<String>,
            telemetry: Option<String>,
            height: Option<f32>,
            color: Option<String>,
            param: Option<String>,
            label: Option<String>,
            radius: Option<f32>,
            #[serde(default)]
            style: KnobStyle,
            #[serde(default)]
            ticks: bool,
            #[serde(default)]
            bipolar: bool,
            x_param: Option<String>,
            y_param: Option<String>,
            size: Option<f32>,
            tool: Option<String>,
            args: Option<Value>,
            text: Option<String>,
            #[serde(default)]
            bold: bool,
        }

        let r = Raw::deserialize(deserializer)?;
        match r.kind_tag.as_str() {
            "row" => Ok(FaceplateNode::Row {
                gap: r.gap.unwrap_or_else(default_gap),
                children: r.children,
            }),
            "column" => Ok(FaceplateNode::Column {
                gap: r.gap.unwrap_or_else(default_gap),
                children: r.children,
            }),
            "grid" => Ok(FaceplateNode::Grid {
                columns: r.columns.unwrap_or_else(default_grid_cols),
                gap: r.gap.unwrap_or_else(default_gap),
                children: r.children,
            }),
            "section" => Ok(FaceplateNode::Section {
                title: r.title,
                accent: r.accent,
                fill: r.fill,
                children: r.children,
            }),
            "display" => {
                let k = r.kind.ok_or_else(|| de::Error::missing_field("kind"))?;
                let kind: DisplayKind =
                    serde_json::from_value(Value::String(k)).map_err(de::Error::custom)?;
                Ok(FaceplateNode::Display {
                    kind,
                    title: r.title,
                    params: r.params,
                    telemetry: r.telemetry,
                    height: r.height.unwrap_or_else(default_display_height),
                    color: r.color,
                })
            }
            "knob" => Ok(FaceplateNode::Knob {
                param: r.param.ok_or_else(|| de::Error::missing_field("param"))?,
                label: r.label,
                radius: r.radius.unwrap_or_else(default_knob_radius),
                style: r.style,
                color: r.color,
                ticks: r.ticks,
                bipolar: r.bipolar,
            }),
            "fader" => Ok(FaceplateNode::Fader {
                param: r.param.ok_or_else(|| de::Error::missing_field("param"))?,
                label: r.label,
                height: r.height.unwrap_or_else(default_fader_height),
                color: r.color,
            }),
            "toggle" => Ok(FaceplateNode::Toggle {
                param: r.param.ok_or_else(|| de::Error::missing_field("param"))?,
                label: r.label,
                color: r.color,
            }),
            "select" => Ok(FaceplateNode::Select {
                param: r.param.ok_or_else(|| de::Error::missing_field("param"))?,
                label: r.label,
            }),
            "xy_pad" => Ok(FaceplateNode::XyPad {
                x_param: r
                    .x_param
                    .ok_or_else(|| de::Error::missing_field("x_param"))?,
                y_param: r
                    .y_param
                    .ok_or_else(|| de::Error::missing_field("y_param"))?,
                label: r.label,
                size: r.size.unwrap_or_else(default_xy_size),
                color: r.color,
            }),
            "button" => Ok(FaceplateNode::Button {
                tool: r.tool.ok_or_else(|| de::Error::missing_field("tool"))?,
                args: r.args,
                label: r.label,
                color: r.color,
            }),
            "text" => Ok(FaceplateNode::Text {
                text: r.text.ok_or_else(|| de::Error::missing_field("text"))?,
                size: r.size.unwrap_or_else(default_text_size),
                bold: r.bold,
                color: r.color,
            }),
            "divider" => Ok(FaceplateNode::Divider { color: r.color }),
            "spacer" => Ok(FaceplateNode::Spacer {
                size: r.size.unwrap_or_else(default_spacer),
            }),
            other => Err(de::Error::unknown_variant(
                other,
                &[
                    "row", "column", "grid", "section", "display", "knob", "fader", "toggle",
                    "select", "xy_pad", "button", "text", "divider", "spacer",
                ],
            )),
        }
    }
}

/// Plugin-owned monolithic faceplate embedded inside a `.pact` bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceplateSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    #[serde(default)]
    pub style: FaceplateStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<FaceplateHeader>,
    pub body: FaceplateNode,
}

impl FaceplateSpec {
    /// Validate that every parameter, telemetry, and tool reference resolves in `manifest`.
    pub fn validate(&self, manifest: &Manifest) -> Result<(), String> {
        if let Some(h) = &self.header {
            if let Some(m) = h.meter.as_deref() {
                if !manifest.telemetry.iter().any(|t| t.key == m) {
                    return Err(format!(
                        "faceplate header references unknown telemetry {m:?}"
                    ));
                }
            }
        }
        validate_node(&self.body, manifest)
    }
}

fn check_param(key: &str, manifest: &Manifest) -> Result<(), String> {
    if manifest.param_by_key(key).is_some() {
        Ok(())
    } else {
        Err(format!(
            "faceplate references unknown parameter {key:?} (available: {})",
            manifest
                .params
                .iter()
                .map(|p| p.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

fn validate_node(node: &FaceplateNode, manifest: &Manifest) -> Result<(), String> {
    match node {
        FaceplateNode::Row { children, .. }
        | FaceplateNode::Column { children, .. }
        | FaceplateNode::Grid { children, .. }
        | FaceplateNode::Section { children, .. } => {
            for c in children {
                validate_node(c, manifest)?;
            }
            Ok(())
        }
        FaceplateNode::Display {
            params, telemetry, ..
        } => {
            for p in params {
                check_param(p, manifest)?;
            }
            if let Some(t) = telemetry.as_deref() {
                if !manifest.telemetry.iter().any(|x| x.key == t) {
                    return Err(format!(
                        "faceplate display references unknown telemetry {t:?}"
                    ));
                }
            }
            Ok(())
        }
        FaceplateNode::Knob { param, .. }
        | FaceplateNode::Fader { param, .. }
        | FaceplateNode::Toggle { param, .. }
        | FaceplateNode::Select { param, .. } => check_param(param, manifest),
        FaceplateNode::XyPad {
            x_param, y_param, ..
        } => {
            check_param(x_param, manifest)?;
            check_param(y_param, manifest)
        }
        FaceplateNode::Button { tool, .. } => {
            if manifest.tools.iter().any(|t| t.name == *tool) {
                Ok(())
            } else {
                Err(format!("faceplate button references unknown tool {tool:?}"))
            }
        }
        FaceplateNode::Text { .. }
        | FaceplateNode::Divider { .. }
        | FaceplateNode::Spacer { .. } => Ok(()),
    }
}

fn map_knob_style(style: KnobStyle) -> CapStyle {
    match style {
        KnobStyle::Beveled => CapStyle::Beveled,
        KnobStyle::Hardware | KnobStyle::Vintage => CapStyle::Hardware,
        KnobStyle::NeonRing => CapStyle::RingOnly,
        KnobStyle::Flat => CapStyle::Flat,
    }
}

fn collect_knob_skins(
    node: &FaceplateNode,
    corner_radius: f32,
    first_knob: &mut Option<ControlSkin>,
    skins: &mut BTreeMap<String, ControlSkin>,
) {
    match node {
        FaceplateNode::Knob {
            param,
            style,
            color,
            ticks,
            ..
        } => {
            let skin = ControlSkin {
                cap: map_knob_style(*style),
                sweep_degrees: 270.0,
                arc_width: if matches!(style, KnobStyle::NeonRing) {
                    3.5
                } else {
                    3.0
                },
                tick_marks: *ticks || matches!(style, KnobStyle::Vintage),
                corner_radius,
                accent_override: color.clone(),
            };
            if first_knob.is_none() {
                *first_knob = Some(ControlSkin {
                    accent_override: None,
                    ..skin.clone()
                });
            }
            skins.insert(format!("param:{param}"), skin);
        }
        FaceplateNode::Row { children, .. }
        | FaceplateNode::Column { children, .. }
        | FaceplateNode::Grid { children, .. }
        | FaceplateNode::Section { children, .. } => {
            for child in children {
                collect_knob_skins(child, corner_radius, first_knob, skins);
            }
        }
        _ => {}
    }
}

impl FaceplateSpec {
    /// Derive a modular OAC Layer 3 [`ThemeSpec`] from this monolithic faceplate's
    /// palette and knob finishes so any OAC-compatible host can render dynamic
    /// Agent Views (`ViewSpec`) in this plugin's visual identity.
    pub fn to_oac_theme(&self, manifest: &Manifest) -> ThemeSpec {
        let s = &self.style;
        let corner_radius = s.corner_radius.clamp(0.0, 18.0);
        let mut first_knob = None;
        let mut control_skins = BTreeMap::new();
        collect_knob_skins(
            &self.body,
            corner_radius,
            &mut first_knob,
            &mut control_skins,
        );
        let default_control = first_knob.unwrap_or(ControlSkin {
            cap: CapStyle::Beveled,
            sweep_degrees: 270.0,
            arc_width: 3.0,
            tick_marks: false,
            corner_radius,
            accent_override: None,
        });
        control_skins
            .entry("knob".into())
            .or_insert_with(|| default_control.clone());
        ThemeSpec {
            id: format!("{}.theme", manifest.id),
            name: manifest.name.clone(),
            palette: OacPalette {
                background: s.bg_bottom.clone(),
                background_top: Some(s.bg_top.clone()),
                panel: s.surface.clone(),
                border: s.border.clone(),
                accent: s.accent.clone(),
                accent_secondary: s.accent_alt.clone(),
                text: s.text.clone(),
                muted: s.muted.clone(),
                warn: "#e25d5d".into(),
                meter_low: "#4ec26b".into(),
                meter_mid: s.accent_alt.clone(),
                meter_high: "#e25050".into(),
                glow: s.glow,
            },
            spacing: 8.0,
            font_scale: 1.0,
            default_control,
            control_skins,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oac_spec::{BusSpec, Capabilities, ParamCurve, ParamKind, ParamSpec, PluginCategory};

    #[test]
    fn faceplate_round_trips_and_validates_against_manifest() {
        let manifest = Manifest {
            id: "org.pact.test.808".into(),
            name: "Aftershock 808".into(),
            vendor: "PACT".into(),
            version: "1.0.0".into(),
            category: PluginCategory::Instrument,
            description: "808 sub bass".into(),
            audio_inputs: vec![],
            audio_outputs: vec![BusSpec {
                name: "Out".into(),
                channels: 2,
                main: true,
            }],
            latency_samples: 0,
            tail_samples: 4800,
            voices: 1,
            capabilities: Capabilities::default(),
            params: vec![
                ParamSpec {
                    id: 0,
                    key: "weight/drive".into(),
                    name: "Drive".into(),
                    group: "Weight".into(),
                    unit: "dB".into(),
                    kind: ParamKind::Float,
                    min: 0.0,
                    max: 24.0,
                    default: 8.0,
                    curve: ParamCurve::Linear,
                    skew: None,
                    labels: vec![],
                    automatable: true,
                    modulatable: true,
                    readonly: false,
                },
                ParamSpec {
                    id: 1,
                    key: "tail/decay".into(),
                    name: "Decay".into(),
                    group: "Tail".into(),
                    unit: "ms".into(),
                    kind: ParamKind::Float,
                    min: 40.0,
                    max: 6000.0,
                    default: 1800.0,
                    curve: ParamCurve::Log,
                    skew: None,
                    labels: vec![],
                    automatable: true,
                    modulatable: true,
                    readonly: false,
                },
            ],
            telemetry: vec![],
            tools: vec![],
            state_schema: None,
        };

        let fp = FaceplateSpec {
            width: Some(540.0),
            height: None,
            style: FaceplateStyle::default(),
            header: Some(FaceplateHeader {
                title: "AFTERSHOCK 808".into(),
                subtitle: Some("SUB-BASS ENGINE".into()),
                badge: Some("MONO SUB".into()),
                meter: None,
            }),
            body: FaceplateNode::Column {
                gap: 10.0,
                children: vec![
                    FaceplateNode::Display {
                        kind: DisplayKind::Waveshaper,
                        title: Some("SATURATION".into()),
                        params: vec!["weight/drive".into()],
                        telemetry: None,
                        height: 84.0,
                        color: Some("#ff5a1f".into()),
                    },
                    FaceplateNode::Row {
                        gap: 12.0,
                        children: vec![
                            FaceplateNode::Knob {
                                param: "weight/drive".into(),
                                label: None,
                                radius: 26.0,
                                style: KnobStyle::Hardware,
                                color: None,
                                ticks: true,
                                bipolar: false,
                            },
                            FaceplateNode::Knob {
                                param: "tail/decay".into(),
                                label: None,
                                radius: 26.0,
                                style: KnobStyle::NeonRing,
                                color: Some("#ffb84d".into()),
                                ticks: false,
                                bipolar: false,
                            },
                        ],
                    },
                ],
            },
        };
        fp.validate(&manifest).unwrap();
        let derived = fp.to_oac_theme(&manifest);
        derived.validate().unwrap();
        assert_eq!(derived.palette.accent, fp.style.accent);
        assert_eq!(
            derived.palette.background_top.as_deref(),
            Some(fp.style.bg_top.as_str())
        );
        assert_eq!(
            derived.skin_for_control(None, Some("weight/drive")).cap,
            CapStyle::Hardware
        );
        assert!(
            derived
                .skin_for_control(None, Some("weight/drive"))
                .tick_marks
        );
        assert_eq!(
            derived.skin_for_control(None, Some("tail/decay")).cap,
            CapStyle::RingOnly
        );
        assert_eq!(
            derived
                .skin_for_control(None, Some("tail/decay"))
                .accent_override
                .as_deref(),
            Some("#ffb84d")
        );
        let json = serde_json::to_string(&fp).unwrap();
        let parsed: FaceplateSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, fp);
    }
}
