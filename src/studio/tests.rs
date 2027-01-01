use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use super::build;
use crate::pack::diag::Severity as Sev;
use crate::studio::edit::{self as ed, Edit, Kind, Locator};
use crate::studio::map;
use crate::studio::history::{History, Step};
use toml_edit::Value;

/// The brod map of the Pepelnaya Marka example (package-relative).
const BROD: &str = "maps/brod/map.toml";

/// The `toll` army of brod.
fn toll() -> Locator {
    Locator { file: BROD.into(), kind: Kind::Army, id: Some("toll".into()), index: 0 }
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs").join(name)
}

/// A copy of an example package in a temporary folder, removed when dropped.
struct Copy(PathBuf);

impl Copy {
    fn of(name: &str) -> Copy {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("razdor-studio-test-{}-{nanos}", std::process::id()));
        copy_dir(&example(name), &dir);
        Copy(dir)
    }
}

impl Drop for Copy {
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

#[test]
fn opening_hello_story_lists_its_files() {
    let ws = Workspace::open(example("hello-story")).unwrap();
    assert!(ws.entries.iter().any(|e| e == "package.toml"));
    assert!(ws.entries.iter().any(|e| e == "maps/first-light/map.toml"));
    assert!(ws.entries.iter().all(|e| !e.contains('\\') && !e.starts_with('/')));
    assert!(ws.entries.windows(2).all(|w| w[0] < w[1]), "sorted");
    assert!(ws.docs.is_empty() && ws.problems.is_empty());
}

#[test]
fn a_folder_without_package_toml_is_an_error() {
    let dir = std::env::temp_dir().join(format!("razdor-studio-nopkg-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let err = Workspace::open(&dir).unwrap_err();
    assert!(err.contains("package.toml"), "{err}");
    let _ = fs::remove_dir_all(&dir);
    assert!(Workspace::open(dir.join("missing")).is_err());
}

#[test]
fn open_edit_save_round_trip() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let idx = ws.open_doc("package.toml").unwrap();
    assert_eq!(ws.open_doc("package.toml").unwrap(), idx, "an open document is reused");
    assert_eq!(ws.docs.len(), 1);
    assert!(!ws.docs[idx].is_dirty());

    let original = ws.docs[idx].text.clone();
    ws.docs[idx].text.push_str("\n# edited by the test\n");
    assert!(ws.docs[idx].is_dirty());
    assert!(ws.any_dirty());
    // Not on disk yet.
    assert_eq!(fs::read_to_string(copy.0.join("package.toml")).unwrap(), original);

    ws.save(idx).unwrap();
    assert!(!ws.docs[idx].is_dirty());
    assert!(!ws.any_dirty());
    let on_disk = fs::read_to_string(copy.0.join("package.toml")).unwrap();
    assert!(on_disk.ends_with("# edited by the test\n"));

    // save_all writes only what is dirty.
    ws.docs[idx].text = original.clone();
    assert!(ws.any_dirty());
    ws.save_all().unwrap();
    assert_eq!(fs::read_to_string(copy.0.join("package.toml")).unwrap(), original);
}

#[test]
fn only_text_files_open() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let err = ws.open_doc("maps/first-light/terrain.png").unwrap_err();
    assert!(err.contains("not a text file"), "{err}");
    assert!(ws.open_doc("../escape.toml").is_err());
    assert!(ws.open_doc("maps/first-light/map.toml").is_ok());
}

#[test]
fn check_on_hello_story_has_no_errors() {
    let mut ws = Workspace::open(example("hello-story")).unwrap();
    let (errors, _warnings) = ws.check().unwrap();
    assert_eq!(errors, 0, "{:?}", ws.problems);
    assert!(ws.problems.iter().all(|d| d.severity != crate::pack::diag::Severity::Error));
}

#[test]
fn check_reports_a_broken_file_with_its_line() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let idx = ws.open_doc("items/relics.toml").unwrap();
    ws.docs[idx].text = "[[item]\nid = \"broken\"\n".to_string();
    ws.save(idx).unwrap();
    let (errors, _) = ws.check().unwrap();
    assert!(errors > 0);
    let hit = ws.problems.iter().find(|d| d.file == "items/relics.toml").expect("a diagnostic for the file");
    assert_eq!(hit.line, Some(1));
}

#[test]
fn map_ids_of_pepelnaya_marka_lists_its_maps() {
    let ws = Workspace::open(example("pepelnaya-marka")).unwrap();
    let (pkg, _) = ws.read_package().unwrap();
    let ids = map::map_ids(&pkg);
    for id in ["abbey", "barrows", "brod", "camp", "gates", "marka", "salt", "siege-test"] {
        assert!(ids.iter().any(|i| i == id), "{id} in {ids:?}");
    }
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "sorted");
}

#[test]
fn the_map_shown_is_the_opened_files_then_the_first() {
    let ws = Workspace::open(example("pepelnaya-marka")).unwrap();
    let (pkg, _) = ws.read_package().unwrap();
    assert_eq!(map::map_of_file("maps/barrows/map.toml"), Some("barrows"));
    assert_eq!(map::map_of_file("maps/barrows"), None);
    assert_eq!(map::map_of_file("package.toml"), None);
    // A file under maps/<id>/ picks that map.
    assert_eq!(map::choose_map(&pkg, Some("maps/barrows/terrain.png")).as_deref(), Some("barrows"));
    // Not a map's file, or a map the package lacks: the first map (no campaign on main).
    assert_eq!(map::choose_map(&pkg, Some("texts/en.toml")).as_deref(), Some("abbey"));
    assert_eq!(map::choose_map(&pkg, Some("maps/nope/map.toml")).as_deref(), Some("abbey"));
    assert_eq!(map::choose_map(&pkg, None).as_deref(), Some("abbey"));
}

#[test]
fn inspect_finds_a_table_its_fields_and_its_line() {
    let text = "title = \"x\"\n\n[hero]\ncell = [1, 2]\n\n[[building]]\nid = \"a\"\ntype = \"town\"\ncell = [5, 6]\n\n[[building]]\nid = \"b\"\ntype = \"village\"\ncell = [9, 9]\n";
    let b = map::inspect(text, &map::Selection::Building("b".into())).unwrap();
    assert_eq!(b.line, 11);
    assert_eq!(b.fields.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["id", "type", "cell"]);
    assert_eq!(b.fields[2].1, "[9, 9]");
    let hero = map::inspect(text, &map::Selection::Hero).unwrap();
    assert_eq!((hero.line, hero.fields.len()), (3, 1));
    assert!(map::inspect(text, &map::Selection::Point(0)).is_err());
    assert!(map::inspect(text, &map::Selection::Army("a".into())).is_err());
}

#[test]
fn map_compiles_on_the_install() {
    if std::env::var_os(crate::dt::install::ENV_VAR).is_none() {
        return;
    }
    let install = crate::dt::install::DtInstall::from_env().unwrap();
    let ws = Workspace::open(example("pepelnaya-marka")).unwrap();
    let (mut pkg, _) = ws.read_package().unwrap();
    // The example's story uses actions cut in the Studio round (T005, fd0cb432); this test is about the map.
    pkg.triggers.clear();
    pkg.dialogs.clear();
    let mut view = map::MapView::default();
    view.show("brod");
    let problems = view.compile(&pkg, &install, "en");
    assert!(problems.is_empty(), "{problems:?}");
    let good = view.current().expect("brod compiles");
    let spec = pkg.maps["brod"].spec.as_ref().unwrap();
    if let Some(army) = spec.army.first().map(|a| a.get_ref()) {
        let cell = (army.cell[0] as i32, army.cell[1] as i32);
        assert_eq!(map::hit(&good.compiled, spec, cell), Some(map::Selection::Army(army.id.clone())));
        let outline = map::outline_of(&good.compiled, spec, &map::Selection::Army(army.id.clone()));
        assert_eq!(outline.len(), 1);
    }
    assert_eq!(map::centre_of(spec, &map::Selection::Hero), Some((spec.hero.cell[0] as f32 + 0.5, spec.hero.cell[1] as f32 + 0.5)));
}

#[test]
fn a_package_path_with_dot_dot_or_absolute_is_refused() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let err = ws.open_doc("../secret.toml").unwrap_err();
    assert!(err.contains("not a package path"), "{err}");
    assert!(ws.open_doc("/etc/secret.toml").is_err());
    assert!(ws.open_doc("maps/../../secret.toml").is_err());
    assert!(ws.docs.is_empty());
}

#[cfg(unix)]
mod links {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A file outside the package, in a temporary folder of its own (removed when dropped).
    struct Outside(PathBuf);

    impl Outside {
        fn new() -> Outside {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("razdor-studio-outside-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("secret.toml"), "secret = true\n").unwrap();
            Outside(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("secret.toml")
        }
    }

    impl Drop for Outside {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_symlink_out_of_the_package_is_not_listed_and_not_opened() {
        let copy = Copy::of("hello-story");
        let out = Outside::new();
        symlink(out.file(), copy.0.join("link.toml")).unwrap();
        symlink(&out.0, copy.0.join("linkdir")).unwrap();
        let mut ws = Workspace::open(&copy.0).unwrap();
        assert!(!ws.entries.iter().any(|e| e == "link.toml"), "{:?}", ws.entries);
        assert!(!ws.entries.iter().any(|e| e.starts_with("linkdir/")), "{:?}", ws.entries);
        assert!(ws.open_doc("link.toml").is_err());
        assert!(ws.open_doc("linkdir/secret.toml").is_err());
    }

    #[test]
    fn a_symlink_inside_the_package_to_a_file_inside_is_listed_and_opened() {
        let copy = Copy::of("hello-story");
        symlink(copy.0.join("package.toml"), copy.0.join("alias.toml")).unwrap();
        let mut ws = Workspace::open(&copy.0).unwrap();
        assert!(ws.entries.iter().any(|e| e == "alias.toml"));
        assert!(ws.open_doc("alias.toml").is_ok());
    }

    #[test]
    fn save_never_writes_through_a_symlink() {
        let copy = Copy::of("hello-story");
        let out = Outside::new();
        let mut ws = Workspace::open(&copy.0).unwrap();
        let idx = ws.open_doc("package.toml").unwrap();
        ws.docs[idx].text.push_str("# changed\n");
        // The file is swapped for a link to the outside file after it was opened.
        fs::remove_file(copy.0.join("package.toml")).unwrap();
        symlink(out.file(), copy.0.join("package.toml")).unwrap();
        assert!(ws.save(idx).is_err());
        assert_eq!(fs::read_to_string(out.file()).unwrap(), "secret = true\n");
    }
}

fn walk_toml(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_toml(&p, out);
        } else if p.extension().is_some_and(|x| x == "toml") {
            out.push(p);
        }
    }
}

#[test]
fn every_toml_of_the_examples_prints_back_byte_for_byte() {
    let mut files = Vec::new();
    for name in ["hello-story", "pepelnaya-marka"] {
        walk_toml(&example(name), &mut files);
    }
    assert!(files.len() > 10, "{} files", files.len());
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        let doc: toml_edit::DocumentMut = text.parse().unwrap();
        assert_eq!(doc.to_string(), text, "{}", f.display());
    }
}

#[test]
fn moving_the_toll_army_changes_one_line_and_keeps_every_comment() {
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let before = fs::read_to_string(copy.0.join(BROD)).unwrap();
    ws.apply(Edit::SetCell { at: toll(), cell: (12, 13) }).unwrap();
    let idx = ws.docs.iter().position(|d| d.path == BROD).unwrap();
    let after = ws.docs[idx].text.clone();
    let (b, a): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    assert_eq!(a.len(), b.len(), "no line added or removed");
    let changed: Vec<usize> = (0..b.len()).filter(|&i| b[i] != a[i]).collect();
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(a[changed[0]], "cell = [12, 13]");
    assert_eq!(b[changed[0]], "cell = [29, 23]");
    assert_eq!(changed[0], b.iter().position(|l| *l == "id = \"toll\"").unwrap() + 2, "the toll's own cell");
    let comments = |t: &str| t.lines().filter(|l| l.trim_start().starts_with('#')).count();
    assert_eq!(comments(&before), comments(&after));
    assert!(ws.docs[idx].is_dirty());
    assert_eq!(fs::read_to_string(copy.0.join(BROD)).unwrap(), before, "nothing written to disk");
    assert_eq!(ws.history.undo_label(), Some("move army toll"));
}

#[test]
fn a_key_the_format_does_not_have_is_an_error() {
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let edit = Edit::SetValue { at: toll(), key: "colour".into(), value: Value::from("red") };
    let err = ws.apply(edit).unwrap_err();
    assert!(err.contains("colour"), "{err}");
    assert!(ws.history.undo_label().is_none());
    let text = ed::apply_to_text(&fs::read_to_string(copy.0.join(BROD)).unwrap(), &Edit::SetValue { at: toll(), key: "colour".into(), value: Value::from("red") });
    assert!(text.is_err());
}

#[test]
fn the_locator_at_the_toll_id_is_that_army_and_the_building_spans_are_disjoint() {
    let ws = Workspace::open(example("pepelnaya-marka")).unwrap();
    let text = fs::read_to_string(example("pepelnaya-marka").join(BROD)).unwrap();
    let at = text.find("id = \"toll\"").unwrap();
    let found = ws.locator_at(BROD, at).expect("a table at the id");
    assert_eq!((found.kind, found.id.as_deref()), (Kind::Army, Some("toll")));

    let spans = ws.spans(BROD).unwrap();
    let buildings: Vec<_> = spans.iter().filter(|(l, _)| l.kind == Kind::Building).collect();
    assert_eq!(buildings.len(), 12);
    for w in spans.windows(2) {
        assert!(w[0].1.end <= w[1].1.start, "{:?} and {:?} overlap", w[0].0, w[1].0);
    }
    assert!(spans.iter().all(|(_, r)| r.end <= text.len()));
    for (l, r) in &spans {
        let head = match l.kind {
            Kind::Hero => "[hero]",
            Kind::Building => "[[building]]",
            Kind::Army => "[[army]]",
            Kind::Point => "[[point]]",
            Kind::Object => "[[object]]",
        };
        assert!(text[r.start..].starts_with(head), "{:?} starts at its header", l);
    }
    // A comment above a table is not in its span.
    let comment = text.find("# The ford toll").unwrap();
    assert_eq!(ws.locator_at(BROD, comment), None);
}

#[test]
fn undo_and_redo_restore_the_exact_texts_and_a_burst_is_one_step() {
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let idx = ws.open_doc("package.toml").unwrap();
    let original = ws.docs[idx].text.clone();

    // A burst of typing: three frames, one undo step with the text before and after.
    let mut prev = original.clone();
    for c in ["x", "y", "z"] {
        ws.begin_text_edit("package.toml", &prev);
        ws.docs[idx].text.push_str(c);
        prev = ws.docs[idx].text.clone();
    }
    ws.end_text_edit();
    assert_eq!(ws.history.undo_len(), 1);
    assert_eq!(ws.history.undo_label(), Some("edit package.toml"));
    assert_eq!(ws.undo().unwrap().as_deref(), Some("edit package.toml"));
    assert_eq!(ws.docs[idx].text, original);
    assert_eq!(ws.redo().unwrap().as_deref(), Some("edit package.toml"));
    assert_eq!(ws.docs[idx].text, format!("{original}xyz"));
    assert!(ws.undo().unwrap().is_some());

    // A visual edit is one step with the army's label; a new step clears the redo stack.
    let brod_before = ws.open_doc(BROD).map(|i| ws.docs[i].text.clone()).unwrap();
    ws.apply(Edit::SetCell { at: toll(), cell: (12, 13) }).unwrap();
    assert_eq!(ws.history.undo_label(), Some("move army toll"));
    assert!(ws.undo().unwrap().is_some());
    let i = ws.docs.iter().position(|d| d.path == BROD).unwrap();
    assert_eq!(ws.docs[i].text, brod_before, "undo restores the exact text");
    assert_eq!(ws.history.redo_label(), Some("move army toll"));
    ws.apply(Edit::SetCell { at: toll(), cell: (14, 14) }).unwrap();
    assert!(ws.history.redo_label().is_none(), "a new step clears redo");
    // Nothing to undo once the stack is empty.
    while ws.undo().unwrap().is_some() {}
    assert_eq!(ws.docs[i].text, brod_before);
    assert_eq!(ws.undo().unwrap(), None);
}

#[test]
fn the_undo_stack_keeps_its_last_200_steps() {
    let mut h = History::default();
    for n in 0..210 {
        h.record(Step::text("a.toml", n.to_string(), (n + 1).to_string(), format!("step {n}")));
    }
    assert_eq!(h.undo_len(), history::LIMIT);
    assert_eq!(h.undo_label(), Some("step 209"));
    // A step that changes nothing is not recorded.
    h.record(Step::text("a.toml", "x", "x", "nothing"));
    assert_eq!(h.undo_len(), history::LIMIT);
}

#[test]
fn an_unsaved_edit_that_breaks_a_reference_shows_in_the_checks_without_a_save() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    assert_eq!(ws.check().unwrap().0, 0);
    let path = "maps/first-light/map.toml";
    let idx = ws.open_doc(path).unwrap();
    let broken = ws.docs[idx].text.replacen("faction = \"player\"", "faction = \"nobody\"", 1);
    assert_ne!(broken, ws.docs[idx].text);
    ws.docs[idx].text = broken;
    let (errors, _) = ws.check().unwrap();
    assert!(errors > 0);
    assert!(ws.problems.iter().any(|d| d.file == path && d.message.contains("nobody")), "{:?}", ws.problems);
    assert!(!fs::read_to_string(copy.0.join(path)).unwrap().contains("nobody"), "still not on disk");
}

#[test]
fn a_file_changed_outside_is_ignored_when_it_is_our_save_reloaded_when_clean_and_asked_when_dirty() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let idx = ws.open_doc("package.toml").unwrap();
    let original = ws.docs[idx].text.clone();

    // Our own save, seen again by the watcher: nothing.
    ws.docs[idx].text.push_str("# mine\n");
    ws.save(idx).unwrap();
    let saved = ws.docs[idx].text.clone();
    assert_eq!(ws.on_disk_change("package.toml", &saved), Reconcile::Ignored);
    assert!(!ws.docs[idx].is_dirty());
    assert_eq!(ws.history.undo_len(), 0);

    // A clean document takes the disk text, as one undo step.
    let outside = format!("{original}# outside\n");
    assert_eq!(ws.on_disk_change("package.toml", &outside), Reconcile::Reloaded);
    assert_eq!(ws.docs[idx].text, outside);
    assert!(!ws.docs[idx].is_dirty());
    assert_eq!(ws.history.undo_label(), Some("outside change: package.toml"));
    assert!(ws.undo().unwrap().is_some());
    assert_eq!(ws.docs[idx].text, saved, "the step restores the text before it");

    // A dirty document keeps its text and asks.
    ws.docs[idx].text.push_str("# typed\n");
    let mine = ws.docs[idx].text.clone();
    let disk = format!("{saved}# disk\n");
    assert_eq!(ws.on_disk_change("package.toml", &disk), Reconcile::Asks { path: "package.toml".into(), disk: disk.clone() });
    assert_eq!(ws.docs[idx].text, mine, "nothing replaced before the user answers");
    let changed = unified(&mine, &disk).lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).count();
    assert_eq!(changed, 1, "one line added on disk");

    // Keep mine: the text stays, dirty, and the disk text is the baseline.
    ws.keep_mine("package.toml", &disk).unwrap();
    assert!(ws.docs[idx].is_dirty());
    assert_eq!(ws.on_disk_change("package.toml", &disk), Reconcile::Ignored, "the disk is the baseline now");
    // Reload: the disk text, as one undo step that restores mine.
    ws.take_disk("package.toml", &disk).unwrap();
    assert_eq!(ws.docs[idx].text, disk);
    assert!(!ws.docs[idx].is_dirty());
    ws.undo().unwrap();
    assert_eq!(ws.docs[idx].text, mine);
}

#[test]
fn a_file_not_open_is_ignored_by_the_reconcile() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    assert_eq!(ws.on_disk_change("package.toml", "anything"), Reconcile::Ignored);
    assert!(ws.docs.is_empty());
}

#[test]
fn a_broken_toml_keeps_the_last_good_package_and_refuses_visual_edits() {
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    ws.check().unwrap();
    let good = ws.package().unwrap();
    let idx = ws.open_doc(BROD).unwrap();
    let original = ws.docs[idx].text.clone();
    ws.docs[idx].text.push_str("\n[[army\n");
    ws.rebuild().unwrap();

    assert!(Arc::ptr_eq(&good, &ws.package().unwrap()), "the last good package is kept");
    assert_eq!(ws.stale.len(), 1);
    assert_eq!(ws.stale[0].path, BROD);
    assert!(ws.stale[0].line > 1, "{:?}", ws.stale);
    assert!(ws.stale[0].banner().starts_with("stale: maps/brod/map.toml line "));
    assert!(ws.problems.iter().any(|d| d.file == BROD && d.severity == Sev::Error));

    let before = ws.docs[idx].text.clone();
    let err = ws.apply(Edit::SetCell { at: toll(), cell: (12, 13) }).unwrap_err();
    assert!(err.starts_with("stale: maps/brod/map.toml line "), "{err}");
    assert_eq!(ws.docs[idx].text, before, "the text is not changed");

    // Other files stay editable.
    assert!(ws.open_doc("triggers/brod.toml").is_ok());

    // Fixed again: the package is read again.
    ws.docs[idx].text = original;
    ws.rebuild().unwrap();
    assert!(ws.stale.is_empty());
    assert!(!Arc::ptr_eq(&good, &ws.package().unwrap()));
}

#[test]
fn the_diff_of_a_file_shows_the_changed_lines() {
    let d = unified("a\nb\nc\n", "a\nB\nc\n");
    assert!(d.contains("-b\n"), "{d}");
    assert!(d.contains("+B\n"), "{d}");
    assert_eq!(unified("same\n", "same\n").lines().filter(|l| l.starts_with('+') || l.starts_with('-')).count(), 0);
}

/// A picked object or point is the build's table only while the file has as many tables of its kind as
/// the build saw: a removal since the build (the indices move) refuses it, a move does not.
#[test]
fn a_picked_object_is_refused_once_a_table_of_its_kind_went() {
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let (pkg, _) = ws.read_package().unwrap();
    let spec = pkg.maps["brod"].spec.as_ref().unwrap();
    let sel = map::Selection::Object(3);
    assert!(map::locator_now(&ws, BROD, spec, &sel).is_some(), "the build's object is the file's");
    assert!(map::locator_now(&ws, BROD, spec, &map::Selection::Hero).is_some(), "the hero is by kind only");
    let first = ed::Locator { file: BROD.into(), kind: Kind::Object, id: None, index: 0 };
    ws.apply(Edit::SetCell { at: ed::Locator { index: 3, ..first.clone() }, cell: (40, 40) }).unwrap();
    assert!(map::locator_now(&ws, BROD, spec, &sel).is_some(), "a move keeps the indices");
    ws.apply(Edit::Remove { at: first }).unwrap();
    assert!(map::locator_now(&ws, BROD, spec, &sel).is_none(), "a removal since the build moved the indices");
    assert!(map::locator_now(&ws, BROD, spec, &map::Selection::Point(0)).is_some(), "points have their own count");
}

#[test]
fn a_selection_has_its_locator_and_back() {
    let ws = Workspace::open(example("pepelnaya-marka")).unwrap();
    let (pkg, _) = ws.read_package().unwrap();
    let spec = pkg.maps["brod"].spec.as_ref().unwrap();
    for sel in [map::Selection::Hero, map::Selection::Army("toll".into()), map::Selection::Point(0), map::Selection::Object(3)] {
        let loc = map::locator_of(BROD, spec, &sel).unwrap();
        assert_eq!(map::selection_of(&loc), Some(sel.clone()));
        assert!(map::cell_of(spec, &sel).is_some());
    }
}

#[test]
#[ignore = "timing only: cargo test --release --lib studio::tests::perf_ -- --ignored --nocapture"]
fn perf_rebuild_and_compile_marka() {
    let install = std::sync::Arc::new(crate::dt::install::DtInstall::from_env().unwrap());
    let mut ws = Workspace::open(example("pepelnaya-marka")).unwrap();
    let n = 10;
    for map in ["brod", "marka", "gates", "salt"] {
        let job = ws.job(Some(map.to_string()), "en", Some(install.clone()));
        build::run(job).unwrap();
        let t = std::time::Instant::now();
        for _ in 0..n {
            let job = ws.job(Some(map.to_string()), "en", Some(install.clone()));
            let built = build::run(job).unwrap();
            assert!(matches!(built.fast.compiled, Some(Ok(_))), "{map} compiles");
        }
        println!("PERF job (read + parse + check + drawn compile + reach) {map}, avg of {n}: {:?}", t.elapsed() / n);
    }
    let job = ws.job(None, "en", None);
    let t = std::time::Instant::now();
    for _ in 0..n {
        build::run(ws.job(None, "en", None)).unwrap();
    }
    println!("PERF job without a map (read + parse + check), avg of {n}: {:?}", t.elapsed() / n);
    let _ = job;
    ws.rebuild().unwrap();
}

// Razdor Studio's map tools (phase 2, milestone 1): each operation is one undo step, and undoing it
// gives back the text and the terrain it changed.

mod map_tools {
    use super::*;
    use crate::studio::brush::{self, Forest};
    use crate::studio::geometry::CellRect;
    use crate::studio::region;
    use crate::studio::select::Mask;

    const BROD_MAP: &str = "brod";

    fn brod() -> String {
        format!("maps/{BROD_MAP}/map.toml")
    }

    /// The terrain codes of the brod map, as the workspace has them.
    fn codes(ws: &mut Workspace) -> Vec<u8> {
        let i = ws.open_terrain(BROD_MAP).unwrap();
        ws.terrains[i].terrain.cells.clone()
    }

    #[test]
    fn a_forest_stroke_is_one_undo_step_and_undoes_to_the_original_text() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let file = brod();
        let before = ws.text_of(&file).unwrap();
        let cells = brush::square(20, 20, 3);
        let rows = ws.object_rows(&file).unwrap();
        let edits = brush::forest_edits(&file, &rows, &cells, Forest::Family(3), false, 3);
        brush::commit(&mut ws, "forests", BROD_MAP, edits, Vec::new()).unwrap();
        let after = ws.text_of(&file).unwrap();
        let planted = brush::object_rows(&after).iter().filter(|r| cells.contains(&r.cell) && r.kind == "trees").count();
        assert_eq!(planted, 9, "one tree per cell of the 3x3 brush");
        assert!(brush::object_rows(&after).iter().filter(|r| r.kind == "trees" && cells.contains(&r.cell)).all(|r| (36..48).contains(&r.sprite.unwrap())), "family 3 sprites");
        assert_eq!(ws.history.undo_label(), Some("forests"));
        ws.undo().unwrap();
        assert_eq!(ws.text_of(&file).unwrap(), before, "one undo puts the whole stroke back");
    }

    #[test]
    fn a_hill_and_its_erase_are_undo_steps_and_the_comments_stay() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let file = brod();
        let before = ws.text_of(&file).unwrap();
        let comments = before.lines().filter(|l| l.starts_with('#')).count();
        let rows = ws.object_rows(&file).unwrap();
        brush::commit(&mut ws, "hills", BROD_MAP, brush::hill_edits(&file, &rows, brush::hill_centre(30, 30, 2), 2), Vec::new()).unwrap();
        let placed = ws.text_of(&file).unwrap();
        assert!(brush::object_rows(&placed).iter().any(|r| r.kind == "hills" && r.cell == (31, 31) && r.sprite == Some(20)), "a 2x2 hill ends at (31, 31)");
        let rows = ws.object_rows(&file).unwrap();
        brush::commit(&mut ws, "erase", BROD_MAP, brush::hill_erase_edits(&file, &rows, (30, 30)), Vec::new()).unwrap();
        let erased = ws.text_of(&file).unwrap();
        assert!(!brush::object_rows(&erased).iter().any(|r| r.kind == "hills" && r.cell == (31, 31)), "the hill covering (30, 30) is gone");
        assert_eq!(erased.lines().filter(|l| l.starts_with('#')).count(), comments, "the comment lines are kept");
        ws.undo().unwrap();
        assert!(brush::object_rows(&ws.text_of(&file).unwrap()).iter().any(|r| r.kind == "hills" && r.cell == (31, 31)), "undo brings it back");
        ws.undo().unwrap();
        assert_eq!(ws.text_of(&file).unwrap(), before);
    }

    #[test]
    fn burning_is_one_undo_step_for_the_trees_and_the_ground() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let file = brod();
        let before_text = ws.text_of(&file).unwrap();
        let before_codes = codes(&mut ws);
        let w = 50;
        let rows = ws.object_rows(&file).unwrap();
        let edits = brush::burn_tree_edits(&file, &rows);
        let cells = brush::burn_cells(&before_codes, w);
        assert!(!cells.is_empty(), "the brod map has ground above water");
        brush::commit(&mut ws, "burn everything", BROD_MAP, edits, cells).unwrap();
        let after = codes(&mut ws);
        assert!(after.iter().zip(&before_codes).all(|(a, b)| if (4..=15).contains(b) && *b != 13 { *a == 13 } else { a == b }), "ground above water is scorched, water and lava stay");
        let burnt = ws.text_of(&file).unwrap();
        assert!(brush::object_rows(&burnt).iter().all(|r| r.kind != "trees"), "every live tree is dead now");
        assert_eq!(ws.history.undo_label(), Some("burn everything"));
        ws.undo().unwrap();
        assert_eq!(codes(&mut ws), before_codes, "the ground comes back");
        assert_eq!(ws.text_of(&file).unwrap(), before_text, "and the trees");
    }

    #[test]
    fn a_pasted_region_with_a_building_gets_new_ids_and_is_one_undo_step() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let file = brod();
        let before = ws.text_of(&file).unwrap();
        let spans = ed::spans(&file, &before).unwrap();
        let (_, range) = spans.iter().find(|(l, _)| l.kind == Kind::Building && l.id.as_deref() == Some("tower")).expect("the tower").clone();
        let (cx, cy) = brush::cell_of_fragment(&before[range]).unwrap();
        let rect = CellRect::spanning(((cx - 2) as i32, (cy - 2) as i32), ((cx + 2) as i32, (cy + 2) as i32));
        let clip = region::copy(&mut ws, BROD_MAP, rect).unwrap();
        assert!(clip.tables.iter().any(|t| t.kind == Kind::Building), "the tower is copied");
        let target = (1i64, 1i64);
        let added = region::paste(&mut ws, BROD_MAP, &clip, target).unwrap();
        assert!(added >= 1);
        let after = ws.text_of(&file).unwrap();
        let ids: Vec<String> = ed::spans(&file, &after).unwrap().into_iter().filter(|(l, _)| l.kind == Kind::Building).filter_map(|(l, _)| l.id).collect();
        assert!(ids.iter().any(|id| id == "tower") && ids.iter().any(|id| id == "fort_1"), "the copy is fort_1: {ids:?}");
        assert_eq!(after.lines().filter(|l| l.starts_with('#')).count(), before.lines().filter(|l| l.starts_with('#')).count(), "comments elsewhere survive");
        assert_eq!(ws.history.undo_label(), Some("paste"));
        let i = ws.open_terrain(BROD_MAP).unwrap();
        let w = ws.terrains[i].terrain.width;
        assert_eq!(ws.terrains[i].code_at(1, 1), Some(clip.codes[0]), "the top left cell is pasted at the target");
        assert!(w >= 50);
        ws.undo().unwrap();
        assert_eq!(ws.text_of(&file).unwrap(), before, "one undo takes the paste back");
    }

    #[test]
    fn a_stamp_saves_and_reads_back_with_its_terrain_and_tables() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let rect = CellRect::spanning((10, 10), (16, 14));
        let clip = region::copy(&mut ws, BROD_MAP, rect).unwrap();
        region::save_stamp(&copy.0, "Ford corner", &clip).unwrap();
        let listed = region::list_stamps(&copy.0);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Ford corner");
        assert_eq!(listed[0].clip, clip, "the stamp reads back as it was copied");
        assert!(region::save_stamp(&copy.0, "../escape", &clip).is_err(), "a stamp name is a plain name");
        // The studio's own folder is not a package entry: the check does not warn about it.
        ws.check().unwrap();
        assert!(ws.problems.iter().all(|d| !d.file.starts_with(".editor")), "{:?}", ws.problems);
    }

    /// The cells of the brod map's tables of one kind, as the file has them.
    fn cells_of_kind(ws: &Workspace, kind: Kind) -> Vec<(i64, i64)> {
        let file = brod();
        let text = ws.text_of(&file).unwrap();
        ed::spans(&file, &text).unwrap().into_iter().filter(|(l, _)| l.kind == kind).filter_map(|(_, r)| brush::cell_of_fragment(&text[r])).collect()
    }

    /// The cell of the army with this id.
    fn cell_of_army(ws: &Workspace, id: &str) -> (i64, i64) {
        let file = brod();
        let text = ws.text_of(&file).unwrap();
        let (_, range) = ed::spans(&file, &text).unwrap().into_iter().find(|(l, _)| l.kind == Kind::Army && l.id.as_deref() == Some(id)).expect("the army");
        brush::cell_of_fragment(&text[range]).unwrap()
    }

    /// The square of cells of radius `r` around `c`, as a selection of a `w` by `h` map.
    fn around(c: (i64, i64), r: i64, w: u32, h: u32) -> Mask {
        Mask::of_rect(w, h, CellRect { x0: (c.0 - r) as i32, y0: (c.1 - r) as i32, x1: (c.0 + r) as i32, y1: (c.1 + r) as i32 })
    }

    fn map_size(ws: &mut Workspace) -> (u32, u32) {
        let i = ws.open_terrain(BROD_MAP).unwrap();
        (ws.terrains[i].terrain.width, ws.terrains[i].terrain.height)
    }

    #[test]
    fn cut_then_paste_moves_terrain_and_an_army_as_two_undo_steps() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let file = brod();
        let before = ws.text_of(&file).unwrap();
        let before_codes = codes(&mut ws);
        let (w, h) = map_size(&mut ws);
        let army = cell_of_army(&ws, "toll");
        let sel = around(army, 2, w, h);
        let clip = region::cut(&mut ws, BROD_MAP, &sel, &region::Target::all()).unwrap();
        assert_eq!(ws.history.undo_label(), Some("cut"));
        assert!(!cells_of_kind(&ws, Kind::Army).contains(&army), "the army is cut out of the map");
        let cut_codes = codes(&mut ws);
        assert!(sel.cells().iter().all(|&(x, y)| cut_codes[(y as u32 * w + x as u32) as usize] == region::CLEARED), "the selected terrain is cleared");
        assert_eq!(clip.tables.iter().filter(|t| t.kind == Kind::Army).count(), 1, "the army is in the clip");
        // The clip's top left corner goes to (1, 1): the army moves to (1 + 2, 1 + 2).
        region::paste(&mut ws, BROD_MAP, &clip, (1, 1)).unwrap();
        assert_eq!(ws.history.undo_label(), Some("paste"));
        assert!(cells_of_kind(&ws, Kind::Army).contains(&(3, 3)), "the army is pasted at its new place");
        let i = ws.open_terrain(BROD_MAP).unwrap();
        assert_eq!(ws.terrains[i].code_at(1, 1), Some(clip.codes[0]), "the terrain is pasted at the new place");
        ws.undo().unwrap();
        ws.undo().unwrap();
        assert_eq!(ws.text_of(&file).unwrap(), before, "two undos restore the map file's bytes");
        assert_eq!(codes(&mut ws), before_codes, "and the terrain");
    }

    #[test]
    fn delete_in_a_selection_removes_only_the_objects_of_visible_unlocked_layers() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let file = brod();
        let (w, h) = map_size(&mut ws);
        let obj = cells_of_kind(&ws, Kind::Object).into_iter().next().expect("the brod map has an object");
        let sel = around(obj, 1, w, h);
        let before = ws.text_of(&file).unwrap();
        let armies = cells_of_kind(&ws, Kind::Army);
        // The objects layer is locked (and the terrain is not in the target): nothing changes.
        let mut locked = region::Target::all();
        locked.objects = false;
        locked.terrain = false;
        assert_eq!(region::clear(&mut ws, BROD_MAP, &sel, &locked, "delete").unwrap(), 0);
        assert_eq!(ws.text_of(&file).unwrap(), before, "a locked layer keeps its object");
        assert!(ws.history.undo_label() != Some("delete"), "and nothing is recorded");
        // Visible and unlocked: the object goes, the selected terrain is cleared, one undo step.
        let n = region::clear(&mut ws, BROD_MAP, &sel, &region::Target::all(), "delete").unwrap();
        assert!(n >= 1, "the object is removed");
        assert_eq!(ws.history.undo_label(), Some("delete"));
        assert!(cells_of_kind(&ws, Kind::Object).iter().all(|c| !sel.get(c.0, c.1)), "no object is left in the selection");
        assert_eq!(cells_of_kind(&ws, Kind::Army), armies, "the armies are not touched");
        ws.undo().unwrap();
        assert_eq!(ws.text_of(&file).unwrap(), before, "undo brings the object back");
    }

    #[test]
    fn a_selection_saved_as_a_stamp_is_written_under_editor_stamps_and_reads_back_with_its_mask() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let (w, h) = map_size(&mut ws);
        let (ax, ay) = cell_of_army(&ws, "toll");
        // An L of three cells around the army: its copy has a mask with a left-out cell.
        let sel = Mask::of_cells(w, h, &[(ax, ay), (ax + 1, ay), (ax, ay + 1)]);
        let clip = region::copy_selection(&mut ws, BROD_MAP, &sel, &region::Target::all()).unwrap();
        assert_eq!(clip.mask.as_ref().map(|m| m.iter().filter(|&&b| b).count()), Some(3));
        region::save_stamp(&copy.0, "Army corner", &clip).unwrap();
        assert!(copy.0.join(".editor/stamps/Army corner.toml").is_file(), "the stamp's tables");
        assert!(copy.0.join(".editor/stamps/Army corner.png").is_file(), "the stamp's picture");
        let listed = region::list_stamps(&copy.0);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].clip, clip, "the stamp reads back with its mask and its army");
        assert!(region::save_stamp(&copy.0, "../escape", &clip).is_err(), "a stamp name is a plain name");
    }

    #[test]
    fn a_paste_of_a_selection_leaves_the_cells_outside_it_alone() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let (w, h) = map_size(&mut ws);
        let (ax, ay) = cell_of_army(&ws, "toll");
        let sel = Mask::of_cells(w, h, &[(ax, ay), (ax + 1, ay), (ax, ay + 1)]);
        let clip = region::copy_selection(&mut ws, BROD_MAP, &sel, &region::Target::all()).unwrap();
        assert_eq!((clip.w, clip.h), (2, 2));
        let before = codes(&mut ws);
        region::paste(&mut ws, BROD_MAP, &clip, (10, 10)).unwrap();
        let after = codes(&mut ws);
        let at = |x: u32, y: u32| (y * w + x) as usize;
        assert_eq!(after[at(10, 10)], clip.codes[0], "the selected corner is pasted");
        assert_eq!(after[at(11, 11)], before[at(11, 11)], "the cell the selection left out is not");
    }

}




/// A Map brush stroke (several samples of a drag, the Shift line) is one undo step, and undo restores the
/// exact terrain it changed; the gap-free path paints every column between its samples.
#[test]
fn one_brush_stroke_is_one_undo_step_and_undo_restores_the_terrain() {
    use crate::studio::brush::{stroke, Shape};
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let map = "first-light";
    let i = ws.open_terrain(map).unwrap();
    let before = ws.terrains[i].terrain.cells.clone();
    let w = 50u32;
    // Two samples of a fast drag, 20 cells apart, painted as one stroke.
    let first = stroke((2, 2), (22, 2), 3, Shape::Round);
    let second = stroke((22, 2), (40, 6), 3, Shape::Square);
    ws.paint(map, &first, 3).unwrap();
    ws.paint(map, &second, 3).unwrap();
    ws.paint_end();
    let after = ws.terrains[i].terrain.cells.clone();
    assert_ne!(before, after, "the stroke changed the terrain");
    for x in 2..=22u32 {
        assert_eq!(after[(2 * w + x) as usize], 3, "column {x} of the drag is painted: no gap");
    }
    assert!(ws.undo().unwrap().is_some(), "one undo step is there");
    assert_eq!(ws.terrains[i].terrain.cells, before, "undo restores the exact codes");
    assert_eq!(ws.undo().unwrap(), None, "the whole stroke was one step: nothing else to undo");
    ws.redo().unwrap();
    assert_eq!(ws.terrains[i].terrain.cells, after, "redo brings the stroke back");
}

/// A scenario imported from a `.DTm` file (see `pack::import_dtm::import`) must survive the studio
/// untouched: opened in a `Workspace`, saved without edits, byte-identical file for file.
#[test]
fn an_imported_package_survives_the_studio_untouched() {
    use crate::dt::dtm::{GameDate, Header, HeroPreset, Scenario, Troop};
    use crate::pack::import_dtm::import;

    let mut troops = [Troop::default(); 6];
    troops[0] = Troop { unit: 12, level: 2, count: 3 };
    let preset = HeroPreset {
        gold: 150,
        mana: 3,
        start_building: 1,
        unknown_17: [1, 2],
        troops,
        x: 5,
        y: 5,
        artifacts: [4, 5, 6],
        spells: [1, 2, 0, 0, 0, 0],
        ..Default::default()
    };
    let header = Header {
        width: 50,
        height: 50,
        generator_seed: 42,
        unknown_0x34: 7,
        start_time: GameDate { year: 1300, month: 4, day: 1, hour: 0, minute: 0 }.to_minutes(),
        heroes: [preset, HeroPreset::default(), HeroPreset::default()],
        victory_event: 0,
        defeat_event: 0,
        unknown_0xd4: [1, 2, 3, 4],
        unknown_0xda: [5, 6, 7, 8],
        scenario_kind: 1,
        carry_over: [1, 0, 1, 1, 0, 1, 1],
        unknown_0x117: [9, 8, 7, 6, 5],
        scenario_picture_index: 3,
        unknown_0x121: [7u8; 14],
        ..Default::default()
    };
    let scenario = Scenario {
        header,
        terrain: vec![6u8; 50 * 50], // grass_plain
        objects: vec![],
        buildings: vec![],
        armies: vec![],
        points: vec![],
        events: vec![],
        title: "Test map".into(),
        description: "An imported package.".into(),
        campaign_name: String::new(),
        next_map: String::new(),
        named_characters: vec![],
        scenario_picture: None,
        long_events: vec![],
        wide: Default::default(),
    };

    let imported = import(&scenario, "demo", "demo.DTm").expect("import");
    assert!(!imported.gaps.is_empty(), "a real import leaves gaps");

    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("razdor-studio-import-{}-{nanos}", std::process::id()));
    let mut original: Vec<(String, Vec<u8>)> = Vec::new();
    for (path, bytes) in imported.files.iter() {
        original.push((path.to_string(), bytes.to_vec()));
        let full = dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, bytes).unwrap();
    }
    let _guard = scopeguard_dir(&dir);

    let mut ws = Workspace::open(&dir).unwrap();
    for (path, _) in &original {
        if is_text(path) {
            ws.open_doc(path).unwrap();
        }
    }
    ws.save_all().unwrap();

    for (path, bytes) in &original {
        let on_disk = fs::read(dir.join(path)).unwrap();
        assert_eq!(&on_disk, bytes, "file {path} changed after open/save");
    }

    drop(_guard);
    assert!(!dir.exists(), "the temp folder is removed");
}

/// Removes a temp folder on drop, like `Copy`.
struct DirGuard(PathBuf);
impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scopeguard_dir(dir: &Path) -> DirGuard {
    DirGuard(dir.to_path_buf())
}

// --- Slice 2, step 2: the Studio's edit path keeps an imported package exact ----------

/// Writes an imported package into a temp folder; returns the folder, the guard, and the
/// original files (package-relative path → bytes).
fn write_imported(imported: &crate::pack::import_dtm::Imported) -> (PathBuf, Vec<(String, Vec<u8>)>) {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("razdor-studio-slice2-{}-{nanos}", std::process::id()));
    let mut original = Vec::new();
    for (path, bytes) in imported.files.iter() {
        original.push((path.to_string(), bytes.to_vec()));
        let full = dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, bytes).unwrap();
    }
    (dir, original)
}

/// The demo package as it compiles back (the demo base of the import tests).
fn compile_demo_package(pkg: &crate::pack::load::Package) -> crate::pack::compile::Compiled {
    let (units, items) = {
        let c = crate::rules::content::Content::builtin();
        (c.units.clone(), c.items.clone())
    };
    let picture: &dyn Fn(u32) -> Option<usize> = &|id| Some(id as usize * 10);
    crate::pack::compile::compile_with(pkg, &crate::pack::compile::Base { units: &units, items: &items, picture }, "en", "demo")
        .unwrap_or_else(|r| panic!("{}", r.to_text()))
}

/// The skip list for the demo diff: the scenario picture and the event with a custom picture.
const DEMO_SKIP: [&str; 2] = ["scenario_picture", "events[2].custom_picture"];

#[test]
fn moving_a_building_keeps_every_other_byte() {
    let (scenario, _pkg, imported) = crate::pack::import_dtm::tests::import_demo();
    let (dir, original) = write_imported(&imported);
    let _guard = scopeguard_dir(&dir);

    let mut ws = Workspace::open(&dir).unwrap();
    ws.apply(Edit::SetCell {
        at: Locator { file: "maps/demo/map.toml".into(), kind: Kind::Building, id: Some("tavern-1".into()), index: 0 },
        cell: (46, 7),
    }).expect("the tavern moves one cell");
    ws.save_all().unwrap();

    for (path, bytes) in &original {
        if path == "maps/demo/map.toml" {
            assert!(fs::read(dir.join(path)).unwrap() != *bytes, "map.toml changed by the move");
            continue;
        }
        let on_disk = fs::read(dir.join(path)).unwrap();
        assert_eq!(&on_disk, bytes, "file {path} changed after the move");
    }

    let pkg = crate::pack::load::Package::parse(crate::pack::files::Files::from_dir(&dir).unwrap()).0;
    let c = compile_demo_package(&pkg);
    let diff = crate::dt::dtm_dump::diff(&scenario, &c.scenario, &DEMO_SKIP);
    for line in &diff {
        assert!(line.starts_with("buildings[4]."), "unexpected diff line: {line}");
    }
    assert!(diff.iter().any(|l| l.starts_with("buildings[4].x: ")), "the tavern moved: {diff:?}");
    assert!(!diff.iter().any(|l| l.starts_with("buildings[4].y")), "only x changed: {diff:?}");
}

#[test]
fn painting_one_cell_keeps_every_other_byte_exact() {
    let (scenario, _pkg, imported) = crate::pack::import_dtm::tests::import_demo();
    let (dir, original) = write_imported(&imported);
    let _guard = scopeguard_dir(&dir);

    let original_png = original.iter().find(|(p, _)| p == "maps/demo/terrain.png").map(|(_, b)| b.clone()).unwrap();

    let mut ws = Workspace::open(&dir).unwrap();
    let i = ws.open_terrain("demo").unwrap();
    ws.paint("demo", &[(1, 1)], 4).unwrap(); // road
    ws.paint_end();
    ws.save_terrain(i).unwrap();

    for (path, bytes) in &original {
        if path == "maps/demo/terrain.png" {
            continue;
        }
        let on_disk = fs::read(dir.join(path)).unwrap();
        assert_eq!(&on_disk, bytes, "file {path} changed after the paint");
    }

    let saved = fs::read(dir.join("maps/demo/terrain.png")).unwrap();
    assert_ne!(saved, original_png, "the painting rewrote the picture");
    let saved_terrain = crate::pack::terrain::decode(&saved, &crate::pack::terrain::Palette::default()).unwrap();
    let original_terrain = crate::pack::terrain::decode(&original_png, &crate::pack::terrain::Palette::default()).unwrap();
    assert_eq!(saved_terrain.cells.len(), original_terrain.cells.len());
    let w = saved_terrain.width as usize;
    let mut changed = Vec::new();
    for (idx, (&code, &orig)) in saved_terrain.cells.iter().zip(original_terrain.cells.iter()).enumerate() {
        if code != orig {
            changed.push((idx % w, idx / w));
        }
    }
    assert_eq!(changed, vec![(1, 1)], "exactly the painted cell changed");
    assert_eq!(saved_terrain.cells[(w + 1) as usize], 4);

    let pkg = crate::pack::load::Package::parse(crate::pack::files::Files::from_dir(&dir).unwrap()).0;
    let c = compile_demo_package(&pkg);
    let diff = crate::dt::dtm_dump::diff(&scenario, &c.scenario, &DEMO_SKIP);
    assert_eq!(diff.len(), 1, "the compile-back diff is only the terrain line: {diff:?}");
    assert!(diff[0].starts_with("terrain"), "{:?}", diff);
}

#[test]
fn undoing_both_edits_restores_every_file_byte_for_byte() {
    let (scenario, _pkg, imported) = crate::pack::import_dtm::tests::import_demo();
    let (dir, original) = write_imported(&imported);
    let _guard = scopeguard_dir(&dir);

    let mut ws = Workspace::open(&dir).unwrap();
    ws.apply(Edit::SetCell {
        at: Locator { file: "maps/demo/map.toml".into(), kind: Kind::Building, id: Some("tavern-1".into()), index: 0 },
        cell: (46, 7),
    }).expect("the tavern moves one cell");
    let _i = ws.open_terrain("demo").unwrap();
    ws.paint("demo", &[(1, 1)], 4).unwrap();
    ws.paint_end();
    ws.save_all().unwrap();

    assert_eq!(ws.undo().expect("undo paint").as_deref(), Some("paint demo terrain"), "paint is one undo step");
    assert_eq!(ws.undo().expect("undo move").as_deref(), Some("move building tavern-1"), "the move is one undo step");
    ws.save_all().unwrap();

    for (path, bytes) in &original {
        let on_disk = fs::read(dir.join(path)).unwrap();
        assert_eq!(&on_disk, bytes, "file {path} is not byte-identical after the undo");
    }

    // The package still compiles and diffs against the import: no edit at all.
    let pkg = crate::pack::load::Package::parse(crate::pack::files::Files::from_dir(&dir).unwrap()).0;
    let c = compile_demo_package(&pkg);
    let diff = crate::dt::dtm_dump::diff(&scenario, &c.scenario, &DEMO_SKIP);
    assert!(diff.is_empty(), "the undone package compiles to the same scenario: {diff:?}");
}

/// The corpus check (skipped unless RAZDOR_DT_DIR and RAZDOR_COMMUNITY_DIR are set): every real
/// map imports, opens in the Workspace, force-saves byte-identically, then moves its first
/// building one cell to a free land cell and compiles back with only position lines in the diff.
#[test]
fn corpus_edit_path_keeps_every_real_map_exact() {
    if std::env::var_os("RAZDOR_DT_DIR").is_none() || std::env::var_os("RAZDOR_COMMUNITY_DIR").is_none() {
        eprintln!("RAZDOR_DT_DIR and RAZDOR_COMMUNITY_DIR both required: skipping the corpus edit test");
        return;
    }
    let samples = crate::pack::import_corpus::discover();
    eprintln!("corpus edit path: {} maps", samples.len());
    let mut per_install: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut moved = 0usize;
    let mut skipped = 0usize;

    for sample in &samples {
        let scenario = crate::dt::dtm::Scenario::load(&sample.path).unwrap();
        let imported = crate::pack::import_dtm::import(&scenario, &sample.map_id, &sample.map_name)
            .unwrap_or_else(|e| panic!("{}: import failed: {e}", sample.map_name));
        let (dir, original) = write_imported(&imported);
        let _guard = scopeguard_dir(&dir);

        let mut ws = Workspace::open(&dir).unwrap();

        // Step 3: the same build the Studio runs on the imported package, with the game's own
        // install — the package must read, the map must compile, and the map tab must have the
        // map to draw.
        let install = Arc::new(sample.install.clone());
        let job = ws.job(Some(sample.map_id.clone()), "en", Some(install));
        let built = build::run(job).expect("the build runs");
        let done = ws.install(built);
        let pkg = ws.package().unwrap();
        assert!(map::map_ids(&pkg).contains(&sample.map_id), "{}: the map is listed", sample.map_name);
        assert!(!pkg_has_errors(&ws), "{}: the package has no errors", sample.map_name);
        let map_id = done.map.unwrap();
        let compiled = done.compiled.expect("the map is compiled");
        let mut view = map::MapView::default();
        view.show(&map_id);
        let problems = view.install(&map_id, compiled);
        assert!(problems.is_empty(), "{}: the map compiles: {problems:?}", sample.map_name);
        assert!(view.current().is_some(), "{}: the map is available to draw", sample.map_name);

        for (path, _) in &original {
            if is_text(path) {
                let idx = ws.open_doc(path).unwrap();
                ws.save(idx).unwrap();
            }
        }
        for path in fs::read_dir(dir.join("maps")).unwrap() {
            let path = path.unwrap().path();
            let map_id = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.join("terrain.png").exists() {
                let idx = ws.open_terrain(&map_id).unwrap();
                ws.save_terrain_forced(idx).unwrap();
            }
        }

        // Every file byte-identical after the open/save.
        for (path, bytes) in &original {
            let on_disk = fs::read(dir.join(path)).unwrap();
            assert_eq!(&on_disk, bytes, "{}: file {path} changed after the studio save", sample.map_name);
        }

        // Move the first building one cell to a free land cell (if any).
        let file = format!("maps/{}/map.toml", sample.map_id);
        let loc = ws.spans(&file).unwrap()
            .into_iter()
            .find(|(l, _)| l.kind == Kind::Building)
            .map(|(l, _)| l);
        let Some(loc) = loc else {
            eprintln!("{}: no buildings: byte-identical sweep ran", sample.map_name);
            *per_install.entry(sample.install_name.clone()).or_insert(0) += 1;
            skipped += 1;
            drop(_guard);
            continue;
        };
        let Some(b) = scenario.buildings.first().cloned() else {
            eprintln!("{}: no scenario buildings: byte-identical sweep ran", sample.map_name);
            *per_install.entry(sample.install_name.clone()).or_insert(0) += 1;
            skipped += 1;
            drop(_guard);
            continue;
        };
        // The map's first [[building]] must be the scenario's first building (the import writes
        // the file in scenario order; a dropped building would leave a gap, not a table).
        let locator_cell = {
            let text = ws.text_of(&file).unwrap();
            // The locator alone cannot carry the cell; read it from the map text.
            let table = text.parse::<toml::Table>().expect("map.toml parses");
            let entries = table.get("building").and_then(|b| b.as_array()).unwrap();
            let entry = entries.get(loc.index).and_then(|b| b.as_table()).unwrap();
            let cell = entry.get("cell").and_then(|c| c.as_array()).unwrap();
            (cell.first().unwrap().as_integer().unwrap() as i32, cell.get(1).unwrap().as_integer().unwrap() as i32)
        };
        assert_eq!((b.x as i32, b.y as i32), locator_cell, "{}: the first map building is the scenario's first (cell {locator_cell:?})", sample.map_name);

        let (sx, sy) = (b.size_x.max(1) as i32, b.size_y.max(1) as i32);
        let other_footprints: Vec<Vec<(i32, i32)>> = scenario.buildings.iter().skip(1).map(|ob| {
            crate::rules::world::footprint_cells((ob.x as i32, ob.y as i32), (ob.size_x.max(1) as i32, ob.size_y.max(1) as i32)).collect()
        }).collect();
        let (w, h) = (scenario.header.width as i32, scenario.header.height as i32);
        let terrain = &scenario.terrain;
        let code_at = |x: i32, y: i32| -> u8 { terrain[(y as usize) * (w as usize) + x as usize] };
        let is_land = |c: u8| matches!(c, 4..=8 | 10..=14);

        let mut moved_to = None;
        for (dx, dy) in [(1, 0), (0, 1), (-1, 0), (0, -1), (1, -1)] {
            let (ax, ay) = (b.x as i32 + dx, b.y as i32 + dy);
            let cells: Vec<(i32, i32)> = crate::rules::world::footprint_cells((ax, ay), (sx, sy)).collect();
            if cells.iter().any(|&(x, y)| x < 0 || y < 0 || x >= w || y >= h) {
                continue;
            }
            if !cells.iter().all(|&(x, y)| is_land(code_at(x, y))) {
                continue;
            }
            if other_footprints.iter().any(|f| f.iter().any(|c| cells.contains(c))) {
                continue;
            }
            moved_to = Some((ax, ay));
            break;
        }
        let Some((nx, ny)) = moved_to else {
            eprintln!("{}: no free land cell for the first building: byte-identical sweep ran", sample.map_name);
            *per_install.entry(sample.install_name.clone()).or_insert(0) += 1;
            skipped += 1;
            drop(_guard);
            continue;
        };

        ws.apply(Edit::SetCell {
            at: loc.clone(),
            cell: (nx, ny),
        }).expect("move the first building");
        ws.save_all().unwrap();

        let pkg = crate::pack::load::Package::parse(crate::pack::files::Files::from_dir(&dir).unwrap()).0;
        let compiled = crate::pack::compile::compile(&pkg, &sample.install, "en", &sample.map_id)
            .unwrap_or_else(|r| panic!("{}: compile failed: {}", sample.map_name, r.to_text()));
        let skip = crate::pack::import_corpus::skip_paths(&scenario);
        let diff = crate::dt::dtm_dump::diff(&scenario, &compiled.scenario, &skip.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let expected_idx = loc.index;
        for line in &diff {
            let (path, _rest) = line.split_once(": ").unwrap_or((line, ""));
            let idx = path.strip_prefix("buildings[").and_then(|r| r.split(']').next()).unwrap_or("?");
            let leaf = path.rsplit('.').next().unwrap_or(path);
            assert_eq!(idx, expected_idx.to_string().as_str(), "{}: unexpected diff line: {line}", sample.map_name);
            assert!(leaf == "x" || leaf == "y", "{}: unexpected diff line: {line}", sample.map_name);
        }
        assert!(!diff.is_empty(), "{}: the building moved: {diff:?}", sample.map_name);

        eprintln!("corpus: {} ({}): buildings[0] ({}, {}) -> ({}, {})", sample.map_name, sample.install_name, b.x, b.y, nx, ny);
        *per_install.entry(sample.install_name.clone()).or_insert(0) += 1;
        moved += 1;
        drop(_guard);
    }

    eprintln!("corpus: {moved} maps moved, {skipped} skipped (no buildings / no free cell)");
    for (install, n) in &per_install {
        eprintln!("corpus per install: {install}: {n} maps");
    }
}

/// Whether the workspace's problems include an error.
fn pkg_has_errors(ws: &Workspace) -> bool {
    ws.problems.iter().any(|d| d.severity == Sev::Error)
}

// --- Slice 2, step 3: an imported package must build in the Studio the same way the UI does  ---
// (`Workspace::job` → `build::run` → `install`), without the UI.

#[test]
fn an_imported_package_builds_in_the_studio() {
    let (_scenario, _pkg, imported) = crate::pack::import_dtm::tests::import_demo();
    let (dir, _original) = write_imported(&imported);
    let _guard = scopeguard_dir(&dir);

    let mut ws = Workspace::open(&dir).unwrap();
    let built = build::run(ws.job(None, "en", None)).expect("the build runs");
    ws.install(built);
    assert!(ws.package().is_some(), "the package reads: {:?}", ws.problems);
    assert!(!pkg_has_errors(&ws), "no errors: {:?}", ws.problems);

    // The same call the map tab uses: which map shows up.
    let pkg = ws.package().unwrap();
    let ids = map::map_ids(&pkg);
    assert!(ids.contains(&"demo".to_string()), "demo is listed: {ids:?}");
    let shown = map::choose_map(&pkg, None).expect("a map is chosen");
    assert_eq!(shown, "demo");

    // The window sends the map with the game's install; with a real install the map must compile
    // and leave the Map tab with it (the canvas's `maps.current()`).
    if std::env::var_os(crate::dt::install::ENV_VAR).is_none() {
        return;
    }
    let install = Arc::new(crate::dt::install::DtInstall::from_env().unwrap());
    let built = build::run(ws.job(Some(shown.clone()), "en", Some(install))).expect("the build runs");
    let done = ws.install(built);
    assert!(!pkg_has_errors(&ws), "no errors: {:?}", ws.problems);
    let map_id = done.map.unwrap();
    let compiled = done.compiled.expect("a compiled map");
    let mut view = map::MapView::default();
    view.show(&map_id);
    let problems = view.install(&map_id, compiled);
    assert!(problems.is_empty(), "the map compiles: {problems:?}");
    let good = view.current().expect("the map is available to draw");
    assert_eq!(good.compiled.scenario.width(), 50);
}

#[test]
fn marks_of_a_big_map_come_at_once() {
    // An imported map has thousands of tables and hundreds of diagnostics. The marks search the
    // lines once; a scan of the text per table and per diagnostic froze the Studio's frame (the
    // window stopped drawing after the first build of an imported package).
    let file = "maps/big/map.toml";
    let mut text = String::from("[hero]\ncell = [1, 1]\n");
    for i in 0..3000 {
        text.push_str(&format!("\n[[building]]\nid = \"b{i}\"\nkind = \"tower\"\ncell = [{i}, 2]\n"));
    }
    let spans = ed::spans(file, &text).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let mut diags = Vec::new();
    let mut want = Vec::new();
    for n in (0..3000).step_by(5) {
        let line = lines.iter().position(|l| *l == format!("id = \"b{n}\"")).unwrap() as u32 + 1;
        diags.push(crate::pack::diag::Diagnostic { severity: Sev::Warning, file: file.into(), line: Some(line), message: format!("building b{n} is odd"), hint: None, code: None, field: None });
        want.push(map::Selection::Building(format!("b{n}")));
    }
    let marks = map::marks(file, &text, &spans, &diags);
    for sel in &want {
        assert!(marks.iter().any(|m| &m.sel == sel), "{sel:?} is marked");
    }
    assert_eq!(marks.len(), want.len(), "one mark per diagnostic here");
}

#[test]
fn the_stale_list_of_a_build_is_read_from_its_own_overlays() {
    // The package's .toml overlays that do not parse are listed; other files are not read as TOML.
    let overlays = vec![
        ("package.toml".to_string(), b"name = \"x\"\nbroken = \n".to_vec()),
        ("maps/x/terrain.png".to_string(), vec![0xff, 0x00, 0x7b]),
        ("maps/x/map.toml".to_string(), b"[hero]\nx = 1\n".to_vec()),
    ];
    let stale = build::stale_of(&overlays);
    assert_eq!(stale.len(), 1, "only the broken TOML is stale: {stale:?}");
    assert_eq!(stale[0].path, "package.toml");
    assert_eq!(stale[0].line, 2);
}

#[test]
fn the_workspace_takes_the_stale_list_of_the_build_and_keeps_the_last_good_package() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let good = build::run_fast(ws.job(None, "en", None)).unwrap();
    assert!(ws.install_fast(good).is_some(), "a first build is taken");
    assert!(ws.stale.is_empty());
    let kept = ws.package().unwrap();

    // A build whose own texts did not parse (its stale list says so): refused, the package kept.
    let stale = vec![Stale { path: "package.toml".into(), line: 2, message: "expected a value".into() }];
    let bad = build::Fast {
        package: std::sync::Arc::new(crate::pack::load::Package::parse(crate::pack::files::Files::default()).0),
        map: None,
        compiled: None,
        stale: stale.clone(),
        spans: None,
    };
    assert!(ws.install_fast(bad).is_none(), "a stale build is not taken");
    assert_eq!(ws.stale, stale, "the stale list is the build's");
    assert!(Arc::ptr_eq(&ws.package().unwrap(), &kept), "the last good package stays");
    assert!(ws.problems.first().is_some_and(|d| d.file == "package.toml" && d.line == Some(2)), "the stale document is listed first");

    // The next good build clears the stale list.
    let good = build::run_fast(ws.job(None, "en", None)).unwrap();
    assert!(ws.install_fast(good).is_some());
    assert!(ws.stale.is_empty());
}


/// The text and id `place` must give for `what`, computed the full way: every table parsed, the
/// fragment spliced by `apply_to_text`.
fn full_path_place(text: &str, map: &str, what: place::Place) -> (String, Option<String>) {
    let file = format!("maps/{map}/map.toml");
    let all = ed::spans(&file, text).unwrap();
    let taken: std::collections::BTreeSet<String> = all.into_iter().filter(|(l, _)| l.kind == what.kind()).filter_map(|(l, _)| l.id).collect();
    let id = match what {
        place::Place::Building { kind, .. } => Some(place::unique_id(kind, &taken)),
        place::Place::Army { .. } => Some(place::unique_id("army", &taken)),
        place::Place::Point { .. } | place::Place::Object { .. } => None,
    };
    let fragment = place::fragment(map, what, id.as_deref());
    let at = Locator { file, kind: what.kind(), id: id.clone(), index: 0 };
    (ed::apply_to_text(text, &Edit::Insert { at, fragment }).unwrap(), id)
}

/// The places the studio makes: a lantern, objects of three kinds, a building and an army.
fn every_place() -> Vec<place::Place<'static>> {
    vec![
        place::Place::Object { kind: "mountains", cell: (4, 4) },
        place::Place::Point { cell: (7, 8) },
        place::Place::Object { kind: "hills", cell: (5, 2) },
        place::Place::Building { kind: "village", cell: (3, 3) },
        place::Place::Object { kind: "stones", cell: (0, 9) },
        place::Place::Army { model: "feudal", cell: (2, 2) },
    ]
}

/// A big map's text: a hero, `n` objects of three kinds (some with a sprite, some after a blank
/// line), a generated block with a building, an army whose troops span lines, and a point.
fn big_map_text(n: usize) -> String {
    let mut s = String::from("title = \"big\"\n# the map\n\n[hero]\ncell = [1, 2] # start\n\n");
    for i in 0..n {
        s.push_str(&format!("[[object]]\nkind = \"{}\"\ncell = [{}, {}]\n", ["trees", "hills", "stones"][i % 3], i % 200, i / 200));
        if i % 7 == 0 {
            s.push_str("sprite = 3 # a sprite\n");
        }
        if i % 50 == 0 {
            s.push('\n');
        }
    }
    s.push_str("\n# --- generated: buildings ---\n[[building]]\nid = \"village_1\"\ntype = \"village\"\n");
    s.push_str("name = \"x.building.village_1.name\"\ncell = [5, 5]\nfaction = \"neighbour\"\n\n");
    s.push_str("[[army]]\nid = \"army_1\"\nname = \"n\"\ncell = [6, 6]\nfaction = \"neighbour\"\nmodel = \"feudal\"\n");
    s.push_str("troops = [\n    { unit = \"dt:militiaman\", level = 1, count = 3 },\n]\n# --- end generated ---\n\n");
    s.push_str("[[point]]\ncell = [9, 9]\nradius = 3\nactive = true\n");
    s
}

/// The map texts the fast insert is compared on: the example maps, and the shapes the splice has to
/// get right (the end of the file, a generated block right after the last table, multi-line values,
/// no trailing newline, tables of the kinds interleaved, no table of the kind at all).
fn insert_fixtures() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let dir = example("pepelnaya-marka").join("maps");
    for entry in fs::read_dir(&dir).unwrap() {
        let map = entry.unwrap().file_name().into_string().unwrap();
        let text = fs::read_to_string(dir.join(&map).join("map.toml")).unwrap();
        out.push((map, text));
    }
    out.push(("big".into(), big_map_text(1500)));
    out.push(("empty".into(), big_map_text(0)));
    out.push(("bare".into(), big_map_text(40).trim_end().to_string()));
    out.push(("gen-after-last".into(), big_map_text(30).replace("[[point]]", "# --- end generated ---\n[[point]]")));
    out.push(("multi".into(), "[[object]]\nkind = \"a\"\ncell = [\n    1,\n    2,\n] # two lines\n  # a comment line\n\n[[building]]\nid = \"b\"\ncell = [1, 1]\n\n[hero]\ncell = [0, 0]\n[[object]]\nkind = \"c\"\ncell = [3, 3]\n# tail\n".into()));
    out
}

#[test]
fn the_fast_insert_gives_the_full_path_text_and_spans() {
    for (map, text) in insert_fixtures() {
        let file = format!("maps/{map}/map.toml");
        let mut spans = ed::spans(&file, &text).unwrap();
        let mut full = text.clone();
        // Chained: each place is made on the text the last one left, as the window does.
        for what in every_place().into_iter().chain(every_place()) {
            let (want, id) = full_path_place(&full, &map, what);
            let at = Locator { file: file.clone(), kind: what.kind(), id: id.clone(), index: 0 };
            let fragment = place::fragment(&map, what, id.as_deref());
            let got = ed::insert_in_place(&full, &mut spans, &Edit::Insert { at, fragment })
                .unwrap()
                .unwrap_or_else(|| panic!("{map}: the fast path refused {what:?}"));
            assert_eq!(got, want, "{map}: {what:?}");
            assert_eq!(spans, ed::spans(&file, &got).unwrap(), "{map}: spans after {what:?}");
            full = want;
        }
    }
}

#[test]
fn the_fast_insert_refuses_what_it_does_not_take() {
    let text = big_map_text(3);
    let file = BROD.to_string();
    let mut spans = ed::spans(&file, &text).unwrap();
    let hero = Locator { file: file.clone(), kind: Kind::Hero, id: None, index: 0 };
    let hero_insert = Edit::Insert { at: hero, fragment: "[hero]\ncell = [1, 1]\n".into() };
    assert_eq!(ed::insert_in_place(&text, &mut spans, &hero_insert).unwrap(), None);
    let two_tables = Edit::Insert {
        at: Locator { file: file.clone(), kind: Kind::Object, id: None, index: 0 },
        fragment: "[[object]]\nkind = \"a\"\n[[object]]\nkind = \"b\"\n".into(),
    };
    let two = ed::insert_in_place(&text, &mut spans, &two_tables).unwrap().expect("two tables of the kind are taken");
    assert_eq!(spans, ed::spans(&file, &two).unwrap(), "the spans of the new text");
    let mixed = Edit::Insert {
        at: Locator { file: file.clone(), kind: Kind::Object, id: None, index: 0 },
        fragment: "[[point]]\ncell = [1, 1]\n".into(),
    };
    let mut spans = ed::spans(&file, &text).unwrap();
    assert_eq!(ed::insert_in_place(&text, &mut spans, &mixed).unwrap(), None, "a table of another kind is refused");
    assert_eq!(spans, ed::spans(&file, &text).unwrap(), "a refused insert changes no span");
}

/// Places made through a workspace (a Place on a big map must not parse it) give the full path's
/// text and ids, cached spans or not, and the cached spans are the spans of the text.
#[test]
fn places_through_the_workspace_match_the_full_path() {
    for primed in [false, true] {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        if primed {
            let good = build::run_fast(ws.job(Some("brod".into()), "en", None)).unwrap();
            assert!(ws.install_fast(good).is_some());
        }
        let mut want = ws.text_of(BROD).unwrap();
        for what in every_place().into_iter().chain(every_place()) {
            let (text, id) = full_path_place(&want, "brod", what);
            assert_eq!(ws.place("brod", what).unwrap(), id, "primed {primed}: id of {what:?}");
            assert_eq!(ws.text_of(BROD).unwrap(), text, "primed {primed}: text after {what:?}");
            assert_eq!(ws.spans(BROD).unwrap(), ed::spans(BROD, &text).unwrap());
            want = text;
        }
    }
}

#[test]
fn a_primed_index_of_a_text_that_does_not_parse_is_not_used() {
    let copy = Copy::of("pepelnaya-marka");
    let broken = format!("{}\n[[object\n", fs::read_to_string(copy.0.join(BROD)).unwrap());
    fs::write(copy.0.join(BROD), &broken).unwrap();
    let mut ws = Workspace::open(&copy.0).unwrap();
    let good = build::run_fast(ws.job(Some("brod".into()), "en", None)).unwrap();
    let _ = ws.install_fast(good);
    let err = ws.place("brod", every_place()[0]).unwrap_err();
    assert!(err.starts_with("line "), "{err}");
    assert_eq!(ws.text_of(BROD).unwrap(), broken, "nothing was appended");
    let err = ws.apply(Edit::Insert { at: Locator { file: BROD.into(), kind: Kind::Object, id: None, index: 0 }, fragment: "[[object]]\n".into() }).unwrap_err();
    assert!(err.starts_with("stale: maps/brod/map.toml line "), "{err}");
}

/// The fast table edits (the span cache's splices) give the full path's text and spans, on every
/// fixture map: a cell move, a key set, a key removed, an array set, the table removed (last first),
/// and an insert of two objects, each made on the text the last one left.
mod fast_edits {
    use super::*;
    use crate::studio::brush::{self, Forest};
    use std::ops::Range;

    const BROD_MAP: &str = "brod";

    /// Makes `edit` on `cur` both ways: the reference (`apply_to_text`) and the fast path on the spans.
    /// When the fast path takes it, it must give the reference's text and spans; when it refuses,
    /// the reference is the text and the spans are read again.
    fn check_step(file: &str, cur: &mut String, spans: &mut Vec<(Locator, Range<usize>)>, edit: &Edit) {
        let reference = ed::apply_to_text(cur, edit);
        let fast = ed::edit_in_place(cur, spans, edit);
        match (fast, reference) {
            (Some((got, _)), Ok(want)) => {
                if got != want {
                    let at = got.bytes().zip(want.bytes()).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
                    panic!("{file}: text after {} differs at byte {at} (of {} and {}): {:?} vs {:?}", edit.label(), got.len(), want.len(), &got[at.saturating_sub(60)..(at + 30).min(got.len())], &want[at.saturating_sub(60)..(at + 30).min(want.len())]);
                }
                assert_eq!(*spans, ed::spans(file, &got).unwrap(), "{file}: spans after {}", edit.label());
                *cur = got;
            }
            (Some(_), Err(e)) => panic!("{file}: the fast path took {} which the full path refuses: {e}", edit.label()),
            (None, Ok(want)) => {
                *spans = ed::spans(file, &want).unwrap();
                *cur = want;
            }
            (None, Err(_)) => {}
        }
    }

    #[test]
    fn every_fast_table_edit_gives_the_full_path_text_and_spans() {
        let mut fixtures: Vec<(String, String)> = super::insert_fixtures().into_iter().filter(|(m, _)| m != "big").collect();
        fixtures.push(("big".into(), big_map_text(150)));
        for (map, text) in fixtures {
            let file = format!("maps/{map}/map.toml");
            let mut cur = text.clone();
            let mut spans = ed::spans(&file, &cur).unwrap();
            // The first tables of each map (a reference parse of the whole text is taken per step).
            let locs: Vec<Locator> = spans.iter().take(40).map(|(l, _)| l.clone()).collect();
            for (n, at) in locs.iter().enumerate() {
                let steps = [
                    Edit::SetCell { at: at.clone(), cell: (n as i32 + 1, 7) },
                    Edit::SetValue { at: at.clone(), key: "sprite".into(), value: Value::from(40 + n as i64) },
                    Edit::RemoveKey { at: at.clone(), key: "sprite".into() },
                    Edit::SetArray { at: at.clone(), key: "troops".into(), items: vec![Value::from(1_i64)] },
                ];
                for edit in &steps {
                    check_step(&file, &mut cur, &mut spans, edit);
                }
            }
            for at in locs.iter().rev() {
                check_step(&file, &mut cur, &mut spans, &Edit::Remove { at: at.clone() });
            }
            let objects = Locator { file: file.clone(), kind: Kind::Object, id: None, index: 0 };
            let fragment = "[[object]]\nkind = \"x\"\ncell = [2, 2]\n[[object]]\nkind = \"y\" # odd\ncell = [3, 3]\n".to_string();
            check_step(&file, &mut cur, &mut spans, &Edit::Insert { at: objects, fragment });
        }
    }

    #[test]
    fn a_fast_edit_that_changes_an_id_moves_the_locator_with_it() {
        let text = "[[army]]\nid = \"a\"\ncell = [1, 1]\n\n[[army]]\nid = \"b\"\ncell = [2, 2]\n";
        let file = "maps/x/map.toml";
        let mut cur = text.to_string();
        let mut spans = ed::spans(file, &cur).unwrap();
        let at = Locator { file: file.into(), kind: Kind::Army, id: Some("a".into()), index: 0 };
        check_step(file, &mut cur, &mut spans, &Edit::SetValue { at, key: "id".into(), value: Value::from("c") });
        assert!(spans.iter().any(|(l, _)| l.id.as_deref() == Some("c")), "the span answers to the new id");
        let at = Locator { file: file.into(), kind: Kind::Army, id: Some("c".into()), index: 0 };
        check_step(file, &mut cur, &mut spans, &Edit::SetCell { at, cell: (9, 9) });
        assert!(cur.contains("id = \"c\"\ncell = [9, 9]"), "{cur}");
    }

    /// Workspace edits (`apply`) through the cache give the text the full path gives, step by step, and
    /// undo gives the first text back.
    #[test]
    fn workspace_edits_give_the_full_path_text() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let first = ws.text_of(BROD).unwrap();
        let mut want = first.clone();
        let locs: Vec<Locator> = ws.spans(BROD).unwrap().into_iter().map(|(l, _)| l).collect();
        let mut edits: Vec<Edit> = locs.iter().enumerate().map(|(n, at)| Edit::SetCell { at: at.clone(), cell: (n as i32 % 50, 3) }).collect();
        let removals: Vec<Edit> = locs.iter().enumerate().filter(|(n, l)| n % 3 == 0 && l.kind != Kind::Hero).map(|(_, at)| Edit::Remove { at: at.clone() }).collect();
        edits.extend(removals.into_iter().rev());
        // The history keeps LIMIT steps: every edit of the test is one, and undo must reach the first text.
        edits.truncate(crate::studio::history::LIMIT);
        for edit in edits {
            let label = edit.label();
            let next = ed::apply_to_text(&want, &edit);
            match (ws.apply(edit.clone()), next) {
                (Ok(()), Ok(text)) => want = text,
                (Err(_), Err(_)) => {}
                (got, want) => panic!("{label}: workspace {got:?}, full path {want:?}"),
            }
            assert_eq!(ws.text_of(BROD).unwrap(), want, "text after {label}");
            assert_eq!(ws.spans(BROD).unwrap(), ed::spans(BROD, &want).unwrap(), "spans after {label}");
        }
        let mut steps = 0;
        while ws.undo().unwrap().is_some() {
            steps += 1;
        }
        let now = ws.text_of(BROD).unwrap();
        let at = now.bytes().zip(first.bytes()).position(|(a, b)| a != b).unwrap_or(now.len().min(first.len()));
        assert!(now == first, "undo of {steps} steps gives the first text back; texts differ at byte {at}: {:?} vs {:?}", &now[at.saturating_sub(40)..(at + 40).min(now.len())], &first[at.saturating_sub(40)..(at + 40).min(first.len())]);
    }

    /// A forest stroke is one batch: its text is the one the edits give applied one by one, its spans
    /// and object rows are the text's, and one undo gives the text back. A hill erase after it (on the
    /// rows the batch left) does the same.
    #[test]
    fn a_batch_gives_the_text_of_the_edits_one_by_one() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let before = ws.text_of(BROD).unwrap();
        let cells = brush::square(20, 20, 4);
        let old_rows = brush::object_rows(&before);
        assert_eq!(*ws.object_rows(BROD).unwrap(), old_rows, "the rows of the text");
        let edits = brush::forest_edits(BROD, &old_rows, &cells, Forest::Family(3), false, 4);
        assert!(!edits.is_empty(), "the stroke has edits");
        let mut want = before.clone();
        for e in &edits {
            want = ed::apply_to_text(&want, e).unwrap();
        }
        brush::commit(&mut ws, "forests", BROD_MAP, edits, Vec::new()).unwrap();
        assert_eq!(ws.text_of(BROD).unwrap(), want, "the batch's text");
        assert_eq!(ws.spans(BROD).unwrap(), ed::spans(BROD, &want).unwrap(), "the batch's spans");
        assert_eq!(*ws.object_rows(BROD).unwrap(), brush::object_rows(&want), "the batch's object rows");
        assert_eq!(ws.history.undo_label(), Some("forests"));

        let rows = ws.object_rows(BROD).unwrap();
        let erase = brush::hill_erase_edits(BROD, &rows, (20, 20));
        let plant = brush::plant_erase_edits(BROD, &rows, &cells);
        let edits: Vec<Edit> = if plant.is_empty() { erase } else { plant };
        let mut want2 = want.clone();
        for e in &edits {
            want2 = ed::apply_to_text(&want2, e).unwrap();
        }
        brush::commit(&mut ws, "erase", BROD_MAP, edits, Vec::new()).unwrap();
        assert_eq!(ws.text_of(BROD).unwrap(), want2, "the second batch's text");
        assert_eq!(*ws.object_rows(BROD).unwrap(), brush::object_rows(&want2), "its object rows");

        ws.undo().unwrap();
        assert_eq!(ws.text_of(BROD).unwrap(), want, "undo of the erase");
        ws.undo().unwrap();
        assert_eq!(ws.text_of(BROD).unwrap(), before, "undo of the forests");
        assert_eq!(*ws.object_rows(BROD).unwrap(), old_rows, "the rows after undo");
    }

    /// A batch that fails in the middle changes nothing: the document keeps its text and no undo step.
    #[test]
    fn a_failing_batch_changes_nothing() {
        let copy = Copy::of("pepelnaya-marka");
        let mut ws = Workspace::open(&copy.0).unwrap();
        let before = ws.text_of(BROD).unwrap();
        let undo_before = ws.history.undo_label().map(str::to_string);
        let at = Locator { file: BROD.into(), kind: Kind::Object, id: None, index: 0 };
        let bad = Edit::SetCell { at: Locator { file: BROD.into(), kind: Kind::Army, id: Some("nope".into()), index: 0 }, cell: (1, 1) };
        let err = ws.apply_all("batch", vec![Edit::Remove { at }, bad]).unwrap_err();
        assert!(err.contains("nope"), "{err}");
        assert_eq!(ws.text_of(BROD).unwrap(), before);
        assert_eq!(ws.history.undo_label().map(str::to_string), undo_before);
    }
}

/// Timing of the map tools on a big package, for the latency notes (not asserted). Run with
/// `STUDIO_PERF_PKG=<package folder> STUDIO_PERF_MAP=<map id> STUDIO_PERF_TMP=<scratch folder>`, e.g.
/// `cargo test --profile fasttest --lib studio::tests::perf_map_edits -- --ignored --nocapture`.
#[test]
#[ignore = "timing only: see the STUDIO_PERF_* variables in the test"]
fn perf_map_edits() {
    use crate::studio::brush::{self, Forest};
    use crate::studio::place::Place;
    let (Ok(pkg), Ok(map), Ok(tmp)) = (std::env::var("STUDIO_PERF_PKG"), std::env::var("STUDIO_PERF_MAP"), std::env::var("STUDIO_PERF_TMP")) else {
        println!("perf_map_edits: STUDIO_PERF_PKG, STUDIO_PERF_MAP and STUDIO_PERF_TMP are not set");
        return;
    };
    let dest = PathBuf::from(&tmp).join("perf-copy");
    let _ = fs::remove_dir_all(&dest);
    copy_dir(Path::new(&pkg), &dest);
    let mut ws = Workspace::open(&dest).unwrap();
    let file = format!("maps/{map}/map.toml");
    let median = |mut v: Vec<std::time::Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let time = |label: &str, n: usize, mut f: Box<dyn FnMut(usize) + '_>| {
        let mut v = Vec::new();
        for i in 0..n {
            let t = std::time::Instant::now();
            f(i);
            v.push(t.elapsed());
        }
        println!("PERF {label}: median {:?} of {n}", median(v));
    };
    let objects: Vec<(usize, (i64, i64), Option<i64>)> = ws.object_rows(&file).unwrap().iter().map(|r| (r.index, r.cell, r.sprite)).collect();
    let with_sprite = objects.iter().find(|o| o.2.is_some()).map(|o| o.0).unwrap_or(0);
    let plain: Vec<usize> = objects.iter().filter(|o| o.2.is_none()).map(|o| o.0).take(10).collect();
    // A free patch of cells for the strokes: rows of 20 cells, away from the others.
    let patch: Vec<(i64, i64)> = (0..20).map(|i| (200 + i % 20, 150 + i / 20)).collect();
    let loc = |index: usize| Locator { file: file.clone(), kind: Kind::Object, id: None, index };
    time("Remove (one object)", 5, Box::new(|i| ws.apply(Edit::Remove { at: loc(plain[i % plain.len()] - i) }).unwrap()));
    time("SetCell (move an object)", 5, Box::new(|i| ws.apply(Edit::SetCell { at: loc(plain[i]), cell: (210 + i as i32, 100) }).unwrap()));
    time("SetValue (sprite)", 5, Box::new(|i| ws.apply(Edit::SetValue { at: loc(with_sprite), key: "sprite".into(), value: toml_edit::Value::from(10 + i as i64) }).unwrap()));
    time("brush: forest stroke of 20 trees", 3, Box::new(|i| {
        let cells: Vec<(i64, i64)> = patch.iter().map(|&(x, y)| (x, y + 10 * i as i64)).collect();
        let rows = ws.object_rows(&file).unwrap();
        let edits = brush::forest_edits(&file, &rows, &cells, Forest::Family(2), false, 1);
        brush::commit(&mut ws, "forests", "x", edits, Vec::new()).unwrap();
    }));
    time("brush: eraser stroke of 20 cells", 3, Box::new(|i| {
        let cells: Vec<(i64, i64)> = patch.iter().map(|&(x, y)| (x, y + 10 * i as i64)).collect();
        let rows = ws.object_rows(&file).unwrap();
        let edits = brush::plant_erase_edits(&file, &rows, &cells);
        brush::commit(&mut ws, "erase", "x", edits, Vec::new()).unwrap();
    }));
    time("building place (with the mountain check)", 3, Box::new(|i| {
        let cell = (300 + i as i64, 300);
        let rows = ws.object_rows(&file).unwrap();
        let _ = brush::covers_mountains(&rows, cell, (2, 2));
        ws.place(&map, Place::Building { kind: "village", cell: (cell.0 as u32, cell.1 as u32) }).unwrap();
    }));
    let _ = fs::remove_dir_all(&dest);
}

/// Object edits shown at once (`MapView::patch_objects`): the patched scenario is the one a fresh
/// compile of the edited text gives, for places, removals, moves and strokes. Two packages: the
/// demo import (file-ordered objects) and a hand-written one (sorted objects, with ties).
mod object_patch {
    use super::*;
    use crate::pack::compile::{self, Compiled};
    use crate::pack::files::Files;
    use crate::pack::import_dtm::tests::import_demo;
    use crate::pack::load::Package;
    use crate::studio::brush::{self, Forest};
    use crate::studio::map::MapView;
    use crate::studio::newpkg;
    use crate::studio::place::{self, Place};

    /// A package to test on: its map's id and its files.
    struct Fixture {
        map: String,
        files: Files,
    }

    impl Fixture {
        fn file(&self) -> String {
            format!("maps/{}/map.toml", self.map)
        }
        fn text(&self) -> String {
            self.files.text(&self.file()).unwrap().to_string()
        }
        fn package(&self) -> Package {
            Package::parse(self.files.clone()).0
        }
        /// The compile the build makes, on the built-in content.
        fn compiled(&self) -> Compiled {
            let c = crate::rules::content::Content::builtin();
            let picture: &dyn Fn(u32) -> Option<usize> = &|id| Some(id as usize * 10);
            let base = compile::Base { units: &c.units, items: &c.items, picture };
            let pkg = self.package();
            let mut c = compile::compile_with(&pkg, &base, "en", &self.map).unwrap_or_else(|r| panic!("{}", r.to_text()));
            compile::keep_object_text(&pkg, &mut c, &self.map);
            c
        }
    }

    fn fixtures() -> Vec<Fixture> {
        let (_scenario, _pkg, imported) = import_demo();
        let demo = Fixture { map: "demo".into(), files: imported.files.clone() };
        // A hand-written package (sorted objects) with some objects, the first ones on the same cell.
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let parent = std::env::temp_dir().join(format!("razdor-object-patch-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir_all(&parent).unwrap();
        let dir = newpkg::create(&parent, "objects").unwrap();
        let files = Files::from_dir(&dir).unwrap();
        let _ = fs::remove_dir_all(&parent);
        let mut hand = Fixture { map: "main".into(), files };
        let cells = [(30, 30), (12, 40), (30, 30), (5, 5), (20, 2), (12, 40), (40, 40), (7, 9)];
        let kinds = ["trees", "hills", "stones", "thicket", "trees", "hills", "mountains", "trees"];
        let mut text = hand.text();
        for (&(x, y), kind) in cells.iter().zip(kinds) {
            let fragment = place::fragment(&hand.map, Place::Object { kind, cell: (x, y) }, None);
            text = ed::apply_to_text(&text, &Edit::Insert { at: Locator { file: hand.file(), kind: Kind::Object, id: None, index: 0 }, fragment }).unwrap();
        }
        hand.files.insert(&hand.file(), text);
        vec![demo, hand]
    }

    /// The free cells of the map (no object on them), the first `n` in reading order.
    fn free_cells(fx: &Fixture, n: usize) -> Vec<(i64, i64)> {
        let taken: std::collections::BTreeSet<(i64, i64)> = brush::object_rows(&fx.text()).iter().map(|r| r.cell).collect();
        let s = fx.compiled().scenario;
        let (w, h) = (i64::from(s.width()), i64::from(s.height()));
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|c| !taken.contains(c)).take(n).collect()
    }

    fn object_at(fx: &Fixture, index: usize) -> Locator {
        Locator { file: fx.file(), kind: Kind::Object, id: None, index }
    }

    /// Makes `edits` on the fixture: the shown map is patched at once, and the patched scenario equals
    /// the fresh compile of the edited text. Moves the fixture to the edited text.
    fn patch_matches_fresh(fx: &mut Fixture, edits: Vec<Edit>) {
        let before = fx.text();
        let mut maps = MapView::default();
        maps.show(&fx.map);
        maps.install(&fx.map, Ok(fx.compiled()));
        let after = edits.iter().fold(before.clone(), |t, e| ed::apply_to_text(&t, e).unwrap());
        assert!(maps.patch_objects(&before, &after, &edits), "the object edits are shown at once");
        fx.files.insert(&fx.file(), after.clone());
        let want = fx.compiled();
        assert_eq!(want.objects.text, after, "the fresh compile is of the edited text");
        let good = maps.current().unwrap();
        assert_eq!(good.compiled.scenario.objects, want.scenario.objects, "the same objects, in the same order");
        assert_eq!(good.compiled.objects.rows, want.objects.rows, "the same row of each table");
        assert_eq!(good.compiled.objects.text, after);
    }

    #[test]
    fn a_place_is_shown_like_a_fresh_compile() {
        for mut fx in fixtures() {
            let free = free_cells(&fx, 1)[0];
            // A free cell, and the cell of the first object (the new object comes after its equals).
            let tied = brush::object_rows(&fx.text())[0].cell;
            for cell in [free, tied] {
                let fragment = place::fragment(&fx.map, Place::Object { kind: "hills", cell: (cell.0 as u32, cell.1 as u32) }, None);
                let at = object_at(&fx, 0);
                patch_matches_fresh(&mut fx, vec![Edit::Insert { at, fragment }]);
            }
        }
    }

    #[test]
    fn a_removal_is_shown_like_a_fresh_compile() {
        for mut fx in fixtures() {
            for pick in [0, 1, 2] {
                let n = brush::object_rows(&fx.text()).len();
                assert!(n > 2, "the map has objects");
                let index = [0, n / 2, n - 1][pick];
                let at = object_at(&fx, index);
                patch_matches_fresh(&mut fx, vec![Edit::Remove { at }]);
            }
        }
    }

    #[test]
    fn a_move_is_shown_like_a_fresh_compile_and_a_tie_is_left_to_a_sorted_build() {
        for mut fx in fixtures() {
            for index in [0, 3] {
                let free = free_cells(&fx, 1)[0];
                let edit = Edit::SetCell { at: object_at(&fx, index), cell: (free.0 as i32, free.1 as i32) };
                patch_matches_fresh(&mut fx, vec![edit]);
            }
            // Onto the cell of another object: a sorted list would depend on the file order (left to the
            // build); a file-ordered one has no such order and takes it.
            let text = fx.text();
            let rows = brush::object_rows(&text);
            let tie = rows[1].cell;
            let edit = Edit::SetCell { at: object_at(&fx, 5), cell: (tie.0 as i32, tie.1 as i32) };
            let mut maps = MapView::default();
            maps.show(&fx.map);
            maps.install(&fx.map, Ok(fx.compiled()));
            let after = ed::apply_to_text(&text, &edit).unwrap();
            let sorted = fx.compiled().objects.sorted;
            assert_eq!(maps.patch_objects(&text, &after, std::slice::from_ref(&edit)), !sorted);
            if sorted {
                fx.files.insert(&fx.file(), after);
            }
        }
    }

    #[test]
    fn brush_strokes_are_shown_like_a_fresh_compile() {
        for mut fx in fixtures() {
            let cells = free_cells(&fx, 20);
            let rows = brush::object_rows(&fx.text());
            let forest = brush::forest_edits(&fx.file(), &rows, &cells, Forest::Family(2), false, 1);
            patch_matches_fresh(&mut fx, forest);
            let rows = brush::object_rows(&fx.text());
            let erase = brush::plant_erase_edits(&fx.file(), &rows, &cells);
            patch_matches_fresh(&mut fx, erase);
            let rows = brush::object_rows(&fx.text());
            let on_trees: Vec<(i64, i64)> = rows.iter().filter(|r| r.kind == "trees").map(|r| r.cell).take(10).collect();
            let replace = brush::forest_edits(&fx.file(), &rows, &on_trees, Forest::Thicket, true, 1);
            patch_matches_fresh(&mut fx, replace);
        }
    }

    #[test]
    fn a_key_edit_is_not_shown_at_once() {
        for fx in fixtures() {
            let text = fx.text();
            let mut maps = MapView::default();
            maps.show(&fx.map);
            maps.install(&fx.map, Ok(fx.compiled()));
            let edit = Edit::SetValue { at: object_at(&fx, 0), key: "sprite".into(), value: Value::from(12_i64) };
            let after = ed::apply_to_text(&text, &edit).unwrap();
            assert!(!maps.patch_objects(&text, &after, &[edit]), "a key edit waits for the build");
        }
    }

    #[test]
    fn a_text_the_scenario_was_not_compiled_from_is_not_patched() {
        for fx in fixtures() {
            let text = fx.text();
            let mut maps = MapView::default();
            maps.show(&fx.map);
            maps.install(&fx.map, Ok(fx.compiled()));
            let edit = Edit::Remove { at: object_at(&fx, 0) };
            let stale = format!("{text}\n");
            let after = ed::apply_to_text(&stale, &edit).unwrap();
            assert!(!maps.patch_objects(&stale, &after, &[edit]));
        }
    }

    /// Timing of "burn everything" on a big package (not asserted): the brush's edits as one
    /// `apply_all`, and the text it writes, to compare with the text of an older build. Run with
    /// `STUDIO_PERF_PKG`, `STUDIO_PERF_MAP` and `STUDIO_PERF_TMP` (as `perf_object_patch`); the text
    /// goes to `burn-after.toml` in `STUDIO_PERF_TMP`.
    #[test]
    #[ignore = "timing: see the STUDIO_PERF_* variables"]
    fn perf_burn_everything() {
        let (Ok(pkg), Ok(map), Ok(tmp)) = (std::env::var("STUDIO_PERF_PKG"), std::env::var("STUDIO_PERF_MAP"), std::env::var("STUDIO_PERF_TMP")) else {
            println!("perf_burn_everything: STUDIO_PERF_PKG, STUDIO_PERF_MAP and STUDIO_PERF_TMP are not set");
            return;
        };
        let dest = PathBuf::from(&tmp).join("perf-burn-copy");
        let _ = fs::remove_dir_all(&dest);
        copy_dir(Path::new(&pkg), &dest);
        let mut ws = Workspace::open(&dest).unwrap();
        let file = format!("maps/{map}/map.toml");
        let rows = ws.object_rows(&file).unwrap();
        let edits = brush::burn_tree_edits(&file, &rows);
        let trees = edits.len() / 2;
        let t = std::time::Instant::now();
        ws.apply_all("burn everything", edits).unwrap();
        println!("PERF burn everything ({trees} trees, {} objects): apply_all {:?}", rows.len(), t.elapsed());
        let after = ws.text_of(&file).unwrap();
        fs::write(PathBuf::from(&tmp).join("burn-after.toml"), after).unwrap();
        let _ = fs::remove_dir_all(&dest);
    }

    /// Timing of an object edit on a big package, for the latency notes (not asserted): the edit with
    /// the patch (`apply` + `patch_objects`) against the build's compile. Run with `STUDIO_PERF_PKG`
    /// (the package folder) and `STUDIO_PERF_MAP` (the map id), e.g.
    /// `cargo test --profile fasttest --lib studio::tests::object_patch::perf_object_patch -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing and the real-map check: see the STUDIO_PERF_* variables"]
    fn perf_object_patch() {
        let (Ok(pkg), Ok(map), Ok(tmp)) = (std::env::var("STUDIO_PERF_PKG"), std::env::var("STUDIO_PERF_MAP"), std::env::var("STUDIO_PERF_TMP")) else {
            println!("perf_object_patch: STUDIO_PERF_PKG, STUDIO_PERF_MAP and STUDIO_PERF_TMP are not set");
            return;
        };
        let install = Arc::new(crate::dt::install::DtInstall::from_env().unwrap());
        let dest = PathBuf::from(&tmp).join("perf-object-copy");
        let _ = fs::remove_dir_all(&dest);
        copy_dir(Path::new(&pkg), &dest);
        let mut ws = Workspace::open(&dest).unwrap();
        let file = format!("maps/{map}/map.toml");
        let built = |ws: &Workspace| -> Compiled {
            let job = ws.job(Some(map.clone()), "en", Some(install.clone()));
            build::run(job).unwrap().fast.compiled.unwrap().unwrap()
        };
        let t = std::time::Instant::now();
        let mut maps = MapView::default();
        maps.show(&map);
        maps.install(&map, Ok(built(&ws)));
        println!("PERF build (fast stage, the window's wait for a scenario): {:?}", t.elapsed());
        let rows = ws.object_rows(&file).unwrap();
        let taken: std::collections::BTreeSet<(i64, i64)> = rows.iter().map(|r| r.cell).collect();
        let free: Vec<(i64, i64)> = (150..200).flat_map(|y| (150..200).map(move |x| (x, y))).filter(|c| !taken.contains(c)).take(20).collect();
        let loc = |index: usize| Locator { file: file.clone(), kind: Kind::Object, id: None, index };
        fn run(ws: &mut Workspace, maps: &mut MapView, file: &str, label: &str, edits: Vec<Edit>) {
            let before = ws.text_of(file).unwrap();
            let t = std::time::Instant::now();
            ws.apply_all(label, edits.clone()).unwrap();
            let after = ws.text_of(file).unwrap();
            let shown = maps.patch_objects(&before, &after, &edits);
            println!("PERF {label}: edit + patch {:?}, shown at once: {shown}", t.elapsed());
            assert!(shown);
        }
        let frag = place::fragment(&map, Place::Object { kind: "hills", cell: (free[0].0 as u32, free[0].1 as u32) }, None);
        run(&mut ws, &mut maps, &file, "place one object", vec![Edit::Insert { at: loc(0), fragment: frag }]);
        run(&mut ws, &mut maps, &file, "remove one object", vec![Edit::Remove { at: loc(rows.len() / 2) }]);
        run(&mut ws, &mut maps, &file, "move one object", vec![Edit::SetCell { at: loc(rows.len() / 3), cell: (free[1].0 as i32, free[1].1 as i32) }]);
        let rows = ws.object_rows(&file).unwrap();
        let stroke = brush::forest_edits(&file, &rows, &free, Forest::Family(2), false, 1);
        run(&mut ws, &mut maps, &file, "brush stroke of 20 trees", stroke);
        let t = std::time::Instant::now();
        let fresh = built(&ws);
        println!("PERF build of the edited map (for comparison): {:?}", t.elapsed());
        let good = maps.current().unwrap();
        assert_eq!(good.compiled.scenario.objects, fresh.scenario.objects, "the patched objects are the built ones");
        let _ = fs::remove_dir_all(&dest);
    }
}

/// Placing a building and an army adds their tables and their name texts, one undo step each; one
/// undo takes both back.
#[test]
fn place_adds_the_name_text_in_the_same_undo_step() {
    use crate::studio::place::Place;
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let map_before = ws.text_of(BROD).unwrap();
    let texts_before = texts_of(&ws);
    let steps = ws.history.undo_len();
    let b = ws.place("brod", Place::Building { kind: "village", cell: (3, 3) }).unwrap().unwrap();
    let a = ws.place("brod", Place::Army { model: "feudal", cell: (10, 10) }).unwrap().unwrap();
    assert_eq!(ws.history.undo_len(), steps + 2, "one undo step per place");
    ws.save_all().unwrap();
    let (pkg, _) = ws.read_package().unwrap();
    let defined = |key: String, want: &str| pkg.texts.values().any(|t| t.get(&key).map(String::as_str) == Some(want));
    assert!(defined(format!("brod.building.{b}.name"), &b), "the building's name text");
    assert!(defined(format!("brod.army.{a}.name"), &a), "the army's name text");
    ws.undo().unwrap();
    ws.undo().unwrap();
    assert_eq!(ws.text_of(BROD).unwrap(), map_before, "the tables are gone");
    assert_eq!(texts_of(&ws), texts_before, "the texts are gone");
}

/// The texts of every texts file of the package, by file.
fn texts_of(ws: &Workspace) -> Vec<(String, String)> {
    ws.entries.iter().filter(|e| e.starts_with("texts/")).map(|e| (e.clone(), ws.text_of(e).unwrap_or_default())).collect()
}

/// A placed building and army compile on the install, at their cells.
#[test]
fn a_placed_building_and_army_compile_on_the_install() {
    if std::env::var_os(crate::dt::install::ENV_VAR).is_none() {
        return;
    }
    use crate::studio::place::Place;
    let install = crate::dt::install::DtInstall::from_env().unwrap();
    let copy = Copy::of("pepelnaya-marka");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let b = ws.place("brod", Place::Building { kind: "village", cell: (3, 3) }).unwrap().unwrap();
    let a = ws.place("brod", Place::Army { model: "feudal", cell: (10, 10) }).unwrap().unwrap();
    ws.save_all().unwrap();
    let (mut pkg, _) = ws.read_package().unwrap();
    // The example's story uses actions cut in the Studio round (T005, fd0cb432); this test is about the map.
    pkg.triggers.clear();
    pkg.dialogs.clear();
    let mut view = map::MapView::default();
    view.show("brod");
    let problems = view.compile(&pkg, &install, "en");
    let errors: Vec<_> = problems.iter().filter(|d| d.severity == Sev::Error).collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(problems.is_empty(), "{problems:?}");
    let good = view.current().expect("brod compiles");
    let spec = pkg.maps["brod"].spec.as_ref().unwrap();
    assert_eq!(map::hit(&good.compiled, spec, (3, 3)), Some(map::Selection::Building(b)));
    assert_eq!(map::hit(&good.compiled, spec, (10, 10)), Some(map::Selection::Army(a)));
}

/// The real map given by `STUDIO_PLACE_PKG` (a package folder) and `STUDIO_PLACE_MAP` (its map id),
/// with `STUDIO_PLACE_TMP` for the copy: one building and one army placed on it compile without
/// errors. `cargo test --profile fasttest --lib studio::tests::place_on_a_real_map -- --ignored`.
#[test]
#[ignore = "needs a real package: see the STUDIO_PLACE_* variables"]
fn place_on_a_real_map() {
    use crate::studio::place::Place;
    let (Ok(pkg_dir), Ok(map), Ok(tmp)) = (std::env::var("STUDIO_PLACE_PKG"), std::env::var("STUDIO_PLACE_MAP"), std::env::var("STUDIO_PLACE_TMP")) else {
        println!("place_on_a_real_map: STUDIO_PLACE_PKG, STUDIO_PLACE_MAP and STUDIO_PLACE_TMP are not set");
        return;
    };
    let install = crate::dt::install::DtInstall::from_env().unwrap();
    let dest = PathBuf::from(&tmp).join("place-copy");
    let _ = fs::remove_dir_all(&dest);
    copy_dir(Path::new(&pkg_dir), &dest);
    let mut ws = Workspace::open(&dest).unwrap();
    ws.place(&map, Place::Building { kind: "village", cell: (40, 40) }).unwrap();
    ws.place(&map, Place::Army { model: "feudal", cell: (46, 46) }).unwrap();
    ws.save_all().unwrap();
    let (pkg, _) = ws.read_package().unwrap();
    let mut view = map::MapView::default();
    view.show(&map);
    let problems = view.compile(&pkg, &install, "en");
    let errors: Vec<_> = problems.iter().filter(|d| d.severity == Sev::Error).collect();
    assert!(errors.is_empty(), "{errors:?}");
    let _ = fs::remove_dir_all(&dest);
}

/// Timing probe on a real map (`RAZDOR_STUDIO_PKG`: a copy of a package folder; run with `--ignored
/// --nocapture`): a marquee delete of about 50 tables, its undo and redo, then a cut and its undo.
/// Prints the time of each step and the bytes the history keeps for the delete.
#[test]
#[ignore]
fn marquee_delete_and_cut_timing_on_a_real_map() {
    use crate::studio::geometry::CellRect;
    use crate::studio::select::Mask;
    use std::time::Instant;
    let pkg = std::env::var("RAZDOR_STUDIO_PKG").expect("RAZDOR_STUDIO_PKG");
    let mut ws = Workspace::open(Path::new(&pkg)).expect("package");
    let map = fs::read_dir(Path::new(&pkg).join("maps")).unwrap().next().unwrap().unwrap().file_name().to_string_lossy().into_owned();
    let i = ws.open_terrain(&map).unwrap();
    let (w, h) = (ws.terrains[i].terrain.width, ws.terrains[i].terrain.height);
    let file = format!("maps/{map}/map.toml");
    let text = ws.text_of(&file).unwrap();
    let cells: Vec<(i64, i64)> = ed::spans(&file, &text).unwrap().into_iter().filter_map(|(_, r)| brush::cell_of_fragment(&text[r])).collect();
    let c = cells[cells.len() / 2];
    let count = |sel: &Mask| ed::spans(&file, &text).unwrap().into_iter().filter(|(l, r)| l.kind != Kind::Hero && brush::cell_of_fragment(&text[r.clone()]).is_some_and(|(x, y)| sel.get(x, y))).count();
    let mut r = 1i64;
    let sel = loop {
        let sel = Mask::of_rect(w, h, CellRect { x0: (c.0 - r) as i32, y0: (c.1 - r) as i32, x1: (c.0 + r) as i32, y1: (c.1 + r) as i32 });
        if count(&sel) >= 50 || r > 500 {
            break sel;
        }
        r += 1;
    };
    let target = region::Target::all();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    eprintln!("selection: radius {r}, {} tables", count(&sel));
    let t = Instant::now();
    region::copy_selection(&mut ws, &map, &sel, &target).unwrap();
    eprintln!("copy (spans read): {:.1} ms", ms(t));
    let t = Instant::now();
    region::copy_selection(&mut ws, &map, &sel, &target).unwrap();
    eprintln!("copy (spans cached): {:.1} ms", ms(t));
    let t = Instant::now();
    ws.with_spans(&file, |spans| spans.iter().filter(|(_, r)| brush::cell_of_fragment(&text[r.clone()]).is_some()).count()).unwrap();
    eprintln!("cell of each table (toml parse per table, cached spans): {:.1} ms", ms(t));
    let kept = ws.history.kept_bytes();
    let t = Instant::now();
    let n = region::clear(&mut ws, &map, &sel, &target, "delete").unwrap();
    eprintln!("delete {n} tables: {:.1} ms, history keeps +{} bytes", ms(t), ws.history.kept_bytes() - kept);
    let t = Instant::now();
    ws.undo().unwrap();
    eprintln!("undo of delete: {:.1} ms", ms(t));
    assert_eq!(ws.text_of(&file).unwrap(), text, "undo restores the text exactly");
    let t = Instant::now();
    ws.redo().unwrap();
    eprintln!("redo of delete: {:.1} ms", ms(t));
    ws.undo().unwrap();
    let t = Instant::now();
    region::cut(&mut ws, &map, &sel, &target).unwrap();
    eprintln!("cut: {:.1} ms", ms(t));
    let t = Instant::now();
    ws.undo().unwrap();
    eprintln!("undo of cut: {:.1} ms", ms(t));
    assert_eq!(ws.text_of(&file).unwrap(), text, "undo of the cut restores the text exactly");
}

#[test]
fn a_dirty_file_changed_on_disk_is_not_saved_until_its_question_is_answered() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    let idx = ws.open_doc("package.toml").unwrap();
    let on_disk_before = fs::read_to_string(copy.0.join("package.toml")).unwrap();
    ws.docs[idx].text.push_str("# typed\n");
    let disk = format!("{}# disk\n", ws.docs[idx].saved);
    assert!(matches!(ws.on_disk_change("package.toml", &disk), Reconcile::Asks { .. }));
    assert!(ws.save(idx).is_err(), "a save would write over the disk text");
    assert_eq!(fs::read_to_string(copy.0.join("package.toml")).unwrap(), on_disk_before);
    ws.keep_mine("package.toml", &disk).unwrap();
    ws.save(idx).unwrap();
    assert!(!ws.docs[idx].is_dirty());
    assert_eq!(fs::read_to_string(copy.0.join("package.toml")).unwrap(), ws.docs[idx].text);
}

#[test]
fn a_text_file_whose_creation_is_undone_can_be_created_again() {
    let copy = Copy::of("hello-story");
    let mut ws = Workspace::open(&copy.0).unwrap();
    ws.create_text_file("texts/new-lang.toml", "a = 1\n", "new text").unwrap();
    assert!(ws.undo().unwrap().is_some());
    ws.create_text_file("texts/new-lang.toml", "b = 2\n", "new text").unwrap();
    let open: Vec<_> = ws.docs.iter().filter(|d| d.path == "texts/new-lang.toml").collect();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].text, "b = 2\n");
    assert!(ws.create_text_file("texts/new-lang.toml", "c = 3\n", "new text").is_err(), "an open text is not created twice");
}
