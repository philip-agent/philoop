//! Layer 2: Modular, composable UI Views (`ViewSpec`).
//!
//! Views are completely decoupled from both the DSP `.wasm` core and visual
//! styling (`ThemeSpec`). A plugin may ship zero Views (leaving the host to
//! render its own stock UI), ship multiple modular Views (`"macro"`, `"full"`),
//! or let an AI agent synthesize a temporary just-in-time View on the fly.
use serde::{de, Deserialize, Deserializer, Serialize};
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

#[derive(Debug, Clone, PartialEq, Serialize)]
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

/// Custom `Deserialize` avoids serde's internally-tagged `Content` buffering,
/// which breaks numeric fields (`columns`, `height`) whenever `serde_json`
/// enables the `arbitrary_precision` feature anywhere in a workspace.
impl<'de> Deserialize<'de> for ViewNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawViewNode {
            node: String,
            kind: Option<String>,
            title: Option<String>,
            columns: Option<u32>,
            #[serde(default)]
            children: Vec<ViewNode>,
            param: Option<String>,
            #[serde(default)]
            params: Vec<String>,
            tool: Option<String>,
            tool_args: Option<Value>,
            label: Option<String>,
            #[serde(default)]
            size: ControlSize,
            #[serde(default)]
            emphasis: Emphasis,
            skin: Option<String>,
            telemetry: Option<String>,
            height: Option<f32>,
            text: Option<String>,
        }

        let raw = RawViewNode::deserialize(deserializer)?;
        match raw.node.as_str() {
            "layout" => {
                let kind_str = raw.kind.ok_or_else(|| de::Error::missing_field("kind"))?;
                let kind =
                    serde_json::from_value(Value::String(kind_str)).map_err(de::Error::custom)?;
                Ok(ViewNode::Layout {
                    kind,
                    title: raw.title,
                    columns: raw.columns,
                    children: raw.children,
                })
            }
            "control" => {
                let kind_str = raw.kind.ok_or_else(|| de::Error::missing_field("kind"))?;
                let kind =
                    serde_json::from_value(Value::String(kind_str)).map_err(de::Error::custom)?;
                Ok(ViewNode::Control {
                    kind,
                    param: raw.param,
                    params: raw.params,
                    tool: raw.tool,
                    tool_args: raw.tool_args,
                    label: raw.label,
                    size: raw.size,
                    emphasis: raw.emphasis,
                    skin: raw.skin,
                })
            }
            "visualizer" => {
                let kind_str = raw.kind.ok_or_else(|| de::Error::missing_field("kind"))?;
                let kind =
                    serde_json::from_value(Value::String(kind_str)).map_err(de::Error::custom)?;
                let telemetry = raw
                    .telemetry
                    .ok_or_else(|| de::Error::missing_field("telemetry"))?;
                Ok(ViewNode::Visualizer {
                    kind,
                    telemetry,
                    label: raw.label,
                    height: raw.height,
                })
            }
            "label" => {
                let text = raw.text.ok_or_else(|| de::Error::missing_field("text"))?;
                Ok(ViewNode::Label {
                    text,
                    emphasis: raw.emphasis,
                })
            }
            "spacer" => Ok(ViewNode::Spacer { size: raw.size }),
            other => Err(de::Error::unknown_variant(
                other,
                &["layout", "control", "visualizer", "label", "spacer"],
            )),
        }
    }
}

/// A named modular UI surface bound purely to a core's parameters, state,
/// telemetry streams, and tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewSpec {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_height: Option<f32>,
    pub root: ViewNode,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_node_round_trips_numeric_fields_under_arbitrary_precision() {
        let spec = ViewSpec {
            id: "main".into(),
            title: "Test".into(),
            preferred_width: Some(320.0),
            preferred_height: Some(200.0),
            root: ViewNode::Layout {
                kind: LayoutKind::Grid,
                title: Some("Grid".into()),
                columns: Some(3),
                children: vec![
                    ViewNode::Control {
                        kind: ControlKind::Knob,
                        param: Some("filter/cutoff".into()),
                        params: vec![],
                        tool: None,
                        tool_args: None,
                        label: Some("Cutoff".into()),
                        size: ControlSize::Md,
                        emphasis: Emphasis::Accent,
                        skin: None,
                    },
                    ViewNode::Visualizer {
                        kind: VisualizerKind::Meter,
                        telemetry: "peak".into(),
                        label: Some("Peak".into()),
                        height: Some(48.0),
                    },
                    ViewNode::Label {
                        text: "Ready".into(),
                        emphasis: Emphasis::Muted,
                    },
                    ViewNode::Spacer {
                        size: ControlSize::Sm,
                    },
                ],
            },
        };
        let encoded = serde_json::to_string(&spec).unwrap();
        let decoded: ViewSpec = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, spec);
    }
}
