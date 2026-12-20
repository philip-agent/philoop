//! OAC (Open Audio Control) bridge across PACT, CLAP, and VST3 plugins.
//!
//! Translates probed native CLAP/VST3 descriptors into standard `oac_spec::Manifest`
//! documents, validates modular `ViewSpec` trees against any manifest, and
//! synthesizes clean default Views when requested.
use crate::plugin::{PluginCategory as NativeCategory, PluginDescriptor, PluginFormat};
use anyhow::{bail, ensure, Result};
use oac_spec::{
    BusSpec, Capabilities, ControlKind, ControlSize, Emphasis, LayoutKind, Manifest, ParamCurve,
    ParamKind, ParamSpec, PluginCategory, ViewNode, ViewSpec, VisualizerKind,
};
use std::collections::{BTreeMap, BTreeSet};

/// Convert a probed native CLAP or VST3 [`PluginDescriptor`] into a format-agnostic
/// OAC [`Manifest`] so Philoop's Stock UI, modular Views, and AI agents inspect
/// VST3, CLAP, and PACT plugins through one identical schema.
pub fn manifest_from_plugin(desc: &PluginDescriptor) -> Manifest {
    let category = match desc.category {
        NativeCategory::Instrument => PluginCategory::Instrument,
        NativeCategory::Effect => PluginCategory::Effect,
        NativeCategory::Other => PluginCategory::Utility,
    };

    let audio_inputs: Vec<BusSpec> = if desc.input_ports.is_empty() && desc.inputs > 0 {
        vec![BusSpec {
            name: "Main".into(),
            channels: desc.inputs as u32,
            main: true,
        }]
    } else {
        desc.input_ports
            .iter()
            .map(|p| BusSpec {
                name: p.name.clone(),
                channels: p.channels,
                main: p.main,
            })
            .collect()
    };

    let audio_outputs: Vec<BusSpec> = if desc.output_ports.is_empty() && desc.outputs > 0 {
        vec![BusSpec {
            name: "Main".into(),
            channels: desc.outputs as u32,
            main: true,
        }]
    } else {
        desc.output_ports
            .iter()
            .map(|p| BusSpec {
                name: p.name.clone(),
                channels: p.channels,
                main: p.main,
            })
            .collect()
    };

    let mut used_keys = BTreeSet::new();
    let params = desc
        .params
        .iter()
        .map(|p| {
            let slug = slug_key(&p.module, &p.name, p.id);
            let mut key = slug.clone();
            let mut suffix = 2u32;
            while !used_keys.insert(key.clone()) {
                key = format!("{slug}_{suffix}");
                suffix += 1;
            }
            let kind = if p.bypass || (p.stepped && p.steps == 1) {
                ParamKind::Bool
            } else if p.stepped {
                ParamKind::Int
            } else {
                ParamKind::Float
            };
            let min = if p.min.is_finite() { p.min } else { 0.0 };
            let max = if p.max.is_finite() && p.max > min {
                p.max
            } else {
                min + 1.0
            };
            let default = if p.default.is_finite() {
                p.default.clamp(min, max)
            } else {
                min
            };
            ParamSpec {
                id: p.id,
                key,
                name: p.name.clone(),
                group: p.module.clone(),
                unit: p.unit.clone(),
                kind,
                min,
                max,
                default,
                curve: ParamCurve::Linear,
                skew: None,
                labels: vec![],
                automatable: p.automatable,
                modulatable: desc.format == PluginFormat::Clap && !p.readonly,
                readonly: p.readonly,
            }
        })
        .collect();

    Manifest {
        id: desc.id.clone(),
        name: desc.name.clone(),
        vendor: desc.vendor.clone(),
        version: desc.version.clone(),
        category,
        description: String::new(),
        audio_inputs,
        audio_outputs,
        latency_samples: desc.capabilities.latency_samples,
        tail_samples: desc.capabilities.tail_samples,
        voices: 0,
        capabilities: Capabilities {
            note_input: desc.capabilities.supports_note_input,
            poly_expression: desc.format == PluginFormat::Clap
                && desc.capabilities.supports_note_input,
            structured_state: desc.capabilities.structured_state,
            custom_tools: desc.capabilities.custom_tools,
            transport: true,
            sidechain: desc.input_ports.len() > 1,
        },
        params,
        telemetry: vec![],
        tools: vec![],
        state_schema: None,
    }
}

/// Generate a grouped modular OAC [`ViewSpec`] directly from a [`Manifest`].
pub fn auto_view(manifest: &Manifest) -> ViewSpec {
    let mut grouped: BTreeMap<String, Vec<&ParamSpec>> = BTreeMap::new();
    for p in &manifest.params {
        let g = if p.group.is_empty() {
            "Controls".to_string()
        } else {
            p.group.clone()
        };
        grouped.entry(g).or_default().push(p);
    }

    let mut sections = Vec::new();
    for (group, params) in grouped {
        let children = params
            .into_iter()
            .map(|p| {
                let kind = match p.kind {
                    ParamKind::Bool => ControlKind::Toggle,
                    ParamKind::Enum => ControlKind::Select,
                    ParamKind::Float | ParamKind::Int => ControlKind::Knob,
                };
                ViewNode::Control {
                    kind,
                    param: Some(p.key.clone()),
                    params: vec![],
                    tool: None,
                    tool_args: None,
                    label: Some(p.name.clone()),
                    size: ControlSize::Md,
                    emphasis: Emphasis::Normal,
                    skin: None,
                }
            })
            .collect();
        sections.push(ViewNode::Layout {
            kind: LayoutKind::Group,
            title: Some(group),
            columns: None,
            children: vec![ViewNode::Layout {
                kind: LayoutKind::Grid,
                title: None,
                columns: Some(4),
                children,
            }],
        });
    }

    if !manifest.telemetry.is_empty() {
        let meters = manifest
            .telemetry
            .iter()
            .map(|t| {
                let kind = match t.kind {
                    oac_spec::TelemetryKind::Meter => VisualizerKind::Meter,
                    oac_spec::TelemetryKind::Curve => VisualizerKind::ResponseCurve,
                    oac_spec::TelemetryKind::Scope => VisualizerKind::Scope,
                    oac_spec::TelemetryKind::Spectrum => VisualizerKind::Spectrum,
                    oac_spec::TelemetryKind::Voices => VisualizerKind::VoiceLeds,
                    oac_spec::TelemetryKind::Scalar => VisualizerKind::Meter,
                };
                ViewNode::Visualizer {
                    kind,
                    telemetry: t.key.clone(),
                    label: Some(t.name.clone()),
                    height: Some(56.0),
                }
            })
            .collect();
        sections.push(ViewNode::Layout {
            kind: LayoutKind::Row,
            title: None,
            columns: None,
            children: meters,
        });
    }

    if !manifest.tools.is_empty() {
        let buttons = manifest
            .tools
            .iter()
            .map(|t| ViewNode::Control {
                kind: ControlKind::Button,
                param: None,
                params: vec![],
                tool: Some(t.name.clone()),
                tool_args: None,
                label: Some(t.name.clone()),
                size: ControlSize::Sm,
                emphasis: Emphasis::Accent,
                skin: None,
            })
            .collect();
        sections.push(ViewNode::Layout {
            kind: LayoutKind::Row,
            title: None,
            columns: None,
            children: buttons,
        });
    }

    ViewSpec {
        id: "auto".into(),
        title: manifest.name.clone(),
        preferred_width: None,
        preferred_height: None,
        root: ViewNode::Layout {
            kind: LayoutKind::Column,
            title: None,
            columns: None,
            children: sections,
        },
    }
}

/// Validate that every parameter key, telemetry key, and tool name referenced
/// inside an OAC [`ViewSpec`] exists on `manifest`.
pub fn validate_view(manifest: &Manifest, view: &ViewSpec) -> Result<()> {
    ensure!(!view.id.trim().is_empty(), "view id must not be empty");
    ensure!(
        !view.title.trim().is_empty(),
        "view title must not be empty"
    );
    check_node(manifest, &view.root, 0)
}

fn check_node(manifest: &Manifest, node: &ViewNode, depth: usize) -> Result<()> {
    ensure!(depth <= 32, "view layout nesting exceeds 32 levels");
    match node {
        ViewNode::Layout { children, .. } => {
            for child in children {
                check_node(manifest, child, depth + 1)?;
            }
        }
        ViewNode::Control {
            kind,
            param,
            params,
            tool,
            ..
        } => {
            if let Some(key) = param {
                ensure!(
                    manifest.param_by_key(key).is_some(),
                    "view control references unknown parameter {key:?}"
                );
            }
            for key in params {
                ensure!(
                    manifest.param_by_key(key).is_some(),
                    "view control references unknown parameter {key:?}"
                );
            }
            if let Some(t) = tool {
                ensure!(
                    manifest.tools.iter().any(|spec| spec.name == *t),
                    "view button references unknown tool {t:?}"
                );
            }
            if *kind == ControlKind::Button && tool.is_none() {
                bail!("button control requires a tool name");
            }
        }
        ViewNode::Visualizer { telemetry, .. } => {
            ensure!(
                manifest.telemetry.iter().any(|t| t.key == *telemetry),
                "view visualizer references unknown telemetry {telemetry:?}"
            );
        }
        ViewNode::Label { .. } | ViewNode::Spacer { .. } => {}
    }
    Ok(())
}

fn slug_part(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_string()
}

fn slug_key(module: &str, name: &str, id: u32) -> String {
    let m = slug_part(module);
    let n = slug_part(name);
    let n = if n.is_empty() {
        format!("param_{id}")
    } else {
        n
    };
    if m.is_empty() {
        n
    } else {
        format!("{m}/{n}")
    }
}
