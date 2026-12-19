//! The untitled song, as in FL Studio. Philoop starts with one and New
//! makes another, with no questions first. Before an edited untitled song
//! goes, Philoop asks whether to save it. One without edits goes quietly.
use super::*;
use philoop::untitled;
use std::path::Path;

impl Studio {
    /// Like FL Studio's New: a new untitled song at once. An edited
    /// untitled song asks to be saved first.
    pub fn new_song(&mut self) {
        if let Some(folder) = self.untitled.clone() {
            if untitled::edited(&folder) {
                self.dialog = Dialog::Unsaved(Next::New);
                return;
            }
            self.discard = Some(folder);
        }
        self.create_untitled();
    }

    /// Open a new untitled song in a folder of its own.
    fn create_untitled(&mut self) {
        if self.playing {
            self.stop();
        }
        let refused = if self.switch_blocked() {
            "Finish the edit and wait for it to save before starting a new song.".into()
        } else if let Some(home) = self.home.clone() {
            match new_untitled(&home) {
                Ok((folder, cmd)) => {
                    self.creating = Some(folder);
                    return self.dispatch(cmd);
                }
                Err(e) => format!("Could not start a new song. {e:#}"),
            }
        } else {
            "Set PHILOOP_HOME to a writable folder for new songs.".into()
        };
        self.discard = None;
        self.dialog = Dialog::Error(refused);
    }

    /// Before another song replaces an edited untitled song, ask whether to
    /// save it. Returns whether the request waits for that answer. An
    /// untitled song without edits goes once the other song opens. Its own
    /// takes stay in its folder and open as usual.
    pub(crate) fn ask_to_save(&mut self, cmd: &Value) -> bool {
        let Some(folder) = self.untitled.clone() else {
            return false;
        };
        if !matches!(cmd["op"].as_str(), Some("new" | "open" | "demo")) {
            return false;
        }
        let path = cmd["path"].as_str().map(Path::new);
        if path
            .and_then(Path::parent)
            .and_then(|dir| dir.canonicalize().ok())
            .is_some_and(|dir| dir == folder)
        {
            return false;
        }
        if untitled::edited(&folder) {
            self.dialog = Dialog::Unsaved(Next::Send(cmd.clone()));
            return true;
        }
        self.discard = Some(folder);
        false
    }

    /// The answer to "Save changes to Untitled?". Cancel leaves everything.
    pub(crate) fn answer(&mut self, next: Next, save: bool) {
        let Some(folder) = self.untitled.clone() else {
            return self.proceed(next);
        };
        if save {
            return self.save_untitled(Some(next));
        }
        match next {
            Next::Close => {
                self.discard_now(&folder);
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Next::New => {
                self.discard = Some(folder);
                self.create_untitled();
            }
            Next::Send(cmd) => {
                self.discard = Some(folder);
                self.dispatch(cmd);
            }
        }
    }

    /// Go on with what waited for the untitled song to be saved.
    pub(crate) fn proceed(&mut self, next: Next) {
        match next {
            Next::Close => self.ctx.send_viewport_cmd(ViewportCommand::Close),
            Next::New => self.new_song(),
            Next::Send(cmd) => self.send(cmd),
        }
    }

    /// The first Save of an untitled song, as in FL Studio: choose its name
    /// and folder. Its session closes while its files move, and it opens
    /// again in its new place. Keys arrive while egui holds its input, so
    /// the save waits for the end of the frame, where nothing is held.
    pub(crate) fn save_untitled(&mut self, then: Option<Next>) {
        self.save_request = Some(then);
    }

    /// Save the untitled song as asked in this frame.
    pub(crate) fn save_requested(&mut self) {
        if let Some(then) = self.save_request.take() {
            self.save_now(then);
        }
    }

    fn save_now(&mut self, then: Option<Next>) {
        let (Some(folder), Some(song)) = (self.untitled.clone(), self.song.clone()) else {
            return;
        };
        if self.agent.running {
            self.dialog = Dialog::Error("Stop the agent request before saving the song.".into());
            return;
        }
        if self.playing {
            self.stop();
        }
        if self.switch_blocked() || self.exporting {
            self.dialog = Dialog::Error(
                "Wait for the edit to finish saving, then save the song again.".into(),
            );
            return;
        }
        #[cfg(not(test))]
        let path = rfd::FileDialog::new()
            .set_title("Save song")
            .add_filter("Philoop song", &["sqlite"])
            .set_file_name(format!("{}.sqlite", untitled::NAME))
            .save_file();
        #[cfg(test)]
        let path = self.probes.save_path.take();
        let Some(mut path) = path else {
            return;
        };
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sqlite"))
        {
            path.as_mut_os_string().push(".sqlite");
        }
        self.remember_navigation();
        if let Some(control) = self.control.take() {
            control.close();
        }
        self.after_save = then;
        self.dispatch(
            json!({"op":"save_untitled","folder":folder,"workspace":song.workspace,"path":path}),
        );
    }

    /// Close an untitled song's session and delete its folder, for a song
    /// without edits or after Don't save.
    pub(crate) fn discard_now(&mut self, folder: &Path) {
        self.stop_transport();
        if let Some(control) = self.control.take() {
            control.close();
        }
        self.remove_untitled(folder);
        self.untitled = None;
    }

    pub(crate) fn remove_untitled(&mut self, folder: &Path) {
        let Some(home) = &self.home else {
            return;
        };
        if let Err(e) = untitled::discard(home, folder) {
            self.status = format!("Could not remove the untitled song. {e:#}");
        }
    }

    /// Follow the untitled song as a song opens. A take of it is still the
    /// untitled song. Another song replaces it. An untitled song left with
    /// Don't save or without edits goes, and so does a new one that never
    /// opened.
    pub(crate) fn follow_untitled(&mut self, workspace: &Path) {
        let here = |folder: &PathBuf| workspace.parent() == Some(folder.as_path());
        let creating = self.creating.take();
        let previous = self.untitled.take();
        self.untitled = creating.clone().filter(here).or(previous.filter(here));
        if let Some(folder) = creating.filter(|f| !here(f)) {
            self.remove_untitled(&folder);
        }
        if let Some(folder) = self.discard.take().filter(|f| !here(f)) {
            // Its session lets go of the files first.
            if let Some(control) = self.control.take() {
                control.close();
            }
            self.remove_untitled(&folder);
        }
    }

    /// After a save moved the untitled song, what the desktop keeps for each
    /// take follows it, so its view, sound panel and conversation carry on.
    pub(crate) fn relocate(&mut self, moved: &[(PathBuf, PathBuf)]) {
        let to = |path: &Path| {
            moved
                .iter()
                .find(|(from, _)| from == path)
                .map(|(_, to)| to.clone())
        };
        for (from, dest) in moved {
            if let Some(view) = self.navigation.remove(from) {
                self.navigation.insert(dest.clone(), view);
            }
            if let Some(bench) = self.benches.remove(from) {
                self.benches.insert(dest.clone(), bench);
            }
            if let Some(journal) = self.journals.remove(from) {
                self.journals.insert(dest.clone(), journal);
            }
        }
        for take in &mut self.takes {
            if let Some(dest) = to(take) {
                *take = dest;
            }
        }
        self.agent.relocate(to);
        if let Some(song) = self.song.as_mut().and_then(Arc::get_mut) {
            if let Some(dest) = to(&song.workspace) {
                song.workspace = dest;
            }
        }
    }
}
