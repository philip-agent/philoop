//! A Playlist song's editor state: the edit queue, the Undo history, and
//! sound inspections. FL Studio's windows show the song and make its edits.
//! Philoop remains the only owner of the music.
use super::*;
mod inspection;
mod saves;

#[derive(Default)]
pub struct Editor {
    pub(crate) saves: saves::Saves,
    pub(crate) failed: String,
    pub(crate) needs_refresh: bool,
    inspection: Option<inspection::Inspection>,
    undo: Vec<String>,
    redo: Vec<String>,
    gesture_epoch: u64,
    pressed: Option<u64>,
    #[cfg(test)]
    pub probes: std::collections::HashMap<String, Pos2>,
}

impl Editor {
    pub(crate) fn inspecting(&self) -> bool {
        self.inspection.is_some()
    }
    pub(super) fn cancel_drag(&mut self) {
        self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
    }
    /// Notes which version a press began on, so a click never applies to
    /// music first seen on its release.
    pub(crate) fn track_press(&mut self, ctx: &Context) {
        ctx.input(|i| {
            if i.pointer.any_pressed() {
                self.pressed = Some(self.gesture_epoch);
            } else if !i.pointer.any_down() && !i.pointer.any_released() {
                self.pressed = None;
            }
        });
    }
    pub fn restore_history(&mut self, undo: Vec<String>, redo: Vec<String>) {
        self.undo = undo;
        self.redo = redo;
    }
    pub fn history(&self, undo: bool) -> Option<String> {
        if undo {
            self.undo.last()
        } else {
            self.redo.last()
        }
        .cloned()
    }
    pub fn record(&mut self, v: &Value) {
        if v["reversible"] != true || v["base"] == v["token"] {
            return;
        }
        let Some(token) = v["token"].as_str() else {
            return;
        };
        philoop_music::advance_history(
            &mut self.undo,
            &mut self.redo,
            token.into(),
            v["target"].as_str(),
        );
    }
    /// Where tests find a control or a menu item. Outside tests it does
    /// nothing.
    pub(crate) fn probe(&mut self, _key: &str, _pos: Pos2) {
        #[cfg(test)]
        self.probes.insert(_key.into(), _pos);
    }
}

impl Studio {
    pub(super) fn page_write(&mut self, cmd: Value) {
        // Ordinary buttons and toggles can keep their widget ID across
        // refreshes. Never apply a click to music first seen on release.
        if self
            .pages
            .pressed
            .is_some_and(|epoch| epoch != self.pages.gesture_epoch)
        {
            self.status = "Edit cancelled. Try again on the current version.".into();
            return;
        }
        self.queue_page(cmd);
    }
}
