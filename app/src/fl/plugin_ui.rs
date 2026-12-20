//! Philoop's OAC surface host and separate FL-styled Stock UI for PACT cores
//! (and future wrapped VST3/CLAP plugins).
//!
//! Architectural boundary:
//! - Modular plugin Views and agent just-in-time micro-surfaces are rendered via
//!   the open-standard [`oac_ui::render_view`] styled with Philoop's FL theme
//!   ([`philoop_oac_theme`]).
//! - Whenever a plugin supplies no modular View — or the musician/agent picks
//!   **Stock UI** — Philoop renders its own separate FL-styled Stock UI below
//!   using native Philoop knobs and boxed control groups.
use super::*;
use crate::controls::{Knob, GREEN, ORANGE};
use oac_spec::{
    CapStyle, ControlSkin, Manifest, Palette, ParamKind, ParamSpec, ThemeSpec, ViewSpec,
};
use oac_ui::{render_view, ResolvedTheme, SurfaceAction, SurfaceState};
use philoop_engine::pact::{
    self,
    spec::{FaceplateSpec, PluginBundle},
};
use std::collections::BTreeMap;
use std::path::Path;

// Philoop channel/mixer surface tones.
const CARD: Color32 = rgb(0x2f3539);
const CARD_LINE: Color32 = rgb(0x454d52);
const PILL_BG: Color32 = rgb(0x23292d);
const PILL_ACTIVE: Color32 = rgb(0x3a4247);
const CAPTION: Color32 = rgb(0x99a3a9);
const INK: Color32 = rgb(0xdde3e6);
const LIT: Color32 = rgb(0x8dff7d);

/// Philoop's native FL-Studio-inspired OAC ThemeSpec (Layer 3).
pub(super) fn philoop_oac_theme() -> ThemeSpec {
    let mut control_skins = BTreeMap::new();
    control_skins.insert(
        "knob".into(),
        ControlSkin {
            cap: CapStyle::Beveled,
            sweep_degrees: 270.0,
            arc_width: 3.0,
            tick_marks: false,
            corner_radius: 4.0,
            accent_override: None,
        },
    );
    control_skins.insert(
        "vintage_knob".into(),
        ControlSkin {
            cap: CapStyle::Hardware,
            sweep_degrees: 270.0,
            arc_width: 3.0,
            tick_marks: true,
            corner_radius: 4.0,
            accent_override: Some("#f39c3d".into()),
        },
    );
    ThemeSpec {
        id: "philoop.fl.dark".into(),
        name: "Philoop FL Dark".into(),
        palette: Palette {
            background: "#21272b".into(),
            panel: "#2f3539".into(),
            border: "#454d52".into(),
            accent: "#f39c3d".into(),
            accent_secondary: "#8dff7d".into(),
            text: "#dde3e6".into(),
            muted: "#99a3a9".into(),
            warn: "#e25d5d".into(),
            meter_low: "#4ec26b".into(),
            meter_mid: "#e5b83b".into(),
            meter_high: "#e25050".into(),
        },
        spacing: 8.0,
        font_scale: 1.0,
        default_control: ControlSkin {
            cap: CapStyle::Beveled,
            sweep_degrees: 270.0,
            arc_width: 3.0,
            tick_marks: false,
            corner_radius: 4.0,
            accent_override: None,
        },
        control_skins,
    }
}

/// Which score collection a PACT surface belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target<'a> {
    Channel(&'a str),
    Effect(&'a str),
}

impl<'a> Target<'a> {
    fn id(self) -> &'a str {
        match self {
            Target::Channel(id) | Target::Effect(id) => id,
        }
    }

    fn cmd_field(self) -> &'static str {
        match self {
            Target::Channel(_) => "channel",
            Target::Effect(_) => "effect",
        }
    }

    fn spec(self, d: &'a Pages) -> &'a Value {
        match self {
            Target::Channel(id) => &d.score["instruments"][id],
            Target::Effect(id) => &d.score["effects"][id],
        }
    }
}

/// Cached manifest and optional monolithic faceplate parsed from a verified
/// `.pact` bundle on disk.
struct CachedBundle {
    manifest: Manifest,
    ui: Option<FaceplateSpec>,
}

/// Per-session cache so UI frames never hit disk repeatedly or run Wasm.
pub(crate) struct State {
    theme: ResolvedTheme,
    bundles: HashMap<(PathBuf, String), CachedBundle>,
    /// Per-effect node search filter for raw `graph` (`edit_patch`) effects.
    graph_search: HashMap<String, String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            theme: ResolvedTheme::from_spec(philoop_oac_theme()),
            bundles: HashMap::new(),
            graph_search: HashMap::new(),
        }
    }
}

impl State {
    pub(crate) fn forget_song(&mut self) {
        self.bundles.clear();
        self.graph_search.clear();
    }

    /// Load & cache a `.pact` bundle's manifest + optional faceplate by `(song_root, rel_path)`.
    fn load(&mut self, root: &Path, rel: &str) -> Result<&CachedBundle, String> {
        let key = (root.to_path_buf(), rel.to_owned());
        if !self.bundles.contains_key(&key) {
            let full = root.join(rel);
            let bundle: PluginBundle =
                pact::load_bundle(&full).map_err(|e| format!("Could not load {rel}: {e:#}"))?;
            self.bundles.insert(
                key.clone(),
                CachedBundle {
                    manifest: bundle.manifest,
                    ui: bundle.ui,
                },
            );
        }
        Ok(self.bundles.get(&key).unwrap())
    }

    pub(super) fn display_name(&mut self, root: &Path, rel: &str) -> Option<String> {
        self.load(root, rel).ok().map(|b| b.manifest.name.clone())
    }
}

/// Read the active parameter map from a score node's `params` object, falling
/// back to manifest defaults for any missing key.
fn current_params(manifest: &Manifest, spec: &Value) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for p in &manifest.params {
        let val = spec["params"]
            .get(&p.key)
            .and_then(Value::as_f64)
            .unwrap_or(p.default)
            .clamp(p.min, p.max);
        out.insert(p.key.clone(), val);
    }
    out
}

/// Resolved UI mode for a PACT plugin window:
/// - `Monolithic`: plugin's own deterministic bespoke faceplate (`bundle.ui`)
/// - `StockDefault`: Philoop's separate FL Stock UI for headless plugins
/// - `StockOverride`: explicit Stock UI fallback on a plugin that also has a monolithic UI
/// - `AgentOac`: temporary focused micro-surface pushed by an AI agent via OAC `plugin_view`
enum SurfaceMode {
    Monolithic(Box<FaceplateSpec>),
    StockDefault,
    StockOverride,
    AgentOac(Box<ViewSpec>),
}

fn resolve_mode(ui: Option<&FaceplateSpec>, spec: &Value) -> SurfaceMode {
    match spec.get("view") {
        Some(Value::Object(_)) => {
            if let Ok(v) = serde_json::from_value::<ViewSpec>(spec["view"].clone()) {
                return SurfaceMode::AgentOac(Box::new(v));
            }
        }
        Some(Value::String(s)) if s == "stock" => {
            return if ui.is_some() {
                SurfaceMode::StockOverride
            } else {
                SurfaceMode::StockDefault
            };
        }
        _ => {}
    }
    if let Some(fp) = ui {
        SurfaceMode::Monolithic(Box::new(fp.clone()))
    } else {
        SurfaceMode::StockDefault
    }
}

impl Studio {
    /// Render a PACT channel or effect surface:
    /// - Monolithic faceplate when the plugin ships `ui` (loaded deterministically, zero chrome clutter)
    /// - Philoop's separate Stock UI when headless (zero useless switcher bar)
    /// - Sleek `✦ Agent View` switcher ONLY when an AI agent actively pins an OAC micro-surface
    pub(super) fn pact_surface(&mut self, ui: &mut Ui, s: &Song, d: &Pages, target: Target<'_>) {
        let spec = target.spec(d);
        let Some(rel) = spec["files"]["bundle"].as_str() else {
            ui.label(RichText::new("Missing PACT bundle path.").color(CAPTION));
            return;
        };
        let Some(root) = s.workspace.parent() else {
            ui.label(RichText::new("Song workspace has no parent directory.").color(CAPTION));
            return;
        };

        let (manifest, faceplate_opt) = match self.fl.plugins.load(root, rel) {
            Ok(b) => (b.manifest.clone(), b.ui.clone()),
            Err(err) => {
                ui.label(RichText::new(err).color(ORANGE));
                return;
            }
        };
        let params = current_params(&manifest, spec);
        let mode = resolve_mode(faceplate_opt.as_ref(), spec);
        let has_faceplate = faceplate_opt.is_some();
        let id = target.id();
        let field = target.cmd_field();

        // Telemetry snapshot (stereo live level fed into any Meter telemetry key).
        let mut telemetry: BTreeMap<String, Vec<f32>> = BTreeMap::new();
        let levels = match target {
            Target::Channel(cid) => self.fl_level_channel(cid),
            Target::Effect(_) => self.fl_level_insert(&self.fl.insert),
        };
        for t in &manifest.telemetry {
            if t.kind == oac_spec::TelemetryKind::Meter {
                telemetry.insert(t.key.clone(), levels.to_vec());
            }
        }

        let mut switch_cmd: Option<Value> = None;

        // Only show a switcher banner when an agent OAC View or Stock override is active —
        // never clutter monolithic or headless default windows!
        match &mode {
            SurfaceMode::AgentOac(av) => {
                Frame::NONE
                    .fill(blend(PILL_BG, ORANGE, 0.14))
                    .stroke(Stroke::new(1.0_f32, ORANGE))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let badge = format!("✦ {}", av.title);
                            let lbl =
                                ui.label(RichText::new(&badge).strong().size(12.0).color(WHITE));
                            self.pages
                                .probe(&format!("pact-view-{id}-jit"), lbl.rect.center());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let back_label = if has_faceplate {
                                    "Plugin UI"
                                } else {
                                    "All controls"
                                };
                                let back = view_pill(ui, back_label, false, false);
                                self.pages.probe(
                                    &format!(
                                        "pact-view-{id}-{}",
                                        if has_faceplate { "plugin" } else { "stock" }
                                    ),
                                    back.rect.center(),
                                );
                                if back.clicked() {
                                    switch_cmd = Some(json!({
                                        "op": "plugin_view",
                                        field: id,
                                        "clear": true
                                    }));
                                }
                                if has_faceplate {
                                    let all = view_pill(ui, "All controls", false, false);
                                    self.pages
                                        .probe(&format!("pact-view-{id}-stock"), all.rect.center());
                                    if all.clicked() {
                                        switch_cmd = Some(json!({
                                            "op": "plugin_view",
                                            field: id,
                                            "stock": true
                                        }));
                                    }
                                }
                            });
                        });
                    });
                ui.add_space(6.0);
            }
            SurfaceMode::StockOverride => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("All controls").size(11.5).color(CAPTION));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let back = view_pill(ui, "Plugin UI", false, false);
                        self.pages
                            .probe(&format!("pact-view-{id}-plugin"), back.rect.center());
                        if back.clicked() {
                            switch_cmd = Some(json!({
                                "op": "plugin_view",
                                field: id,
                                "clear": true
                            }));
                        }
                    });
                });
                ui.add_space(4.0);
            }
            SurfaceMode::Monolithic(_) | SurfaceMode::StockDefault => {}
        }

        // --- Body ---
        let prefix = format!("pact-{id}");
        let actions = match &mode {
            SurfaceMode::Monolithic(fp) => {
                let mut recorded_probes: Vec<(String, Pos2)> = Vec::new();
                let acts = faceplate::render_faceplate(
                    ui,
                    fp,
                    &manifest,
                    &params,
                    &telemetry,
                    &prefix,
                    |name, at| recorded_probes.push((name.to_owned(), at)),
                );
                for (name, at) in recorded_probes {
                    self.pages.probe(&name, at);
                }
                acts
            }
            SurfaceMode::AgentOac(view) => {
                let state = SurfaceState {
                    manifest: &manifest,
                    params: &params,
                    telemetry: &telemetry,
                    probe_prefix: &prefix,
                };
                let theme = self.fl.plugins.theme.clone();
                let mut recorded_probes: Vec<(String, Pos2)> = Vec::new();
                let mut probe_cb = |name: &str, at: Pos2| {
                    recorded_probes.push((name.to_owned(), at));
                };
                let acts = render_view(ui, view, &state, &theme, Some(&mut probe_cb));
                for (name, at) in recorded_probes {
                    self.pages.probe(&name, at);
                }
                acts
            }
            SurfaceMode::StockDefault | SurfaceMode::StockOverride => {
                self.render_stock_ui(ui, id, &manifest, &params)
            }
        };

        // Subtle footer strip: Save to Library… (and All controls escape hatch on monolithic UI).
        ui.add_space(4.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let save = ui.add(
                Button::new(RichText::new("Save to Library…").size(10.5).color(CAPTION))
                    .frame(false),
            );
            self.pages
                .probe(&format!("pact-save-{id}"), save.rect.center());
            if save.hovered() {
                self.hint(format!(
                    "Save {} to your Philoop Library for use in any project",
                    manifest.name
                ));
            }
            if save.clicked() {
                let default_name = match target {
                    Target::Channel(cid) => d
                        .view
                        .rack
                        .iter()
                        .find(|c| c.id == cid)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| manifest.name.clone()),
                    Target::Effect(_) => manifest.name.clone(),
                };
                let save_target = match target {
                    Target::Channel(cid) => SavePluginTarget::Channel(cid.to_owned()),
                    Target::Effect(eid) => SavePluginTarget::Effect(eid.to_owned()),
                };
                self.open_save_plugin_prompt(save_target, default_name);
            }
            if matches!(mode, SurfaceMode::Monolithic(_)) {
                let all = ui.add(
                    Button::new(RichText::new("All controls").size(10.5).color(CAPTION))
                        .frame(false),
                );
                self.pages
                    .probe(&format!("pact-view-{id}-stock"), all.rect.center());
                if all.clicked() {
                    switch_cmd = Some(json!({
                        "op": "plugin_view",
                        field: id,
                        "stock": true
                    }));
                }
            }
        });

        if let Some(cmd) = switch_cmd {
            self.fl_edit_later(cmd);
        }

        // Dispatch pure OAC surface actions through Philoop's atomic edit service.
        for act in actions {
            match act {
                SurfaceAction::SetParam {
                    key,
                    value,
                    commit: true,
                } => {
                    self.fl_edit_later(json!({
                        "op": "plugin_set",
                        field: id,
                        "params": { key: value }
                    }));
                }
                SurfaceAction::SetParam { commit: false, .. } => {
                    // Live knob drag tracks smoothly via egui memory; atomic commit fires on release.
                }
                SurfaceAction::InvokeTool { tool, args } => {
                    self.fl_edit_later(json!({
                        "op": "plugin_tool",
                        field: id,
                        "tool": tool,
                        "arguments": args
                    }));
                }
            }
        }
    }

    /// Philoop's separate FL-styled Stock UI: used whenever a plugin ships no
    /// modular View or when Stock UI is chosen. Uses native Philoop `Knob`s and
    /// grouped parameter cards, completely decoupled from OAC/PACT specs.
    fn render_stock_ui(
        &mut self,
        ui: &mut Ui,
        id: &str,
        manifest: &Manifest,
        params: &BTreeMap<String, f64>,
    ) -> Vec<SurfaceAction> {
        let mut actions = Vec::new();
        if manifest.params.is_empty() && manifest.tools.is_empty() {
            ui.label(
                RichText::new("This plugin exposes no adjustable parameters.")
                    .size(12.5)
                    .color(CAPTION),
            );
            return actions;
        }

        // Preserve manifest group declaration order.
        let mut group_order: Vec<String> = Vec::new();
        let mut grouped: BTreeMap<String, Vec<&ParamSpec>> = BTreeMap::new();
        for p in &manifest.params {
            let g = if p.group.trim().is_empty() {
                "Controls".to_owned()
            } else {
                p.group.clone()
            };
            if !grouped.contains_key(&g) {
                group_order.push(g.clone());
            }
            grouped.entry(g).or_default().push(p);
        }

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for group_name in &group_order {
                let specs = &grouped[group_name];
                Frame::NONE
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, CARD_LINE))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(group_name).strong().size(11.0).color(CAPTION));
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                                for spec in specs {
                                    let val = params
                                        .get(&spec.key)
                                        .copied()
                                        .unwrap_or(spec.default)
                                        .clamp(spec.min, spec.max);
                                    if let Some(act) = self.stock_param(ui, id, spec, val) {
                                        actions.push(act);
                                    }
                                }
                            });
                        });
                    });
            }
        });

        // Semantic OAC tools strip (if the core declares any tools).
        if !manifest.tools.is_empty() {
            ui.add_space(8.0);
            Frame::NONE
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, CARD_LINE))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Actions").strong().size(11.0).color(CAPTION));
                        for tool in &manifest.tools {
                            let btn = ui
                                .add(
                                    Button::new(RichText::new(&tool.name).size(11.5).color(INK))
                                        .fill(PILL_ACTIVE)
                                        .stroke(Stroke::new(1.0_f32, ORANGE)),
                                )
                                .on_hover_text(&tool.description);
                            self.pages
                                .probe(&format!("pact-{id}-tool-{}", tool.name), btn.rect.center());
                            if btn.hovered() && !tool.description.is_empty() {
                                self.hint(format!("{}: {}", tool.name, tool.description));
                            }
                            if btn.clicked() {
                                actions.push(SurfaceAction::InvokeTool {
                                    tool: tool.name.clone(),
                                    args: json!({}),
                                });
                            }
                        }
                    });
                });
        }

        actions
    }

    fn stock_param(
        &mut self,
        ui: &mut Ui,
        id: &str,
        spec: &ParamSpec,
        value: f64,
    ) -> Option<SurfaceAction> {
        let probe_key = format!("pact-{id}-param-{}", spec.key);
        match spec.kind {
            ParamKind::Bool => {
                let on = spec.normalize(value) >= 0.5;
                let mut out = None;
                ui.vertical(|ui| {
                    ui.set_min_width(64.0);
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        let resp = ui.add(
                            Button::new(
                                RichText::new(if on { "ON" } else { "OFF" })
                                    .size(11.0)
                                    .color(if on { LIT } else { CAPTION }),
                            )
                            .fill(if on { rgb(0x3a4f38) } else { PILL_BG })
                            .stroke(Stroke::new(1.0_f32, if on { GREEN } else { CARD_LINE }))
                            .min_size(vec2(42.0, 26.0)),
                        );
                        self.pages.probe(&probe_key, resp.rect.center());
                        if resp.clicked() && !spec.readonly {
                            out = Some(SurfaceAction::SetParam {
                                key: spec.key.clone(),
                                value: if on { spec.min } else { spec.max },
                                commit: true,
                            });
                        }
                        ui.label(RichText::new(&spec.name).size(10.5).color(INK));
                    });
                });
                out
            }
            ParamKind::Enum => {
                let idx = (value.round() as isize).max(0) as usize;
                let count = spec.labels.len().max(1);
                let mut picked = None;
                ui.vertical(|ui| {
                    ui.label(RichText::new(&spec.name).size(10.5).color(CAPTION));
                    let resp = ComboBox::from_id_salt(("stock-enum", id, &spec.key))
                        .selected_text(spec.format_default(value))
                        .show_ui(ui, |ui| {
                            for i in 0..count {
                                let label =
                                    spec.labels.get(i).cloned().unwrap_or_else(|| i.to_string());
                                if ui.selectable_label(i == idx, label).clicked() && i != idx {
                                    picked = Some(i as f64);
                                }
                            }
                        });
                    self.pages.probe(&probe_key, resp.response.rect.center());
                });
                picked
                    .filter(|_| !spec.readonly)
                    .map(|v| SurfaceAction::SetParam {
                        key: spec.key.clone(),
                        value: v.clamp(spec.min, spec.max),
                        commit: true,
                    })
            }
            ParamKind::Float | ParamKind::Int => {
                let norm = spec.normalize(value);
                let default_norm = spec.normalize(spec.default);
                let mut out = None;
                ui.vertical(|ui| {
                    ui.set_min_width(68.0);
                    ui.set_max_width(68.0);
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                        let live = Knob::level(&spec.name, norm, 0.0..=1.0, default_norm)
                            .enabled(!spec.readonly)
                            .probe(&probe_key)
                            .show(ui, Id::new(("stock-knob", id, &spec.key)), rect);
                        self.pages.probe(&probe_key, rect.center());
                        let shown = spec.denormalize(live.value);
                        if live.response.hovered() || live.changed {
                            self.hint(format!("{}: {}", spec.name, spec.format_default(shown)));
                        }
                        ui.label(RichText::new(&spec.name).size(10.5).color(INK));
                        ui.label(
                            RichText::new(spec.format_default(shown))
                                .size(9.5)
                                .color(CAPTION),
                        );
                        if live.commit && (shown - value).abs() > 1e-9 {
                            out = Some(SurfaceAction::SetParam {
                                key: spec.key.clone(),
                                value: shown,
                                commit: true,
                            });
                        }
                    });
                });
                out
            }
        }
    }

    /// Floating Mixer FX plugin window (`Win::Effect(id)`): shows PACT OAC/Stock
    /// surface for PACT effects, or native Gain/Lowpass controls for built-in FX.
    pub(super) fn effect_window(
        &mut self,
        ui: &mut Ui,
        bar: &mut TitleBar,
        s: &Song,
        d: &Pages,
        id: &str,
    ) {
        let Some(spec) = d.score["effects"].get(id) else {
            return;
        };
        let insert_title = d
            .view
            .mixer
            .iter()
            .find(|m| m.slots.iter().flatten().any(|fx| fx.id == id))
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "Mixer".into());
        bar.title(format!("{id} ({insert_title})"));

        let body = ui.max_rect();
        ui.painter().block(body, 0, rgb(0x272d31));
        let mut inner = ui.new_child(
            UiBuilder::new()
                .id_salt(("effect-body", id))
                .max_rect(body.shrink2(vec2(10.0, 8.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        inner.set_clip_rect(body.intersect(ui.clip_rect()));

        ScrollArea::vertical()
            .id_salt(("effect-scroll", id))
            .auto_shrink([false, false])
            .show(&mut inner, |ui| match spec["op"].as_str() {
                Some("pact") => self.pact_surface(ui, s, d, Target::Effect(id)),
                Some("gain") => {
                    let g = spec["gain"].as_f64().unwrap_or(1.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Gain").color(INK));
                        let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                        let live = Knob::level("Gain", g, 0.0..=2.0, 1.0)
                            .probe(&format!("fx-{id}-gain"))
                            .show(ui, Id::new(("fx-gain", id)), r);
                        ui.label(RichText::new(db(live.value as f32)).color(CAPTION));
                        if live.commit && (live.value - g).abs() > 1e-9 {
                            self.fl_edit(json!({"op":"arrange","edits":[
                                {"path":["effects",id,"gain"],"value":live.value}
                            ]}));
                        }
                    });
                }
                Some("lowpass") => {
                    let hz = spec["cutoff_hz"].as_f64().unwrap_or(2000.0);
                    let norm = ((hz.clamp(40.0, 18000.0) / 40.0).ln() / (18000.0_f64 / 40.0).ln())
                        .clamp(0.0, 1.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Cutoff").color(INK));
                        let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                        let live = Knob::level("Cutoff", norm, 0.0..=1.0, 0.64)
                            .probe(&format!("fx-{id}-cutoff"))
                            .show(ui, Id::new(("fx-cutoff", id)), r);
                        let shown = 40.0 * (18000.0_f64 / 40.0).powf(live.value);
                        ui.label(RichText::new(format!("{shown:.0} Hz")).color(CAPTION));
                        if live.commit && (shown - hz).abs() > 1e-6 {
                            self.fl_edit(json!({"op":"arrange","edits":[
                                {"path":["effects",id,"cutoff_hz"],"value":shown}
                            ]}));
                        }
                    });
                }
                Some("graph") => {
                    if let Some(nodes) = spec["graph"]["nodes"].as_object() {
                        let mut search =
                            self.fl.plugins.graph_search.remove(id).unwrap_or_default();
                        ui.add(
                            TextEdit::singleline(&mut search)
                                .hint_text("Find a node…")
                                .desired_width(180.),
                        );
                        ui.add_space(6.0);
                        self.effect_graph_nodes(ui, d, id, nodes, "", &search);
                        self.fl.plugins.graph_search.insert(id.to_owned(), search);
                    }
                }
                other => {
                    ui.label(
                        RichText::new(format!("Effect {id} ({})", other.unwrap_or("custom")))
                            .color(CAPTION),
                    );
                }
            });
    }

    /// Direct node editor for raw `graph` (`edit_patch`) Mixer effects inside `Win::Effect`.
    fn effect_graph_nodes(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        id: &str,
        nodes: &serde_json::Map<String, Value>,
        prefix: &str,
        search: &str,
    ) {
        let mut groups = std::collections::BTreeSet::new();
        for (key, node) in nodes {
            let Some(rest) = key.strip_prefix(prefix) else {
                continue;
            };
            if let Some((part, _)) = rest.split_once('/') {
                groups.insert(part);
                continue;
            }
            if !format!("{key} {node}")
                .to_lowercase()
                .contains(&search.to_lowercase())
            {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{rest} · {}", node["op"].as_str().unwrap_or("")));
                if node["op"] == "control" {
                    let mut value = node["value"].as_f64().unwrap_or_default();
                    let response = ui.add(DragValue::new(&mut value).speed(0.01));
                    self.pages
                        .probe(&format!("node-{id}-{key}"), response.rect.center());
                    if let Some(value) = channel::released(&response, value) {
                        self.fl_edit(json!({"op":"arrange","edits":[
                            {"path":["effects",id,"graph","nodes",key,"value"],"value":value}
                        ]}));
                    }
                }
                if matches!(node["op"].as_str(), Some("tanh" | "sin" | "abs")) {
                    for op in ["tanh", "sin", "abs"] {
                        if ui.selectable_label(node["op"] == op, op).clicked() && node["op"] != op {
                            let mut graph = d.score["effects"][id]["graph"].clone();
                            graph["nodes"][key]["op"] = json!(op);
                            self.fl_edit(json!({"op":"edit_patch","id":id,"graph":graph}));
                        }
                    }
                }
                for (pin, value) in node.as_object().into_iter().flatten() {
                    let Some(input) = value
                        .as_str()
                        .filter(|v| pin != "op" && nodes.contains_key(*v))
                    else {
                        continue;
                    };
                    ui.label(RichText::new(format!("{pin} ←")).color(CAPTION));
                    ComboBox::from_id_salt((id, key, pin))
                        .selected_text(input)
                        .show_ui(ui, |ui| {
                            for option in nodes.keys().filter(|n| *n != key) {
                                if ui.selectable_label(option == input, option).clicked()
                                    && option != input
                                {
                                    let mut graph = d.score["effects"][id]["graph"].clone();
                                    graph["nodes"][key][pin] = json!(option);
                                    self.fl_edit(json!({"op":"edit_patch","id":id,"graph":graph}));
                                }
                            }
                        });
                }
            });
        }
        for part in groups {
            let path = format!("{prefix}{part}/");
            CollapsingHeader::new(part)
                .id_salt((id, &path))
                .show(ui, |ui| {
                    self.effect_graph_nodes(ui, d, id, nodes, &path, search)
                });
        }
    }
}

fn view_pill(ui: &mut Ui, label: &str, active: bool, accent: bool) -> Response {
    let fill = if active && accent {
        blend(PILL_ACTIVE, ORANGE, 0.30)
    } else if active {
        PILL_ACTIVE
    } else {
        PILL_BG
    };
    let border = if active && accent {
        ORANGE
    } else if active {
        LIT
    } else {
        CARD_LINE
    };
    ui.add(
        Button::new(
            RichText::new(label)
                .size(11.0)
                .color(if active { WHITE } else { CAPTION }),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(3)),
    )
}
