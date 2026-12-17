use super::*;
use bridge::{Catalog, Provider};
#[cfg(not(test))]
use rfd::FileDialog;
use timeline::time;

mod context;
mod picker;
use context::Scope;

#[derive(serde::Deserialize)]
struct ListeningReview {
    rate: std::num::NonZeroU64,
    spans: Vec<[u64; 2]>,
    seconds: u64,
}

fn interval_label([a, b]: [u64; 2], rate: u64) -> String {
    if b.saturating_sub(a).saturating_mul(1000) < rate {
        format!("Frames [{a}, {b})")
    } else {
        format!("{} – {}", time(a, rate), time(b, rate))
    }
}

#[derive(Default)]
struct TakeSession {
    request: String,
    reply: String,
    listening: Option<String>,
    history: Vec<String>,
}

#[derive(Default)]
pub struct Agent {
    pub open: bool,
    pub running: bool,
    pub reply: String,
    pub listening: Option<String>,
    changes: bool,
    history: Vec<String>,
    request: String,
    catalog: Catalog,
    selected: Option<Provider>,
    scanning: bool,
    installing: Option<String>,
    notice: Option<(bool, String)>,
    whole_for: Option<Scope>,
    sessions: std::collections::HashMap<PathBuf, TakeSession>,
}

impl Agent {
    pub fn new() -> Self {
        Self {
            open: true,
            ..Default::default()
        }
    }

    pub fn switch(&mut self, previous: Option<&Song>, song: &Song, same_song: bool) {
        if same_song {
            if let Some(old) = previous {
                self.sessions.insert(
                    old.workspace.clone(),
                    TakeSession {
                        request: self.request.clone(),
                        reply: std::mem::take(&mut self.reply),
                        listening: self.listening.take(),
                        history: std::mem::take(&mut self.history),
                    },
                );
            }
        } else {
            self.sessions.clear();
            self.request.clear();
        }
        self.whole_for = None;
        let state = self
            .sessions
            .remove(&song.workspace)
            .unwrap_or_else(|| TakeSession {
                request: self.request.clone(),
                ..Default::default()
            });
        self.request = state.request;
        self.history = state.history;
        self.reply = state.reply;
        self.listening = state.listening;
    }

    fn review_request(&self, scope: &Scope) -> Option<Value> {
        let item = self.selected.as_ref()?;
        let mut cmd = scope.request(&self.request);
        cmd["op"] = json!("review");
        cmd["provider"] = json!(item.id);
        cmd["entry"] = json!(item.entry);
        cmd["model"] = json!(item.model);
        cmd["listen"] = json!(true);
        Some(cmd)
    }

    pub fn record(&mut self, before: &Song, after: &Song, status: Option<&str>) {
        let mut changes = vec![];
        for t in &after.tracks {
            let Some(old) = before.tracks.iter().find(|o| o.id == t.id) else {
                changes.push(format!("Added {}", t.name));
                continue;
            };
            if t.name != old.name {
                changes.push(format!("{} → {}", old.name, t.name));
            }
            if t.processors != old.processors {
                changes.push(format!(
                    "{}   Sound\n{} → {}",
                    t.name,
                    old.processors.join(", "),
                    t.processors.join(", ")
                ));
            }
            if t.gain != old.gain {
                changes.push(format!("{}   {} → {}", t.name, db(old.gain), db(t.gain)));
            }
            if t.pan != old.pan {
                changes.push(format!("{}   Pan {:.2} → {:.2}", t.name, old.pan, t.pan));
            }
            if t.mute != old.mute {
                changes.push(format!(
                    "{}   {}",
                    t.name,
                    if t.mute { "Muted" } else { "Unmuted" }
                ));
            }
            if t.solo != old.solo {
                changes.push(format!(
                    "{}   {}",
                    t.name,
                    if t.solo { "Solo on" } else { "Solo off" }
                ));
            }
            if t.notes != old.notes {
                let delta = t.notes.len() as i64 - old.notes.len() as i64;
                changes.push(if delta == 0 {
                    format!("{}   Edited notes", t.name)
                } else {
                    format!("{}   {delta:+} notes", t.name)
                });
            }
            if !t
                .clips
                .iter()
                .map(|c| (&c.id, c.start, c.end))
                .eq(old.clips.iter().map(|c| (&c.id, c.start, c.end)))
            {
                changes.push(format!("{}   Edited audio", t.name));
            }
        }
        for t in before
            .tracks
            .iter()
            .filter(|t| after.tracks.iter().all(|o| o.id != t.id))
        {
            changes.push(format!("Removed {}", t.name));
        }
        if !before
            .regions
            .iter()
            .map(|r| (&r.name, r.start, r.end))
            .eq(after.regions.iter().map(|r| (&r.name, r.start, r.end)))
        {
            changes.push("Edited sections".into());
        }
        if before.meter != after.meter {
            changes.push(format!("Time signature {} → {}", before.meter, after.meter));
        }
        if changes.is_empty() {
            changes.push("Song updated".into());
        }
        let who = if status == Some("Shared edit received") {
            "External edit"
        } else {
            "Local edit"
        };
        self.change(format!("{who}\n{}", changes.join("\n")));
    }
    pub fn change(&mut self, message: String) {
        self.history.insert(0, message);
        self.history.truncate(100);
    }

    fn program_name(&self) -> String {
        if let Some(name) = &self.installing {
            return format!("Installing {name}…");
        }
        if let Some(item) = &self.selected {
            return format!("{}   ·   {}", item.name, item.model_name);
        }
        let count = self
            .catalog
            .items
            .iter()
            .filter(|p| p.entry.is_some())
            .count();
        if count > 0 {
            format!("Choose harness   ·   {count} found")
        } else {
            "Choose harness".into()
        }
    }
}

impl Studio {
    fn request(&mut self, s: &Song, scope: &Scope, offline: bool) {
        if self.pages.replaced {
            self.dialog = Dialog::Error(
                "Placement changed. Select a pattern or placement again before requesting an edit."
                    .into(),
            );
            return;
        }
        if matches!(scope,Scope::Sound(track) if self.pages.stale_selection(s,track)) {
            self.dialog = Dialog::Error(
                "The selected hit changed. Select a hit or choose the whole song.".into(),
            );
            return;
        }
        if self.agent.request.trim().is_empty() {
            self.dialog = Dialog::Error("Write a request first.".into());
            return;
        }
        if offline {
            #[cfg(test)]
            let path = s.workspace.with_file_name("request.json");
            #[cfg(not(test))]
            let Some(path) = FileDialog::new()
                .set_directory(s.workspace.parent().unwrap())
                .set_file_name("Idea.philoop.json")
                .set_title("Save request beside the song")
                .add_filter("JSON", &["json"])
                .save_file()
            else {
                return;
            };
            let mut cmd = scope.request(&self.agent.request);
            cmd["op"] = json!("handoff");
            cmd["path"] = json!(path);
            self.send(cmd);
        } else if let Some(mut cmd) = self.agent.review_request(scope) {
            if s.pages.is_some() {
                let links = s.links.as_array().into_iter().flatten();
                if links.clone().any(|l| l["role"] == "main") {
                    if let Some(peer) = links.clone().find(|l| l["role"] == "agent") {
                        cmd["paired_agent"] = peer["identity"].clone();
                    }
                    // In the agent workspace review the current take to resume it.
                } else {
                    cmd["private_take"] = json!(true);
                }
            }
            self.send(cmd);
        } else {
            self.scan_harnesses();
            self.dialog = Dialog::Harness;
        }
    }

    pub fn agent_pane(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        let p = ui.painter().clone();
        p.block(r, 0, PANEL);
        let x = r.left() + 16.;
        let y = r.top() + 24.;
        let w = r.width() - 32.;
        for (i, (label, glyph)) in [("Agent", ph::CHAT), ("Changes", ph::LIST)]
            .into_iter()
            .enumerate()
        {
            let active = self.agent.changes == (i == 1);
            let a = rect(
                x + i as f32 * 92.,
                y - 23.,
                if i == 0 { 74. } else { 92. },
                47.,
            );
            let resp = target(ui, a, ("tab", i));
            let color = if active || resp.hovered() {
                WHITE
            } else {
                QUIET
            };
            p.label(pos2(a.left(), y), Align2::LEFT_CENTER, glyph, 17., color);
            p.bold(
                pos2(a.left() + 23., y - 1.),
                Align2::LEFT_CENTER,
                label,
                14.,
                color,
            );
            if active {
                p.block(rect(a.left(), a.bottom() - 2., a.width(), 2.), 1, ACCENT);
            }
            if resp.clicked() {
                self.agent.changes = i == 1;
            }
        }
        if tool(ui, pos2(r.right() - 22., y), ph::X, "Hide pane", false) {
            self.agent.open = false;
        }
        p.rule(pos2(r.left(), y + 24.), pos2(r.right(), y + 24.), LINE);
        let top = y + 46.;
        if self.agent.changes {
            p.bold(
                pos2(x, top),
                Align2::LEFT_CENTER,
                "This session",
                14.,
                WHITE,
            );
            if self.agent.history.is_empty() {
                p.label(
                    pos2(x, top + 34.),
                    Align2::LEFT_CENTER,
                    "Edits to this take will appear here.",
                    13.,
                    QUIET,
                );
            }
            ui.scope_builder(
                UiBuilder::new().max_rect(rect(x, top + 26., w, r.bottom() - top - 38.)),
                |ui| {
                    ScrollArea::vertical().id_salt("changes").show(ui, |ui| {
                        ui.set_max_width(w - 12.);
                        for entry in &self.agent.history {
                            ui.label(entry);
                            ui.separator();
                        }
                    });
                },
            );
            return;
        }
        p.bold(
            pos2(x, top + 2.),
            Align2::LEFT_CENTER,
            "Context",
            15.,
            WHITE,
        );
        let t = &s.tracks[self.track];
        let mut selected = Scope::selection(&self.canvas, t, self.range, &self.order);
        if matches!(selected, Scope::Sound(_)) {
            if let Some(hit) = self.pages.selection(s, &t.id) {
                selected = Scope::Hit(t.id.clone(), hit);
            }
        }
        let can_toggle = selected != Scope::Song;
        let mut swap = false;
        if can_toggle {
            let toggle = rect(x + w - 110., top - 12., 110., 28.);
            let resp = target(ui, toggle, "context")
                .on_hover_text("Switch between this selection and the whole song");
            if resp.hovered() {
                p.block(toggle, 5, LINE);
            }
            p.label(
                pos2(x + w - 8., top + 2.),
                Align2::CENTER_CENTER,
                ph::SWAP,
                14.,
                QUIET,
            );
            swap = resp.clicked();
        }
        let scope = self.agent.scope(selected, swap);
        let whole = scope == Scope::Song;
        p.label(
            pos2(x + w - if can_toggle { 23. } else { 0. }, top + 1.),
            Align2::RIGHT_CENTER,
            if whole { "Whole song" } else { "Selection" },
            13.,
            QUIET,
        );
        let card = rect(x, top + 25., w, 89.);
        p.block(card, 8, BG);
        p.outline(card, 8, LINE);
        let (title, glyph, tint) = if scope.uses_sound() {
            (
                &t.name,
                icon(self.track, t.instrument.is_some()),
                COLORS[self.track % COLORS.len()],
            )
        } else {
            (&s.title, ph::WAVEFORM, WHITE)
        };
        let p_card = p.with_clip_rect(card.shrink(4.));
        p_card.label(
            pos2(x + 14., card.top() + 21.),
            Align2::LEFT_CENTER,
            glyph,
            19.,
            tint,
        );
        p_card.bold(
            pos2(x + 41., card.top() + 21.),
            Align2::LEFT_CENTER,
            title,
            14.,
            WHITE,
        );
        let (detail, span) = scope.detail(s);
        p_card.label(
            pos2(x + 15., card.top() + 45.),
            Align2::LEFT_CENTER,
            &detail,
            13.,
            QUIET,
        );
        p_card.text(
            pos2(x + 15., card.top() + 67.),
            Align2::LEFT_CENTER,
            span,
            FontId::monospace(13.),
            WHITE,
        );
        let input_h = (r.height() * 0.185).clamp(93., 171.);
        let bottom = r.bottom() - 56.;
        let composer = bottom - input_h - 51.;
        let body = rect(x, card.bottom() + 23., w, composer - card.bottom() - 39.);
        ui.scope_builder(UiBuilder::new().max_rect(body),|ui|{
            ScrollArea::vertical().id_salt("reply").show(ui,|ui|{
                ui.set_max_width(w-10.);
                if let Some(message) = &self.agent.listening {
                    ui.label(RichText::new(message).color(WHITE));
                    ui.add_space(6.);
                }
                if self.agent.running{
                    ui.spinner();
                    ui.label("Waiting for the selected harness…");
                }else if !self.agent.reply.is_empty(){
                    ui.strong("Harness output");
                    ui.label(&self.agent.reply);
                }else{
                    ui.label(RichText::new("Try another take").size(16.).strong().color(WHITE));
                    ui.add_space(3.);
                    ui.label(RichText::new("A new take keeps this version intact and inherits the song folder’s permissions. Anyone who can read the new database can access its copies of current audio and processor files.").size(14.).color(QUIET));
                    ui.add_space(8.);
                    if ui.button(format!("{}   New take",ph::PLUS)).clicked(){self.new_take(s);}
                }
            });
        });
        p.rule(
            pos2(r.left(), composer - 14.),
            pos2(r.right(), composer - 14.),
            LINE,
        );
        let config = rect(x, composer, w, 29.);
        let settings = target(ui, config, "harness_config")
            .on_hover_text("Find, install or choose a local agent harness");
        p.label(
            pos2(x, composer + 14.),
            Align2::LEFT_CENTER,
            ph::GEAR_SIX,
            17.,
            QUIET,
        );
        p.with_clip_rect(config.shrink2(vec2(20., 0.))).bold(
            pos2(x + 24., composer + 13.),
            Align2::LEFT_CENTER,
            &self.agent.program_name(),
            14.,
            if settings.hovered() { ACCENT } else { WHITE },
        );
        p.label(
            pos2(x + w - 10., composer + 15.),
            Align2::CENTER_CENTER,
            ph::CARET_RIGHT,
            14.,
            QUIET,
        );
        if settings.clicked() {
            self.scan_harnesses();
            self.dialog = Dialog::Harness;
        }
        let edit = rect(x, composer + 39., w, input_h);
        ui.scope_builder(UiBuilder::new().max_rect(edit), |ui| {
            ui.set_clip_rect(edit);
            ScrollArea::vertical()
                .id_salt("compose")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_sized(
                        [w, input_h],
                        TextEdit::multiline(&mut self.agent.request)
                            .desired_width(w)
                            .margin(Margin::same(12))
                            .hint_text(if whole {
                                "Describe a change to the song…"
                            } else {
                                "Describe a change to this selection…"
                            }),
                    );
                });
        });
        if self.agent.running {
            if button(ui, rect(x, bottom, w, 36.), ph::X, "Stop harness", false) {
                self.send(json!({"op":"cancel_harness"}));
            }
        } else {
            if button(
                ui,
                rect(x, bottom, w * 0.5 - 4., 36.),
                ph::FILE_TEXT,
                "Save file",
                false,
            ) {
                self.request(s, &scope, true);
            }
            if button(
                ui,
                rect(x + w * 0.5 + 4., bottom, w * 0.5 - 4., 36.),
                ph::ARROW_RIGHT,
                "Review",
                false,
            ) {
                self.request(s, &scope, false);
            }
        }
    }

    pub fn review_dialog(&mut self, ui: &mut Ui, review: &Value) -> bool {
        ui.strong(format!(
            "{}   ·   {}",
            review["harness"].as_str().unwrap_or_default(),
            review["model"].as_str().unwrap_or_default()
        ));
        let audio = &review["listening"];
        let Ok(plan) = serde_json::from_value::<ListeningReview>(audio.clone()) else {
            ui.label("Review the listening range again.");
            return true;
        };
        let visits = &plan.spans;
        if visits.is_empty() || visits.iter().any(|[a, b]| a >= b) {
            ui.label("Select a valid passage and review again.");
            return true;
        }
        let interval = |span| interval_label(span, plan.rate.get());
        let scope = if let [span] = visits.as_slice() {
            interval(*span)
        } else {
            format!("{} passages in play order", visits.len())
        };
        ui.label(
            RichText::new(format!("Full mix   ·   {scope}"))
                .color(ACCENT)
                .strong(),
        );
        if visits.len() > 1 {
            ScrollArea::vertical()
                .id_salt("listening_spans")
                .max_height(64.)
                .show_rows(
                    ui,
                    ui.text_style_height(&TextStyle::Monospace),
                    visits.len(),
                    |ui, rows| {
                        for i in rows {
                            ui.monospace(format!("{}    {}", i + 1, interval(visits[i])));
                        }
                    },
                );
        }
        ui.label(format!("The agent can send mix audio, including recordings, to its provider. Each request can include several excerpts totaling up to {} seconds per version, before and after edits.", plan.seconds));
        ui.label("Rendering uses approved processors. The harness can read and edit files in the song folder.");
        ui.separator();
        let height = (ui.ctx().screen_rect().height() - 462.).clamp(110., 290.);
        ScrollArea::vertical().max_height(height).show(ui, |ui| {
            ui.strong("Working folder");
            ui.monospace(review["cwd"].as_str().unwrap_or_default());
            ui.strong("Program and arguments");
            ui.monospace(review["argv"].to_string());
            if !audio["settings"].is_null() {
                ui.strong("Temporary listening configuration");
                ui.monospace(audio["environment"].to_string());
                ui.monospace(audio["settings"].to_string());
            }
            ui.strong("Standard input");
            ui.monospace(review["stdin"].as_str().unwrap_or_default());
        });
        let ready = !self.exporting && !self.agent.running;
        if !ready {
            ui.label("Let the current request or export finish first.");
        }
        if ui
            .add_enabled(ready, Button::new("Run once and share mix audio"))
            .clicked()
        {
            self.agent.running = true;
            self.agent.reply.clear();
            self.agent.listening = Some("Waiting for the first mix preview…".into());
            self.send(json!({"op":"run_harness","id":review["id"],"listen":true}));
            return false;
        }
        true
    }
}
