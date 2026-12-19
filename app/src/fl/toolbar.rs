//! FL Studio's toolbar: the main menu and the transport on the first row,
//! the hint bar, the window buttons and the pattern selector on the second.
use super::*;
use crate::controls::{MenuBar, PatSong, Toggle};
use egui_phosphor::regular as ph;

const MENUS: [&str; 7] = ["FILE", "EDIT", "ADD", "PATTERNS", "VIEW", "OPTIONS", "HELP"];

/// The voices of ADD › Channel, as `add_channel` takes them: Philoop's
/// empty Sampler, the four Starter instruments and the synthetic drums.
pub(super) const VOICES: [(&str, &str, Option<&str>); 8] = [
    ("Sampler", "sampler", None),
    ("Glass Keys", "instrument", Some("Glass Keys")),
    ("Velvet Pad", "instrument", Some("Velvet Pad")),
    ("Sub Bass", "instrument", Some("Sub Bass")),
    ("Ripple Arp", "instrument", Some("Ripple Arp")),
    ("Kick", "sampler", Some("Kick")),
    ("Snare", "sampler", Some("Snare")),
    ("Hat", "sampler", Some("Hat")),
];

/// The windows the toolbar's buttons and VIEW toggle, with their keys.
const WINDOWS: [(Win, &str, &str, &str); 5] = [
    (Win::Playlist, "Playlist", ph::ROWS, "F5"),
    (Win::ChannelRack, "Channel rack", ph::DOTS_NINE, "F6"),
    (Win::PianoRoll, "Piano roll", ph::PIANO_KEYS, "F7"),
    (Win::Mixer, "Mixer", ph::FADERS, "F9"),
    (Win::Agent, "Agent", ph::CHAT_CIRCLE_DOTS, ""),
];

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
        let switch = PatSong::new(self.fl.mode == Mode::Pattern)
            .probe("patsong")
            .show(ui, Id::new("patsong"), rect(x, one.top() + 1., 36., 30.));
        if switch.response.hovered() {
            self.hint("Pattern or song mode   L");
        }
        if switch.switch {
            self.switch_mode();
        }
        match switch.open {
            Some(controls::Half::Pat) => self.open_window(Win::ChannelRack),
            Some(controls::Half::Song) => self.open_window(Win::Playlist),
            None => {}
        }
        x += 42.;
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
                self.loop_frame = 0;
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
            if self.playing && !self.playing_file && self.looping.is_none() {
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
        let frame = if self.looping.is_some() {
            self.loop_frame
        } else {
            self.position
        };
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
        // The song's name, as FL Studio shows its project's.
        p.with_clip_rect(rect(
            face.right() + 16.,
            one.top(),
            r.right() - face.right() - 28.,
            32.,
        ))
        .bold(
            pos2(r.right() - 12., one.center().y),
            Align2::RIGHT_CENTER,
            &s.title,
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
        // The window buttons, lit while their window shows.
        let mut x = hints.right() + 10.;
        for (win, name, glyph, key) in WINDOWS {
            let visible = self.fl.windows.is_visible(&win);
            let response = Toggle::new(glyph, visible)
                .probe(&format!("button-{name}"))
                .show(
                    ui,
                    Id::new(("window-button", name)),
                    rect(x, two.top() + 3., 30., 26.),
                );
            if response.hovered() {
                self.hint(if key.is_empty() {
                    name.to_string()
                } else {
                    format!("{name}   {key}")
                });
            }
            if response.clicked() {
                self.toggle_window(win);
            }
            x += 32.;
        }
        let pat_rect = rect(x + 10., two.top() + 3., 200., 26.);
        self.pattern_selector(ui, s, pat_rect);
        // Global snap selector (magnet), beside the pattern selector.
        let snap_rect = rect(pat_rect.right() + 10., two.top() + 3., 92., 26.);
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

    /// FL Studio's pattern selector: a menu of the patterns, the current
    /// one's name and + for the next empty pattern.
    fn pattern_selector(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        let Some(d) = &s.pages else {
            return;
        };
        let p = ui.painter().clone();
        let arrow = Rect::from_min_size(r.min, vec2(20., r.height()));
        let plus = Rect::from_min_max(pos2(r.right() - 22., r.top()), r.max);
        let name = Rect::from_min_max(
            pos2(arrow.right() + 2., r.top()),
            pos2(plus.left() - 2., r.bottom()),
        );
        let opener = target(ui, arrow, "pattern-menu");
        self.pages.probe("pattern-menu", arrow.center());
        p.block(
            arrow,
            3,
            if opener.hovered() {
                LINE
            } else {
                rgb(0x2b2c31)
            },
        );
        let c = arrow.center();
        p.add(Shape::convex_polygon(
            vec![c + vec2(-3., -5.), c + vec2(4., 0.), c + vec2(-3., 5.)],
            WHITE,
            Stroke::NONE,
        ));
        let popup = Id::new("pattern-picker");
        if opener.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        if opener.hovered() {
            self.hint("Choose the current pattern");
        }
        let mut picked = None;
        popup_below_widget(ui, popup, &opener, PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(180.);
            let s = ui.spacing_mut();
            s.interact_size.y = 22.;
            s.item_spacing.y = 0.;
            for row in &d.view.patterns {
                let chosen = ui.selectable_label(row.id == self.fl.pattern, &row.name);
                self.pages
                    .probe(&format!("pattern-item-{}", row.id), chosen.rect.center());
                if chosen.clicked() {
                    picked = Some(row.id.clone());
                }
            }
        });
        if let Some(id) = picked {
            self.select_pattern(&id);
        }
        let name_resp = target(ui, name, "pattern-name");
        if name_resp.hovered() {
            self.hint("Current pattern (wheel to switch)");
            let wheel = ui.input(|i| i.raw_scroll_delta.y);
            if wheel != 0. && d.view.patterns.len() > 1 {
                if let Some(pos) = d.view.patterns.iter().position(|r| r.id == self.fl.pattern) {
                    let next = if wheel > 0. {
                        pos.saturating_sub(1)
                    } else {
                        (pos + 1).min(d.view.patterns.len() - 1)
                    };
                    if next != pos {
                        let id = d.view.patterns[next].id.clone();
                        self.select_pattern(&id);
                    }
                }
                ui.input_mut(|i| {
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.smooth_scroll_delta = Vec2::ZERO;
                });
            }
        }
        p.block(name, 3, rgb(0xc2d1d8));
        p.with_clip_rect(name.shrink(2.)).text(
            pos2(name.right() - 8., name.center().y),
            Align2::RIGHT_CENTER,
            fl::pattern_name(d, &self.fl.pattern),
            FontId::proportional(15.),
            rgb(0x1c265f),
        );
        self.pages.probe("pattern-name", name.center());
        let add = target(ui, plus, "pattern-plus");
        self.pages.probe("pattern-plus", plus.center());
        p.block(plus, 3, if add.hovered() { LINE } else { rgb(0x2b2c31) });
        p.label(plus.center(), Align2::CENTER_CENTER, ph::PLUS, 14., WHITE);
        if add.hovered() {
            self.hint("Add the next empty pattern");
        }
        if add.clicked() {
            self.new_pattern(d);
        }
    }

    /// The next empty pattern, as FL Studio's + and PATTERNS › New make it,
    /// becomes the current one.
    pub(crate) fn new_pattern(&mut self, d: &Pages) {
        let mut cmd = json!({"op":"new_pattern"});
        if let Ok(id) = philoop::ArrangementEdit::plan(&d.score, &d.clock, &cmd).map(|plan| plan.id)
        {
            cmd["id"] = json!(id);
        }
        let before = self.pages.saves.count();
        self.fl_edit(cmd.clone());
        if self.pages.saves.count() > before {
            if let Some(id) = cmd["id"].as_str() {
                self.select_pattern(id);
            }
        }
    }

    /// FL Studio's Clone, which makes the copy current.
    pub(crate) fn clone_pattern(&mut self, d: &Pages) {
        let mut cmd = json!({"op":"clone_pattern","pattern":self.fl.pattern});
        if let Ok(id) = philoop::ArrangementEdit::plan(&d.score, &d.clock, &cmd).map(|plan| plan.id)
        {
            cmd["id"] = json!(id);
        }
        let before = self.pages.saves.count();
        self.fl_edit(cmd.clone());
        if self.pages.saves.count() > before {
            if let Some(id) = cmd["id"].as_str() {
                self.select_pattern(id);
            }
        }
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
                if item(ui, &mut self.pages, "demo", "Open demo song", "") {
                    let demo = json!({"op":"demo","playlist":true});
                    // Rehearsals make the demo in their own folder, never in
                    // Philoop's home.
                    #[cfg(test)]
                    let demo = self.probes.demo_path.take().map_or(demo, |path| {
                        json!({"op":"new","demo":true,"playlist":true,"bpm":120,"path":path})
                    });
                    self.send(demo);
                }
                ui.separator();
                if item(ui, &mut self.pages, "save", "Save", &keys("S")) {
                    self.publish(s);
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
                ui.separator();
                let takes = ui.menu_button("Takes", |ui| self.takes_menu(ui, s));
                self.pages.probe("item-takes", takes.response.rect.center());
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
                let mut chosen = None;
                let channel = ui.menu_button("Channel", |ui| {
                    for (name, kind, voice) in VOICES {
                        if item(ui, &mut self.pages, &format!("channel-{name}"), name, "") {
                            chosen = Some((kind, voice));
                        }
                    }
                });
                self.pages
                    .probe("item-channel", channel.response.rect.center());
                if let Some((kind, voice)) = chosen {
                    let mut cmd = json!({"op":"add_channel","kind":kind});
                    if let Some(voice) = voice {
                        cmd["voice"] = json!(voice);
                    }
                    if let Some(group) = self.fl.rack.filter.custom_group() {
                        cmd["group"] = json!(group);
                    }
                    self.fl_edit_later(cmd);
                }
                if let Some(d) = pages {
                    if item(ui, &mut self.pages, "add-pattern", "Pattern", "") {
                        self.new_pattern(d);
                    }
                    if item(ui, &mut self.pages, "marker", "Marker", "") {
                        self.add_marker(d);
                    }
                }
            }
            "PATTERNS" => {
                let Some(d) = pages else {
                    return;
                };
                let some = self.current_pattern().is_some();
                if item(ui, &mut self.pages, "pattern-new", "New", "F4") {
                    self.new_pattern(d);
                }
                if item_if(
                    ui,
                    &mut self.pages,
                    "pattern-clone",
                    "Clone",
                    &keys("Shift+C"),
                    some,
                ) {
                    self.clone_pattern(d);
                }
                let can_split = some
                    && d.view
                        .patterns
                        .iter()
                        .find(|p| p.id == self.fl.pattern)
                        .is_some_and(|p| p.channels.len() >= 2);
                if item_if(
                    ui,
                    &mut self.pages,
                    "pattern-split",
                    "Split by channel",
                    "",
                    can_split,
                ) {
                    self.fl_edit(json!({"op":"split_pattern","pattern":self.fl.pattern}));
                }
                if item_if(ui, &mut self.pages, "pattern-rename", "Rename", "F2", some) {
                    self.rename_pattern(d);
                }
                if item_if(ui, &mut self.pages, "pattern-delete", "Delete", "", some) {
                    self.fl_edit(json!({"op":"delete_pattern","pattern":self.fl.pattern}));
                }
            }
            "VIEW" => {
                for (win, name, _, key) in WINDOWS {
                    if item(ui, &mut self.pages, &format!("view-{name}"), name, key) {
                        self.toggle_window(win);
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
                let mut into = false;
                let arrange = ui.menu_button("Arrange windows", |ui| {
                    into = item(ui, &mut self.pages, "into-workspace", "Into workspace", "");
                });
                self.pages
                    .probe("item-arrange", arrange.response.rect.center());
                if into {
                    self.fl.windows.arrange_into_workspace();
                    self.remember_layout();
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
                let ready = !self.playing && !self.pending() && !self.agent.running;
                if item_if(
                    ui,
                    &mut self.pages,
                    "sound-source",
                    "Sound source and controls…",
                    "",
                    ready,
                ) {
                    self.inspect_sound(s);
                }
                for (op, key, label, target) in [
                    (
                        "processor_undo",
                        "sound-undo",
                        "Undo sound change",
                        self.bench.undo.clone(),
                    ),
                    (
                        "processor_redo",
                        "sound-redo",
                        "Redo sound change",
                        self.bench.redo.clone(),
                    ),
                ] {
                    if target.is_some() && item_if(ui, &mut self.pages, key, label, "", ready) {
                        self.send(json!({"op":op,"target":target}));
                    }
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

    /// FILE › Takes: today's take actions, and Follow Agent in an agent's
    /// take.
    fn takes_menu(&mut self, ui: &mut Ui, s: &Song) {
        ui.set_min_width(260.);
        ui.strong(&s.title);
        if item(ui, &mut self.pages, "new-take", "New take…", "") {
            self.new_take(s);
        }
        let links = s.links.as_array().into_iter().flatten();
        if !links.clone().any(|l| l["role"] == "main")
            && item(
                ui,
                &mut self.pages,
                "paired",
                "Protect main + start paired takes",
                "",
            )
        {
            if self.playing {
                self.stop();
            }
            self.send(json!({"op":"fork","paired":true}));
        }
        if fl::agent_workspace(s) {
            let mut on = self.fl.following;
            let follow = ui
                .checkbox(&mut on, "Follow Agent")
                .on_hover_text("Follow the window and playhead the agent shares. A click in the workspace pauses it. Space plays the confirmed take.");
            self.pages.probe("item-follow", follow.rect.center());
            if follow.clicked() {
                self.fl.following = on;
                ui.close_menu();
            }
        }
        for link in s.links.as_array().into_iter().flatten() {
            let Some(name) = link["name"].as_str() else {
                continue;
            };
            let label = if link["role"] == "main" {
                "Review main"
            } else if link["child"] == true {
                "Listen / edit"
            } else {
                "Return to parent"
            };
            if item(
                ui,
                &mut self.pages,
                &format!("take-{name}"),
                &format!("{label} · {name}"),
                "",
            ) {
                if self.playing {
                    self.stop();
                }
                self.send(json!({"op":"open","take":true,"path":s.workspace.with_file_name(name),"identity":link["identity"]}));
            }
            if link["child"] == true
                && item(
                    ui,
                    &mut self.pages,
                    &format!("compare-{name}"),
                    &format!("Compare · {name}"),
                    "",
                )
            {
                self.send(json!({"op":"compare_take","name":name,"identity":link["identity"]}));
            }
        }
    }

    /// PATTERNS › Rename and F2: the current pattern's name in a dialog.
    pub(crate) fn rename_pattern(&mut self, d: &Pages) {
        if self.current_pattern().is_none() {
            return;
        }
        self.name = fl::pattern_name(d, &self.fl.pattern).into();
        self.fl.rename.focus = true;
        self.dialog = Dialog::Rename;
    }

    /// The hint bar: what is under the mouse, else the status.
    pub(super) fn hint_bar(&mut self, ui: &mut Ui, s: &Song) {
        let r = rect(14., 34., 352., 28.);
        let following = self
            .fl
            .agent_frame
            .filter(|_| self.fl.following)
            .map(|f| format!("Following the agent   {}", fl::clock(f, s.rate)));
        let failed = !self.pages.failed.is_empty();
        let text = self
            .fl
            .hint
            .clone()
            .or(following)
            .unwrap_or_else(|| self.display_status().to_owned());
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
