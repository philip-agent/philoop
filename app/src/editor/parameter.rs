use super::*;
use crate::controls::Knob;
use philoop_music::playlist::{
    DEFAULT_EQ_HZ, DEFAULT_EQ_WIDTH, EQ_MAX_DB, EQ_MAX_HZ, EQ_MIN_HZ, MAX_VOLUME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EqField {
    Db,
    Hz,
    Width,
}

impl EqField {
    fn key(self) -> &'static str {
        match self {
            Self::Db => "db",
            Self::Hz => "hz",
            Self::Width => "width",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Parameter {
    Gain(String),
    Pan(String),
    Separation(String),
    Send(String, String),
    Mix(String),
    Eq(String, usize, EqField),
}

#[derive(Debug)]
pub(crate) struct Gesture {
    id: String,
    target: Parameter,
    value: f64,
}

#[cfg(test)]
impl Gesture {
    pub(crate) fn held(&self) -> (&Parameter, f64) {
        (&self.target, self.value)
    }
}

pub(crate) struct Ride(Value);

impl Ride {
    pub(crate) fn settle() -> Self {
        Self(json!({"op":"ride","phase":"settle"}))
    }

    pub(crate) fn reject() -> Self {
        Self(json!({"op":"ride","phase":"reject"}))
    }

    pub(crate) fn into_value(self) -> Value {
        self.0
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Control<'a> {
    target: &'a Parameter,
    value: f64,
}

impl Control<'_> {
    pub(crate) fn edit(self) -> Value {
        self.target.edit(self.value)
    }

    pub(crate) fn release(self) -> Ride {
        Ride(self.target.ride("release", self.value))
    }

    pub(crate) fn reject_raw(command: &Value) -> anyhow::Result<()> {
        let has = |key: &str| command.get(key).is_some();
        let mixer = match command["op"].as_str() {
            Some("track") => has("gain") || has("pan") || has("stereo_sep"),
            Some("send") => has("gain"),
            Some("track_eq") => has("db") || has("hz") || has("width") || has("eq"),
            Some("effect_mix") => true,
            Some("arrange") => command["edits"].as_array().is_some_and(|edits| {
                edits.iter().any(|edit| {
                    let path = &edit["path"];
                    match path[0].as_str() {
                        Some("tracks") => matches!(
                            path[2].as_str(),
                            None | Some("gain" | "pan" | "stereo_sep" | "eq" | "sends")
                        ),
                        Some("playlist") => {
                            path[1].is_null()
                                || (path[1] == "fx" && (path[3].is_null() || path[3] == "mix"))
                        }
                        _ => false,
                    }
                })
            }),
            _ => false,
        };
        anyhow::ensure!(!mixer, "Use a mixer Parameter to change a live control");
        Ok(())
    }
}

impl Parameter {
    fn path(&self) -> Value {
        match self {
            Self::Gain(track) => json!(["tracks", track, "gain"]),
            Self::Pan(track) => json!(["tracks", track, "pan"]),
            Self::Separation(track) => json!(["tracks", track, "stereo_sep"]),
            Self::Send(track, bus) => json!(["tracks", track, "sends", bus]),
            Self::Mix(effect) => json!(["playlist", "fx", effect, "mix"]),
            Self::Eq(track, band, field) => {
                json!(["tracks", track, "eq", band.to_string(), field.key()])
            }
        }
    }

    fn edit(&self, value: f64) -> Value {
        match self {
            Self::Gain(track) => json!({"op":"track","track":track,"gain":value}),
            Self::Pan(track) => json!({"op":"track","track":track,"pan":value}),
            Self::Separation(track) => json!({"op":"track","track":track,"stereo_sep":value}),
            Self::Send(track, bus) => json!({"op":"send","track":track,"to":bus,"gain":value}),
            Self::Mix(effect) => json!({"op":"effect_mix","effect":effect,"mix":value}),
            Self::Eq(track, band, field) => {
                json!({"op":"track_eq","track":track,"band":band,(field.key()):value})
            }
        }
    }

    fn scale(&self) -> Scale {
        match self {
            Self::Gain(_) | Self::Send(..) => Scale::new(0., MAX_VOLUME, 1., Unit::Gain),
            Self::Pan(_) | Self::Separation(_) => Scale::new(-1., 1., 0., Unit::Percent),
            Self::Mix(_) => Scale::new(0., 1., 1., Unit::Percent),
            Self::Eq(_, _, EqField::Db) => Scale::new(-EQ_MAX_DB, EQ_MAX_DB, 0., Unit::Db),
            Self::Eq(_, band, EqField::Hz) => {
                Scale::new(EQ_MIN_HZ, EQ_MAX_HZ, DEFAULT_EQ_HZ[*band], Unit::Hz)
            }
            Self::Eq(_, _, EqField::Width) => Scale::new(0., 1., DEFAULT_EQ_WIDTH, Unit::Percent),
        }
    }

    pub(super) fn knob<'a>(&self, label: &'a str, value: f64) -> Knob<'a> {
        let scale = self.scale();
        let level = || Knob::level(label, value, scale.min..=scale.max, scale.default);
        match self {
            Self::Pan(_) => Knob::pan(label, value),
            Self::Separation(_) => Knob::stereo_sep(label, value),
            Self::Eq(_, _, EqField::Hz) => Knob::eq_freq(label, value, scale.default),
            Self::Eq(_, _, EqField::Db) => level().format(controls::eq_db_text),
            Self::Gain(_) | Self::Send(..) => level().format(|v| db(v as f32)),
            Self::Mix(_) | Self::Eq(_, _, EqField::Width) => level(),
        }
    }

    fn ride(&self, phase: &str, value: f64) -> Value {
        json!({"op":"ride","phase":phase,"edits":[{"path":self.path(),"value":value}]})
    }

    fn control(&self, value: f64) -> Option<Control<'_>> {
        value.is_finite().then(|| Control {
            target: self,
            value: self.scale().clamp(value),
        })
    }

    pub(crate) fn hold(&self, studio: &mut Studio, value: f64) {
        if studio.reloading || studio.pages.needs_refresh || studio.suppressed || studio.opening() {
            return;
        }
        let Some(control) = self.control(value) else {
            studio.cancel_preview();
            return;
        };
        let value = control.value;
        let id = match &mut studio.gesture {
            Some(held) if held.target == *self => {
                if held.value == value {
                    return;
                }
                held.value = value;
                &held.id
            }
            previous => {
                &previous
                    .insert(Gesture {
                        id: uuid::Uuid::new_v4().to_string(),
                        target: self.clone(),
                        value,
                    })
                    .id
            }
        };
        let mut cmd = self.ride("hold", value);
        cmd["gesture"] = json!(id);
        cmd["preview"] = json!(true);
        studio.send_ride(Ride(cmd));
    }

    pub(crate) fn finish(&self, studio: &mut Studio, initial: f64, value: f64) -> bool {
        let changed = self.control(value).filter(|c| {
            (c.value - initial).abs() >= 1e-9
                && studio
                    .gesture
                    .as_ref()
                    .is_none_or(|held| held.target == *self)
        });
        let Some(control) = changed else {
            studio.cancel_preview();
            return false;
        };
        studio.edit(Edit::Control(control))
    }

    pub(super) fn show(&self, studio: &mut Studio, ui: &mut Ui, label: &str, live: Live) {
        if let Some(hint) = live.hint {
            studio.hint(hint);
        }
        if live.cancel {
            studio.cancel_preview();
        } else if live.commit {
            self.finish(studio, live.initial, live.value);
        } else if live.changed {
            self.hold(studio, live.value);
        }
        let popup = live.response.id.with("val-menu");
        if live.menu {
            ui.memory_mut(|m| m.open_popup(popup));
        }
        popup_below_widget(
            ui,
            popup,
            &live.response,
            PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(136.);
                if ui.button("Reset").clicked() {
                    self.finish(studio, live.initial, self.scale().default);
                }
                if ui.button("Copy value").clicked() {
                    studio.editor.clipboard.value = Some(live.value);
                }
                let copied = studio.editor.clipboard.value;
                if ui
                    .add_enabled(copied.is_some(), Button::new("Paste value"))
                    .clicked()
                {
                    if let Some(value) = copied {
                        self.finish(studio, live.initial, value);
                    }
                }
                if ui.button("Type in value…").clicked() {
                    studio.editor.type_value =
                        Some(TypeValue::new(self.clone(), label, live.value));
                }
            },
        );
    }
}

enum Unit {
    Gain,
    Percent,
    Db,
    Hz,
}

struct Scale {
    min: f64,
    max: f64,
    default: f64,
    unit: Unit,
}

impl Scale {
    fn new(min: f64, max: f64, default: f64, unit: Unit) -> Self {
        Self {
            min,
            max,
            default,
            unit,
        }
    }

    fn clamp(&self, value: f64) -> f64 {
        value.clamp(self.min, self.max)
    }

    fn text(&self, value: f64) -> String {
        match self.unit {
            Unit::Percent => format!("{:.1}", value * 100.),
            _ => format!("{value:.3}"),
        }
    }

    fn parse(&self, text: &str) -> Option<f64> {
        let text = text.trim().to_ascii_lowercase();
        let number = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        let value = match self.unit {
            Unit::Gain => match text.strip_suffix("db") {
                Some(db) => 10.0_f64.powf(number(db)? / 20.0),
                None => number(&text)?,
            },
            Unit::Percent => number(text.strip_suffix('%').unwrap_or(&text))? / 100.,
            Unit::Db => number(text.strip_suffix("db").unwrap_or(&text))?,
            Unit::Hz => number(text.strip_suffix("hz").unwrap_or(&text))?,
        };
        value.is_finite().then_some(self.clamp(value))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TypeValue {
    target: Parameter,
    initial: f64,
    label: String,
    text: String,
    focus: bool,
}

impl TypeValue {
    pub(crate) fn new(target: Parameter, label: &str, initial: f64) -> Self {
        Self {
            text: target.scale().text(initial),
            target,
            initial,
            label: label.to_owned(),
            focus: true,
        }
    }

    pub(super) fn exists(&self, d: &Pages) -> bool {
        match &self.target {
            Parameter::Send(track, bus) => d.score["tracks"][track]["sends"].get(bus).is_some(),
            Parameter::Mix(effect) => d.score["effects"].get(effect).is_some(),
            Parameter::Gain(track)
            | Parameter::Pan(track)
            | Parameter::Separation(track)
            | Parameter::Eq(track, ..) => {
                track == "backing" || d.score["tracks"].get(track).is_some()
            }
        }
    }
}

impl Studio {
    pub(crate) fn cancel_preview(&mut self) {
        if self.gesture.take().is_some() {
            self.send_ride(Ride(json!({"op":"ride","phase":"cancel"})));
        }
    }

    pub(super) fn effect_mix_control(
        &mut self,
        ui: &mut Ui,
        fx: &philoop::FxSlotView,
        label: &str,
        id: Id,
        probe: &str,
        rect: Rect,
    ) {
        let mix = Parameter::Mix(fx.id.clone());
        let live = mix.knob(label, fx.mix).probe(probe).show(ui, id, rect);
        mix.show(self, ui, label, live);
    }

    pub(super) fn show_type_value(&mut self, ctx: &Context) {
        let Some(dialog) = &mut self.editor.type_value else {
            return;
        };
        let mut close = false;
        let mut commit = None;
        let modal = crate::modal::Modal::new(
            Id::new("fl-type-value"),
            format!("Type in value — {}", dialog.label),
        )
        .min_width(240.)
        .show(ctx, |ui| {
            let resp = ui.add(TextEdit::singleline(&mut dialog.text).desired_width(180.));
            if dialog.focus {
                resp.request_focus();
                dialog.focus = false;
            }
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(6.);
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() || enter {
                    let scale = dialog.target.scale();
                    if dialog.text != scale.text(dialog.initial) {
                        commit = scale.parse(&dialog.text);
                    }
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close || modal.dismissed {
            let dialog = self.editor.type_value.take().unwrap();
            if let Some(value) = commit {
                dialog.target.finish(self, dialog.initial, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_units_determine_scale_and_clamping() {
        let gain = Parameter::Gain("kick".into()).scale();
        let db = Parameter::Eq("kick".into(), 0, EqField::Db).scale();
        let hz = Parameter::Eq("kick".into(), 1, EqField::Hz).scale();
        let pan = Parameter::Pan("kick".into()).scale();
        let mix = Parameter::Mix("colour".into()).scale();
        assert!((gain.parse("-6 dB").unwrap() - 0.501187).abs() < 1e-6);
        assert_eq!(db.parse("-6 dB"), Some(-6.));
        assert_eq!(hz.parse("1500 Hz"), Some(1500.));
        assert_eq!(hz.clamp(1.), EQ_MIN_HZ);
        assert_eq!(pan.parse("-35%"), Some(-0.35));
        assert_eq!(mix.parse("110"), Some(1.));
        assert_eq!(mix.parse("-6 dB"), None);
        assert_eq!(mix.parse("nan"), None);
    }

    #[test]
    fn a_ride_saves_as_the_matching_operation() {
        for (target, path, op) in [
            (
                Parameter::Gain("backing".into()),
                json!(["tracks", "backing", "gain"]),
                json!({"op":"track","track":"backing","gain":0.5}),
            ),
            (
                Parameter::Pan("keys".into()),
                json!(["tracks", "keys", "pan"]),
                json!({"op":"track","track":"keys","pan":0.5}),
            ),
            (
                Parameter::Separation("keys".into()),
                json!(["tracks", "keys", "stereo_sep"]),
                json!({"op":"track","track":"keys","stereo_sep":0.5}),
            ),
            (
                Parameter::Send("keys".into(), "room".into()),
                json!(["tracks", "keys", "sends", "room"]),
                json!({"op":"send","track":"keys","to":"room","gain":0.5}),
            ),
            (
                Parameter::Eq("keys".into(), 1, EqField::Db),
                json!(["tracks", "keys", "eq", "1", "db"]),
                json!({"op":"track_eq","track":"keys","band":1,"db":0.5}),
            ),
            (
                Parameter::Mix("verb".into()),
                json!(["playlist", "fx", "verb", "mix"]),
                json!({"op":"effect_mix","effect":"verb","mix":0.5}),
            ),
        ] {
            let control = target.control(0.5).unwrap();
            assert_eq!(control.edit(), op);
            assert_eq!(
                control.release().into_value(),
                json!({"op":"ride","phase":"release","edits":[{"path":path,"value":0.5}]})
            );
            assert!(Control::reject_raw(&op).is_err());
            assert!(Control::reject_raw(&json!({
                "op":"arrange","edits":[{"path":["clips","hit","gain"],"value":0.75},{"path":path,"value":0.5}]
            })).is_err());
        }
    }

    #[test]
    fn strip_and_eq_resets_are_distinct_from_live_control_changes() {
        for cmd in [
            json!({"op":"track","track":"keys","reset":true}),
            json!({"op":"track_eq","track":"keys","reset":true}),
            json!({"op":"send","track":"keys","to":"room","pre":true}),
            json!({"op":"arrange","edits":[
                {"path":["clips","hit","gain"],"value":0.75},
                {"path":["effects","boost","gain"],"value":1.5},
                {"path":["tracks","keys","mute"],"value":true}
            ]}),
        ] {
            Control::reject_raw(&cmd).unwrap();
        }
        for cmd in [
            json!({"op":"track_eq","track":"keys","eq":[]}),
            json!({"op":"track_eq","track":"keys","band":1,"hz":1000}),
            json!({"op":"track_eq","track":"keys","band":2,"width":0.2}),
            json!({"op":"arrange","edits":[{"path":["tracks","keys"],"value":{"pan":1}}]}),
            json!({"op":"arrange","edits":[{"path":["playlist","fx"],"value":{"room":{"mix":1}}}]}),
        ] {
            assert!(Control::reject_raw(&cmd).is_err(), "{cmd}");
        }
    }
}
