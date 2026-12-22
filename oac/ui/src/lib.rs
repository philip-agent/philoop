//! Open Audio Control (`oac-ui`) — host-native `egui` renderer for OAC Layer 2
//! modular Views (`ViewSpec`) styled by Layer 3 host Themes (`ThemeSpec`).
//!
//! `oac-ui` is completely format-agnostic and DAW-agnostic: it renders modular
//! Views for PACT cores, bridged VST3/CLAP plugins, or agent-synthesized
//! just-in-time micro-surfaces, emitting pure [`SurfaceAction`] events back to
//! the host without mutating audio or project state directly.
pub mod theme;

use egui::{
    pos2, vec2, Align, Color32, ComboBox, CornerRadius, FontId, Frame, Id, Layout, Margin, Mesh,
    Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextWrapMode, Ui, Vec2,
};
use oac_spec::{
    CapStyle, ControlKind, ControlSize, ControlSkin, Emphasis, LayoutKind, Manifest, ParamKind,
    ParamSpec, ViewNode, ViewSpec, VisualizerKind,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::f32::consts::TAU;
pub use theme::{parse_hex_color, ResolvedTheme};

fn stroke(w: f32, color: Color32) -> Stroke {
    Stroke::new(w, color)
}

fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Host rendering options for [`render_view_with_options`].
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    /// Whether `oac-ui` wraps the view in its own bordered background frame.
    /// Set `false` when the host already paints the plugin's full-bleed themed
    /// backdrop edge-to-edge (such as a flush DAW plugin window).
    pub framed: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self { framed: true }
    }
}

/// Pure user interaction emitted by [`render_view`] for the host to apply.
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceAction {
    /// A parameter value changed. `commit == false` is a live drag preview;
    /// `commit == true` ends a gesture (pointer release, wheel step, reset,
    /// toggle, or enum choice) for atomic undo/redo persistence.
    SetParam {
        key: String,
        value: f64,
        commit: bool,
    },
    /// User clicked a semantic OAC tool button.
    InvokeTool { tool: String, args: Value },
}

/// Optional read-only state supplied by the host for a single frame.
pub struct SurfaceState<'a> {
    pub manifest: &'a Manifest,
    pub params: &'a BTreeMap<String, f64>,
    pub telemetry: &'a BTreeMap<String, Vec<f32>>,
    /// Prefix prepended to probe names (e.g. `"oac-acid-sub"`).
    pub probe_prefix: &'a str,
}

impl<'a> SurfaceState<'a> {
    pub fn param_value(&self, spec: &ParamSpec) -> f64 {
        self.params
            .get(&spec.key)
            .copied()
            .unwrap_or(spec.default)
            .clamp(spec.min, spec.max)
    }
}

/// Optional host callback receiving `(probe_key, center_pos)` for interactive widgets.
pub type ProbeFn<'a> = &'a mut dyn FnMut(&str, Pos2);

/// Render an OAC [`ViewSpec`] into `ui` under `theme`, returning every
/// interaction performed this frame.
pub fn render_view(
    ui: &mut Ui,
    view: &ViewSpec,
    state: &SurfaceState<'_>,
    theme: &ResolvedTheme,
    probe: Option<ProbeFn<'_>>,
) -> Vec<SurfaceAction> {
    render_view_with_options(ui, view, state, theme, RenderOptions::default(), probe)
}

/// Render an OAC [`ViewSpec`] into `ui` under `theme` with explicit
/// [`RenderOptions`], returning every interaction performed this frame.
pub fn render_view_with_options(
    ui: &mut Ui,
    view: &ViewSpec,
    state: &SurfaceState<'_>,
    theme: &ResolvedTheme,
    options: RenderOptions,
    mut probe: Option<ProbeFn<'_>>,
) -> Vec<SurfaceAction> {
    let mut actions = Vec::new();
    let mut ctx = RenderCtx {
        state,
        theme,
        actions: &mut actions,
        probe: &mut probe,
        seq: 0,
    };
    ui.push_id(("oac-view", &view.id, state.probe_prefix), |ui| {
        if !options.framed {
            ui.spacing_mut().item_spacing = vec2(theme.spacing.max(10.0), theme.spacing.max(10.0));
            ctx.node(ui, &view.root);
            return;
        }
        let radius = theme
            .spec
            .default_control
            .corner_radius
            .round()
            .clamp(0.0, 18.0) as u8;
        let bg_fill = theme.background_top.unwrap_or(theme.background);
        let mut frame = Frame::NONE
            .fill(bg_fill)
            .stroke(stroke(1.0, theme.border))
            .corner_radius(CornerRadius::same(radius))
            .inner_margin(Margin::same(12))
            .begin(ui);
        let grad_slot = frame.content_ui.painter().add(Shape::Noop);
        {
            let ui = &mut frame.content_ui;
            ui.spacing_mut().item_spacing = vec2(theme.spacing.max(10.0), theme.spacing.max(10.0));
            ctx.node(ui, &view.root);
        }
        let resp = frame.end(ui);
        if let Some(top) = theme.background_top {
            if top != theme.background {
                let inner = resp.rect.shrink(1.0);
                if inner.is_positive() {
                    let mut mesh = Mesh::default();
                    let base = mesh.vertices.len() as u32;
                    mesh.colored_vertex(inner.left_top(), top);
                    mesh.colored_vertex(inner.right_top(), top);
                    mesh.colored_vertex(inner.right_bottom(), theme.background);
                    mesh.colored_vertex(inner.left_bottom(), theme.background);
                    mesh.add_triangle(base, base + 1, base + 2);
                    mesh.add_triangle(base, base + 2, base + 3);
                    ui.painter().set(grad_slot, Shape::mesh(mesh));
                }
            }
        }
    });
    actions
}

struct RenderCtx<'a, 'b> {
    state: &'a SurfaceState<'a>,
    theme: &'a ResolvedTheme,
    actions: &'a mut Vec<SurfaceAction>,
    probe: &'a mut Option<ProbeFn<'b>>,
    seq: usize,
}

impl RenderCtx<'_, '_> {
    fn next_salt(&mut self) -> usize {
        self.seq += 1;
        self.seq
    }

    fn record_probe(&mut self, suffix: &str, at: Pos2) {
        if let Some(cb) = self.probe.as_deref_mut() {
            if self.state.probe_prefix.is_empty() {
                cb(suffix, at);
            } else {
                cb(&format!("{}-{suffix}", self.state.probe_prefix), at);
            }
        }
    }

    fn font(&self, base: f32) -> FontId {
        FontId::proportional((base * self.theme.font_scale).max(8.0))
    }

    fn node(&mut self, ui: &mut Ui, node: &ViewNode) {
        match node {
            ViewNode::Layout {
                kind,
                title,
                columns,
                children,
            } => self.layout(ui, *kind, title.as_deref(), *columns, children),
            ViewNode::Control {
                kind,
                param,
                params,
                tool,
                tool_args,
                label,
                size,
                emphasis,
                skin,
            } => self.control(
                ui,
                *kind,
                param.as_deref(),
                params,
                tool.as_deref(),
                tool_args.as_ref(),
                label.as_deref(),
                *size,
                *emphasis,
                skin.as_deref(),
            ),
            ViewNode::Visualizer {
                kind,
                telemetry,
                label,
                height,
            } => self.visualizer(ui, *kind, telemetry, label.as_deref(), *height),
            ViewNode::Label { text, emphasis } => {
                let size = match emphasis {
                    Emphasis::Muted => 10.5,
                    Emphasis::Accent => 12.0,
                    _ => 11.5,
                };
                let mut rt = RichText::new(text)
                    .font(self.font(size))
                    .color(self.theme.text_for(*emphasis));
                if *emphasis == Emphasis::Accent {
                    rt = rt.strong();
                }
                let mut lbl = egui::Label::new(rt);
                if text.chars().count() <= 30 && !text.contains('\n') {
                    lbl = lbl.wrap_mode(TextWrapMode::Extend);
                }
                ui.add(lbl);
            }
            ViewNode::Spacer { size } => {
                let px = match size {
                    ControlSize::Sm => self.theme.spacing * 0.75,
                    ControlSize::Md => self.theme.spacing * 1.5,
                    ControlSize::Lg => self.theme.spacing * 2.5,
                };
                ui.add_space(px);
            }
        }
    }

    fn layout(
        &mut self,
        ui: &mut Ui,
        kind: LayoutKind,
        title: Option<&str>,
        columns: Option<u32>,
        children: &[ViewNode],
    ) {
        let salt = self.next_salt();
        let gap = self.theme.spacing.max(10.0);
        match kind {
            LayoutKind::Row => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(gap + 4.0, gap);
                    for child in children {
                        self.node(ui, child);
                    }
                });
            }
            LayoutKind::Column => {
                let leaf_stack = !children.is_empty()
                    && !children
                        .iter()
                        .any(|c| matches!(c, ViewNode::Layout { .. }));
                if leaf_stack {
                    let est_w = children
                        .iter()
                        .map(|c| match c {
                            ViewNode::Label { text, .. } => {
                                (text.chars().count() as f32 * 6.4 + 14.0).clamp(84.0, 168.0)
                            }
                            ViewNode::Control { size, .. } => match size {
                                ControlSize::Sm => 78.0,
                                ControlSize::Md => 88.0,
                                ControlSize::Lg => 100.0,
                            },
                            _ => 84.0,
                        })
                        .fold(96.0_f32, f32::max);
                    ui.vertical(|ui| {
                        ui.set_min_width(est_w);
                        ui.set_max_width(est_w);
                        ui.with_layout(Layout::top_down(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                            for child in children {
                                self.node(ui, child);
                            }
                        });
                    });
                } else {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(gap, gap);
                        for child in children {
                            self.node(ui, child);
                        }
                    });
                }
            }
            LayoutKind::Grid => {
                let cols = columns.unwrap_or(4).clamp(1, 16) as usize;
                egui::Grid::new(("oac-grid", salt))
                    .spacing(vec2(gap + 4.0, gap))
                    .show(ui, |ui| {
                        for (i, child) in children.iter().enumerate() {
                            self.node(ui, child);
                            if (i + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
            }
            LayoutKind::Group => {
                let skin = self.theme.skin(None);
                let radius = skin.corner_radius.round().clamp(3.0, 12.0) as u8;
                let resp = Frame::NONE
                    .fill(self.theme.panel)
                    .stroke(stroke(1.0, self.theme.border))
                    .corner_radius(CornerRadius::same(radius))
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 12,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            if let Some(t) = title.filter(|s| !s.is_empty()) {
                                ui.label(
                                    RichText::new(t.to_uppercase())
                                        .font(self.font(10.0))
                                        .strong()
                                        .color(self.theme.muted),
                                );
                                ui.add_space(6.0);
                            }
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing = vec2(gap + 4.0, gap);
                                for child in children {
                                    self.node(ui, child);
                                }
                            });
                        });
                    })
                    .response;
                let top_bar = Rect::from_min_max(
                    pos2(resp.rect.left() + radius as f32, resp.rect.top() + 0.5),
                    pos2(resp.rect.right() - radius as f32, resp.rect.top() + 2.5),
                );
                ui.painter().rect_filled(
                    top_bar,
                    CornerRadius::same(1),
                    alpha(self.theme.accent, 210),
                );
            }
            LayoutKind::Tabs => {
                if children.is_empty() {
                    return;
                }
                let tab_id = ui.id().with(("oac-tabs", salt));
                let mut active = ui
                    .ctx()
                    .data(|d| d.get_temp::<usize>(tab_id))
                    .unwrap_or(0)
                    .min(children.len() - 1);
                ui.horizontal_wrapped(|ui| {
                    for (i, child) in children.iter().enumerate() {
                        let tab_label = match child {
                            ViewNode::Layout { title: Some(t), .. } => t.clone(),
                            _ => format!("Tab {}", i + 1),
                        };
                        let selected = i == active;
                        let fill = if selected {
                            theme::blend(self.theme.panel, self.theme.accent, 0.25)
                        } else {
                            self.theme.panel
                        };
                        let s = stroke(
                            1.0,
                            if selected {
                                self.theme.accent
                            } else {
                                self.theme.border
                            },
                        );
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(tab_label)
                                    .font(self.font(11.5))
                                    .color(if selected {
                                        self.theme.text
                                    } else {
                                        self.theme.muted
                                    }),
                            )
                            .fill(fill)
                            .stroke(s),
                        );
                        if resp.clicked() {
                            active = i;
                        }
                    }
                });
                ui.ctx().data_mut(|d| d.insert_temp(tab_id, active));
                ui.add_space(4.0);
                self.node(ui, &children[active]);
            }
            LayoutKind::Split => {
                let count = children.len().max(1);
                let avail = ui.available_width();
                let gap = self.theme.spacing;
                let col_w =
                    ((avail - gap * (count.saturating_sub(1) as f32)) / count as f32).max(96.0);
                ui.horizontal_top(|ui| {
                    for child in children {
                        ui.allocate_ui_with_layout(
                            vec2(col_w, ui.available_height()),
                            Layout::top_down(Align::Min),
                            |ui| self.node(ui, child),
                        );
                    }
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn control(
        &mut self,
        ui: &mut Ui,
        kind: ControlKind,
        param: Option<&str>,
        params: &[String],
        tool: Option<&str>,
        tool_args: Option<&Value>,
        label: Option<&str>,
        size: ControlSize,
        emphasis: Emphasis,
        skin_slot: Option<&str>,
    ) {
        let skin = self.theme.skin_for_control(skin_slot, param).clone();
        let accent = self.theme.accent_for(emphasis, &skin);
        match kind {
            ControlKind::Button => {
                let Some(tool_name) = tool else {
                    return;
                };
                let caption = label
                    .map(str::to_owned)
                    .or_else(|| {
                        self.state
                            .manifest
                            .tools
                            .iter()
                            .find(|t| t.name == tool_name)
                            .map(|t| t.name.clone())
                    })
                    .unwrap_or_else(|| tool_name.to_owned());
                let tip = self
                    .state
                    .manifest
                    .tools
                    .iter()
                    .find(|t| t.name == tool_name)
                    .map(|t| t.description.as_str())
                    .unwrap_or("");
                let min_h = match size {
                    ControlSize::Sm => 22.0,
                    ControlSize::Md => 26.0,
                    ControlSize::Lg => 32.0,
                };
                let fill = theme::blend(self.theme.panel, accent, 0.22);
                let btn = egui::Button::new(
                    RichText::new(caption)
                        .font(self.font(12.0))
                        .color(self.theme.text),
                )
                .fill(fill)
                .stroke(stroke(1.0, accent))
                .corner_radius(CornerRadius::same(skin.corner_radius.round() as u8))
                .min_size(vec2(56.0, min_h));
                let mut resp = ui.add(btn);
                if !tip.is_empty() {
                    resp = resp.on_hover_text(tip);
                }
                self.record_probe(&format!("tool-{tool_name}"), resp.rect.center());
                if resp.clicked() {
                    self.actions.push(SurfaceAction::InvokeTool {
                        tool: tool_name.to_owned(),
                        args: tool_args.cloned().unwrap_or_else(|| json!({})),
                    });
                }
            }
            ControlKind::Knob => {
                let Some(spec) = param.and_then(|k| self.state.manifest.param_by_key(k)) else {
                    return;
                };
                self.knob_control(ui, spec, label, size, accent, &skin);
            }
            ControlKind::Fader => {
                let Some(spec) = param.and_then(|k| self.state.manifest.param_by_key(k)) else {
                    return;
                };
                self.fader_control(ui, spec, label, size, accent, &skin);
            }
            ControlKind::Toggle => {
                let Some(spec) = param.and_then(|k| self.state.manifest.param_by_key(k)) else {
                    return;
                };
                self.toggle_control(ui, spec, label, accent, &skin);
            }
            ControlKind::Select => {
                let Some(spec) = param.and_then(|k| self.state.manifest.param_by_key(k)) else {
                    return;
                };
                self.select_control(ui, spec, label);
            }
            ControlKind::XyPad => {
                let (x_key, y_key) = match (param, params.first(), params.get(1)) {
                    (Some(x), Some(y), _) => (x, y.as_str()),
                    (None, Some(x), Some(y)) => (x.as_str(), y.as_str()),
                    _ => return,
                };
                let (Some(xs), Some(ys)) = (
                    self.state.manifest.param_by_key(x_key),
                    self.state.manifest.param_by_key(y_key),
                ) else {
                    return;
                };
                self.xy_pad(ui, xs, ys, label, size, accent, &skin);
            }
            ControlKind::Envelope => {
                let specs: Vec<&ParamSpec> = params
                    .iter()
                    .filter_map(|k| self.state.manifest.param_by_key(k))
                    .collect();
                if specs.is_empty() {
                    return;
                }
                self.envelope_control(ui, &specs, label, accent, &skin);
            }
            ControlKind::EqCurve => {
                let specs: Vec<&ParamSpec> = param
                    .into_iter()
                    .chain(params.iter().map(String::as_str))
                    .filter_map(|k| self.state.manifest.param_by_key(k))
                    .collect();
                self.eq_curve_control(ui, &specs, label, accent, &skin);
            }
        }
    }

    fn knob_control(
        &mut self,
        ui: &mut Ui,
        spec: &ParamSpec,
        label: Option<&str>,
        size: ControlSize,
        accent: Color32,
        skin: &ControlSkin,
    ) {
        let dia: f32 = match size {
            ControlSize::Sm => 34.0,
            ControlSize::Md => 46.0,
            ControlSize::Lg => 58.0,
        };
        let cell_w = (dia + 36.0).max(84.0);
        let title = label.unwrap_or(&spec.name);
        let saved = self.state.param_value(spec);

        ui.vertical(|ui| {
            ui.set_min_width(cell_w);
            ui.set_max_width(cell_w);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let (rect, resp) = ui.allocate_exact_size(vec2(dia, dia), Sense::click_and_drag());
                let key = resp.id.with("oac-knob-drag");
                let (display_val, changed, commit) =
                    drag_scalar(ui, &resp, key, spec, saved, 140.0);

                self.record_probe(&format!("param-{}", spec.key), rect.center());

                let norm = spec.normalize(display_val) as f32;
                paint_knob(
                    ui.painter(),
                    rect,
                    norm,
                    resp.hovered() || resp.dragged(),
                    accent,
                    self.theme,
                    skin,
                );
                let formatted = spec.format_default(display_val);
                let _ = resp.on_hover_text(format!("{title}: {formatted}"));
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .font(self.font(11.0))
                            .strong()
                            .color(self.theme.text),
                    )
                    .wrap_mode(TextWrapMode::Extend),
                );
                Frame::NONE
                    .fill(alpha(self.theme.screen, 195))
                    .stroke(stroke(1.0, alpha(self.theme.border, 125)))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(formatted)
                                    .font(self.font(9.5))
                                    .color(self.theme.muted),
                            )
                            .wrap_mode(TextWrapMode::Extend),
                        );
                    });
                if changed || commit {
                    self.actions.push(SurfaceAction::SetParam {
                        key: spec.key.clone(),
                        value: display_val,
                        commit,
                    });
                }
            });
        });
    }

    fn fader_control(
        &mut self,
        ui: &mut Ui,
        spec: &ParamSpec,
        label: Option<&str>,
        size: ControlSize,
        accent: Color32,
        skin: &ControlSkin,
    ) {
        let track_h = match size {
            ControlSize::Sm => 64.0,
            ControlSize::Md => 88.0,
            ControlSize::Lg => 116.0,
        };
        let title = label.unwrap_or(&spec.name);
        let saved = self.state.param_value(spec);
        ui.vertical(|ui| {
            ui.set_min_width(64.0);
            ui.set_max_width(68.0);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(24.0, track_h), Sense::click_and_drag());
                let key = resp.id.with("oac-fader-drag");
                let (display_val, changed, commit) =
                    drag_scalar(ui, &resp, key, spec, saved, track_h);
                self.record_probe(&format!("param-{}", spec.key), rect.center());

                let norm = spec.normalize(display_val) as f32;
                let p = ui.painter();
                let groove = Rect::from_center_size(rect.center(), vec2(6.0, rect.height() - 10.0));
                p.rect_filled(groove, CornerRadius::same(3), self.theme.screen);
                p.rect_stroke(
                    groove,
                    CornerRadius::same(3),
                    stroke(1.0, self.theme.border),
                    StrokeKind::Inside,
                );
                let fill_top = groove.bottom() - groove.height() * norm;
                let fill = Rect::from_min_max(pos2(groove.left(), fill_top), groove.max);
                if self.theme.glow {
                    p.rect_filled(fill.expand(1.5), CornerRadius::same(2), alpha(accent, 52));
                }
                p.rect_filled(fill, CornerRadius::same(2), accent);

                let thumb_y = fill_top.clamp(groove.top() + 5.0, groove.bottom() - 5.0);
                let thumb =
                    Rect::from_center_size(pos2(rect.center().x, thumb_y), vec2(20.0, 10.0));
                let radius = skin.corner_radius.round().clamp(1.0, 5.0) as u8;
                p.rect_filled(
                    thumb,
                    CornerRadius::same(radius),
                    theme::blend(self.theme.panel, self.theme.text, 0.25),
                );
                p.rect_stroke(
                    thumb,
                    CornerRadius::same(radius),
                    stroke(
                        1.0,
                        if resp.hovered() || resp.dragged() {
                            accent
                        } else {
                            self.theme.border
                        },
                    ),
                    StrokeKind::Inside,
                );

                let formatted = spec.format_default(display_val);
                let _ = resp.on_hover_text(format!("{title}: {formatted}"));
                ui.label(
                    RichText::new(title)
                        .font(self.font(10.5))
                        .strong()
                        .color(self.theme.text),
                );
                Frame::NONE
                    .fill(alpha(self.theme.screen, 195))
                    .stroke(stroke(1.0, alpha(self.theme.border, 125)))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(formatted)
                                .font(self.font(9.5))
                                .color(self.theme.muted),
                        );
                    });
                if changed || commit {
                    self.actions.push(SurfaceAction::SetParam {
                        key: spec.key.clone(),
                        value: display_val,
                        commit,
                    });
                }
            });
        });
    }

    fn toggle_control(
        &mut self,
        ui: &mut Ui,
        spec: &ParamSpec,
        label: Option<&str>,
        accent: Color32,
        skin: &ControlSkin,
    ) {
        let title = label.unwrap_or(&spec.name);
        let saved = self.state.param_value(spec);
        let on = spec.normalize(saved) >= 0.5;
        let fill = if on {
            theme::blend(self.theme.panel, accent, 0.28)
        } else {
            self.theme.background
        };
        let border = stroke(1.0, if on { accent } else { self.theme.border });
        let resp = ui.add_enabled(
            !spec.readonly,
            egui::Button::new(
                RichText::new(format!("{}  {title}", if on { "●" } else { "○" }))
                    .font(self.font(11.5))
                    .color(if on {
                        self.theme.text
                    } else {
                        self.theme.muted
                    }),
            )
            .fill(fill)
            .stroke(border)
            .corner_radius(CornerRadius::same(skin.corner_radius.round() as u8)),
        );
        self.record_probe(&format!("param-{}", spec.key), resp.rect.center());
        if resp.clicked() {
            let next = if on { spec.min } else { spec.max };
            self.actions.push(SurfaceAction::SetParam {
                key: spec.key.clone(),
                value: next,
                commit: true,
            });
        }
    }

    fn select_control(&mut self, ui: &mut Ui, spec: &ParamSpec, label: Option<&str>) {
        let title = label.unwrap_or(&spec.name);
        let saved = self.state.param_value(spec);
        let mut idx = (saved.round() as isize).max(0) as usize;
        let count = if !spec.labels.is_empty() {
            spec.labels.len()
        } else {
            ((spec.max - spec.min).round().max(1.0) as usize) + 1
        };
        idx = idx.min(count.saturating_sub(1));
        let current = spec.format_default(idx as f64);

        ui.vertical(|ui| {
            ui.label(
                RichText::new(title)
                    .font(self.font(10.5))
                    .color(self.theme.muted),
            );
            if spec.readonly {
                ui.disable();
            }
            let mut picked = None;
            let resp = ComboBox::from_id_salt(("oac-select", &spec.key, self.state.probe_prefix))
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for i in 0..count {
                        let text =
                            spec.labels.get(i).cloned().unwrap_or_else(|| {
                                format!("{}", spec.min.round() as i64 + i as i64)
                            });
                        if ui.selectable_label(i == idx, text).clicked() && i != idx {
                            picked = Some(i as f64);
                        }
                    }
                });
            self.record_probe(&format!("param-{}", spec.key), resp.response.rect.center());
            if let Some(v) = picked.filter(|_| !spec.readonly) {
                let plain = if spec.kind == ParamKind::Enum {
                    v.clamp(spec.min, spec.max)
                } else {
                    (spec.min + v).clamp(spec.min, spec.max)
                };
                self.actions.push(SurfaceAction::SetParam {
                    key: spec.key.clone(),
                    value: plain,
                    commit: true,
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn xy_pad(
        &mut self,
        ui: &mut Ui,
        xs: &ParamSpec,
        ys: &ParamSpec,
        label: Option<&str>,
        size: ControlSize,
        accent: Color32,
        skin: &ControlSkin,
    ) {
        let side = match size {
            ControlSize::Sm => 88.0,
            ControlSize::Md => 124.0,
            ControlSize::Lg => 160.0,
        };
        let sx = self.state.param_value(xs);
        let sy = self.state.param_value(ys);
        ui.vertical(|ui| {
            if let Some(title) = label {
                ui.label(
                    RichText::new(title)
                        .font(self.font(10.5))
                        .color(self.theme.muted),
                );
            }
            let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());
            self.record_probe(&format!("xy-{}-{}", xs.key, ys.key), rect.center());
            let mut nx = xs.normalize(sx) as f32;
            let mut ny = ys.normalize(sy) as f32;
            let mut changed = false;
            if (resp.dragged() || resp.clicked()) && !spec_readonly(xs) && !spec_readonly(ys) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    nx = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                    ny = (1.0 - (pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
                    changed = true;
                }
            }
            let commit = resp.drag_stopped() || resp.clicked();
            let p = ui.painter();
            let radius = skin.corner_radius.round().clamp(0.0, 12.0) as u8;
            p.rect_filled(rect, CornerRadius::same(radius), self.theme.screen);
            p.rect_stroke(
                rect,
                CornerRadius::same(radius),
                stroke(1.0, self.theme.border),
                StrokeKind::Inside,
            );
            let dot = pos2(
                rect.left() + nx * rect.width(),
                rect.bottom() - ny * rect.height(),
            );
            let grid_stroke = stroke(1.0, alpha(accent, 85));
            p.line_segment(
                [pos2(dot.x, rect.top()), pos2(dot.x, rect.bottom())],
                grid_stroke,
            );
            p.line_segment(
                [pos2(rect.left(), dot.y), pos2(rect.right(), dot.y)],
                grid_stroke,
            );
            if self.theme.glow {
                p.circle_filled(dot, 10.0, alpha(accent, 52));
            }
            p.circle_filled(dot, 5.5, accent);
            p.circle_stroke(dot, 5.5, stroke(1.2, self.theme.text));

            if changed || commit {
                self.actions.push(SurfaceAction::SetParam {
                    key: xs.key.clone(),
                    value: xs.denormalize(f64::from(nx)),
                    commit,
                });
                self.actions.push(SurfaceAction::SetParam {
                    key: ys.key.clone(),
                    value: ys.denormalize(f64::from(ny)),
                    commit,
                });
            }
        });
    }

    fn envelope_control(
        &mut self,
        ui: &mut Ui,
        specs: &[&ParamSpec],
        label: Option<&str>,
        accent: Color32,
        skin: &ControlSkin,
    ) {
        let norm_at = |i: usize, fallback: f32| {
            specs
                .get(i)
                .map(|s| s.normalize(self.state.param_value(s)) as f32)
                .unwrap_or(fallback)
        };
        let a = norm_at(0, 0.15).clamp(0.02, 1.0);
        let d = norm_at(1, 0.25).clamp(0.02, 1.0);
        let s = norm_at(2, 0.7).clamp(0.0, 1.0);
        let r = norm_at(3, 0.3).clamp(0.02, 1.0);

        ui.vertical(|ui| {
            if let Some(title) = label {
                ui.label(
                    RichText::new(title)
                        .font(self.font(10.5))
                        .color(self.theme.muted),
                );
            }
            let (rect, _) = ui.allocate_exact_size(vec2(170.0, 56.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(4), self.theme.screen);
            p.rect_stroke(
                rect,
                CornerRadius::same(4),
                stroke(1.0, self.theme.border),
                StrokeKind::Inside,
            );
            let inner = rect.shrink(6.0);
            let w = inner.width();
            let h = inner.height();
            let p0 = pos2(inner.left(), inner.bottom());
            let p1 = pos2(inner.left() + w * (0.28 * a), inner.top());
            let p2 = pos2(p1.x + w * (0.28 * d), inner.bottom() - h * s);
            let p3 = pos2(inner.right() - w * (0.30 * r), p2.y);
            let p4 = pos2(inner.right(), inner.bottom());
            if self.theme.glow {
                p.add(Shape::line(
                    vec![p0, p1, p2, p3, p4],
                    stroke(5.0, alpha(accent, 48)),
                ));
            }
            p.add(Shape::line(vec![p0, p1, p2, p3, p4], stroke(2.0, accent)));

            ui.horizontal_wrapped(|ui| {
                for spec in specs {
                    self.knob_control(ui, spec, None, ControlSize::Sm, accent, skin);
                }
            });
        });
    }

    fn eq_curve_control(
        &mut self,
        ui: &mut Ui,
        specs: &[&ParamSpec],
        label: Option<&str>,
        accent: Color32,
        skin: &ControlSkin,
    ) {
        ui.vertical(|ui| {
            if let Some(title) = label {
                ui.label(
                    RichText::new(title)
                        .font(self.font(10.5))
                        .color(self.theme.muted),
                );
            }
            let (rect, _) = ui.allocate_exact_size(vec2(180.0, 52.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(4), self.theme.screen);
            p.rect_stroke(
                rect,
                CornerRadius::same(4),
                stroke(1.0, self.theme.border),
                StrokeKind::Inside,
            );
            let cutoff_n = specs
                .first()
                .map(|s| s.normalize(self.state.param_value(s)) as f32)
                .unwrap_or(0.5);
            let res_n = specs
                .get(1)
                .map(|s| s.normalize(self.state.param_value(s)) as f32)
                .unwrap_or(0.2);
            let inner = rect.shrink(5.0);
            let mut pts = Vec::with_capacity(33);
            for i in 0..=32 {
                let x = i as f32 / 32.0;
                let dist = x - cutoff_n;
                let pass = 1.0 / (1.0 + (dist * 9.0).max(0.0).powi(2));
                let bump = (-((dist * 10.0).powi(2))).exp() * res_n * 0.45;
                let y = (pass * 0.72 + bump).clamp(0.0, 1.0);
                pts.push(pos2(
                    inner.left() + x * inner.width(),
                    inner.bottom() - y * inner.height(),
                ));
            }
            if self.theme.glow {
                p.add(Shape::line(pts.clone(), stroke(4.5, alpha(accent, 48))));
            }
            p.add(Shape::line(pts, stroke(1.8, accent)));
            if !specs.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for spec in specs {
                        self.knob_control(ui, spec, None, ControlSize::Sm, accent, skin);
                    }
                });
            }
        });
    }

    fn visualizer(
        &mut self,
        ui: &mut Ui,
        kind: VisualizerKind,
        telemetry_key: &str,
        label: Option<&str>,
        height: Option<f32>,
    ) {
        let data = self
            .state
            .telemetry
            .get(telemetry_key)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let h = height.unwrap_or(match kind {
            VisualizerKind::Meter => 56.0,
            VisualizerKind::VoiceLeds => 24.0,
            _ => 64.0,
        });
        ui.vertical(|ui| {
            if let Some(title) = label {
                ui.label(
                    RichText::new(title)
                        .font(self.font(10.0))
                        .color(self.theme.muted),
                );
            }
            match kind {
                VisualizerKind::Meter => {
                    let channels = data.len().clamp(2, 8);
                    let w = (channels as f32 * 12.0 + 8.0).max(32.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, CornerRadius::same(3), self.theme.screen);
                    p.rect_stroke(
                        rect,
                        CornerRadius::same(3),
                        stroke(1.0, self.theme.border),
                        StrokeKind::Inside,
                    );
                    let inner = rect.shrink(4.0);
                    let bar_w = (inner.width() / channels as f32 - 2.0).max(4.0);
                    for ch in 0..channels {
                        let v = data.get(ch).copied().unwrap_or(0.0).abs().clamp(0.0, 1.0);
                        let x = inner.left() + ch as f32 * (bar_w + 2.0);
                        let bar_h = inner.height() * v;
                        let bar = Rect::from_min_max(
                            pos2(x, inner.bottom() - bar_h),
                            pos2(x + bar_w, inner.bottom()),
                        );
                        let color = if v > 0.9 {
                            self.theme.meter_high
                        } else if v > 0.65 {
                            self.theme.meter_mid
                        } else {
                            self.theme.meter_low
                        };
                        if bar_h > 0.5 {
                            p.rect_filled(bar, CornerRadius::same(1), color);
                        }
                    }
                }
                VisualizerKind::Scope | VisualizerKind::ResponseCurve => {
                    let (rect, _) = ui.allocate_exact_size(vec2(160.0, h), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, CornerRadius::same(4), self.theme.screen);
                    p.rect_stroke(
                        rect,
                        CornerRadius::same(4),
                        stroke(1.0, self.theme.border),
                        StrokeKind::Inside,
                    );
                    let inner = rect.shrink(4.0);
                    if data.len() >= 2 {
                        let pts: Vec<Pos2> = data
                            .iter()
                            .enumerate()
                            .map(|(i, v)| {
                                let x = inner.left()
                                    + (i as f32 / (data.len() - 1) as f32) * inner.width();
                                let y =
                                    inner.center().y - v.clamp(-1.0, 1.0) * (inner.height() * 0.45);
                                pos2(x, y)
                            })
                            .collect();
                        if self.theme.glow {
                            p.add(Shape::line(
                                pts.clone(),
                                stroke(4.5, alpha(self.theme.accent, 45)),
                            ));
                        }
                        p.add(Shape::line(pts, stroke(1.6, self.theme.accent)));
                    } else {
                        p.line_segment(
                            [
                                pos2(inner.left(), inner.center().y),
                                pos2(inner.right(), inner.center().y),
                            ],
                            stroke(1.0, self.theme.border),
                        );
                    }
                }
                VisualizerKind::Spectrum => {
                    let (rect, _) = ui.allocate_exact_size(vec2(160.0, h), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, CornerRadius::same(4), self.theme.screen);
                    p.rect_stroke(
                        rect,
                        CornerRadius::same(4),
                        stroke(1.0, self.theme.border),
                        StrokeKind::Inside,
                    );
                    let inner = rect.shrink(4.0);
                    let bars = data.len().clamp(1, 64);
                    let bw = (inner.width() / bars as f32).max(2.0);
                    for (i, &v) in data.iter().take(bars).enumerate() {
                        let mag = v.abs().clamp(0.0, 1.0);
                        let x = inner.left() + i as f32 * bw;
                        let bh = inner.height() * mag;
                        p.rect_filled(
                            Rect::from_min_max(
                                pos2(x, inner.bottom() - bh),
                                pos2((x + bw - 1.0).max(x + 1.0), inner.bottom()),
                            ),
                            CornerRadius::ZERO,
                            self.theme.accent_secondary,
                        );
                    }
                }
                VisualizerKind::VoiceLeds => {
                    let voices = self.state.manifest.voices.clamp(1, 16) as usize;
                    let active = data.first().copied().unwrap_or(0.0).round().max(0.0) as usize;
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(voices as f32 * 12.0 + 8.0, h), Sense::hover());
                    let p = ui.painter();
                    for i in 0..voices {
                        let c = pos2(rect.left() + 8.0 + i as f32 * 12.0, rect.center().y);
                        let color = if i < active {
                            self.theme.accent_secondary
                        } else {
                            self.theme.border
                        };
                        p.circle_filled(c, 3.5, color);
                    }
                }
            }
        });
    }
}

fn spec_readonly(spec: &ParamSpec) -> bool {
    spec.readonly
}

/// Shared vertical-drag / scroll-wheel / double-click-reset gesture handler
/// returning `(display_plain_value, changed_this_frame, commit_now)`.
fn drag_scalar(
    ui: &Ui,
    resp: &egui::Response,
    mem_key: Id,
    spec: &ParamSpec,
    saved: f64,
    travel_px: f32,
) -> (f64, bool, bool) {
    if spec.readonly {
        return (saved, false, false);
    }
    if resp.double_clicked() {
        ui.ctx().data_mut(|d| d.remove::<f64>(mem_key));
        return (spec.default, true, true);
    }
    if resp.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        if wheel.abs() > 0.1 && !resp.dragged() {
            let fine = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl);
            let step = if fine { 0.005 } else { 0.025 };
            let next_norm =
                (spec.normalize(saved) + f64::from(wheel.signum()) * step).clamp(0.0, 1.0);
            return (spec.denormalize(next_norm), true, true);
        }
    }
    if resp.drag_started() {
        ui.ctx().data_mut(|d| d.insert_temp(mem_key, saved));
    }
    if resp.dragged() {
        let mut cur = ui
            .ctx()
            .data(|d| d.get_temp::<f64>(mem_key))
            .unwrap_or(saved);
        let delta = resp.drag_delta();
        let move_px = -delta.y + delta.x * 0.35;
        if move_px.abs() > 0.0 {
            let fine = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl);
            let scale = if fine { travel_px * 4.0 } else { travel_px };
            let next_norm = (spec.normalize(cur) + f64::from(move_px / scale)).clamp(0.0, 1.0);
            cur = spec.denormalize(next_norm);
            ui.ctx().data_mut(|d| d.insert_temp(mem_key, cur));
            return (cur, true, false);
        }
        return (cur, false, false);
    }
    if resp.drag_stopped() {
        let final_val = ui
            .ctx()
            .data_mut(|d| {
                let v = d.get_temp::<f64>(mem_key);
                d.remove::<f64>(mem_key);
                v
            })
            .unwrap_or(saved);
        let changed = (final_val - saved).abs() > 1e-9;
        return (final_val, changed, changed);
    }
    (saved, false, false)
}

fn paint_knob(
    p: &egui::Painter,
    rect: Rect,
    norm: f32,
    hot: bool,
    accent: Color32,
    theme: &ResolvedTheme,
    skin: &ControlSkin,
) {
    let center = rect.center();
    let radius = (rect.width().min(rect.height()) * 0.5 - 2.0).max(6.0);
    let sweep = skin.sweep_degrees.clamp(120.0, 330.0).to_radians();
    // 12 o'clock is -PI/2; symmetric sweep around bottom dead-center.
    let start_angle = -std::f32::consts::FRAC_PI_2 - sweep * 0.5;
    let cur_angle = start_angle + sweep * norm.clamp(0.0, 1.0);

    // Optional tick marks around outer ring.
    if skin.tick_marks {
        for i in 0..=10 {
            let a = start_angle + sweep * (i as f32 / 10.0);
            let dir = Vec2::angled(a);
            let major = i % 5 == 0;
            let len = if major { 3.5 } else { 2.2 };
            p.line_segment(
                [
                    center + dir * (radius + 0.8),
                    center + dir * (radius + 0.8 + len),
                ],
                stroke(
                    if major { 1.3 } else { 1.0 },
                    alpha(theme.muted, if major { 190 } else { 115 }),
                ),
            );
        }
    }

    // Track arc + active arc (with subtle glow halo when theme.glow is enabled).
    let arc_r = radius - 1.5;
    let arc_w = skin.arc_width.max(2.2);
    paint_arc(
        p,
        center,
        arc_r,
        start_angle,
        start_angle + sweep,
        stroke(arc_w, alpha(theme.border, 200)),
    );
    if norm > 0.002 {
        if theme.glow {
            paint_arc(
                p,
                center,
                arc_r,
                start_angle,
                cur_angle,
                stroke(arc_w + 3.5, alpha(accent, 46)),
            );
        }
        paint_arc(
            p,
            center,
            arc_r,
            start_angle,
            cur_angle,
            stroke(arc_w, accent),
        );
    }

    // Cap styling from ControlSkin.
    let cap_r = (radius - arc_w - 2.0).max(5.0);
    match skin.cap {
        CapStyle::RingOnly => {
            p.circle_filled(center, cap_r, theme.screen);
            p.circle_stroke(
                center,
                cap_r,
                stroke(1.4, alpha(accent, if hot { 240 } else { 145 })),
            );
        }
        CapStyle::Flat => {
            p.circle_filled(center, cap_r, theme.screen);
            p.circle_stroke(
                center,
                cap_r,
                stroke(1.1, if hot { accent } else { theme.border }),
            );
        }
        CapStyle::Beveled => {
            p.circle_filled(center + vec2(0.0, 1.0), cap_r, alpha(Color32::BLACK, 90));
            p.circle_filled(center, cap_r, theme::blend(theme.screen, theme.panel, 0.65));
            p.circle_stroke(
                center,
                cap_r,
                stroke(1.2, if hot { accent } else { theme.border }),
            );
            p.circle_filled(center, (cap_r - 2.5).max(3.0), theme.panel);
        }
        CapStyle::Hardware => {
            p.circle_filled(center + vec2(0.0, 1.5), cap_r, alpha(Color32::BLACK, 110));
            p.circle_filled(
                center,
                cap_r,
                theme::blend(
                    theme.background_top.unwrap_or(theme.background),
                    theme.panel,
                    0.5,
                ),
            );
            p.circle_stroke(
                center,
                cap_r,
                stroke(1.5, if hot { accent } else { theme.border }),
            );
            p.circle_filled(center, (cap_r * 0.72).max(3.0), theme.panel);
            p.circle_stroke(
                center,
                (cap_r * 0.72).max(3.0),
                stroke(1.0, alpha(Color32::WHITE, 28)),
            );
        }
    }

    // Pointer notch.
    let dir = Vec2::angled(cur_angle);
    p.line_segment(
        [center + dir * (cap_r * 0.25), center + dir * (cap_r * 0.88)],
        stroke(2.2, if hot { theme.text } else { accent }),
    );
}

fn paint_arc(p: &egui::Painter, center: Pos2, radius: f32, start: f32, end: f32, stroke: Stroke) {
    let steps = (((end - start).abs() / TAU) * 48.0).ceil().max(4.0) as usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = start + (end - start) * t;
            center + Vec2::angled(a) * radius
        })
        .collect();
    p.add(Shape::line(pts, stroke));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, RawInput};
    use oac_spec::{
        BusSpec, Capabilities, ParamCurve, PluginCategory, TelemetryKind, TelemetrySpec, ThemeSpec,
        ToolSpec,
    };

    fn test_manifest() -> Manifest {
        Manifest {
            id: "org.oac.test.ui".into(),
            name: "Test Surface".into(),
            vendor: "OAC".into(),
            version: "1.0.0".into(),
            category: PluginCategory::Instrument,
            description: "Synthetic UI test".into(),
            audio_inputs: vec![],
            audio_outputs: vec![BusSpec {
                name: "Main".into(),
                channels: 2,
                main: true,
            }],
            latency_samples: 0,
            tail_samples: 0,
            voices: 4,
            capabilities: Capabilities::default(),
            params: vec![
                ParamSpec {
                    id: 0,
                    key: "filter/cutoff".into(),
                    name: "Cutoff".into(),
                    group: "Filter".into(),
                    unit: "Hz".into(),
                    kind: ParamKind::Float,
                    min: 40.0,
                    max: 18000.0,
                    default: 1000.0,
                    curve: ParamCurve::Log,
                    skew: None,
                    labels: vec![],
                    automatable: true,
                    modulatable: true,
                    readonly: false,
                },
                ParamSpec {
                    id: 1,
                    key: "tone/bypass".into(),
                    name: "Bypass".into(),
                    group: "Tone".into(),
                    unit: String::new(),
                    kind: ParamKind::Bool,
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                    curve: ParamCurve::Linear,
                    skew: None,
                    labels: vec![],
                    automatable: true,
                    modulatable: false,
                    readonly: false,
                },
            ],
            telemetry: vec![TelemetrySpec {
                id: 0,
                key: "peak".into(),
                name: "Peak".into(),
                kind: TelemetryKind::Meter,
                len: 2,
            }],
            tools: vec![ToolSpec {
                name: "brighten".into(),
                description: "Raise cutoff".into(),
                input_schema: json!({"type": "object"}),
            }],
            state_schema: None,
        }
    }

    fn control_frame(
        ctx: &egui::Context,
        manifest: &Manifest,
        kind: ControlKind,
        events: Vec<Event>,
    ) -> (Pos2, Vec<SurfaceAction>) {
        let mut view = test_view();
        view.root = ViewNode::Control {
            kind,
            param: Some("tone/bypass".into()),
            params: if kind == ControlKind::XyPad {
                vec!["filter/cutoff".into()]
            } else {
                vec![]
            },
            tool: None,
            tool_args: None,
            label: None,
            size: ControlSize::Md,
            emphasis: Emphasis::Normal,
            skin: None,
        };
        let mut pos = Pos2::ZERO;
        let mut actions = vec![];
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    actions = render_view(
                        ui,
                        &view,
                        &SurfaceState {
                            manifest,
                            params: &BTreeMap::new(),
                            telemetry: &BTreeMap::new(),
                            probe_prefix: "control",
                        },
                        &ResolvedTheme::from_spec(ThemeSpec::default()),
                        Some(&mut |_, p| pos = p),
                    );
                });
            },
        );
        assert_ne!(pos, Pos2::ZERO);
        (pos, actions)
    }

    fn pointer(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key_event(key: egui::Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn readonly_discrete_controls_emit_no_actions() {
        let mut results = vec![];
        for kind in [ControlKind::Toggle, ControlKind::Select] {
            for keyboard in [false, true] {
                for readonly in [false, true] {
                    let mut manifest = test_manifest();
                    let p = &mut manifest.params[1];
                    p.readonly = readonly;
                    if kind == ControlKind::Select {
                        p.kind = ParamKind::Enum;
                        p.labels = vec!["Off".into(), "On".into()];
                    }
                    let ctx = egui::Context::default();
                    let frame = |events| control_frame(&ctx, &manifest, kind, events);
                    let (pos, mut actions) = frame(vec![]);
                    let mut send = |events| actions.extend(frame(events).1);
                    let click = |at| {
                        vec![
                            Event::PointerMoved(at),
                            pointer(at, PointerButton::Primary, true),
                            pointer(at, PointerButton::Primary, false),
                        ]
                    };
                    if keyboard {
                        send(vec![key_event(egui::Key::Tab)]);
                        send(vec![key_event(egui::Key::Space)]);
                    } else {
                        send(click(pos));
                    }
                    if kind == ControlKind::Select {
                        send(vec![]);
                        send(click(pos + vec2(0., 42.)));
                    }
                    results.push((kind, keyboard, readonly, actions));
                }
            }
        }
        for (_, _, readonly, actions) in &results {
            assert!(
                if *readonly {
                    actions.is_empty()
                } else {
                    matches!(
                        actions.as_slice(),
                        [SurfaceAction::SetParam {
                            commit: true,
                            value: 1.,
                            ..
                        }]
                    )
                },
                "{results:?}"
            );
        }
    }

    fn test_view() -> ViewSpec {
        ViewSpec {
            id: "main".into(),
            title: "Main".into(),
            preferred_width: Some(360.0),
            preferred_height: None,
            root: ViewNode::Layout {
                kind: LayoutKind::Row,
                title: None,
                columns: None,
                children: vec![
                    ViewNode::Layout {
                        kind: LayoutKind::Group,
                        title: Some("Filter".into()),
                        columns: None,
                        children: vec![
                            ViewNode::Control {
                                kind: ControlKind::Knob,
                                param: Some("filter/cutoff".into()),
                                params: vec![],
                                tool: None,
                                tool_args: None,
                                label: None,
                                size: ControlSize::Md,
                                emphasis: Emphasis::Normal,
                                skin: None,
                            },
                            ViewNode::Control {
                                kind: ControlKind::Toggle,
                                param: Some("tone/bypass".into()),
                                params: vec![],
                                tool: None,
                                tool_args: None,
                                label: None,
                                size: ControlSize::Md,
                                emphasis: Emphasis::Accent,
                                skin: None,
                            },
                            ViewNode::Control {
                                kind: ControlKind::Button,
                                param: None,
                                params: vec![],
                                tool: Some("brighten".into()),
                                tool_args: Some(json!({"amount": 2.0})),
                                label: Some("Brighten".into()),
                                size: ControlSize::Md,
                                emphasis: Emphasis::Accent,
                                skin: None,
                            },
                        ],
                    },
                    ViewNode::Visualizer {
                        kind: VisualizerKind::Meter,
                        telemetry: "peak".into(),
                        label: Some("Peak".into()),
                        height: Some(48.0),
                    },
                ],
            },
        }
    }

    #[test]
    fn renders_modular_view_and_emits_knob_drag_and_tool_click_actions() {
        let manifest = test_manifest();
        let view = test_view();
        let theme = ResolvedTheme::from_spec(ThemeSpec::default());
        let mut params = BTreeMap::from([
            ("filter/cutoff".into(), 1000.0),
            ("tone/bypass".into(), 0.0),
        ]);
        let telemetry = BTreeMap::from([("peak".into(), vec![0.4, 0.5])]);

        let ctx = egui::Context::default();
        let mut probes: BTreeMap<String, Pos2> = BTreeMap::new();

        // Pass 1: initial layout + discover probe positions.
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480.0, 240.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let state = SurfaceState {
                        manifest: &manifest,
                        params: &params,
                        telemetry: &telemetry,
                        probe_prefix: "test",
                    };
                    let mut record = |k: &str, p: Pos2| {
                        probes.insert(k.to_owned(), p);
                    };
                    let acts = render_view(ui, &view, &state, &theme, Some(&mut record));
                    assert!(acts.is_empty());
                });
            },
        );

        let knob_pos = *probes.get("test-param-filter/cutoff").expect("knob probe");
        let tool_pos = *probes.get("test-tool-brighten").expect("tool probe");

        // Pass 2-4: drag the cutoff knob UP (raising frequency) and release.
        let mut observed = Vec::new();
        for events in [
            vec![
                Event::PointerMoved(knob_pos),
                Event::PointerButton {
                    pos: knob_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![Event::PointerMoved(knob_pos + vec2(0.0, -40.0))],
            vec![Event::PointerButton {
                pos: knob_pos + vec2(0.0, -40.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480.0, 240.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let state = SurfaceState {
                            manifest: &manifest,
                            params: &params,
                            telemetry: &telemetry,
                            probe_prefix: "test",
                        };
                        observed.extend(render_view(ui, &view, &state, &theme, None));
                    });
                },
            );
        }

        let committed = observed
            .iter()
            .find_map(|a| match a {
                SurfaceAction::SetParam {
                    key,
                    value,
                    commit: true,
                } if key == "filter/cutoff" => Some(*value),
                _ => None,
            })
            .expect("expected committed knob drag");
        assert!(
            committed > 1500.0,
            "dragging log cutoff knob up should increase frequency well above 1000 Hz, got {committed}"
        );
        params.insert("filter/cutoff".into(), committed);

        // Pass 5-6: click the semantic tool button.
        let mut tool_actions = Vec::new();
        for events in [
            vec![
                Event::PointerMoved(tool_pos),
                Event::PointerButton {
                    pos: tool_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![Event::PointerButton {
                pos: tool_pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480.0, 240.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let state = SurfaceState {
                            manifest: &manifest,
                            params: &params,
                            telemetry: &telemetry,
                            probe_prefix: "test",
                        };
                        tool_actions.extend(render_view(ui, &view, &state, &theme, None));
                    });
                },
            );
        }
        assert_eq!(
            tool_actions,
            vec![SurfaceAction::InvokeTool {
                tool: "brighten".into(),
                args: json!({"amount": 2.0}),
            }]
        );
    }

    #[test]
    fn flush_row_of_labeled_knob_columns_stays_compact_and_side_by_side() {
        let manifest = test_manifest();
        let view = ViewSpec {
            id: "impact".into(),
            title: "808 Impact".into(),
            preferred_width: None,
            preferred_height: None,
            root: ViewNode::Layout {
                kind: LayoutKind::Row,
                title: None,
                columns: None,
                children: vec![
                    ViewNode::Layout {
                        kind: LayoutKind::Column,
                        title: None,
                        columns: None,
                        children: vec![
                            ViewNode::Control {
                                kind: ControlKind::Knob,
                                param: Some("filter/cutoff".into()),
                                params: vec![],
                                tool: None,
                                tool_args: None,
                                label: Some("Punch".into()),
                                size: ControlSize::Md,
                                emphasis: Emphasis::Normal,
                                skin: None,
                            },
                            ViewNode::Label {
                                text: "Initial pitch drop".into(),
                                emphasis: Emphasis::Muted,
                            },
                        ],
                    },
                    ViewNode::Layout {
                        kind: LayoutKind::Column,
                        title: None,
                        columns: None,
                        children: vec![
                            ViewNode::Control {
                                kind: ControlKind::Toggle,
                                param: Some("tone/bypass".into()),
                                params: vec![],
                                tool: None,
                                tool_args: None,
                                label: Some("Bypass".into()),
                                size: ControlSize::Md,
                                emphasis: Emphasis::Normal,
                                skin: None,
                            },
                            ViewNode::Label {
                                text: "High-note slide".into(),
                                emphasis: Emphasis::Muted,
                            },
                        ],
                    },
                ],
            },
        };
        let theme = ResolvedTheme::from_spec(ThemeSpec::default());
        let params = BTreeMap::from([
            ("filter/cutoff".into(), 1000.0),
            ("tone/bypass".into(), 0.0),
        ]);
        let telemetry = BTreeMap::new();
        let ctx = egui::Context::default();
        let mut probes: BTreeMap<String, Pos2> = BTreeMap::new();
        let mut rect_w = 0.0;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 260.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let state = SurfaceState {
                        manifest: &manifest,
                        params: &params,
                        telemetry: &telemetry,
                        probe_prefix: "impact",
                    };
                    let mut record = |k: &str, p: Pos2| {
                        probes.insert(k.to_owned(), p);
                    };
                    let resp = ui.scope(|ui| {
                        render_view_with_options(
                            ui,
                            &view,
                            &state,
                            &theme,
                            RenderOptions { framed: false },
                            Some(&mut record),
                        )
                    });
                    rect_w = resp.response.rect.width();
                });
            },
        );
        let p1 = probes["impact-param-filter/cutoff"];
        let p2 = probes["impact-param-tone/bypass"];
        assert!(
            p2.x > p1.x + 60.0 && p2.x < 340.0,
            "expected compact side-by-side columns, got p1={p1:?}, p2={p2:?}, rect_w={rect_w}"
        );
    }
}
