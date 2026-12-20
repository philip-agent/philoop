//! Deterministic GPU-rendered monolithic faceplate engine for PACT plugins
//! (`pact_spec::FaceplateSpec`).
//!
//! Unlike OAC (which is host-themed and managed dynamically by AI agents), a
//! PACT monolithic faceplate owns its full visual identity — gradient chassis,
//! recessed glossy screens with live reactive curves, bespoke hardware/neon/
//! vintage knobs, LEDs, and typography — rendered directly in Philoop's `egui`
//! canvas at 120 FPS with zero OS WebView airspace glitches.
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, ComboBox, CornerRadius, FontId, Frame, Id, Layout,
    Margin, Mesh, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
};
use oac_spec::{Manifest, ParamKind, ParamSpec};
use oac_ui::{parse_hex_color, SurfaceAction};
use philoop_engine::pact::spec::{
    DisplayKind, FaceplateHeader, FaceplateNode, FaceplateSpec, FaceplateStyle, KnobStyle,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::f32::consts::TAU;

struct Palette {
    bg_top: Color32,
    bg_bottom: Color32,
    surface: Color32,
    screen: Color32,
    border: Color32,
    accent: Color32,
    accent_alt: Color32,
    text: Color32,
    muted: Color32,
    radius: u8,
    glow: bool,
}

impl Palette {
    fn from_style(s: &FaceplateStyle) -> Self {
        Self {
            bg_top: parse_hex_color(&s.bg_top).unwrap_or(Color32::from_rgb(0x11, 0x14, 0x1b)),
            bg_bottom: parse_hex_color(&s.bg_bottom).unwrap_or(Color32::from_rgb(0x1a, 0x1f, 0x29)),
            surface: parse_hex_color(&s.surface).unwrap_or(Color32::from_rgb(0x1f, 0x25, 0x31)),
            screen: parse_hex_color(&s.screen).unwrap_or(Color32::from_rgb(0x08, 0x0a, 0x0f)),
            border: parse_hex_color(&s.border).unwrap_or(Color32::from_rgb(0x32, 0x3a, 0x4a)),
            accent: parse_hex_color(&s.accent).unwrap_or(Color32::from_rgb(0xff, 0x6b, 0x2b)),
            accent_alt: parse_hex_color(&s.accent_alt)
                .unwrap_or(Color32::from_rgb(0xff, 0xc1, 0x45)),
            text: parse_hex_color(&s.text).unwrap_or(Color32::from_rgb(0xee, 0xf2, 0xf8)),
            muted: parse_hex_color(&s.muted).unwrap_or(Color32::from_rgb(0x8e, 0x98, 0xab)),
            radius: s.corner_radius.round().clamp(0.0, 18.0) as u8,
            glow: s.glow,
        }
    }

    fn resolve_color(&self, hex: Option<&str>, fallback: Color32) -> Color32 {
        hex.and_then(parse_hex_color).unwrap_or(fallback)
    }
}

fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

fn push_quad(
    mesh: &mut Mesh,
    a: (Pos2, Color32),
    b: (Pos2, Color32),
    c: (Pos2, Color32),
    d: (Pos2, Color32),
) {
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(a.0, a.1);
    mesh.colored_vertex(b.0, b.1);
    mesh.colored_vertex(c.0, c.1);
    mesh.colored_vertex(d.0, d.1);
    mesh.add_triangle(base, base + 1, base + 2);
    mesh.add_triangle(base, base + 2, base + 3);
}

fn paint_vertical_gradient(
    p: &egui::Painter,
    rect: Rect,
    top: Color32,
    bottom: Color32,
    radius: u8,
) {
    // Crisp rounded base fill + vertical gradient mesh clipped inside.
    p.rect_filled(rect, CornerRadius::same(radius), top);
    let inner = rect.shrink(1.0);
    if inner.is_positive() {
        let mut mesh = Mesh::default();
        push_quad(
            &mut mesh,
            (inner.left_top(), top),
            (inner.right_top(), top),
            (inner.right_bottom(), bottom),
            (inner.left_bottom(), bottom),
        );
        p.add(Shape::mesh(mesh));
    }
}

/// Render a PACT plugin's bespoke monolithic [`FaceplateSpec`] directly into `ui`.
pub(super) fn render_faceplate(
    ui: &mut Ui,
    spec: &FaceplateSpec,
    manifest: &Manifest,
    params: &BTreeMap<String, f64>,
    telemetry: &BTreeMap<String, Vec<f32>>,
    probe_prefix: &str,
    mut probe: impl FnMut(&str, Pos2),
) -> Vec<SurfaceAction> {
    let pal = Palette::from_style(&spec.style);
    let mut actions = Vec::new();
    let mut ctx = Ctx {
        pal: &pal,
        manifest,
        params,
        telemetry,
        probe_prefix,
        probe: &mut probe,
        actions: &mut actions,
        seq: 0,
    };

    let desired_w = spec
        .width
        .map(|w| w.max(260.0))
        .unwrap_or_else(|| ui.available_width().max(320.0));
    let outer_w = ui
        .available_width()
        .max(desired_w.min(ui.available_width()));

    // Paint chassis backdrop using an egui Frame that measures content first.
    let bg_idx = ui.painter().add(Shape::Noop);
    let resp = Frame::NONE
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width((outer_w - 24.0).max(240.0));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                if let Some(header) = &spec.header {
                    ctx.header(ui, header);
                }
                ctx.node(ui, &spec.body);
            });
        })
        .response;

    let rect = resp.rect;
    let mut shapes = Vec::new();
    // Chassis gradient + subtle top specular bevel + crisp bezel outline.
    let mut tmp_mesh = Mesh::default();
    push_quad(
        &mut tmp_mesh,
        (rect.left_top(), pal.bg_top),
        (rect.right_top(), pal.bg_top),
        (rect.right_bottom(), pal.bg_bottom),
        (rect.left_bottom(), pal.bg_bottom),
    );
    shapes.push(Shape::rect_filled(
        rect,
        CornerRadius::same(pal.radius),
        pal.bg_top,
    ));
    shapes.push(Shape::mesh(tmp_mesh));
    shapes.push(Shape::line_segment(
        [
            pos2(rect.left() + pal.radius as f32, rect.top() + 1.0),
            pos2(rect.right() - pal.radius as f32, rect.top() + 1.0),
        ],
        Stroke::new(1.0_f32, alpha(Color32::WHITE, 26)),
    ));
    shapes.push(Shape::rect_stroke(
        rect,
        CornerRadius::same(pal.radius),
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    ));
    ui.painter().set(bg_idx, Shape::Vec(shapes));

    actions
}

struct Ctx<'a, F: FnMut(&str, Pos2)> {
    pal: &'a Palette,
    manifest: &'a Manifest,
    params: &'a BTreeMap<String, f64>,
    telemetry: &'a BTreeMap<String, Vec<f32>>,
    probe_prefix: &'a str,
    probe: &'a mut F,
    actions: &'a mut Vec<SurfaceAction>,
    seq: usize,
}

impl<F: FnMut(&str, Pos2)> Ctx<'_, F> {
    fn next_salt(&mut self) -> usize {
        self.seq += 1;
        self.seq
    }

    fn record_probe(&mut self, suffix: &str, at: Pos2) {
        if self.probe_prefix.is_empty() {
            (self.probe)(suffix, at);
        } else {
            (self.probe)(&format!("{}-{suffix}", self.probe_prefix), at);
        }
    }

    fn param_val(&self, spec: &ParamSpec) -> f64 {
        self.params
            .get(&spec.key)
            .copied()
            .unwrap_or(spec.default)
            .clamp(spec.min, spec.max)
    }

    fn header(&mut self, ui: &mut Ui, h: &FaceplateHeader) {
        ui.horizontal(|ui| {
            // Accent vertical bar beside plugin wordmark.
            let (bar, _) = ui.allocate_exact_size(vec2(3.5, 24.0), Sense::hover());
            let p = ui.painter();
            if self.pal.glow {
                p.rect_filled(
                    bar.expand(2.0),
                    CornerRadius::same(2),
                    alpha(self.pal.accent, 55),
                );
            }
            p.rect_filled(bar, CornerRadius::same(2), self.pal.accent);

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&h.title)
                            .strong()
                            .size(15.5)
                            .color(self.pal.text),
                    );
                    if let Some(badge) = &h.badge {
                        Frame::NONE
                            .fill(alpha(self.pal.accent, 34))
                            .stroke(Stroke::new(1.0_f32, alpha(self.pal.accent, 140)))
                            .corner_radius(CornerRadius::same(3))
                            .inner_margin(Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(badge)
                                        .size(9.5)
                                        .strong()
                                        .color(self.pal.accent_alt),
                                );
                            });
                    }
                });
                if let Some(sub) = &h.subtitle {
                    ui.label(RichText::new(sub).size(10.0).color(self.pal.muted));
                }
            });

            if let Some(meter_key) = h.meter.as_deref() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let data = self
                        .telemetry
                        .get(meter_key)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let (r, _) = ui.allocate_exact_size(vec2(88.0, 14.0), Sense::hover());
                    paint_horizontal_meter(ui.painter(), r, data, self.pal);
                });
            }
        });
        let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0), Sense::hover());
        ui.painter().line_segment(
            [sep.left_center(), sep.right_center()],
            Stroke::new(1.0_f32, alpha(self.pal.border, 160)),
        );
    }

    fn node(&mut self, ui: &mut Ui, node: &FaceplateNode) {
        match node {
            FaceplateNode::Row { gap, children } => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(*gap, *gap);
                    for c in children {
                        self.node(ui, c);
                    }
                });
            }
            FaceplateNode::Column { gap, children } => {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(*gap, *gap);
                    for c in children {
                        self.node(ui, c);
                    }
                });
            }
            FaceplateNode::Grid {
                columns,
                gap,
                children,
            } => {
                let cols = (*columns).clamp(1, 12) as usize;
                let salt = self.next_salt();
                egui::Grid::new(("pact-fp-grid", salt))
                    .spacing(vec2(*gap, *gap))
                    .show(ui, |ui| {
                        for (i, c) in children.iter().enumerate() {
                            self.node(ui, c);
                            if (i + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
            }
            FaceplateNode::Section {
                title,
                accent,
                fill,
                children,
            } => {
                let fill_col = self.pal.resolve_color(fill.as_deref(), self.pal.surface);
                let accent_col = self.pal.resolve_color(accent.as_deref(), self.pal.accent);
                let radius = self.pal.radius.min(6);
                let resp = Frame::NONE
                    .fill(fill_col)
                    .stroke(Stroke::new(1.0_f32, self.pal.border))
                    .corner_radius(CornerRadius::same(radius))
                    .inner_margin(Margin {
                        left: 10,
                        right: 10,
                        top: 9,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
                                ui.label(
                                    RichText::new(t).size(10.5).strong().color(self.pal.muted),
                                );
                            }
                            for c in children {
                                self.node(ui, c);
                            }
                        });
                    })
                    .response;
                // Sleek top colored accent trim along the section bay.
                let top_bar = Rect::from_min_max(
                    pos2(resp.rect.left() + radius as f32, resp.rect.top() + 0.5),
                    pos2(resp.rect.right() - radius as f32, resp.rect.top() + 2.5),
                );
                ui.painter()
                    .rect_filled(top_bar, CornerRadius::same(1), alpha(accent_col, 210));
            }
            FaceplateNode::Display {
                kind,
                title,
                params,
                telemetry,
                height,
                color,
            } => self.display(
                ui,
                *kind,
                title.as_deref(),
                params,
                telemetry.as_deref(),
                *height,
                color.as_deref(),
            ),
            FaceplateNode::Knob {
                param,
                label,
                radius,
                style,
                color,
                ticks,
                bipolar,
            } => {
                if let Some(spec) = self.manifest.param_by_key(param) {
                    self.knob(
                        ui,
                        spec,
                        label.as_deref(),
                        *radius,
                        *style,
                        color.as_deref(),
                        *ticks,
                        *bipolar,
                    );
                }
            }
            FaceplateNode::Fader {
                param,
                label,
                height,
                color,
            } => {
                if let Some(spec) = self.manifest.param_by_key(param) {
                    self.fader(ui, spec, label.as_deref(), *height, color.as_deref());
                }
            }
            FaceplateNode::Toggle {
                param,
                label,
                color,
            } => {
                if let Some(spec) = self.manifest.param_by_key(param) {
                    self.toggle(ui, spec, label.as_deref(), color.as_deref());
                }
            }
            FaceplateNode::Select { param, label } => {
                if let Some(spec) = self.manifest.param_by_key(param) {
                    self.select(ui, spec, label.as_deref());
                }
            }
            FaceplateNode::XyPad {
                x_param,
                y_param,
                label,
                size,
                color,
            } => {
                if let (Some(xs), Some(ys)) = (
                    self.manifest.param_by_key(x_param),
                    self.manifest.param_by_key(y_param),
                ) {
                    self.xy_pad(ui, xs, ys, label.as_deref(), *size, color.as_deref());
                }
            }
            FaceplateNode::Button {
                tool,
                args,
                label,
                color,
            } => self.button(ui, tool, args.as_ref(), label.as_deref(), color.as_deref()),
            FaceplateNode::Text {
                text,
                size,
                bold,
                color,
            } => {
                let c = self.pal.resolve_color(color.as_deref(), self.pal.text);
                let mut rt = RichText::new(text).size(size.clamp(9.0, 28.0)).color(c);
                if *bold {
                    rt = rt.strong();
                }
                ui.label(rt);
            }
            FaceplateNode::Divider { color } => {
                let c = self
                    .pal
                    .resolve_color(color.as_deref(), alpha(self.pal.border, 160));
                let (r, _) = ui
                    .allocate_exact_size(vec2(ui.available_width().max(40.0), 4.0), Sense::hover());
                ui.painter()
                    .line_segment([r.left_center(), r.right_center()], Stroke::new(1.0_f32, c));
            }
            FaceplateNode::Spacer { size } => {
                ui.add_space(size.clamp(0.0, 64.0));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn display(
        &mut self,
        ui: &mut Ui,
        kind: DisplayKind,
        title: Option<&str>,
        param_keys: &[String],
        telemetry_key: Option<&str>,
        height: f32,
        color: Option<&str>,
    ) {
        let accent = self.pal.resolve_color(color, self.pal.accent);
        let h = height.clamp(36.0, 240.0);
        let w = match kind {
            DisplayKind::Meter => 52.0,
            DisplayKind::Led => 44.0,
            _ => ui.available_width().clamp(150.0, 260.0),
        };
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let p = ui.painter();

        // Recessed dark glossy screen + subtle calibration grid.
        paint_vertical_gradient(
            p,
            rect,
            self.pal.screen,
            mix(self.pal.screen, self.pal.surface, 0.25),
            5,
        );
        p.rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.0_f32, self.pal.border),
            StrokeKind::Inside,
        );
        let inner = rect.shrink2(vec2(8.0, 8.0));
        let grid_c = alpha(self.pal.border, 60);
        for i in 1..4 {
            let t = i as f32 / 4.0;
            let y = inner.top() + inner.height() * t;
            p.line_segment(
                [pos2(inner.left(), y), pos2(inner.right(), y)],
                Stroke::new(1.0_f32, grid_c),
            );
            let x = inner.left() + inner.width() * t;
            p.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.bottom())],
                Stroke::new(1.0_f32, grid_c),
            );
        }

        let norm_at = |idx: usize, default: f32| -> f32 {
            param_keys
                .get(idx)
                .and_then(|k| self.manifest.param_by_key(k))
                .map(|s| s.normalize(self.param_val(s)) as f32)
                .unwrap_or(default)
        };

        let plot = Rect::from_min_max(
            pos2(
                inner.left(),
                inner.top() + if title.is_some() { 12.0 } else { 2.0 },
            ),
            inner.max,
        );

        match kind {
            DisplayKind::Envelope => {
                // Works for both 4-param ADSR and 2-3 param 808 Punch/Decay/Release!
                let (a, d, s, r) = match param_keys.len() {
                    0 => (0.08, 0.45, 0.5, 0.25),
                    1 => (0.04, norm_at(0, 0.5), 0.12, 0.2),
                    2 => (0.04, norm_at(0, 0.5), 0.08, norm_at(1, 0.25)),
                    3 => (norm_at(0, 0.05), norm_at(1, 0.5), 0.15, norm_at(2, 0.25)),
                    _ => (
                        norm_at(0, 0.08),
                        norm_at(1, 0.3),
                        norm_at(2, 0.65),
                        norm_at(3, 0.25),
                    ),
                };
                let pw = plot.width();
                let ph = plot.height();
                let x0 = plot.left();
                let x1 = x0 + pw * (0.04 + 0.22 * a);
                let x2 = x1 + pw * (0.10 + 0.36 * d);
                let x3 = (x2 + pw * 0.14).min(plot.right() - pw * (0.06 + 0.26 * r));
                let x4 = plot.right();
                let mut pts = Vec::with_capacity(40);
                pts.push(pos2(x0, plot.bottom()));
                pts.push(pos2(x1, plot.top()));
                for i in 1..=16 {
                    let t = i as f32 / 16.0;
                    let curve = s + (1.0 - s) * (-3.2 * t).exp();
                    pts.push(pos2(x1 + (x2 - x1) * t, plot.bottom() - ph * curve));
                }
                pts.push(pos2(x3, plot.bottom() - ph * s));
                for i in 1..=12 {
                    let t = i as f32 / 12.0;
                    let curve = s * (-3.5 * t).exp();
                    pts.push(pos2(x3 + (x4 - x3) * t, plot.bottom() - ph * curve));
                }
                paint_glow_curve(p, &pts, plot.bottom(), accent, self.pal.glow);
            }
            DisplayKind::Waveshaper => {
                // Nonlinear transfer curve y = tanh(x * drive_lin + grit * x^2).
                let drive_n = norm_at(0, 0.4);
                let grit_n = if param_keys.len() > 1 {
                    norm_at(1, 0.0)
                } else {
                    0.0
                };
                let gain = 1.0 + drive_n * 11.0;
                // Subtle linear reference diagonal.
                p.line_segment(
                    [plot.left_bottom(), plot.right_top()],
                    Stroke::new(1.0_f32, alpha(self.pal.muted, 55)),
                );
                let mut pts = Vec::with_capacity(49);
                for i in 0..=48 {
                    let u = i as f32 / 48.0;
                    let x = u * 2.0 - 1.0;
                    let asym = grit_n * 0.65 * x * x;
                    let y = (x * gain + asym).tanh().clamp(-1.0, 1.0);
                    let py = plot.center().y - y * (plot.height() * 0.46);
                    pts.push(pos2(plot.left() + u * plot.width(), py));
                }
                if self.pal.glow {
                    p.add(Shape::line(
                        pts.clone(),
                        Stroke::new(5.0_f32, alpha(accent, 45)),
                    ));
                }
                p.add(Shape::line(pts, Stroke::new(2.0_f32, accent)));
            }
            DisplayKind::Filter => {
                let cutoff_n = norm_at(0, 0.55);
                let res_n = if param_keys.len() > 1 {
                    norm_at(1, 0.25)
                } else {
                    0.2
                };
                let mut pts = Vec::with_capacity(49);
                for i in 0..=48 {
                    let u = i as f32 / 48.0;
                    let dist = u - cutoff_n;
                    let pass = 1.0 / (1.0 + (dist * 10.0).max(0.0).powi(2));
                    let peak = (-((dist * 11.0).powi(2))).exp() * res_n * 0.42;
                    let y = (pass * 0.68 + peak).clamp(0.0, 0.98);
                    pts.push(pos2(
                        plot.left() + u * plot.width(),
                        plot.bottom() - y * plot.height(),
                    ));
                }
                paint_glow_curve(p, &pts, plot.bottom(), accent, self.pal.glow);
            }
            DisplayKind::Meter => {
                let data = telemetry_key
                    .and_then(|k| self.telemetry.get(k))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let ch = data.len().clamp(2, 4);
                let bw = (plot.width() / ch as f32 - 3.0).max(5.0);
                for c in 0..ch {
                    let v = data.get(c).copied().unwrap_or(0.0).abs().clamp(0.0, 1.0);
                    let x = plot.left() + c as f32 * (bw + 3.0);
                    let bh = plot.height() * v;
                    let bar = Rect::from_min_max(
                        pos2(x, plot.bottom() - bh),
                        pos2(x + bw, plot.bottom()),
                    );
                    if bh > 0.5 {
                        p.rect_filled(bar, CornerRadius::same(2), accent);
                    }
                }
            }
            DisplayKind::Scope => {
                let data = telemetry_key
                    .and_then(|k| self.telemetry.get(k))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if data.len() >= 2 {
                    let pts: Vec<Pos2> = data
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let u = i as f32 / (data.len() - 1) as f32;
                            pos2(
                                plot.left() + u * plot.width(),
                                plot.center().y - v.clamp(-1.0, 1.0) * plot.height() * 0.44,
                            )
                        })
                        .collect();
                    if self.pal.glow {
                        p.add(Shape::line(
                            pts.clone(),
                            Stroke::new(4.5_f32, alpha(accent, 45)),
                        ));
                    }
                    p.add(Shape::line(pts, Stroke::new(1.8_f32, accent)));
                } else {
                    p.line_segment(
                        [
                            pos2(plot.left(), plot.center().y),
                            pos2(plot.right(), plot.center().y),
                        ],
                        Stroke::new(1.2_f32, alpha(accent, 110)),
                    );
                }
            }
            DisplayKind::Spectrum => {
                let data = telemetry_key
                    .and_then(|k| self.telemetry.get(k))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let n = data.len().clamp(8, 32);
                let bw = (plot.width() / n as f32).max(2.0);
                for i in 0..n {
                    let v = data.get(i).copied().unwrap_or(0.0).abs().clamp(0.0, 1.0);
                    let bh = plot.height() * v;
                    if bh > 0.5 {
                        let x = plot.left() + i as f32 * bw;
                        p.rect_filled(
                            Rect::from_min_max(
                                pos2(x, plot.bottom() - bh),
                                pos2((x + bw - 1.5).max(x + 1.0), plot.bottom()),
                            ),
                            CornerRadius::same(1),
                            accent,
                        );
                    }
                }
            }
            DisplayKind::Led => {
                let v = telemetry_key
                    .and_then(|k| self.telemetry.get(k))
                    .and_then(|d| d.first().copied())
                    .unwrap_or_else(|| norm_at(0, 0.0))
                    .abs()
                    .clamp(0.0, 1.0);
                let c = plot.center();
                if self.pal.glow && v > 0.05 {
                    p.circle_filled(c, 11.0, alpha(accent, (v * 90.0) as u8));
                }
                p.circle_filled(c, 5.5, mix(self.pal.border, accent, v));
            }
        }

        if let Some(t) = title {
            p.text(
                pos2(rect.left() + 8.0, rect.top() + 7.0),
                Align2::LEFT_TOP,
                t,
                FontId::proportional(9.5),
                self.pal.muted,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn knob(
        &mut self,
        ui: &mut Ui,
        spec: &ParamSpec,
        label: Option<&str>,
        radius: f32,
        style: KnobStyle,
        color: Option<&str>,
        ticks: bool,
        bipolar: bool,
    ) {
        let r = radius.clamp(14.0, 42.0);
        let dia = r * 2.0 + if ticks { 10.0 } else { 4.0 };
        let cell_w = (dia + 18.0).max(68.0);
        let accent = self.pal.resolve_color(color, self.pal.accent);
        let title = label.unwrap_or(&spec.name);
        let saved = self.param_val(spec);

        ui.vertical(|ui| {
            ui.set_min_width(cell_w);
            ui.set_max_width(cell_w);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let (rect, resp) = ui.allocate_exact_size(vec2(dia, dia), Sense::click_and_drag());
                let mem_key = resp.id.with("pact-fp-knob");
                let (val, changed, commit) = drag_scalar(ui, &resp, mem_key, spec, saved, 145.0);
                self.record_probe(&format!("param-{}", spec.key), rect.center());

                let norm = spec.normalize(val) as f32;
                paint_monolithic_knob(
                    ui.painter(),
                    rect.center(),
                    r,
                    norm,
                    resp.hovered() || resp.dragged(),
                    accent,
                    self.pal,
                    style,
                    ticks,
                    bipolar,
                );
                let formatted = spec.format_default(val);
                let _ = resp.on_hover_text(format!("{title}: {formatted}"));
                ui.label(
                    RichText::new(title)
                        .size(10.5)
                        .strong()
                        .color(self.pal.text),
                );
                Frame::NONE
                    .fill(alpha(self.pal.screen, 190))
                    .stroke(Stroke::new(1.0_f32, alpha(self.pal.border, 120)))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(RichText::new(formatted).size(9.5).color(self.pal.muted));
                    });
                if changed || commit {
                    self.actions.push(SurfaceAction::SetParam {
                        key: spec.key.clone(),
                        value: val,
                        commit,
                    });
                }
            });
        });
    }

    fn fader(
        &mut self,
        ui: &mut Ui,
        spec: &ParamSpec,
        label: Option<&str>,
        height: f32,
        color: Option<&str>,
    ) {
        let accent = self.pal.resolve_color(color, self.pal.accent);
        let h = height.clamp(56.0, 180.0);
        let title = label.unwrap_or(&spec.name);
        let saved = self.param_val(spec);
        ui.vertical(|ui| {
            ui.set_min_width(60.0);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let (rect, resp) = ui.allocate_exact_size(vec2(26.0, h), Sense::click_and_drag());
                let mem_key = resp.id.with("pact-fp-fader");
                let (val, changed, commit) = drag_scalar(ui, &resp, mem_key, spec, saved, h);
                self.record_probe(&format!("param-{}", spec.key), rect.center());

                let norm = spec.normalize(val) as f32;
                let p = ui.painter();
                let groove = Rect::from_center_size(rect.center(), vec2(6.0, rect.height() - 10.0));
                p.rect_filled(groove, CornerRadius::same(3), self.pal.screen);
                p.rect_stroke(
                    groove,
                    CornerRadius::same(3),
                    Stroke::new(1.0_f32, self.pal.border),
                    StrokeKind::Inside,
                );
                let fill_top = groove.bottom() - groove.height() * norm;
                let fill = Rect::from_min_max(pos2(groove.left(), fill_top), groove.max);
                if self.pal.glow {
                    p.rect_filled(fill.expand(1.5), CornerRadius::same(2), alpha(accent, 55));
                }
                p.rect_filled(fill, CornerRadius::same(2), accent);

                let thumb_y = fill_top.clamp(groove.top() + 6.0, groove.bottom() - 6.0);
                let thumb =
                    Rect::from_center_size(pos2(rect.center().x, thumb_y), vec2(22.0, 11.0));
                p.rect_filled(
                    thumb,
                    CornerRadius::same(3),
                    mix(self.pal.surface, self.pal.text, 0.25),
                );
                p.rect_stroke(
                    thumb,
                    CornerRadius::same(3),
                    Stroke::new(
                        1.0_f32,
                        if resp.hovered() || resp.dragged() {
                            accent
                        } else {
                            self.pal.border
                        },
                    ),
                    StrokeKind::Inside,
                );
                p.line_segment(
                    [
                        pos2(thumb.left() + 4.0, thumb.center().y),
                        pos2(thumb.right() - 4.0, thumb.center().y),
                    ],
                    Stroke::new(1.5_f32, accent),
                );
                let formatted = spec.format_default(val);
                let _ = resp.on_hover_text(format!("{title}: {formatted}"));
                ui.label(
                    RichText::new(title)
                        .size(10.5)
                        .strong()
                        .color(self.pal.text),
                );
                ui.label(RichText::new(formatted).size(9.5).color(self.pal.muted));
                if changed || commit {
                    self.actions.push(SurfaceAction::SetParam {
                        key: spec.key.clone(),
                        value: val,
                        commit,
                    });
                }
            });
        });
    }

    fn toggle(&mut self, ui: &mut Ui, spec: &ParamSpec, label: Option<&str>, color: Option<&str>) {
        let accent = self.pal.resolve_color(color, self.pal.accent);
        let title = label.unwrap_or(&spec.name);
        let saved = self.param_val(spec);
        let on = spec.normalize(saved) >= 0.5;
        let fill = if on {
            mix(self.pal.surface, accent, 0.26)
        } else {
            self.pal.screen
        };
        let resp = ui.add(
            egui::Button::new(
                RichText::new(format!("{}  {title}", if on { "●" } else { "○" }))
                    .size(11.0)
                    .strong()
                    .color(if on { self.pal.text } else { self.pal.muted }),
            )
            .fill(fill)
            .stroke(Stroke::new(
                1.0_f32,
                if on { accent } else { self.pal.border },
            ))
            .corner_radius(CornerRadius::same(4)),
        );
        self.record_probe(&format!("param-{}", spec.key), resp.rect.center());
        if resp.clicked() && !spec.readonly {
            self.actions.push(SurfaceAction::SetParam {
                key: spec.key.clone(),
                value: if on { spec.min } else { spec.max },
                commit: true,
            });
        }
    }

    fn select(&mut self, ui: &mut Ui, spec: &ParamSpec, label: Option<&str>) {
        let title = label.unwrap_or(&spec.name);
        let saved = self.param_val(spec);
        let idx = (saved.round() as isize).max(0) as usize;
        let count = if !spec.labels.is_empty() {
            spec.labels.len()
        } else {
            ((spec.max - spec.min).round().max(1.0) as usize) + 1
        };
        let mut picked = None;
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(10.0).color(self.pal.muted));
            let resp = ComboBox::from_id_salt(("pact-fp-select", &spec.key, self.probe_prefix))
                .selected_text(spec.format_default(saved))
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
        });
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
    }

    fn xy_pad(
        &mut self,
        ui: &mut Ui,
        xs: &ParamSpec,
        ys: &ParamSpec,
        label: Option<&str>,
        size: f32,
        color: Option<&str>,
    ) {
        let accent = self.pal.resolve_color(color, self.pal.accent);
        let side = size.clamp(72.0, 220.0);
        ui.vertical(|ui| {
            if let Some(t) = label {
                ui.label(RichText::new(t).size(10.0).color(self.pal.muted));
            }
            let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());
            self.record_probe(&format!("xy-{}-{}", xs.key, ys.key), rect.center());
            let mut nx = xs.normalize(self.param_val(xs)) as f32;
            let mut ny = ys.normalize(self.param_val(ys)) as f32;
            let mut changed = false;
            if (resp.dragged() || resp.clicked()) && !xs.readonly && !ys.readonly {
                if let Some(pos) = resp.interact_pointer_pos() {
                    nx = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                    ny = (1.0 - (pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
                    changed = true;
                }
            }
            let commit = resp.drag_stopped() || resp.clicked();
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(5), self.pal.screen);
            p.rect_stroke(
                rect,
                CornerRadius::same(5),
                Stroke::new(1.0_f32, self.pal.border),
                StrokeKind::Inside,
            );
            let dot = pos2(
                rect.left() + nx * rect.width(),
                rect.bottom() - ny * rect.height(),
            );
            p.line_segment(
                [pos2(dot.x, rect.top()), pos2(dot.x, rect.bottom())],
                Stroke::new(1.0_f32, alpha(accent, 90)),
            );
            p.line_segment(
                [pos2(rect.left(), dot.y), pos2(rect.right(), dot.y)],
                Stroke::new(1.0_f32, alpha(accent, 90)),
            );
            if self.pal.glow {
                p.circle_filled(dot, 10.0, alpha(accent, 55));
            }
            p.circle_filled(dot, 5.0, accent);
            p.circle_stroke(dot, 5.0, Stroke::new(1.2_f32, self.pal.text));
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

    fn button(
        &mut self,
        ui: &mut Ui,
        tool: &str,
        args: Option<&serde_json::Value>,
        label: Option<&str>,
        color: Option<&str>,
    ) {
        let accent = self.pal.resolve_color(color, self.pal.accent);
        let caption = label.unwrap_or(tool);
        let tip = self
            .manifest
            .tools
            .iter()
            .find(|t| t.name == tool)
            .map(|t| t.description.as_str())
            .unwrap_or("");
        let mut resp = ui.add(
            egui::Button::new(
                RichText::new(caption)
                    .size(11.5)
                    .strong()
                    .color(self.pal.text),
            )
            .fill(alpha(accent, 55))
            .stroke(Stroke::new(1.0_f32, accent))
            .corner_radius(CornerRadius::same(4))
            .min_size(vec2(64.0, 26.0)),
        );
        if !tip.is_empty() {
            resp = resp.on_hover_text(tip);
        }
        self.record_probe(&format!("tool-{tool}"), resp.rect.center());
        if resp.clicked() {
            self.actions.push(SurfaceAction::InvokeTool {
                tool: tool.to_owned(),
                args: args.cloned().unwrap_or_else(|| json!({})),
            });
        }
    }
}

fn paint_horizontal_meter(p: &egui::Painter, rect: Rect, data: &[f32], pal: &Palette) {
    p.rect_filled(rect, CornerRadius::same(3), pal.screen);
    p.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(2.0);
    let rows = 2;
    let rh = (inner.height() - 1.0) * 0.5;
    for ch in 0..rows {
        let v = data.get(ch).copied().unwrap_or(0.0).abs().clamp(0.0, 1.0);
        let y = inner.top() + ch as f32 * (rh + 1.0);
        let bw = inner.width() * v;
        if bw > 0.5 {
            let color = if v > 0.9 {
                Color32::from_rgb(0xff, 0x3b, 0x3b)
            } else if v > 0.65 {
                pal.accent_alt
            } else {
                pal.accent
            };
            p.rect_filled(
                Rect::from_min_size(pos2(inner.left(), y), vec2(bw, rh)),
                CornerRadius::same(1),
                color,
            );
        }
    }
}

fn paint_glow_curve(p: &egui::Painter, pts: &[Pos2], baseline_y: f32, accent: Color32, glow: bool) {
    if pts.len() < 2 {
        return;
    }
    // Translucent area shading under curve.
    let mut mesh = Mesh::default();
    let top_c = alpha(accent, 44);
    let bot_c = alpha(accent, 6);
    for w in pts.windows(2) {
        let a = w[0];
        let b = w[1];
        push_quad(
            &mut mesh,
            (a, top_c),
            (b, top_c),
            (pos2(b.x, baseline_y), bot_c),
            (pos2(a.x, baseline_y), bot_c),
        );
    }
    p.add(Shape::mesh(mesh));
    if glow {
        p.add(Shape::line(
            pts.to_vec(),
            Stroke::new(5.5_f32, alpha(accent, 48)),
        ));
    }
    p.add(Shape::line(pts.to_vec(), Stroke::new(2.0_f32, accent)));
}

#[allow(clippy::too_many_arguments)]
fn paint_monolithic_knob(
    p: &egui::Painter,
    center: Pos2,
    radius: f32,
    norm: f32,
    hot: bool,
    accent: Color32,
    pal: &Palette,
    style: KnobStyle,
    ticks: bool,
    bipolar: bool,
) {
    let sweep = 270.0_f32.to_radians();
    let start = -std::f32::consts::FRAC_PI_2 - sweep * 0.5;
    let cur = start + sweep * norm.clamp(0.0, 1.0);

    if ticks {
        for i in 0..=10 {
            let a = start + sweep * (i as f32 / 10.0);
            let dir = Vec2::angled(a);
            let major = i % 5 == 0;
            let len = if major { 4.0 } else { 2.5 };
            p.line_segment(
                [
                    center + dir * (radius + 1.0),
                    center + dir * (radius + 1.0 + len),
                ],
                Stroke::new(
                    if major { 1.4_f32 } else { 1.0_f32 },
                    alpha(pal.muted, if major { 180 } else { 110 }),
                ),
            );
        }
    }

    // Track arc + active value arc (unipolar or bipolar center-zero).
    let arc_r = radius - 1.5;
    paint_arc(
        p,
        center,
        arc_r,
        start,
        start + sweep,
        Stroke::new(3.0_f32, alpha(pal.border, 190)),
    );
    let (a0, a1) = if bipolar {
        let mid = start + sweep * 0.5;
        if cur >= mid {
            (mid, cur)
        } else {
            (cur, mid)
        }
    } else {
        (start, cur)
    };
    if (a1 - a0).abs() > 0.005 {
        if pal.glow {
            paint_arc(
                p,
                center,
                arc_r,
                a0,
                a1,
                Stroke::new(6.5_f32, alpha(accent, 48)),
            );
        }
        paint_arc(p, center, arc_r, a0, a1, Stroke::new(3.0_f32, accent));
    }

    let cap_r = (radius - 5.5).max(5.0);
    match style {
        KnobStyle::NeonRing => {
            p.circle_filled(center, cap_r, pal.screen);
            p.circle_stroke(
                center,
                cap_r,
                Stroke::new(1.5_f32, alpha(accent, if hot { 240 } else { 150 })),
            );
        }
        KnobStyle::Hardware => {
            p.circle_filled(center + vec2(0.0, 1.5), cap_r, alpha(Color32::BLACK, 110));
            p.circle_filled(center, cap_r, mix(pal.bg_top, pal.surface, 0.5));
            p.circle_stroke(
                center,
                cap_r,
                Stroke::new(1.5_f32, if hot { accent } else { pal.border }),
            );
            p.circle_filled(center, (cap_r * 0.72).max(3.0), pal.surface);
            p.circle_stroke(
                center,
                (cap_r * 0.72).max(3.0),
                Stroke::new(1.0_f32, alpha(Color32::WHITE, 28)),
            );
        }
        KnobStyle::Vintage => {
            p.circle_filled(center + vec2(0.0, 1.5), cap_r, alpha(Color32::BLACK, 120));
            p.circle_filled(center, cap_r, Color32::from_rgb(0x16, 0x16, 0x18));
            p.circle_stroke(center, cap_r, Stroke::new(1.6_f32, pal.muted));
            p.circle_filled(
                center,
                (cap_r * 0.65).max(3.0),
                mix(pal.surface, pal.accent_alt, 0.14),
            );
        }
        KnobStyle::Beveled => {
            p.circle_filled(center + vec2(0.0, 1.0), cap_r, alpha(Color32::BLACK, 90));
            p.circle_filled(center, cap_r, mix(pal.screen, pal.surface, 0.65));
            p.circle_stroke(
                center,
                cap_r,
                Stroke::new(1.2_f32, if hot { accent } else { pal.border }),
            );
            p.circle_filled(center, (cap_r - 2.5).max(3.0), pal.surface);
        }
        KnobStyle::Flat => {
            p.circle_filled(center, cap_r, pal.screen);
            p.circle_stroke(
                center,
                cap_r,
                Stroke::new(1.0_f32, if hot { accent } else { pal.border }),
            );
        }
    }

    // Indicator pointer line / dot.
    let dir = Vec2::angled(cur);
    p.line_segment(
        [center + dir * (cap_r * 0.25), center + dir * (cap_r * 0.88)],
        Stroke::new(2.2_f32, if hot { pal.text } else { accent }),
    );
}

fn paint_arc(p: &egui::Painter, center: Pos2, radius: f32, start: f32, end: f32, stroke: Stroke) {
    let steps = (((end - start).abs() / TAU) * 52.0).ceil().max(4.0) as usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            center + Vec2::angled(start + (end - start) * t) * radius
        })
        .collect();
    p.add(Shape::line(pts, stroke));
}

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
