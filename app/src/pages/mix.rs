use super::*;
use std::collections::BTreeMap;

pub(super) struct Curve<'a> {
    effect: &'a str,
    name: &'a str,
    node: &'a Value,
}
impl Curve<'_> {
    fn limits(&self) -> (f64, f64) {
        match self.name {
            "Brightness" => (40., 20_000.),
            _ => {
                let base = self.node["value"].as_f64().unwrap_or_default();
                (base.min(0.), base.max(1.) * 2.)
            }
        }
    }
    fn path(&self, key: &str) -> Value {
        json!(["effects", self.effect, "graph", "nodes", self.name, key])
    }
}

pub(super) fn curves(d: &Pages) -> Vec<Curve<'_>> {
    let mut rows = vec![];
    for (effect, spec) in d.score["effects"].as_object().into_iter().flatten() {
        if d.playlist
            .renders
            .values()
            .any(|r| r.effects.contains(effect))
        {
            continue;
        }
        for (name, node) in spec["graph"]["nodes"].as_object().into_iter().flatten() {
            if node["op"] == "control" {
                rows.push(Curve { effect, name, node });
            }
        }
    }
    rows
}

fn names(row: &Value, kind: &str) -> Vec<String> {
    row[kind]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

fn selected_track(app: &mut Studio, ui: &mut Ui, s: &Song) {
    ui.horizontal_wrapped(|ui| {
        for (i, t) in s.tracks.iter().enumerate() {
            let response = ui.selectable_label(app.track == i, &t.name);
            app.pages.probe(&t.name, response.rect.center());
            if response.clicked() {
                app.choose_track(i);
                app.pages.effect.clear();
            }
        }
    });
}

fn node_block(p: &Painter, r: Rect, name: &str, description: &str, tint: Color32) {
    p.block(r, 7, blend(PANEL, tint, 0.09));
    p.outline(r, 7, blend(LINE, tint, 0.56));
    let ink = p.with_clip_rect(r.shrink(4.).intersect(p.clip_rect()));
    ink.bold(
        r.min + vec2(10., 18.),
        Align2::LEFT_CENTER,
        name,
        15.,
        WHITE,
    );
    ink.label(
        r.min + vec2(10., 40.),
        Align2::LEFT_CENTER,
        description,
        12.,
        tint,
    );
}

impl Studio {
    pub(crate) fn review_patch(&mut self, leaving: bool) {
        self.pages.review_before_leaving = leaving;
        self.cancel_inspection();
        self.pages.page = Page::Source;
        self.pages.effect.clone_from(&self.pages.source_id);
        if let Some(index) = self.song.as_ref().and_then(|s| {
            let d = s.pages.as_ref()?;
            s.tracks.iter().position(|t| {
                names(&d.score["tracks"][&t.id], "effects").contains(&self.pages.source_id)
            })
        }) {
            self.choose_track(index);
        }
    }

    fn inspect_button(&mut self, ui: &mut Ui, song: &Song, title: &str) {
        let queued = self.pages.inspecting();
        let can_read = !self.pending() && !self.reloading && !self.pages.needs_refresh;
        let inspect = ui
            .add_enabled(
                queued || self.pages.saves.active() || can_read,
                Button::new(title).selected(queued),
            )
            .on_hover_text(if queued {
                "Waiting for the saved sound. Click again to cancel."
            } else if self.pages.saves.active() {
                "Open this sound after the pending edits are saved."
            } else {
                "Inspect the saved instrument and effects."
            });
        self.pages.probe("inspect-sound", inspect.rect.center());
        if inspect.clicked() {
            if queued {
                self.cancel_inspection();
            } else {
                self.inspect_sound(song);
            }
        }
    }

    pub(super) fn curve_lane(&mut self, ui: &mut Ui, s: &Song, c: &Curve<'_>, r: Rect) {
        let p = ui.painter();
        let (lo, hi) = c.limits();
        // Share the Playlist's horizontal scale, including the empty bars.
        let extent = self.pages.extent.max(1);
        let px = |f: u64| r.left() + (f as f64 / extent as f64) as f32 * r.width();
        let py = |v: f64| r.bottom() - r.height() * ((v - lo) / (hi - lo)).clamp(0., 1.) as f32;
        let tint = COLORS[1];
        p.block(r, 4, rgb(0x272331));
        let left = pos2(r.left() - 72., r.top() + 17.);
        let label =
            p.with_clip_rect(rect(left.x, r.top(), 71., r.height()).intersect(ui.clip_rect()));
        label.bold(left, Align2::LEFT_CENTER, c.name, 12., tint);
        label.label(
            left + vec2(0., 21.),
            Align2::LEFT_CENTER,
            c.effect,
            11.,
            QUIET,
        );
        let checking = self.pages.saves.applying() == Some(c.effect);
        let response = ui.interact(
            r,
            self.pages.drag_id(ui, s, ("curve", c.effect, c.name)),
            if checking {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        self.pages
            .probe(c.name, r.intersect(ui.clip_rect()).center());
        let mut points = c.node["events"].as_array().cloned().unwrap_or_default();
        let mut next_start = 0;
        let mut continuous = true;
        let mut prior = pos2(r.left(), py(c.node["value"].as_f64().unwrap_or(0.)));
        for e in &points {
            let at = e["frame"].as_u64().unwrap_or_default();
            let ramp = e["ramp"].as_u64().unwrap_or_default();
            next_start = if at == next_start && ramp > 0 && at.saturating_add(ramp) <= s.frames {
                at + ramp
            } else {
                continuous = false;
                0
            };
            let next = pos2(
                px(at.saturating_add(ramp.saturating_sub(1)).min(s.frames)),
                py(e["value"].as_f64().unwrap_or(0.)),
            );
            let corner = pos2(px(at), prior.y);
            p.rule(prior, corner, tint);
            p.line_segment([corner, next], Stroke::new(2_f32, tint));
            p.circle_filled(next, 4., tint);
            prior = next;
        }
        p.rule(prior, pos2(r.right(), prior.y), tint);
        if checking {
            p.label(
                r.right_top() + vec2(-8., 11.),
                Align2::RIGHT_CENTER,
                "Checking patch…",
                12.,
                WHITE,
            );
            return;
        }
        if !continuous {
            p.label(
                r.right_top() + vec2(-8., 11.),
                Align2::RIGHT_CENTER,
                "Custom event timing · edit in Source to preserve holds and jumps",
                12.,
                WHITE,
            );
            return;
        }
        if let Some(cursor) = response.hover_pos() {
            let frame = (((cursor.x - r.left()) / r.width()) as f64 * extent as f64) as u64;
            let frame = frame.min(extent - 1);
            let value =
                lo + (hi - lo) * ((r.bottom() - cursor.y) / r.height()).clamp(0., 1.) as f64;
            p.circle_stroke(cursor, 4., Stroke::new(1_f32, WHITE));
            p.label(
                r.right_top() + vec2(-8., 11.),
                Align2::RIGHT_CENTER,
                &format!("{value:.2}  ·  click to add, right-click to remove"),
                12.,
                WHITE,
            );
            if response.clicked() || response.secondary_clicked() {
                // Store the target frame of each point, then rebuild consecutive
                // sample ramps. A ramp of N reaches the point on its Nth sample.
                let mut knots: BTreeMap<u64, f64> = points
                    .iter()
                    .map(|e| {
                        (
                            e["frame"]
                                .as_u64()
                                .unwrap_or(0)
                                .saturating_add(e["ramp"].as_u64().unwrap_or(0).saturating_sub(1)),
                            e["value"].as_f64().unwrap_or_default(),
                        )
                    })
                    .collect();
                if response.clicked() {
                    knots.insert(frame, value);
                } else if let Some(&key) = knots.keys().min_by_key(|k| k.abs_diff(frame)) {
                    knots.remove(&key);
                }
                points.clear();
                let mut first = 0;
                for (at, value) in knots {
                    points.push(json!({"frame":first,"value":value,"ramp":at-first+1}));
                    first = at + 1;
                }
                self.arrange(vec![json!({"path":c.path("events"),"value":points})]);
            }
        }
    }

    pub(super) fn control_page(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        ScrollArea::vertical().id_salt("mixer").show(ui, |ui| {
            ui.label(muted("MIXER"));
            for (i, t) in s.tracks.iter().enumerate() {
                ui.push_id(&t.id, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let choice=ui.add_sized([125., 32.], Button::new(&t.name).selected(self.track == i).truncate());
                        self.pages.probe(&t.name,choice.rect.center());
                        if choice.clicked() {
                            self.choose_track(i);
                        }
                        let mut gain = t.gain;
                        let mut pan = t.pan;
                        let g = ui.add(Slider::new(&mut gain, 0.0..=1.5).clamping(SliderClamping::Edits).show_value(false));
                        ui.add_sized([76.,20.],Label::new(RichText::new(db(gain)).monospace()));
                        let b = ui.add(Slider::new(&mut pan, -1.0..=1.).clamping(SliderClamping::Edits).text("Pan"));
                        let mut mute = t.mute;
                        let mut solo = t.solo;
                        let m = ui.toggle_value(&mut mute, "M");
                        #[cfg(test)] {
                           self.pages.probe(&format!("gain-{}",t.id),g.rect.center());
                           self.pages.probe(&format!("mute-{}",t.id),m.rect.center());
                        }
                        let so = ui.toggle_value(&mut solo, "S");
                        for (response, k, value) in [(g, "gain", json!(gain)), (b, "pan", json!(pan)), (m, "mute", json!(mute)), (so, "solo", json!(solo))] {
                            let valid=self.pages.pressed==Some(self.pages.gesture_epoch);
                            if valid && response.dragged() && !self.reloading && !self.pages.needs_refresh {
                                self.preview(json!({"op":"ride","phase":"hold","edits":[{"path":["tracks",t.id,k],"value":value}]}));
                            }
                            if let Some(value) = released(&response, value, self.pages.gesture_epoch) {
                                let pending=self.pages.saves.count();
                                let edit=json!({"path":["tracks",t.id,k],"value":value});
                                self.arrange(vec![edit.clone()]);
                                if self.pages.saves.count()>pending {
                                    if matches!(k,"gain"|"pan"){
                                        self.pages.saves.riding=true;
                                        self.native(json!({"op":"ride","phase":"release","edits":[edit]}));
                                    }
                                    self.gesture=None;
                                } else { self.cancel_preview(); }
                            } else if response.drag_stopped() {
                                self.cancel_preview();
                            }
                        }
                    });
                });
            }
            ui.separator();
            let row = &s.tracks[self.track];
            ui.heading(&row.name);
            for id in &row.instruments {
                ui.push_id(id,|ui|self.instrument_panel(ui,d,id));
            }
            let frozen = d.playlist.renders.contains_key(&row.id);
            if frozen {
                ui.label("Hearing a rendered clip. Restore the live signal to change the original.");
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(if frozen { "Restore live" } else { "Render track" }).clicked() {
                    self.page_write(json!({"op":if frozen {"restore_track"}else{"render_track"},"track":row.id,"lane":self.track+2}));
                }
                if ui.button("Signal flow").clicked() {
                    self.pages.page = Page::Graph;
                }
                self.inspect_button(ui, s, "Instrument and effect controls…");
            });
            for c in curves(d) {
                if !names(&d.score["tracks"][&row.id], "effects").iter().any(|k| k == c.effect) {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    let (lo, hi) = c.limits();
                    let mut value = c.node["value"].as_f64().unwrap_or_default();
                    ui.spacing_mut().interact_size.x = 76.;
                    let edit = ui.add_enabled(self.pages.saves.applying() != Some(c.effect), Slider::new(&mut value, lo..=hi).clamping(SliderClamping::Edits).text(c.name))
                        .on_disabled_hover_text("Checking this patch. Its controls will update when the check finishes.");
                    self.pages.probe("control", edit.rect.left_center() + vec2(12., 0.));
                    if let Some(value) = released(&edit, value, self.pages.gesture_epoch) {
                        self.arrange(vec![json!({"path":c.path("value"),"value":value})]);
                    }
                    let automate = ui.button("Automate");
                    self.pages.probe("automate", automate.rect.center());
                    if automate.clicked() {
                        self.pages.curve_only = true;
                        self.pages.page = Page::Playlist;
                    }
                    if ui.button("Trace").clicked() {
                        self.pages.effect = c.effect.into();
                        self.pages.page = Page::Graph;
                    }
                });
            }
        });
    }

    pub(super) fn graph_page(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        selected_track(self, ui, s);
        let track = &s.tracks[self.track];
        let row = &d.score["tracks"][&track.id];
        let effects = names(row, "effects");
        let mut sources = names(row, "instruments");
        sources.extend(
            d.playlist
                .samplers
                .iter()
                .filter(|(_, sampler)| {
                    sampler.track == track.id && !d.playlist.renders.contains_key(&track.id)
                })
                .map(|(k, _)| k.clone()),
        );
        sources.extend(track.clips.iter().map(|c| c.name.clone()));
        ui.horizontal_wrapped(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.pages.search)
                    .hint_text("Find a node…")
                    .desired_width(144.),
            );
            if ui.button("Open source").clicked() {
                self.pages.page = Page::Source;
            }
            if ui.button("Sound controls").clicked() {
                self.pages.page = Page::Controls;
            }
        });
        ScrollArea::both().id_salt("signal_chain").show(ui, |ui| {
            let panel=sources.iter().find_map(|id|d.playlist.panels.get(id));
            CollapsingHeader::new(panel.map_or(track.name.as_str(),|p|&p.name)).id_salt(("rack",&track.id)).default_open(panel.is_none()).show(ui,|ui|{
            let count = 3 + effects.len();
            let height = sources.len().max(1) as f32 * 68. + 16.;
            let (r, _) = ui.allocate_exact_size(vec2((count as f32 * 168.).max(ui.available_width()), height), Sense::hover());
            let p = ui.painter().clone();
            let block = |col: usize, y: f32| rect(r.left() + col as f32 * 168. + 2., y - 28., 141., 56.);
            let middle = r.center().y;
            let link = |a: Rect, b: Rect| {
                p.line_segment([a.right_center(), b.left_center()], Stroke::new(1.6_f32, COLORS[2]));
                p.circle_filled(a.right_center(), 3., WHITE);
                p.circle_filled(b.left_center(), 3., COLORS[2]);
            };
            for (i, name) in sources.iter().enumerate() {
                let r = block(0, r.top() + 39. + 68. * i as f32);
                let op = d.score["instruments"][name]["op"].as_str().unwrap_or(if d.playlist.samplers.contains_key(name) { "Sampler" } else { "Audio clip" });
                node_block(&p, r, name, op, COLORS[0]);
                link(r, block(1, middle));
                if target(ui, r, ("source", i)).clicked() {
                    self.pages.page = Page::Source;
                }
            }
            for (i, key) in effects.iter().enumerate() {
                let r = block(i + 1, middle);
                node_block(&p, r, key, d.score["effects"][key]["op"].as_str().unwrap_or("Insert"), COLORS[1]);
                if target(ui, r, ("effect", key)).clicked() {
                    self.pages.effect = key.clone();
                }
                link(r, block(i + 2, middle));
            }
            let fader = block(count - 2, middle);
            node_block(&p, fader, &track.name, &db(track.gain), COLORS[2]);
            link(fader, block(count - 1, middle));
            node_block(&p, block(count - 1, middle), "Master", "Stereo out", WHITE);
            if target(ui, fader, "fader").clicked() {
                self.pages.page = Page::Controls;
            }
            let locked = d.playlist.renders.contains_key(&track.id);
            ui.add_enabled_ui(!locked, |ui| {
                ui.label(muted("INSERT ORDER   ·   left to right"));
                for (i, id) in effects.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(self.pages.effect == *id, id).clicked() {
                            self.pages.effect = id.clone();
                        }
                        let mut order = effects.clone();
                        if ui.add_enabled(i > 0, Button::new("Earlier")).clicked() {
                            order.swap(i, i - 1);
                        }
                        if ui.add_enabled(i + 1 < order.len(), Button::new("Later")).clicked() {
                            order.swap(i, i + 1);
                        }
                        let bypass = ui.button("Bypass");
                        #[cfg(test)] self.pages.probe(&format!("bypass-{id}"),bypass.rect.center());
                        if bypass.clicked() {
                            match d.playlist.route_effect(&track.id,&effects,id,false){
                                Ok(edits)=>self.arrange(edits),Err(e)=>self.status=e.to_string()
                            }
                        } else if order != effects {
                            self.arrange(vec![json!({"path":["tracks",track.id,"effects"],"value":order})]);
                        }
                    });
                }
                for id in d.score["effects"].as_object().into_iter().flat_map(|m| m.keys()) {
                    let assigned = d.score["tracks"].as_object().into_iter().flat_map(|m| m.values()).any(|t| names(t, "effects").contains(id)) || d.playlist.renders.values().any(|r| r.effects.contains(id));
                    if assigned { continue; }
                    let connect = ui.button(format!("Connect {id}"));
                    #[cfg(test)] self.pages.probe(&format!("connect-{id}"),connect.rect.center());
                    if connect.clicked() {
                        match d.playlist.route_effect(&track.id,&effects,id,true){
                            Ok(edits)=>self.arrange(edits),Err(e)=>self.status=e.to_string()
                        }
                    }
                }
                let add = ui.button("+ Gain stage");
                self.pages.probe("add-gain", add.rect.center());
                if add.clicked() {
                    let id = format!("gain-{}", &fresh_id()[..8]);
                    let mut order = effects.clone();
                    order.push(id.clone());
                    let mut patch = json!({"op":"patch","graph":{"nodes":{"a":{"op":"input","channel":0},"Gain":{"op":"control","value":1.0},"l":{"op":"mul","a":"a","b":"Gain"}},"outputs":["l"]}});
                    if !track.mono_insert {
                        let graph = &mut patch["graph"];
                        graph["nodes"]["b"] = json!({"op":"input","channel":1});
                        graph["nodes"]["r"] = json!({"op":"mul","a":"b","b":"Gain"});
                        graph["outputs"] = json!(["l","r"]);
                    }
                    self.arrange(vec![json!({"path":["effects",id],"value":patch}), json!({"path":["tracks",track.id,"effects"],"value":order})]);
                    self.pages.effect = id;
                }
            });
            if locked {
                ui.label("Restore live playback in Controls to edit the original chain.");
            }
            for id in &effects {
                if let Some(nodes) = d.score["effects"][id]["graph"]["nodes"].as_object() {
                    CollapsingHeader::new(format!("{}  /  {id}", track.name)).default_open(true).show(ui, |ui| {
                        if self.pages.saves.applying() == Some(id) {
                            ui.disable();
                        }
                        self.patch_group(ui,d,id,nodes,"");
                    });
                }
            }
            });
        });
    }

    fn patch_group(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        id: &str,
        nodes: &serde_json::Map<String, Value>,
        prefix: &str,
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
                .contains(&self.pages.search.to_lowercase())
            {
                continue;
            }
            ui.horizontal_wrapped(|ui|{
                if ui.selectable_label(false,format!("{rest} · {}",node["op"].as_str().unwrap_or(""))).clicked(){
                    self.pages.effect=id.into();
                    self.pages.page=Page::Source;
                }
                if node["op"]=="control" {
                    let mut value=node["value"].as_f64().unwrap_or_default();
                    let response=ui.add(DragValue::new(&mut value).speed(0.01));
                    if let Some(value)=released(&response,value,self.pages.gesture_epoch){
                        self.arrange(vec![json!({"path":["effects",id,"graph","nodes",key,"value"],"value":value})]);
                    }
                }
                if matches!(node["op"].as_str(),Some("tanh"|"sin"|"abs")){
                    for op in ["tanh","sin","abs"]{
                        if ui.selectable_label(node["op"]==op,op).clicked() && node["op"]!=op{
                            let mut graph=d.score["effects"][id]["graph"].clone();
                            graph["nodes"][key]["op"]=json!(op);
                            self.page_write(json!({"op":"edit_patch","id":id,"graph":graph}));
                        }
                    }
                }
                                for (pin, value) in node.as_object().into_iter().flatten() {
                                    let Some(input) = value.as_str().filter(|v| pin != "op" && nodes.contains_key(*v)) else {
                                        continue;
                                    };
                                    ui.label(muted(format!("{pin} ←")));
                                    ComboBox::from_id_salt((id, key, pin)).selected_text(input).show_ui(ui, |ui| {
                                        for option in nodes.keys().filter(|n| *n != key) {
                                            if ui.selectable_label(option == input, option).clicked() && option != input {
                                                let mut graph = d.score["effects"][id]["graph"].clone();
                                                graph["nodes"][key][pin] = json!(option);
                                                self.page_write(json!({"op":"edit_patch","id":id,"graph":graph}));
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
                .show(ui, |ui| self.patch_group(ui, d, id, nodes, &path));
        }
    }

    fn instrument_panel(&mut self, ui: &mut Ui, d: &Pages, id: &str) {
        let spec = &d.score["instruments"][id];
        let panel = d.playlist.panels.get(id);
        let params = &philoop_music::playlist::instrument_controls(spec);
        if params.is_empty() {
            return;
        }
        let mut settings = panel
            .cloned()
            .unwrap_or_else(|| philoop_music::playlist::Panel {
                name: id.into(),
                pins: Default::default(),
            });
        ui.strong(&settings.name);
        let mut row = |ui: &mut Ui, key: &str, value: &Value| {
            ui.horizontal_wrapped(|ui| {
                let mut pinned = settings.pins.contains(key);
                let pin = ui.checkbox(&mut pinned, "Pin");
                self.pages.probe(&format!("pin-{key}"), pin.rect.center());
                #[cfg(test)]
                self.pages
                    .probe(&format!("pin-{id}-{key}"), pin.rect.center());
                if pin.changed() {
                    if pinned {
                        settings.pins.insert(key.into());
                    } else {
                        settings.pins.remove(key);
                    }
                    self.arrange(vec![
                        json!({"path":["playlist","panels",id],"value":settings}),
                    ]);
                }
                ui.label(key);
                let integral = key == "seed" || spec["op"] == "native";
                let next = if let Some(mut number) = value.as_u64().filter(|_| integral) {
                    let response = ui.add(DragValue::new(&mut number));
                    released(&response, number, self.pages.gesture_epoch).map(Value::from)
                } else if let Some(mut number) = value.as_f64() {
                    let mut control = DragValue::new(&mut number).speed(0.005);
                    if let Some(c) = spec["spec"]["controls"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|c| c["name"] == key)
                    {
                        if let (Some(min), Some(max)) = (c["min"].as_f64(), c["max"].as_f64()) {
                            control = control.range(min..=max);
                        }
                    }
                    let response = ui.add(control);
                    self.pages
                        .probe(&format!("param-{key}"), response.rect.center());
                    #[cfg(test)]
                    self.pages
                        .probe(&format!("param-{id}-{key}"), response.rect.center());
                    released(&response, number, self.pages.gesture_epoch).map(Value::from)
                } else if key == "wave" && spec["op"] == "stock" {
                    let mut next = None;
                    for wave in ["sine", "triangle", "saw", "square", "noise"] {
                        if ui.selectable_label(value == wave, wave).clicked() {
                            next = Some(json!(wave))
                        }
                    }
                    next
                } else {
                    ui.monospace(value.to_string());
                    None
                };
                if let Some(new) = next.filter(|n| n != value) {
                    let edit = if spec["params"].is_object() {
                        json!({"path":["instruments",id,"params",key],"value":new})
                    } else {
                        json!({"path":["instruments",id,"params"],"value":{(key):new}})
                    };
                    self.arrange(vec![edit]);
                }
            });
        };
        for (key, v) in params {
            if panel.is_some_and(|p| p.pins.contains(key)) {
                row(ui, key, v);
            }
        }
        let more = ui.collapsing("More parameters", |ui| {
            for (key, v) in params {
                if panel.is_none_or(|p| !p.pins.contains(key)) {
                    row(ui, key, v);
                }
            }
        });
        self.pages
            .probe("more-parameters", more.header_response.rect.center());
        #[cfg(test)]
        self.pages
            .probe(&format!("more-{id}"), more.header_response.rect.center());
    }

    pub(super) fn source_page(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        selected_track(self, ui, s);
        let track = &s.tracks[self.track];
        let row = &d.score["tracks"][&track.id];
        for id in &track.instruments {
            if d.score["instruments"][id]["op"] == "stock" {
                ui.collapsing(format!("Stock oscillator source · {id}"), |ui| {
                    ScrollArea::both().max_height(210.).show(ui, |ui| {
                        ui.monospace(include_str!("../../../music/src/stock.rs"));
                    });
                });
            }
        }
        if let Some(recipe) = d.playlist.recipes.get(&track.id) {
            let header=ui.collapsing("Rendered graph and inputs", |ui| {
                ui.label(format!("Renderer SHA-256  {}",recipe.renderer));
                ui.label(format!("Graph SHA-256  {}",recipe.digest));
                for (name, hash) in &recipe.inputs {
                    ui.label(format!("{name}  {hash}"));
                }
                let key=(s.workspace.clone(),track.id.clone(),recipe.digest.clone());
                let original=serde_json::to_string_pretty(&recipe.project).unwrap();
                let prior=self.pages.recipes.get(&key).cloned();
                if prior.is_some(){ ui.label("Draft in this take. The original print is unchanged."); }
                let mut text=prior.clone().unwrap_or_else(||original.clone());
                let changed=eframe::egui::ScrollArea::vertical().max_height(240.).show(ui,|ui|{
                    let area=ui.add(eframe::egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY));
                    self.pages.probe("recipe-text", area.rect.min + vec2(6.,8.));
                    area.changed()
                }).inner;
                let restore=ui.button("Restore saved graph").clicked();
                if restore{ text.clone_from(&original); }
                if changed||restore{
                    let draft=(text!=original).then(||text.clone());
                    if let Some(v)=&draft{self.pages.recipes.insert(key,v.clone());}else{self.pages.recipes.remove(&key);}
                    if let Err(e)=self.bridge.send(json!({"op":"save_graph_draft","token":s.token,"take":track.id,"digest":recipe.digest,"prior":prior,"draft":draft})){
                        self.pages.error=e.to_string();
                    }
                }
                let render=ui.add_enabled(!self.pages.saves.active() && !self.reloading && !self.pages.needs_refresh, Button::new("Render a new track")).on_hover_text("Keep the original and print this graph with the bundled renderer. Solo each track to compare.");
                self.pages.probe("recipe-print",render.rect.center());
                if render.clicked(){
                    match serde_json::from_str::<Value>(&text).map_err(anyhow::Error::from).and_then(|project|Ok((philoop::graph_digest(&project)?,project))) {
                        Ok((checked,project))=>self.page_write(json!({"op":"print_graph","project":project,"start":track.clips.first().map_or(0,|c|c.start),"lane":self.track+1,"checked":checked})),
                        Err(error)=>self.pages.error=error.to_string(),
                    }
                }
            });
            self.pages
                .probe("recipe-header", header.header_response.rect.center());
        }
        let ids = names(row, "effects");
        ui.horizontal_wrapped(|ui| {
            self.inspect_button(ui, s, "Instrument and effect source…");
            for id in &ids {
                if d.score["effects"][id]["graph"].is_object()
                    && ui.selectable_label(self.pages.effect == *id, id).clicked()
                {
                    self.pages.effect = id.clone();
                }
            }
        });
        let current = ids
            .iter()
            .find(|id| **id == self.pages.effect && d.score["effects"][*id]["graph"].is_object())
            .or_else(|| {
                ids.iter()
                    .find(|id| d.score["effects"][*id]["graph"].is_object())
            });
        let dirty = self.pages.source != self.pages.source_saved;
        if !self.pages.patch_draft() && self.pages.saves.applying().is_none() {
            self.pages.review_before_leaving = false;
            let Some(key) = current else {
                ui.label(muted("Use the source editor above for compiled instruments and effects. Add a gain stage in Graph to edit its signal code here."));
                return;
            };
            if !self.reloading
                && !self.pages.needs_refresh
                && (self.pages.source_id != *key
                    || self.pages.source_base != s.token
                    || self.pages.saves.active())
            {
                self.pages.source_pending = self.pages.saves.active();
                if self.pages.source_id != *key
                    || serde_json::from_str::<Value>(&self.pages.source_saved)
                        .ok()
                        .as_ref()
                        != Some(&d.score["effects"][key]["graph"])
                {
                    self.pages.source_id = key.clone();
                    self.pages.source =
                        serde_json::to_string_pretty(&d.score["effects"][key]["graph"]).unwrap();
                    self.pages.source_saved = self.pages.source.clone();
                    self.pages.error.clear();
                }
                self.pages.source_base = s.token.clone();
            }
        }
        let id = self.pages.source_id.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Patch  /  {id}")).strong());
            let apply = ui.add_enabled(
                    dirty && !self.pages.saves.active() && !self.reloading && !self.pages.needs_refresh && self.pages.source_base == s.token,
                    Button::new("Apply patch"),
                );
            self.pages.probe("apply", apply.rect.center());
            if apply.clicked() {
                self.pages.review_before_leaving = false;
                self.pages.error.clear();
                match serde_json::from_str::<Value>(&self.pages.source) {
                    Ok(graph) => {
                        self.page_write(json!({"op":"edit_patch","id":id,"graph":graph,"submitted":self.pages.source}));
                    }
                    Err(error) => self.pages.error = format!("Invalid patch. {error}"),
                }
            }
            let reload = ui.add_enabled(!self.pages.saves.active(),Button::new("Reload saved"))
                .on_hover_text("Discard this draft and reload the saved patch.");
            self.pages.probe("reload-patch", reload.rect.center());
            if reload.clicked() {
                self.pages.review_before_leaving = false;
                self.pages.error.clear();
                self.pages.source = self.pages.source_saved.clone();
                self.pages.source_base.clear();
            }
        });
        let message = if dirty && !self.pages.saves.active() && self.pages.source_base != s.token {
            format!(
                "Song changed. Copy your draft before reloading. {}",
                self.pages.error
            )
        } else if self.pages.review_before_leaving {
            format!(
                "Apply the patch or choose Reload saved to discard it before leaving. {}",
                self.pages.error
            )
        } else if self.pages.saves.applying().is_some() && self.pages.saves.slow() {
            "Checking patch… You can keep editing.".into()
        } else {
            self.pages.error.clone()
        };
        ui.add(Label::new(RichText::new(&message).color(ACCENT)).truncate())
            .on_hover_text(message);
        ScrollArea::both().id_salt("signal_source").show(ui, |ui| {
            let _text = ui.add(
                TextEdit::multiline(&mut self.pages.source)
                    .id_salt("patch-text")
                    .font(TextStyle::Monospace)
                    .code_editor()
                    .desired_width(ui.available_width())
                    .desired_rows(19),
            );
            #[cfg(test)]
            {
                self.pages.patch_area = Some(_text.rect);
            }
        });
    }
}
