//! A Playlist song's editor state: the edit queue, the Undo history, take
//! comparisons and sound inspections. FL Studio's windows show the song
//! and make its edits. Philoop remains the only owner of the music.
use super::*;
mod alternatives;
mod inspection;
mod saves;

/// Where the musician was in a take, kept while another take is open.
pub(super) struct Navigation {
    token: String,
    range: Option<[u64; 2]>,
    position: u64,
    order: Vec<String>,
}

#[derive(Default)]
pub struct Editor {
    comp: Option<alternatives::Comparison>,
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
    pub(super) fn remember_navigation(&mut self) {
        let Some(s) = self.song.as_ref().filter(|s| s.pages.is_some()) else {
            return;
        };
        self.navigation.insert(
            s.workspace.clone(),
            Navigation {
                token: s.token.clone(),
                range: self.range,
                position: self.position,
                order: self.order.clone(),
            },
        );
    }

    pub(super) fn restore_navigation(&mut self, s: &Song) {
        if s.pages.is_none() {
            return;
        }
        let Some(nav) = self
            .navigation
            .remove(&s.workspace)
            .filter(|n| n.token == s.token)
        else {
            if fl::agent_workspace(s)
                || s.links
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|l| l["role"] == "main")
            {
                self.range = None;
                self.position = 0;
                self.order.clear();
            }
            return;
        };
        self.position = nav.position;
        self.range = nav.range;
        self.order = nav.order;
    }
}
