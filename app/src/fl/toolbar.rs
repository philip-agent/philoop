//! FL Studio's toolbar: the main menu and the transport on the first row,
//! the hint bar and global snap on the second.
use super::*;
use crate::controls::{MenuBar, Toggle};
use egui_phosphor::regular as ph;

const MENUS: [&str; 6] = ["FILE", "EDIT", "ADD", "VIEW", "OPTIONS", "HELP"];

/// FL Studio's key for the browser, which holds the agent sessions.
pub(crate) const BROWSER_KEY: &str = "Alt+F8";

/// A menu item with its shortcut, found by tests as `item-<key>`. A click
/// closes the menu.
fn item(ui: &mut Ui, pages: &mut pages::Editor, key: &str, label: &str, keys: &str) -> bool {
    item_if(ui, pages, key, label, keys, true)
}

fn item_if(
    ui: &mut Ui,
    pages: &mut pages::Editor,
    key: &str,
    label: &str,
    keys: &str,
    enabled: bool,
) -> bool {
    let response = ui.add_enabled(enabled, Button::new(label).shortcut_text(keys));
    pages.probe(&format!("item-{key}"), response.rect.center());
    let clicked = response.clicked();
    if clicked {
        ui.close_menu();
    }
    clicked
}

impl Studio {
    /// The toolbar in `r`. The hint bar's text waits for `hint_bar`, after
    /// the windows have said what is under the mouse.
    pub(super) fn toolbar(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        let p = ui.painter().clone();
        p.block(r, 0, HEADER);
        p.rule(r.left_bottom(), r.right_bottom(), LINE);
        let row =
            |n: f32| Rect::from_min_size(pos2(r.left(), r.top() + 32. * n), vec2(r.width(), 32.));
        let (one, two) = (row(0.), row(1.));
        // The main menu, then the transport, as in FL Studio.
        let menus = rect(6., one.top() + 3., 366., 26.);
        p.block(menus, 4, rgb(0x2b2c31));
        MenuBar::new(&MENUS)
            .probe("menu")
            .show(ui, Id::new("main-menu"), menus, |title, ui| {
                self.menu(title, ui, s)
            });
        let mut x = menus.right() + 10.;
        // Play, as Space, and Stop.
        let play = rect(x, one.top() + 3., 30., 26.);
        let response = target(ui, play, "play");
        self.pages.probe("play", play.center());
        self.play_rect = play;
        p.block(
            play,
            4,
            if response.hovered() {
                LINE
            } else {
                rgb(0x2b2c31)
            },
        );
        p.label(
            play.center(),
            Align2::CENTER_CENTER,
            ph::PLAY,
            16.,
            if self.playing { controls::GREEN } else { WHITE },
        );
        if response.hovered() {
            self.hint("Play or stop   Space");
        }
        if response.clicked() && !self.stop_pressed {
            self.play();
        }
        x += 32.;
        let stop = rect(x, one.top() + 3., 30., 26.);
        let response = target(ui, stop, "stop");
        self.pages.probe("stop", stop.center());
        p.block(
            stop,
            4,
            if response.hovered() {
                LINE
            } else {
                rgb(0x2b2c31)
            },
        );
        p.label(stop.center(), Align2::CENTER_CENTER, ph::STOP, 15., WHITE);
        if response.hovered() {
            self.hint("Stop (again to return to start)");
        }
        if response.clicked() {
            if self.playing {
                self.send(json!({"op":"stop"}));
            } else {
                self.fl.paused_in_place = false;
                self.position = self.range.map_or(0, |r| r[0]);
                self.fl.play_origin = self.position;
            }
        }
        x += 34.;
        let repeat = Toggle::new(ph::REPEAT, self.repeat).probe("repeat").show(
            ui,
            Id::new("repeat"),
            rect(x, one.top() + 3., 28., 26.),
        );
        if repeat.hovered() {
            self.hint("Repeat the song or the range");
        }
        if repeat.clicked() {
            self.repeat = !self.repeat;
            if self.playing && !self.playing_file {
                self.send(json!({"op":"repeat","repeat":self.repeat}));
            }
        }
        x += 36.;
        self.tempo_control(ui, s, rect(x, one.top() + 3., 78., 26.));
        x += 86.;
        // FL Studio's clock: click toggles M:S:CS and BAR:BEAT:STEP.
        let face = rect(x, one.top() + 2., 124., 28.);
        let clock_resp = target(ui, face, "clock-toggle");
        if clock_resp.clicked() {
            self.fl.clock_bars = !self.fl.clock_bars;
        }
        if clock_resp.hovered() {
            self.hint("Click to toggle M:S:CS and Bar:Beat:Step");
        }
        p.block(face, 4, rgb(0x141518));
        p.outline(face, 4, rgb(0x3a3c43));
        let frame = self.position;
        let (clock_str, unit_str) = if self.fl.clock_bars {
            match &s.pages {
                Some(d) => (fl::clock_bars_text(&d.clock, s.meter, frame), "BAR:B:S"),
                None => (fl::clock(frame, s.rate), "M:S:CS"),
            }
        } else {
            (fl::clock(frame, s.rate), "M:S:CS")
        };
        p.text(
            pos2(face.left() + 10., face.center().y + 1.),
            Align2::LEFT_CENTER,
            clock_str,
            FontId::proportional(20.),
            rgb(0xdfe4e8),
        );
        p.text(
            pos2(face.right() - 5., face.top() + 6.),
            Align2::RIGHT_CENTER,
            unit_str,
            FontId::proportional(8.),
            QUIET,
        );
        self.pages.probe("clock", face.center());
        // The song's name, as FL Studio shows its project's (with * when unsaved).
        let title = if self.dirty() {
            format!("{}*", s.title)
        } else {
            s.title.clone()
        };
        p.with_clip_rect(rect(
            face.right() + 16.,
            one.top(),
            r.right() - face.right() - 28.,
            32.,
        ))
        .bold(
            pos2(r.right() - 12., one.center().y),
            Align2::RIGHT_CENTER,
            &title,
            14.,
            QUIET,
        );
        // The hint bar sits under the menu.
        let hints = rect(6., two.top() + 2., 366., 28.);
        p.block(hints, 4, rgb(0x1a1b1e));
        p.outline(hints, 4, rgb(0x2e3035));
        self.pages.probe("hint-bar", hints.center());
        if !self.pages.failed.is_empty()
            && target(ui, hints, "edit-error")
                .on_hover_text(&self.pages.failed)
                .clicked()
        {
            self.dialog = Dialog::Recovery;
        }
        let x = hints.right();
        let snap_rect = rect(x + 10., two.top() + 3., 92., 26.);
        self.global_snap_selector(ui, snap_rect);
    }

    fn global_snap_selector(&mut self, ui: &mut Ui, r: Rect) {
        const SNAPS: [&str; 7] = [
            "Line", "Cell", "(none)", "1/4 beat", "1/2 beat", "Beat", "Bar",
        ];
        let resp = target(ui, r, "global-snap");
        let p = ui.painter().clone();
        p.block(r, 3, if resp.hovered() { LINE } else { rgb(0x2b2c31) });
        p.outline(r, 3, rgb(0x3a3c43));
        let label = SNAPS.get(self.fl.global_snap).copied().unwrap_or("Line");
        p.label(
            pos2(r.left() + 12., r.center().y),
            Align2::CENTER_CENTER,
            ph::MAGNET,
            13.,
            rgb(0xc8d0d6),
        );
        p.text(
            pos2(r.left() + 24., r.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.5),
            WHITE,
        );
        if resp.hovered() {
            self.hint(format!("Global snap to grid: {label}"));
        }
        let popup = Id::new("global-snap-popup");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        popup_below_widget(ui, popup, &resp, PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(110.);
            for (i, name) in SNAPS.iter().enumerate() {
                if ui
                    .selectable_label(self.fl.global_snap == i, *name)
                    .clicked()
                {
                    self.fl.global_snap = i;
                }
            }
        });
    }

    /// A marker at the song position, named as FL Studio numbers them.
    fn add_marker(&mut self, d: &Pages) {
        let beat = d.clock.display_beat(self.position).unwrap_or_default();
        let tick = (beat * philoop_music::playlist::PPQ as f64).round().max(0.) as u64;
        let name = (1..)
            .map(|n| format!("Marker {n}"))
            .find(|n| !d.playlist.markers.contains_key(n))
            .unwrap();
        self.fl_edit(
            json!({"op":"arrange","edits":[{"path":["playlist","markers",name],"value":tick}]}),
        );
    }

    /// The items of one main menu.
    fn menu(&mut self, title: &str, ui: &mut Ui, s: &Song) {
        let pages = s.pages.as_ref();
        let command = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let keys = |key: &str| format!("{command}+{key}");
        match title {
            "FILE" => {
                if item(ui, &mut self.pages, "new", "New", &keys("N")) {
                    self.new_song();
                }
                if item(ui, &mut self.pages, "open", "Open…", &keys("O")) {
                    self.open();
                }
                ui.separator();
                if item(ui, &mut self.pages, "save", "Save", &keys("S")) {
                    self.save_song(None);
                }
                if item(ui, &mut self.pages, "save-as", "Save as…", &keys("Shift+S")) {
                    self.save_as(s);
                }
                if item(ui, &mut self.pages, "export", "Export WAV…", &keys("R")) {
                    self.export(s);
                }
                if item(ui, &mut self.pages, "copy-path", "Copy song path", "") {
                    self.copy_path(ui.ctx(), s);
                }
                if !self.unconfirmed.is_empty()
                    && item(
                        ui,
                        &mut self.pages,
                        "unconfirmed",
                        "Review unconfirmed edits…",
                        "",
                    )
                {
                    self.dialog = Dialog::Recovery;
                }
                // Like FL Studio, the song's newest backup, from a session
                // that ended without closing.
                let projects = self.projects.as_deref();
                let backup = philoop::untitled::backups_for(projects, self.saved_path.as_deref())
                    .and_then(|backups| philoop::untitled::last_backup(&backups, &s.title));
                let revert = "Revert to last backup";
                if item_if(ui, &mut self.pages, "revert", revert, "", backup.is_some()) {
                    if let Some(backup) = backup {
                        self.revert(backup);
                    }
                }
                ui.separator();
                if item(ui, &mut self.pages, "close", "Close", "") {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            }
            "EDIT" => {
                let (undo, redo) = (self.pages.can_reverse(true), self.pages.can_reverse(false));
                if item_if(ui, &mut self.pages, "undo", "Undo", &keys("Z"), undo) {
                    self.send(json!({"op":"undo"}));
                }
                if item_if(ui, &mut self.pages, "redo", "Redo", &keys("Y"), redo) {
                    self.send(json!({"op":"redo"}));
                }
            }
            "ADD" => {
                let Some(d) = pages else { return };
                let instruments = ui.menu_button("Instrument track", |ui| {
                    if item(ui, &mut self.pages, "instrument-Sampler", "Sampler", "") {
                        self.fl_edit_later(json!({"op":"add_track","kind":"instrument"}));
                    }
                    for (name, path) in self.fl.browser.pact_instruments() {
                        if item(
                            ui,
                            &mut self.pages,
                            &format!("instrument-{name}"),
                            &name,
                            "",
                        ) {
                            self.fl_edit_later(
                                json!({"op":"add_track","kind":"instrument","pact_file":path}),
                            );
                        }
                    }
                });
                self.pages
                    .probe("item-instrument-track", instruments.response.rect.center());
                if item(ui, &mut self.pages, "audio-track", "Audio track", "") {
                    self.fl_edit_later(json!({"op":"add_track","kind":"audio"}));
                }
                if item(ui, &mut self.pages, "bus", "Bus", "") {
                    self.fl_edit_later(json!({"op":"add_track","kind":"bus"}));
                }
                if item(ui, &mut self.pages, "marker", "Marker", "") {
                    self.add_marker(d);
                }
            }
            "VIEW" => {
                if item(ui, &mut self.pages, "view-Browser", "Browser", BROWSER_KEY) {
                    self.toggle_browser();
                }
                for (pane, name, key) in [
                    (Pane::Mixer, "Mixer", "F9"),
                    (Pane::PianoRoll, "Piano roll", "F7"),
                ] {
                    if item(ui, &mut self.pages, &format!("view-{name}"), name, key) {
                        self.toggle_pane(pane);
                    }
                }
                ui.separator();
                if item(ui, &mut self.pages, "close-all", "Close all", "F12") {
                    self.fl.windows.close_all();
                    self.remember_layout();
                }
                if item(ui, &mut self.pages, "default-layout", "Default layout", "") {
                    self.default_layout();
                }
            }
            "OPTIONS" => {
                if item(
                    ui,
                    &mut self.pages,
                    "project-settings",
                    "Project settings",
                    "",
                ) {
                    self.dialog = Dialog::Settings;
                }
                let mut left_resize = self.fl.allow_left_resize;
                if ui
                    .checkbox(&mut left_resize, "Allow resizing from left")
                    .on_hover_text("Ctrl+Alt+Home")
                    .clicked()
                {
                    self.fl.allow_left_resize = left_resize;
                    ui.close_menu();
                }
                if item(ui, &mut self.pages, "harness", "Choose harness", "") {
                    self.scan_harnesses();
                    self.dialog = Dialog::Harness;
                }
            }
            "HELP" if item(ui, &mut self.pages, "about", "About Philoop", "") => {
                self.dialog = Dialog::About;
            }
            _ => {}
        }
    }

    /// The hint bar: what is under the mouse, else the status.
    pub(super) fn hint_bar(&mut self, ui: &mut Ui) {
        let r = rect(14., 34., 352., 28.);
        let failed = !self.pages.failed.is_empty();
        let text = self
            .fl
            .hint
            .as_deref()
            .unwrap_or_else(|| self.display_status());
        ui.painter().with_clip_rect(r).text(
            pos2(r.left(), r.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(13.),
            if failed && self.fl.hint.is_none() {
                ACCENT
            } else {
                rgb(0xb2b4be)
            },
        );
    }
}
