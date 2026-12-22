use super::*;
use philoop_music::playlist::Kind;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SEARCH: f32 = 38.;
const ROW: f32 = 24.;
const HEADING: f32 = 30.;
const COLUMN: f32 = 26.;
const GRAB: f32 = 4.;
const RAIL: f32 = 34.;
const WIDTH: f32 = 440.;
const SPLIT: f32 = 150.;
const LEAST: f32 = 300.;
const LEAST_SIDEBAR: f32 = 110.;
const LEAST_CONTENT: f32 = 180.;
const PREVIEW: Duration = Duration::from_secs(5);
const WALK: usize = 50_000;
const DEPTH: usize = 8;
const RESULTS: usize = 200;
const AUDIO: [&str; 5] = ["wav", "wave", "aif", "aiff", "aifc"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Label {
    Session,
    #[default]
    Instruments,
    Effects,
    Project,
    Folder(PathBuf),
}

fn categories() -> [(Label, &'static str, &'static str); 2] {
    [
        (Label::Instruments, "Instruments", ph::PIANO_KEYS),
        (Label::Effects, "Audio effects", ph::WAVEFORM),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Item {
    Sampler,
    PactInstrument(PathBuf),
    Effect(&'static str),
    PactEffect(PathBuf),
    Group(&'static str),
    Track(String),
    Sample(PathBuf),
    Folder(PathBuf),
    Change(usize, usize),
    Session(u64),
}

impl Item {
    pub(super) fn from_file(path: PathBuf) -> Option<Self> {
        if audio(&path) {
            Some(Self::Sample(path))
        } else if is_pact(&path) {
            let (_, instrument) = pact_meta(&path)?;
            Some(if instrument {
                Self::PactInstrument(path)
            } else {
                Self::PactEffect(path)
            })
        } else {
            None
        }
    }

    fn loads(&self) -> bool {
        matches!(
            self,
            Item::Sampler
                | Item::PactInstrument(_)
                | Item::Effect(_)
                | Item::PactEffect(_)
                | Item::Sample(_)
        )
    }
    fn probe(&self) -> String {
        match self {
            Item::Sampler => "browser-item-Sampler".into(),
            Item::Group(name) => format!("browser-item-{name}"),
            Item::Effect(kind) => format!("browser-item-{kind}"),
            Item::Track(id) => format!("browser-track-{id}"),
            Item::Sample(path)
            | Item::Folder(path)
            | Item::PactInstrument(path)
            | Item::PactEffect(path) => format!(
                "browser-item-{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            Item::Change(i, line) => format!("browser-change-{i}-{line}"),
            Item::Session(id) => format!("browser-found-session-{id}"),
        }
    }
}

struct Row {
    item: Item,
    name: String,
    glyph: &'static str,
    brand: Option<Option<String>>,
    depth: u8,
    open: Option<bool>,
    note: String,
    quiet: bool,
}

impl Row {
    fn new(item: Item, name: impl Into<String>, glyph: &'static str, depth: u8) -> Self {
        Self {
            item,
            name: name.into(),
            glyph,
            brand: None,
            depth,
            open: None,
            note: String::new(),
            quiet: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Size {
    Collapsed,
    Open(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Divider {
    Edge(f32, f32, Size),
    Split(f32, f32),
}

#[derive(Clone)]
struct IndexedFile {
    path: PathBuf,
    display: String,
    lower: String,
    kind: EntryKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Dir,
    Sample,
    PactInstrument,
    PactEffect,
}

#[derive(Default)]
struct Index {
    folders: Vec<PathBuf>,
    files: Arc<Mutex<Vec<IndexedFile>>>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

impl Index {
    fn of(&mut self, folders: &[PathBuf]) {
        if self.folders == folders {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        self.folders = folders.to_vec();
        self.stop = Arc::new(AtomicBool::new(false));
        self.done = Arc::new(AtomicBool::new(false));
        self.files = Arc::new(Mutex::new(vec![]));
        let (stop, files, done) = (self.stop.clone(), self.files.clone(), self.done.clone());
        let mut queue: std::collections::VecDeque<(PathBuf, usize)> =
            folders.iter().map(|f| (f.clone(), 0)).collect();
        let walk = move || {
            let mut seen = 0;
            let _done = Done(done);
            while let Some((dir, depth)) = queue.pop_front() {
                let Ok(entries) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if stop.load(Ordering::Relaxed) || seen >= WALK {
                        return;
                    }
                    seen += 1;
                    let path = entry.path();
                    match entry.file_type() {
                        Ok(t) if t.is_dir() && depth + 1 < DEPTH => {
                            queue.push_back((path, depth + 1))
                        }
                        Ok(t) if t.is_file() && audio(&path) => {
                            let display = stem(&path);
                            let lower = display.to_lowercase();
                            files.lock().unwrap().push(IndexedFile {
                                path,
                                display,
                                lower,
                                kind: EntryKind::Sample,
                            });
                        }
                        Ok(t) if t.is_file() && is_pact(&path) => {
                            if let Some((display, is_inst)) = pact_meta(&path) {
                                let lower = format!(
                                    "{} {}",
                                    display.to_lowercase(),
                                    stem(&path).to_lowercase()
                                );
                                files.lock().unwrap().push(IndexedFile {
                                    path,
                                    display,
                                    lower,
                                    kind: if is_inst {
                                        EntryKind::PactInstrument
                                    } else {
                                        EntryKind::PactEffect
                                    },
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("Philoop browser index".into())
            .spawn(walk)
        {
            eprintln!("Could not search the Places folders: {e}");
        }
    }

    fn reading(&self) -> bool {
        !self.folders.is_empty() && !self.done.load(Ordering::Relaxed)
    }

    fn find(&self, words: &str) -> Vec<IndexedFile> {
        let files = self.files.lock().unwrap();
        files
            .iter()
            .filter(|f| f.lower.contains(words))
            .take(RESULTS)
            .cloned()
            .collect()
    }

    fn pact_plugins(&self, kind: EntryKind) -> Vec<IndexedFile> {
        let files = self.files.lock().unwrap();
        let mut out: Vec<IndexedFile> = files.iter().filter(|f| f.kind == kind).cloned().collect();
        out.sort_by_key(|a| a.display.to_lowercase());
        out
    }
}

struct Done(Arc<AtomicBool>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(super) fn track_glyph(kind: Kind) -> &'static str {
    match kind {
        Kind::Instrument => ph::PIANO_KEYS,
        Kind::Audio => ph::WAVEFORM,
        Kind::Bus => ph::SLIDERS_HORIZONTAL,
    }
}

fn audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_pact(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pact"))
}

fn pact_meta(path: &Path) -> Option<(String, bool)> {
    #[derive(Deserialize)]
    struct PeekManifest {
        name: String,
        category: oac_spec::PluginCategory,
    }
    #[derive(Deserialize)]
    struct PeekBundle {
        manifest: PeekManifest,
    }
    use philoop_engine::pact::MAX_BUNDLE_BYTES;
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BUNDLE_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BUNDLE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_BUNDLE_BYTES {
        return None;
    }
    let peek: PeekBundle = serde_json::from_slice(&bytes).ok()?;
    Some((
        peek.manifest.name,
        peek.manifest.category == oac_spec::PluginCategory::Instrument,
    ))
}

fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn folder(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

struct Entry {
    kind: EntryKind,
    path: PathBuf,
    name: String,
}

fn listing(dir: &Path) -> Arc<Vec<Entry>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Arc::default();
    };
    let mut list: Vec<Entry> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let kind = e.file_type().ok()?;
            let hidden = path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'));
            if hidden {
                return None;
            }
            if kind.is_dir() {
                let name = folder(&path);
                Some(Entry {
                    kind: EntryKind::Dir,
                    path,
                    name,
                })
            } else if kind.is_file() && audio(&path) {
                let name = stem(&path);
                Some(Entry {
                    kind: EntryKind::Sample,
                    path,
                    name,
                })
            } else if kind.is_file() && is_pact(&path) {
                let (name, is_inst) = pact_meta(&path)?;
                Some(Entry {
                    kind: if is_inst {
                        EntryKind::PactInstrument
                    } else {
                        EntryKind::PactEffect
                    },
                    path,
                    name,
                })
            } else {
                None
            }
        })
        .collect();
    list.sort_by_key(|e| (e.kind != EntryKind::Dir, e.name.to_lowercase()));
    Arc::new(list)
}

fn scan_library(dir: &Path) -> Vec<IndexedFile> {
    if !dir.is_dir() {
        return vec![];
    }
    let mut out = vec![];
    let mut queue = std::collections::VecDeque::from([(dir.to_path_buf(), 0usize)]);
    let mut seen = 0usize;
    while let Some((cur, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            if seen >= WALK {
                break;
            }
            seen += 1;
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() && depth + 1 < DEPTH => queue.push_back((path, depth + 1)),
                Ok(t) if t.is_file() && is_pact(&path) => {
                    if let Some((display, is_inst)) = pact_meta(&path) {
                        let lower =
                            format!("{} {}", display.to_lowercase(), stem(&path).to_lowercase());
                        out.push(IndexedFile {
                            path,
                            display,
                            lower,
                            kind: if is_inst {
                                EntryKind::PactInstrument
                            } else {
                                EntryKind::PactEffect
                            },
                        });
                    }
                }
                _ => {}
            }
        }
    }
    out.sort_by_key(|f| f.display.to_lowercase());
    out
}

fn path_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

enum DropTarget {
    Playlist,
    Mixer,
    Instrument(String),
}

pub(crate) struct State {
    pub(crate) collapsed: bool,
    width: f32,
    alternate: Option<Size>,
    split: f32,
    pub(crate) label: Label,
    pub(crate) search: String,
    find: bool,
    pub(crate) folders: Vec<PathBuf>,
    unfolded: HashSet<Item>,
    listings: HashMap<PathBuf, Arc<Vec<Entry>>>,
    picked: Option<Item>,
    clicked: Option<(Item, f64)>,
    pub(crate) dragging: Option<(Item, String, &'static str)>,
    resizing: Option<Divider>,
    index: Index,
    library_dir: Option<PathBuf>,
    library_files: Vec<IndexedFile>,
    library_dirty: bool,
    preview: Option<Instant>,
    pub(crate) rect: Rect,
}

impl Default for State {
    fn default() -> Self {
        Self {
            collapsed: false,
            width: WIDTH,
            alternate: None,
            split: SPLIT,
            label: Label::Instruments,
            search: String::new(),
            find: false,
            folders: vec![],
            unfolded: ["Tracks", "Changes"].map(Item::Group).into(),
            listings: HashMap::new(),
            picked: None,
            clicked: None,
            dragging: None,
            resizing: None,
            index: Index::default(),
            library_dir: None,
            library_files: vec![],
            library_dirty: true,
            preview: None,
            rect: Rect::NOTHING,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    collapsed: bool,
    width: f32,
    #[serde(default)]
    alternate: Option<Size>,
    split: f32,
    folders: Vec<PathBuf>,
    #[serde(default)]
    label: Value,
}

impl State {
    pub(super) fn pact_instruments(&self) -> Vec<(String, PathBuf)> {
        self.plugins(EntryKind::PactInstrument)
            .map(|(f, _)| (f.display, f.path))
            .collect()
    }
    pub(crate) fn kept(&self) -> Value {
        serde_json::to_value(Kept {
            collapsed: self.collapsed,
            width: self.width,
            alternate: self.alternate,
            split: self.split,
            folders: self.folders.clone(),
            label: serde_json::to_value(&self.label).unwrap_or_default(),
        })
        .unwrap_or_default()
    }
    pub(crate) fn restore(&mut self, kept: &Value) {
        let hidden = kept["open"] == false;
        if let Ok(kept) = serde_json::from_value::<Kept>(kept.clone()) {
            self.collapsed = hidden || kept.collapsed;
            self.width = kept.width.max(LEAST);
            self.alternate = kept.alternate.map(|size| match size {
                Size::Collapsed => Size::Collapsed,
                Size::Open(w) => Size::Open(w.max(LEAST)),
            });
            self.split = kept.split.max(LEAST_SIDEBAR);
            self.folders = kept.folders;
            self.label = match serde_json::from_value::<Label>(kept.label) {
                Ok(Label::Session) | Err(_) => Label::Instruments,
                Ok(other) => other,
            };
        }
    }
    pub(crate) fn visible(&self) -> bool {
        !self.collapsed
    }
    pub(crate) fn width_in(&self, space: f32) -> f32 {
        if self.collapsed {
            RAIL
        } else {
            self.width.min(space * 0.5).max(LEAST.min(space * 0.5))
        }
    }
    pub(crate) fn shows_session(&self) -> bool {
        self.visible() && self.label == Label::Session && self.search.trim().is_empty()
    }
    pub(crate) fn default_layout(&mut self) {
        self.collapsed = false;
        self.width = WIDTH;
        self.alternate = None;
        self.split = SPLIT;
    }
    pub(crate) fn forget_song(&mut self) {
        self.picked = None;
        self.clicked = None;
        self.dragging = None;
        if self.label == Label::Session {
            self.label = Label::Instruments;
        }
    }
    pub(crate) fn refresh_library(&mut self) {
        self.library_dirty = true;
    }
    fn sync_library(&mut self, dir: Option<&Path>) {
        if self.library_dir.as_deref() != dir || self.library_dirty {
            self.library_dir = dir.map(Path::to_path_buf);
            self.library_dirty = false;
            self.library_files = dir.map(scan_library).unwrap_or_default();
        }
    }
    fn plugins(&self, kind: EntryKind) -> impl Iterator<Item = (IndexedFile, &'static str)> + '_ {
        let mut seen = HashSet::new();
        self.library_files
            .iter()
            .filter(move |f| f.kind == kind)
            .cloned()
            .map(|f| (f, "Library"))
            .chain(
                self.index
                    .pact_plugins(kind)
                    .into_iter()
                    .map(|f| (f, "PACT")),
            )
            .filter(move |(f, _)| seen.insert(path_key(&f.path)))
    }

    fn find_library(&self, words: &str) -> Vec<IndexedFile> {
        self.library_files
            .iter()
            .filter(|f| f.lower.contains(words))
            .take(RESULTS)
            .cloned()
            .collect()
    }
}

impl Studio {
    pub(crate) fn toggle_browser(&mut self) {
        self.editor.browser.collapsed = !self.editor.browser.collapsed;
        self.editor.browser.dragging = None;
        self.editor.browser.resizing = None;
        self.remember_browser();
    }

    pub(crate) fn find_in_browser(&mut self) {
        if !self.editor.browser.visible() {
            self.toggle_browser();
        }
        self.editor.browser.find = true;
    }

    pub(crate) fn remember_browser(&self) {
        self.remember("browser", self.editor.browser.kept());
    }

    pub(crate) fn browse(&mut self, label: Label) {
        if let Label::Folder(dir) = &label {
            self.editor
                .browser
                .listings
                .retain(|p, _| !p.starts_with(dir));
        }
        if matches!(label, Label::Instruments | Label::Effects) {
            self.editor.browser.refresh_library();
        }
        if label != self.editor.browser.label {
            self.editor.browser.label = label;
            self.editor.browser.picked = None;
            self.remember_browser();
        }
    }

    pub(crate) fn plugin_library_dir(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            self.home.as_ref().map(|h| h.join("Plugins"))
        }
        #[cfg(not(test))]
        {
            self.home
                .as_ref()
                .map(|h| h.join("Plugins"))
                .or_else(|| philoop::home().ok().map(|h| h.join("Plugins")))
        }
    }

    fn is_user_library_file(&self, path: &Path) -> bool {
        let Some(lib) = self.plugin_library_dir() else {
            return false;
        };
        if !is_pact(path) || !path.is_file() {
            return false;
        }
        match (lib.canonicalize(), path.canonicalize()) {
            (Ok(lib_canon), Ok(path_canon)) => path_canon.starts_with(&lib_canon),
            _ => false,
        }
    }

    pub(crate) fn show_session(&mut self, id: u64) {
        if let Some(e) = self.agent.show(id) {
            self.dialog = Dialog::Error(e);
        }
        self.editor.browser.search.clear();
        self.browse(Label::Session);
    }

    pub(crate) fn open_new_session(&mut self) {
        self.agent.prepare_new_session();
        if self.agent.catalog_empty() {
            self.scan_harnesses();
        }
        self.dialog = Dialog::NewSession;
    }

    pub(crate) fn create_session(
        &mut self,
        name: String,
        provider: Option<authoring_bridge::Provider>,
    ) {
        if let Some(e) = self.agent.finish_recording() {
            self.dialog = Dialog::Error(e);
        }
        self.agent.create_session(name, provider);
        self.editor.browser.search.clear();
        self.browse(Label::Session);
    }

    pub(crate) fn add_place(&mut self, dir: PathBuf) {
        if !self.editor.browser.folders.contains(&dir) {
            self.editor.browser.folders.push(dir.clone());
        }
        self.browse(Label::Folder(dir));
        self.remember_browser();
    }

    fn pick_place(&mut self) {
        #[cfg(not(test))]
        let dir = rfd::FileDialog::new()
            .set_title("Add a folder to Places")
            .pick_folder();
        #[cfg(test)]
        let dir = self.probes.folder_path.take();
        if let Some(dir) = dir {
            self.add_place(dir);
        }
    }

    pub(crate) fn remove_place(&mut self, dir: &Path) {
        self.editor.browser.folders.retain(|f| f != dir);
        if self.editor.browser.label == Label::Folder(dir.to_owned()) {
            self.browse(Label::Project);
        }
        self.remember_browser();
    }

    pub(super) fn browser(&mut self, ui: &mut Ui, s: &Song, d: &Pages, r: Rect) {
        self.editor.browser.rect = r;
        let lib_dir = self.plugin_library_dir();
        self.editor.browser.sync_library(lib_dir.as_deref());
        self.editor.browser.index.of(&self.editor.browser.folders);
        if self.editor.browser.collapsed {
            self.collapsed_rail(ui, r);
            self.browser_button(ui, r);
            return;
        }
        if self.editor.browser.label == Label::Session && self.agent.shown().is_none() {
            self.editor.browser.label = Label::Instruments;
        }
        let p = ui.painter().clone();
        p.block(r, 0, PANEL);
        self.browser_button(ui, r);
        self.search_bar(
            ui,
            rect(r.left() + RAIL - 6., r.top(), r.width() - RAIL + 6., SEARCH),
        );
        let below = r.top() + SEARCH;
        let split = self.editor.browser.split.clamp(
            LEAST_SIDEBAR,
            (r.width() - LEAST_CONTENT).max(LEAST_SIDEBAR),
        );
        let side = Rect::from_min_max(pos2(r.left(), below), pos2(r.left() + split, r.bottom()));
        let content = Rect::from_min_max(pos2(side.right() + 1., below), r.max);
        p.rule(
            pos2(r.left(), below - 0.5),
            pos2(r.right(), below - 0.5),
            LINE,
        );
        p.rule(side.right_top(), side.right_bottom(), LINE);
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            ui.set_clip_rect(side);
            self.sidebar(ui, side);
        });
        ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
            ui.set_clip_rect(content);
            self.content(ui, s, d, content);
        });
        self.dividers(ui, r, side.right());
        self.drag_onto_windows(ui, s, d);
    }

    fn browser_button(&mut self, ui: &mut Ui, r: Rect) {
        let c = r.min + vec2(RAIL / 2., SEARCH / 2.);
        let button = target(
            ui,
            Rect::from_center_size(c, vec2(26., 26.)),
            "browser-toggle",
        );
        self.pages.probe("browser-toggle", c);
        let p = ui.painter();
        p.circle_filled(c, 11., if button.hovered() { LINE } else { BG });
        let direction = if self.editor.browser.collapsed {
            -1.
        } else {
            1.
        };
        p.add(Shape::convex_polygon(
            vec![
                c + vec2(-3. * direction, -5.),
                c + vec2(5. * direction, 0.),
                c + vec2(-3. * direction, 5.),
            ],
            if button.hovered() { WHITE } else { QUIET },
            Stroke::NONE,
        ));
        if button.hovered() {
            self.hint(if self.editor.browser.collapsed {
                "Show Browser   Alt+F8"
            } else {
                "Hide Browser   Alt+F8"
            });
        }
        if button.clicked() {
            self.toggle_browser();
        }
    }

    fn collapsed_rail(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        let response = self.edge_divider(ui, r);
        let active = response.hovered() || response.dragged();
        p.block(r, 0, if active { HEADER } else { PANEL });
        p.rule(
            r.right_top(),
            r.right_bottom(),
            if response.dragged() { ACCENT } else { LINE },
        );
        let dot = if active { QUIET } else { LINE };
        let cx = r.center().x;
        let cy = r.center().y;
        for dy in [-6., 0., 6.] {
            p.circle_filled(pos2(cx, cy + dy), 1.2, dot);
        }
    }

    fn search_bar(&mut self, ui: &mut Ui, r: Rect) {
        let field = r.shrink2(vec2(8., 7.));
        let p = ui.painter().clone();
        p.block(field, 4, BG);
        p.outline(field, 4, LINE);
        p.label(
            pos2(field.left() + 13., field.center().y),
            Align2::CENTER_CENTER,
            ph::MAGNIFYING_GLASS,
            14.,
            QUIET,
        );
        let text = Rect::from_min_max(
            pos2(field.left() + 24., field.top()),
            pos2(field.right() - 24., field.bottom()),
        );
        let command = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let edit = ui.put(
            text,
            TextEdit::singleline(&mut self.editor.browser.search)
                .id_salt("browser-search")
                .frame(false)
                .vertical_align(Align::Center)
                .hint_text(format!("Search ({command}+F)")),
        );
        self.pages.probe("browser-search", text.center());
        if std::mem::take(&mut self.editor.browser.find) {
            edit.request_focus();
        }
        // EXTERNAL: Egui lets go of the field on Esc before it draws.
        if (edit.has_focus() || edit.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.editor.browser.search.clear();
            edit.surrender_focus();
        }
        if !self.editor.browser.search.is_empty() {
            let clear = pos2(field.right() - 12., field.center().y);
            self.pages.probe("browser-clear", clear);
            let hit = target(
                ui,
                Rect::from_center_size(clear, vec2(20., 20.)),
                "browser-clear",
            )
            .on_hover_text("Clear the search");
            p.label(
                clear,
                Align2::CENTER_CENTER,
                ph::X_CIRCLE,
                14.,
                if hit.hovered() { WHITE } else { QUIET },
            );
            if hit.clicked() {
                self.editor.browser.search.clear();
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, r: Rect) {
        enum Act {
            Session(u64),
            NewSession,
            Delete(u64),
            Label(Label),
            AddFolder,
            Remove(PathBuf),
        }
        let mut act = None;
        let searching = !self.editor.browser.search.trim().is_empty();
        let label = self.editor.browser.label.clone();
        let shown = self.agent.shown().map(|s| s.id);
        let busy = self.agent.busy();
        let sessions: Vec<(u64, String, Option<String>)> = self
            .agent
            .sessions()
            .iter()
            .map(|s| (s.id, s.title(), s.provider.as_ref().map(|p| p.id.clone())))
            .collect();
        let folders = self.editor.browser.folders.clone();
        ScrollArea::vertical()
            .id_salt("browser-sidebar")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let w = r.width();
                heading(ui, w, "Agents");
                for (id, title, provider_id) in &sessions {
                    let on = !searching && label == Label::Session && shown == Some(*id);
                    let key = format!("browser-session-{id}");
                    let row = session_side_row(ui, w, provider_id.as_deref(), title, on);
                    self.pages.probe(&key, row.rect.center());
                    if busy == Some(*id) {
                        let at = Rect::from_center_size(
                            pos2(row.rect.right() - 12., row.rect.center().y),
                            vec2(12., 12.),
                        );
                        Spinner::new().size(12.).color(ACCENT).paint_at(ui, at);
                    }
                    let row = row.on_hover_text(title);
                    if row.clicked() {
                        act = Some(Act::Session(*id));
                    }
                    row.context_menu(|ui| {
                        let delete =
                            ui.add_enabled(busy != Some(*id), Button::new("Delete session"));
                        self.pages.probe(
                            &format!("browser-delete-session-{id}"),
                            delete.rect.center(),
                        );
                        if delete.clicked() {
                            act = Some(Act::Delete(*id));
                            ui.close_menu();
                        }
                    });
                }
                let new = side_row(ui, w, ph::PLUS_CIRCLE, "New session", false, Some(QUIET));
                self.pages.probe("browser-new-session", new.rect.center());
                if new
                    .on_hover_text("Choose a harness, model and effort to create a session")
                    .clicked()
                {
                    act = Some(Act::NewSession);
                }
                heading(ui, w, "Categories");
                for (category, title, glyph) in categories() {
                    let on = !searching && label == category;
                    let row = side_row(ui, w, glyph, title, on, None);
                    self.pages.probe(
                        &format!("browser-{}", title.to_lowercase()),
                        row.rect.center(),
                    );
                    if row.clicked() {
                        act = Some(Act::Label(category));
                    }
                }
                heading(ui, w, "Places");
                let on = !searching && label == Label::Project;
                let row = side_row(ui, w, ph::FOLDER_NOTCH_OPEN, "Current project", on, None);
                self.pages.probe("browser-project", row.rect.center());
                if row.clicked() {
                    act = Some(Act::Label(Label::Project));
                }
                for (i, dir) in folders.iter().enumerate() {
                    let on = !searching && label == Label::Folder(dir.clone());
                    let missing = !dir.is_dir();
                    let row =
                        side_row(ui, w, ph::FOLDER, &folder(dir), on, missing.then_some(LINE));
                    self.pages
                        .probe(&format!("browser-folder-{i}"), row.rect.center());
                    let row = row.on_hover_text(dir.display().to_string());
                    if row.clicked() {
                        act = Some(Act::Label(Label::Folder(dir.clone())));
                    }
                    row.context_menu(|ui| {
                        let remove = ui.button("Remove from sidebar");
                        self.pages
                            .probe(&format!("browser-remove-folder-{i}"), remove.rect.center());
                        if remove.clicked() {
                            act = Some(Act::Remove(dir.clone()));
                            ui.close_menu();
                        }
                    });
                }
                let add = side_row(
                    ui,
                    w,
                    ph::FOLDER_SIMPLE_PLUS,
                    "Add folder…",
                    false,
                    Some(QUIET),
                );
                self.pages.probe("browser-add-folder", add.rect.center());
                if add
                    .on_hover_text("Add a folder of samples to Places")
                    .clicked()
                {
                    act = Some(Act::AddFolder);
                }
                ui.add_space(8.);
            });
        match act {
            Some(Act::Session(id)) => self.show_session(id),
            Some(Act::NewSession) => self.open_new_session(),
            Some(Act::Delete(id)) => {
                if self.agent.delete_session(id) && self.editor.browser.label == Label::Session {
                    self.editor.browser.search.clear();
                    if self.agent.shown().is_none() {
                        self.browse(Label::Instruments);
                    }
                }
            }
            Some(Act::Label(label)) => {
                self.editor.browser.search.clear();
                self.browse(label);
            }
            Some(Act::AddFolder) => self.pick_place(),
            Some(Act::Remove(dir)) => self.remove_place(&dir),
            None => {}
        }
    }

    fn content(&mut self, ui: &mut Ui, s: &Song, d: &Pages, r: Rect) {
        let p = ui.painter().clone();
        let words = self.editor.browser.search.trim().to_lowercase();
        let head = rect(r.left(), r.top(), r.width(), COLUMN);
        p.block(head, 0, HEADER);
        p.rule(head.left_bottom(), head.right_bottom(), LINE);
        let body = Rect::from_min_max(pos2(r.left(), head.bottom() + 1.), r.max);
        if words.is_empty() && self.editor.browser.label == Label::Session {
            if let Some(shown) = self.agent.shown() {
                let title = shown.title();
                let provider_id = shown.provider.as_ref().map(|p| p.id.as_str());
                assistant::brand::paint(
                    &p,
                    pos2(head.left() + 16., head.center().y),
                    15.,
                    provider_id,
                    false,
                );
                elide(
                    &p,
                    pos2(head.left() + 28., head.center().y),
                    &title,
                    13.,
                    head.width() - 38.,
                    WHITE,
                );
                self.session_pane(ui, s, body);
                return;
            }
        }
        p.label(
            pos2(head.left() + 10., head.center().y),
            Align2::LEFT_CENTER,
            if words.is_empty() { "Name" } else { "Results" },
            13.,
            QUIET,
        );
        let rows = if words.is_empty() {
            self.rows(d)
        } else {
            if self.editor.browser.index.reading() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(200));
            }
            self.results(d, &words)
        };
        let empty = match (&self.editor.browser.label, words.is_empty()) {
            _ if !rows.is_empty() => None,
            (_, false) => Some("No results"),
            (Label::Folder(dir), true) if !dir.is_dir() => Some("This folder is missing"),
            (Label::Folder(_), true) => Some("No audio files here"),
            _ => None,
        };
        if let Some(text) = empty {
            p.label(
                pos2(body.left() + 10., body.top() + 18.),
                Align2::LEFT_CENTER,
                text,
                13.,
                QUIET,
            );
            return;
        }
        let mut acts = vec![];
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ScrollArea::vertical()
                .id_salt(("browser-content", &self.editor.browser.label))
                .auto_shrink([false, false])
                .show_rows(ui, ROW, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        if let Some(act) = self.content_row(ui, body.width(), row) {
                            acts.push((act, row.item.clone()));
                        }
                    }
                });
        });
        for (act, item) in acts {
            self.act(d, act, item);
        }
    }

    fn content_row(&mut self, ui: &mut Ui, w: f32, row: &Row) -> Option<Use> {
        let (r, response) = ui.allocate_exact_size(vec2(w, ROW), Sense::click_and_drag());
        self.pages.probe(&row.item.probe(), r.center());
        let p = ui.painter().clone();
        let picked = self.editor.browser.picked.as_ref() == Some(&row.item);
        if picked {
            p.block(r, 0, blend(PANEL, ACCENT, 0.24));
        } else if response.hovered() && !row.quiet {
            p.block(r, 0, LINE);
        }
        let mut x = r.left() + 8. + f32::from(row.depth) * 14.;
        if let Some(open) = row.open {
            p.label(
                pos2(x + 5., r.center().y),
                Align2::CENTER_CENTER,
                if open {
                    ph::CARET_DOWN
                } else {
                    ph::CARET_RIGHT
                },
                11.,
                QUIET,
            );
        }
        x += 14.;
        if let Some(provider_id) = &row.brand {
            assistant::brand::paint(
                &p,
                pos2(x + 8., r.center().y),
                15.,
                provider_id.as_deref(),
                false,
            );
        } else {
            p.label(
                pos2(x + 8., r.center().y),
                Align2::CENTER_CENTER,
                row.glyph,
                14.,
                if row.quiet { QUIET } else { rgb(0xd5d5db) },
            );
        }
        let note_w = if row.note.is_empty() {
            0.
        } else {
            (w * 0.4).min(130.)
        };
        elide(
            &p,
            pos2(x + 20., r.center().y),
            &row.name,
            13.,
            r.right() - note_w - 6. - (x + 20.),
            if row.quiet { QUIET } else { WHITE },
        );
        if !row.note.is_empty() {
            p.with_clip_rect(rect(r.right() - note_w, r.top(), note_w - 6., ROW))
                .label(
                    pos2(r.right() - 8., r.center().y),
                    Align2::RIGHT_CENTER,
                    &row.note,
                    12.,
                    QUIET,
                );
        }
        if row.quiet {
            return None;
        }
        let mut act = None;
        if response.drag_started() && row.item.loads() {
            self.editor.browser.dragging = Some((row.item.clone(), row.name.clone(), row.glyph));
        }
        if response.clicked() {
            let now = ui.input(|i| i.time);
            let quick = ui.ctx().options(|o| o.input_options.max_double_click_delay);
            let again = self
                .editor
                .browser
                .clicked
                .take()
                .is_some_and(|(item, at)| item == row.item && now - at < quick);
            if !again {
                self.editor.browser.clicked = Some((row.item.clone(), now));
            }
            act = Some(if again { Use::Load } else { Use::Pick });
        }
        match &row.item {
            Item::Sample(_) => {
                response.context_menu(|ui| {
                    let instrument =
                        self.song
                            .as_ref()
                            .and_then(|s| s.pages.as_ref())
                            .is_some_and(|d| {
                                d.view.tracks.iter().any(|t| {
                                    t.id == self.editor.track && t.kind == Kind::Instrument
                                })
                            });
                    for (key, label, action, enabled) in [
                        (
                            "new-sampler",
                            "Open in new Sampler track",
                            Use::NewSampler,
                            true,
                        ),
                        ("new-audio", "Open in new audio track", Use::NewAudio, true),
                        (
                            "selected",
                            "Load into selected track",
                            Use::Selected,
                            instrument,
                        ),
                    ] {
                        let button = ui.add_enabled(enabled, Button::new(label));
                        self.pages
                            .probe(&format!("browser-open-{key}"), button.rect.center());
                        if button.clicked() {
                            act = Some(action);
                            ui.close_menu();
                        }
                    }
                });
            }
            Item::PactInstrument(path) | Item::PactEffect(path) => {
                let in_library = self.is_user_library_file(path);
                response.context_menu(|ui| {
                    let load = ui.button("Load");
                    self.pages.probe("browser-load-pact", load.rect.center());
                    if load.clicked() {
                        act = Some(Use::Load);
                        ui.close_menu();
                    }
                    if in_library {
                        ui.separator();
                        let del = ui.button("Delete from Library");
                        self.pages
                            .probe("browser-delete-library", del.rect.center());
                        if del.clicked() {
                            act = Some(Use::DeleteLibrary);
                            ui.close_menu();
                        }
                    }
                });
            }
            _ => {}
        }
        act
    }

    fn rows(&mut self, d: &Pages) -> Vec<Row> {
        match self.editor.browser.label.clone() {
            Label::Session => vec![],
            Label::Instruments => {
                let mut rows = vec![Row::new(Item::Sampler, "Sampler", ph::WAVEFORM, 0)];
                for (f, source) in self.editor.browser.plugins(EntryKind::PactInstrument) {
                    let mut row =
                        Row::new(Item::PactInstrument(f.path), f.display, ph::PIANO_KEYS, 0);
                    row.note = source.into();
                    rows.push(row);
                }
                rows
            }
            Label::Effects => {
                let mut rows: Vec<Row> = mixer::EFFECTS
                    .iter()
                    .map(|(kind, name)| Row::new(Item::Effect(kind), *name, ph::WAVEFORM, 0))
                    .collect();
                for (f, source) in self.editor.browser.plugins(EntryKind::PactEffect) {
                    let mut row = Row::new(
                        Item::PactEffect(f.path),
                        f.display,
                        ph::SLIDERS_HORIZONTAL,
                        0,
                    );
                    row.note = source.into();
                    rows.push(row);
                }
                rows
            }
            Label::Project => self.project_rows(d),
            Label::Folder(dir) => {
                let mut rows = vec![];
                self.folder_rows(&dir, 0, &mut rows);
                rows
            }
        }
    }

    fn project_rows(&self, d: &Pages) -> Vec<Row> {
        let mut rows = vec![];
        let group = |rows: &mut Vec<Row>, name: &'static str, glyph| {
            let item = Item::Group(name);
            let open = self.editor.browser.unfolded.contains(&item);
            let mut row = Row::new(item, name, glyph, 0);
            row.open = Some(open);
            rows.push(row);
            open
        };
        if group(&mut rows, "Tracks", ph::MUSIC_NOTES) {
            rows.extend(
                d.view
                    .tracks
                    .iter()
                    .map(|t| Row::new(Item::Track(t.id.clone()), &t.name, track_glyph(t.kind), 1)),
            );
        }
        if group(&mut rows, "Changes", ph::CLOCK_COUNTER_CLOCKWISE) {
            let history = self.agent.history();
            if history.is_empty() {
                let mut row = Row::new(
                    Item::Change(0, 0),
                    "Edits to this song will appear here.",
                    "",
                    1,
                );
                row.quiet = true;
                rows.push(row);
            }
            for (i, entry) in history.iter().enumerate() {
                for (line, text) in entry.lines().enumerate() {
                    let mut row = Row::new(
                        Item::Change(i, line),
                        text,
                        if line == 0 {
                            ph::PENCIL_SIMPLE
                        } else {
                            ph::DOT
                        },
                        1 + u8::from(line > 0),
                    );
                    row.quiet = line > 0;
                    rows.push(row);
                }
            }
        }
        rows
    }

    fn folder_rows(&mut self, dir: &Path, depth: u8, rows: &mut Vec<Row>) {
        let list = self
            .editor
            .browser
            .listings
            .entry(dir.to_owned())
            .or_insert_with(|| listing(dir))
            .clone();
        for entry in list.iter() {
            match entry.kind {
                EntryKind::Dir => {
                    let item = Item::Folder(entry.path.clone());
                    let open = self.editor.browser.unfolded.contains(&item);
                    let mut row = Row::new(item, &entry.name, ph::FOLDER, depth);
                    row.open = Some(open);
                    rows.push(row);
                    if open && depth < DEPTH as u8 {
                        self.folder_rows(&entry.path, depth + 1, rows);
                    }
                }
                EntryKind::Sample => {
                    rows.push(Row::new(
                        Item::Sample(entry.path.clone()),
                        &entry.name,
                        ph::FILE_AUDIO,
                        depth,
                    ));
                }
                EntryKind::PactInstrument => {
                    let mut row = Row::new(
                        Item::PactInstrument(entry.path.clone()),
                        &entry.name,
                        ph::PIANO_KEYS,
                        depth,
                    );
                    row.note = "PACT".into();
                    rows.push(row);
                }
                EntryKind::PactEffect => {
                    let mut row = Row::new(
                        Item::PactEffect(entry.path.clone()),
                        &entry.name,
                        ph::SLIDERS_HORIZONTAL,
                        depth,
                    );
                    row.note = "PACT".into();
                    rows.push(row);
                }
            }
        }
    }

    fn results(&self, d: &Pages, words: &str) -> Vec<Row> {
        let has = |name: &str| name.to_lowercase().contains(words);
        let found = |item: Item, name: &str, glyph, note: &str| {
            let mut row = Row::new(item, name, glyph, 0);
            row.note = note.into();
            row
        };
        let mut rows = vec![];
        for s in self.agent.sessions().iter().filter(|s| s.mentions(words)) {
            let mut row = found(
                Item::Session(s.id),
                &s.title(),
                ph::CHAT_CIRCLE_DOTS,
                "Agents",
            );
            row.brand = Some(s.provider.as_ref().map(|p| p.id.clone()));
            rows.push(row);
        }
        if has("Sampler") {
            rows.push(found(Item::Sampler, "Sampler", ph::WAVEFORM, "Instruments"));
        }
        for (kind, name) in mixer::EFFECTS.iter().filter(|(_, n)| has(n)) {
            rows.push(found(
                Item::Effect(kind),
                name,
                ph::WAVEFORM,
                "Audio effects",
            ));
        }
        for track in d.view.tracks.iter().filter(|t| has(&t.name)) {
            rows.push(found(
                Item::Track(track.id.clone()),
                &track.name,
                track_glyph(track.kind),
                "Current project",
            ));
        }
        let mut seen = HashSet::new();
        for file in self.editor.browser.find_library(words) {
            seen.insert(path_key(&file.path));
            match file.kind {
                EntryKind::PactInstrument => rows.push(found(
                    Item::PactInstrument(file.path),
                    &file.display,
                    ph::PIANO_KEYS,
                    "Library",
                )),
                EntryKind::PactEffect => rows.push(found(
                    Item::PactEffect(file.path),
                    &file.display,
                    ph::SLIDERS_HORIZONTAL,
                    "Library",
                )),
                _ => {}
            }
        }
        for file in self.editor.browser.index.find(words) {
            if !seen.insert(path_key(&file.path)) {
                continue;
            }
            let place = self
                .editor
                .browser
                .folders
                .iter()
                .find(|f| file.path.starts_with(f))
                .map(|f| folder(f))
                .unwrap_or_default();
            match file.kind {
                EntryKind::Sample => rows.push(found(
                    Item::Sample(file.path),
                    &file.display,
                    ph::FILE_AUDIO,
                    &place,
                )),
                EntryKind::PactInstrument => rows.push(found(
                    Item::PactInstrument(file.path),
                    &file.display,
                    ph::PIANO_KEYS,
                    "PACT Instrument",
                )),
                EntryKind::PactEffect => rows.push(found(
                    Item::PactEffect(file.path),
                    &file.display,
                    ph::SLIDERS_HORIZONTAL,
                    "PACT Effect",
                )),
                EntryKind::Dir => {}
            }
        }
        rows
    }

    fn act(&mut self, d: &Pages, act: Use, item: Item) {
        self.editor.browser.picked = Some(item.clone());
        match (act, item) {
            (Use::Pick, item @ (Item::Group(_) | Item::Folder(_))) => {
                let unfolded = &mut self.editor.browser.unfolded;
                if !unfolded.remove(&item) {
                    if let Item::Folder(dir) = &item {
                        self.editor.browser.listings.remove(dir);
                    }
                    self.editor.browser.unfolded.insert(item);
                }
            }
            (Use::Load, Item::Group(_) | Item::Folder(_)) => {}
            (Use::Pick, Item::Sample(path)) => self.preview_sample(&path),
            (_, Item::Track(id)) => {
                self.select_track(&id);
                if act == Use::Load {
                    if d.view
                        .tracks
                        .iter()
                        .any(|t| t.id == id && t.kind == Kind::Instrument)
                    {
                        self.open_window(Win::Instrument(id));
                    } else {
                        self.show_pane(Pane::Playlist);
                    }
                }
            }
            (_, Item::Session(id)) => self.show_session(id),
            (Use::Load, Item::Sampler) => self.load_track_instrument(None, None),
            (Use::Load, Item::PactInstrument(path)) => self.load_track_instrument(None, Some(path)),
            (Use::Load, fx @ (Item::Effect(_) | Item::PactEffect(_))) => {
                self.load_track_effect(d, &self.editor.track.clone(), None, fx);
            }
            (action, Item::Sample(path)) => {
                if self.playing_file {
                    self.stop();
                }
                let selected = &self.editor.track;
                match action {
                    Use::NewSampler => {
                        self.edit(json!({"op":"add_track","kind":Kind::Instrument,"file":path}));
                    }
                    Use::Selected => self.load_track_sample(d, &selected.clone(), path),
                    Use::Load if d.playlist.samplers.contains_key(selected) => {
                        self.edit(Edit::LoadSample {
                            track: &selected.clone(),
                            file: &path,
                        });
                    }
                    _ => {
                        self.edit(Edit::Import {
                            path: &path,
                            start: self.position,
                            track: None,
                        });
                    }
                }
            }
            (Use::DeleteLibrary, Item::PactInstrument(path) | Item::PactEffect(path))
                if self.is_user_library_file(&path) =>
            {
                let name = pact_meta(&path)
                    .map(|(n, _)| n)
                    .unwrap_or_else(|| stem(&path));
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        self.editor.browser.picked = None;
                        self.editor.browser.refresh_library();
                        self.status = format!("Removed {name} from Library");
                    }
                    Err(e) => {
                        self.dialog =
                            Dialog::Error(format!("Could not remove {name} from Library: {e}"));
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn load_track_instrument(&mut self, track: Option<&str>, bundle: Option<PathBuf>) {
        let mut cmd = match track {
            Some(id) => json!({"op":"instrument","track":id}),
            None => json!({"op":"add_track","kind":"instrument"}),
        };
        if let Some(path) = bundle {
            cmd["pact_file"] = json!(path);
        }
        self.edit(cmd);
    }

    pub(super) fn load_track_sample(&mut self, d: &Pages, track: &str, path: PathBuf) {
        if d.playlist.samplers.contains_key(track) {
            self.edit(Edit::LoadSample { track, file: &path });
        } else {
            self.edit(json!({"op":"instrument","track":track,"file":path}));
        }
    }

    pub(super) fn load_track_effect(
        &mut self,
        d: &Pages,
        track: &str,
        slot: Option<usize>,
        fx: Item,
    ) {
        let slots = if track == "backing" {
            &d.view.master.slots
        } else if let Some(row) = d.view.tracks.iter().find(|t| t.id == track) {
            &row.strip.slots
        } else {
            return;
        };
        let replace = slot.is_some_and(|i| slots.get(i).is_some_and(Option::is_some));
        let op = if replace {
            "replace_effect"
        } else {
            "add_effect"
        };
        let mut cmd = json!({"op":op,"track":track});
        if let Some(slot) = slot {
            cmd["slot"] = json!(slot + 1);
        }
        match fx {
            Item::Effect(kind) => cmd["kind"] = json!(kind),
            Item::PactEffect(path) => cmd["pact_file"] = json!(path),
            _ => return,
        }
        self.edit(cmd);
    }

    fn preview_sample(&mut self, path: &Path) {
        let wav = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "wav" | "wave"));
        if !wav || (self.playing && !self.playing_file) {
            return;
        }
        if self.playing {
            self.stop();
        }
        self.start_transport(true);
        self.editor.browser.preview = Some(Instant::now());
        self.send(json!({"op":"play_file","path":path}));
    }

    pub(super) fn stop_preview(&mut self) {
        let Some(since) = self.editor.browser.preview else {
            return;
        };
        if !self.playing_file {
            self.editor.browser.preview = None;
        } else if since.elapsed() >= PREVIEW {
            self.editor.browser.preview = None;
            self.send(json!({"op":"stop"}));
        } else {
            self.ctx.request_repaint_after(PREVIEW - since.elapsed());
        }
    }

    fn edge_divider(&mut self, ui: &mut Ui, r: Rect) -> Response {
        let (x, pressed) = ui.input(|i| {
            (
                i.pointer.interact_pos().map(|p| p.x),
                i.pointer.press_origin().map(|p| p.x),
            )
        });
        let grab = if self.editor.browser.collapsed {
            Rect::from_min_max(r.min + vec2(0., SEARCH), pos2(r.right() + GRAB, r.bottom()))
        } else {
            Rect::from_min_max(
                pos2(r.right() - GRAB, r.top()),
                pos2(r.right() + GRAB, r.bottom()),
            )
        };
        let response = ui
            .interact(grab, Id::new("browser-edge"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        self.pages.probe("browser-edge", grab.center());
        if response.hovered() || response.dragged() {
            self.hint("Resize browser   Right-click: Alternate size");
        }
        if response.secondary_clicked() {
            let screen = ui.ctx().screen_rect().width();
            self.toggle_browser_alternate(screen);
            return response;
        }
        if response.drag_started_by(PointerButton::Primary) {
            if let Some(from) = pressed {
                let (start_w, before) = if self.editor.browser.collapsed {
                    ((from - r.left()).max(0.), Size::Collapsed)
                } else {
                    (r.width(), Size::Open(r.width()))
                };
                self.editor.browser.resizing = Some(Divider::Edge(from, start_w, before));
            }
        }
        if response.dragged_by(PointerButton::Primary) {
            if let (Some(x), Some(Divider::Edge(from, start_w, _))) =
                (x, self.editor.browser.resizing)
            {
                let screen = ui.ctx().screen_rect().width();
                let max_w = (screen * 0.5).max(LEAST);
                let min_w = LEAST.min(max_w);
                let raw = start_w + x - from;
                if raw < min_w * 0.5 {
                    self.editor.browser.collapsed = true;
                } else {
                    self.editor.browser.collapsed = false;
                    self.editor.browser.width = raw.clamp(min_w, max_w);
                }
            }
        }
        if response.drag_stopped_by(PointerButton::Primary) {
            if let Some(Divider::Edge(_, _, before)) = self.editor.browser.resizing.take() {
                let after = if self.editor.browser.collapsed {
                    if let Size::Open(w) = before {
                        self.editor.browser.width = w;
                    }
                    Size::Collapsed
                } else {
                    Size::Open(self.editor.browser.width)
                };
                if after != before {
                    self.editor.browser.alternate = Some(before);
                }
                self.remember_browser();
            }
        }
        response
    }

    fn toggle_browser_alternate(&mut self, screen: f32) {
        let max_w = (screen * 0.5).max(LEAST);
        let min_w = LEAST.min(max_w);
        let current = if self.editor.browser.collapsed {
            Size::Collapsed
        } else {
            Size::Open(self.editor.browser.width.clamp(min_w, max_w))
        };
        let target = match self.editor.browser.alternate {
            Some(alt) if alt != current => alt,
            _ if self.editor.browser.collapsed => {
                Size::Open(self.editor.browser.width.clamp(min_w, max_w))
            }
            _ => Size::Collapsed,
        };
        self.editor.browser.alternate = Some(current);
        match target {
            Size::Collapsed => self.editor.browser.collapsed = true,
            Size::Open(w) => {
                self.editor.browser.collapsed = false;
                self.editor.browser.width = w.clamp(min_w, max_w);
            }
        }
        self.editor.browser.dragging = None;
        self.editor.browser.resizing = None;
        self.remember_browser();
    }

    fn dividers(&mut self, ui: &mut Ui, r: Rect, split: f32) {
        let edge = self.edge_divider(ui, r);
        let rule = if edge.dragged() {
            ACCENT
        } else if edge.hovered() {
            QUIET
        } else {
            LINE
        };
        ui.painter().rule(r.right_top(), r.right_bottom(), rule);

        let (x, pressed) = ui.input(|i| {
            (
                i.pointer.interact_pos().map(|p| p.x),
                i.pointer.press_origin().map(|p| p.x),
            )
        });
        let grab = Rect::from_min_max(pos2(split - GRAB, r.top()), pos2(split + GRAB, r.bottom()));
        let response = ui
            .interact(grab, Id::new("browser-split"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        self.pages.probe("browser-split", grab.center());
        if response.drag_started() {
            if let Some(x) = pressed {
                self.editor.browser.resizing = Some(Divider::Split(x, split - r.left()));
            }
        }
        if response.dragged() {
            if let (Some(x), Some(Divider::Split(from, side))) = (x, self.editor.browser.resizing) {
                self.editor.browser.split =
                    (side + x - from).clamp(LEAST_SIDEBAR, r.width() - LEAST_CONTENT);
            }
        }
        if response.drag_stopped() {
            self.editor.browser.resizing = None;
            self.remember_browser();
        }
    }

    fn drag_onto_windows(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        let Some((item, name, glyph)) = self.editor.browser.dragging.clone() else {
            return;
        };
        let (at, down, escape) = ui.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.key_pressed(Key::Escape),
            )
        });
        if escape {
            self.editor.browser.dragging = None;
            return;
        }
        let Some(at) = at else {
            return;
        };
        let target = self.drop_target(d, &item, at);
        if !down {
            self.editor.browser.dragging = None;
            if let Some(win) = target {
                self.browser_drop(s, d, item, win, at);
            }
            return;
        }
        ui.ctx().set_cursor_icon(if target.is_some() {
            CursorIcon::Copy
        } else {
            CursorIcon::NoDrop
        });
        let p = ui
            .ctx()
            .layer_painter(LayerId::new(Order::Tooltip, Id::new("browser-drag")));
        let text = p.layout_no_wrap(name, FontId::proportional(13.), WHITE);
        let tag = Rect::from_min_size(at + vec2(14., 10.), vec2(text.size().x + 34., ROW));
        p.rect_filled(tag, 4, HEADER);
        p.rect_stroke(
            tag,
            4,
            Stroke::new(1_f32, if target.is_some() { ACCENT } else { LINE }),
            StrokeKind::Inside,
        );
        p.label(
            pos2(tag.left() + 14., tag.center().y),
            Align2::CENTER_CENTER,
            glyph,
            13.,
            rgb(0xd5d5db),
        );
        p.galley(
            pos2(tag.left() + 26., tag.center().y - text.size().y / 2.),
            text,
            WHITE,
        );
    }

    fn drop_target(&self, d: &Pages, item: &Item, at: Pos2) -> Option<DropTarget> {
        let win = match self.editor.windows.at(&self.ctx, at) {
            Some(Win::Instrument(id)) => DropTarget::Instrument(id),
            Some(Win::Effect(_)) => return None,
            None => match self.pane_at(at)? {
                Pane::Playlist => DropTarget::Playlist,
                Pane::Mixer => DropTarget::Mixer,
                Pane::PianoRoll => return None,
            },
        };
        let takes = match (item, &win) {
            (_, DropTarget::Playlist) => self.playlist_accepts_drop(d, item, at),
            (Item::Sample(_), DropTarget::Instrument(_)) => true,
            (Item::Sampler | Item::PactInstrument(_), DropTarget::Mixer) => {
                self.editor.mixer.empty.is_some_and(|r| r.contains(at))
            }
            (Item::Effect(_) | Item::PactEffect(_), DropTarget::Mixer) => {
                self.editor.mixer.drops.iter().any(|(r, ..)| r.contains(at))
            }
            _ => false,
        };
        takes.then_some(win)
    }

    fn browser_drop(&mut self, s: &Song, d: &Pages, item: Item, win: DropTarget, at: Pos2) {
        match (item, win) {
            (item, DropTarget::Playlist) => self.playlist_load(s, d, item, at),
            (Item::Sample(path), DropTarget::Instrument(id)) => {
                self.instrument_drop(s, d, &id, vec![path])
            }
            (Item::Sampler, DropTarget::Mixer) => self.load_track_instrument(None, None),
            (Item::PactInstrument(path), DropTarget::Mixer) => {
                self.load_track_instrument(None, Some(path))
            }
            (fx @ (Item::Effect(_) | Item::PactEffect(_)), DropTarget::Mixer) => {
                if let Some((_, track, slot)) = self
                    .editor
                    .mixer
                    .drops
                    .iter()
                    .find(|(r, ..)| r.contains(at))
                    .cloned()
                {
                    self.load_track_effect(d, &track, slot, fx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn browser_files(&mut self, files: Vec<PathBuf>) {
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) =
            files.into_iter().partition(|f| f.is_dir());
        if let Some(last) = folders.last().cloned() {
            for dir in folders {
                if !self.editor.browser.folders.contains(&dir) {
                    self.editor.browser.folders.push(dir);
                }
            }
            self.browse(Label::Folder(last));
            self.remember_browser();
        }
        if !files.is_empty() && self.editor.browser.shows_session() && self.agent.shown().is_some()
        {
            self.attach(files);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    Pick,
    Load,
    NewSampler,
    NewAudio,
    Selected,
    DeleteLibrary,
}

fn elide(p: &Painter, at: Pos2, text: &str, size: f32, width: f32, color: Color32) {
    let mut job =
        text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = text::TextWrapping::truncate_at_width(width.max(0.));
    let galley = p.layout_job(job);
    let top = at.y - galley.size().y / 2.;
    p.galley(pos2(at.x, top), galley, color);
}

fn heading(ui: &mut Ui, w: f32, text: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(w, HEADING), Sense::hover());
    ui.painter().bold(
        pos2(r.left() + 10., r.bottom() - 9.),
        Align2::LEFT_CENTER,
        text,
        12.,
        QUIET,
    );
}

fn session_side_row(
    ui: &mut Ui,
    w: f32,
    provider_id: Option<&str>,
    text: &str,
    on: bool,
) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    if on {
        p.block(r, 0, blend(PANEL, ACCENT, 0.24));
    } else if response.hovered() {
        p.block(r, 0, LINE);
    }
    assistant::brand::paint(
        p,
        pos2(r.left() + 18., r.center().y),
        15.,
        provider_id,
        false,
    );
    elide(
        p,
        pos2(r.left() + 32., r.center().y),
        text,
        13.,
        w - 54.,
        WHITE,
    );
    response
}

fn side_row(
    ui: &mut Ui,
    w: f32,
    glyph: &str,
    text: &str,
    on: bool,
    tint: Option<Color32>,
) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    if on {
        p.block(r, 0, blend(PANEL, ACCENT, 0.24));
    } else if response.hovered() {
        p.block(r, 0, LINE);
    }
    let ink = tint.unwrap_or(WHITE);
    p.label(
        pos2(r.left() + 18., r.center().y),
        Align2::CENTER_CENTER,
        glyph,
        14.,
        if on {
            ACCENT
        } else {
            tint.unwrap_or(rgb(0xd5d5db))
        },
    );
    elide(
        p,
        pos2(r.left() + 32., r.center().y),
        text,
        13.,
        w - 54.,
        ink,
    );
    response
}

#[test]
fn browser_skips_oversize_and_unreadable_bundles() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let manifest = br#"{"manifest":{"name":"Test","category":"instrument"}}"#;
    std::fs::write(dir.path().join("good.pact"), manifest).unwrap();
    std::fs::write(dir.path().join("broken.pact"), b"{").unwrap();
    let bad = dir.path().join("large.pact");
    let mut f = std::fs::File::create(&bad).unwrap();
    f.write_all(&vec![b' '; 32 * 1024 * 1024]).unwrap();
    f.write_all(manifest).unwrap();
    drop(f);
    #[cfg(windows)]
    let _unreadable = {
        use std::os::windows::fs::OpenOptionsExt;
        let hidden = dir.path().join("busy.pact");
        std::fs::write(&hidden, manifest).unwrap();
        std::fs::File::options()
            .read(true)
            .share_mode(0)
            .open(hidden)
            .unwrap()
    };
    let now = std::time::Instant::now();
    let entries = listing(dir.path());
    let library = scan_library(dir.path());
    eprintln!(
        "listing={} library={} elapsed={:?}",
        entries.len(),
        library.len(),
        now.elapsed()
    );
    assert_eq!((entries.len(), library.len()), (1, 1));
    assert_eq!(entries[0].name, "Test");
    assert!(pact_meta(&dir.path().join("absent.pact")).is_none());
}
