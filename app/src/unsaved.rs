use super::*;
#[cfg(not(test))]
use philoop::untitled;
use std::path::Path;

pub(super) enum SaveRequest {
    Save(Option<Next>),
    SaveAs(Option<Next>),
}

pub(super) struct SongSave(Value);

impl SongSave {
    pub(super) fn into_value(self) -> Value {
        self.0
    }
}

impl Studio {
    pub fn dirty(&self) -> bool {
        let Some(song) = &self.song else {
            return false;
        };
        self.pages.saves.active() || self.saved_digest.as_deref() != Some(song.digest.as_str())
    }

    pub fn new_song(&mut self) {
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::New);
            return;
        }
        self.create_untitled();
    }

    fn create_untitled(&mut self) {
        if self.playing() {
            self.stop();
        }
        if self.switch_blocked() {
            self.dialog = Dialog::Error(
                "Finish the edit and wait for it to save before starting a new song.".into(),
            );
            return;
        }
        self.dispatch(json!({"op":"new","playlist":true,"untitled":true}));
    }

    pub(crate) fn revert(&mut self, backup: PathBuf) {
        if self.playing() {
            self.dialog = Dialog::Error("Stop playback before changing songs.".into());
            return;
        }
        let title = self
            .song
            .as_ref()
            .map_or(philoop::untitled::NAME, |s| s.title.as_str());
        let song = json!({"title":title,"saved_path":self.saved_path});
        self.send(json!({"op":"open","path":backup,"revert":song}));
    }

    pub(crate) fn ask_to_save(&mut self, cmd: &Value) -> bool {
        if !matches!(cmd["op"].as_str(), Some("new" | "open")) {
            return false;
        }
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::Send(cmd.clone()));
            return true;
        }
        false
    }

    pub(crate) fn answer(&mut self, next: Next, save: bool) {
        if save {
            return self.save_song(Some(next));
        }
        match next {
            Next::Close => {
                self.cleanup_working();
                self.force_close = true;
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Next::New => self.create_untitled(),
            Next::Send(cmd) => self.dispatch(cmd),
        }
    }

    pub(crate) fn proceed(&mut self, next: Next) {
        match next {
            Next::Close => {
                self.cleanup_working();
                self.force_close = true;
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Next::New => self.create_untitled(),
            Next::Send(cmd) => self.dispatch(cmd),
        }
    }

    /// Save the open song. Keys arrive while egui holds its input, so the
    /// save (and any file dialog) waits for the end of the frame.
    pub(crate) fn save_song(&mut self, then: Option<Next>) {
        self.save_request = Some(SaveRequest::Save(then));
    }

    pub(crate) fn save_song_as(&mut self, then: Option<Next>) {
        self.save_request = Some(SaveRequest::SaveAs(then));
    }

    pub(crate) fn save_requested(&mut self) {
        if let Some(request) = self.save_request.take() {
            self.save_now(request);
        }
    }

    fn pick_save_path(&mut self, song: &Song) -> Option<PathBuf> {
        let first = self.saved_path.is_none();
        #[cfg(not(test))]
        let picked = {
            let start = match self.saved_path.as_deref() {
                Some(saved) => saved.parent().map(Path::to_owned),
                None => self
                    .projects
                    .clone()
                    .filter(|projects| std::fs::create_dir_all(projects).is_ok()),
            };
            let mut dialog = match start {
                Some(dir) => rfd::FileDialog::new().set_directory(dir),
                None => rfd::FileDialog::new(),
            };
            dialog = dialog
                .set_title(if first { "Save song" } else { "Save song as" })
                .add_filter("Philoop song", &[philoop::EXTENSION])
                .set_file_name(if first {
                    format!("{}.{}", untitled::NAME, philoop::EXTENSION)
                } else {
                    format!("{} copy.{}", song.title, philoop::EXTENSION)
                });
            dialog.save_file()
        };
        #[cfg(test)]
        let (_, picked) = (song, self.probes.save_path.take());
        let mut path = picked?;
        if !philoop::is_song_path(&path) {
            path.as_mut_os_string()
                .push(format!(".{}", philoop::EXTENSION));
        }
        Some(if first {
            philoop::untitled::song_path(&path)
        } else {
            path
        })
    }

    fn save_now(&mut self, request: SaveRequest) {
        let Some(song) = self.song.clone() else {
            return;
        };
        if self.agent.running {
            self.dialog = Dialog::Error("Stop the agent request before saving the song.".into());
            return;
        }
        if self.pending()
            || self.gesture.is_some()
            || self.exporting
            || self.saving
            || self.reloading
            || self.opening()
        {
            self.dialog = Dialog::Error(
                "Wait for the edit to finish saving, then save the song again.".into(),
            );
            return;
        }
        let (path, overwrite, then) = match (request, &self.saved_path) {
            (SaveRequest::Save(then), Some(path)) => (path.clone(), true, then),
            (SaveRequest::Save(then) | SaveRequest::SaveAs(then), _) => {
                let Some(dest) = self.pick_save_path(&song) else {
                    return;
                };
                (dest, false, then)
            }
        };
        self.saving = true;
        self.after_save = then;
        self.status = "Saving song…".into();
        if let Err(e) = self.submit_save(&song, &path, overwrite) {
            self.saving = false;
            self.after_save = None;
            self.status = "Save song failed".into();
            self.dialog = Dialog::Error(e.to_string());
        }
    }

    fn submit_save(&mut self, song: &Song, path: &Path, overwrite: bool) -> std::io::Result<()> {
        self.bridge.save(SongSave(json!({
            "op": "save_song",
            "path": path,
            "overwrite": overwrite,
            "digest": song.digest,
            "token": song.token,
        })))
    }

    #[cfg(test)]
    pub(super) fn queue_save_as_for_test(&mut self, path: &Path) {
        self.submit_save(&self.song.clone().unwrap(), path, false)
            .unwrap();
    }

    pub(crate) fn cleanup_working(&mut self) {
        self.stop_transport();
        if let Some(control) = self.control.take() {
            control.close();
        }
        self.working.take();
    }
}
