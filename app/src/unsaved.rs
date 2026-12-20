//! Explicit Save / Save as… and unsaved-change prompts, like FL Studio.
//! Every open desktop song edits an isolated working copy so the saved song
//! on disk stays untouched until the musician saves.
use super::*;
#[cfg(not(test))]
use philoop::untitled;
use std::path::Path;

fn same_path(saved: &Path, dest: &Path) -> bool {
    if let Ok(canonical) = dest.canonicalize() {
        return canonical == saved;
    }
    let Some(name) = dest.file_name() else {
        return false;
    };
    let parent = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    parent
        .canonicalize()
        .is_ok_and(|dir| dir.join(name) == saved)
}

impl Studio {
    /// Whether the open song has changes that have not been saved to disk.
    pub fn dirty(&self) -> bool {
        let Some(song) = &self.song else {
            return false;
        };
        self.pages.saves.active() || self.saved_digest.as_deref() != Some(song.digest.as_str())
    }

    /// Like FL Studio's New: a new untitled song at once. Any song with
    /// unsaved changes asks to be saved first.
    pub fn new_song(&mut self) {
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::New);
            return;
        }
        self.create_untitled();
    }

    /// Open a new untitled song in an isolated working folder.
    fn create_untitled(&mut self) {
        if self.playing {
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

    /// Like FL Studio's FILE › Revert to last backup: the open song's newest
    /// backup takes its place, keeping its title and file, with its changes
    /// unsaved. Unsaved changes of the open song ask to be saved first.
    pub(crate) fn revert(&mut self, backup: PathBuf) {
        if self.playing {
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

    /// Before another song replaces a song with unsaved changes, ask whether
    /// to save it. Returns whether the request waits for that answer.
    pub(crate) fn ask_to_save(&mut self, cmd: &Value) -> bool {
        if !matches!(cmd["op"].as_str(), Some("new" | "open" | "demo")) {
            return false;
        }
        if self.dirty() {
            self.dialog = Dialog::Unsaved(Next::Send(cmd.clone()));
            return true;
        }
        false
    }

    /// The answer to "Save changes to <title>?". Cancel leaves everything.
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

    /// Go on with what waited for Save to finish.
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
        self.save_request = Some((then, false));
    }

    /// Save a standalone copy under a new name, as FILE › Save as….
    pub(crate) fn save_song_as(&mut self, then: Option<Next>) {
        self.save_request = Some((then, true));
    }

    /// Run any Save or Save as… requested in this frame.
    pub(crate) fn save_requested(&mut self) {
        if let Some((then, force_prompt)) = self.save_request.take() {
            self.save_now(then, force_prompt);
        }
    }

    /// Like FL Studio, a song's first save starts in the Projects folder and
    /// gives the song a folder of its own. Later saves as a copy start in
    /// the song's folder and go where the musician chooses.
    fn pick_save_path(&mut self, song: &Song, copy: bool) -> Option<PathBuf> {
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
                .set_title(if copy { "Save song as" } else { "Save song" })
                .add_filter("Philoop song", &[philoop::EXTENSION])
                .set_file_name(if copy {
                    format!("{} copy.{}", song.title, philoop::EXTENSION)
                } else {
                    format!("{}.{}", untitled::NAME, philoop::EXTENSION)
                });
            dialog.save_file()
        };
        #[cfg(test)]
        let (_, _, picked) = (song, copy, self.probes.save_path.take());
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

    fn save_now(&mut self, then: Option<Next>, force_prompt: bool) {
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
        let (path, overwrite) = if !force_prompt {
            if let Some(dest) = self.saved_path.clone() {
                (dest, true)
            } else {
                let Some(dest) = self.pick_save_path(&song, false) else {
                    return;
                };
                (dest, false)
            }
        } else {
            let Some(dest) = self.pick_save_path(&song, self.saved_path.is_some()) else {
                return;
            };
            let overwrite = self
                .saved_path
                .as_ref()
                .is_some_and(|saved| same_path(saved, &dest));
            (dest, overwrite)
        };
        self.saving = true;
        self.after_save = then;
        self.status = "Saving song…".into();
        self.dispatch(json!({
            "op": "save_song",
            "path": path,
            "overwrite": overwrite,
            "digest": song.digest,
        }));
    }

    /// Close the playback session and delete the current working copy.
    pub(crate) fn cleanup_working(&mut self) {
        self.stop_transport();
        if let Some(control) = self.control.take() {
            control.close();
        }
        self.working.take();
    }
}
