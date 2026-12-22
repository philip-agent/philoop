//! The PACT bundle's mandatory OAC theme styles both its faceplate and
//! temporary Agent Views. A plugin without a faceplate uses the stock UI.
//! Dismissing the Agent View returns to the plugin's normal controls.
use super::*;
use crate::controls::{Knob, Light, GREEN, ORANGE};
use oac_spec::{LayoutKind, Manifest, ParamKind, ParamSpec, ViewNode, ViewSpec};
use oac_ui::{render_view_with_options, RenderOptions, ResolvedTheme, SurfaceAction, SurfaceState};
use philoop_engine::pact::{
    self,
    spec::{FaceplateSpec, PluginBundle},
};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

// Philoop track/mixer surface tones.
const BACK: Color32 = rgb(0x272d31);
const HEAD: Color32 = rgb(0x21272b);
const CARD: Color32 = rgb(0x2f3539);
const CARD_LINE: Color32 = rgb(0x454d52);
const PILL_BG: Color32 = rgb(0x23292d);
const PILL_ACTIVE: Color32 = rgb(0x3a4247);
const CAPTION: Color32 = rgb(0x99a3a9);
const INK: Color32 = rgb(0xdde3e6);
const LIT: Color32 = rgb(0x8dff7d);

fn rgba(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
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

/// Paint a full-bleed edge-to-edge plugin chassis backdrop from `theme`.
fn paint_plugin_backdrop(p: &Painter, rect: Rect, theme: &ResolvedTheme, is_agent_view: bool) {
    let top = theme.background_top.unwrap_or(theme.background);
    let bottom = theme.background;
    if top == bottom {
        p.rect_filled(rect, CornerRadius::ZERO, top);
    } else {
        let mut mesh = Mesh::default();
        push_quad(
            &mut mesh,
            (rect.left_top(), top),
            (rect.right_top(), top),
            (rect.right_bottom(), bottom),
            (rect.left_bottom(), bottom),
        );
        p.add(Shape::mesh(mesh));
    }
    if is_agent_view {
        let wash_h = rect.height().min(96.0);
        if wash_h > 2.0 {
            let wash_top = rgba(theme.accent, 22);
            let wash_bot = rgba(theme.accent, 0);
            let mut wash = Mesh::default();
            push_quad(
                &mut wash,
                (rect.left_top(), wash_top),
                (rect.right_top(), wash_top),
                (pos2(rect.right(), rect.top() + wash_h), wash_bot),
                (pos2(rect.left(), rect.top() + wash_h), wash_bot),
            );
            p.add(Shape::mesh(wash));
        }
    }
    p.line_segment(
        [
            pos2(rect.left(), rect.top() + 0.5),
            pos2(rect.right(), rect.top() + 0.5),
        ],
        Stroke::new(1.0_f32, rgba(Color32::WHITE, 18)),
    );
}

/// Whether an OAC View root already organizes its top-level controls into
/// `Group` card(s) or `Tabs`, or needs a sleek module bay container on the
/// full-bleed Agent View canvas.
fn view_has_card_structure(node: &ViewNode) -> bool {
    match node {
        ViewNode::Layout {
            kind: LayoutKind::Group | LayoutKind::Tabs,
            ..
        } => true,
        ViewNode::Layout { children, .. } if !children.is_empty() => children.iter().all(|c| {
            matches!(
                c,
                ViewNode::Layout {
                    kind: LayoutKind::Group | LayoutKind::Tabs,
                    ..
                }
            )
        }),
        _ => false,
    }
}

/// Look up the slot on its owning strip, independently of Mixer selection.
/// Bypassed slots still belong to the strip. Slot numbers in edits start at 1.
fn effect_slot<'a>(
    d: &'a Pages,
    effect: &str,
) -> Option<(&'a str, usize, &'a philoop::FxSlotView)> {
    std::iter::once(("backing", &d.view.master))
        .chain(d.view.tracks.iter().map(|t| (t.id.as_str(), &t.strip)))
        .find_map(|(track, strip)| {
            strip.slots.iter().enumerate().find_map(|(i, slot)| {
                slot.as_ref()
                    .filter(|fx| fx.id == effect)
                    .map(|fx| (track, i + 1, fx))
            })
        })
}

/// Which score collection a PACT surface belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target<'a> {
    Track(&'a str),
    Effect { id: &'a str, owner: Option<&'a str> },
}

impl<'a> Target<'a> {
    fn id(self) -> &'a str {
        match self {
            Target::Track(id) | Target::Effect { id, .. } => id,
        }
    }

    fn cmd_field(self) -> &'static str {
        match self {
            Target::Track(_) => "track",
            Target::Effect { .. } => "effect",
        }
    }

    fn spec(self, d: &'a Pages) -> &'a Value {
        match self {
            Target::Track(id) => &d.score["instruments"][id],
            Target::Effect { id, .. } => &d.score["effects"][id],
        }
    }
}

/// Cached manifest, mandatory modular OAC theme, and optional monolithic
/// faceplate parsed from a verified `.pact` bundle on disk.
struct CachedBundle {
    manifest: Manifest,
    theme: ResolvedTheme,
    ui: Option<FaceplateSpec>,
}

/// Per-session cache so UI frames never hit disk repeatedly or run Wasm.
#[derive(Default)]
pub(crate) struct State {
    bundles: HashMap<(PathBuf, String, String), CachedBundle>,
    /// Per-effect node search filter for raw `graph` (`edit_patch`) effects.
    graph_search: HashMap<String, String>,
    /// The gear belongs to one floating window, even if a track and FX share an ID.
    settings_open: HashSet<Win>,
}

impl State {
    pub(crate) fn forget_song(&mut self) {
        self.bundles.clear();
        self.graph_search.clear();
        self.settings_open.clear();
    }

    /// Load & cache a `.pact` bundle's manifest, modular OAC theme, and optional
    /// faceplate by song, relative path and admitted file pin.
    fn load(&mut self, root: &Path, rel: &str, pin: &str) -> Result<&CachedBundle, String> {
        let key = (root.to_path_buf(), rel.to_owned(), pin.to_owned());
        if !self.bundles.contains_key(&key) {
            let full = root.join(rel);
            let mut bundle: PluginBundle = pact::pinned_metadata(&full, pin)
                .map_err(|e| format!("Could not load {rel}: {e:#}"))?;
            if let Some(defaults) = bundle.default_state.as_ref() {
                for param in bundle.manifest.params.iter_mut().filter(|p| !p.readonly) {
                    if let Some(value) = defaults["params"][&param.key].as_f64() {
                        param.default = value.clamp(param.min, param.max);
                    }
                }
            }
            self.bundles.insert(
                key.clone(),
                CachedBundle {
                    manifest: bundle.manifest,
                    theme: ResolvedTheme::from_spec(bundle.theme),
                    ui: bundle.ui,
                },
            );
        }
        Ok(self.bundles.get(&key).unwrap())
    }

    pub(super) fn display_name(&mut self, root: &Path, rel: &str, pin: &str) -> Option<String> {
        self.load(root, rel, pin)
            .ok()
            .map(|b| b.manifest.name.clone())
    }
}

/// Read the active parameter map from a score node's `params` object, falling
/// back to manifest defaults for any missing key.
fn current_params(manifest: &Manifest, spec: &Value) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for p in &manifest.params {
        if p.readonly {
            out.insert(p.key.clone(), p.default);
            continue;
        }
        let mut val = spec["state"]["params"][&p.key]
            .as_f64()
            .unwrap_or(p.default);
        for (key, value) in spec["params"].as_object().into_iter().flatten() {
            if key == &p.key
                || (manifest.param_by_key(key).is_none() && key.parse::<u32>() == Ok(p.id))
            {
                if let Some(n) = value
                    .as_f64()
                    .or_else(|| value.as_bool().map(|v| if v { 1. } else { 0. }))
                {
                    val = n;
                }
            }
        }
        let val = val.clamp(p.min, p.max);
        out.insert(p.key.clone(), val);
    }
    out
}

/// Which controls to draw in a PACT instrument or effect window.
enum SurfaceMode {
    Monolithic(Box<FaceplateSpec>),
    Stock,
    AgentOac(Box<ViewSpec>),
}

fn resolve_mode(ui: Option<&FaceplateSpec>, spec: &Value) -> SurfaceMode {
    if let Some(obj @ Value::Object(_)) = spec.get("view") {
        if let Ok(v) = serde_json::from_value::<ViewSpec>(obj.clone()) {
            return SurfaceMode::AgentOac(Box::new(v));
        }
    }
    if let Some(fp) = ui {
        SurfaceMode::Monolithic(Box::new(fp.clone()))
    } else {
        SurfaceMode::Stock
    }
}

impl Studio {
    /// FL Studio Fruity Wrapper gear toggle placed immediately right of the
    /// window's `▸` menu arrow. Lit bright green when wrapper settings are open.
    fn wrapper_gear_tool(
        &mut self,
        bar: &mut TitleBar,
        probe_key: &str,
        open: bool,
        tip: &str,
    ) -> bool {
        let mut clicked = false;
        let mut hovered = false;
        let mut center = None;
        bar.custom(22., |ui, r| {
            let resp = ui
                .interact(
                    r,
                    ui.id().with(("wrapper-gear", probe_key)),
                    Sense::CLICK | Sense::DRAG,
                )
                .on_hover_text(tip);
            center = Some(r.center());
            hovered = resp.hovered();
            clicked = resp.clicked();
            let p = ui.painter();
            if open {
                p.block(r, 3, rgb(0x273a25));
                p.outline(r, 3, rgb(0x7be86b));
            } else if hovered {
                p.block(r, 3, LINE);
            }
            p.label(
                r.center(),
                Align2::CENTER_CENTER,
                ph::GEAR_SIX,
                15.,
                if open {
                    LIT
                } else if hovered {
                    WHITE
                } else {
                    rgb(0xd5d5db)
                },
            );
        });
        if let Some(pos) = center {
            self.pages.probe(probe_key, pos);
        }
        if hovered {
            self.hint(tip);
        }
        clicked
    }

    /// Compact FL wrapper action button (used for `"Save to Library…"` inside
    /// the expanded gear panel of PACT instrument and effect windows).
    fn wrapper_save_button(&mut self, ui: &mut Ui, rect: Rect, probe_key: &str, tip: &str) -> bool {
        let resp = target(ui, rect, ("wrapper-save", probe_key)).on_hover_text(tip);
        self.pages.probe(probe_key, rect.center());
        let p = ui.painter();
        let bg = if resp.hovered() {
            rgb(0x3a4349)
        } else {
            rgb(0x2b3237)
        };
        p.block(rect, 3, bg);
        p.outline(
            rect,
            3,
            if resp.hovered() {
                rgb(0x637079)
            } else {
                rgb(0x3f474d)
            },
        );
        p.label(
            rect.center(),
            Align2::CENTER_CENTER,
            "Save to Library…",
            11.,
            if resp.hovered() { WHITE } else { INK },
        );
        if resp.hovered() {
            self.hint(tip);
        }
        resp.clicked()
    }

    /// Common title-bar tools and Library action. The plugin fills the window
    /// unless the musician has expanded the settings for this particular window.
    pub(super) fn wrapper_header(
        &mut self,
        ui: &mut Ui,
        bar: &mut TitleBar,
        target: Target<'_>,
        name: &str,
    ) -> Option<Rect> {
        let id = target.id();
        let (window, kind, glyph, tip) = match target {
            Target::Track(_) => (
                Win::Instrument(id.into()),
                "instrument",
                ph::SLIDERS_HORIZONTAL,
                "Wrapper settings (Cut, Swing, Save to Library)",
            ),
            Target::Effect { .. } => (
                Win::Effect(id.into()),
                "effect",
                ph::WAVEFORM,
                "Wrapper settings (effect bypass, wet/dry mix, Save to Library)",
            ),
        };
        let was_open = self.fl.plugins.settings_open.contains(&window);
        let mut open = was_open;
        if self.wrapper_gear_tool(bar, &format!("{kind}-gear-{id}"), open, tip) {
            open = !open;
        }
        let mut save = false;
        bar.menu(|ui| {
            let button = ui.button("Save to Library…");
            self.pages
                .probe(&format!("{kind}-menu-save-{id}"), button.rect.center());
            if button.clicked() {
                save = true;
                ui.close_menu();
            }
            if ui.checkbox(&mut open, "Wrapper settings").changed() {
                ui.close_menu();
            }
        });
        if open != was_open {
            if open {
                self.fl.plugins.settings_open.insert(window);
            } else {
                self.fl.plugins.settings_open.remove(&window);
            }
        }
        let head = open.then(|| {
            let body = ui.max_rect();
            let height = if matches!(target, Target::Track(_)) {
                46.
            } else {
                44.
            };
            let head = Rect::from_min_size(body.min, vec2(body.width(), height));
            let p = ui.painter();
            p.block(head, 0, HEAD);
            // Give the mix and bypass controls room at the minimum window width.
            let mut left = head.left() + 8.;
            if head.width() >= 282. || matches!(target, Target::Track(_)) {
                let badge = Rect::from_min_size(pos2(left, head.center().y - 17.), vec2(34., 34.));
                p.block(badge, 3, rgb(0x2f363b));
                p.label(badge.center(), Align2::CENTER_CENTER, glyph, 20., LIT);
                left = badge.right() + 8.;
            }
            let save_r = Rect::from_min_size(pos2(left, head.center().y - 11.), vec2(104., 22.));
            save |= self.wrapper_save_button(
                ui,
                save_r,
                &format!("pact-save-{id}"),
                &format!("Save {name} to your Philoop Library"),
            );
            head
        });
        if save {
            let save_target = match target {
                Target::Track(_) => SavePluginTarget::Track(id.into()),
                Target::Effect { .. } => SavePluginTarget::Effect(id.into()),
            };
            self.open_save_plugin_prompt(save_target, name.to_owned());
        }
        head
    }

    /// Render a PACT instrument or effect surface flush edge-to-edge inside
    /// `canvas_rect`:
    /// - Monolithic faceplate: full-bleed plugin chassis gradient + bespoke layout
    /// - Agent OAC View: full-bleed plugin-themed canvas + integrated top bar + balanced module bay
    /// - Stock UI: Philoop's FL-styled Stock UI for headless plugins (no `bundle.ui`)
    pub(super) fn pact_surface(
        &mut self,
        ui: &mut Ui,
        s: &Song,
        d: &Pages,
        target: Target<'_>,
        canvas_rect: Rect,
    ) {
        let spec = target.spec(d);
        let Some(rel) = spec["files"]["bundle"].as_str() else {
            ui.painter().block(canvas_rect, 0, BACK);
            let mut inner = ui.new_child(
                UiBuilder::new()
                    .id_salt(("pact-missing", target.id()))
                    .max_rect(canvas_rect.shrink2(vec2(12., 10.))),
            );
            inner.label(RichText::new("Missing PACT bundle path.").color(CAPTION));
            return;
        };
        let Some(root) = s.workspace.parent() else {
            ui.painter().block(canvas_rect, 0, BACK);
            return;
        };

        let (manifest, plugin_theme, faceplate_opt) =
            match self
                .fl
                .plugins
                .load(root, rel, spec["bundle_pin"].as_str().unwrap_or_default())
            {
                Ok(b) => (b.manifest.clone(), b.theme.clone(), b.ui.clone()),
                Err(err) => {
                    ui.painter().block(canvas_rect, 0, BACK);
                    let mut inner = ui.new_child(
                        UiBuilder::new()
                            .id_salt(("pact-err", target.id()))
                            .max_rect(canvas_rect.shrink2(vec2(12., 10.))),
                    );
                    inner.label(RichText::new(err).color(ORANGE));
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
            Target::Track(id) => self.fl_level_track(id),
            Target::Effect { owner, .. } => owner.map_or([0.; 2], |id| self.fl_level_track(id)),
        };
        for t in &manifest.telemetry {
            if t.kind == oac_spec::TelemetryKind::Meter {
                telemetry.insert(t.key.clone(), levels.to_vec());
            }
        }

        let mut switch_cmd: Option<Value> = None;
        let prefix = format!("pact-{id}");
        let clip = canvas_rect.intersect(ui.clip_rect());

        let actions = match &mode {
            SurfaceMode::Monolithic(fp) => {
                paint_plugin_backdrop(
                    &ui.painter().with_clip_rect(clip),
                    canvas_rect,
                    &plugin_theme,
                    false,
                );
                let mut body_ui = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("pact-mono", id))
                        .max_rect(canvas_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                body_ui.set_clip_rect(clip);
                let mut recorded_probes: Vec<(String, Pos2)> = Vec::new();
                let acts = ScrollArea::both()
                    .id_salt(("pact-mono-scroll", id))
                    .auto_shrink([false, false])
                    .show(&mut body_ui, |ui| {
                        faceplate::render_faceplate(
                            ui,
                            fp,
                            &plugin_theme,
                            &manifest,
                            &params,
                            &telemetry,
                            &prefix,
                            |name, at| recorded_probes.push((name.to_owned(), at)),
                        )
                    })
                    .inner;
                for (name, at) in recorded_probes {
                    self.pages.probe(&name, at);
                }
                acts
            }
            SurfaceMode::AgentOac(av) => {
                let p = ui.painter().with_clip_rect(clip);
                paint_plugin_backdrop(&p, canvas_rect, &plugin_theme, true);

                // Flush integrated Agent View header strip at the top of the plugin canvas.
                const AGENT_BAR_H: f32 = 36.0;
                let bar_rect = Rect::from_min_size(
                    canvas_rect.min,
                    vec2(canvas_rect.width(), AGENT_BAR_H.min(canvas_rect.height())),
                );
                let bar_fill = oac_ui::theme::blend(plugin_theme.panel, plugin_theme.accent, 0.14);
                p.rect_filled(bar_rect, CornerRadius::ZERO, bar_fill);
                p.line_segment(
                    [bar_rect.left_bottom(), bar_rect.right_bottom()],
                    Stroke::new(1.0_f32, rgba(plugin_theme.accent, 95)),
                );
                let mut bar_ui = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("pact-agent-bar", id))
                        .max_rect(bar_rect.shrink2(vec2(14.0, 4.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                bar_ui.set_clip_rect(bar_rect.intersect(clip));
                bar_ui.spacing_mut().item_spacing.x = 8.0;

                // Glowing sparkle icon.
                let (spark_r, _) = bar_ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                if plugin_theme.glow {
                    bar_ui.painter().circle_filled(
                        spark_r.center(),
                        9.0,
                        rgba(plugin_theme.accent, 38),
                    );
                }
                bar_ui.painter().text(
                    spark_r.center(),
                    Align2::CENTER_CENTER,
                    ph::SPARKLE,
                    FontId::proportional(14.5),
                    plugin_theme.accent,
                );
                let lbl = bar_ui.label(
                    RichText::new(&av.title)
                        .strong()
                        .size(13.5)
                        .color(plugin_theme.text),
                );
                self.pages
                    .probe(&format!("pact-view-{id}-jit"), lbl.rect.center());
                Frame::NONE
                    .fill(rgba(plugin_theme.accent, 28))
                    .stroke(Stroke::new(1.0_f32, rgba(plugin_theme.accent, 105)))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(&mut bar_ui, |ui| {
                        ui.label(
                            RichText::new("AGENT VIEW")
                                .size(9.0)
                                .strong()
                                .color(plugin_theme.accent),
                        );
                    });

                bar_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let back_label = if has_faceplate { "Plugin UI" } else { "Back" };
                    let back = ui.add(
                        Button::new(
                            RichText::new(back_label)
                                .size(11.0)
                                .strong()
                                .color(plugin_theme.text),
                        )
                        .fill(plugin_theme.background)
                        .stroke(Stroke::new(1.0_f32, plugin_theme.border))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(vec2(72.0, 22.0)),
                    );
                    self.pages
                        .probe(&format!("pact-view-{id}-back"), back.rect.center());
                    if back.hovered() {
                        self.hint(if has_faceplate {
                            "Return to the full plugin faceplate"
                        } else {
                            "Return to all plugin controls"
                        });
                    }
                    if back.clicked() {
                        switch_cmd = Some(json!({
                            "op": "plugin_view",
                            field: id,
                            "clear": true
                        }));
                    }
                });

                // Centered, poised module bay below the integrated top bar.
                let body_rect = Rect::from_min_max(
                    pos2(canvas_rect.left(), bar_rect.bottom()),
                    canvas_rect.max,
                );
                let mut body_ui = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("pact-agent-body", id))
                        .max_rect(body_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                body_ui.set_clip_rect(body_rect.intersect(clip));

                let size_key = Id::new(("oac-agent-size", id, &av.id));
                let prev_size = ui.ctx().data(|m| m.get_temp::<Vec2>(size_key));
                let avail = body_rect.size();
                let pad_x = prev_size
                    .map(|sz| ((avail.x - sz.x) * 0.5).max(16.0))
                    .unwrap_or(16.0);
                let pad_y = prev_size
                    .map(|sz| ((avail.y - sz.y) * 0.36).clamp(16.0, 72.0))
                    .unwrap_or(18.0);

                let needs_bay = !view_has_card_structure(&av.root);
                let radius = plugin_theme
                    .spec
                    .default_control
                    .corner_radius
                    .round()
                    .clamp(4.0, 10.0) as u8;
                let state = SurfaceState {
                    manifest: &manifest,
                    params: &params,
                    telemetry: &telemetry,
                    probe_prefix: &prefix,
                };
                let mut recorded_probes: Vec<(String, Pos2)> = Vec::new();
                let mut measured = Vec2::ZERO;

                let acts = ScrollArea::both()
                    .id_salt(("pact-agent-scroll", id))
                    .auto_shrink([false, false])
                    .show(&mut body_ui, |ui| {
                        ui.add_space(pad_y);
                        let out = ui
                            .horizontal(|ui| {
                                ui.add_space(pad_x);
                                let mut probe_cb = |name: &str, at: Pos2| {
                                    recorded_probes.push((name.to_owned(), at));
                                };
                                let (acts, content_rect) = if needs_bay {
                                    let resp = Frame::NONE
                                        .fill(plugin_theme.panel)
                                        .stroke(Stroke::new(1.0_f32, plugin_theme.border))
                                        .corner_radius(CornerRadius::same(radius))
                                        .inner_margin(Margin {
                                            left: 20,
                                            right: 20,
                                            top: 16,
                                            bottom: 18,
                                        })
                                        .show(ui, |ui| {
                                            render_view_with_options(
                                                ui,
                                                av,
                                                &state,
                                                &plugin_theme,
                                                RenderOptions { framed: false },
                                                Some(&mut probe_cb),
                                            )
                                        });
                                    let r = resp.response.rect;
                                    let top_bar = Rect::from_min_max(
                                        pos2(r.left() + radius as f32, r.top() + 0.5),
                                        pos2(r.right() - radius as f32, r.top() + 2.5),
                                    );
                                    ui.painter().rect_filled(
                                        top_bar,
                                        CornerRadius::same(1),
                                        rgba(plugin_theme.accent, 215),
                                    );
                                    (resp.inner, r)
                                } else {
                                    let resp = ui.scope(|ui| {
                                        render_view_with_options(
                                            ui,
                                            av,
                                            &state,
                                            &plugin_theme,
                                            RenderOptions { framed: false },
                                            Some(&mut probe_cb),
                                        )
                                    });
                                    (resp.inner, resp.response.rect)
                                };
                                measured = content_rect.size();
                                ui.add_space(16.0);
                                acts
                            })
                            .inner;
                        ui.add_space(16.0);
                        out
                    })
                    .inner;

                if measured.x > 0.0 && prev_size.is_none_or(|prev| (prev - measured).length() > 1.0)
                {
                    ui.ctx().data_mut(|m| m.insert_temp(size_key, measured));
                    ui.ctx().request_repaint();
                }
                for (name, at) in recorded_probes {
                    self.pages.probe(&name, at);
                }
                acts
            }
            SurfaceMode::Stock => {
                ui.painter()
                    .with_clip_rect(clip)
                    .block(canvas_rect, 0, BACK);
                let mut body_ui = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("pact-stock", id))
                        .max_rect(canvas_rect.shrink2(vec2(12., 10.)))
                        .layout(Layout::top_down(Align::Min)),
                );
                body_ui.set_clip_rect(clip);
                ScrollArea::vertical()
                    .id_salt(("pact-stock-scroll", id))
                    .auto_shrink([false, false])
                    .show(&mut body_ui, |ui| {
                        self.render_stock_ui(ui, id, &manifest, &params)
                    })
                    .inner
            }
        };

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
    /// custom interface. Uses native Philoop `Knob`s and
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

    /// Floating Mixer FX plugin window (`Win::Effect(id)`): FL Studio-style
    /// flush wrapper for PACT effects (with title-bar gear toggle revealing
    /// bypass/mix/Save to Library), or native Gain/Lowpass/Graph controls.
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
        let slot_info = effect_slot(d, id);
        let owner = slot_info.map(|(track, _, _)| track);
        let title = owner.map_or_else(|| "Mixer".into(), |track| track_name(d, track));
        bar.title(format!("{id} ({title})"));

        let body = ui.max_rect();
        if spec["op"] == "pact" {
            let default_name = spec["files"]["bundle"]
                .as_str()
                .and_then(|rel| {
                    s.workspace.parent().and_then(|root| {
                        self.fl
                            .plugins
                            .display_name(root, rel, spec["bundle_pin"].as_str()?)
                    })
                })
                .unwrap_or_else(|| id.to_owned());
            let target = Target::Effect { id, owner };
            let canvas = if let Some(head) = self.wrapper_header(ui, bar, target, &default_name) {
                let p = ui.painter().clone();
                if let Some((track_key, slot_num, fx)) = slot_info {
                    let y = head.top() + 17.;
                    let right = head.right() - 12.;
                    let slot_r = Rect::from_min_size(pos2(right - 44., y - 9.), vec2(44., 18.));
                    let mix_r =
                        Rect::from_center_size(pos2(slot_r.left() - 24., y), vec2(22., 22.));
                    let light_r =
                        Rect::from_center_size(pos2(mix_r.center().x - 30., y), vec2(11., 11.));
                    p.block(slot_r, 3, rgb(0x1b2024));
                    p.outline(slot_r, 3, rgb(0x363e44));
                    p.label(
                        slot_r.center(),
                        Align2::CENTER_CENTER,
                        &format!("S{slot_num}"),
                        11.,
                        INK,
                    );
                    for (r, cap) in [(light_r, "ON"), (mix_r, "MIX"), (slot_r, "SLOT")] {
                        p.text(
                            pos2(r.center().x, head.top() + 36.),
                            Align2::CENTER_CENTER,
                            cap,
                            FontId::proportional(8.),
                            CAPTION,
                        );
                    }
                    let lit = Light::new(fx.enabled)
                        .probe(&format!("effect-light-{id}"))
                        .show(ui, Id::new(("effect-light", id)), light_r);
                    if lit.toggle {
                        self.fl_edit(json!({
                            "op": "route_effect",
                            "track": track_key,
                            "slot": slot_num,
                            "connected": !fx.enabled
                        }));
                    }
                    let title = format!("{id} mix");
                    let live = Knob::mix(&title, fx.mix)
                        .probe(&format!("effect-mix-{id}"))
                        .show(ui, Id::new(("effect-mix", id)), mix_r);
                    self.fl_control_menu(
                        ui,
                        &["playlist", "fx", id, "mix"],
                        &title,
                        &live,
                        1.0,
                        0.0,
                        1.0,
                        true,
                    );
                }

                p.line_segment(
                    [
                        pos2(body.left(), head.bottom()),
                        pos2(body.right(), head.bottom()),
                    ],
                    Stroke::new(1.0_f32, rgb(0x13171a)),
                );
                Rect::from_min_max(pos2(body.left(), head.bottom() + 1.0), body.max)
            } else {
                body
            };
            self.pact_surface(ui, s, d, target, canvas);
            return;
        }

        ui.painter().block(body, 0, BACK);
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
                    if let Some(value) = instrument::released(&response, value) {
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

#[test]
fn pact_display_uses_saved_then_song_then_explicit_values() {
    let src = r#"plugin "Gain" {id:"org.test.gain",kind:effect}
param gain: pct = 1.0 (0.0..1.0)
fn process(l:f32,r:f32)->(f32,f32){(l*gain,r*gain)}"#;
    let mut bundle = pact::lang::compile(src).unwrap().bundle;
    bundle.default_state = Some(json!({"params":{"gain":0.25}}));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("gain.pact"),
        serde_json::to_vec(&bundle).unwrap(),
    )
    .unwrap();
    let mut cache = State::default();
    let pin = pact::spec::bundle::sha256_hex(&serde_json::to_vec(&bundle).unwrap());
    assert!(cache.load(dir.path(), "gain.pact", "wrong").is_err());
    let manifest = &cache.load(dir.path(), "gain.pact", &pin).unwrap().manifest;
    assert_eq!(current_params(manifest, &json!({}))["gain"], 0.25);
    assert_eq!(
        current_params(manifest, &json!({"state":{"params":{"gain":0.5}}}))["gain"],
        0.5
    );
    assert_eq!(
        current_params(
            manifest,
            &json!({"state":{"params":{"gain":0.5}},"params":{"gain":0.75}})
        )["gain"],
        0.75
    );
}
