//! FL Studio's workspace, as Philip uses it: the toolbar with its menus,
//! transport and pattern selector, the browser docked on the left, and
//! beside it the floating windows, any of which can be detached to an OS
//! window of its own. The windows share the current pattern, the selected
//! channel and insert, PAT/SONG, the hint bar and the agent's focus, kept
//! here with the helpers every window uses. Each window module draws one
//! window in a file of its own: `rack` the Channel rack, `playlist` the
//! Playlist, `roll` the Piano roll, `mixer` the Mixer and `channel` a
//! channel's settings. `browser` draws the browser, whose Agents section
//! holds the agent sessions. `fl/README.md` says how a window module works.
use super::*;
use crate::controls::Live;
use crate::windows::{Dropped, TitleBar, Win, Windows};
use bridge::Pages;
use std::collections::{HashMap, VecDeque};

mod browser;
mod channel;
mod faceplate;
mod mixer;
mod playlist;
mod plugin_ui;
mod rack;
mod roll;
mod toolbar;
// Rehearsals name the browser's labels.
#[cfg(test)]
pub(crate) use browser::Label;

/// FL Studio's PAT/SONG switch. Space loops the current pattern in PAT and
/// plays the song in SONG.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Pattern,
    Song,
}

/// What the musician picked in a window, which a request to the agent is
/// about. Nothing picked means the whole song, or the ruler's range. The
/// window modules set it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Focus {
    #[default]
    None,
    /// A channel picked in the Channel rack.
    Channel(String),
    /// Notes picked in the Piano roll, in a pattern.
    Notes {
        pattern: String,
        events: Vec<String>,
    },
    /// A pattern clip picked on the Playlist.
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

/// Shared clipboard for Piano roll notes, Playlist clips, Channel rack
/// steps, and knob/fader values (Copy/Paste value).
#[derive(Clone, Debug, Default)]
pub(crate) struct Clipboard {
    pub(crate) notes: Vec<philoop_music::playlist::Note>,
    pub(crate) clips: Vec<(philoop_music::playlist::Placement, u64)>,
    pub(crate) audio_clips: Vec<Value>,
    pub(crate) steps: Vec<philoop_music::playlist::Note>,
    pub(crate) value: Option<f64>,
}

/// What the shared FL-style Rename & color popup (`F2`) is editing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RenameTarget {
    Pattern(String),
    Channel(String),
    Insert(String),
    Track(u16),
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

/// What the Channel rack Filter group modal prompt is performing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FilterGroupAction {
    Add,
    Rename(String),
    GroupSelected(Vec<String>),
}

#[derive(Clone, Debug)]
pub(crate) struct FilterGroupPrompt {
    pub(crate) action: FilterGroupAction,
    pub(crate) text: String,
    pub(crate) focus: bool,
}

/// Which PACT plugin the "Save to Library…" modal is saving or exporting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SavePluginTarget {
    Channel(String),
    Effect(String),
}

#[derive(Clone, Debug)]
pub(crate) struct SavePluginPrompt {
    pub(crate) target: SavePluginTarget,
    pub(crate) name: String,
    pub(crate) bake_state: bool,
    pub(crate) focus: bool,
}

/// A 24-swatch FL Studio-inspired muted palette for channels, inserts,
/// patterns and Playlist tracks.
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

/// The workspace's shared state, and each window's own.
pub(crate) struct Fl {
    pub(crate) windows: Windows,
    pub(crate) mode: Mode,
    /// The current pattern, by ID. Every window that shows notes shows it.
    pub(crate) pattern: String,
    /// The selected channel, by ID.
    pub(crate) channel: String,
    /// The selected mixer insert: `backing` for Master, else its number.
    pub(crate) insert: String,
    /// Currently selected Playlist track (1-based) for context-aware F2.
    pub(crate) track: u16,
    pub(crate) focus: Focus,
    /// The hint bar's text for this frame, from what is under the mouse.
    hint: Option<String>,
    /// Shared clipboard across windows and controls.
    pub(crate) clipboard: Clipboard,
    /// Shared rename + color dialog (`F2` / right-click Rename, color…).
    pub(crate) rename: RenameColor,
    /// Shared "Type in value…" popup for knobs and faders.
    pub(crate) type_value: TypeValue,
    /// Modal prompt for Channel rack filter groups (Add, Rename, Group selected).
    pub(crate) filter_group_prompt: Option<FilterGroupPrompt>,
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
    pub(crate) pending_rack_height: Option<f32>,
    /// Alt+wheel delta intercepted before egui's smooth-scroll for the Piano roll.
    pub(crate) roll_alt_wheel: f32,
    /// Edits that bring in a file wait for the one before to save.
    later: VecDeque<Value>,
    /// The Mixer's meters and the Channel rack's lights as they show.
    pub(crate) meters: Meters,
    /// The browser on the left, with the agent sessions.
    pub(crate) browser: browser::State,
    // Each window's own state.
    rack: rack::State,
    playlist: playlist::State,
    roll: roll::State,
    mixer: mixer::State,
    channels: channel::State,
    plugins: plugin_ui::State,
}

impl Default for Fl {
    fn default() -> Self {
        Self {
            windows: Windows::default(),
            // FL Studio's empty project starts in pattern mode.
            mode: Mode::Pattern,
            pattern: String::new(),
            channel: String::new(),
            insert: "backing".into(),
            track: 1,
            focus: Focus::None,
            hint: None,
            clipboard: Clipboard::default(),
            rename: RenameColor::default(),
            type_value: TypeValue::default(),
            filter_group_prompt: None,
            save_plugin_prompt: None,
            global_snap: 0,
            allow_left_resize: true,
            clock_bars: false,
            play_origin: 0,
            paused_in_place: false,
            drawing: false,
            queue: vec![],
            pending_rack_height: None,
            roll_alt_wheel: 0.,
            later: VecDeque::new(),
            meters: Default::default(),
            browser: Default::default(),
            rack: Default::default(),
            playlist: Default::default(),
            roll: Default::default(),
            mixer: Default::default(),
            channels: Default::default(),
            plugins: Default::default(),
        }
    }
}

/// A pattern's name, or the pattern's ID if the song lost it.
pub(crate) fn pattern_name<'a>(d: &'a Pages, id: &'a str) -> &'a str {
    d.view
        .patterns
        .iter()
        .find(|p| p.id == id)
        .map_or(id, |p| p.name.as_str())
}

/// What the Mixer calls an insert: "Master", or its number and any name.
pub(crate) fn insert_label(d: &Pages, key: &str) -> String {
    if key == "backing" {
        return "Master".into();
    }
    match d.view.mixer.iter().find(|m| m.key == key) {
        Some(m) if m.name != format!("Insert {key}") => format!("{} ({key})", m.name),
        _ => format!("Insert {key}"),
    }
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

    /// Previews a knob or fader live while it moves: `path` is
    /// `["tracks", insert, "gain" | "pan"]` or
    /// `["playlist", "channels", channel, "volume" | "pan"]`.
    pub(crate) fn fl_ride(&mut self, path: &[&str], value: f64) {
        if self.reloading || self.pages.needs_refresh {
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

    /// An insert's meter, left and right, as linear gains for
    /// `controls::Meter`: it rises at once and falls about 24 dB a second
    /// once the sound stops. `backing` is Master.
    pub(crate) fn fl_level_insert(&self, key: &str) -> [f32; 2] {
        let now = self.ctx.input(|i| i.time);
        Meters::level(&self.fl.meters.inserts, key, now)
    }

    /// A channel's level, as `fl_level_insert` gives an insert's, for the
    /// Channel rack's activity light and the channel's meter.
    pub(crate) fn fl_level_channel(&self, id: &str) -> [f32; 2] {
        let now = self.ctx.input(|i| i.time);
        Meters::level(&self.fl.meters.channels, id, now)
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

    /// Handles a non-ride rotary knob (such as Channel rack Main swing): shows
    /// its hint, saves on release/reset/wheel, and opens FL Studio's right-click
    /// value menu (`Reset`, `Copy value`, `Paste value`, `Type in value…`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fl_direct_control_menu(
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
        if let Some(hint) = &live.hint {
            self.hint(hint.clone());
        }
        let mut commit = live.commit.then_some(live.value);
        let popup = live.response.id.with("val-menu");
        if live.menu {
            ui.memory_mut(|m| m.open_popup(popup));
        }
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
            if let Some(op) = direct_value_op(path, v) {
                self.fl_edit(op);
            }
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

    /// Opens the modal prompt for creating, renaming or assigning a Channel rack filter group.
    pub(crate) fn open_filter_group_prompt(&mut self, action: FilterGroupAction, initial: String) {
        self.fl.filter_group_prompt = Some(FilterGroupPrompt {
            action,
            text: initial,
            focus: true,
        });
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
        match self.fl.windows.focused() {
            Some(Win::ChannelRack) => {
                if let Some(row) = d.view.rack.iter().find(|r| r.id == self.fl.channel) {
                    self.open_rename_color(
                        RenameTarget::Channel(row.id.clone()),
                        row.name.clone(),
                        row.color.clone(),
                    );
                }
            }
            Some(Win::Mixer) if self.fl.insert != "backing" => {
                let row = d.view.mixer.iter().find(|m| m.key == self.fl.insert);
                let name =
                    row.map_or_else(|| format!("Insert {}", self.fl.insert), |m| m.name.clone());
                let color = row.and_then(|m| m.color.clone());
                self.open_rename_color(RenameTarget::Insert(self.fl.insert.clone()), name, color);
            }
            _ => {
                self.rename_pattern(d);
            }
        }
    }

    fn show_fl_popups(&mut self, ctx: &Context) {
        if let Some(target) = self.fl.rename.target.clone() {
            let mut open = true;
            let mut save = false;
            let title = match &target {
                RenameTarget::Pattern(_) => "Rename pattern",
                RenameTarget::Channel(_) => "Rename, color channel",
                RenameTarget::Insert(_) => "Rename, color mixer track",
                RenameTarget::Track(_) => "Rename, color Playlist track",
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
                let op = match target {
                    RenameTarget::Pattern(id) if !text.is_empty() => {
                        Some(json!({"op":"pattern","pattern":id,"name":text,"color":color}))
                    }
                    RenameTarget::Channel(id) if !text.is_empty() => {
                        Some(json!({"op":"channel","channel":id,"name":text,"color":color}))
                    }
                    RenameTarget::Insert(key) if key != "backing" => {
                        let name =
                            (!text.is_empty() && text != format!("Insert {key}")).then_some(text);
                        Some(json!({"op":"insert","insert":key,"name":name,"color":color}))
                    }
                    RenameTarget::Track(n) => {
                        let name =
                            (!text.is_empty() && text != format!("Track {n}")).then_some(text);
                        Some(json!({"op":"track","track":n,"name":name,"color":color}))
                    }
                    _ => None,
                };
                if let Some(op) = op {
                    self.fl_edit(op);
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
                if let Some(op) = direct_value_op(&refs, v) {
                    self.fl_edit(op);
                } else {
                    self.fl_ride_commit(&refs, v);
                }
            }
            if !open {
                self.fl.type_value.path.clear();
            }
        }
        if let Some(action) = self
            .fl
            .filter_group_prompt
            .as_ref()
            .map(|p| p.action.clone())
        {
            let mut open = true;
            let mut save = false;
            let title = match &action {
                FilterGroupAction::Add => "Add filter group",
                FilterGroupAction::Rename(_) => "Rename filter group",
                FilterGroupAction::GroupSelected(_) => "Group selected",
            };
            let hint = match &action {
                FilterGroupAction::GroupSelected(_) => "Filter group name (empty = Unsorted)",
                _ => "Filter group name",
            };
            let modal = crate::modal::Modal::new(Id::new("fl-filter-group-prompt"), title)
                .min_width(260.)
                .show(ctx, |ui| {
                    if let Some(prompt) = &mut self.fl.filter_group_prompt {
                        let resp = ui.add(
                            TextEdit::singleline(&mut prompt.text)
                                .desired_width(240.)
                                .hint_text(hint),
                        );
                        self.pages.probe("filter-group-input", resp.rect.center());
                        if prompt.focus {
                            resp.request_focus();
                            prompt.focus = false;
                        }
                    }
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        save = true;
                        open = false;
                    }
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cancel = ui.button("Cancel");
                            self.pages
                                .probe("filter-group-cancel", cancel.rect.center());
                            if cancel.clicked() {
                                open = false;
                            }
                            let ok = ui.button("OK");
                            self.pages.probe("filter-group-ok", ok.rect.center());
                            if ok.clicked() {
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
                let text = self
                    .fl
                    .filter_group_prompt
                    .as_ref()
                    .map(|p| p.text.trim().to_owned())
                    .unwrap_or_default();
                match action {
                    FilterGroupAction::Add if !text.is_empty() => {
                        self.fl.rack.pending_filter = Some(rack::RackFilter::Group(text.clone()));
                        self.fl_edit(json!({"op":"add_filter_group","name":text}));
                    }
                    FilterGroupAction::Rename(from) if !text.is_empty() && text != from => {
                        self.fl.rack.pending_filter = Some(rack::RackFilter::Group(text.clone()));
                        self.fl_edit(json!({"op":"rename_filter_group","from":from,"to":text}));
                    }
                    FilterGroupAction::GroupSelected(channels) if !channels.is_empty() => {
                        if text.is_empty() || text.eq_ignore_ascii_case("unsorted") {
                            self.fl.rack.filter = rack::RackFilter::Unsorted;
                            self.fl.rack.pending_filter = None;
                            self.fl_edit(
                                json!({"op":"group_channels","channels":channels,"group":null}),
                            );
                        } else {
                            self.fl.rack.pending_filter =
                                Some(rack::RackFilter::Group(text.clone()));
                            self.fl_edit(
                                json!({"op":"group_channels","channels":channels,"group":text}),
                            );
                        }
                    }
                    _ => {}
                }
            }
            if !open {
                self.fl.filter_group_prompt = None;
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
                SavePluginTarget::Channel(_) => "Save instrument to Library",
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
                        SavePluginTarget::Channel(id) => ("channel", id.as_str()),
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

    /// Plays one specific note through its channel while stopped.
    pub(crate) fn audition_note(&mut self, note: philoop_music::playlist::Note) {
        let Some(epoch) = self.note_epoch() else {
            return;
        };
        if self.reloading || self.pages.needs_refresh {
            return;
        }
        self.send(json!({"op":"play_note","note":note,"reference_epoch":epoch}));
    }

    /// Plays one note of a channel on its own, as FL Studio does for a key,
    /// a step or a Ctrl+click on a channel. Only while stopped, since it
    /// takes the output from the song.
    pub(crate) fn audition(&mut self, channel: &str, pitch: u8) {
        self.audition_note(philoop_music::playlist::Note {
            channel: channel.into(),
            tick: 0,
            duration: philoop_music::playlist::STEP,
            pitch: pitch.min(127),
            velocity: 100,
            pan: 0,
            ..Default::default()
        });
    }

    /// Makes a pattern current, as the pattern selector does. While PAT
    /// plays, the loop moves to it from its start.
    pub(crate) fn select_pattern(&mut self, id: &str) {
        self.fl.pattern = id.into();
    }

    /// Selects a channel, and the insert it plays through with it.
    pub(crate) fn select_channel(&mut self, id: &str) {
        self.fl.channel = id.into();
        let insert = self
            .song
            .as_ref()
            .and_then(|s| s.pages.as_ref())
            .and_then(|d| d.view.rack.iter().find(|c| c.id == id))
            .map(|c| c.insert.clone());
        if let Some(insert) = insert {
            self.select_insert(&insert);
        }
    }

    /// Selects a mixer insert, `backing` for Master. The Mixer's
    /// inspector shows it.
    pub(crate) fn select_insert(&mut self, key: &str) {
        if self.fl.insert != key {
            self.fl.insert = key.into();
        }
    }

    /// The selected insert's place among the song's mixer strips, Master
    /// first.
    #[cfg(test)]
    pub(crate) fn track(&self, s: &Song) -> usize {
        s.tracks
            .iter()
            .position(|t| t.id == self.fl.insert)
            .unwrap_or(0)
    }

    /// Shows a window in front with focus, as it was when it closed.
    pub(crate) fn open_window(&mut self, win: Win) {
        self.window_do(Act::Open, win);
    }

    /// As FL's F-keys and toolbar buttons: shows a hidden window, raises
    /// one behind and hides the one in front.
    pub(crate) fn toggle_window(&mut self, win: Win) {
        self.window_do(Act::Toggle, win);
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
            Act::Toggle => w.toggle(&win),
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

    /// Moves the song position, as a click on the Playlist ruler does. Like
    /// FL Studio, that plays the song, so PAT switches to SONG.
    pub(crate) fn song_position(&mut self, frame: u64) {
        let Some(s) = self.song.clone() else {
            return;
        };
        self.fl.mode = Mode::Song;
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

    /// FL Studio's L key and a click on PAT/SONG.
    pub(crate) fn switch_mode(&mut self) {
        self.fl.mode = match self.fl.mode {
            Mode::Pattern => Mode::Song,
            Mode::Song => Mode::Pattern,
        };
    }

    /// The pattern Space loops in PAT, if the song has it.
    pub(crate) fn current_pattern(&self) -> Option<String> {
        let d = self.song.as_ref()?.pages.as_ref()?;
        d.playlist
            .patterns
            .contains_key(&self.fl.pattern)
            .then(|| self.fl.pattern.clone())
    }

    /// The length of the looping pattern, in ticks.
    fn looping_length(&self) -> Option<u64> {
        let d = self.song.as_ref()?.pages.as_ref()?;
        let id = self.looping.as_deref()?;
        d.view
            .patterns
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.length)
    }

    /// While playing, what plays follows PAT/SONG and the current pattern,
    /// as in FL Studio: L switches between the song and the pattern and a
    /// new current pattern loops from its start. A pattern that changes
    /// length loops on from where it is at its new length, as the session
    /// moves it there. The song goes on from its position.
    pub(crate) fn follow_mode(&mut self) {
        if !self.playing || self.playing_file || self.pages.saves.play.is_some() {
            return;
        }
        let want = match self.fl.mode {
            Mode::Pattern => self.current_pattern(),
            Mode::Song => None,
        };
        if want == self.looping {
            if let Some(length) = self.looping_length() {
                self.loop_length = length;
            }
            return;
        }
        let at = self.position;
        self.stop_transport();
        self.position = at;
        self.play();
    }

    /// Each selection falls back when the song loses what it names: the
    /// first pattern, the first channel, Master.
    pub(crate) fn fl_follow(&mut self) {
        let Some(song) = self.song.as_ref() else {
            return;
        };
        let Some(d) = song.pages.as_ref() else {
            return;
        };
        let view = &d.view;
        if !view.patterns.iter().any(|p| p.id == self.fl.pattern) {
            self.fl.pattern = view
                .patterns
                .first()
                .map(|p| p.id.clone())
                .unwrap_or_default();
        }
        if !view.rack.iter().any(|c| c.id == self.fl.channel) {
            self.fl.channel = view.rack.first().map(|c| c.id.clone()).unwrap_or_default();
        }
        // Like FL's mixer, any insert can be selected before it holds
        // anything. Its first change makes it.
        if philoop_music::playlist::insert_key(&self.fl.insert).is_err()
            && !song.tracks.iter().any(|t| t.id == self.fl.insert)
        {
            self.fl.insert = "backing".into();
        }
        let mut gone: Vec<Win> = self
            .fl
            .windows
            .channels()
            .into_iter()
            .filter(|w| matches!(w, Win::Channel(id) if !view.rack.iter().any(|c| c.id == *id)))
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
            Focus::Channel(id) => !view.rack.iter().any(|c| c.id == *id),
            Focus::Notes { pattern, events } => d
                .playlist
                .patterns
                .get(pattern)
                .is_none_or(|p| events.iter().any(|e| !p.events.contains_key(e))),
            Focus::Clip(id) => !d.playlist.placements.contains_key(id),
            Focus::Audio(id) => !view.audio.iter().any(|a| a.id == *id),
        };
        for win in gone {
            self.window_do(Act::Forget, win);
        }
        if focus_gone {
            self.fl.focus = Focus::None;
        }
    }

    /// When an edit (such as an AI agent calling `plugin_view`) pushes or
    /// updates a temporary OAC Agent View on a PACT channel or effect, open
    /// and raise that plugin window to the foreground automatically.
    pub(crate) fn follow_agent_views(&mut self, previous: &Song, next: &Song) {
        let (Some(prev), Some(curr)) = (previous.pages.as_ref(), next.pages.as_ref()) else {
            return;
        };
        if let Some(instruments) = curr.score["instruments"].as_object() {
            for (id, spec) in instruments {
                let next_view = spec.get("view").filter(|v| v.is_object());
                let prev_view = prev.score["instruments"]
                    .get(id)
                    .and_then(|s| s.get("view"))
                    .filter(|v| v.is_object());
                if next_view.is_some() && next_view != prev_view {
                    self.select_channel(id);
                    self.open_window(Win::Channel(id.clone()));
                }
            }
        }
        if let Some(effects) = curr.score["effects"].as_object() {
            for (id, spec) in effects {
                let next_view = spec.get("view").filter(|v| v.is_object());
                let prev_view = prev.score["effects"]
                    .get(id)
                    .and_then(|s| s.get("view"))
                    .filter(|v| v.is_object());
                if next_view.is_some() && next_view != prev_view {
                    self.open_window(Win::Effect(id.clone()));
                }
            }
        }
    }

    /// A song that opened in place of another starts as FL Studio's would:
    /// with its first pattern, channel and Master selected, in PAT when
    /// nothing plays in it yet, as FL Studio's empty project, and in SONG
    /// when anything does. FL Studio keeps the mode in the project, which
    /// Philoop's songs do not.
    pub(crate) fn fl_opened(&mut self, s: &Song) {
        self.fl.focus = Focus::None;
        self.fl.browser.forget_song();
        self.fl.plugins.forget_song();
        self.fl.channels.settings_open.clear();
        self.fl.later.clear();
        self.fl.pattern.clear();
        self.fl.channel.clear();
        self.fl.insert = "backing".into();
        self.fl.filter_group_prompt = None;
        self.fl.save_plugin_prompt = None;
        self.fl.rack.filter = rack::RackFilter::All;
        self.fl.rack.pending_filter = None;
        if let Some(d) = &s.pages {
            // Notes an agent wrote outside patterns play in the song too.
            let arranged = !d.view.clips.is_empty()
                || !d.view.audio.is_empty()
                || s.tracks.iter().any(|t| !t.notes.is_empty());
            self.fl.mode = if arranged { Mode::Song } else { Mode::Pattern };
        }
        let channels = self.fl.windows.channels();
        for win in channels {
            self.window_do(Act::Forget, win);
        }
        let effects = self.fl.windows.effects();
        for win in effects {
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
                if self.fl.browser.open {
                    let width = self.fl.browser.width_in(space.width()).round();
                    let side =
                        Rect::from_min_max(space.min, pos2(space.left() + width, space.bottom()));
                    space.min.x = side.right() + 1.;
                    self.browser(ui, s, d, side);
                } else {
                    self.fl.browser.rect = Rect::NOTHING;
                }
                self.workspace(ui.ctx(), s, d, space)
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

    /// The windows in the workspace and on other monitors. Keys typed into
    /// a detached window and files dropped on any window go where they
    /// would from the main window.
    fn workspace(&mut self, ctx: &Context, s: &Song, d: &Pages, space: Rect) {
        self.apply_queue();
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
        for Dropped { win, files, at } in shown.dropped {
            let paths: Vec<PathBuf> = files.into_iter().filter_map(|f| f.path).collect();
            if !paths.is_empty() {
                self.dropped(s, d, &win, paths, at);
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
        if !self.fl.drawing {
            if let Some(h) = self.fl.pending_rack_height.take() {
                self.fl.windows.set_height(&Win::ChannelRack, h);
            }
        }
    }

    /// Fills a window: its title, tools and menu, and its body.
    fn window(&mut self, win: &Win, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        match win {
            Win::Playlist => self.playlist(ui, bar, s, d),
            Win::ChannelRack => self.rack(ui, bar, s, d),
            Win::PianoRoll => self.roll(ui, bar, s, d),
            Win::Mixer => self.mixer(ui, bar, s, d),
            Win::Channel(id) => self.channel(ui, bar, s, d, id),
            Win::Effect(id) => self.effect_window(ui, bar, s, d, id),
        }
    }

    /// Files dropped on a window: a `.phlp` song asks to open it; WAVs on the
    /// Channel rack become Samplers, on the Playlist audio clips, and on a
    /// Sampler's window its sample. `.pact` bundles load on the Channel rack or Mixer.
    fn dropped(&mut self, s: &Song, d: &Pages, win: &Win, files: Vec<PathBuf>, at: Option<Pos2>) {
        if files.len() == 1 && philoop::is_song_path(&files[0]) {
            self.prompt_open(files.into_iter().next().unwrap());
            return;
        }
        match win {
            Win::ChannelRack => self.rack_drop(s, d, files, at),
            Win::Playlist => self.playlist_drop(s, d, files, at),
            Win::Channel(id) => self.channel_drop(s, d, id, files),
            Win::Mixer => self.mixer_drop(d, files, at),
            Win::PianoRoll | Win::Effect(_) => {}
        }
    }

    /// Keeps the windows' layout for the next launch, in settings.json.
    fn remember_layout(&self) {
        match serde_json::to_value(&self.fl.windows) {
            Ok(layout) => self.remember("windows", layout),
            Err(e) => eprintln!("Could not keep the window layout: {e:#}"),
        }
    }

    /// FL Studio's default layout, every window back in the workspace,
    /// and the browser open at its first width.
    pub(crate) fn default_layout(&mut self) {
        self.fl.windows = Windows::default();
        self.fl.browser.default_layout();
        self.remember_layout();
        self.remember_browser();
    }

    /// Edits waiting for a file come one at a time, and each frame the
    /// workspace's selections and what plays follow the song.
    pub(crate) fn fl_frame(&mut self) {
        self.fl.hint = None;
        // Falling meters draw until they reach the floor.
        if self.fl.meters.moving(self.ctx.input(|i| i.time)) {
            self.ctx.request_repaint();
        }
        self.fl_send_later();
        self.fl_follow();
        self.follow_mode();
        self.stop_preview();
    }
}

/// How fast a meter falls once the sound stops, in dB a second.
const METER_FALL: f32 = 24.;

/// The levels the Mixer's meters and the Channel rack's lights show, by
/// insert key and channel ID, each side as dB and when it last rose. The
/// peak tick is `controls::Meter`'s own.
#[derive(Default)]
pub(crate) struct Meters {
    inserts: HashMap<String, [Fall; 2]>,
    channels: HashMap<String, [Fall; 2]>,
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
    /// Takes the session's levels while it plays. Inserts and channels the
    /// song no longer has go.
    pub(crate) fn hear(&mut self, levels: philoop_music::Levels, now: f64) {
        for (map, heard) in [
            (&mut self.inserts, levels.inserts),
            (&mut self.channels, levels.channels),
        ] {
            map.retain(|key, _| heard.contains_key(key));
            for (key, [l, r]) in heard {
                let sides = map.entry(key).or_default();
                sides[0].hear(l, now);
                sides[1].hear(r, now);
            }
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
        self.inserts
            .values()
            .chain(self.channels.values())
            .flatten()
            .any(|side| side.at(now) > controls::FLOOR)
    }
}

/// The toolbar's height, two rows as in FL Studio.
pub(crate) const TOP: f32 = 64.;

/// Non-ride score value edits (such as Channel rack Main swing) used by
/// direct knobs and `Type in value…`.
fn direct_value_op(path: &[&str], value: f64) -> Option<Value> {
    match path {
        ["playlist", "swing"] => Some(json!({"op":"swing","swing":value})),
        _ => None,
    }
}

/// The edit that saves a ride's level: a channel's volume or pan, or an
/// insert's fader or pan.
fn ride_op(path: &[&str], value: f64) -> Option<Value> {
    fn insert_id(id: &str) -> &str {
        if id == "backing" {
            "master"
        } else {
            id
        }
    }
    match path {
        ["tracks", insert, field @ ("gain" | "pan" | "stereo_sep")] => {
            let mut op = json!({"op":"insert","insert":insert_id(insert)});
            op[*field] = json!(value);
            Some(op)
        }
        ["tracks", insert, "sends", dst] => Some(json!({
            "op":"route_insert",
            "insert":insert_id(insert),
            "mode":"send",
            "target":insert_id(dst),
            "gain":value
        })),
        ["tracks", insert, "eq", band, field @ ("db" | "hz" | "width")] => {
            let b: u64 = band.parse().ok()?;
            let mut op = json!({"op":"insert_eq","insert":insert_id(insert),"band":b});
            op[*field] = json!(value);
            Some(op)
        }
        ["playlist", "channels", channel, field @ ("volume" | "pan")] => {
            let mut op = json!({"op":"channel","channel":channel});
            op[*field] = json!(value);
            Some(op)
        }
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
        assert_eq!(
            ride_op(&["tracks", "backing", "gain"], 0.5),
            Some(json!({"op":"insert","insert":"master","gain":0.5}))
        );
        assert_eq!(
            ride_op(&["tracks", "4", "pan"], -0.25),
            Some(json!({"op":"insert","insert":"4","pan":-0.25}))
        );
        assert_eq!(
            ride_op(&["playlist", "channels", "kick", "volume"], 0.8),
            Some(json!({"op":"channel","channel":"kick","volume":0.8}))
        );
        assert_eq!(ride_op(&["tracks", "4", "mute"], 1.), None);
        assert_eq!(ride_op(&["notes", "a", "pitch"], 60.), None);
    }

    #[test]
    fn a_meter_rises_at_once_and_falls_24_db_a_second() {
        let mut meters = Meters::default();
        let level = |m: &Meters, now| Meters::level(&m.inserts, "backing", now)[0];
        let heard = |l: f32| philoop_music::Levels {
            inserts: [("backing".to_owned(), [l, l / 2.])].into(),
            channels: [("kick".to_owned(), [l, l])].into(),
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
        assert!((Meters::level(&meters.channels, "kick", 1.)[1] - 0.5).abs() < 1e-6);
        // An insert the song lost goes.
        meters.hear(philoop_music::Levels::default(), 6.);
        assert!(meters.inserts.is_empty());
    }

    #[test]
    fn the_clock_counts_minutes_seconds_and_hundredths() {
        assert_eq!(clock(0, 48000), "0:00:00");
        assert_eq!(clock(48000 * 62 + 24000, 48000), "1:02:50");
        assert_eq!(clock(479, 48000), "0:00:00");
        assert_eq!(clock(480, 48000), "0:00:01");
    }
}
