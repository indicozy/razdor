//! Placing a new building, army, lantern or object in a map file: the new table's TOML, with a
//! unique id (`<type>_<n>` for buildings and armies), the required fields filled with valid
//! defaults and a text key of its own (`<map>.<kind>.<id>.name`, which the package does not define
//! yet: the checks warn about it). The table is appended by one `Edit::Insert` (one undo step).

use std::collections::BTreeSet;

use toml_edit::Value;

use super::edit::{Edit, Kind, Locator};
use super::texts;
use super::Workspace;

/// What to place, and where (`cell` is the cell the canvas was clicked on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    /// A `[[building]]` of the building type `kind` (`village`, `castle` …).
    Building { kind: &'a str, cell: (u32, u32) },
    /// An `[[army]]` of the model `model` (`feudal`, `bandits` …).
    Army { model: &'a str, cell: (u32, u32) },
    /// A `[[point]]`, a lantern.
    Point { cell: (u32, u32) },
    /// A `[[object]]` of the kind `kind` (`trees`, `hills` …).
    Object { kind: &'a str, cell: (u32, u32) },
}

impl Place<'_> {
    /// The table kind the place adds.
    pub fn kind(&self) -> Kind {
        match self {
            Place::Building { .. } => Kind::Building,
            Place::Army { .. } => Kind::Army,
            Place::Point { .. } => Kind::Point,
            Place::Object { .. } => Kind::Object,
        }
    }
}

/// The unit a new army starts with: the base game's militiaman, a valid troop on every install.
const NEW_ARMY_TROOP: &str = "dt:militiaman";

/// The first `<type>_<n>` (n from 1) that no table of the kind has.
pub fn unique_id(kind_word: &str, taken: &BTreeSet<String>) -> String {
    (1..).map(|n| format!("{kind_word}_{n}")).find(|id| !taken.contains(id)).unwrap_or_default()
}

/// The TOML text of the new table (its header included, one trailing newline).
pub fn fragment(map: &str, place: Place, id: Option<&str>) -> String {
    let cell = |(x, y): (u32, u32)| format!("[{x}, {y}]");
    let quote = |s: &str| Value::from(s).to_string();
    match place {
        Place::Building { kind, cell: c } => {
            let id = id.unwrap_or_default();
            format!(
                "[[building]]\nid = {}\ntype = {}\nname = {}\ncell = {}\nfaction = \"neighbour\"\n",
                quote(id),
                quote(kind),
                quote(&format!("{map}.building.{id}.name")),
                cell(c)
            )
        }
        Place::Army { model, cell: c } => {
            let id = id.unwrap_or_default();
            format!(
                "[[army]]\nid = {}\nname = {}\ncell = {}\nfaction = \"neighbour\"\nmodel = {}\ntroops = [{{ unit = \"{NEW_ARMY_TROOP}\", level = 1, count = 3 }}]\n",
                quote(id),
                quote(&format!("{map}.army.{id}.name")),
                cell(c),
                quote(model)
            )
        }
        Place::Point { cell: c } => format!("[[point]]\ncell = {}\nradius = 3\nactive = true\n", cell(c)),
        Place::Object { kind, cell: c } => format!("[[object]]\nkind = {}\ncell = {}\n", quote(kind), cell(c)),
    }
}

/// Appends the place to the map `map` as one undo step: the table, and its name's text in the
/// package's texts file (`<map>.<kind>.<id>.name`, so the package compiles). Returns the new
/// table's id (buildings and armies) or `None` (lanterns and objects have none). The map's file
/// must parse; nothing changes when the place fails.
pub fn place(ws: &mut Workspace, map: &str, what: Place) -> Result<Option<String>, String> {
    let file = format!("maps/{map}/map.toml");
    let kind = what.kind();
    let taken: BTreeSet<String> =
        ws.with_spans(&file, |spans| spans.iter().filter(|(l, _)| l.kind == kind).filter_map(|(l, _)| l.id.clone()).collect())?;
    let id = match what {
        Place::Building { kind: type_name, .. } => Some(unique_id(type_name, &taken)),
        Place::Army { .. } => Some(unique_id("army", &taken)),
        Place::Point { .. } | Place::Object { .. } => None,
    };
    let fragment = fragment(map, what, id.as_deref());
    let at = Locator { file, kind, id: id.clone(), index: 0 };
    let label = format!("add {} {}", kind.key(), id.as_deref().unwrap_or_default());
    ws.begin_group();
    let done = ws.apply(Edit::Insert { at, fragment }).and_then(|()| match &id {
        Some(id) => add_name(ws, &format!("{map}.{}.{id}.name", kind.key()), id),
        None => Ok(()),
    });
    match done {
        Ok(()) => {
            ws.end_group(&label);
            Ok(id)
        }
        Err(e) => {
            ws.cancel_group();
            Err(e)
        }
    }
}

/// Sets the text `key` (the new table's name) to `name` in the package's texts file: the file of
/// the current language when the package has it, else its first texts file, else a new
/// `texts/<lang>.toml` made the way `newpkg` makes one. The compile falls back to any language.
fn add_name(ws: &mut Workspace, key: &str, name: &str) -> Result<(), String> {
    let text_files: Vec<String> = ws.entries.iter().filter(|e| e.starts_with("texts/") && e.ends_with(".toml")).cloned().collect();
    let lang = if matches!(crate::i18n::lang(), crate::i18n::Lang::Ru) { "ru" } else { "en" };
    let file = match text_files.iter().find(|f| *f == &format!("texts/{lang}.toml")).or(text_files.first()) {
        Some(file) => file.clone(),
        None => {
            let file = format!("texts/{lang}.toml");
            ws.create_text_file(&file, &texts::empty_file(&[key.to_string()]), "add texts")?;
            file
        }
    };
    let lang = file.trim_start_matches("texts/").trim_end_matches(".toml").to_string();
    let (_, edit) = texts::set_cell(&lang, key, name);
    ws.apply_docs("add name", vec![(file, vec![edit])])
}
