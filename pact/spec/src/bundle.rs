//! Self-contained portable PACT (`.pact`) bundle that lives directly inside a
//! DAW project (such as `.phlp`) and travels cleanly across Windows, macOS, and Linux.
//!
//! A bundle ALWAYS carries the compiled `.wasm` binary (and its SHA-256) and
//! a mandatory modular OAC Layer 3 style (`theme: ThemeSpec`) so any
//! OAC-compatible host can render dynamic Agent Views in the plugin's visual
//! identity. It optionally carries editable source, a bespoke monolithic
//! faceplate (`ui`), baked `default_state`, and small audio assets (e.g.,
//! wavetables or impulse responses).
use crate::{abi::MAX_WASM_BYTES, FaceplateSpec, Manifest, ThemeSpec};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const BUNDLE_FORMAT: &str = "pact.bundle/1";

fn default_true() -> bool {
    true
}

/// Reference stored in a DAW project when a PACT core is installed locally
/// (`redistributable == false`) instead of embedded directly in the song file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreRef {
    pub id: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm_sha256: Option<String>,
    /// Optional fallback frozen stem attachment key when opened on a machine without this core.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_stem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleAsset {
    pub mime: String,
    pub sha256: String,
    pub data_b64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBundle {
    pub format: String,
    pub manifest: Manifest,
    pub wasm_sha256: String,
    pub wasm_b64: String,
    /// When `true` (default for open/custom/vibe-coded cores), hosts may embed
    /// this bundle directly inside project files. When `false` (licensed indie
    /// cores installed locally), hosts reference the core by [`CoreRef`] instead
    /// of copying its `.wasm` binary into shared songs.
    #[serde(default = "default_true")]
    pub redistributable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Mandatory modular OAC Layer 3 style (`ThemeSpec`) for this PACT plugin.
    /// Every `.pact` bundle MUST carry a validated modular theme so any OAC
    /// host renders both monolithic faceplates and dynamic Agent Views in the
    /// plugin's visual identity.
    pub theme: ThemeSpec,
    /// Optional bespoke monolithic plugin UI owned by the plugin itself and
    /// loaded deterministically by hosts (analogous to VST3/CLAP faceplates,
    /// but portable, sandboxed, and embedded in the bundle).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<FaceplateSpec>,
    /// Optional baked default structured JSON state (for example, dialed-in
    /// parameter values and custom patch state captured when saving a plugin
    /// to a User Library). Hosts apply this before song-specific state/params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_state: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assets: BTreeMap<String, BundleAsset>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

impl PluginBundle {
    pub fn from_wasm(manifest: Manifest, wasm: &[u8]) -> Result<Self, String> {
        manifest.validate()?;
        if wasm.is_empty() || wasm.len() > MAX_WASM_BYTES {
            return Err(format!(
                "wasm module size {} must be in 1..={MAX_WASM_BYTES}",
                wasm.len()
            ));
        }
        let theme = ThemeSpec {
            id: format!("{}.theme", manifest.id),
            name: manifest.name.clone(),
            ..ThemeSpec::default()
        };
        Ok(Self {
            format: BUNDLE_FORMAT.into(),
            manifest,
            wasm_sha256: sha256_hex(wasm),
            wasm_b64: STANDARD.encode(wasm),
            redistributable: true,
            source_language: None,
            source: None,
            theme,
            ui: None,
            default_state: None,
            assets: BTreeMap::new(),
        })
    }

    /// Build a lightweight [`CoreRef`] for storing in projects when this core is
    /// installed locally (`redistributable == false`).
    pub fn core_ref(&self, frozen_stem: Option<String>) -> CoreRef {
        CoreRef {
            id: self.manifest.id.clone(),
            version: self.manifest.version.clone(),
            wasm_sha256: Some(self.wasm_sha256.clone()),
            frozen_stem,
        }
    }

    /// Decode and integrity-check the embedded `.wasm` bytes, manifest, mandatory
    /// modular `theme`, and optional monolithic `ui`.
    pub fn decode_wasm(&self) -> Result<Vec<u8>, String> {
        if self.format != BUNDLE_FORMAT {
            return Err(format!("unsupported bundle format {:?}", self.format));
        }
        self.manifest.validate()?;
        self.theme.validate()?;
        if let Some(ui) = &self.ui {
            ui.validate(&self.manifest)?;
        }
        let bytes = STANDARD
            .decode(&self.wasm_b64)
            .map_err(|e| format!("invalid wasm base64: {e}"))?;
        if bytes.is_empty() || bytes.len() > MAX_WASM_BYTES {
            return Err(format!(
                "wasm module size {} must be in 1..={MAX_WASM_BYTES}",
                bytes.len()
            ));
        }
        let actual = sha256_hex(&bytes);
        if actual != self.wasm_sha256 {
            return Err(format!(
                "wasm checksum mismatch: expected {}, got {actual}",
                self.wasm_sha256
            ));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BusSpec, Capabilities, Event, NoteExpression, ParamCurve, ParamKind, ParamSpec,
        PluginCategory, TelemetryKind, TelemetrySpec, ToolSpec, EVENT_SIZE,
    };
    use serde_json::json;

    fn sample_manifest() -> Manifest {
        Manifest {
            id: "org.pact.test.synth".into(),
            name: "Test Synth".into(),
            vendor: "PACT".into(),
            version: "0.1.0".into(),
            category: PluginCategory::Instrument,
            description: "Synthetic test instrument".into(),
            audio_inputs: vec![],
            audio_outputs: vec![BusSpec {
                name: "Main".into(),
                channels: 2,
                main: true,
            }],
            latency_samples: 0,
            tail_samples: 4800,
            voices: 8,
            capabilities: Capabilities {
                note_input: true,
                poly_expression: true,
                structured_state: true,
                custom_tools: true,
                transport: true,
                sidechain: false,
            },
            params: vec![
                ParamSpec {
                    id: 1,
                    key: "filter/cutoff".into(),
                    name: "Cutoff".into(),
                    group: "Filter".into(),
                    unit: "Hz".into(),
                    kind: ParamKind::Float,
                    min: 20.0,
                    max: 20000.0,
                    default: 1000.0,
                    curve: ParamCurve::Log,
                    skew: None,
                    labels: vec![],
                    automatable: true,
                    modulatable: true,
                    readonly: false,
                },
                ParamSpec {
                    id: 2,
                    key: "osc/wave".into(),
                    name: "Wave".into(),
                    group: "Osc".into(),
                    unit: String::new(),
                    kind: ParamKind::Enum,
                    min: 0.0,
                    max: 2.0,
                    default: 1.0,
                    curve: ParamCurve::Linear,
                    skew: None,
                    labels: vec!["Sine".into(), "Saw".into(), "Square".into()],
                    automatable: true,
                    modulatable: false,
                    readonly: false,
                },
            ],
            telemetry: vec![TelemetrySpec {
                id: 0,
                key: "output/peak".into(),
                name: "Output Peak".into(),
                kind: TelemetryKind::Meter,
                len: 2,
            }],
            tools: vec![ToolSpec {
                name: "randomize_patch".into(),
                description: "Generate a musical patch variation".into(),
                input_schema: json!({"type": "object"}),
            }],
            state_schema: Some(json!({"type": "object"})),
        }
    }

    #[test]
    fn event_binary_codec_round_trips_every_variant() {
        let cases = [
            Event::NoteOn {
                frame: 13,
                channel: 2,
                key: 60,
                note_id: 42,
                velocity: 0.85,
            },
            Event::NoteOff {
                frame: 99,
                channel: 2,
                key: 60,
                note_id: 42,
                velocity: 0.1,
            },
            Event::NoteChoke {
                frame: 100,
                channel: 0,
                key: 64,
                note_id: -1,
            },
            Event::ParamChange {
                frame: 0,
                id: 7,
                value: 1234.5,
            },
            Event::MidiCc {
                frame: 5,
                channel: 1,
                cc: 74,
                value: 0.5,
            },
            Event::PitchBend {
                frame: 64,
                channel: 3,
                value: -0.25,
            },
            Event::NoteExpression {
                frame: 7,
                channel: 0,
                expression: NoteExpression::Brightness,
                note_id: 9,
                value: 0.75,
            },
        ];
        for ev in cases {
            let mut raw = [0u8; EVENT_SIZE];
            ev.encode(&mut raw);
            let decoded = Event::decode(&raw).expect("decode event");
            assert_eq!(decoded, ev);
            assert_eq!(decoded.frame(), ev.frame());
        }
    }

    #[test]
    fn param_curves_and_formatting_round_trip() {
        let m = sample_manifest();
        let cutoff = m.param_by_key("filter/cutoff").unwrap();
        let norm = cutoff.normalize(632.4555320336759);
        assert!((norm - 0.5).abs() < 1e-6);
        assert!((cutoff.denormalize(norm) - 632.4555320336759).abs() < 1e-4);
        assert_eq!(cutoff.format_default(1250.0), "1.25 kHz");
        let wave = m.param_by_key("osc/wave").unwrap();
        assert_eq!(wave.format_default(1.0), "Saw");
    }

    #[test]
    fn bundle_verifies_wasm_checksum_and_default_state() {
        let wasm = b"\0asm\x01\0\0\0";
        let mut bundle = PluginBundle::from_wasm(sample_manifest(), wasm).unwrap();
        assert!(bundle.ui.is_none());
        assert!(bundle.default_state.is_none());
        assert_eq!(bundle.decode_wasm().unwrap(), wasm);
        bundle.default_state = Some(json!({"params": {"filter/cutoff": 2400.0}}));

        let text = serde_json::to_string(&bundle).unwrap();
        assert!(text.contains("\"theme\""));
        let mut parsed: PluginBundle = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, bundle);
        assert_eq!(parsed.decode_wasm().unwrap(), wasm);

        // Missing mandatory `theme` or legacy unknown fields (e.g. `views`) are rejected strictly.
        let mut missing_theme: serde_json::Value = serde_json::from_str(&text).unwrap();
        missing_theme.as_object_mut().unwrap().remove("theme");
        assert!(serde_json::from_value::<PluginBundle>(missing_theme).is_err());

        let mut legacy_views: serde_json::Value = serde_json::from_str(&text).unwrap();
        legacy_views["views"] = json!([]);
        assert!(serde_json::from_value::<PluginBundle>(legacy_views).is_err());

        // Invalid modular theme is rejected on bundle verification.
        let mut bad_theme = parsed.clone();
        bad_theme.theme.palette.accent = "bad".into();
        assert!(bad_theme.decode_wasm().is_err());

        // Tampering with checksum fails cleanly.
        parsed.wasm_sha256 = "0".repeat(64);
        assert!(parsed.decode_wasm().is_err());
    }
}
