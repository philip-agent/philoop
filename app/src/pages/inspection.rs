//! A sound inspection can wait for a save, then for the authoring worker.
//! Keep its destination through both waits and through the delivery frame.
use super::*;
use uuid::Uuid;

pub(super) struct Inspection {
    workspace: PathBuf,
    track: String,
    read: Option<Read>,
}

struct Read {
    id: String,
    token: String,
    reply: Option<Result<Value, String>>,
}

impl Studio {
    pub(crate) fn inspect_sound(&mut self, song: &Song) {
        if song.pages.is_none() {
            self.send(json!({"op":"source"}));
            return;
        }
        self.pages.inspection = Some(Inspection {
            workspace: song.workspace.clone(),
            track: song.tracks[self.track(song)].id.clone(),
            read: None,
        });
    }

    pub(super) fn defer_inspection(&mut self) {
        if let Some(request) = &mut self.pages.inspection {
            if request.read.take().is_some() {
                self.bench.cancel_read();
            }
        }
    }

    pub(crate) fn cancel_inspection(&mut self) {
        self.defer_inspection();
        self.pages.inspection = None;
    }

    // Bridge accounting is complete even for an obsolete read. Do not
    // consume the next request, its busy flag or its diagnostic.
    pub(crate) fn inspection_reply(&mut self, ev: Event) {
        let Some(read) = self.pages.inspection.as_mut().and_then(|i| i.read.as_mut()) else {
            return;
        };
        if ev.inspection_id.as_ref() != Some(&read.id) {
            return;
        }
        read.reply = Some(match ev.studio_error.or(ev.error) {
            Some(error) => Err(error),
            None => ev
                .studio
                .filter(|data| data["token"] == read.token && data["sources"].is_array())
                .ok_or_else(|| "Could not verify the sound source. Inspect it again.".into()),
        });
    }

    // Input is processed after worker replies. A track switch, a held
    // gesture or Close in that very frame must win over opening a panel.
    pub(crate) fn finish_inspection(&mut self, ctx: &Context) {
        let paused = self.editing_paused();
        let pending = self.pending();
        let strip = self.song.as_ref().map(|s| self.track(s));
        let Some(request) = &mut self.pages.inspection else {
            return;
        };
        let (Some(song), Some(strip)) = (&self.song, strip) else {
            self.cancel_inspection();
            return;
        };
        if request.workspace != song.workspace
            || request.track != song.tracks[strip].id
            || request.read.as_ref().is_some_and(|r| r.token != song.token)
            || paused
            || self.reloading
            || self.pages.needs_refresh
            || self.control.as_ref().is_none_or(|c| c.blocked)
            || ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape))
        {
            self.cancel_inspection();
            return;
        }
        if ctx.input(|i| i.pointer.any_down()) || self.gesture.is_some() {
            return;
        }
        let Some(read) = &mut request.read else {
            if !pending {
                let id = Uuid::new_v4().to_string();
                request.read = Some(Read {
                    id: id.clone(),
                    token: song.token.clone(),
                    reply: None,
                });
                self.send(json!({"op":"source","inspection_id":id}));
                if !self.bench.busy {
                    self.cancel_inspection();
                }
            }
            return;
        };
        let Some(reply) = read.reply.take() else {
            return;
        };
        self.pages.inspection = None;
        match reply {
            Ok(data) => {
                self.bench.receive(data, &song.tracks[strip]);
                self.dialog = Dialog::Sources;
            }
            Err(error) => {
                self.bench.cancel_read();
                self.failures.unseen = true;
                self.dialog = Dialog::Error(format!("Could not load sound source. {error}"));
            }
        }
        ctx.request_repaint();
    }
}
