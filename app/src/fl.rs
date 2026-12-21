//! The toolbar, browser, docked panes and plugins share the track selection,
//! the open MIDI clip, transport, meters, hint bar and agent focus.
//! Instrument and effect windows can detach to another monitor.
use super::*;
use crate::controls::Live;
use crate::windows::{Dropped, TitleBar, Win, Windows};
use bridge::Pages;
use std::collections::{BTreeSet, HashMap, VecDeque};

mod browser;
mod faceplate;
mod instrument;
mod mixer;
mod playlist;
mod plugin_ui;
mod roll;
mod toolbar;
// Rehearsals name the browser's labels.
#[cfg(test)]
pub(crate) use browser::Label;

/// What the musician picked in a window, which a request to the agent is
/// about. Nothing picked means the whole song, or the ruler's range. The
/// window modules set it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Focus {
    #[default]
    None,
    Track(String),
    Notes {
        clip: String,
        events: Vec<String>,
    },
    /// A MIDI clip picked on the Playlist.
    Clip(String),
    /// An audio clip picked on the Playlist.
    Audio(String),
}

/// A change to a window, asked for while the windows draw.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Open,
    Toggle,
    Close,
    Forget,
}

/// Shared clipboard for Piano roll notes, Playlist clips and control values.
#[derive(Clone, Debug, Default)]
pub(crate) struct Clipboard {
    pub(crate) notes: Vec<philoop_music::playlist::Note>,
    pub(crate) clips: Vec<(philoop_music::playlist::Placement, u64)>,
    pub(crate) audio_clips: Vec<Value>,
    pub(crate) value: Option<f64>,
}

/// What the shared FL-style Rename & color popup (`F2`) is editing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RenameTarget {
    Track(String),
    Clip(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RenameColor {
    pub(crate) target: Option<RenameTarget>,
    pub(crate) text: String,
    pub(crate) color: Option<String>,
    pub(crate) focus: bool,
    pub(crate) seed: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TypeValue {
    pub(crate) path: Vec<String>,
    pub(crate) label: String,
    pub(crate) text: String,
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) percent: bool,
    pub(crate) focus: bool,
}

/// Which PACT plugin the "Save to Library…" modal is saving or exporting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SavePluginTarget {
    Track(String),
    Effect(String),
}

#[derive(Clone, Debug)]
pub(crate) struct SavePluginPrompt {
    pub(crate) target: SavePluginTarget,
    pub(crate) name: String,
    pub(crate) bake_state: bool,
    pub(crate) focus: bool,
}

/// A muted palette for tracks and clips.
pub(crate) fn fl_palette() -> [Color32; 24] {
    [
        rgb(0xb85a5a),
        rgb(0xc47350),
        rgb(0xc7924e),
        rgb(0xc2b24e),
        rgb(0x96b856),
        rgb(0x63b06b),
        rgb(0x52a88c),
        rgb(0x52a0b5),
        rgb(0x5882ba),
        rgb(0x6f6dc2),
        rgb(0x9468bf),
        rgb(0xb865a8),
        rgb(0x8a4747),
        rgb(0x94593e),
        rgb(0x96703c),
        rgb(0x91853c),
        rgb(0x708a42),
        rgb(0x4b8551),
        rgb(0x3f7d69),
        rgb(0x3f7887),
        rgb(0x43628c),
        rgb(0x545291),
        rgb(0x6e4e8f),
        rgb(0x8a4c7e),
    ]
}

pub(crate) fn parse_hex_color(hex: &str) -> Option<Color32> {
    if hex.len() != 7 || !hex.starts_with('#') {
        return None;
    }
    let r = u8::from_str_radix(&hex[1..3], 16).ok()?;
    let g = u8::from_str_radix(&hex[3..5], 16).ok()?;
    let b = u8::from_str_radix(&hex[5..7], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

pub(crate) fn format_hex_color(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// The Playlist stays above the two views that can occupy the bottom pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Pane {
    #[serde(skip)]
    Playlist,
    #[default]
    Mixer,
    PianoRoll,
}

#[derive(Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct Bottom {
    tab: Pane,
    pub(crate) collapsed: bool,
    /// Use 40% until the musician chooses a height in points.
    pub(crate) height: Option<f32>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct WorkspaceLayout {
    #[serde(flatten)]
    pub(crate) windows: Windows,
    pub(crate) bottom: Bottom,
}

/// The workspace's shared state, and each editor's own.
pub(crate) struct Fl {
    pub(crate) windows: Windows,
    pub(crate) bottom: Bottom,
    active: Pane,
    pub(crate) playlist_rect: Rect,
    pub(crate) bottom_rect: Rect,
    /// The height at the start of a divider drag.
    resizing: Option<f32>,
    /// The selected strip (Master is `backing`) and the complete selection.
    pub(crate) track: String,
    pub(crate) tracks: BTreeSet<String>,
    /// The MIDI clip edited in the Piano roll.
    pub(crate) clip: Option<String>,
    pub(crate) focus: Focus,
    /// The hint bar's text for this frame, from what is under the mouse.
    hint: Option<String>,
    /// Shared clipboard across windows and controls.
    pub(crate) clipboard: Clipboard,
    /// Shared rename + color dialog (`F2` / right-click Rename, color…).
    pub(crate) rename: RenameColor,
    /// Shared "Type in value…" popup for knobs and faders.
    pub(crate) type_value: TypeValue,
    /// Modal prompt for saving/exporting a PACT instrument or effect to the User Library.
    pub(crate) save_plugin_prompt: Option<SavePluginPrompt>,
    /// Toolbar global snap index (`0` = Line, `1` = Cell, `2` = None, `3` = 1/4 beat, `4` = 1/2 beat, `5` = Beat, `6` = Bar).
    pub(crate) global_snap: usize,
    /// Whether left-edge resizing is enabled (`Ctrl+Alt+Home`).
    pub(crate) allow_left_resize: bool,
    /// Whether the toolbar clock displays `BAR:BEAT:STEP` instead of `M:S:CS`.
    pub(crate) clock_bars: bool,
    /// Where playback started so Stop (`Space`) returns there while `Ctrl+Space` pauses in place.
    pub(crate) play_origin: u64,
    /// Whether playback is currently paused in place (`Ctrl+Space`).
    pub(crate) paused_in_place: bool,
    /// While the windows draw, changes to them wait here.
    drawing: bool,
    queue: Vec<(Act, Win)>,
    /// Alt+wheel delta intercepted before egui's smooth-scroll for the Piano roll.
    pub(crate) roll_alt_wheel: f32,
    /// Edits that bring in a file wait for the one before to save.
    later: VecDeque<Value>,
    /// The levels shared by track headers and Mixer strips.
    pub(crate) meters: Meters,
    /// The browser on the left, with the agent sessions.
    pub(crate) browser: browser::State,
    // Each window's own state.
    playlist: playlist::State,
    roll: roll::State,
    mixer: mixer::State,
    plugins: plugin_ui::State,
}

impl Default for Fl {
    fn default() -> Self {
        Self {
            windows: Windows::default(),
            bottom: Bottom::default(),
            active: Pane::Playlist,
            playlist_rect: Rect::NOTHING,
            bottom_rect: Rect::NOTHING,
            resizing: None,
            track: "backing".into(),
            tracks: ["backing".into()].into(),
            clip: None,
            focus: Focus::None,
            hint: None,
            clipboard: Clipboard::default(),
            rename: RenameColor::default(),
            type_value: TypeValue::default(),
            save_plugin_prompt: None,
            global_snap: 0,
            allow_left_resize: true,
            clock_bars: false,
            play_origin: 0,
            paused_in_place: false,
            drawing: false,
            queue: vec![],
            roll_alt_wheel: 0.,
            later: VecDeque::new(),
            meters: Default::default(),
            browser: Default::default(),
            playlist: Default::default(),
            roll: Default::default(),
            mixer: Default::default(),
            plugins: Default::default(),
        }
    }
}

/// Display names fall back to the ID if a peer removed the row.
pub(crate) fn track_name(d: &Pages, id: &str) -> String {
    if id == "backing" {
        return "Master".into();
    }
    d.view
        .tracks
        .iter()
        .find(|t| t.id == id)
        .map_or_else(|| id.into(), |t| t.name.clone())
}

pub(crate) fn clip_name(d: &Pages, id: &str) -> String {
    d.view
        .clips
        .iter()
        .find(|c| c.id == id)
        .map_or_else(|| id.into(), |c| c.name.clone())
}

/// The time in FL Studio's clock, minutes, seconds and hundredths, as
/// "1:02:50".
pub(crate) fn clock(frame: u64, rate: u64) -> String {
    let cs = frame.saturating_mul(100) / rate.max(1);
    format!("{}:{:02}:{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

/// FL Studio's `BAR:BEAT:STEP` song position display (1-based bar and beat, 00..99 sub-beat).
pub(crate) fn clock_bars_text(
    clock: &philoop_music::Clock,
    meter: philoop_music::Meter,
    frame: u64,
) -> String {
    let beats = clock.display_beat(frame).unwrap_or(0.).max(0.);
    let ticks = (beats * philoop_music::playlist::PPQ as f64).round() as u64;
    let bar_ticks = meter.bar().max(1);
    let beat_ticks = philoop_music::playlist::PPQ;
    let bar = ticks / bar_ticks + 1;
    let rem = ticks % bar_ticks;
    let beat = rem / beat_ticks + 1;
    let sub = (rem % beat_ticks) * 100 / beat_ticks;
    format!("{bar}:{beat:02}:{sub:02}")
}

impl Studio {
    /// One undoable edit, a Playlist operation as docs/agent-api.md lists
    /// them, through the edit queue: it shows at once and saves in order.
    pub(crate) fn fl_edit(&mut self, op: Value) {
        self.page_write(op);
    }

    /// One edit that brings in a file, such as an import or a sample. It
    /// waits for the edit before it to save.
    pub(crate) fn fl_edit_later(&mut self, op: Value) {
        self.fl.later.push_back(op);
        self.fl_send_later();
    }

    fn fl_send_later(&mut self) {
        if self.pending() || self.reloading || self.opening() {
            return;
        }
        if let Some(op) = self.fl.later.pop_front() {
            self.page_write(op);
        }
    }

    /// Previews a knob or fader live while it moves.
    pub(crate) fn fl_ride(&mut self, path: &[&str], value: f64) {
        // Swing changes event timing. The session previews only mixer controls.
        if path == ["playlist", "swing"] || self.reloading || self.pages.needs_refresh {
            return;
        }
        self.preview(json!({"op":"ride","phase":"hold","edits":[{"path":path,"value":value}]}));
    }

    /// Ends a knob or fader gesture, or a turn of its wheel, with one
    /// undoable edit. The new level stays audible until it is saved.
    pub(crate) fn fl_ride_commit(&mut self, path: &[&str], value: f64) {
        let Some(op) = ride_op(path, value) else {
            self.fl_ride_cancel();
            return;
        };
        if path == ["playlist", "swing"] {
            self.fl_edit(op);
            return;
        }
        let before = self.pages.saves.count();
        self.fl_edit(op);
        if self.pages.saves.count() > before {
            self.pages.saves.riding = true;
            self.native(
                json!({"op":"ride","phase":"release","edits":[{"path":path,"value":value}]}),
            );
            self.gesture = None;
        } else {
            self.cancel_preview();
        }
    }

    /// Drops a live knob or fader preview, as Esc does. The level goes back
    /// to the saved one.
    pub(crate) fn fl_ride_cancel(&mut self) {
        self.cancel_preview();
    }

    /// Takes what a dragged knob or fader did this frame: previews while it
    /// moves, saves when it ends, drops the preview on Esc, and shows its
    /// name and value in the hint bar.
    pub(crate) fn fl_control(&mut self, path: &[&str], live: &Live) {
        if let Some(hint) = &live.hint {
            self.hint(hint.clone());
        }
        if live.cancel {
            self.fl_ride_cancel();
        } else if live.commit {
            self.fl_ride_commit(path, live.value);
        } else if live.changed {
            self.fl_ride(path, live.value);
        }
    }

    /// The stereo meter of a track or Master, with 24 dB/s decay.
    pub(crate) fn fl_level_track(&self, id: &str) -> [f32; 2] {
        let now = self.ctx.input(|i| i.time);
        Meters::level(&self.fl.meters.tracks, id, now)
    }

    /// Handles a knob or fader like [`Self::fl_control`], plus FL Studio's
    /// right-click menu (`Reset`, `Copy value`, `Paste value`, `Type in value…`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fl_control_menu(
        &mut self,
        ui: &mut Ui,
        path: &[&str],
        label: &str,
        live: &Live,
        default: f64,
        min: f64,
        max: f64,
        percent: bool,
    ) {
        self.fl_control(path, live);
        let popup = live.response.id.with("val-menu");
        if live.menu {
            ui.memory_mut(|m| m.open_popup(popup));
        }
        let mut commit = None;
        let mut open_type = false;
        let copied = self.fl.clipboard.value;
        popup_below_widget(
            ui,
            popup,
            &live.response,
            PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(136.);
                if ui.button("Reset").clicked() {
                    commit = Some(default);
                }
                if ui.button("Copy value").clicked() {
                    self.fl.clipboard.value = Some(live.value);
                }
                if ui
                    .add_enabled(copied.is_some(), Button::new("Paste value"))
                    .clicked()
                {
                    if let Some(v) = copied {
                        commit = Some(v.clamp(min, max));
                    }
                }
                if ui.button("Type in value…").clicked() {
                    open_type = true;
                }
            },
        );
        if let Some(v) = commit {
            self.fl_ride_commit(path, v);
        }
        if open_type {
            self.fl.type_value = TypeValue {
                path: path.iter().map(|s| (*s).to_owned()).collect(),
                label: label.to_owned(),
                text: if percent {
                    format!("{:.1}", live.value * 100.)
                } else {
                    format!("{:.3}", live.value)
                },
                min,
                max,
                percent,
                focus: true,
            };
        }
    }

    /// Both track menus save the instrument of the clicked track.
    fn save_instrument_item(&mut self, ui: &mut Ui, track: &philoop::TrackView, probe: &str) {
        if track.instrument.as_ref().is_some_and(|i| i.op == "pact") {
            let item = ui.button("Save to Library…");
            self.pages.probe(probe, item.rect.center());
            if item.clicked() {
                self.open_save_plugin_prompt(
                    SavePluginTarget::Track(track.id.clone()),
                    track.name.clone(),
                );
                ui.close_menu();
            }
        }
    }

    /// Opens the "Save to Library…" modal for a PACT instrument or effect.
    pub(crate) fn open_save_plugin_prompt(
        &mut self,
        target: SavePluginTarget,
        default_name: String,
    ) {
        self.fl.save_plugin_prompt = Some(SavePluginPrompt {
            target,
            name: default_name,
            bake_state: true,
            focus: true,
        });
    }

    /// Opens the shared FL Studio-style Rename & color popup.
    pub(crate) fn open_rename_color(
        &mut self,
        target: RenameTarget,
        name: String,
        color: Option<String>,
    ) {
        self.fl.rename = RenameColor {
            target: Some(target),
            text: name,
            color,
            focus: true,
            seed: self.fl.rename.seed.wrapping_add(1),
        };
    }

    /// Opens the Rename & color popup for whichever element is focused (`F2`).
    pub(crate) fn context_rename(&mut self, d: &Pages) {
        match self.active_pane() {
            Some(Pane::Playlist | Pane::Mixer) => {
                if let Some(t) = d.view.tracks.iter().find(|t| t.id == self.fl.track) {
                    self.open_rename_color(
                        RenameTarget::Track(t.id.clone()),
                        t.name.clone(),
                        t.strip.color.clone(),
                    );
                }
            }
            Some(Pane::PianoRoll) => {
                if let Some(c) = d
                    .view
                    .clips
                    .iter()
                    .find(|c| Some(&c.id) == self.fl.clip.as_ref())
                {
                    self.open_rename_color(
                        RenameTarget::Clip(c.id.clone()),
                        c.name.clone(),
                        c.color.clone(),
                    );
                }
            }
            _ => {}
        }
    }

    fn show_fl_popups(&mut self, ctx: &Context) {
        if let Some(target) = self.fl.rename.target.clone() {
            let mut open = true;
            let mut save = false;
            let title = match &target {
                RenameTarget::Clip(_) => "Rename, color clip",
                RenameTarget::Track(_) => "Rename, color track",
            };
            let modal =
                crate::modal::Modal::new(Id::new("fl-rename-color"), title).show(ctx, |ui| {
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.fl.rename.text)
                            .desired_width(220.)
                            .hint_text("Name"),
                    );
                    if self.fl.rename.focus {
                        resp.request_focus();
                        self.fl.rename.focus = false;
                    }
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        save = true;
                        open = false;
                    }
                    ui.add_space(6.);
                    let palette = fl_palette();
                    Grid::new("fl-palette-grid")
                        .spacing(vec2(3., 3.))
                        .show(ui, |ui| {
                            for (i, c) in palette.iter().enumerate() {
                                let hex = format_hex_color(*c);
                                let selected =
                                    self.fl.rename.color.as_deref() == Some(hex.as_str());
                                let (r, resp) =
                                    ui.allocate_exact_size(vec2(16., 16.), Sense::click());
                                ui.painter().rect_filled(r, 2., *c);
                                if selected {
                                    ui.painter().rect_stroke(
                                        r,
                                        2.,
                                        Stroke::new(2_f32, WHITE),
                                        StrokeKind::Inside,
                                    );
                                }
                                if resp.clicked() {
                                    self.fl.rename.color = Some(hex);
                                }
                                if (i + 1) % 12 == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        if ui.button("Random").clicked() {
                            self.fl.rename.seed = self
                                .fl
                                .rename
                                .seed
                                .wrapping_mul(1103515245)
                                .wrapping_add(12345);
                            let c = palette[self.fl.rename.seed % palette.len()];
                            self.fl.rename.color = Some(format_hex_color(c));
                        }
                        if ui.button("Default").clicked() {
                            self.fl.rename.color = None;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                            if ui.button("OK").clicked() {
                                save = true;
                                open = false;
                            }
                        });
                    });
                });
            if modal.dismissed {
                open = false;
            }
            if save {
                let text = self.fl.rename.text.trim().to_owned();
                let color = self.fl.rename.color.clone();
                if !text.is_empty() {
                    self.fl_edit(match target {
                        RenameTarget::Clip(id) => {
                            json!({"op":"clip","clip":id,"name":text,"color":color})
                        }
                        RenameTarget::Track(id) => {
                            json!({"op":"track","track":id,"name":text,"color":color})
                        }
                    });
                }
            }
            if !open {
                self.fl.rename.target = None;
            }
        }
        if !self.fl.type_value.path.is_empty() {
            let mut open = true;
            let mut commit = None;
            let modal = crate::modal::Modal::new(
                Id::new("fl-type-value"),
                format!("Type in value — {}", self.fl.type_value.label),
            )
            .min_width(240.)
            .show(ctx, |ui| {
                let resp =
                    ui.add(TextEdit::singleline(&mut self.fl.type_value.text).desired_width(180.));
                if self.fl.type_value.focus {
                    resp.request_focus();
                    self.fl.type_value.focus = false;
                }
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() || enter {
                        let raw = self.fl.type_value.text.trim();
                        let lower = raw.to_ascii_lowercase();
                        let parsed = if let Some(db_str) = lower.strip_suffix("db") {
                            db_str
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .map(|d| 10.0_f64.powf(d / 20.0))
                        } else {
                            raw.trim_end_matches('%')
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .map(|v| {
                                    if self.fl.type_value.percent {
                                        v / 100.
                                    } else {
                                        v
                                    }
                                })
                        };
                        if let Some(v) = parsed {
                            commit = Some(v.clamp(self.fl.type_value.min, self.fl.type_value.max));
                        }
                        open = false;
                    }
                    if ui.button("Cancel").clicked() {
                        open = false;
                    }
                });
            });
            if modal.dismissed {
                open = false;
            }
            if let Some(v) = commit {
                let owned = self.fl.type_value.path.clone();
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.fl_ride_commit(&refs, v);
            }
            if !open {
                self.fl.type_value.path.clear();
            }
        }
        if let Some(target) = self
            .fl
            .save_plugin_prompt
            .as_ref()
            .map(|p| p.target.clone())
        {
            let mut open = true;
            let mut save_library = false;
            let mut export_file = false;
            let title = match &target {
                SavePluginTarget::Track(_) => "Save instrument to Library",
                SavePluginTarget::Effect(_) => "Save effect to Library",
            };
            let modal = crate::modal::Modal::new(Id::new("fl-save-plugin-prompt"), title)
                .min_width(320.)
                .show(ctx, |ui| {
                    let mut can_save = false;
                    if let Some(prompt) = &mut self.fl.save_plugin_prompt {
                        ui.label(RichText::new("Name").size(12.).color(QUIET));
                        let resp = ui.add(
                            TextEdit::singleline(&mut prompt.name)
                                .desired_width(300.)
                                .hint_text("Plugin name"),
                        );
                        self.pages.probe("save-plugin-name", resp.rect.center());
                        if prompt.focus {
                            resp.request_focus();
                            prompt.focus = false;
                        }
                        can_save = !prompt.name.trim().is_empty();
                        ui.add_space(6.);
                        let bake = ui.checkbox(&mut prompt.bake_state, "Include current settings");
                        self.pages.probe("save-plugin-bake", bake.rect.center());
                        ui.add_space(4.);
                        ui.label(
                            RichText::new(
                                "Saves to your Philoop Library so it appears in the Browser across all projects.",
                            )
                            .size(11.5)
                            .color(QUIET),
                        );
                    }
                    if can_save && ui.input(|i| i.key_pressed(Key::Enter)) {
                        save_library = true;
                        open = false;
                    }
                    ui.add_space(10.);
                    ui.horizontal(|ui| {
                        let exp = ui.add_enabled(can_save, Button::new("Export .pact…"));
                        self.pages.probe("save-plugin-export", exp.rect.center());
                        if exp.clicked() {
                            export_file = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cancel = ui.button("Cancel");
                            self.pages
                                .probe("save-plugin-cancel", cancel.rect.center());
                            if cancel.clicked() {
                                open = false;
                            }
                            let ok = ui.add_enabled(can_save, Button::new("Save to Library"));
                            self.pages.probe("save-plugin-confirm", ok.rect.center());
                            if ok.clicked() {
                                save_library = true;
                                open = false;
                            }
                        });
                    });
                });
            if modal.dismissed {
                open = false;
            }
            if save_library || export_file {
                let (name, bake_state) = self
                    .fl
                    .save_plugin_prompt
                    .as_ref()
                    .map(|p| (p.name.trim().to_owned(), p.bake_state))
                    .unwrap_or_default();
                if !name.is_empty() {
                    let (field, id) = match &target {
                        SavePluginTarget::Track(id) => ("track", id.as_str()),
                        SavePluginTarget::Effect(id) => ("effect", id.as_str()),
                    };
                    if export_file {
                        let slug: String = name
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                                    c.to_ascii_lowercase()
                                } else {
                                    '-'
                                }
                            })
                            .collect::<String>()
                            .trim_matches('-')
                            .to_owned();
                        let file_name = if slug.is_empty() {
                            "plugin.pact".to_owned()
                        } else {
                            format!("{slug}.pact")
                        };
                        #[cfg(not(test))]
                        let picked = rfd::FileDialog::new()
                            .set_title("Export PACT plugin")
                            .add_filter("PACT plugins", &["pact"])
                            .set_file_name(&file_name)
                            .save_file();
                        #[cfg(test)]
                        let picked = {
                            let _ = &file_name;
                            self.probes.save_path.take()
                        };
                        if let Some(dest) = picked {
                            self.send(json!({
                                "op": "save_plugin",
                                field: id,
                                "name": name,
                                "bake_state": bake_state,
                                "path": dest,
                                "overwrite": true,
                            }));
                            open = false;
                        }
                    } else if save_library {
                        let mut cmd = json!({
                            "op": "save_plugin",
                            field: id,
                            "name": name,
                            "bake_state": bake_state,
                        });
                        if let Some(lib_dir) = self.plugin_library_dir() {
                            cmd["library_dir"] = json!(lib_dir);
                        }
                        self.send(cmd);
                    }
                }
            }
            if !open {
                self.fl.save_plugin_prompt = None;
            }
        }
    }

    /// Plays a specific note through an instrument track while stopped.
    pub(crate) fn audition_note(&mut self, track: &str, note: philoop_music::playlist::Note) {
        let Some(epoch) = self.note_epoch() else {
            return;
        };
        if self.reloading || self.pages.needs_refresh {
            return;
        }
        self.send(json!({"op":"play_note","track":track,"note":note,"reference_epoch":epoch}));
    }

    /// Plays one key through an instrument track while stopped.
    pub(crate) fn audition(&mut self, track: &str, pitch: u8) {
        self.audition_note(
            track,
            philoop_music::playlist::Note {
                pitch: pitch.min(127),
                ..Default::default()
            },
        );
    }

    /// Selects just this track across the Playlist and Mixer.
    pub(crate) fn select_track(&mut self, id: &str) {
        self.fl.track = id.into();
        self.fl.tracks = [id.into()].into();
        self.focus(Focus::Track(id.into()));
    }

    /// Opens the clip in the Piano roll without moving the song position.
    pub(crate) fn open_clip(&mut self, clip: &str) {
        // Borrow the projection here so callers never need a second song
        // owner across the next frame's session updates.
        let Some(d) = self.song.as_ref().and_then(|s| s.pages.as_ref()) else {
            return;
        };
        let Some(row) = d.playlist.placements.get(clip) else {
            return;
        };
        let track = row.track.clone();
        self.select_track(&track);
        self.fl.clip = Some(clip.into());
        self.focus(Focus::Clip(clip.into()));
        self.show_pane(Pane::PianoRoll);
    }

    /// Toggles the instrument window belonging to this track.
    pub(crate) fn open_instrument(&mut self, track: &str) {
        self.toggle_window(Win::Instrument(track.into()));
    }

    /// Selected strip in the song's track order, Master first.
    #[cfg(test)]
    pub(crate) fn track(&self, s: &Song) -> usize {
        s.tracks
            .iter()
            .position(|t| t.id == self.fl.track)
            .unwrap_or(0)
    }

    /// Shows a window in front with focus, as it was when it closed.
    pub(crate) fn open_window(&mut self, win: Win) {
        self.window_do(Act::Open, win);
    }

    /// The same opener hides a plugin that is already in front.
    pub(crate) fn toggle_window(&mut self, win: Win) {
        if self.fl.drawing {
            self.fl.queue.push((Act::Toggle, win));
        } else if self.fl.windows.front() == Some(&win) {
            self.close_window(win);
        } else {
            self.open_window(win);
        }
    }

    /// Hides a window.
    pub(crate) fn close_window(&mut self, win: Win) {
        self.window_do(Act::Close, win);
    }

    fn window_do(&mut self, act: Act, win: Win) {
        if self.fl.drawing {
            self.fl.queue.push((act, win));
            return;
        }
        let w = &mut self.fl.windows;
        match act {
            Act::Open => w.open(&win),
            Act::Toggle => self.toggle_window(win),
            Act::Close => w.close(&win),
            Act::Forget => w.forget(&win),
        }
    }

    /// Sets the hint bar's text for this frame, as what is under the mouse.
    pub(crate) fn hint(&mut self, text: impl Into<String>) {
        self.fl.hint = Some(text.into());
    }

    /// Sets what a request to the agent is about.
    pub(crate) fn focus(&mut self, focus: Focus) {
        self.fl.focus = focus;
    }

    /// Moves the song position, as a click on the Playlist ruler does.
    pub(crate) fn song_position(&mut self, frame: u64) {
        let Some(s) = self.song.clone() else {
            return;
        };
        if self.range.is_some() {
            self.jump(self.in_range(frame), false);
        } else {
            self.seek_to(&s, frame);
        }
    }

    /// Where a click on the ruler puts the playhead. A range stays: after
    /// it, the playhead goes to the same point in the loop, and before it
    /// to its start.
    fn in_range(&self, frame: u64) -> u64 {
        match self.range {
            Some([a, _]) if frame < a => a,
            Some([a, b]) if frame >= b => a + (frame - a).checked_rem(b - a).unwrap_or(0),
            _ => frame,
        }
    }

    /// Discard selections and plugin windows whose targets disappeared.
    pub(crate) fn fl_follow(&mut self) {
        let Some(d) = self.song.as_ref().and_then(|s| s.pages.as_ref()) else {
            return;
        };
        let view = &d.view;
        let exists = |id: &str| id == "backing" || d.score["tracks"].get(id).is_some();
        self.fl.tracks.retain(|id| exists(id));
        if !exists(&self.fl.track) {
            self.fl.track = self
                .fl
                .tracks
                .first()
                .cloned()
                .or_else(|| view.tracks.first().map(|t| t.id.clone()))
                .unwrap_or_else(|| "backing".into());
        }
        if !self.fl.tracks.contains(&self.fl.track) {
            self.fl.tracks.insert(self.fl.track.clone());
        }
        if self
            .fl
            .clip
            .as_ref()
            .is_some_and(|id| !d.playlist.placements.contains_key(id))
        {
            self.fl.clip = None;
        }
        let mut gone: Vec<_> = self.fl.windows.instruments().into_iter()
            .filter(|w| matches!(w, Win::Instrument(id) if d.score["tracks"][id]["kind"] != "instrument"))
            .collect();
        gone.extend(
            self.fl
                .windows
                .effects()
                .into_iter()
                .filter(|w| matches!(w, Win::Effect(id) if d.score["effects"].get(id).is_none())),
        );
        let focus_gone = match &self.fl.focus {
            Focus::None => false,
            Focus::Track(id) => !exists(id),
            Focus::Notes { clip, events } => d
                .playlist
                .placements
                .get(clip)
                .and_then(|p| d.playlist.patterns.get(&p.pattern))
                .is_none_or(|p| events.iter().any(|e| !p.events.contains_key(e))),
            Focus::Clip(id) => !d.playlist.placements.contains_key(id),
            Focus::Audio(id) => !view.audio.iter().any(|a| a.id == *id),
        };
        let rename_gone = match &self.fl.rename.target {
            None => false,
            Some(RenameTarget::Track(id)) => !exists(id),
            Some(RenameTarget::Clip(id)) => !d.playlist.placements.contains_key(id),
        };
        let save_gone = self.fl.save_plugin_prompt.as_ref().is_some_and(|prompt| {
            let spec = match &prompt.target {
                SavePluginTarget::Track(id) => &d.score["instruments"][id],
                SavePluginTarget::Effect(id) => &d.score["effects"][id],
            };
            spec["op"] != "pact"
        });
        let type_value_gone = match self
            .fl
            .type_value
            .path
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            [] => false,
            ["tracks", track, "sends", bus] => {
                !exists(track) || d.score["tracks"][*track]["sends"].get(*bus).is_none()
            }
            ["tracks", track, ..] => !exists(track),
            ["playlist", "fx", effect, ..] => d.score["effects"].get(*effect).is_none(),
            ["playlist", "swing"] => false,
            _ => true,
        };
        for win in gone {
            self.window_do(Act::Forget, win);
        }
        if focus_gone {
            self.fl.focus = Focus::None;
        }
        if rename_gone {
            self.fl.rename.target = None;
        }
        if save_gone {
            self.fl.save_plugin_prompt = None;
        }
        if type_value_gone {
            self.fl.type_value.path.clear();
        }
    }

    /// A new or changed Agent View raises the corresponding floating plugin.
    /// Dismissing a view leaves the plugin open on its usual controls.
    pub(crate) fn follow_agent_views(&mut self, previous: &Song, next: &Song) {
        let (Some(prev), Some(curr)) = (previous.pages.as_ref(), next.pages.as_ref()) else {
            return;
        };
        for collection in ["instruments", "effects"] {
            let Some(plugins) = curr.score[collection].as_object() else {
                continue;
            };
            for (id, spec) in plugins {
                let view = &spec["view"];
                if spec["op"] != "pact"
                    || !view.is_object()
                    || view == &prev.score[collection][id]["view"]
                {
                    continue;
                }
                if collection == "instruments" {
                    self.select_track(id);
                    self.open_window(Win::Instrument(id.clone()));
                } else {
                    self.open_window(Win::Effect(id.clone()));
                }
            }
        }
    }

    /// A new song opens with the first track selected and no clip open.
    pub(crate) fn fl_opened(&mut self, s: &Song) {
        let track = s
            .pages
            .as_ref()
            .and_then(|d| d.view.tracks.first())
            .map_or("backing", |t| t.id.as_str());
        self.select_track(track);
        self.fl.focus = Focus::None;
        self.fl.clip = None;
        self.fl.clipboard.clips.clear();
        self.fl.clipboard.audio_clips.clear();
        self.fl.browser.forget_song();
        self.fl.plugins.forget_song();
        self.fl.later.clear();
        self.fl.save_plugin_prompt = None;
        self.fl.meters = Default::default();
        self.fl.rename = Default::default();
        self.fl.type_value = Default::default();
        // On launch fl_follow checks restored plugin ids against the first song.
        if self.song.is_none() {
            return;
        }
        for win in self
            .fl
            .windows
            .instruments()
            .into_iter()
            .chain(self.fl.windows.effects())
        {
            self.window_do(Act::Forget, win);
        }
    }

    /// The toolbar, the browser and the workspace with its windows.
    pub(crate) fn studio(&mut self, ui: &mut Ui, s: &Song) {
        let r = ui.max_rect();
        let bar = Rect::from_min_max(r.min, pos2(r.right(), r.top() + TOP));
        self.toolbar(ui, s, bar);
        let mut space = Rect::from_min_max(pos2(r.left(), bar.bottom() + 1.), r.max);
        match &s.pages {
            Some(d) => {
                let width = self.fl.browser.width_in(space.width()).round();
                let side =
                    Rect::from_min_max(space.min, pos2(space.left() + width, space.bottom()));
                space.min.x = side.right() + 1.;
                self.browser(ui, s, d, side);
                self.workspace(ui, s, d, space)
            }
            None => {
                ui.painter().label(
                    space.center(),
                    Align2::CENTER_CENTER,
                    "This song has no Playlist.",
                    16.,
                    QUIET,
                );
            }
        }
        self.show_fl_popups(ui.ctx());
        self.hint_bar(ui);
    }

    /// Local keys reach exactly one editor, including while plugins overlap it.
    pub(crate) fn active_pane(&self) -> Option<Pane> {
        self.fl
            .windows
            .focused()
            .is_none()
            .then_some(self.fl.active)
    }

    pub(crate) fn show_pane(&mut self, pane: Pane) {
        self.fl.windows.blur();
        self.fl.active = pane;
        if pane != Pane::Playlist && (self.fl.bottom.tab != pane || self.fl.bottom.collapsed) {
            self.fl.bottom.tab = pane;
            self.fl.bottom.collapsed = false;
            self.remember_layout();
            self.ctx.request_repaint();
        }
    }

    pub(crate) fn toggle_pane(&mut self, pane: Pane) {
        if self.fl.bottom.tab == pane && !self.fl.bottom.collapsed {
            self.fl.bottom.collapsed = true;
            self.show_pane(Pane::Playlist);
            self.remember_layout();
        } else {
            self.show_pane(pane);
        }
    }

    /// Ignore panes underneath plugins, popups and dialogs.
    fn pane_at(&self, at: Pos2) -> Option<Pane> {
        if self
            .ctx
            .layer_id_at(at)
            .is_some_and(|l| l.order != Order::Background)
        {
            return None;
        }
        if self.fl.playlist_rect.contains(at) {
            Some(Pane::Playlist)
        } else if !self.fl.bottom.collapsed && self.fl.bottom_rect.contains(at) {
            Some(self.fl.bottom.tab)
        } else {
            None
        }
    }

    fn panes(&mut self, ui: &mut Ui, s: &Song, d: &Pages, space: Rect) {
        use windows::BAR;
        const DIVIDER: f32 = 6.;
        let available = (space.height() - DIVIDER).max(0.);
        let min = 145_f32.min(available / 2.);
        let bottom = self.fl.bottom;
        let mut height = if bottom.collapsed {
            BAR
        } else {
            bottom
                .height
                .unwrap_or(space.height() * 0.4)
                .clamp(min, available - min)
                .round()
        };
        let split = |h| {
            rect(
                space.left(),
                space.bottom() - h - DIVIDER,
                space.width(),
                DIVIDER,
            )
        };
        let p = ui.painter().clone();
        if !bottom.collapsed {
            let response = ui
                .interact(split(height), Id::new("dock-divider"), Sense::drag())
                .on_hover_cursor(CursorIcon::ResizeVertical);
            if response.dragged() {
                let initial = *self.fl.resizing.get_or_insert(height);
                height = (initial
                    - ui.input(|i| {
                        i.pointer
                            .interact_pos()
                            .zip(i.pointer.press_origin())
                            .map_or(0., |(now, start)| now.y - start.y)
                    }))
                .clamp(min, available - min)
                .round();
                self.fl.bottom.height = Some(height);
            }
            if response.drag_stopped() {
                self.fl.resizing = None;
                self.remember_layout();
            }
            let divider = split(height);
            self.pages.probe("dock-divider", divider.center());
            p.block(
                divider,
                0,
                if response.dragged() || response.hovered() {
                    LINE
                } else {
                    BG
                },
            );
            p.block(
                Rect::from_center_size(divider.center(), vec2(38., 2.)),
                1,
                QUIET,
            );
        }
        let upper = Rect::from_min_max(space.min, split(height).right_top());
        let lower = Rect::from_min_max(split(height).left_bottom(), space.max);
        self.fl.playlist_rect = upper;
        self.fl.bottom_rect = lower;
        if !self.editing_paused() && ui.input(|i| i.pointer.any_pressed()) {
            if let Some(pane) = ui
                .ctx()
                .pointer_interact_pos()
                .and_then(|at| self.pane_at(at))
            {
                self.show_pane(pane);
            }
        }
        if upper.height() > BAR + 1. {
            self.pages
                .probe("playlist-header", upper.center_top() + vec2(0., BAR / 2.));
            TitleBar::pane(
                ui,
                "Playlist",
                upper,
                upper.left(),
                self.active_pane() == Some(Pane::Playlist),
                |ui, bar| self.playlist(ui, bar, s, d),
            );
        }
        let mut left = lower.left();
        for (tab, label, width) in [
            (Pane::Mixer, "Mixer", 62.),
            (Pane::PianoRoll, "Piano roll", 84.),
        ] {
            let r = rect(left, lower.top(), width, BAR);
            let response = target(ui, r, ("bottom-tab", label));
            self.pages.probe(&format!("tab-{label}"), r.center());
            if response.clicked() {
                self.show_pane(tab);
            }
            let selected = self.fl.bottom.tab == tab;
            p.block(
                r,
                0,
                if selected || response.hovered() {
                    HEADER
                } else {
                    PANEL
                },
            );
            p.label(
                r.center(),
                Align2::CENTER_CENTER,
                label,
                13.,
                if selected { WHITE } else { QUIET },
            );
            if selected {
                p.block(rect(left, r.bottom() - 2., width, 2.), 0, ACCENT);
            }
            left = r.right();
        }
        if self.fl.bottom.collapsed || lower.height() <= BAR + 1. {
            p.block(
                Rect::from_min_max(pos2(left, lower.top()), lower.max),
                0,
                PANEL,
            );
            return;
        }
        let tab = self.fl.bottom.tab;
        let focused = self.active_pane() == Some(tab);
        if tab == Pane::Mixer {
            self.pages.probe("mixer-body", lower.center());
            TitleBar::pane(ui, "Mixer", lower, left, focused, |ui, bar| {
                self.mixer(ui, bar, s, d)
            });
        } else {
            self.pages.probe("roll-body", lower.center());
            TitleBar::pane(ui, "Piano roll", lower, left, focused, |ui, bar| {
                self.roll(ui, bar, s, d)
            });
        }
    }

    /// The windows in the workspace and on other monitors. Keys typed into
    /// a detached window and files dropped on any window go where they
    /// would from the main window.
    fn workspace(&mut self, ui: &mut Ui, s: &Song, d: &Pages, space: Rect) {
        self.apply_queue();
        self.panes(ui, s, d, space);
        let ctx = ui.ctx();
        let mut windows = std::mem::take(&mut self.fl.windows);
        windows.paused = self.editing_paused();
        self.fl.drawing = true;
        let shown = windows.show(ctx, space, |win, ui, bar| self.window(win, ui, bar, s, d));
        self.fl.drawing = false;
        self.fl.windows = windows;
        self.apply_queue();
        if !shown.keys.is_empty() {
            self.shortcuts(ctx, s, &shown.keys);
        }
        let had_window_drop = !shown.dropped.is_empty();
        for Dropped { win, files, .. } in shown.dropped {
            let paths: Vec<PathBuf> = files.into_iter().filter_map(|f| f.path).collect();
            if !paths.is_empty() {
                self.dropped(s, d, &win, paths);
            }
        }
        // Files dropped on the browser: a folder joins Places, and audio
        // the shown session's message. Dropping a `.phlp` song onto the
        // workspace background opens it, as dropping one on FL Studio does.
        // An unplaced drop, as Windows sends during some drags, joins the
        // shown session's message: attaching changes nothing in the song.
        let session = self.fl.browser.shows_session() && self.agent.shown().is_some();
        if !self.fl.windows.paused && !had_window_drop {
            let files: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            });
            match crate::drop_point(ctx) {
                _ if files.is_empty() => {}
                Some(at) if !self.fl.browser.collapsed && self.fl.browser.rect.contains(at) => {
                    if files.len() == 1 && philoop::is_song_path(&files[0]) {
                        self.prompt_open(files.into_iter().next().unwrap());
                    } else {
                        self.browser_files(files);
                    }
                }
                _ if files.len() == 1 && philoop::is_song_path(&files[0]) => {
                    self.prompt_open(files.into_iter().next().unwrap());
                }
                Some(at) => match self.pane_at(at) {
                    Some(Pane::Playlist) => self.playlist_drop(s, d, files, Some(at)),
                    Some(Pane::Mixer) => self.mixer_drop(d, files, Some(at)),
                    _ => {}
                },
                None if session => self.attach(files),
                _ => {}
            }
        }
        // The microphone never records out of view.
        if !session && self.agent.recording() {
            if let Some(e) = self.agent.finish_recording() {
                self.dialog = Dialog::Error(e);
            }
        }
        if shown.changed {
            self.remember_layout();
        }
    }

    fn apply_queue(&mut self) {
        for (act, win) in std::mem::take(&mut self.fl.queue) {
            self.window_do(act, win);
        }
    }

    /// Fills a window: its title, tools and menu, and its body.
    fn window(&mut self, win: &Win, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        match win {
            Win::Instrument(id) => self.instrument(id, ui, bar, s, d),
            Win::Effect(id) => self.effect_window(ui, bar, s, d, id),
        }
    }

    /// Song drops open a project. Each editor handles its own media drops.
    fn dropped(&mut self, s: &Song, d: &Pages, win: &Win, files: Vec<PathBuf>) {
        if files.len() == 1 && philoop::is_song_path(&files[0]) {
            self.prompt_open(files.into_iter().next().unwrap());
            return;
        }
        match win {
            Win::Instrument(id) => self.instrument_drop(s, d, id, files),
            Win::Effect(_) => {}
        }
    }

    /// Keeps the windows' layout for the next launch, in settings.json.
    pub(crate) fn remember_layout(&self) {
        match serde_json::to_value(WorkspaceLayout {
            windows: self.fl.windows.clone(),
            bottom: self.fl.bottom,
        }) {
            Ok(layout) => self.remember("windows", layout),
            Err(e) => eprintln!("Could not keep the window layout: {e:#}"),
        }
    }

    /// Restore the browser, Playlist and Mixer at their initial sizes.
    pub(crate) fn default_layout(&mut self) {
        self.fl.windows = Windows::default();
        self.fl.bottom = Bottom::default();
        self.fl.active = Pane::Playlist;
        self.fl.resizing = None;
        self.fl.browser.default_layout();
        self.remember_layout();
        self.remember_browser();
    }

    /// Edits waiting for a file come one at a time, and each frame the
    /// workspace's selections follow the song.
    pub(crate) fn fl_frame(&mut self) {
        self.fl.hint = None;
        // Falling meters draw until they reach the floor.
        if self.fl.meters.moving(self.ctx.input(|i| i.time)) {
            self.ctx.request_repaint();
        }
        self.fl_send_later();
        self.fl_follow();
        self.stop_preview();
    }
}

/// How fast a meter falls once the sound stops, in dB a second.
const METER_FALL: f32 = 24.;

/// Per-track stereo peaks with their last rise times, including Master.
#[derive(Default)]
pub(crate) struct Meters {
    tracks: HashMap<String, [Fall; 2]>,
}

/// One side of a meter: the level it rose to, in dB, and when.
#[derive(Clone, Copy)]
struct Fall {
    db: f32,
    at: f64,
}

impl Default for Fall {
    fn default() -> Self {
        Self {
            db: controls::FLOOR,
            at: 0.,
        }
    }
}

impl Fall {
    fn at(&self, now: f64) -> f32 {
        (self.db - METER_FALL * (now - self.at).max(0.) as f32).max(controls::FLOOR)
    }
    /// A louder level shows at once. A quieter one waits for the fall.
    fn hear(&mut self, gain: f32, now: f64) {
        let db = controls::meter_db(gain);
        if db >= self.at(now) {
            *self = Self { db, at: now };
        }
    }
}

impl Meters {
    /// Take the session's levels and forget any removed tracks.
    pub(crate) fn hear(&mut self, levels: philoop_music::Levels, now: f64) {
        self.tracks.retain(|key, _| levels.tracks.contains_key(key));
        for (key, [l, r]) in levels.tracks {
            let sides = self.tracks.entry(key).or_default();
            sides[0].hear(l, now);
            sides[1].hear(r, now);
        }
    }

    fn level(map: &HashMap<String, [Fall; 2]>, key: &str, now: f64) -> [f32; 2] {
        map.get(key).map_or([0.; 2], |sides| {
            sides.map(|side| match side.at(now) {
                db if db <= controls::FLOOR => 0.,
                db => 10f32.powf(db / 20.),
            })
        })
    }
    /// Whether any meter is still falling.
    fn moving(&self, now: f64) -> bool {
        self.tracks
            .values()
            .flatten()
            .any(|side| side.at(now) > controls::FLOOR)
    }
}

/// The toolbar's height, two rows as in FL Studio.
pub(crate) const TOP: f32 = 64.;

/// The shared editor operation that commits a live ride.
fn ride_op(path: &[&str], value: f64) -> Option<Value> {
    match path {
        ["tracks", track, field @ ("gain" | "pan" | "stereo_sep")] => {
            Some(json!({"op":"track","track":track,(*field):value}))
        }
        ["tracks", track, "sends", bus] => {
            Some(json!({"op":"send","track":track,"to":bus,"gain":value}))
        }
        ["tracks", track, "eq", band, field @ ("db" | "hz" | "width")] => {
            let band: u64 = band.parse().ok()?;
            Some(json!({"op":"track_eq","track":track,"band":band,(*field):value}))
        }
        ["playlist", "swing"] => Some(json!({"op":"swing","swing":value})),
        ["playlist", "fx", effect, "mix"] => {
            Some(json!({"op":"effect_mix","effect":effect,"mix":value}))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ride_saves_as_the_matching_operation() {
        for (path, op) in [
            (
                vec!["tracks", "backing", "gain"],
                json!({"op":"track","track":"backing","gain":0.5}),
            ),
            (
                vec!["tracks", "keys", "pan"],
                json!({"op":"track","track":"keys","pan":0.5}),
            ),
            (
                vec!["tracks", "keys", "stereo_sep"],
                json!({"op":"track","track":"keys","stereo_sep":0.5}),
            ),
            (
                vec!["tracks", "keys", "sends", "room"],
                json!({"op":"send","track":"keys","to":"room","gain":0.5}),
            ),
            (
                vec!["tracks", "keys", "eq", "1", "db"],
                json!({"op":"track_eq","track":"keys","band":1,"db":0.5}),
            ),
            (
                vec!["playlist", "fx", "verb", "mix"],
                json!({"op":"effect_mix","effect":"verb","mix":0.5}),
            ),
            (vec!["playlist", "swing"], json!({"op":"swing","swing":0.5})),
        ] {
            assert_eq!(ride_op(&path, 0.5), Some(op));
        }
        assert_eq!(ride_op(&["tracks", "keys", "mute"], 1.), None);
        assert_eq!(ride_op(&["notes", "a", "pitch"], 60.), None);
    }

    #[test]
    fn a_meter_rises_at_once_and_falls_24_db_a_second() {
        let mut meters = Meters::default();
        let level = |m: &Meters, now| Meters::level(&m.tracks, "backing", now)[0];
        let heard = |l: f32| philoop_music::Levels {
            tracks: [
                ("backing".to_owned(), [l, l / 2.]),
                ("kick".to_owned(), [l, l]),
            ]
            .into(),
        };
        meters.hear(heard(0.5), 1.);
        assert!((level(&meters, 1.) - 0.5).abs() < 1e-6);
        // A quieter reading waits for the fall: -6 dB is -30 dB a second
        // later.
        meters.hear(heard(0.01), 2.);
        let db = 20. * level(&meters, 2.).log10();
        assert!((db - (20. * 0.5f32.log10() - 24.)).abs() < 0.01, "{db}");
        assert!(meters.moving(2.));
        // It reaches silence, and stops asking for frames.
        assert_eq!(level(&meters, 5.), 0.);
        assert!(!meters.moving(5.));
        assert!((Meters::level(&meters.tracks, "kick", 1.)[1] - 0.5).abs() < 1e-6);
        // A track the song lost goes.
        meters.hear(philoop_music::Levels::default(), 6.);
        assert!(meters.tracks.is_empty());
    }

    #[test]
    fn the_clock_counts_minutes_seconds_and_hundredths() {
        assert_eq!(clock(0, 48000), "0:00:00");
        assert_eq!(clock(48000 * 62 + 24000, 48000), "1:02:50");
        assert_eq!(clock(479, 48000), "0:00:00");
        assert_eq!(clock(480, 48000), "0:00:01");
    }
}
