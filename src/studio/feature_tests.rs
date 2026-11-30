//! The Map tab's features end to end, at the model level: every tool and selection action is driven
//! the way the window drives it (`ui::studio::map_tab`: the planners of `brush`, `place`, `region`
//! and `select`, then the workspace), one after another on one workspace, so the caches kept between
//! edits (table spans, object rows) are used from the second edit on.
//!
//! After every operation ([`Rig::step`]): the map file parses, the cached spans and object rows are
//! the ones a fresh read gives, the package builds with no new error, an object edit shown at once
//! (`MapView::patch_objects`) and a repainted terrain equal a fresh compile, the operation is one
//! undo step, undo restores the exact texts and terrain, and redo the exact result. The run ends with
//! a save and a reload from disk.
//!
//! The compile needs the game's install (`RAZDOR_DT_DIR`); without it the scenario checks are
//! skipped and the text checks still run.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use toml_edit::Value;

use super::brush::{self, Forest, Shape};
use super::edit::{self as ed, Edit, Kind, Locator};
use super::geometry::CellRect;
use super::map::{self, MapView, Selection};
use super::place::{self, Place};
use super::region::{self, Target};
use super::select::{self, Mask};
use super::{build, newpkg, Workspace};
use crate::dt::install::DtInstall;
use crate::pack::compile::Compiled;
use crate::pack::diag::Severity as Sev;

/// The install of `RAZDOR_DT_DIR`, read once; `None` when the variable is not set.
fn install() -> Option<Arc<DtInstall>> {
    static INSTALL: OnceLock<Option<Arc<DtInstall>>> = OnceLock::new();
    INSTALL
        .get_or_init(|| {
            std::env::var_os(crate::dt::install::ENV_VAR)?;
            Some(Arc::new(DtInstall::from_env().unwrap_or_else(|_| panic!("RAZDOR_DT_DIR is set but the install does not read"))))
        })
        .clone()
}

/// A folder under the temp folder (or `parent`), removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: Option<&Path>, tag: &str) -> Scratch {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = parent.map_or_else(std::env::temp_dir, Path::to_path_buf);
        let dir = base.join(format!("razdor-studio-feat-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst);
        } else {
            fs::copy(&src, &dst).unwrap();
        }
    }
}

/// The texts of the package's TOML files (the open documents' over the disk) and the shown map's
/// terrain codes: what an undo must restore exactly.
#[derive(Clone, PartialEq)]
struct State {
    texts: Vec<(String, String)>,
    codes: Vec<u8>,
}

impl State {
    /// The first thing that differs from `other`, for a failure's message.
    fn diff(&self, other: &State) -> String {
        if self.codes != other.codes {
            return "the terrain".to_string();
        }
        for (path, text) in &self.texts {
            match other.texts.iter().find(|(p, _)| p == path) {
                Some((_, t)) if t == text => {}
                Some((_, t)) => {
                    let at = text.bytes().zip(t.bytes()).position(|(a, b)| a != b).unwrap_or(text.len().min(t.len()));
                    let line = text[..at.min(text.len())].matches('\n').count() + 1;
                    return format!("{path}, line {line}");
                }
                None => return format!("{path} (only in one)"),
            }
        }
        "a file only in the other".to_string()
    }
}

/// One package open in a workspace with one map shown, as the window holds them.
struct Rig {
    ws: Workspace,
    map: String,
    file: String,
    view: MapView,
    install: Option<Arc<DtInstall>>,
    /// The checks' error count before any edit: no step may raise it.
    base_errors: usize,
    /// Whether the checks (the slow stage) run after every step; a big map runs them at the ends only.
    checks: bool,
    /// The blocks of cells handed out by [`Rig::free`].
    used: Vec<CellRect>,
    /// The steps whose object edits were shown at once and compared with a compile.
    patched: usize,
}

impl Rig {
    fn open(root: &Path, map: &str, checks: bool) -> Rig {
        let ws = Workspace::open(root).unwrap();
        let mut view = MapView::default();
        view.show(map);
        let mut rig = Rig { ws, map: map.to_string(), file: format!("maps/{map}/map.toml"), view, install: install(), base_errors: usize::MAX, checks, used: Vec::new(), patched: 0 };
        rig.base_errors = rig.errors();
        rig.build("open");
        rig
    }

    /// The error count of the checks on the package as it is in memory.
    fn errors(&mut self) -> usize {
        let fast = build::run_fast(self.ws.job(Some(self.map.clone()), "en", None)).unwrap();
        build::check_stage(&fast.package).diagnostics.iter().filter(|d| d.severity == Sev::Error).count()
    }

    /// One rebuild as the window's worker runs it, taken by the workspace and the map view. The map
    /// must compile, and (when the checks run) with no more errors than at the start.
    fn build(&mut self, name: &str) {
        let fast = build::run_fast(self.ws.job(Some(self.map.clone()), "en", self.install.clone())).unwrap();
        assert!(fast.stale.is_empty(), "{name}: a document does not parse: {:?}", fast.stale);
        if self.checks {
            let report = build::check_stage(&fast.package);
            let errors: Vec<_> = report.diagnostics.iter().filter(|d| d.severity == Sev::Error).collect();
            assert!(errors.len() <= self.base_errors, "{name}: new errors: {errors:?}");
        }
        let done = self.ws.install_fast(fast).unwrap_or_else(|| panic!("{name}: the build is not taken"));
        match done.compiled {
            Some(Ok(compiled)) => {
                self.view.install(&self.map, Ok(compiled));
            }
            Some(Err(report)) => panic!("{name}: the map does not compile:\n{}", report.to_text()),
            None => {}
        }
    }

    fn compiled(&self) -> Option<&Compiled> {
        self.view.current().map(|g| &g.compiled)
    }

    fn text(&self) -> String {
        self.ws.text_of(&self.file).unwrap()
    }

    fn toml(&self) -> toml::Table {
        self.text().parse().unwrap()
    }

    /// The tables of `kind` of the shown map, as TOML tables in file order.
    fn tables(&self, kind: Kind) -> Vec<toml::Table> {
        match self.toml().get(kind.key()) {
            Some(toml::Value::Array(a)) => a.iter().filter_map(|v| v.as_table().cloned()).collect(),
            Some(toml::Value::Table(t)) => vec![t.clone()],
            _ => Vec::new(),
        }
    }

    fn count(&self, kind: Kind) -> usize {
        self.tables(kind).len()
    }

    fn rows(&self) -> Arc<Vec<brush::ObjectRow>> {
        self.ws.object_rows(&self.file).unwrap()
    }

    fn loc(&self, kind: Kind, id: Option<&str>, index: usize) -> Locator {
        Locator { file: self.file.clone(), kind, id: id.map(str::to_string), index }
    }

    fn codes(&mut self) -> Vec<u8> {
        let i = self.ws.open_terrain(&self.map).unwrap();
        self.ws.terrains[i].terrain.cells.clone()
    }

    fn size(&mut self) -> (u32, u32) {
        let i = self.ws.open_terrain(&self.map).unwrap();
        (self.ws.terrains[i].terrain.width, self.ws.terrains[i].terrain.height)
    }

    fn code_at(&mut self, (x, y): (i64, i64)) -> u8 {
        let (w, _) = self.size();
        self.codes()[(y as u32 * w + x as u32) as usize]
    }

    fn state(&mut self) -> State {
        let mut paths: Vec<String> = self.ws.entries.iter().filter(|e| e.ends_with(".toml")).cloned().collect();
        paths.extend(self.ws.docs.iter().map(|d| d.path.clone()));
        paths.sort();
        paths.dedup();
        // A texts file made by a place and emptied by its undo reads as a file that is not there.
        let texts = paths.into_iter().map(|p| (self.ws.text_of(&p).unwrap_or_default(), p)).filter(|(t, _)| !t.is_empty()).map(|(t, p)| (p, t)).collect();
        State { texts, codes: self.codes() }
    }

    /// The cells the objects of the shown map cover (a massif's footprint ends at its cell).
    fn object_cells(&self) -> Vec<(i64, i64)> {
        let mut out = Vec::new();
        for r in self.rows().iter() {
            let k = if brush::is_massif(&r.kind) { r.massif_size() } else { 1 };
            out.extend((r.cell.1 - k + 1..=r.cell.1).flat_map(|y| (r.cell.0 - k + 1..=r.cell.0).map(move |x| (x, y))));
        }
        out
    }

    /// The cells of every table of the shown map but the objects (the hero's too).
    fn table_cells(&self) -> Vec<(i64, i64)> {
        let text = self.text();
        let mut out: Vec<(i64, i64)> = Vec::new();
        for (l, r) in self.ws.spans(&self.file).unwrap() {
            if l.kind == Kind::Object {
                continue;
            }
            let t: toml::Table = text[r].parse().unwrap_or_default();
            let table = t.values().next().and_then(|v| v.as_array().and_then(|a| a.first()).or(Some(v))).and_then(toml::Value::as_table).cloned();
            if let Some(cell) = table.as_ref().and_then(|t| t.get("cell")).and_then(toml::Value::as_array) {
                if let (Some(x), Some(y)) = (cell.first().and_then(toml::Value::as_integer), cell.get(1).and_then(toml::Value::as_integer)) {
                    out.push((x, y));
                    // A building's footprint reaches up and left of its cell (and a row below it).
                    if l.kind == Kind::Building {
                        let reach = i64::from(crate::pack::map_check::MAX_FOOTPRINT);
                        out.extend((y - reach..=y + 2).step_by(2).flat_map(|fy| (x - reach..=x + 2).step_by(2).map(move |fx| (fx, fy))));
                    }
                }
            }
        }
        out
    }

    /// The top left cell of a `size`-cell square of land that no table stands on or near and that no
    /// earlier call handed out.
    fn free(&mut self, size: i32) -> (i64, i64) {
        let (w, h) = self.size();
        let codes = self.codes();
        let taken = self.table_cells();
        let objects = self.object_cells();
        for margin in [6_i64, 3, 1, 0] {
            let mut blocked = vec![false; (w * h) as usize];
            for &(x, y) in &objects {
                if x >= 0 && y >= 0 && x < i64::from(w) && y < i64::from(h) {
                    blocked[(y as u32 * w + x as u32) as usize] = true;
                }
            }
            for &(tx, ty) in &taken {
                for y in (ty - margin).max(0)..=(ty + margin).min(i64::from(h) - 1) {
                    for x in (tx - margin).max(0)..=(tx + margin).min(i64::from(w) - 1) {
                        blocked[(y as u32 * w + x as u32) as usize] = true;
                    }
                }
            }
            for y in 2..h as i32 - size - 2 {
                for x in 2..w as i32 - size - 2 {
                    let block = CellRect { x0: x, y0: y, x1: x + size - 1, y1: y + size - 1 };
                    let grown = CellRect { x0: x - 1, y0: y - 1, x1: x + size, y1: y + size };
                    if self.used.iter().any(|u| u.overlaps(&grown)) {
                        continue;
                    }
                    let ok = block.cells().all(|(cx, cy)| {
                        let i = (cy as u32 * w + cx as u32) as usize;
                        // Not water or lava (0 to 3), not the swamp and the snowdrifts no walker stands on.
                        codes[i] >= 4 && codes[i] != 9 && codes[i] != 15 && !blocked[i]
                    });
                    if ok {
                        self.used.push(block);
                        return (i64::from(x), i64::from(y));
                    }
                }
            }
        }
        panic!("no free {size}×{size} block of land on map {}", self.map);
    }

    /// The walkable land codes (4 to 12, less the swamp) that no cell of the `blocks` (top left cell and size, each grown by a
    /// cell) has: a paint with one of them always changes its cells, and a fill or a wand of it stays
    /// inside what the test painted.
    fn spare_codes(&mut self, blocks: &[((i64, i64), i64)]) -> Vec<u8> {
        let (w, h) = self.size();
        let codes = self.codes();
        let mut seen = [false; 256];
        for &((bx, by), size) in blocks {
            for y in (by - 1).max(0)..=(by + size).min(i64::from(h) - 1) {
                for x in (bx - 1).max(0)..=(bx + size).min(i64::from(w) - 1) {
                    seen[usize::from(codes[(y as u32 * w + x as u32) as usize])] = true;
                }
            }
        }
        (4..=12).filter(|&c| c != 9 && !seen[usize::from(c)]).collect()
    }

    /// The cached spans and object rows are the ones a fresh read of the text gives.
    fn caches_hold(&self, name: &str) {
        let text = self.text();
        assert!(ed::parse_error(&text).is_none(), "{name}: the map file does not parse: {:?}", ed::parse_error(&text));
        assert!(self.ws.spans(&self.file).unwrap() == ed::spans(&self.file, &text).unwrap(), "{name}: the cached spans drifted");
        assert!(*self.rows() == brush::object_rows(&text), "{name}: the cached object rows drifted");
    }

    /// Runs one operation of a tool and checks it (see the module's text). `op` returns the
    /// `[[object]]` edits the window shows at once (`show_objects`), empty when it shows none.
    fn step(&mut self, name: &str, op: impl FnOnce(&mut Rig) -> Vec<Edit>) {
        let before = self.state();
        let before_text = self.text();
        let steps = self.ws.history.undo_len();
        let shown = op(self);
        let after = self.state();
        let after_text = self.text();
        assert!(before != after, "{name}: nothing changed");
        assert_eq!(self.ws.history.undo_len(), steps + 1, "{name}: one undo step");
        assert!(!self.ws.painting(), "{name}: a stroke is left open");
        self.caches_hold(name);

        // What the window shows at once: the object edits and the painted cells.
        let patched = !shown.is_empty() && self.view.patch_objects(&before_text, &after_text, &shown);
        let (w, _) = self.size();
        let painted: Vec<(u32, u32, u8)> =
            before.codes.iter().zip(&after.codes).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (_, &b))| (i as u32 % w, i as u32 / w, b)).collect();
        if !painted.is_empty() {
            self.view.repaint(&painted);
        }
        let at_once = self.compiled().map(|c| (c.scenario.objects.clone(), c.objects.rows.clone(), c.scenario.terrain.clone()));
        self.build(name);
        self.patched += usize::from(patched);
        if let (Some((objects, rows, terrain)), Some(fresh)) = (at_once, self.compiled()) {
            assert!(terrain == fresh.scenario.terrain, "{name}: the repainted terrain differs from a compile");
            if patched {
                assert!(objects == fresh.scenario.objects, "{name}: the objects shown at once differ from a compile");
                assert!(rows == fresh.objects.rows, "{name}: the object rows shown at once differ from a compile");
            }
        }

        assert!(self.ws.undo().unwrap().is_some(), "{name}: undo");
        let undone = self.state();
        assert!(undone == before, "{name}: undo does not restore {}", undone.diff(&before));
        self.caches_hold(&format!("{name} (undone)"));
        assert!(self.ws.redo().unwrap().is_some(), "{name}: redo");
        let redone = self.state();
        assert!(redone == after, "{name}: redo does not restore {}", redone.diff(&after));
        self.caches_hold(&format!("{name} (redone)"));
        assert_eq!(self.ws.history.undo_len(), steps + 1, "{name}: undo and redo keep the stack");
    }

    /// A tool's commit (`MapTab::commit`): the edits and the cells as one undo step.
    fn commit(&mut self, label: &str, edits: Vec<Edit>, cells: Vec<(i64, i64, u8)>) -> Vec<Edit> {
        let map = self.map.clone();
        brush::commit(&mut self.ws, label, &map, edits.clone(), cells).unwrap_or_else(|e| panic!("{label}: {e}"));
        edits
    }

    /// The selection the canvas has under a cell of the compiled map (`None` without an install).
    fn hit(&self, cell: (i64, i64)) -> Option<Option<Selection>> {
        let compiled = self.compiled()?;
        let pkg = self.ws.package()?;
        let spec = pkg.maps.get(&self.map)?.spec.as_ref()?;
        Some(map::hit(compiled, spec, (cell.0 as i32, cell.1 as i32)))
    }

    /// The plants and massifs of the map on `cell`, as `(kind, sprite)`.
    fn objects_at(&self, cell: (i64, i64)) -> Vec<(String, Option<i64>)> {
        self.rows().iter().filter(|r| r.cell == cell).map(|r| (r.kind.clone(), r.sprite)).collect()
    }
}

fn u(c: (i64, i64)) -> (u32, u32) {
    (c.0 as u32, c.1 as u32)
}

fn rect_mask(w: u32, h: u32, at: (i64, i64), size: i32) -> Mask {
    Mask::of_rect(w, h, CellRect { x0: at.0 as i32, y0: at.1 as i32, x1: at.0 as i32 + size - 1, y1: at.1 as i32 + size - 1 })
}

/// Every Map tab feature, one after another, on the rig's map.
fn drive(rig: &mut Rig) {
    let (w, h) = rig.size();

    // --- The placing tools: Object, Point, Army, Building (twice each of the named ones). ---
    let o = rig.free(3);
    let objects = rig.count(Kind::Object);
    rig.step("place an object", |r| {
        let what = Place::Object { kind: "stones", cell: u(o) };
        let edit = Edit::Insert { at: r.loc(Kind::Object, None, 0), fragment: place::fragment(&r.map, what, None) };
        assert_eq!(r.ws.place(&r.map, what).unwrap(), None);
        vec![edit]
    });
    assert_eq!(rig.count(Kind::Object), objects + 1);
    assert_eq!(rig.objects_at(o), vec![("stones".to_string(), None)]);
    if let Some(c) = rig.compiled() {
        assert!(c.scenario.objects.iter().any(|ob| (i64::from(ob.x), i64::from(ob.y)) == o), "the placed object is on the compiled map");
    }

    let p = rig.free(2);
    let points = rig.count(Kind::Point);
    rig.step("place a point", |r| {
        assert_eq!(r.ws.place(&r.map, Place::Point { cell: u(p) }).unwrap(), None);
        Vec::new()
    });
    assert_eq!(rig.count(Kind::Point), points + 1);

    let mut armies = Vec::new();
    let mut buildings = Vec::new();
    for round in 0..2 {
        let a = rig.free(2);
        let mut id = String::new();
        rig.step("place an army", |r| {
            id = r.ws.place(&r.map, Place::Army { model: "bandits", cell: u(a) }).unwrap().expect("an army has an id");
            Vec::new()
        });
        if let Some(hit) = rig.hit(a) {
            assert_eq!(hit, Some(Selection::Army(id.clone())), "the placed army is on the compiled map (round {round})");
        }
        armies.push((id, a));

        let b = rig.free(6);
        let anchor = (b.0 + 4, b.1 + 4);
        let mut id = String::new();
        rig.step("place a building", |r| {
            id = r.ws.place(&r.map, Place::Building { kind: "village", cell: u(anchor) }).unwrap().expect("a building has an id");
            Vec::new()
        });
        if let Some(hit) = rig.hit(anchor) {
            assert_eq!(hit, Some(Selection::Building(id.clone())), "the placed building is on the compiled map (round {round})");
        }
        buildings.push((id, anchor));
    }
    assert_ne!(armies[0].0, armies[1].0, "each army has its own id");
    assert_ne!(buildings[0].0, buildings[1].0, "each building has its own id");

    // --- Select: a drag moves a table (SetCell), by id and by index. ---
    let to = rig.free(2);
    let army = armies[0].0.clone();
    rig.step("move an army", |r| {
        r.ws.apply(Edit::SetCell { at: r.loc(Kind::Army, Some(&army), 0), cell: (to.0 as i32, to.1 as i32) }).unwrap();
        Vec::new()
    });
    if let Some(hit) = rig.hit(to) {
        assert_eq!(hit, Some(Selection::Army(army.clone())));
    }
    let to = rig.free(6);
    let (building, anchor) = (buildings[0].0.clone(), (to.0 + 4, to.1 + 4));
    rig.step("move a building", |r| {
        r.ws.apply(Edit::SetCell { at: r.loc(Kind::Building, Some(&building), 0), cell: (anchor.0 as i32, anchor.1 as i32) }).unwrap();
        Vec::new()
    });
    if let Some(hit) = rig.hit(anchor) {
        assert_eq!(hit, Some(Selection::Building(building.clone())));
    }
    let to = rig.free(2);
    let last_point = rig.count(Kind::Point) - 1;
    rig.step("move a point", |r| {
        r.ws.apply(Edit::SetCell { at: r.loc(Kind::Point, None, last_point), cell: (to.0 as i32, to.1 as i32) }).unwrap();
        Vec::new()
    });
    assert_eq!(rig.tables(Kind::Point)[last_point]["cell"].as_array().unwrap()[0].as_integer(), Some(to.0));
    let to = rig.free(2);
    let last_object = rig.count(Kind::Object) - 1;
    rig.step("move an object", |r| {
        let edit = Edit::SetCell { at: r.loc(Kind::Object, None, last_object), cell: (to.0 as i32, to.1 as i32) };
        r.ws.apply(edit.clone()).unwrap();
        vec![edit]
    });
    assert_eq!(rig.objects_at(to), vec![("stones".to_string(), None)]);
    let stones = to;
    let to = rig.free(2);
    rig.step("move the hero", |r| {
        r.ws.apply(Edit::SetCell { at: r.loc(Kind::Hero, None, 0), cell: (to.0 as i32, to.1 as i32) }).unwrap();
        Vec::new()
    });
    if let Some(hit) = rig.hit(to) {
        assert_eq!(hit, Some(Selection::Hero));
    }

    // --- The side panel's edits: a value, an array, a key removed. ---
    rig.step("set a new key", |r| {
        r.ws.apply(Edit::SetValue { at: r.loc(Kind::Army, Some(&army), 0), key: "gold".into(), value: Value::from(77_i64) }).unwrap();
        Vec::new()
    });
    rig.step("set a key again", |r| {
        r.ws.apply(Edit::SetValue { at: r.loc(Kind::Army, Some(&army), 0), key: "gold".into(), value: Value::from(78_i64) }).unwrap();
        Vec::new()
    });
    let army_table = |r: &Rig| r.tables(Kind::Army).into_iter().find(|t| t["id"].as_str() == Some(&army)).unwrap();
    assert_eq!(army_table(rig)["gold"].as_integer(), Some(78));
    rig.step("set the troops", |r| {
        let troop = |unit: &str, count: i64| {
            let mut t = toml_edit::InlineTable::new();
            t.insert("unit", Value::from(unit));
            t.insert("level", Value::from(1_i64));
            t.insert("count", Value::from(count));
            Value::InlineTable(t)
        };
        let items = vec![troop("dt:militiaman", 5), troop("dt:militiaman", 2)];
        r.ws.apply(Edit::SetArray { at: r.loc(Kind::Army, Some(&army), 0), key: "troops".into(), items }).unwrap();
        Vec::new()
    });
    assert_eq!(army_table(rig)["troops"].as_array().unwrap().len(), 2);
    rig.step("remove a key", |r| {
        r.ws.apply(Edit::RemoveKey { at: r.loc(Kind::Army, Some(&army), 0), key: "gold".into() }).unwrap();
        Vec::new()
    });
    assert!(army_table(rig).get("gold").is_none());
    rig.step("set the hero's gold", |r| {
        r.ws.apply(Edit::SetValue { at: r.loc(Kind::Hero, None, 0), key: "gold".into(), value: Value::from(123_i64) }).unwrap();
        Vec::new()
    });
    assert_eq!(rig.tables(Kind::Hero)[0]["gold"].as_integer(), Some(123));
    rig.step("set a building's income", |r| {
        r.ws.apply(Edit::SetValue { at: r.loc(Kind::Building, Some(&building), 0), key: "income".into(), value: Value::from(5_i64) }).unwrap();
        Vec::new()
    });

    // --- Terrain: a stroke of two samples, a paint limited to the selection, the eyedropper. ---
    let t = rig.free(6);
    let c = rig.spare_codes(&[(t, 6)]);
    assert!(c.len() >= 4, "four land codes the block does not have: {c:?}");
    rig.step("paint a terrain stroke", |r| {
        let first = brush::footprint(t.0 + 1, t.1 + 1, 2, Shape::Square);
        let drag = brush::stroke((t.0 + 1, t.1 + 1), (t.0 + 4, t.1 + 3), 3, Shape::Round);
        r.ws.paint(&r.map, &first, c[0]).unwrap();
        r.ws.paint(&r.map, &drag, c[0]).unwrap();
        r.ws.paint_end();
        Vec::new()
    });
    assert_eq!(rig.code_at((t.0 + 1, t.1 + 1)), c[0]);
    if let Some(compiled) = rig.compiled() {
        // The eyedropper reads the compiled map's cell.
        assert_eq!(compiled.scenario.terrain_at(t.0 as u32 + 4, t.1 as u32 + 3), Some(c[0]));
    }
    let only = rect_mask(w, h, t, 2);
    let outside = rig.code_at((t.0 + 4, t.1 + 4));
    rig.step("paint only in the selection", |r| {
        let cells = select::keep_inside(brush::footprint(t.0 + 2, t.1 + 2, 5, Shape::Square), Some(&only));
        assert_eq!(cells.len(), 4);
        r.ws.paint(&r.map, &cells, c[1]).unwrap();
        r.ws.paint_end();
        Vec::new()
    });
    assert_eq!(rig.code_at(t), c[1]);
    assert_eq!(rig.code_at((t.0 + 4, t.1 + 4)), outside, "a cell outside the selection is not painted");

    // --- Fill: the region of the clicked cell, and the region inside a selection. ---
    rig.step("fill", |r| {
        let codes = r.codes();
        let region = brush::flood(&codes, w, h, u(t));
        assert_eq!(region.len(), 4, "the four cells painted inside the selection");
        let cells = region.into_iter().map(|(x, y)| (i64::from(x), i64::from(y), c[2])).collect();
        r.commit("fill", Vec::new(), cells)
    });
    assert_eq!(rig.code_at((t.0 + 1, t.1 + 1)), c[2]);
    let half = Mask::of_rect(w, h, CellRect { x0: t.0 as i32, y0: t.1 as i32, x1: t.0 as i32 + 1, y1: t.1 as i32 });
    rig.step("fill inside the selection", |r| {
        let codes = r.codes();
        let region = select::flood_within(&codes, w, h, u(t), &half);
        assert_eq!(region.len(), 2);
        let cells = region.into_iter().map(|(x, y)| (i64::from(x), i64::from(y), c[3])).collect();
        r.commit("fill", Vec::new(), cells)
    });
    assert_eq!((rig.code_at(t), rig.code_at((t.0, t.1 + 1))), (c[3], c[2]));

    // --- Hills: a hill, a hill over it (the old one goes), the erase of the Hills page. ---
    let hl = rig.free(6);
    let centre = brush::hill_centre(hl.0 + 2, hl.1 + 2, 3);
    rig.step("a hill", |r| {
        let edits = brush::hill_edits(&r.file, &r.rows(), centre, 3);
        r.commit("hills", edits, Vec::new())
    });
    assert_eq!(rig.objects_at(centre), vec![("hills".to_string(), Some(30))]);
    rig.step("a hill over a hill", |r| {
        let edits = brush::hill_edits(&r.file, &r.rows(), centre, 2);
        assert_eq!(edits.len(), 2, "the old hill is removed, the new one added");
        r.commit("hills", edits, Vec::new())
    });
    assert_eq!(rig.objects_at(centre), vec![("hills".to_string(), Some(20))]);
    rig.step("erase a hill by a cell of its footprint", |r| {
        let edits = brush::hill_erase_edits(&r.file, &r.rows(), (centre.0 - 1, centre.1 - 1));
        assert_eq!(edits.len(), 1);
        r.commit("erase", edits, Vec::new())
    });
    assert!(rig.objects_at(centre).is_empty());

    // --- Eraser over hills: two hills under a stroke of many cells go, each once; the object the
    // file has after them stays. ---
    let (h1, h2) = ((hl.0 + 1, hl.1 + 1), (hl.0 + 5, hl.1 + 2));
    rig.step("two hills", |r| {
        let mut edits = brush::hill_edits(&r.file, &r.rows(), h1, 2);
        edits.extend(brush::hill_edits(&r.file, &r.rows(), h2, 3));
        r.commit("hills", edits, Vec::new())
    });
    let witness = (hl.0 + 1, hl.1 + 4);
    rig.step("an object after the hills", |r| {
        let what = Place::Object { kind: "stones", cell: u(witness) };
        let edit = Edit::Insert { at: r.loc(Kind::Object, None, 0), fragment: place::fragment(&r.map, what, None) };
        r.ws.place(&r.map, what).unwrap();
        vec![edit]
    });
    let objects = rig.count(Kind::Object);
    rig.step("the eraser over two hills", |r| {
        let cells = brush::stroke(hl, (hl.0 + 4, hl.1 + 1), 2, Shape::Square);
        assert!(brush::plant_erase_edits(&r.file, &r.rows(), &cells).is_empty(), "no plant under the stroke");
        let edits = brush::hills_erase_edits(&r.file, &r.rows(), &cells);
        assert_eq!(edits.len(), 2, "each hill once");
        // A removal per covered cell would name a hill again after its table is gone, and take the
        // table that moved into its place.
        let per_cell: Vec<Edit> = cells.iter().flat_map(|&c| brush::hill_erase_edits(&r.file, &r.rows(), c)).collect();
        assert!(per_cell.len() > edits.len(), "a hill is under several cells of the stroke");
        let right = edits.iter().try_fold(r.text(), |t, e| ed::apply_to_text(&t, e)).unwrap();
        let wrong = per_cell.iter().try_fold(r.text(), |t, e| ed::apply_to_text(&t, e));
        assert!(wrong.as_ref() != Ok(&right), "a removal per cell is not the erase");
        println!("{}: a removal per covered cell {}", r.map, if wrong.is_ok() { "removes other objects" } else { "is refused" });
        r.commit("erase", edits, Vec::new())
    });
    assert_eq!(rig.count(Kind::Object), objects - 2);
    assert!(rig.objects_at(h1).is_empty() && rig.objects_at(h2).is_empty());
    assert_eq!(rig.objects_at(witness).len(), 1, "the object after the hills stays");
    assert_eq!(rig.objects_at(stones).len(), 1);

    // --- Forests: a stroke, tree replacement, a thicket, the eraser. ---
    let f = rig.free(6);
    let cells = brush::stroke((f.0 + 1, f.1 + 1), (f.0 + 4, f.1 + 1), 2, Shape::Square);
    rig.step("a forest stroke", |r| {
        let planted = brush::scatter(&cells, 100, 7);
        let edits = brush::forest_edits(&r.file, &r.rows(), &planted, Forest::Family(2), false, 2);
        r.commit("forests", edits, Vec::new())
    });
    for &c in &cells {
        assert_eq!(rig.objects_at(c).iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), vec!["trees"], "a tree on {c:?}");
    }
    let objects = rig.count(Kind::Object);
    rig.step("tree replacement", |r| {
        let wide = brush::stroke((f.0 + 1, f.1 + 1), (f.0 + 4, f.1 + 3), 2, Shape::Square);
        let edits = brush::forest_edits(&r.file, &r.rows(), &wide, Forest::Family(9), true, 2);
        r.commit("forests", edits, Vec::new())
    });
    assert_eq!(rig.count(Kind::Object), objects, "only the cells with trees are planted again");
    assert_eq!(rig.objects_at(cells[0])[0].0, "dead_trees");
    rig.step("a thicket over a tree", |r| {
        let edits = brush::forest_edits(&r.file, &r.rows(), &cells[..2], Forest::Thicket, false, 1);
        r.commit("forests", edits, Vec::new())
    });
    assert_eq!(rig.objects_at(cells[0]), vec![("thicket".to_string(), None)]);
    rig.step("the eraser over plants", |r| {
        let edits = brush::plant_erase_edits(&r.file, &r.rows(), &cells[..4]);
        assert_eq!(edits.len(), 4);
        r.commit("erase", edits, Vec::new())
    });
    assert_eq!(rig.count(Kind::Object), objects - 4);
    assert!(rig.objects_at(cells[1]).is_empty() && !rig.objects_at(cells[4]).is_empty());

    // --- Building, erase mode: the building whose footprint covers the cell goes. ---
    let (doomed, anchor) = buildings[1].clone();
    let count = rig.count(Kind::Building);
    rig.step("erase a building", |r| {
        let ids = match r.compiled() {
            Some(c) => {
                let all: Vec<brush::BuildingFootprint> = c
                    .names
                    .buildings
                    .iter()
                    .filter_map(|(id, n)| c.scenario.buildings.get(*n as usize - 1).map(|b| (id.clone(), (b.x as i32, b.y as i32), (b.size_x.max(1) as i32, b.size_y.max(1) as i32))))
                    .collect();
                brush::building_erase_ids(&all, (anchor.0 as i32, anchor.1 as i32))
            }
            None => vec![doomed.clone()],
        };
        assert_eq!(ids, vec![doomed.clone()]);
        let edits = ids.into_iter().map(|id| Edit::Remove { at: r.loc(Kind::Building, Some(&id), 0) }).collect();
        r.commit("delete building", edits, Vec::new())
    });
    assert_eq!(rig.count(Kind::Building), count - 1);
    if let Some(hit) = rig.hit(anchor) {
        assert_eq!(hit, None, "the building is gone from the compiled map");
    }

    // --- The selection tools and their actions. A block with an army, a point, an object and a tree. ---
    let s = rig.free(6);
    let q = rig.free(6);
    let k = rig.spare_codes(&[(s, 6), (q, 6)])[0];
    let mut sel_army = String::new();
    rig.step("an army in the block", |r| {
        sel_army = r.ws.place(&r.map, Place::Army { model: "bandits", cell: u((s.0 + 1, s.1 + 1)) }).unwrap().unwrap();
        Vec::new()
    });
    rig.step("a point in the block", |r| {
        r.ws.place(&r.map, Place::Point { cell: u((s.0 + 3, s.1 + 1)) }).unwrap();
        Vec::new()
    });
    rig.step("plants in the block", |r| {
        let edits = brush::forest_edits(&r.file, &r.rows(), &[(s.0 + 1, s.1 + 3), (s.0 + 3, s.1 + 3)], Forest::Family(1), false, 1);
        r.commit("forests", edits, Vec::new())
    });
    rig.step("terrain in the block", |r| {
        r.ws.paint(&r.map, &brush::footprint(s.0 + 1, s.1 + 4, 2, Shape::Square), k).unwrap();
        r.ws.paint_end();
        Vec::new()
    });
    let counts = |r: &Rig| [Kind::Building, Kind::Army, Kind::Point, Kind::Object].map(|k| r.count(k));
    let had = counts(rig);

    // Marquee, then Copy: nothing changes, the clip holds the block's tables.
    let marquee = rect_mask(w, h, s, 6);
    let (state, steps) = (rig.state(), rig.ws.history.undo_len());
    let clip = region::copy_selection(&mut rig.ws, &rig.map, &marquee, &Target::all()).unwrap();
    assert!(rig.state() == state && rig.ws.history.undo_len() == steps, "a copy changes nothing");
    let kinds = |kind| clip.tables.iter().filter(|t| t.kind == kind).count();
    assert_eq!((clip.tables.len(), kinds(Kind::Army), kinds(Kind::Point), kinds(Kind::Object)), (4, 1, 1, 2));

    // Paste on a free block: the tables come with new ids, the terrain with them.
    rig.step("paste", |r| {
        assert_eq!(region::paste_to(&mut r.ws, &r.map, &clip, q, &Target::all()).unwrap(), 4);
        Vec::new()
    });
    assert_eq!(counts(rig), [had[0], had[1] + 1, had[2] + 1, had[3] + 2]);
    assert_eq!(rig.code_at((q.0 + 1, q.1 + 4)), k, "the pasted terrain");
    if let Some(hit) = rig.hit((q.0 + 1, q.1 + 1)) {
        assert!(matches!(hit, Some(Selection::Army(ref id)) if *id != sel_army), "the pasted army has its own id: {hit:?}");
    }

    // Lasso, then Cut: the pasted block's contents go to the clip; Paste in place brings them back.
    let lasso = {
        let (x0, y0, x1, y1) = (q.0 as f64 - 0.2, q.1 as f64 - 0.2, q.0 as f64 + 6.2, q.1 as f64 + 6.2);
        Mask::of_polygon(w, h, &[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
    };
    assert_eq!(lasso.count(), 36);
    let mut cut = None;
    rig.step("cut", |r| {
        cut = Some(region::cut(&mut r.ws, &r.map, &lasso, &Target::all()).unwrap());
        Vec::new()
    });
    let cut = cut.unwrap();
    assert_eq!(cut.tables.len(), 4);
    assert_eq!(counts(rig), had);
    assert_eq!(rig.code_at((q.0 + 1, q.1 + 4)), region::CLEARED);
    rig.step("paste in place", |r| {
        assert_eq!(region::paste_to(&mut r.ws, &r.map, &cut, q, &Target::all()).unwrap(), 4);
        Vec::new()
    });
    assert_eq!(counts(rig), [had[0], had[1] + 1, had[2] + 1, had[3] + 2]);

    // Delete on the object layer only (the other layers hidden or locked): only the plants go.
    let objects_only = Target { terrain: false, objects: true, buildings: false, armies: false, points: false, within: None };
    rig.step("delete the objects of the selection", |r| {
        assert_eq!(region::clear(&mut r.ws, &r.map, &lasso, &objects_only, "delete").unwrap(), 2);
        Vec::new()
    });
    assert_eq!(counts(rig), [had[0], had[1] + 1, had[2] + 1, had[3]]);
    assert_eq!(rig.code_at((q.0 + 1, q.1 + 4)), k, "the terrain layer is left alone");

    // Wand, then Delete on every layer: the wand takes the cells of one terrain, the delete clears them.
    let wand = {
        let codes = rig.codes();
        Mask::of_wand(&codes, w, h, u((q.0 + 1, q.1 + 4)), true)
    };
    assert_eq!(wand.count(), 4, "the wand takes the four pasted cells");
    rig.step("delete the wand's cells", |r| {
        region::clear(&mut r.ws, &r.map, &wand, &Target::all(), "delete").unwrap();
        Vec::new()
    });
    assert_eq!(rig.code_at((q.0 + 1, q.1 + 4)), region::CLEARED);
    rig.step("delete the rest of the selection", |r| {
        assert_eq!(region::clear(&mut r.ws, &r.map, &lasso, &Target::all(), "delete").unwrap(), 2);
        Vec::new()
    });
    assert_eq!(counts(rig), had);

    // Stamp: the selection saved as a stamp reads back, and is stamped inside a selection only.
    region::save_stamp(&rig.ws.root, "feature test", &clip).unwrap();
    let stamp = region::list_stamps(&rig.ws.root).into_iter().find(|st| st.name == "feature test").expect("the stamp is listed");
    assert!(stamp.clip == clip, "the stamp reads back as it was saved");
    let within = Target { within: Some(rect_mask(w, h, q, 3)), ..Target::all() };
    rig.step("stamp inside the selection", |r| {
        assert_eq!(region::paste_to(&mut r.ws, &r.map, &stamp.clip, q, &within).unwrap(), 1, "only the army's cell is inside");
        Vec::new()
    });
    assert_eq!(counts(rig), [had[0], had[1] + 1, had[2], had[3]]);

    // --- Burn everything: the live trees die, the ground above the water is scorched. ---
    let mut burn = std::time::Duration::ZERO;
    rig.step("burn everything", |r| {
        let edits = brush::burn_tree_edits(&r.file, &r.rows());
        let codes = r.codes();
        let cells = brush::burn_cells(&codes, w);
        assert!(!edits.is_empty() && !cells.is_empty());
        let started = std::time::Instant::now();
        let shown = r.commit("burn everything", edits, cells);
        burn = started.elapsed();
        shown
    });
    println!("burn everything on {}: {} objects, the commit takes {burn:?}", rig.map, rig.count(Kind::Object));
    assert!(rig.rows().iter().all(|r| r.kind != "trees"), "no live tree is left");
    println!("{}: {} steps had their object edits shown at once", rig.map, rig.patched);
    assert!(rig.compiled().is_none() || rig.patched >= 8, "the object edits are shown at once: {}", rig.patched);
    assert!(rig.codes().iter().all(|&c| !(4..=15).contains(&c) || c == brush::SCORCHED));
}

/// Another map of the package is edited and compiled, then the first one again: the caches are per
/// file, and undo walks back through both.
fn switch_maps(rig: &mut Rig) {
    let pkg = rig.ws.package().unwrap();
    let Some(other) = map::map_ids(&pkg).into_iter().find(|m| *m != rig.map) else { return };
    let other_file = format!("maps/{other}/map.toml");
    let before = rig.ws.text_of(&other_file).unwrap();
    let cell = {
        let i = rig.ws.open_terrain(&other).unwrap();
        let t = &rig.ws.terrains[i].terrain;
        let i = t.cells.iter().position(|&c| c >= 4).expect("land on the other map") as u32;
        (i % t.width, i / t.width)
    };
    rig.step("edit another map", |r| {
        r.ws.place(&other, Place::Object { kind: "stones", cell }).unwrap();
        Vec::new()
    });
    let fast = build::run_fast(rig.ws.job(Some(other.clone()), "en", rig.install.clone())).unwrap();
    if let Some(Err(report)) = &fast.compiled {
        panic!("the other map does not compile:\n{}", report.to_text());
    }
    let text = rig.ws.text_of(&other_file).unwrap();
    assert!(rig.ws.spans(&other_file).unwrap() == ed::spans(&other_file, &text).unwrap());
    let p = rig.free(2);
    rig.step("back on the first map", |r| {
        r.ws.place(&r.map, Place::Point { cell: u(p) }).unwrap();
        Vec::new()
    });
    rig.ws.undo().unwrap();
    rig.ws.undo().unwrap();
    assert_eq!(rig.ws.text_of(&other_file).unwrap(), before, "undo reaches the other map's edit");
    rig.ws.redo().unwrap();
    rig.ws.redo().unwrap();
}

/// Save, then a fresh workspace on the folder: the same texts and terrain, nothing dirty, and it builds.
fn save_and_reload(mut rig: Rig) {
    let state = rig.state();
    rig.ws.save_all().unwrap();
    assert!(!rig.ws.any_dirty(), "a save leaves nothing dirty");
    assert!(rig.ws.undo().unwrap().is_some() && rig.ws.any_dirty(), "an undo after a save is a change to save");
    rig.ws.redo().unwrap();
    assert!(!rig.ws.any_dirty(), "the redo is the saved state again");
    let objects = rig.compiled().map(|c| c.scenario.objects.clone());
    let (root, map, checks, base) = (rig.ws.root.clone(), rig.map.clone(), rig.checks, rig.base_errors);
    drop(rig);
    let mut again = Rig::open(&root, &map, checks);
    let reloaded = again.state();
    assert!(reloaded == state, "the reload differs in {}", reloaded.diff(&state));
    assert!(!again.ws.any_dirty());
    assert!(again.base_errors <= base, "the saved package has new errors");
    if let (Some(objects), Some(c)) = (objects, again.compiled()) {
        assert!(objects == c.scenario.objects, "the saved map compiles to the objects shown before the save");
    }
}

/// A package made by «Новый пакет» (`newpkg`): 50×50 grass, one army, no building, point or object.
#[test]
fn every_map_feature_works_on_a_new_package() {
    let scratch = Scratch::new(None, "new");
    let root = newpkg::create(&scratch.0, "Feature Test").unwrap();
    let mut rig = Rig::open(&root, "main", true);
    assert_eq!(rig.base_errors, 0);
    drive(&mut rig);
    switch_maps(&mut rig);
    save_and_reload(rig);
}

/// A hand-written package with several maps, comments and sorted objects.
#[test]
fn every_map_feature_works_on_pepelnaya_marka() {
    let scratch = Scratch::new(None, "marka");
    let root = scratch.0.join("pkg");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/pepelnaya-marka"), &root);
    let mut rig = Rig::open(&root, "marka", true);
    drive(&mut rig);
    switch_maps(&mut rig);
    save_and_reload(rig);
}

/// A real imported map: `STUDIO_FEATURE_PKG` is its package folder (copied, never edited in place),
/// `STUDIO_FEATURE_TMP` the folder for the copy, `STUDIO_FEATURE_MAP` its map id (the package's first
/// map when not set). `cargo test --profile fasttest --lib studio::feature_tests -- --ignored --nocapture`.
#[test]
#[ignore = "needs a real package: see the STUDIO_FEATURE_* variables"]
fn every_map_feature_works_on_a_real_imported_map() {
    let (Ok(pkg), Ok(tmp)) = (std::env::var("STUDIO_FEATURE_PKG"), std::env::var("STUDIO_FEATURE_TMP")) else {
        println!("STUDIO_FEATURE_PKG and STUDIO_FEATURE_TMP are not set");
        return;
    };
    let scratch = Scratch::new(Some(Path::new(&tmp)), "real");
    let root = scratch.0.join("pkg");
    copy_dir(Path::new(&pkg), &root);
    let map = std::env::var("STUDIO_FEATURE_MAP").ok().unwrap_or_else(|| {
        let mut ws = Workspace::open(&root).unwrap();
        ws.rebuild().unwrap();
        map::map_ids(&ws.package().unwrap()).into_iter().next().expect("the package has a map")
    });
    let mut rig = Rig::open(&root, &map, false);
    let started = std::time::Instant::now();
    drive(&mut rig);
    println!("every feature on {map}: {:?}", started.elapsed());
    assert!(rig.errors() <= rig.base_errors, "the edits added errors");
    save_and_reload(rig);
}

/// The texts every edit kind is tried on: Unix lines, Windows lines, and no line break at the end.
fn line_ending_fixtures() -> Vec<(&'static str, String)> {
    let unix = "title = \"x\"\n\n# the hero\n[hero]\ncell = [1, 2] # start\ngold = 5\n\n# an army\n[[army]]\nid = \"toll\"\ncell = [5, 6]\ngold = 3 # pay\ntroops = [\n    { unit = \"a\", level = 1, count = 2 },\n]\n\n[[army]]\nid = \"b\"\ncell = [7, 7]\n\n[[point]]\ncell = [9, 9]\nradius = 3\n\n[[object]]\nkind = \"trees\"\ncell = [2, 2]\nsprite = 4\n\n[[object]]\nkind = \"hills\"\ncell = [3, 3]\nsprite = 20\n";
    vec![("unix", unix.to_string()), ("windows", unix.replace('\n', "\r\n")), ("no last line break", unix.trim_end().to_string())]
}

/// Every edit kind through the cached spans gives the text of the full path, and spans a fresh read
/// gives, whatever the file's line ends; the text still parses and an undo restores it.
#[test]
fn every_edit_kind_keeps_the_text_right_for_any_line_ends() {
    let file = "maps/x/map.toml";
    let at = |kind, id: Option<&str>, index| Locator { file: file.to_string(), kind, id: id.map(str::to_string), index };
    let edits = vec![
        Edit::SetCell { at: at(Kind::Hero, None, 0), cell: (4, 4) },
        Edit::SetCell { at: at(Kind::Army, Some("toll"), 0), cell: (8, 8) },
        Edit::SetValue { at: at(Kind::Army, Some("toll"), 0), key: "gold".into(), value: Value::from(9_i64) },
        Edit::SetValue { at: at(Kind::Army, Some("b"), 0), key: "gold".into(), value: Value::from(1_i64) },
        Edit::SetArray { at: at(Kind::Army, Some("toll"), 0), key: "troops".into(), items: vec![Value::from("x"), Value::from("y")] },
        Edit::RemoveKey { at: at(Kind::Army, Some("toll"), 0), key: "gold".into() },
        Edit::RemoveKey { at: at(Kind::Point, None, 0), key: "radius".into() },
        Edit::SetCell { at: at(Kind::Object, None, 1), cell: (6, 6) },
        Edit::Insert { at: at(Kind::Object, None, 0), fragment: "[[object]]\nkind = \"stones\"\ncell = [1, 1]\n".into() },
        Edit::Insert { at: at(Kind::Building, Some("v"), 0), fragment: "[[building]]\nid = \"v\"\ntype = \"village\"\ncell = [4, 4]\n".into() },
        Edit::Remove { at: at(Kind::Object, None, 0) },
        Edit::Remove { at: at(Kind::Army, Some("b"), 0) },
        Edit::Remove { at: at(Kind::Object, None, 1) },
    ];
    for (name, start) in line_ending_fixtures() {
        // Each edit alone on the text as it was read (a full-path edit prints the text with Unix line
        // ends and a last line break, so only the first edit of a chain sees the other two).
        for (n, edit) in edits.iter().enumerate() {
            let full = ed::apply_to_text(&start, edit).unwrap_or_else(|e| panic!("{name}, edit {n} alone: {e}"));
            assert!(ed::parse_error(&full).is_none(), "{name}, edit {n} alone: the text does not parse");
            let mut cached = ed::spans(file, &start).unwrap();
            let fast = ed::edit_in_place(&start, &mut cached, edit);
            if matches!(edit, Edit::Insert { .. } | Edit::Remove { .. }) {
                assert!(fast.is_some(), "{name}, edit {n} alone: an insert or a removal takes the fast path");
            }
            if let Some((fast, _)) = fast {
                assert_eq!(fast, full, "{name}, edit {n} alone: the fast path's text");
                assert_eq!(cached, ed::spans(file, &full).unwrap(), "{name}, edit {n} alone: the spans");
            }
            let lone = full.replace("\r\n", "").matches(['\r', '\n']).count();
            assert!(name != "windows" || lone == 0 || !full.contains('\r') || matches!(edit, Edit::Insert { .. }), "{name}, edit {n} alone: mixed line ends");
        }
        // All of them one after another.
        let mut text = start.clone();
        let mut cached = ed::spans(file, &text).unwrap();
        for (n, edit) in edits.iter().enumerate() {
            let full = ed::apply_to_text(&text, edit).unwrap_or_else(|e| panic!("{name}, edit {n}: {e}"));
            assert!(ed::parse_error(&full).is_none(), "{name}, edit {n}: the text does not parse");
            match ed::edit_in_place(&text, &mut cached, edit) {
                Some((fast, _)) => assert_eq!(fast, full, "{name}, edit {n}: the fast path's text"),
                None => cached = ed::spans(file, &full).unwrap(),
            }
            assert_eq!(cached, ed::spans(file, &full).unwrap(), "{name}, edit {n}: the spans");
            text = full;
        }
        let parsed: toml::Table = text.parse().unwrap();
        assert_eq!(parsed["army"].as_array().unwrap().len(), 1, "{name}");
        assert_eq!(parsed["object"].as_array().unwrap().len(), 1, "{name}");
        assert_eq!(parsed["building"].as_array().unwrap().len(), 1, "{name}");
    }
}

/// The table spans a build hands to the workspace are the spans of the text, also for a map that is
/// open (an overlay of the build): with empty spans a second placed building would take the first
/// one's id.
#[test]
fn a_build_of_an_open_map_keeps_its_table_spans() {
    let scratch = Scratch::new(None, "spans");
    let root = newpkg::create(&scratch.0, "Spans Test").unwrap();
    let mut ws = Workspace::open(&root).unwrap();
    let file = "maps/main/map.toml";
    let first = ws.place("main", Place::Building { kind: "village", cell: (10, 10) }).unwrap().unwrap();
    let fast = build::run_fast(ws.job(Some("main".into()), "en", None)).unwrap();
    let built = fast.spans.as_ref().expect("the shown map's spans").spans.clone();
    let text = ws.text_of(file).unwrap();
    assert_eq!(built, ed::spans(file, &text).unwrap(), "the build's spans are the text's");
    ws.install_fast(fast).expect("the build is taken");
    assert_eq!(ws.spans(file).unwrap(), ed::spans(file, &text).unwrap(), "the workspace's spans after the build");
    let second = ws.place("main", Place::Building { kind: "village", cell: (20, 20) }).unwrap().unwrap();
    assert_ne!(first, second, "the second building has its own id");
}

/// What an edit costs right after a build of an open map (the window's state after every edit), on
/// the map of `STUDIO_FEATURE_PKG`: a move through the spans the build handed over, and the object
/// rows a brush asks for. Prints the times.
#[test]
#[ignore = "needs a real package: see the STUDIO_FEATURE_* variables"]
fn perf_edit_after_a_build() {
    let (Ok(pkg), Ok(tmp)) = (std::env::var("STUDIO_FEATURE_PKG"), std::env::var("STUDIO_FEATURE_TMP")) else {
        println!("STUDIO_FEATURE_PKG and STUDIO_FEATURE_TMP are not set");
        return;
    };
    let scratch = Scratch::new(Some(Path::new(&tmp)), "perf");
    let root = scratch.0.join("pkg");
    copy_dir(Path::new(&pkg), &root);
    let mut ws = Workspace::open(&root).unwrap();
    ws.rebuild().unwrap();
    let map = map::map_ids(&ws.package().unwrap()).into_iter().next().unwrap();
    let file = format!("maps/{map}/map.toml");
    let hero = Locator { file: file.clone(), kind: Kind::Hero, id: None, index: 0 };
    ws.apply(Edit::SetCell { at: hero.clone(), cell: (3, 3) }).unwrap();
    ws.object_rows(&file).unwrap();
    for round in 0..3 {
        let fast = build::run_fast(ws.job(Some(map.clone()), "en", None)).unwrap();
        ws.install_fast(fast).unwrap();
        let started = std::time::Instant::now();
        ws.apply(Edit::SetCell { at: hero.clone(), cell: (4 + round, 4) }).unwrap();
        let moved = started.elapsed();
        let fast = build::run_fast(ws.job(Some(map.clone()), "en", None)).unwrap();
        ws.install_fast(fast).unwrap();
        let started = std::time::Instant::now();
        let rows = ws.object_rows(&file).unwrap().len();
        println!("after a build: a move {moved:?}, the object rows ({rows}) {:?}", started.elapsed());
    }
}
