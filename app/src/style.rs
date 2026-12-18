use eframe::egui::*;
use egui_phosphor::regular as ph;

pub const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
pub const BG: Color32 = rgb(0x16171a);
pub const PANEL: Color32 = rgb(0x202125);
pub const HEADER: Color32 = rgb(0x242529);
pub const LINE: Color32 = rgb(0x333439);
pub const QUIET: Color32 = rgb(0x9799a2);
pub const WHITE: Color32 = rgb(0xf0f0f3);
pub const ACCENT: Color32 = rgb(0xff7952);
pub const DARK: Color32 = rgb(0x161619);
pub const COLORS: [Color32; 8] = [
    rgb(0xff9368),
    rgb(0xb399fa),
    rgb(0x60d2b5),
    rgb(0x73b7fa),
    rgb(0xeebc62),
    rgb(0xf28eb4),
    rgb(0xbada7a),
    rgb(0x87d1de),
];

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    if let Some(win) = std::env::var_os("WINDIR") {
        let dir = std::path::Path::new(&win).join("Fonts");
        for (name, family) in [
            ("segoeui.ttf", FontFamily::Proportional),
            ("seguisb.ttf", FontFamily::Name("strong".into())),
            ("consola.ttf", FontFamily::Monospace),
        ] {
            if let Ok(bytes) = std::fs::read(dir.join(name)) {
                fonts
                    .font_data
                    .insert(name.into(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, name.into());
            }
        }
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let normal = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .entry(FontFamily::Name("strong".into()))
        .or_default()
        .extend(normal);
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    style.visuals = Visuals::dark();
    style.visuals.panel_fill = PANEL;
    style.visuals.window_fill = HEADER;
    style.visuals.extreme_bg_color = BG;
    style.visuals.selection.bg_fill = rgb(0xa54425);
    style.visuals.widgets.active.bg_stroke = Stroke::new(1_f32, ACCENT);
    style.visuals.widgets.inactive.weak_bg_fill = rgb(0x37393f);
    style.visuals.override_text_color = Some(WHITE);
    style.spacing.interact_size.y = 30.;
    style.spacing.item_spacing = vec2(9., 9.);
    style.spacing.button_padding = vec2(13., 5.);
    style.spacing.window_margin = Margin::same(18);
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(14.));
    style.text_styles.insert(TextStyle::Button, strong(14.));
    style.text_styles.insert(TextStyle::Heading, strong(19.));
    ctx.set_style(style);
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.), h.max(0.)))
}

pub trait Draw {
    fn block(&self, rect: Rect, radius: u8, color: Color32);
    fn rule(&self, a: Pos2, b: Pos2, color: Color32);
    fn label(&self, at: Pos2, align: Align2, text: &str, size: f32, color: Color32);
    fn bold(&self, at: Pos2, align: Align2, text: &str, size: f32, color: Color32);
    fn outline(&self, r: Rect, radius: u8, color: Color32);
}
impl Draw for Painter {
    fn block(&self, r: Rect, radius: u8, color: Color32) {
        self.rect_filled(r, radius, color);
    }
    fn rule(&self, a: Pos2, b: Pos2, color: Color32) {
        self.line_segment([a, b], Stroke::new(1_f32, color));
    }
    fn label(&self, at: Pos2, align: Align2, text: &str, size: f32, color: Color32) {
        self.text(at, align, text, FontId::proportional(size), color);
    }
    fn bold(&self, at: Pos2, align: Align2, text: &str, size: f32, color: Color32) {
        self.text(at, align, text, strong(size), color);
    }
    fn outline(&self, r: Rect, radius: u8, color: Color32) {
        self.rect_stroke(r, radius, Stroke::new(1_f32, color), StrokeKind::Inside);
    }
}

pub fn blend(a: Color32, b: Color32, amount: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * amount) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

pub fn target(ui: &Ui, r: Rect, id: impl std::hash::Hash) -> Response {
    ui.interact(r, ui.make_persistent_id(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}

pub fn button(ui: &Ui, r: Rect, glyph: &str, title: &str, primary: bool) -> bool {
    let response = target(ui, r, (title, glyph, r.min.x as i32, r.min.y as i32));
    let p = ui.painter();
    let bg = if primary { ACCENT } else { rgb(0x2e2f34) };
    let ink = if primary { DARK } else { WHITE };
    p.block(
        r,
        7,
        if response.hovered() {
            blend(bg, WHITE, 0.1)
        } else {
            bg
        },
    );
    if !primary {
        p.outline(r, 7, rgb(0x414248));
    }
    let width = p.layout_no_wrap(title.into(), strong(14.), ink).size().x;
    let offset = if glyph.is_empty() { 0. } else { 23. };
    let x = r.center().x - (width + offset) / 2.;
    p.label(pos2(x, r.center().y), Align2::LEFT_CENTER, glyph, 18., ink);
    p.bold(
        pos2(x + offset, r.center().y),
        Align2::LEFT_CENTER,
        title,
        14.,
        ink,
    );
    response.clicked()
}

pub fn tool(ui: &Ui, at: Pos2, glyph: &str, tip: &str, active: bool) -> bool {
    let r = Rect::from_center_size(at, vec2(31., 31.));
    let response = target(ui, r, (tip, at.x as i32, at.y as i32)).on_hover_text(tip);
    let p = ui.painter();
    if active {
        p.block(r, 6, rgb(0x49312b));
    } else if response.hovered() {
        p.block(r, 6, LINE);
    }
    p.label(
        at,
        Align2::CENTER_CENTER,
        glyph,
        19.,
        if active { ACCENT } else { rgb(0xd5d5db) },
    );
    response.clicked()
}

pub fn icon(i: usize, instrument: bool) -> &'static str {
    if !instrument {
        return if i == 4 {
            ph::VINYL_RECORD
        } else {
            ph::WAVEFORM
        };
    }
    match i % 4 {
        0 => ph::PIANO_KEYS,
        1 => ph::WAVES,
        2 => ph::WAVE_SINE,
        _ => ph::WAVE_SAWTOOTH,
    }
}

pub fn logo(p: &Painter, at: Pos2) {
    for (i, height) in [10., 22., 32., 17., 25.].iter().enumerate() {
        let off = [0., -1., 0., 3., -2.][i];
        p.block(
            rect(at.x + i as f32 * 6., at.y - height / 2. + off, 4., *height),
            2,
            ACCENT,
        );
    }
}

pub fn db(gain: f32) -> String {
    if gain <= 0.00001 {
        "−∞ dB".into()
    } else {
        format!("{:0.1} dB", gain.log10() * 20.)
    }
}

/// Note names as in FL Studio, where middle C (MIDI 60) is C5. DAWs
/// disagree here, and Philoop follows FL Studio.
pub fn note_name(pitch: i32) -> String {
    let name = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ][pitch as usize % 12];
    format!("{name}{}", pitch / 12)
}
