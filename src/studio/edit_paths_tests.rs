//! Edit-path tests: each «Сюжет» edit is applied the way the UI applies it (one undo step per
//! `Step`), saved, re-read in a fresh Workspace and checked for no new errors, then undone and
//! compared byte by byte with the pack as copied.
//!
//! Actions with no UI caller yet (new dialog, move choice, set choice key, wire choice and trigger)
//! are tested at the model level and marked so.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::doc::DocEdit;
use super::story::{self, Row, Section, Step};
use super::templates::TEMPLATES;
use super::vars;
use super::Workspace;
use crate::pack::load::Package;
use toml_edit::Value;

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs").join(name)
}

/// Where cases are built: `RAZDOR_STUDIO_TEST_DIR` when set, else the system temp folder.
fn scratch_base() -> PathBuf {
    std::env::var_os("RAZDOR_STUDIO_TEST_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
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

/// Every file under `root` with its bytes, keyed by the path relative to `root`.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// One edit case: a fresh copy of a pack, opened as a Workspace, with its starting state recorded.
struct Case {
    dir: PathBuf,
    ws: Workspace,
    before: BTreeMap<String, Vec<u8>>,
    baseline: usize,
    created: Vec<String>,
    steps: usize,
}

impl Case {
    fn new(pack: &str, case: &str) -> Case {
        let dir = scratch_base().join(case);
        let _ = fs::remove_dir_all(&dir);
        copy_dir(&example(pack), &dir);
        let before = snapshot(&dir);
        let mut ws = Workspace::open(dir.clone()).unwrap();
        let (baseline, _) = ws.check().unwrap();
        Case { dir, ws, before, baseline, created: Vec::new(), steps: 0 }
    }

    /// Applies steps the way the UI does: one Workspace apply (one undo entry) per step.
    fn apply(&mut self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Create(file, text) => {
                    self.ws.create_text_file(&file, &text, "new trigger").unwrap();
                    self.created.push(file);
                }
                Step::Edit(file, edits) => {
                    self.ws.apply_doc(&file, "edit", &edits).unwrap();
                }
            }
            self.steps += 1;
        }
    }

    /// One undo step: a set of edits of one file, as `Workspace::apply_doc` takes them in the UI.
    fn apply_edits(&mut self, file: &str, edits: Vec<DocEdit>) {
        self.ws.apply_doc(file, "edit", &edits).unwrap();
        self.steps += 1;
    }

    /// Saves, re-reads the folder in a fresh Workspace and checks it has no new errors.
    fn saved_clean(&mut self) {
        self.saved_clean_allowing(None);
    }

    /// As `saved_clean`, but the errors whose message names `placeholder` are allowed too.
    fn saved_clean_allowing(&mut self, placeholder: Option<&str>) {
        self.ws.save_all().unwrap();
        let mut fresh = Workspace::open(self.dir.clone()).unwrap();
        let (errors, _) = fresh.check().unwrap();
        let allowed = placeholder.map_or(0, |p| fresh.problems.iter().filter(|x| x.message.contains(p)).count());
        if errors > self.baseline + allowed {
            for p in &fresh.problems {
                eprintln!("{:?}:{:?} {:?}", p.file, p.line, p.message);
            }
        }
        assert!(errors <= self.baseline + allowed, "{errors} errors after save, baseline {}", self.baseline);
    }

    /// Undoes every step, saves, and checks the folder is the pack again.
    fn undo_back(&mut self) {
        for _ in 0..self.steps {
            self.ws.undo().unwrap();
        }
        assert!(matches!(self.ws.undo(), Ok(None)), "undo past the first change must do nothing");
        self.steps = 0;
        self.ws.save_all().unwrap();
        let now = snapshot(&self.dir);
        for (path, bytes) in &self.before {
            assert_eq!(now.get(path), Some(bytes), "{path} differs from the pack after undo");
        }
        for (path, bytes) in &now {
            if self.before.contains_key(path) {
                continue;
            }
            // A created file that Workspace cannot delete must at least be empty.
            assert!(self.created.contains(path) && bytes.is_empty(), "extra file after undo: {path}");
            eprintln!("note: {path} stays after undo as an empty file (Workspace cannot delete it)");
        }
    }
}

/// The id and the package file of the trigger on `map`.
fn trigger_on(pkg: &Package, map: &str) -> (String, String) {
    let t = pkg.triggers.iter().find(|t| t.value.map.as_deref() == Some(map)).expect("a trigger on the map");
    (t.value.id.clone(), t.file.clone())
}

/// A new `when` row of a map pick: the event with its `at` value, as the UI builds it.
fn at_row(at: Value) -> Row {
    let mut row = story::event_row("hero_enters", &[]);
    row.insert("at", at);
    row
}

#[test]
fn new_blank_trigger_on_hello_story_map_without_trigger_file() {
    let mut c = Case::new("hello-story", "new-blank-hello");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (_id, steps) = story::new_trigger_steps(&pkg, "first-light");
    c.apply(steps);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn new_blank_trigger_on_pepelnaya_camp() {
    let mut c = Case::new("pepelnaya-marka", "new-blank-camp");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (_id, steps) = story::new_trigger_steps(&pkg, "camp");
    c.apply(steps);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn each_template_on_hello_story() {
    for (i, t) in TEMPLATES.iter().enumerate() {
        let mut c = Case::new("hello-story", &format!("template-{i}"));
        let (pkg, _) = c.ws.read_package().unwrap();
        c.apply(story::template_steps(&pkg, "first-light", t.body).unwrap().1);
        // A template with an army is filled from the map; hello-story's map may have none, and then
        // the placeholder stays (its errors are allowed for that template only).
        c.saved_clean_allowing(t.body.contains("my_army").then_some("my_army"));
        c.undo_back();
    }
}

#[test]
fn set_when_changes_event_of_existing_trigger() {
    let mut c = Case::new("pepelnaya-marka", "set-when-camp");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (id, file) = trigger_on(&pkg, "camp");
    c.apply_edits(&file, vec![story::set_when(&id, &at_row(story::cell_value(&[4, 5])))]);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn then_row_is_added_changed_and_removed() {
    let mut c = Case::new("pepelnaya-marka", "then-rows-camp");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (id, file) = trigger_on(&pkg, "camp");
    let dialog = pkg.dialogs.first().expect("a dialog").value.id.clone();

    // The UI edits the trigger's existing Then list: start from its rows as the text has them.
    let text = c.ws.text_of(&file).unwrap();
    let original: Vec<Row> = story::trigger_draft(&text, &id).expect("the trigger").then;
    let mut rows = original.clone();

    rows.push(story::new_row(Section::Action, Section::Action.kinds()[0], &story::Options::of(&pkg, "camp"), None).expect("an action row"));
    c.apply_edits(&file, story::set_trigger_list(&id, "then", &rows, true));
    c.saved_clean();

    let last = rows.len() - 1;
    rows[last] = story::dialog_action(&dialog);
    c.apply_edits(&file, story::set_trigger_list(&id, "then", &rows, true));
    c.saved_clean();

    rows.remove(last);
    c.apply_edits(&file, story::set_trigger_list(&id, "then", &rows, !rows.is_empty()));
    c.saved_clean();
    let text = c.ws.text_of(&file).unwrap();
    assert_eq!(story::trigger_draft(&text, &id).expect("the trigger").then.len(), original.len(), "the Then list is the original again");
    c.undo_back();
}

#[test]
fn map_pick_cell_sets_hero_enters_at() {
    let mut c = Case::new("pepelnaya-marka", "pick-cell-camp");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (id, file) = trigger_on(&pkg, "camp");
    c.apply_edits(&file, vec![story::set_when(&id, &at_row(story::cell_value(&[3, 7])))]);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn map_pick_area_sets_hero_enters_at() {
    let mut c = Case::new("pepelnaya-marka", "pick-area-camp");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (id, file) = trigger_on(&pkg, "camp");
    c.apply_edits(&file, vec![story::set_when(&id, &at_row(story::area_value((2, 2), (6, 5))))]);
    c.saved_clean();
    c.undo_back();
}


/// The file of the dialog `id` (its `dialogs/<map>.toml`).
fn dialog_file(pkg: &Package, id: &str) -> String {
    pkg.dialogs.iter().find(|d| d.value.id == id).expect("the dialog").file.clone()
}

impl Case {
    /// Applies the Edit steps of one UI action as one undo step, grouped by file (as the dialog
    /// window's `apply_steps` does). The UI refuses a Create step here.
    fn apply_grouped(&mut self, label: &str, steps: Vec<Step>) {
        let mut files: BTreeMap<String, Vec<DocEdit>> = BTreeMap::new();
        for step in steps {
            match step {
                Step::Edit(file, edits) => files.entry(file).or_default().extend(edits),
                Step::Create(file, _) => panic!("{file}: the UI refuses a Create step here"),
            }
        }
        self.ws.apply_docs(label, files.into_iter().collect()).unwrap();
        self.steps += 1;
    }
}

// Dialogs. `new_dialog_steps` has no UI caller yet: model-only.
#[test]
fn new_dialog_on_hello_story_without_dialog_file() {
    let mut c = Case::new("hello-story", "new-dialog-hello");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (_id, steps) = story::new_dialog_steps(&pkg, "first-light");
    c.apply(steps);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn add_then_drop_choice_on_camp_red() {
    let mut c = Case::new("pepelnaya-marka", "choice-camp-red");
    let (pkg, _) = c.ws.read_package().unwrap();
    let file = dialog_file(&pkg, "camp_red");
    let (cid, steps) = story::add_choice_steps(&pkg, "camp_red").unwrap();
    c.apply_grouped("New choice", steps);
    c.saved_clean();
    c.apply_edits(&file, vec![story::drop_choice("camp_red", &cid)]);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn set_dialog_speaker_then_clear_it() {
    let mut c = Case::new("pepelnaya-marka", "speaker-camp-arrival");
    let (pkg, _) = c.ws.read_package().unwrap();
    let file = dialog_file(&pkg, "camp_arrival");
    c.apply_edits(&file, vec![story::set_dialog_key("camp_arrival", "speaker", Some(Value::from("dt:lich")))]);
    c.saved_clean();
    c.apply_edits(&file, vec![story::set_dialog_key("camp_arrival", "speaker", None)]);
    c.saved_clean();
    c.undo_back();
}

// Model-only: move_choice and set_choice_key have no UI caller yet.
#[test]
fn move_choice_and_set_its_text_key() {
    let mut c = Case::new("pepelnaya-marka", "move-choice-camp-red");
    let (pkg, _) = c.ws.read_package().unwrap();
    let file = dialog_file(&pkg, "camp_red");
    c.apply_edits(&file, vec![story::move_choice("camp_red", 0, 1)]);
    c.saved_clean();
    c.apply_edits(&file, vec![story::set_choice_key("camp_red", "leave", "text", Value::from("camp.red.buy"))]);
    c.saved_clean();
    c.undo_back();
}

// Model-only: wire_choice and wire_trigger have no UI caller yet. Both return Edit steps on the
// example packs; Step::Create only comes up for a map with no trigger file (none in the packs).
#[test]
fn wire_choice_and_wire_trigger_to_camp_arrival() {
    let mut c = Case::new("pepelnaya-marka", "wire-camp");
    let (pkg, _) = c.ws.read_package().unwrap();
    let (trigger, _) = trigger_on(&pkg, "camp");
    let steps = story::wire_choice(&pkg, &|f| c.ws.text_of(f).ok(), "camp", "camp_red", "leave", "camp_arrival").unwrap();
    c.apply(steps);
    c.saved_clean();
    let steps = story::wire_trigger(&pkg, &|f| c.ws.text_of(f).ok(), &trigger, "camp_arrival").unwrap();
    c.apply(steps);
    c.saved_clean();
    c.undo_back();
}

// Variables (story_vars.rs declare and rename).
#[test]
fn declare_new_variable_in_the_vars_file() {
    let mut c = Case::new("pepelnaya-marka", "declare-var");
    let (pkg, _) = c.ws.read_package().unwrap();
    let taken: Vec<String> = pkg.vars.iter().map(|l| l.value.name.clone()).collect();
    let name = story::free_name(&taken, "new_var");
    let file = pkg.vars.first().map(|l| l.file.clone()).or_else(|| pkg.triggers.first().map(|l| l.file.clone())).expect("a vars or trigger file");
    c.apply_edits(&file, vec![vars::declare_edit(&name)]);
    c.saved_clean();
    c.undo_back();
}

#[test]
fn rename_kord_updates_every_use_in_triggers_and_dialogs() {
    let mut c = Case::new("pepelnaya-marka", "rename-kord");
    let (pkg, _) = c.ws.read_package().unwrap();
    let files = vars::rename_plan(&pkg, "kord", "kord_renamed", &|f| c.ws.text_of(f).ok()).unwrap();
    assert!(!files.is_empty(), "kord is used, so the rename changes files");
    c.ws.set_texts("rename kord to kord_renamed", files).unwrap();
    c.steps += 1;
    c.saved_clean();

    let mut renamed = 0;
    for path in c.before.keys().filter(|p| p.starts_with("dialogs/") || p.starts_with("triggers/")) {
        let text = fs::read_to_string(c.dir.join(path)).unwrap();
        assert!(!text.contains("\"kord\""), "{path} still names the old variable");
        renamed += text.matches("\"kord_renamed\"").count();
    }
    assert!(renamed >= 4, "the uses in camp and barrows are renamed, found {renamed}");
    c.undo_back();
}
