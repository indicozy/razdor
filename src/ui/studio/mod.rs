//! Razdor Studio's screen: the docks of a package folder. The file tree, the script view, the
//! problems and the output; the Map tab with the game's own map renderer, the palette, the
//! layers, the minimap and the stamps. egui over the game's own window (`egui-macroquad`),
//! docked with `egui_dock`. The model is `razdor::studio`.
//!
//! Timing. A typed change in the Script asks for a rebuild of the package after 300 ms without
//! another keystroke (the debounce); a run of typing is one undo step after the same pause. A
//! canvas edit (a placed object, a painted stroke, a cut, paste or delete, undo and redo) asks at
//! once. The rebuild runs on the studio's build thread (`razdor::studio::worker`) in two stages:
//! the package and the shown map come first (the canvas redraws), the checks and the story walk
//! follow (the Problems and the unreached cells). The window keeps its last good state until a
//! stage comes, and a stage older than the one applied is dropped. Outside changes settle for
//! 250 ms before they are read.
//!
//! Desktop only: the whole module is compiled out of Android and iOS (see `ui/mod.rs`).

mod canvas;
mod palette;
mod map_tab;
mod selection;
pub mod start;
mod guards;
mod watch;
mod commands;
mod settings;
mod theme;
mod workspaces;
mod thumbs;
mod grid;
mod inspector_kit;
mod inspector;
mod story_ws;
mod story_vars;
mod forms;
mod story_forms;
mod story_dialogs;
mod vocab_labels;

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange};
use egui_macroquad::egui;
use egui::{Align2, Button, Color32, ScrollArea, Sense, TextEdit, Ui, WidgetText};
use egui_dock::{DockArea, DockState, Style, TabViewer};
use egui_macroquad::egui::{Align, Id, Layout, Margin, RichText, Stroke};
use egui_phosphor::regular as ic;
use serde::{Deserialize, Serialize};
use razdor::dt::install::DtInstall;
use razdor::i18n::{n_, tr};
use razdor::pack::diag::{Diagnostic, Severity};
use razdor::pack::load::{line_of, Package};
use razdor::studio::build::{Job, MapSpans};
use razdor::studio::brush::BRUSH_SIZES;
use razdor::studio::map::{choose_map, map_of_file, marks, selection_of, targets, MapView, Selection};
use razdor::studio::worker::{Done, Gate, Worker};
use razdor::studio::{is_text, unified, Installed, Reconcile, Workspace};
use razdor::trf;

use crate::ui::audio::StudioPrefs;
use commands::{Clip, Scope};
use workspaces::{default_dock, Drawer, WsKind};

use crate::ui::dt_art::DtArt;
use map_tab::{draw as draw_map_tab, switch_map, Canvas, Tool};

/// The example package `--studio` opens when no folder is named.
pub const DEFAULT_PACKAGE: &str = "examples/packs/hello-story";

const ERROR_RED: Color32 = Color32::from_rgb(0xe0, 0x5a, 0x5a);
const WARNING_AMBER: Color32 = Color32::from_rgb(0xe8, 0xb0, 0x4f);

/// Quiet time after a keystroke before the package is rebuilt, and before its undo step is recorded.
const DEBOUNCE: Duration = Duration::from_millis(300);
/// Quiet time after an outside change before the file is read.
const SETTLE: Duration = Duration::from_millis(250);
/// The longest a snapshot waits for its build (a build is a fraction of a second).
const SNAPSHOT_WAIT: Duration = Duration::from_secs(60);

/// What the studio asks of the game after a frame.
///
// Not ported yet (rzpack slice 2): the battle-view watch mode.
pub enum Action {
    None,
    /// Back to the main menu.
    Exit,
    /// Play the package's saved files from `folder`, starting on `map`; the game returns to the studio.
    Play { folder: PathBuf, map: String },
}

/// One dock tab. Godot 4's docks, after the studio's design. Saved layouts name a tab by its variant
/// (serde) and its `key`: neither is translated, so a change of language keeps every layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    #[serde(rename = "file-system")]
    FileSystem,
    #[serde(rename = "map")]
    Map,
    #[serde(rename = "script")]
    Script,
    #[serde(rename = "problems")]
    Problems,
    #[serde(rename = "output")]
    Output,
    /// The whole map small, with the view frame (`map_tab::Viewer::minimap`).
    #[serde(rename = "minimap")]
    Minimap,
    /// The package's saved regions (`map_tab::Viewer::stamps_dock`).
    #[serde(rename = "stamps")]
    Stamps,
    /// The Map palette: terrain swatches and object thumbnails (`map_tab::Viewer::palette_dock`).
    #[serde(rename = "palette")]
    Palette,
    /// The Map layers: eyes, locks and the overlay switches (`map_tab::Viewer::layers_dock`).
    #[serde(rename = "layers")]
    Layers,
    /// The selected army, building, point or object's fields (`inspector::Viewer::inspector`).
    #[serde(rename = "inspector")]
    Inspector,
    /// The Story's triggers: the list at the left (`story_ws::Viewer::story_triggers`).
    #[serde(rename = "triggers")]
    Triggers,
    /// The selected trigger's form: when, if, then (`story_ws::Viewer::story_trigger_form`).
    #[serde(rename = "trigger-form")]
    TriggerForm,
    /// The Story's dialogs (`story_ws::Viewer::story_dialogs`).
    #[serde(rename = "dialogs")]
    Dialogs,
    /// The Story's variables (`story_vars::Viewer::story_variables`).
    #[serde(rename = "variables")]
    Variables,
}

impl Tab {
    /// The tab's fixed key: its dock id, which is not its title (the titles are translated).
    pub fn key(self) -> &'static str {
        match self {
            Tab::FileSystem => "file-system",
            Tab::Map => "map",
            Tab::Script => "script",
            Tab::Problems => "problems",
            Tab::Output => "output",
            Tab::Minimap => "minimap",
            Tab::Stamps => "stamps",
            Tab::Palette => "palette",
            Tab::Layers => "layers",
            Tab::Inspector => "inspector",
            Tab::Triggers => "triggers",
            Tab::TriggerForm => "trigger-form",
            Tab::Dialogs => "dialogs",
            Tab::Variables => "variables",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Tab::FileSystem => tr("File system"),
            Tab::Map => tr("Map"),
            Tab::Script => tr("Script"),
            Tab::Problems => tr("Problems"),
            Tab::Output => tr("Output"),
            Tab::Minimap => tr("Minimap"),
            Tab::Stamps => tr("Stamps"),
            Tab::Palette => tr("Palette"),
            Tab::Layers => tr("Layers"),
            Tab::Inspector => tr("Inspector"),
            Tab::Triggers => tr("Triggers"),
            Tab::TriggerForm => tr("Trigger"),
            Tab::Dialogs => tr("Dialogs"),
            Tab::Variables => tr("Variables"),
        }
    }
}

/// Where the Script goes next: its caret to a line (1-based), or a table's bytes selected.
#[derive(Clone, Debug)]
pub struct Jump {
    pub line: u32,
    pub range: Option<Range<usize>>,
}

/// A text file that changed on disk while it has unsaved changes: the question, and the diff
/// (its lines) when it is shown.
struct Conflict {
    path: String,
    disk: String,
    diff: Option<Vec<String>>,
}

/// The studio's state for one open package folder.
pub struct StudioScreen {
    ws: Workspace,
    /// The one workspace's docks (`WsKind::ALL` order) and the shown one (`ws_kind`).
    docks: [DockState<Tab>; 2],
    /// The narrow window's dock (backlog 1731): the shown workspace's index and its tabs in one leaf, kept
    /// between frames so a tab click sticks. Not saved; rebuilt when the workspace or its tab count changes.
    narrow_dock: Option<(usize, DockState<Tab>)>,
    ws_kind: WsKind,
    /// The layouts are made (the first frame, at the window's width): before that the docks are nominal.
    laid_out: bool,
    width: f32,
    /// The workspace's default layout as JSON (the layout is saved only when it differs from it).
    layout_default: [String; 2],
    /// The snapshot options: `side` (the Script beside the map), and that a snapshot runs (its layouts
    /// are the defaults and are not saved).
    side: bool,
    snapshot: bool,
    /// The bottom drawer: open or closed, its tab, and the error count seen (a new error opens it).
    drawer: Drawer,
    drawer_open: bool,
    errors_seen: usize,
    /// The snapshot's `scale=` (not saved).
    scale_override: Option<u32>,
    /// The Settings window (scale, shortcuts).
    settings: settings::Window,
    /// Index into `ws.docs` of the document the Script tab shows and Ctrl+S saves.
    selected: Option<usize>,
    /// The Story's selected trigger (its id, `t:<name>`), shown by the Story's tabs.
    selected_trigger: Option<String>,
    /// A map pick armed by a trigger form's button; the next map click (or area drag) fills it.
    pick: Option<story_forms::PickRequest>,
    selected_dialog: Option<String>,
    /// The output log: one line per action and its result.
    log: Vec<String>,
    /// The package's name: its folder's name.
    name: String,
    /// The map the Map tab shows and its last good compile.
    maps: MapView,
    /// The diagnostics of the last failed compile (listed in Problems after the checks').
    map_problems: Vec<Diagnostic>,
    /// Whether the game's install is there (the map is drawn only then), as of the last frame.
    installed: bool,
    /// The game's install, shared with the build thread (made at the first frame that has one).
    install: Option<Arc<DtInstall>>,
    /// The build thread, and the generations: the last asked, the last applied (per stage).
    worker: Option<Worker>,
    gen: u64,
    /// The oldest generation whose results still match the window: an optimistic edit (a canvas edit
    /// shown before its rebuild) makes every job asked before it out of date.
    edit_gen: u64,
    applied: Gate,
    /// The table spans of the shown map's `map.toml`, with the generation of the build they are of.
    map_spans: Option<(u64, MapSpans)>,
    /// A rebuild is due (a change settled, a map was shown, a file was saved).
    want_build: bool,
    /// The snapshot's build waits for its result before the first frame is drawn.
    wait_build: bool,
    /// The Check button was pressed: its counts are logged when the build comes back.
    check_asked: bool,
    /// The canvas's marks are to be made again (the text or the diagnostics changed).
    marks_dirty: bool,
    /// The file last opened: it picks the map when it is a map's file.
    opened: Option<String>,
    /// What the Map dock has selected.
    selection: Option<Selection>,
    /// The Map tab's view: the camera, the tools, the overlays.
    canvas: Canvas,
    /// The Script's next jump (set by the canvas or a problem; taken when drawn).
    jump: Option<Jump>,
    /// When the last change asked for a rebuild.
    debounce: Option<Instant>,
    /// When the last keystroke or visual edit happened (a text burst ends after a pause).
    burst: Option<Instant>,
    /// The Script's caret as last seen: its file and character index. Moving it selects the table.
    cursor_seen: Option<(String, usize)>,
    /// The watcher of the folder (`None` when it could not start; the reason is in the log).
    watch: Option<watch::Watch>,
    /// Outside changes seen and not read yet: the path, and when it was seen.
    disk_pending: BTreeMap<String, Instant>,
    /// Dirty files changed on disk: their questions, asked one after another.
    conflicts: VecDeque<Conflict>,
    /// Leaving with unsaved changes: the prompt is shown.
    exit_prompt: bool,
    /// Tab hides the side panels (the tool strip, the docks but the Map tab): the canvas takes the width.
    side_hidden: bool,
    /// The snapshot's `ws=` workspace, kept for every frame of the snapshot (a jump to the Script would
    /// otherwise move the shown workspace).
    snap_ws: Option<WsKind>,
    /// A main screen the menu asked for; shown after the dock is drawn.
    pending_tab: Option<Tab>,
    /// The command palette (Ctrl+Shift+P, Ctrl+P and the top bar's field).
    palette: palette::Palette,
}

impl StudioScreen {
    /// Opens a package folder. Its first rebuild is due at the first frame, so the Problems tab
    /// fills in a moment.
    pub fn open(path: &Path) -> Result<StudioScreen, String> {
        let ws = Workspace::open(path)?;
        let name = ws.root.file_name().map_or_else(|| ws.root.display().to_string(), |n| n.to_string_lossy().into_owned());
        let mut log = Vec::new();
        let watch = match watch::Watch::start(&ws.root) {
            Ok(w) => Some(w),
            Err(e) => {
                log.push(trf!("Outside changes are not seen: {reason}", reason = e));
                None
            }
        };
        Ok(StudioScreen {
            ws,
            docks: WsKind::ALL.map(|k| default_dock(k, workspaces::NOMINAL_W, false)),
            narrow_dock: None,
            ws_kind: WsKind::Map,
            laid_out: false,
            width: workspaces::NOMINAL_W,
            layout_default: Default::default(),
            side: false,
            snapshot: false,
            drawer: Drawer::Problems,
            drawer_open: false,
            errors_seen: 0,
            scale_override: None,
            settings: settings::Window::default(),
            selected: None,
            selected_trigger: None,
            pick: None,
            selected_dialog: None,
            log,
            name,
            maps: MapView::default(),
            map_problems: Vec::new(),
            installed: false,
            install: None,
            worker: Some(Worker::start()),
            gen: 0,
            edit_gen: 0,
            applied: Gate::default(),
            map_spans: None,
            want_build: true,
            wait_build: false,
            check_asked: false,
            marks_dirty: true,
            opened: None,
            selection: None,
            canvas: Canvas::default(),
            jump: None,
            debounce: None,
            burst: None,
            cursor_seen: None,
            watch,
            disk_pending: BTreeMap::new(),
            conflicts: VecDeque::new(),
            exit_prompt: false,
            side_hidden: false,
            snap_ws: None,
            pending_tab: None,
            palette: palette::Palette::default(),
        })
    }

    /// Shows map `map` and selects `army` on it, for the snapshot's `studio:<folder>:<map>:<army>`.
    /// `opts`: `drawer` (the bottom drawer open), `scale=<pct>` (the interface scale), `tool=<name>`
    /// (the Map tab's tool, lowercase: `select`, `army`, `terrain`, ...) and `brush=<n>` (a
    /// `BRUSH_SIZES` value). Any other option is an error.
    pub fn preselect(&mut self, map: Option<&str>, army: Option<&str>, opts: &[&str]) -> Result<(), String> {
        self.snapshot = true;
        if let Some(id) = map {
            // The package is built in the background, so the map is looked for in the folder.
            if !self.ws.root.join("maps").join(id).join("map.toml").is_file() {
                return Err(format!("no map {id} in the package"));
            }
            switch_map(&mut self.maps, &mut self.canvas, &mut self.selection, id);
        }
        if let Some(id) = army {
            self.selection = Some(Selection::Army(id.to_string()));
        }
        // The first frames wait for the build of what is shown (the snapshot's picture is of it).
        self.wait_build = true;
        for opt in opts {
            match opt.split_once('=') {
                None if *opt == "drawer" => self.drawer_open = true,
                Some(("scale", v)) => self.scale_override = Some(v.parse().map_err(|_| format!("bad scale {v}"))?),
                Some(("brush", v)) => {
                    let size: u32 = v.parse().map_err(|_| format!("bad brush {v}"))?;
                    if !BRUSH_SIZES.contains(&size) {
                        return Err(format!("bad brush {v}"));
                    }
                    self.canvas.brush = size;
                }
                Some(("tool", v)) => {
                    let tool = tool_named(v).ok_or_else(|| format!("unknown tool {v}"))?;
                    self.set_tool(tool);
                }
                Some(("ws", v)) => {
                    self.snap_ws = Some(match v {
                        "map" => WsKind::Map,
                        "story" => WsKind::Story,
                        _ => return Err(format!("unknown workspace {v}")),
                    });
                }
                Some(("trigger", v)) => self.selected_trigger = Some(razdor::studio::story_graph::trigger_id(v)),
                Some(("dialog", v)) => self.selected_dialog = Some(v.to_string()),
                _ => return Err(format!("unknown studio option {opt}")),
            }
        }
        Ok(())
    }


    /// One frame: the timers and the outside changes, the finished rebuilds (or, for a snapshot, the
    /// one it waits for), the egui interface, then the map drawn into the Map tab's rectangle, then
    /// the egui meshes over the game's frame. `art` is the game's art and install (`None` when the
    /// install is not there).
    pub fn frame(&mut self, art: Option<&DtArt>, prefs: &mut StudioPrefs) -> Action {
        let mut action = Action::None;
        crate::ui::cursor::egui_pointer(true);
        macroquad::prelude::clear_background(macroquad::prelude::Color::new(0.125, 0.145, 0.19, 1.0));
        self.installed = art.is_some();
        if self.install.is_none() {
            self.install = art.map(|a| Arc::new(a.install.clone()));
        }
        self.settle();
        self.poll_build();
        if self.wait_build {
            self.wait_build = false;
            self.wait_for_build();
        }
        self.refresh_marks();
        self.canvas.shown = false;
        self.canvas.mini = None;
        self.canvas.rect = None;
        // The palette's object thumbnails are read from the install's sprites before egui draws the frame.
        self.canvas.thumbs.prepare(art, thumbs::PER_FRAME);
        // egui may run the frame's UI twice (a relayout pass): a pass's request is kept, a pass
        // without one does not clear it.
        egui_macroquad::ui(|ctx| {
            let asked = self.show(ctx, prefs);
            if !matches!(asked, Action::None) {
                action = asked;
            }
            guards::open_links(ctx);
        });
        let pkg = self.ws.package();
        draw_map_tab(&mut self.canvas, &self.maps, pkg.as_deref(), self.selection.as_ref(), art);
        egui_macroquad::draw();
        action
    }

    /// The timers: a text burst ends after its pause, outside changes that settled are read, and a
    /// change that settled asks for a rebuild.
    fn settle(&mut self) {
        let now = Instant::now();
        if self.burst.is_some_and(|t| now.duration_since(t) >= DEBOUNCE) {
            self.ws.end_text_edit();
            self.burst = None;
        }
        self.poll_disk(now);
        if self.debounce.is_some_and(|t| now.duration_since(t) >= DEBOUNCE) {
            self.debounce = None;
        }
        if self.want_build && self.debounce.is_none() {
            self.request_build();
        }
    }

    /// A typed change: the rebuild waits for the pause (`DEBOUNCE`).
    fn touch(&mut self) {
        let now = Instant::now();
        self.debounce = Some(now);
        self.burst = Some(now);
        self.want_build = true;
    }

    /// A canvas edit, undo or redo: the rebuild is asked at once (the worker keeps only the newest).
    /// The edit is shown at once, so the results of the jobs asked so far (older than the next one)
    /// are not applied: they would show the terrain from before the edit.
    fn touch_now(&mut self) {
        let now = Instant::now();
        self.debounce = None;
        self.burst = Some(now);
        self.want_build = true;
        self.edit_gen = self.gen + 1;
    }

    /// Asks for a rebuild now (the save, the map switch, the check).
    fn reload(&mut self) {
        self.debounce = None;
        self.want_build = true;
        self.marks_dirty = true;
    }

    /// Sends the rebuild of the package to the build thread: the open texts and the painted terrains
    /// over the disk, the shown map compiled and walked.
    fn request_build(&mut self) {
        self.want_build = false;
        let Some(worker) = &self.worker else { return };
        self.gen += 1;
        let lang = lang();
        let job: Job = self.ws.job(self.maps.map.clone(), lang, self.install.clone());
        worker.send(self.gen, job);
    }

    /// Takes the finished stages that are ready.
    fn poll_build(&mut self) {
        while let Some(done) = self.worker.as_ref().and_then(Worker::try_recv) {
            self.apply_done(done);
        }
    }

    /// Waits for the build asked last (a snapshot draws the state of the build, not the one before):
    /// its fast stage, and its slow stage when the fast one was taken.
    fn wait_for_build(&mut self) {
        self.debounce = None;
        self.request_build();
        while let Some(done) = self.worker.as_ref().and_then(|w| w.recv_timeout(SNAPSHOT_WAIT)) {
            if self.apply_done(done) {
                break;
            }
        }
    }

    /// Applies one finished stage. Returns whether it ends the wait for the build asked last (its
    /// slow stage, or a fast stage that was not taken or failed).
    fn apply_done(&mut self, done: Done) -> bool {
        // A result older than the last optimistic edit is out of date: the job of the edit (or a newer
        // one) brings its own. Not applied, and it does not end the wait for the build asked last.
        if done_gen(&done) < self.edit_gen {
            return false;
        }
        match done {
            Done::Fast(gen, Ok(fast)) => {
                let taken = self.apply_fast(gen, *fast);
                !taken && gen >= self.gen
            }
            Done::Fast(gen, Err(e)) => {
                self.log.push(e);
                self.finish_check();
                gen >= self.gen
            }
            Done::Slow(gen, slow) => {
                self.apply_slow(gen, slow);
                gen >= self.gen
            }
        }
    }

    /// Applies a fast stage if it is newer than the last one. Returns whether it was taken.
    fn apply_fast(&mut self, gen: u64, fast: razdor::studio::build::Fast) -> bool {
        if !self.applied.fast_is_newer(gen) {
            return false;
        }
        let installed = self.ws.install_fast(fast);
        self.applied.set_fast_taken(installed.is_some());
        self.marks_dirty = true;
        let Some(mut done) = installed else { return false };
        if let Some(spans) = done.spans.take() {
            self.map_spans = Some((gen, spans));
        }
        self.apply_installed(done);
        self.keep_a_map();
        true
    }

    /// Applies a slow stage: its problems, and the unreached cells of the shown map. Only when the fast
    /// stage of its generation was taken.
    fn apply_slow(&mut self, gen: u64, slow: razdor::studio::build::Slow) {
        if self.applied.slow_is_newer(gen) {
            self.ws.install_slow(slow.report);
            if self.maps.map.is_some() && self.maps.map == slow.map {
                if let Some(unreached) = slow.unreached {
                    self.canvas.unreached = unreached;
                }
            }
            self.marks_dirty = true;
        }
        self.finish_check();
    }

    /// The Check button's counts, once its build's checks are in.
    fn finish_check(&mut self) {
        if self.check_asked {
            self.check_asked = false;
            let errors = self.ws.problems.iter().filter(|d| d.severity == Severity::Error).count();
            let warnings = self.ws.problems.len() - errors;
            self.log.push(trf!("Check: {errors} errors, {warnings} warnings", errors, warnings));
        }
    }

    /// The map's compile of an installed fast stage (for the shown map only).
    fn apply_installed(&mut self, done: Installed) {
        let Some(map) = done.map else { return };
        if let Some(compiled) = done.compiled {
            self.map_problems = self.maps.install(&map, compiled);
            // Only a committed move waits for this compile; a drag in progress goes on.
            if self.canvas.moving.as_ref().is_some_and(|m| m.serial.is_some()) {
                self.canvas.moving = None;
            }
        }
    }

    /// Shows a map of the package when the one shown is not in it (the first build, a deleted map):
    /// the rule of `choose_map`, then a rebuild for it.
    fn keep_a_map(&mut self) {
        let Some(pkg) = self.ws.package() else { return };
        let kept = self.maps.map.as_ref().is_some_and(|m| pkg.maps.contains_key(m));
        if kept {
            return;
        }
        if let Some(id) = choose_map(&pkg, self.opened.as_deref()) {
            switch_map(&mut self.maps, &mut self.canvas, &mut self.selection, &id);
            self.reload();
        }
    }

    /// The problems the Problems tab lists: the checks', then the failed compile's (those the checks
    /// already listed are not repeated).
    fn all_problems(&self) -> Vec<Diagnostic> {
        self.ws
            .problems
            .iter()
            .chain(self.map_problems.iter().filter(|d| !self.ws.problems.contains(d)))
            .cloned()
            .collect()
    }

    /// Makes the canvas's marks again when they are due: the shown map's tables, each with the
    /// diagnostics of its lines (`studio::map::marks`). The tables come from the last build's spans;
    /// while an edit is pending (the text is not the build's), the old marks stay until the next build.
    fn refresh_marks(&mut self) {
        if !self.marks_dirty {
            return;
        }
        self.marks_dirty = false;
        let Some(map) = self.maps.map.clone() else {
            self.canvas.marks.clear();
            return;
        };
        let Some((gen, cached)) = &self.map_spans else { return };
        if *gen != self.gen || self.want_build || cached.map != map {
            return;
        }
        let file = format!("maps/{map}/map.toml");
        let text = self.ws.text_of(&file).unwrap_or_default();
        self.canvas.marks = marks(&file, &text, &cached.spans, &self.all_problems());
    }

    /// Reads the outside changes the watcher reported, once they settle, and asks the model what
    /// each one means for an open file (or a painted terrain).
    fn poll_disk(&mut self, now: Instant) {
        if let Some(w) = &self.watch {
            for path in w.changed() {
                if path == watch::ALL {
                    for doc in &self.ws.docs {
                        self.disk_pending.insert(doc.path.clone(), now);
                    }
                    for t in &self.ws.terrains {
                        self.disk_pending.insert(t.path.clone(), now);
                    }
                } else {
                    self.disk_pending.insert(path, now);
                }
            }
        }
        let due: Vec<String> = self.disk_pending.iter().filter(|(_, t)| now.duration_since(**t) >= SETTLE).map(|(p, _)| p.clone()).collect();
        if due.is_empty() {
            return;
        }
        for path in &due {
            self.disk_pending.remove(path);
        }
        if let Err(e) = self.ws.refresh_entries() {
            self.log.push(e);
        }
        for path in due {
            if self.ws.terrains.iter().any(|t| t.path == path) {
                match self.ws.read_bytes(&path).and_then(|disk| self.ws.on_disk_terrain(&path, &disk)) {
                    Ok(true) => {
                        self.log.push(trf!("{path} changed on disk: reloaded (Ctrl+Z takes the old picture back)", path));
                        self.touch();
                    }
                    Ok(false) => {}
                    Err(e) => self.log.push(e),
                }
                continue;
            }
            if !self.ws.docs.iter().any(|d| d.path == path) {
                continue;
            }
            let Ok(disk) = self.ws.read_text(&path) else { continue };
            match self.ws.on_disk_change(&path, &disk) {
                Reconcile::Ignored => {}
                Reconcile::Reloaded => {
                    self.log.push(trf!("{path} changed on disk: reloaded (Ctrl+Z takes the old text back)", path));
                    self.touch();
                }
                Reconcile::Asks { path, disk } => match self.conflicts.iter_mut().find(|c| c.path == path) {
                    // The same file again: its question shows the newest disk text.
                    Some(c) => {
                        c.disk = disk;
                        c.diff = None;
                    }
                    None => self.conflicts.push_back(Conflict { path, disk, diff: None }),
                },
            }
        }
    }

    /// The frame's chrome and the workspace: the top bar, the status bar, the drawer, the
    /// workspace's dock, the Settings window. The commands of the frame run first (`commands_frame`).
    fn show(&mut self, ctx: &egui::Context, prefs: &mut StudioPrefs) -> Action {
        // The zoom this pass's screen rectangle was measured at, before the scale is applied.
        let zoom_before = ctx.zoom_factor();
        theme::apply(ctx, self.scale(prefs));
        if !self.laid_out {
            self.lay_out(ctx, prefs, zoom_before);
        }
        let mut action = Action::None;
        // The shortcuts wait while the Settings window captures a key, while the palette has the keyboard,
        // and while a question of the studio is open.
        if !self.settings.capturing() && !self.palette.is_open() && !self.modal_open() {
            if let Some(asked) = self.commands_frame(ctx, prefs) {
                action = asked;
            }
        }
        let pkg = self.ws.package();
        let problems = self.all_problems();
        let errors = problems.iter().filter(|d| matches!(d.severity, Severity::Error)).count();
        if errors > self.errors_seen {
            // A new error opens the drawer on Problems by itself (not on a short phone-landscape window,
            // where the drawer stays collapsed until the player taps it).
            if ctx.screen_rect().height() >= 600.0 {
                self.drawer_open = true;
            }
            self.drawer = Drawer::Problems;
        }
        self.errors_seen = errors;
        let (exit, play) = self.top_bar(ctx, prefs);
        if exit {
            action = self.leave();
        }
        if play {
            action = self.play();
        }
        // An armed map pick of the «Сюжет» form (S7): Esc drops it.
        if self.pick.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.pick = None;
            self.canvas.pick_anchor = None;
        }
        self.status_bar(ctx);
        let style = Style::from_egui(ctx.style().as_ref());
        let idx = self.ws_kind.index();
        let key = self.ws_kind.key();
        // The Map workspace's tool strip, a column of its own at the left edge, unless Tab hid it.
        let on_map = self.ws_kind == WsKind::Map;
        // A gesture does not outlive its workspace: a drag begun on the Map ends when the Map is left.
        if !on_map {
            self.canvas.drop_gesture();
        }
        let show_side = on_map && !self.side_hidden;
        let mut strip_cmd: Option<&'static str> = None;
        if show_side {
            let active = self.canvas.tool;
            let keys = &prefs.keys;
            egui::SidePanel::left("studio_tools")
                .exact_width(theme::TOOL_W)
                .resizable(false)
                .frame(chrome_frame(5, 6))
                .show(ctx, |ui| {
                    strip_cmd = map_tab::tool_strip(ui, active, &|id| commands::command(id).map(|c| commands::tip(c, keys)).unwrap_or_default());
                });
        }
        let keys = &prefs.keys;
        let mut viewer = Viewer {
            keys,
            ws: &mut self.ws,
            pkg: pkg.clone(),
            selected: &mut self.selected,
            selected_trigger: &mut self.selected_trigger,
            pick: &mut self.pick,
            selected_dialog: &mut self.selected_dialog,
            log: &mut self.log,
            map_problems: &problems,
            maps: &mut self.maps,
            canvas: &mut self.canvas,
            selection: &mut self.selection,
            has_install: self.installed,
            jump: &mut self.jump,
            cursor_seen: &mut self.cursor_seen,
            open: None,
            focus_map: false,
            changed: false,
            edited: false,
            shown_map: false,
        };
        let mut drawer_open = self.drawer_open;
        let mut drawer = self.drawer;
        // Open height: 22% of the window, at most 200 px. The drawer starts collapsed (`drawer_open: false`),
        // so a short phone-landscape window shows only the tab row until the player taps it.
        let screen_h = ctx.screen_rect().height();
        let open_h = (screen_h * 0.22).min(theme::DRAWER_OPEN_H);
        let drawer_h = if drawer_open { open_h } else { theme::DRAWER_CLOSED_H };
        egui::TopBottomPanel::bottom("studio_drawer")
            .exact_height(drawer_h)
            .resizable(false)
            .frame(chrome_frame(8, 3))
            .show(ctx, |ui| drawer_panel(ui, &mut viewer, &mut drawer_open, &mut drawer, problems.len()));
        self.drawer_open = drawer_open;
        self.drawer = drawer;
        // With the side panels hidden, the Map tab alone fills the window (the layout is kept for later).
        let mut solo = DockState::new(vec![Tab::Map]);
        // Razdor's guard, backlog 1731: on a narrow window (a phone) the docks would have zero-width leaves.
        let narrow = guards::too_narrow(ctx);
        // Backlog 1731: a narrow window keeps this workspace's tabs in one leaf, not only the Map.
        if narrow {
            let tabs = self.docks[idx].iter_all_tabs().count();
            let stale = match &self.narrow_dock {
                Some((at, dock)) => *at != idx || dock.iter_all_tabs().count() != tabs,
                None => true,
            };
            if stale {
                self.narrow_dock = Some((idx, guards::narrow_layout(&self.docks[idx])));
            }
        } else {
            self.narrow_dock = None;
        }
        let (dock, dock_id) = if on_map && self.side_hidden {
            (&mut solo, "studio-workspace-solo")
        } else if let Some((_, stored)) = self.narrow_dock.as_mut().filter(|_| narrow) {
            (stored, "studio-workspace-narrow")
        } else {
            (&mut self.docks[idx], "studio-workspace")
        };
        guards::clamp_splits(dock);
        DockArea::new(dock)
            .id(Id::new((dock_id, key)))
            .style(style)
            .show_close_buttons(false)
            .show_leaf_close_all_buttons(false)
            .show(ctx, &mut viewer);
        let (open, focus_map, changed, edited, shown_map) = (viewer.open.take(), viewer.focus_map, viewer.changed, viewer.edited, viewer.shown_map);
        if let Some(id) = strip_cmd {
            self.run_command(id, prefs);
        }
        if changed {
            self.touch();
        }
        if edited {
            self.touch_now();
        }
        if shown_map {
            self.reload();
        }
        if let Some(path) = open {
            self.open_file(&path);
        }
        if focus_map {
            self.pending_tab = Some(Tab::Map);
        }
        if let Some(tab) = self.pending_tab.take() {
            self.show_tab(tab);
        }
        if let Some(kind) = self.snap_ws {
            self.ws_kind = kind;
        }
        self.save_layout(prefs);
        let scale = self.scale(prefs);
        // The function keys are read only while the Settings window captures a key.
        let mq = if self.settings.capturing() { commands::mq_presses() } else { Vec::new() };
        self.settings.show(ctx, prefs, scale, &mq);
        if std::mem::take(&mut self.settings.reset_layout) {
            self.reset_layout(prefs);
        }
        // The command palette (Ctrl+Shift+P and the top bar's field): its pick runs like the command.
        if let Some(pick) = self.palette.show(ctx, &prefs.keys) {
            match pick {
                palette::Pick::Command(id) => {
                    if let Some(asked) = self.run_command(id, prefs) {
                        action = asked;
                    }
                }
            }
        }
        self.conflict_ui(ctx);
        if self.exit_prompt {
            let leave = self.exit_prompt_ui(ctx);
            if leave {
                action = Action::Exit;
            }
        }
        action
    }


    /// The interface scale of this frame: the snapshot's, else the setting's.
    fn scale(&self, prefs: &StudioPrefs) -> u32 {
        theme::scale_pct(self.scale_override.unwrap_or(prefs.scale))
    }

    /// The top bar: the workspace switcher, Save, Undo, Redo, Проверка, Играть, and on the right Exit,
    /// Settings, the Package menu and the command field. Returns whether Exit was clicked.
    /// The top bar's buttons: (Exit clicked, Play clicked).
    fn top_bar(&mut self, ctx: &egui::Context, prefs: &StudioPrefs) -> (bool, bool) {
        let keys = &prefs.keys;
        let mut exit = false;
        let mut play = false;
        egui::TopBottomPanel::top("studio_top").exact_height(theme::TOP_H).frame(chrome_frame(8, 4)).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(self.name.as_str()).strong());
                ui.add_space(8.0);
                for kind in WsKind::ALL {
                    let tip = commands::command(kind.command()).map(|c| commands::tip(c, keys)).unwrap_or_default();
                    let text = RichText::new(format!("{}  {}", kind.icon(), tr(kind.name())));
                    if ui.add(Button::new(text).selected(self.ws_kind == kind)).on_hover_text(tip).clicked() {
                        self.ws_kind = kind;
                    }
                }
                ui.separator();
                if cmd_button(ui, "save", keys, true, false, "").clicked() {
                    self.save_selected();
                }
                let undo = self.ws.history.undo_label().map(str::to_string);
                let redo = self.ws.history.redo_label().map(str::to_string);
                if cmd_button(ui, "undo", keys, undo.is_some(), false, &label_note(undo.as_deref())).clicked() {
                    self.undo();
                }
                if cmd_button(ui, "redo", keys, redo.is_some(), false, &label_note(redo.as_deref())).clicked() {
                    self.redo();
                }
                ui.separator();
                if cmd_button(ui, "check", keys, true, false, "").clicked() {
                    self.check();
                }
                if cmd_button(ui, "play", keys, self.maps.map.is_some(), false, "").clicked() {
                    play = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if cmd_button(ui, "exit", keys, true, false, "").clicked() {
                        exit = true;
                    }
                    if cmd_button(ui, "settings", keys, true, self.settings.open, "").clicked() {
                        self.settings.open = !self.settings.open;
                    }
                    // The command field: a click opens the palette with commands (`palette.rs`).
                    let tip = commands::command("palette").map(|c| commands::tip(c, keys)).unwrap_or_default();
                    let field = chrome_frame(6, 2).fill(theme::WELL).stroke(egui::Stroke::new(1.0, theme::LINE)).show(ui, |ui| {
                        ui.set_width(230.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(ic::MAGNIFYING_GLASS).color(theme::DIM));
                            ui.label(RichText::new(tr("Commands and objects")).color(theme::DIM));
                        });
                    });
                    let click = ui.interact(field.response.rect, Id::new("studio-command-field"), Sense::click());
                    if click.clicked() {
                        self.palette.request(palette::Mode::Commands, "");
                    }
                    click.on_hover_text(tip);
                });
            });
        });
        (exit, play)
    }

    /// Starts the shown map as a game (the App opens it and comes back here after it).
    fn play(&mut self) -> Action {
        let Some(map) = self.maps.map.clone() else {
            self.log.push(tr("Pick a map to play first").to_string());
            return Action::None;
        };
        if self.ws.any_dirty() {
            self.log.push(tr("Playing the saved files; unsaved edits are not in the game.").to_string());
        }
        Action::Play { folder: self.ws.root.clone(), map }
    }

    /// The status bar: the cell under the pointer and the Map tool's hint, and the save state.
    fn status_bar(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("studio_status").exact_height(theme::STATUS_H).frame(chrome_frame(8, 2)).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                if let Some(p) = &self.pick {
                    let hint = match p.ask.kind {
                        story_forms::PickKind::Cell => tr("Click a cell on the map · Esc cancels"),
                        story_forms::PickKind::Area => tr("Drag an area on the map · Esc cancels"),
                    };
                    ui.label(RichText::new(hint).color(theme::ACCENT).text_style(egui::TextStyle::Small));
                    ui.label(RichText::new("·").color(theme::FAINT));
                }
                if self.ws_kind == WsKind::Map {
                    if let Some((x, y)) = self.canvas.hover {
                        ui.label(RichText::new(format!("{}: {x}, {y}", tr("Cell"))).text_style(egui::TextStyle::Small));
                        ui.label(RichText::new("·").color(theme::FAINT));
                    }
                    // The terrain under the pointer and the top object on its cell (spec §5.9).
                    if let Some((terrain, object)) = &self.canvas.hover_info {
                        ui.label(RichText::new(terrain.as_str()).text_style(egui::TextStyle::Small));
                        if let Some(object) = object {
                            ui.label(RichText::new(format!("· {object}")).text_style(egui::TextStyle::Small).color(theme::DIM));
                        }
                        ui.label(RichText::new("·").color(theme::FAINT));
                    }
                    ui.label(RichText::new(tr(tool_hint(self.canvas.tool))).text_style(egui::TextStyle::Small).color(theme::DIM));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let state = if self.ws.any_dirty() { tr("Unsaved changes").to_string() } else { format!("{} {}", ic::CHECK, tr("Saved")) };
                    ui.label(RichText::new(state).color(theme::DIM).text_style(egui::TextStyle::Small));
                });
            });
        });
    }

    /// The commands of this frame: the clipboard events, the shortcuts (the registry's, with the
    /// author's bindings) and the function keys. Returns the action a command asked for.
    fn commands_frame(&mut self, ctx: &egui::Context, prefs: &mut StudioPrefs) -> Option<Action> {
        let ws = self.ws_kind;
        let wants = ctx.wants_keyboard_input();
        let active = move |scope: Scope| match scope {
            Scope::Global => true,
            // A Map shortcut with Ctrl (Ctrl+A, Ctrl+D) waits while a text field has the keyboard.
            Scope::Map => ws == WsKind::Map && !wants,
        };
        // The function keys come from macroquad (egui-miniquad does not deliver them).
        let ids = commands::pressed(ctx, &prefs.keys, active, &commands::mq_presses());
        // A paste's text is read before the clipboard events are taken.
        let clips = ctx.input_mut(|i| {
            let held = i.modifiers.command;
            let shift = i.modifiers.shift;
            commands::clipboard(&mut i.events, held, shift, wants)
        });
        for clip in clips {
            self.clip(clip);
        }
        let mut action = None;
        for id in ids {
            if let Some(asked) = self.run_command(id, prefs) {
                action = Some(asked);
            }
        }
        action
    }

    fn run_command(&mut self, id: &str, prefs: &mut StudioPrefs) -> Option<Action> {
        match id {
            "save" => self.save_selected(),
            "save-all" => self.save_all(),
            "palette" => self.palette.request(palette::Mode::Commands, ""),
            "copy" => self.clip(Clip::Copy),
            "cut" => self.clip(Clip::Cut),
            "paste" => self.clip(Clip::Paste),
            "paste-in-place" => self.clip(Clip::PasteInPlace),
            "undo" => self.undo(),
            "redo" => self.redo(),
            "check" => self.check(),
            "play" => return Some(self.play()),
            "drawer" => self.drawer_open = !self.drawer_open,
            "cancel" => {
                self.canvas.drop_gesture();
                self.canvas.paste = false;
                self.canvas.float = false;
                // Esc leaves a placement too: the tool goes back to Select.
                if self.canvas.tool.places() {
                    self.canvas.tool = Tool::Select;
                }
            }
            "settings" => self.settings.open = true,
            "delete" => {
                // Delete clears the selection's contents on the visible unlocked layers; without one it
                // removes the selected object, as before.
                if self.ws_kind == WsKind::Map && self.canvas.sel.is_some() {
                    let set = selection::set_of(&self.canvas, &self.maps);
                    if selection::delete(&mut self.ws, &mut self.maps, &mut self.canvas, &set, &mut self.log) {
                        self.touch_now();
                    }
                } else {
                    self.delete_selection();
                }
            }
            "reset-layout" => self.reset_layout(prefs),
            "exit" => return Some(self.leave()),
            "side-panels" => self.side_hidden = !self.side_hidden,
            "swap-picks" => {
                let (now, before) = (self.canvas.pick, self.canvas.pick_prev);
                self.canvas.pick_prev = now;
                self.canvas.pick = before;
                before.apply(&mut self.canvas);
            }
            "brush-smaller" => self.canvas.brush = self.canvas.brush.saturating_sub(1).max(1),
            "brush-larger" => self.canvas.brush = (self.canvas.brush + 1).min(15),
            "density-less" => self.canvas.density = self.canvas.density.saturating_sub(10),
            "density-more" => self.canvas.density = (self.canvas.density + 10).min(100),
            "size-1" => self.canvas.brush = 1,
            "size-2" => self.canvas.brush = 2,
            "size-3" => self.canvas.brush = 3,
            "size-4" => self.canvas.brush = 4,
            "size-5" => self.canvas.brush = 5,
            "size-6" => self.canvas.brush = 6,
            "size-9" => self.canvas.brush = 9,
            "zoom-in" => self.canvas.zoom_by(1.25),
            "zoom-out" => self.canvas.zoom_by(0.8),
            "zoom-100" => {
                let zoom = self.canvas.zoom();
                self.canvas.zoom_by(1.0 / zoom);
            }
            "zoom-fit" => self.canvas.fit = true,
            "tool-select" => self.set_tool(Tool::Select),
            // B takes the palette's last choice: a terrain kind, the hills, a forest or an object.
            "tool-brush" => {
                let pick = self.canvas.pick;
                pick.apply(&mut self.canvas);
            }
            "tool-eraser" => self.set_tool(Tool::Eraser),
            "tool-fill" => self.set_tool(Tool::Fill),
            "tool-eyedrop" => self.set_tool(Tool::Eyedrop),
            "tool-marquee" => self.set_tool(Tool::Marquee),
            "tool-lasso" => self.set_tool(Tool::Lasso),
            "tool-wand" => self.set_tool(Tool::Wand),
            "select-all" => selection::select_all(&mut self.canvas, &self.maps),
            "deselect" => selection::deselect(&mut self.canvas),
            "invert" => selection::invert(&mut self.canvas, &self.maps),
            "save-stamp" => {
                if self.canvas.sel.is_some() {
                    self.canvas.stamp_prompt = true;
                } else {
                    self.log.push(tr("Select cells first: M, L or W").to_string());
                }
            }
            // Enter commits a floating paste at the hovered cell (or where the clip was copied from).
            "commit-paste" => {
                if self.canvas.float {
                    let at = self.canvas.hover.map_or(self.canvas.clip_origin, |(x, y)| (i64::from(x), i64::from(y)));
                    let set = selection::set_of(&self.canvas, &self.maps);
                    if selection::commit_float(&mut self.ws, &mut self.maps, &mut self.canvas, &set, at, &mut self.log) {
                        self.touch_now();
                    }
                }
            }
            "tool-stamp" => self.set_tool(Tool::Stamp),
            "tool-army" => self.set_tool(Tool::Army),
            "tool-building" => self.set_tool(Tool::Building),
            "tool-point" => self.set_tool(Tool::Point),
            "tool-hand" => self.set_tool(Tool::Hand),
            other => {
                if let Some(kind) = WsKind::of_command(other) {
                    self.ws_kind = kind;
                }
            }
        }
        None
    }

    /// One clipboard action on the Map (Copy, Cut, Paste, Paste in place) on the selection, as the keys and the
    /// palette run it. On the Данные workspace Copy copies the sheet's cells (the sheet takes it).
    fn clip(&mut self, clip: Clip) {
        let set = selection::set_of(&self.canvas, &self.maps);
        match clip {
            Clip::Copy => selection::copy(&mut self.ws, &self.maps, &mut self.canvas, &set, &mut self.log),
            Clip::Cut => {
                if selection::cut(&mut self.ws, &mut self.maps, &mut self.canvas, &set, &mut self.log) {
                    self.touch_now();
                }
            }
            Clip::Paste => selection::arm_paste(&mut self.canvas, &mut self.log),
            Clip::PasteInPlace => {
                if selection::paste_in_place(&mut self.ws, &mut self.maps, &mut self.canvas, &set, &mut self.log) {
                    self.touch_now();
                }
            }
        }
    }

    /// Makes a Map tool the current one (the tool strip and its shortcut). The stamp tool needs an armed
    /// stamp: the Stamps tab arms one.
    fn set_tool(&mut self, tool: Tool) {
        self.canvas.tool = tool;
        self.canvas.paste = false;
        self.canvas.float = false;
        self.canvas.drop_gesture();
        self.canvas.move_mode = false;
        if tool == Tool::Stamp {
            if self.canvas.clip.is_some() {
                self.canvas.paste = true;
            } else {
                self.log.push(tr("Pick a stamp in the Stamps tab first").to_string());
            }
        }
    }

    /// Delete: removes the canvas selection's contents on the visible unlocked layers. With no cell
    /// selection, it removes the picked table of the Map workspace (see [`Self::delete_picked`]).
    fn delete_selection(&mut self) {
        if self.canvas.sel.is_none() {
            if self.ws_kind == WsKind::Map {
                self.delete_picked();
            }
            return;
        }
        let set = selection::set_of(&self.canvas, &self.maps);
        if selection::delete(&mut self.ws, &mut self.maps, &mut self.canvas, &set, &mut self.log) {
            self.selection = None;
            self.touch_now();
        }
    }

    /// Removes the picked table of the shown map (a building, an army, a point or a terrain object) as
    /// one undo step. The hero stays: every map has one. Refused when the table is not the build's (an
    /// edit since the build moved the indices).
    fn delete_picked(&mut self) {
        let Some(sel) = self.selection.clone() else { return };
        if sel == Selection::Hero {
            self.log.push(tr("The hero cannot be removed: every map has one").to_string());
            return;
        }
        let Some(map) = self.maps.map.clone() else { return };
        let file = format!("maps/{map}/map.toml");
        let pkg = self.ws.package();
        let Some(spec) = pkg.as_deref().and_then(|p| p.maps.get(&map)).and_then(|m| m.spec.as_ref()) else { return };
        let Some(at) = razdor::studio::map::locator_now(&self.ws, &file, spec, &sel) else {
            self.log.push(tr("The map changed since its last build: wait for the build, then delete").to_string());
            return;
        };
        match self.ws.apply(razdor::studio::Edit::Remove { at }) {
            Ok(()) => {
                self.selection = None;
                self.touch_now();
            }
            Err(e) => self.log.push(e),
        }
    }

    /// Exit (the button, Проверка's neighbour): the unsaved changes ask first.
    fn leave(&mut self) -> Action {
        if self.ws.any_dirty() {
            self.exit_prompt = true;
            Action::None
        } else {
            Action::Exit
        }
    }

    /// Shows a tab: in the current workspace when it has the tab, else in the first workspace that has it.
    fn show_tab(&mut self, tab: Tab) {
        let order = std::iter::once(self.ws_kind).chain(WsKind::ALL.into_iter().filter(|k| *k != self.ws_kind));
        for kind in order.collect::<Vec<_>>() {
            let dock = &mut self.docks[kind.index()];
            if let Some(at) = dock.find_tab(&tab) {
                dock.set_active_tab(at);
                self.ws_kind = kind;
                return;
            }
        }
    }

    /// The first frame: each workspace's layout is its saved one (a snapshot uses the defaults), made for
    /// the window's width.
    fn lay_out(&mut self, ctx: &egui::Context, prefs: &StudioPrefs, zoom_before: f32) {
        // The window's width in points at the studio's scale (the rectangle is in points at `zoom_before`).
        self.width = ctx.screen_rect().width() * zoom_before / theme::zoom(self.scale(prefs));
        self.narrow_dock = None;
        for kind in WsKind::ALL {
            let fresh = default_dock(kind, self.width, self.side && kind == WsKind::Map);
            let saved = if self.snapshot { None } else { prefs.layouts.get(kind.key()).and_then(|j| serde_json::from_str::<DockState<Tab>>(j).ok()) };
            self.docks[kind.index()] = saved.unwrap_or(fresh);
            self.layout_default[kind.index()] = workspaces::to_json(&default_dock(kind, self.width, false)).unwrap_or_default();
        }
        self.laid_out = true;
    }

    /// Keeps the shown workspace's layout in the settings when it differs from the default (and drops it
    /// when it is the default again). A snapshot keeps nothing.
    fn save_layout(&self, prefs: &mut StudioPrefs) {
        if self.snapshot || !self.laid_out {
            return;
        }
        let kind = self.ws_kind;
        let Some(json) = workspaces::to_json(&self.docks[kind.index()]) else { return };
        if json == self.layout_default[kind.index()] {
            prefs.layouts.remove(kind.key());
        } else if prefs.layouts.get(kind.key()) != Some(&json) {
            prefs.layouts.insert(kind.key().to_string(), json);
        }
    }

    /// «Сбросить раскладку»: the shown workspace's default layout, and its saved one forgotten.
    fn reset_layout(&mut self, prefs: &mut StudioPrefs) {
        let kind = self.ws_kind;
        self.docks[kind.index()] = default_dock(kind, self.width, false);
        self.narrow_dock = None;
        prefs.layouts.remove(kind.key());
    }

    /// Undo: one history for the whole studio (the Script's own undo does not run).
    fn undo(&mut self) {
        match self.ws.undo() {
            Ok(Some(label)) => {
                self.log.push(trf!("Undone: {label}", label));
                self.touch_now();
            }
            Ok(None) => {}
            Err(e) => self.log.push(e),
        }
    }

    fn redo(&mut self) {
        match self.ws.redo() {
            Ok(Some(label)) => {
                self.log.push(trf!("Redone: {label}", label));
                self.touch_now();
            }
            Ok(None) => {}
            Err(e) => self.log.push(e),
        }
    }

    /// Opens a text file for the Script tab and shows that tab. A map's file (`maps/<id>/…`)
    /// also makes its map the one the Map tab shows.
    fn open_file(&mut self, path: &str) {
        match self.ws.open_doc(path) {
            Ok(i) => {
                self.selected = Some(i);
                self.opened = Some(path.to_string());
                if let (Some(pkg), Some(id)) = (self.ws.package(), map_of_file(path)) {
                    if pkg.maps.contains_key(id) {
                        switch_map(&mut self.maps, &mut self.canvas, &mut self.selection, id);
                        self.reload();
                    }
                }
                self.pending_tab = Some(Tab::Script);
            }
            Err(e) => self.log.push(e),
        }
    }

    fn save_selected(&mut self) {
        let Some(i) = self.selected.filter(|&i| i < self.ws.docs.len()) else { return };
        let path = self.ws.docs[i].path.clone();
        match self.ws.save(i) {
            Ok(()) => {
                self.log.push(trf!("Saved {path}", path));
                self.reload();
            }
            Err(e) => self.log.push(e),
        }
    }

    fn save_all(&mut self) {
        match self.ws.save_all() {
            Ok(()) => self.log.push(tr("All files saved.").to_string()),
            Err(e) => self.log.push(e),
        }
        self.reload();
    }

    /// The Check button: the rebuild now, and its counts logged when it comes back.
    fn check(&mut self) {
        self.check_asked = true;
        self.reload();
    }

    /// Whether a question is open that the shortcuts must not get past: the exit prompt, a file changed
    /// on disk, the Burn question, the stamp prompt.
    fn modal_open(&self) -> bool {
        self.exit_prompt || !self.conflicts.is_empty() || self.canvas.burn_asked || self.canvas.stamp_prompt
    }

    /// The question about a file changed on disk: Reload, Keep mine, or the diff first.
    fn conflict_ui(&mut self, ctx: &egui::Context) {
        let Some(c) = self.conflicts.front_mut() else { return };
        let mut answer: Option<bool> = None;
        let title = trf!("{path} changed on disk", path = c.path);
        let mine = self.ws.docs.iter().find(|d| d.path == c.path).map(|d| d.text.clone()).unwrap_or_default();
        egui::Window::new(title).collapsible(false).resizable(true).default_width(560.0).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(tr("The file changed on disk, and it has unsaved changes here."));
            ui.horizontal(|ui| {
                if ui.button(tr("Reload")).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr("Keep mine")).clicked() {
                    answer = Some(false);
                }
                let toggle = if c.diff.is_some() { tr("Hide diff") } else { tr("Show diff") };
                if ui.button(toggle).clicked() {
                    c.diff = match c.diff {
                        Some(_) => None,
                        None => Some(diff_lines(&mine, &c.disk)),
                    };
                }
            });
            if let Some(lines) = &c.diff {
                ui.separator();
                ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                    for line in lines {
                        ui.add(egui::Label::new(diff_text(line)).wrap_mode(egui::TextWrapMode::Extend));
                    }
                });
            }
        });
        let Some(answer) = answer else { return };
        let Some(c) = self.conflicts.pop_front() else { return };
        let result = if answer { self.ws.take_disk(&c.path, &c.disk) } else { self.ws.keep_mine(&c.path, &c.disk) };
        match result {
            Ok(()) if answer => {
                self.log.push(trf!("{path} reloaded from disk (Ctrl+Z takes the old text back)", path = c.path));
                self.touch();
            }
            Ok(()) => self.log.push(trf!("{path} kept: the disk text is the saved one now", path = c.path)),
            Err(e) => self.log.push(e),
        }
    }

    /// The prompt on leaving with unsaved files. True when the studio should close.
    fn exit_prompt_ui(&mut self, ctx: &egui::Context) -> bool {
        let mut leave = false;
        egui::Window::new(tr("Unsaved changes")).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(tr("Save the changed files before leaving?"));
            ui.horizontal(|ui| {
                if ui.button(tr("Save all")).clicked() {
                    self.save_all();
                    self.exit_prompt = false;
                    leave = !self.ws.any_dirty();
                }
                if ui.button(tr("Discard")).clicked() {
                    leave = true;
                }
                if ui.button(tr("Cancel")).clicked() {
                    self.exit_prompt = false;
                }
            });
        });
        leave
    }
}

/// The lines of a unified diff, coloured: additions green, removals red, the hunk headers weak.
fn diff_text(line: &str) -> egui::RichText {
    let text = egui::RichText::new(line).monospace();
    match line.chars().next() {
        Some('+') if !line.starts_with("+++") => text.color(Color32::from_rgb(0x7f, 0xc8, 0x7f)),
        Some('-') if !line.starts_with("---") => text.color(ERROR_RED),
        _ => text.color(Color32::from_gray(0x9a)),
    }
}

/// The diff of the document's text (`mine`) and the disk text, as lines.
fn diff_lines(mine: &str, disk: &str) -> Vec<String> {
    unified(mine, disk).lines().map(str::to_string).collect()
}

/// The Script's jump to the table of `sel` in the map file `path`: the table's bytes selected and
/// its line. `None` when the selection has no table in the file.
pub fn jump_for(ws: &Workspace, pkg: Option<&Package>, path: &str, sel: &Selection) -> Option<Jump> {
    let spec = pkg?.maps.get(map_of_file(path)?)?.spec.as_ref()?;
    let loc = razdor::studio::map::locator_now(ws, path, spec, sel)?;
    let text = ws.text_of(path).ok()?;
    let (_, range) = ws.spans(path).ok()?.into_iter().find(|(l, _)| *l == loc)?;
    Some(Jump { line: line_of(&text, range.start), range: Some(range) })
}

/// The byte offset where a 1-based line starts.
fn line_start(text: &str, line: u32) -> usize {
    text.split_inclusive('\n').take(line.saturating_sub(1) as usize).map(str::len).sum()
}

/// The character index of a byte offset (egui's cursors count characters).
fn char_index(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].chars().count()
}

/// The default layout, as Godot 4's: FileSystem over Scene on the left, Map and Script in the
/// centre (Script shown), Inspector on the right, Problems and Output under the centre. `side`
/// puts the Script beside the Map instead of in its tabs (the snapshot's `side` option).
/// A frame of the chrome (the bars and the drawer): the panel fill and the margins, a 1 px line.
fn chrome_frame(x: i8, y: i8) -> egui::Frame {
    egui::Frame::NONE.fill(theme::PANEL).stroke(Stroke::new(1.0, theme::LINE)).inner_margin(Margin::symmetric(x, y))
}

/// A toolbar button: the command's icon, its tooltip (the name and the shortcut, `commands::tip`), a
/// note after it (the undo's label), greyed when disabled.
fn cmd_button(ui: &mut Ui, id: &str, keys: &commands::Prefs, enabled: bool, on: bool, note: &str) -> egui::Response {
    let c = commands::command(id).expect("a studio command");
    let mut tip = commands::tip(c, keys);
    if !note.is_empty() {
        tip.push(' ');
        tip.push_str(note);
    }
    let button = Button::new(RichText::new(c.icon).size(theme::ICON)).min_size(egui::vec2(theme::BTN_H, theme::BTN_H)).selected(on);
    ui.add_enabled(enabled, button).on_hover_text(tip)
}

/// The note of an undo or redo button: its label, in brackets, when there is one.
fn label_note(label: Option<&str>) -> String {
    label.map_or_else(String::new, |l| format!("({l})"))
}

/// The one-line hint of the Map tool, shown in the status bar.
fn tool_hint(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => n_("Click selects an object, drag moves it"),
        Tool::Army => n_("Click places an army"),
        Tool::Point => n_("Click places a point"),
        Tool::Object => n_("Click places an object"),
        Tool::Building => n_("Click places a building"),
        Tool::Terrain => n_("Drag paints terrain"),
        Tool::Hills => n_("Drag paints hills"),
        Tool::Forests => n_("Drag paints forests"),
        Tool::Fill => n_("Click fills an area"),
        Tool::Marquee => n_("Drag takes a rectangle of cells"),
        Tool::Lasso => n_("Drag draws a lasso round cells"),
        Tool::Wand => n_("Click selects the cells of its terrain"),
        Tool::Eraser => n_("Drag erases plants, then hills"),
        Tool::Eyedrop => n_("Click takes the cell's terrain"),
        Tool::Stamp => n_("Click places the armed stamp"),
        Tool::Hand => n_("Drag pans the view"),
    }
}

/// The drawer's strip and, when open, its content: Проблемы (the problems list), Вывод (the log) or
/// Claude (the terminal). Its tabs are always shown; a click on the open tab closes the drawer.
fn drawer_panel(ui: &mut Ui, viewer: &mut Viewer<'_>, open: &mut bool, which: &mut Drawer, problems: usize) {
    ui.horizontal(|ui| {
        for d in Drawer::ALL {
            let label = match d {
                Drawer::Problems if problems > 0 => format!("{} {problems}", tr(d.name())),
                _ => tr(d.name()).to_string(),
            };
            let on = *open && *which == d;
            if ui.add(Button::new(RichText::new(label).text_style(egui::TextStyle::Small)).selected(on)).clicked() {
                if on {
                    *open = false;
                } else {
                    *which = d;
                    *open = true;
                }
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let c = commands::command("drawer").expect("the drawer command");
            let icon = if *open { ic::CARET_DOWN } else { ic::CARET_UP };
            let toggle = Button::new(RichText::new(icon).size(theme::ICON)).min_size(egui::vec2(theme::SMALL_BTN, theme::SMALL_BTN)).frame(false);
            if ui.add(toggle).on_hover_text(commands::tip(c, &commands::Prefs::new())).clicked() {
                *open = !*open;
            }
        });
    });
    if *open {
        ui.separator();
        match *which {
            Drawer::Problems => viewer.problems(ui),
            Drawer::Output => viewer.output(ui),
        }
    }
}

/// The tabs' contents. Each tab is drawn from the same borrowed state; a file asked for (a click
/// in the tree or on a problem) is opened after the dock is drawn.
struct Viewer<'a> {
    /// The shortcuts the author set (the tooltips of the bar show them).
    keys: &'a commands::Prefs,
    ws: &'a mut Workspace,
    /// The package as last rebuilt (the map tab reads it).
    pkg: Option<Arc<Package>>,
    selected: &'a mut Option<usize>,
    selected_trigger: &'a mut Option<String>,
    pick: &'a mut Option<story_forms::PickRequest>,
    selected_dialog: &'a mut Option<String>,
    log: &'a mut Vec<String>,
    /// The diagnostics of the failed compile (the Problems tab lists them after the checks').
    map_problems: &'a [Diagnostic],
    maps: &'a mut MapView,
    canvas: &'a mut Canvas,
    selection: &'a mut Option<Selection>,
    has_install: bool,
    /// The Script's next jump (taken by the Script tab when it is drawn).
    jump: &'a mut Option<Jump>,
    cursor_seen: &'a mut Option<(String, usize)>,
    /// Requests for after the dock is drawn: a file to open, the Map tab to show.
    open: Option<String>,
    focus_map: bool,
    /// A document changed in this frame by typing (the rebuild waits for the debounce, the burst timers start).
    changed: bool,
    /// The canvas changed the package in this frame (the rebuild is asked at once).
    edited: bool,
    /// The map picker showed another map in this frame (the rebuild is asked at once).
    shown_map: bool,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    /// The tab's id is its fixed key, not its translated title: a saved layout survives a language change.
    fn id(&mut self, tab: &mut Tab) -> Id {
        Id::new(("studio-tab", tab.key()))
    }

    fn title(&mut self, tab: &mut Tab) -> WidgetText {
        tab.title().into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match tab {
            Tab::FileSystem => self.file_system(ui),
            Tab::Map => self.map_tab(ui),
            Tab::Script => self.script(ui),
            Tab::Problems => self.problems(ui),
            Tab::Output => self.output(ui),
            Tab::Minimap => self.minimap(ui),
            Tab::Stamps => self.stamps_dock(ui),
            Tab::Palette => self.palette_dock(ui),
            Tab::Layers => self.layers_dock(ui),
            Tab::Inspector => self.inspector(ui),
            Tab::Triggers => self.story_triggers(ui),
            Tab::TriggerForm => self.story_trigger_form(ui),
            Tab::Dialogs => self.story_dialogs(ui),
            Tab::Variables => self.story_variables(ui),
        }
    }

    /// The map is drawn over the Map tab's body by the macroquad pass, so egui paints nothing there.
    fn clear_background(&self, tab: &Tab) -> bool {
        // The map, the minimap and the ИИ view's canvas are drawn by macroquad after egui: egui must not paint over them.
        !matches!(tab, Tab::Map | Tab::Minimap)
    }
}

impl Viewer<'_> {
    fn file_system(&mut self, ui: &mut Ui) {
        ui.weak(tr("Package folder"));
        let tree = build_tree(&self.ws.entries);
        let open = &mut self.open;
        ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| show_dir(ui, &tree, open));
    }

    /// Selects `sel` from the Scene or the canvas: the Script goes to its table when the Script
    /// shows the shown map's file.
    pub(super) fn select(&mut self, sel: Selection) {
        let shown = self.selected.and_then(|i| self.ws.docs.get(i)).map(|d| d.path.clone());
        if let Some(path) = shown.filter(|p| map_of_file(p) == self.maps.map.as_deref()) {
            *self.jump = jump_for(&*self.ws, self.pkg.as_deref(), &path, &sel);
        }
        *self.selection = Some(sel);
    }

    fn script(&mut self, ui: &mut Ui) {
        if self.ws.docs.is_empty() {
            ui.weak(tr("No file open: pick a text file in the file system."));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (i, doc) in self.ws.docs.iter().enumerate() {
                let name = file_name(&doc.path);
                let label = if doc.is_dirty() { format!("{name} (*)") } else { name.to_string() };
                if ui.selectable_label(*self.selected == Some(i), label).on_hover_text(&doc.path).clicked() {
                    *self.selected = Some(i);
                }
            }
        });
        ui.separator();
        let Some(i) = self.selected.filter(|&i| i < self.ws.docs.len()) else {
            ui.weak(tr("No file open: pick a text file in the file system."));
            return;
        };
        let path = self.ws.docs[i].path.clone();
        let before = self.ws.docs[i].text.clone();
        let size = ui.available_size();
        let id = ui.id().with("studio-script");
        let row = ui.text_style_height(&egui::TextStyle::Monospace);
        let mut area = ScrollArea::vertical().auto_shrink([false, false]);
        // A jump's scroll is kept for a few frames: egui clamps an offset to the text's height, which is known only
        // once the text is laid out (a file opened by a jump is new to the view).
        let scroll_id = Id::new("studio-script-scroll");
        if let Some(j) = self.jump.take() {
            // The caret goes to the table's start, the table is selected, and the view scrolls to
            // a few lines above it. A line alone puts the caret at its start.
            let text = &self.ws.docs[i].text;
            let (start, end) = match &j.range {
                Some(r) => (r.start, r.end),
                None => (line_start(text, j.line), line_start(text, j.line)),
            };
            let line = line_of(text, start);
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(char_index(text, start)), CCursor::new(char_index(text, end)))));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().data_mut(|d| d.insert_temp(scroll_id, (line.saturating_sub(4) as f32 * row, 4u8)));
        }
        if let Some((at, frames)) = ui.ctx().data(|d| d.get_temp::<(f32, u8)>(scroll_id)) {
            area = area.vertical_scroll_offset(at);
            ui.ctx().data_mut(|d| if frames <= 1 { d.remove::<(f32, u8)>(scroll_id) } else { d.insert_temp(scroll_id, (at, frames - 1)) });
        }
        let resp = area
            .show(ui, |ui| {
                ui.add(TextEdit::multiline(&mut self.ws.docs[i].text).id(id).code_editor().desired_width(f32::INFINITY).min_size(size))
            })
            .inner;
        if resp.changed() {
            self.ws.begin_text_edit(&path, &before);
            self.changed = true;
        }
        // The caret moved: the table it is in selects its object (the shown map's file only).
        let Some(state) = TextEdit::load_state(ui.ctx(), id) else { return };
        let Some(range) = state.cursor.char_range() else { return };
        let at = range.primary.index;
        if self.cursor_seen.as_ref() == Some(&(path.clone(), at)) {
            return;
        }
        *self.cursor_seen = Some((path.clone(), at));
        if map_of_file(&path).is_some() && map_of_file(&path) == self.maps.map.as_deref() {
            let text = &self.ws.docs[i].text;
            let byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
            let sel = self.ws.locator_at(&path, byte).and_then(|loc| selection_of(&loc));
            if let Some(sel) = sel {
                if self.selection.as_ref() != Some(&sel) {
                    *self.selection = Some(sel);
                }
            }
        }
    }

    fn problems(&mut self, ui: &mut Ui) {
        // The checks' problems, then the failed compile's (those the checks already listed are not repeated).
        let all: Vec<&Diagnostic> = self
            .ws
            .problems
            .iter()
            .chain(self.map_problems.iter().filter(|d| !self.ws.problems.contains(d)))
            .collect();
        if all.is_empty() {
            ui.weak(tr("No problems. Press Check to look again."));
            return;
        }
        let mut clicked: Option<Diagnostic> = None;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, d) in all.iter().enumerate() {
                if problem_row(ui, i, d) && !d.file.is_empty() {
                    clicked = Some((*d).clone());
                }
            }
        });
        if let Some(d) = clicked {
            // A problem on a table of the shown map selects that table and centres the canvas on it;
            // the Script goes to the line either way.
            if let Some(map) = self.maps.map.clone() {
                let file = format!("maps/{map}/map.toml");
                if d.file == file {
                    let text = self.ws.text_of(&file).unwrap_or_default();
                    let spans = self.ws.spans(&file).unwrap_or_default();
                    if let Some(sel) = targets(&d, &file, &text, &spans).into_iter().next() {
                        let spec = self.pkg.as_deref().and_then(|p| p.maps.get(&map)).and_then(|m| m.spec.as_ref());
                        if let Some(c) = spec.and_then(|s| razdor::studio::map::centre_of(s, &sel)) {
                            self.canvas.centre = Some(c);
                        }
                        *self.selection = Some(sel);
                    }
                }
            }
            self.open = Some(d.file.clone());
            *self.jump = d.line.map(|line| Jump { line, range: None });
        }
    }

    fn output(&mut self, ui: &mut Ui) {
        if self.log.is_empty() {
            ui.weak(tr("Nothing yet."));
            return;
        }
        ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            for line in self.log.iter() {
                ui.monospace(line);
            }
        });
    }
}

/// One problem: its severity, `file:line`, the message and the hint. Returns whether it was clicked.
fn problem_row(ui: &mut Ui, i: usize, d: &Diagnostic) -> bool {
    let (color, word) = match d.severity {
        Severity::Error => (ERROR_RED, tr("Error")),
        Severity::Warning => (WARNING_AMBER, tr("Warning")),
    };
    let mut location = match (d.file.is_empty(), d.line) {
        (true, _) => String::new(),
        (false, Some(line)) => format!("{}:{line}", d.file),
        (false, None) => d.file.clone(),
    };
    if let Some(field) = &d.field {
        if !location.is_empty() {
            location.push(' ');
        }
        location.push_str(&format!("[{field}]"));
    }
    // The code's title and explanation are the hover text, so an agent reading the list
    // (or a player who hovers) sees what the code means.
    let code = d.code.as_deref().map(|id| (id, razdor::pack::codes::find(id)));
    // The severity, the code and the location on the first line; the message wraps under them
    // (the Problems tab is narrow), then the hint.
    let row = ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.colored_label(color, word);
            if let Some((id, known)) = code {
                let label = ui.monospace(id);
                match known {
                    Some(known) => {
                        label.on_hover_text(format!("{}: {}\n\n{}", known.id, known.title, known.explain));
                    }
                    None => {
                        label.on_hover_text(id);
                    }
                }
            }
            if !location.is_empty() {
                ui.monospace(location);
            }
        });
        ui.label(d.message.as_str());
        if let Some(hint) = &d.hint {
            ui.weak(trf!("Hint: {hint}", hint));
        }
    });
    ui.add_space(2.0);
    ui.separator();
    let id = ui.id().with(("studio-problem", i));
    let response = ui.interact(row.response.rect, id, Sense::click());
    response.clicked()
}

/// The package's files as a folder tree.
#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    /// Package-relative paths of the files in this folder.
    files: Vec<String>,
}

fn build_tree(entries: &[String]) -> Dir {
    let mut root = Dir::default();
    for path in entries {
        let mut dir = &mut root;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                dir = dir.dirs.entry(part.to_string()).or_default();
            } else {
                dir.files.push(path.clone());
            }
        }
    }
    root
}

/// Draws a folder: its subfolders as collapsible headers, then its files. Text files are
/// clickable (`open` gets the path); other files are shown as plain labels.
fn show_dir(ui: &mut Ui, dir: &Dir, open: &mut Option<String>) {
    for (name, sub) in &dir.dirs {
        egui::CollapsingHeader::new(name.as_str()).default_open(true).show(ui, |ui| show_dir(ui, sub, open));
    }
    for path in &dir.files {
        let name = file_name(path);
        if is_text(path) {
            if ui.selectable_label(false, name).clicked() {
                *open = Some(path.clone());
            }
        } else {
            ui.weak(name);
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The generation a finished stage was asked with.
fn done_gen(done: &Done) -> u64 {
    match done {
        Done::Fast(gen, _) | Done::Slow(gen, _) => *gen,
    }
}

/// `--studio [<package folder>]` on the command line: the folder to open. The example package
/// when none is named. `None` when the flag is not there.
/// The package's texts language, as the game sets it (`pack::compile`'s `lang`).
fn lang() -> &'static str {
    if matches!(razdor::i18n::lang(), razdor::i18n::Lang::Ru) {
        "ru"
    } else {
        "en"
    }
}

impl StudioScreen {
    /// A line for the studio's log (the Output tab), opening the drawer: the App's «Играть» uses it.
    pub fn report(&mut self, line: String) {
        self.log.push(line);
        self.drawer_open = true;
    }
}

pub fn requested() -> Option<Result<PathBuf, String>> {
    let args: Vec<String> = std::env::args().collect();
    let at = args.iter().position(|a| a == "--studio")?;
    let folder = args.get(at + 1).filter(|a| !a.starts_with("--"));
    Some(match folder {
        Some(f) => Ok(PathBuf::from(f)),
        None if Path::new(DEFAULT_PACKAGE).is_dir() => Ok(PathBuf::from(DEFAULT_PACKAGE)),
        None => Err(format!("--studio: name a package folder ({DEFAULT_PACKAGE} is not here)")),
    })
}

/// The Map tab's tool called `name` (the snapshot's `tool=` option, lowercase).
fn tool_named(name: &str) -> Option<Tool> {
    Some(match name {
        "select" => Tool::Select,
        "army" => Tool::Army,
        "point" => Tool::Point,
        "object" => Tool::Object,
        "building" => Tool::Building,
        "terrain" => Tool::Terrain,
        "hills" => Tool::Hills,
        "forests" => Tool::Forests,
        "fill" => Tool::Fill,
        "marquee" => Tool::Marquee,
        "lasso" => Tool::Lasso,
        "wand" => Tool::Wand,
        "eraser" => Tool::Eraser,
        "eyedrop" => Tool::Eyedrop,
        "stamp" => Tool::Stamp,
        "hand" => Tool::Hand,
        _ => return None,
    })
}
