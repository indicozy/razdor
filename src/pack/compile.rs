//! Compiles a package into what the engine plays: the package's units and items (each cloned from
//! its base with the overrides, under a new id), and one of its maps as a `.DTm` scenario.
//!
//! Ids. A package unit gets `UNIT_BASE + n` (n = its position in `units/`), so its ids start where
//! the base game's end (units 1 to 102; 1 to 3 are the hero classes). A troop slot holds a unit id
//! in one byte, and 255 means "any unit" in an event's removal list and 254 "added by an event",
//! so a package has at most `UNIT_LIMIT` = 55 units (200 to 254). A package item gets
//! `ITEM_BASE + n`: the base game's items end at 167, and the items an event or a hero's preset
//! names are one byte too (`artifacts_add: [u8; 4]`, `HeroPreset::artifacts`), so items 200 to 255
//! are the ones events can give: `ITEM_LIMIT` = 56. The base game's units end at 102 and items at
//! 167 (`Rus_Units.ini`, `Rus_Artefacts.ini`), so 200 leaves room for both.
//!
//! Pictures. A package unit has no picture of its own: it is drawn with the picture of its root
//! base unit (`DtInstall::unit_picture_frame`), so [`Compiled::pictures`] gives the new id that frame.

use std::collections::BTreeMap;

use super::aliases;
use super::check::check;
use super::content::{ItemSpec, UnitSpec};
use super::diag::Report;
use super::load::{Located, Package};
use super::map::{parse_date, ArmySpec, BuildingSpec, MapFile, ObjectSpec, TroopSpec, Victory};
use serde::Deserialize;
use super::refs::{DtKind, Ref};
use super::terrain::{self, Palette};
use crate::dt::data::{ArtefactDef, UnitDef};
use crate::dt::dtm::{
    Army, Building, Event, EventConditions, EventResults, GameDate, Header, HeroPreset, MapObject, NamedCharacter, Point, RecruitSlot,
    Scenario, Troop,
};
use crate::dt::install::DtInstall;
use crate::rules::content::{ItemId, UnitId};
use super::resolve::Resolve;

// The base game's units end at 102 (1 to 3 are the hero classes) and its items at 167.
const _: () = assert!(UNIT_BASE > 102 && ITEM_BASE > 167);

/// The first id of a package unit.
pub const UNIT_BASE: u32 = 200;
/// The most units a package may have (ids 200 to 254).
pub const UNIT_LIMIT: usize = 55;
/// The first id of a package item.
pub const ITEM_BASE: u32 = 200;
/// The most items a package may have (ids 200 to 255).
pub const ITEM_LIMIT: usize = 56;
/// The most named characters a scenario holds (`named_character_slots`).
pub const NAMED_LIMIT: usize = 32;
/// The most troops a slot list holds (a hero, an army, a garrison: six slots).
pub const TROOP_SLOTS: usize = 6;

/// A compiled package, for one of its maps.
#[derive(Debug)]
pub struct Compiled {
    pub scenario: Scenario,
    /// The package's units, with their new ids, in `units/` order.
    pub units: Vec<UnitDef>,
    /// The package's items, with their new ids, in `items/` order.
    pub items: Vec<ArtefactDef>,
    /// `(new unit id, picture frame)` of each package unit with a picture (see the module docs).
    pub pictures: Vec<(u32, usize)>,
    /// The ids of this map's armies and buildings, and of the package's units and items, by name.
    pub names: MapNames,
    /// The map file's text and where its `[[object]]` rows are in `scenario.objects` (see [`ObjectOrder`]).
    pub objects: ObjectOrder,
}

/// The `[[object]]` rows of a compiled map: the text they were compiled from (studio only, see
/// [`keep_object_text`]), the index of each row
/// (file order) in `scenario.objects`, and whether the objects are sorted (a hand-written package's
/// are, an imported one keeps the file order). The studio's canvas edits follow this order to change
/// the scenario's objects as a new compile would (`studio::objects`).
#[derive(Clone, Debug)]
pub struct ObjectOrder {
    pub text: String,
    pub rows: Vec<usize>,
    pub sorted: bool,
}

/// The base game a package builds on: its unit and item definitions, and the picture frame of a
/// unit type by its `GlobalIndex`.
pub struct Base<'a> {
    pub units: &'a [UnitDef],
    pub items: &'a [ArtefactDef],
    pub picture: &'a dyn Fn(u32) -> Option<usize>,
}

/// Compiles `map_id` of `pkg` on the install `install`; `lang` picks the texts (any language
/// the package has, if it lacks that one). The report holds the errors of [`check`] or of the
/// compile.
pub fn compile(pkg: &Package, install: &DtInstall, lang: &str, map_id: &str) -> Result<Compiled, Report> {
    let base = Base { units: &install.units, items: &install.artefacts, picture: &|id| install.unit_picture_frame(id) };
    compile_with(pkg, &base, lang, map_id)
}

/// [`compile`] on a base given directly (the tests use the built-in demo content).
pub fn compile_with(pkg: &Package, base: &Base, lang: &str, map_id: &str) -> Result<Compiled, Report> {
    let report = check(pkg);
    if report.has_errors() {
        return Err(report);
    }
    compile_map(pkg, base, lang, map_id)
}

/// The map drawn as the engine would play it, whatever the package's checks say. The studio's
/// canvas shows a map that has placement errors (overlapping footprints, an army in a wall) and
/// marks them itself, so the caller runs [`check`] and this does not. What is still refused: a
/// footprint side outside 1 to 9 (the scenario could not lay the building out) and the compile's
/// own errors (a unit or text that does not resolve).
pub fn compile_drawn(pkg: &Package, install: &DtInstall, lang: &str, map_id: &str) -> Result<Compiled, Report> {
    let base = Base { units: &install.units, items: &install.artefacts, picture: &|id| install.unit_picture_frame(id) };
    if let Some(spec) = pkg.maps.get(map_id).and_then(|m| m.spec.as_ref()) {
        for b in &spec.building {
            let b = b.get_ref();
            let (w, h) = footprint_of(b);
            if !(1..=super::map_check::MAX_FOOTPRINT).contains(&w) || !(1..=super::map_check::MAX_FOOTPRINT).contains(&h) {
                return Err(one_error(format!("building `{}`: its footprint {w}×{h} cannot be laid out", b.id)));
            }
        }
    }
    compile_map(pkg, &base, lang, map_id)
}

/// The compile of one map, after the checks (see [`compile_with`] and [`compile_drawn`]).
pub(crate) fn compile_map(pkg: &Package, base: &Base, lang: &str, map_id: &str) -> Result<Compiled, Report> {
    let mut r = Report::default();
    let texts = Texts { pkg, lang };
    let units = unit_ids(pkg);
    let items = item_ids(pkg);

    let mut out_units = Vec::new();
    let mut pictures = Vec::new();
    for u in &pkg.units {
        if !units.contains_key(u.value.id.as_str()) {
            continue;
        }
        match unit_def(pkg, &units, base, &texts, &u.value.id, 0) {
            Ok((def, root)) => {
                if let Some(frame) = (base.picture)(root) {
                    pictures.push((def.id, frame));
                }
                out_units.push(def);
            }
            Err(e) => r.error(&u.file, Some(u.line), e),
        }
    }
    let mut out_items = Vec::new();
    for i in &pkg.items {
        if !items.contains_key(i.value.id.as_str()) {
            continue;
        }
        match item_def(pkg, &items, base, &texts, &i.value.id, 0) {
            Ok(def) => out_items.push(def),
            Err(e) => r.error(&i.file, Some(i.line), e),
        }
    }
    if r.has_errors() {
        return Err(r);
    }

    let map = pkg.maps.get(map_id).ok_or_else(|| one_error(format!("no map `{map_id}` in the package: its maps are {}", list(pkg.maps.keys()))))?;
    let spec = map.spec.as_ref().ok_or_else(|| one_error(format!("maps/{map_id}/map.toml does not parse")))?;
    let (scenario, rows) = scenario_of(pkg, &units, &texts, &map.file, map_id, spec)?;
    let sorted = pkg.manifest.as_ref().and_then(|m| m.imported_from.as_deref()).is_none();
    // The ids a trigger's name resolves to: the map's armies and buildings in file order (the
    // scenario's ids: army `i + 1`, building `i + 1`), the package's own units and items.
    let names = MapNames {
        units: units.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        items: items.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        armies: spec.army.iter().enumerate().map(|(i, a)| (a.get_ref().id.clone(), (i + 1) as u16)).collect(),
        buildings: spec.building.iter().enumerate().map(|(i, b)| (b.get_ref().id.clone(), (i + 1) as u16)).collect(),
        battles: spec.army.iter().enumerate().filter_map(|(i, a)| a.get_ref().battle.as_ref().map(|r| ((i + 1) as u16, r.clone()))).collect(),
    };
    // The text is left out: only the studio reads it (see `keep_object_text`).
    Ok(Compiled { scenario, units: out_units, items: out_items, pictures, names, objects: ObjectOrder { text: String::new(), rows, sorted } })
}

/// Puts the text of map `map_id`'s file into `compiled.objects.text`: the studio's canvas edits
/// compare and follow it. A compile leaves it out (the game does not need a copy of the map file).
pub fn keep_object_text(pkg: &Package, compiled: &mut Compiled, map_id: &str) {
    if let Some(map) = pkg.maps.get(map_id) {
        compiled.objects.text = pkg.files.get(&map.file).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    }
}

/// The names of one compiled map's ids: what a package's triggers and dialogs refer to, resolved
/// to the engine's ids (`rules::triggers::Resolve`). Built by [`compile_with`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MapNames {
    /// The battle of each map army that names one (`[[army]] battle`), by the army's id.
    pub battles: std::collections::BTreeMap<u16, String>,
    /// The package's units and items by their local ids.
    pub units: BTreeMap<String, u32>,
    pub items: BTreeMap<String, u32>,
    /// The map's armies and buildings by their ids in `map.toml`.
    pub armies: BTreeMap<String, u16>,
    pub buildings: BTreeMap<String, u16>,
}

impl Resolve for MapNames {
    fn unit(&self, local: &str) -> Option<UnitId> {
        self.units.get(local).map(|&u| UnitId(u))
    }

    fn item(&self, local: &str) -> Option<ItemId> {
        self.items.get(local).map(|&i| ItemId(i))
    }

    fn army(&self, name: &str) -> Option<u16> {
        self.armies.get(name).copied()
    }

    fn building(&self, name: &str) -> Option<u16> {
        self.buildings.get(name).copied()
    }
}

fn one_error(message: String) -> Report {
    let mut r = Report::default();
    r.error("", None, message);
    r
}

fn list<'a>(names: impl Iterator<Item = &'a String>) -> String {
    let v: Vec<&str> = names.map(String::as_str).collect();
    if v.is_empty() {
        "none".into()
    } else {
        v.join(", ")
    }
}

/// The package's unit ids: each unit's id is `UNIT_BASE` plus its position in `pkg.units`. A
/// duplicate id keeps its first position (`check` reports the duplicate).
pub fn unit_ids(pkg: &Package) -> BTreeMap<&str, u32> {
    let mut ids = BTreeMap::new();
    for (i, u) in pkg.units.iter().enumerate() {
        ids.entry(u.value.id.as_str()).or_insert(UNIT_BASE + i as u32);
    }
    ids
}

/// The package's item ids: `ITEM_BASE` plus the position in `pkg.items`.
pub fn item_ids(pkg: &Package) -> BTreeMap<&str, u32> {
    let mut ids = BTreeMap::new();
    for (i, it) in pkg.items.iter().enumerate() {
        ids.entry(it.value.id.as_str()).or_insert(ITEM_BASE + i as u32);
    }
    ids
}

/// The package's units and items as the game plays them, each with its new id, without a map: the
/// definitions `compile_map` builds (the same `unit_def` and `item_def`), so the studio can price
/// them. Each entry is the local id with its definition, or the message of why it does not resolve.
/// A unit's second value is the `GlobalIndex` of its root base unit.
pub struct PackageDefs {
    pub units: Vec<(String, UnitDefResult)>,
    pub items: Vec<(String, Result<ArtefactDef, String>)>,
}

/// A package unit's definition with its root base's `GlobalIndex`, or why it does not resolve.
pub type UnitDefResult = Result<(UnitDef, u32), String>;

/// The definitions of [`PackageDefs`] for `pkg` on `base`, in the texts of `lang`.
pub fn package_defs(pkg: &Package, base: &Base, lang: &str) -> PackageDefs {
    let texts = Texts { pkg, lang };
    let units = unit_ids(pkg);
    let items = item_ids(pkg);
    let unit_defs = pkg
        .units
        .iter()
        .filter(|u| units.contains_key(u.value.id.as_str()))
        .map(|u| (u.value.id.clone(), unit_def(pkg, &units, base, &texts, &u.value.id, 0)))
        .collect();
    let item_defs = pkg
        .items
        .iter()
        .filter(|i| items.contains_key(i.value.id.as_str()))
        .map(|i| (i.value.id.clone(), item_def(pkg, &items, base, &texts, &i.value.id, 0)))
        .collect();
    PackageDefs { units: unit_defs, items: item_defs }
}

/// The texts of a package in one language, with the other languages as the fallback.
/// The key of a package unit's or item's `extra` with the `GlobalIndex` of the base game's one it draws the pictures
/// of: its own id (from 200) has none in the install. Read with [`picture_id`].
const PICTURE_OF: &str = "PictureOf";

/// The base game's id whose pictures the unit or item `id` with these `extra` keys draws: its own, but for a package's.
pub fn picture_id(extra: &BTreeMap<String, String>, id: u32) -> u32 {
    extra.get(PICTURE_OF).and_then(|v| v.parse().ok()).unwrap_or(id)
}

struct Texts<'a> {
    pkg: &'a Package,
    lang: &'a str,
}

impl Texts<'_> {
    fn get(&self, key: &str) -> Result<String, String> {
        let preferred = self.pkg.texts.get(self.lang).and_then(|t| t.get(key));
        let any = || self.pkg.texts.values().find_map(|t| t.get(key));
        preferred.or_else(any).cloned().ok_or_else(|| format!("text key `{key}` has no text"))
    }
}

/// The unit with local id `id`, as its base game's definition changed by the package, and the
/// `GlobalIndex` of the base game unit its pictures come from.
fn unit_def(pkg: &Package, ids: &BTreeMap<&str, u32>, base: &Base, texts: &Texts, id: &str, depth: u32) -> Result<(UnitDef, u32), String> {
    if depth > UNIT_LIMIT as u32 {
        return Err(format!("base cycle through `{id}`"));
    }
    let spec: &Located<UnitSpec> = pkg.units.iter().find(|u| u.value.id == id).ok_or_else(|| format!("no unit `{id}`"))?;
    let s = &spec.value;
    let (mut def, root) = match &s.base {
        Ref::Dt { kind: DtKind::Unit, alias } => {
            let gi = aliases::resolve(DtKind::Unit, alias).ok_or_else(|| format!("unknown base `dt:{alias}`"))?;
            let mut def = base.units.iter().find(|d| d.id == gi).cloned().ok_or_else(|| format!("the install has no unit {gi} (`dt:{alias}`)"))?;
            def.extra.insert(PICTURE_OF.into(), gi.to_string());
            (def, gi)
        }
        Ref::Local { id: local } => unit_def(pkg, ids, base, texts, local, depth + 1)?,
        other => return Err(format!("base `{other}` is not a unit")),
    };
    def.id = ids.get(id).copied().ok_or_else(|| format!("no id for `{id}`"))?;
    def.name = texts.get(&s.name)?;
    if let Some(d) = &s.description {
        def.description = texts.get(d)?;
    }
    let set = |field: &mut i32, v: Option<i32>| {
        if let Some(v) = v {
            *field = v;
        }
    };
    set(&mut def.cost, s.cost);
    set(&mut def.hits, s.hits);
    set(&mut def.attack_blow, s.attack_blow);
    set(&mut def.attack_shot, s.attack_shot);
    set(&mut def.magic_power, s.magic_power);
    set(&mut def.defence_blow, s.defence_blow);
    set(&mut def.defence_shot, s.defence_shot);
    set(&mut def.protect_life, s.protect_life);
    set(&mut def.protect_death, s.protect_death);
    set(&mut def.protect_elemental, s.protect_elemental);
    set(&mut def.initiative, s.initiative);
    set(&mut def.manevres, s.manevres);
    set(&mut def.regen, s.regen);
    set(&mut def.vampirism, s.vampirism);
    if let Some(v) = s.evasion {
        def.evasion = Some(v);
    }
    Ok((def, root))
}

/// The item with local id `id`, as its base game's definition changed by the package.
fn item_def(pkg: &Package, ids: &BTreeMap<&str, u32>, base: &Base, texts: &Texts, id: &str, depth: u32) -> Result<ArtefactDef, String> {
    if depth > ITEM_LIMIT as u32 {
        return Err(format!("base cycle through `{id}`"));
    }
    let spec: &Located<ItemSpec> = pkg.items.iter().find(|i| i.value.id == id).ok_or_else(|| format!("no item `{id}`"))?;
    let s = &spec.value;
    let mut def = match &s.base {
        Ref::Dt { kind: DtKind::Item, alias } => {
            let gi = aliases::resolve(DtKind::Item, alias).ok_or_else(|| format!("unknown base `dt:item/{alias}`"))?;
            let mut def = base.items.iter().find(|d| d.id == gi).cloned().ok_or_else(|| format!("the install has no item {gi} (`dt:item/{alias}`)"))?;
            def.extra.insert(PICTURE_OF.into(), gi.to_string());
            def
        }
        Ref::Local { id: local } => item_def(pkg, ids, base, texts, local, depth + 1)?,
        other => return Err(format!("base `{other}` is not an item")),
    };
    def.id = ids.get(id).copied().ok_or_else(|| format!("no id for `{id}`"))?;
    def.name = texts.get(&s.name)?;
    if let Some(d) = &s.description {
        def.description = texts.get(d)?;
    }
    if let Some(v) = s.cost {
        def.cost = v;
    }
    Ok(def)
}

/// A unit reference in a map: a `dt:` unit or one of the package's units. Other packages' units
/// are not loaded yet.
pub fn unit_of(text: &str, ids: &BTreeMap<&str, u32>) -> Result<u32, String> {
    match Ref::parse(text)? {
        Ref::Dt { kind: DtKind::Unit, alias } => aliases::resolve(DtKind::Unit, &alias).ok_or_else(|| format!("unknown unit `dt:{alias}`")),
        Ref::Dt { kind, .. } => Err(format!("`{text}` is not a unit: a {} cannot be a troop", kind.word())),
        Ref::Local { id } => ids.get(id.as_str()).copied().ok_or_else(|| format!("no unit `{id}` in the package")),
        Ref::Package { .. } => Err("units of other packages are not loaded yet (slice 1): use a dt: unit or a unit of this package".into()),
    }
}

/// The three hero classes, by their name in `map.toml`, in the header's order.
pub const CLASSES: [&str; 3] = ["knight", "archmage", "ranger"];

/// The factions by their name, in the engine's order: the code of each is its position plus 1
/// (`player` is 1).
pub const FACTIONS: [&str; 4] = ["player", "ally", "neighbour", "enemy"];

/// The factions by their name, with their codes (`player` is 1).
pub fn faction_code(name: &str) -> Option<u8> {
    FACTIONS.iter().position(|f| *f == name).map(|i| i as u8 + 1)
}

/// The building types by name, in the engine's order.
pub const BUILDING_NAMES: [&str; 16] = [
    "palace",
    "town",
    "village",
    "castle",
    "fort",
    "tavern",
    "market",
    "church",
    "smithy",
    "shipyard",
    "altar",
    "dungeon_entrance",
    "ruins",
    "stone_bridge",
    "wooden_bridge",
    "obelisk",
];

/// The variants of each building picture type, from 0: type 1 has 4 (`BUILDING_PICTURES[0]`), type 14 has 10.
pub const BUILDING_PICTURES: [u8; 14] = [4, 8, 6, 9, 1, 3, 6, 7, 6, 5, 1, 9, 10, 10];

/// Whether a building picture `[type, variant]` exists (`BUILDING_PICTURES`).
pub fn building_picture_exists(picture: [u8; 2]) -> bool {
    let [kind, variant] = picture;
    kind >= 1 && BUILDING_PICTURES.get(kind as usize - 1).is_some_and(|&n| variant < n)
}

/// The building type code of a name.
pub fn building_code(name: &str) -> Option<u8> {
    BUILDING_NAMES.iter().position(|b| *b == name).map(|i| i as u8)
}

/// The default footprint of each building type, in [`BUILDING_NAMES`] order: the original maps'
/// most common footprint per type (`size_x` × `size_y` of the install's 24 `.DTm` maps, the 1×1
/// bridges included). Smithy has one sample; palace and obelisk none, so they keep 1×1. A map's
/// `size` overrides it.
///
/// Counts: castle 4×4 (244 of 245), village 4×4 (171 of 411), town 9×9 (8 of 25; 7×6, 7×7 and
/// 8×7 are the others), fort 2×2 (115 of 138), tavern 2×2 (77), market 2×2 (39), church 2×2 (49
/// of 57), smithy 1×1 (1), shipyard 3×4 (23; 4×3 has 20), altar 3×3 (21 of 41), dungeon
/// entrance 2×2 (6), ruins 2×2 (139 of 304), stone bridge 1×1 (374), wooden bridge 1×1 (126).
pub const DEFAULT_FOOTPRINTS: [(u32, u32); 16] = [
    (1, 1), // palace: none in the original maps
    (9, 9), // town
    (4, 4), // village
    (4, 4), // castle
    (2, 2), // fort
    (2, 2), // tavern
    (2, 2), // market
    (2, 2), // church
    (1, 1), // smithy
    (3, 4), // shipyard
    (3, 3), // altar
    (2, 2), // dungeon_entrance
    (2, 2), // ruins
    (1, 1), // stone_bridge
    (1, 1), // wooden_bridge
    (1, 1), // obelisk: none in the original maps
];

/// The footprint of a building type's default, by its name (`None` for an unknown name).
pub fn default_footprint(kind: &str) -> Option<(u32, u32)> {
    building_code(kind).map(|c| DEFAULT_FOOTPRINTS[c as usize])
}

/// The stock maximum of a building. The original's stocks grow back only up to a maximum (`grow_stock`
/// does nothing at 0), so a building with `income` and no maximum paid nothing after its first noon: the
/// pack's `income` is gold a day, and it is paid. Four days' income when the spec leaves it out.
pub fn gold_max_of(b: &BuildingSpec) -> u16 {
    b.gold_max.unwrap_or_else(|| b.income.saturating_mul(4))
}

/// The footprint of a map's building: its `size`, else the type's default. Unvalidated: the
/// package check keeps every side 1 to 8.
pub fn footprint_of(b: &BuildingSpec) -> (u32, u32) {
    match b.size {
        Some([w, h]) => (w, h),
        None => default_footprint(&b.kind).unwrap_or((1, 1)),
    }
}

/// Object kinds: their class and default sprite (`dtm-format.md` §5).
pub const OBJECT_KINDS: [(&str, u8, u8); 7] = [("hills", 1, 10), ("mountains", 5, 10), ("dark_mountains", 6, 10), ("stones", 8, 10), ("trees", 9, 0), ("dead_trees", 10, 108), ("thicket", 11, 0)];

/// Army models by name: the map model code and the behaviour style (`dtm-format.md`, army byte 59).
pub const ARMY_MODELS: [(&str, u8, u8); 7] = [
    ("feudal", 4, 0),
    ("bandits", 5, 1),
    ("peasants", 6, 2),
    ("inactive", 7, 0),
    ("necromancer", 10, 0),
    ("ghosts", 11, 0),
    ("zombies", 12, 0),
];

/// Ships by name, in the code order of army byte 72 (`none` is the default).
pub const SHIPS: [&str; 4] = ["none", "hero", "pirate", "merchant"];

/// Ships by name: the code of army byte 72.
pub fn ship_code(name: &str) -> Option<u8> {
    SHIPS.iter().position(|s| *s == name).map(|i| i as u8)
}

/// Converts a troop list to its six slots. A count of 0 leaves the slot empty.
fn troop_slots(list: &[TroopSpec], ids: &BTreeMap<&str, u32>) -> Result<[Troop; TROOP_SLOTS], String> {
    let mut slots = [Troop::default(); TROOP_SLOTS];
    for (slot, t) in slots.iter_mut().zip(list) {
        let unit = unit_of(&t.unit, ids)?;
        *slot = Troop { unit: u16::from(u8::try_from(unit).map_err(|_| format!("unit {unit} does not fit a troop slot"))?), level: t.level.saturating_sub(1), count: t.count };
    }
    Ok(slots)
}

/// One `ext.dtm` integer, in the given range. Unknown keys and bad types are errors.
fn ext_int(file: &str, key: &str, value: &toml::Value, lo: i64, hi: i64) -> Result<i64, Report> {
    let n = value.as_integer().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an integer")))?;
    if !(lo..=hi).contains(&n) {
        return Err(one_error(format!("{file}: ext.dtm field `{key}` is out of range ({lo}..={hi})")));
    }
    Ok(n)
}

fn ext_u8(file: &str, key: &str, value: &toml::Value) -> Result<u8, Report> {
    Ok(ext_int(file, key, value, 0, 255)? as u8)
}

fn ext_u16(file: &str, key: &str, value: &toml::Value) -> Result<u16, Report> {
    Ok(ext_int(file, key, value, 0, 65535)? as u16)
}

fn ext_u32(file: &str, key: &str, value: &toml::Value) -> Result<u32, Report> {
    Ok(ext_int(file, key, value, 0, 4_294_967_295)? as u32)
}

fn ext_string(file: &str, key: &str, value: &toml::Value) -> Result<String, Report> {
    value.as_str().map(String::from).ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not a string")))
}

fn ext_bytes<const N: usize>(file: &str, key: &str, value: &toml::Value) -> Result<[u8; N], Report> {
    let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an array of {N} integers")))?;
    if arr.len() != N {
        return Err(one_error(format!("{file}: ext.dtm field `{key}` holds {} values: {N} expected", arr.len())));
    }
    let mut out = [0u8; N];
    for (i, v) in arr.iter().enumerate() {
        out[i] = ext_int(file, key, v, 0, 255)? as u8;
    }
    Ok(out)
}

fn ext_u16_array<const N: usize>(file: &str, key: &str, value: &toml::Value) -> Result<[u16; N], Report> {
    let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an array of {N} integers")))?;
    if arr.len() != N {
        return Err(one_error(format!("{file}: ext.dtm field `{key}` holds {} values: {N} expected", arr.len())));
    }
    let mut out = [0u16; N];
    for (i, v) in arr.iter().enumerate() {
        out[i] = ext_int(file, key, v, 0, 65535)? as u16;
    }
    Ok(out)
}

/// One hero preset of the `hero.ext.dtm` `heroes` array: the whole `HeroPreset`.
fn ext_hero_preset(file: &str, key: &str, value: &toml::Value) -> Result<HeroPreset, Report> {
    let table = value.as_table().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not a table")))?;
    let mut preset = HeroPreset::default();
    let mut seen: Vec<&str> = Vec::new();
    for (k, v) in table {
        seen.push(k.as_str());
        match k.as_str() {
            "unknown_0" => preset.unknown_0 = ext_u32(file, &format!("{key}.unknown_0"), v)?,
            "unknown_4" => preset.unknown_4 = ext_u32(file, &format!("{key}.unknown_4"), v)?,
            "gold" => preset.gold = ext_u32(file, &format!("{key}.gold"), v)?,
            "mana" => preset.mana = ext_u32(file, &format!("{key}.mana"), v)?,
            "start_building" => preset.start_building = ext_u16(file, &format!("{key}.start_building"), v)?,
            "unknown_17" => preset.unknown_17 = ext_bytes::<2>(file, &format!("{key}.unknown_17"), v)?,
            "troops" => {
                let arr = v.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}.troops` is not an array")))?;
                if arr.len() > 6 {
                    return Err(one_error(format!("{file}: ext.dtm field `{key}.troops` holds {} slots: 6 at most", arr.len())));
                }
                for (i, slot) in arr.iter().enumerate() {
                    let slot = slot.as_table().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}.troops[{i}]` is not a table")))?;
                    let mut troop = Troop::default();
                    for (tk, tv) in slot {
                        match tk.as_str() {
                            "unit" => troop.unit = ext_u16(file, &format!("{key}.troops[{i}].unit"), tv)?,
                            "level" => troop.level = ext_u8(file, &format!("{key}.troops[{i}].level"), tv)?,
                            "count" => troop.count = ext_u8(file, &format!("{key}.troops[{i}].count"), tv)?,
                            _ => return Err(one_error(format!("{file}: ext.dtm field `{key}.troops[{i}]` has an unknown field `{tk}`"))),
                        }
                    }
                    preset.troops[i] = troop;
                }
            }
            "x" => preset.x = ext_u16(file, &format!("{key}.x"), v)?,
            "y" => preset.y = ext_u16(file, &format!("{key}.y"), v)?,
            "artifacts" => preset.artifacts = ext_u16_array::<3>(file, &format!("{key}.artifacts"), v)?,
            "spells" => preset.spells = ext_u16_array::<6>(file, &format!("{key}.spells"), v)?,
            _ => return Err(one_error(format!("{file}: unknown ext.dtm field `{key}.{k}`"))),
        }
    }
    for required in ["unknown_0", "unknown_4", "gold", "mana", "start_building", "unknown_17", "troops", "x", "y", "artifacts", "spells"] {
        if !seen.contains(&required) {
            return Err(one_error(format!("{file}: ext.dtm field `{key}` is missing `{required}`")));
        }
    }
    Ok(preset)
}

/// The `ext.dtm` facts the importer wrote: the header's raw fields, the scenario's strings, and the
/// hero presets the format does not hold yet. An unknown key or a wrong type is a compile error.
fn apply_ext(file: &str, m: &MapFile, header: &mut Header, campaign_name: &mut String, next_map: &mut String) -> Result<(), Report> {
    if let Some(ext) = &m.ext {
        if let Some(dtm) = ext.get("dtm") {
            let dtm = dtm.as_table().ok_or_else(|| one_error(format!("{file}: ext.dtm is not a table")))?;
            for (key, value) in dtm {
                match key.as_str() {
                    "generator_seed" => header.generator_seed = ext_u32(file, key, value)?,
                    "unknown_0x34" => header.unknown_0x34 = ext_u32(file, key, value)?,
                    "victory_event" => header.victory_event = ext_u16(file, key, value)?,
                    "defeat_event" => header.defeat_event = ext_u16(file, key, value)?,
                    "unknown_0xd4" => header.unknown_0xd4 = ext_bytes::<4>(file, key, value)?,
                    "unknown_0xda" => header.unknown_0xda = ext_bytes::<4>(file, key, value)?,
                    "named_character_slots" => header.named_character_slots = ext_bytes::<32>(file, key, value)?,
                    // Handled in `scenario_of` (it replaces the leader-derived list).
                    "named_characters" => {}
                    "scenario_kind" => header.scenario_kind = ext_u8(file, key, value)?,
                    "carry_over" => header.carry_over = ext_bytes::<7>(file, key, value)?,
                    "unknown_0x117" => header.unknown_0x117 = ext_bytes::<5>(file, key, value)?,
                    "scenario_picture_index" => header.scenario_picture_index = ext_u8(file, key, value)?,
                    "unknown_0x121" => header.unknown_0x121 = ext_bytes::<14>(file, key, value)?,
                    "start_time" => header.start_time = ext_u32(file, key, value)?,
                    "campaign_name" => *campaign_name = ext_string(file, key, value)?,
                    "next_map" => *next_map = ext_string(file, key, value)?,
                    other => return Err(one_error(format!("{file}: unknown ext.dtm field `{other}`"))),
                }
            }
        }
    }
    if let Some(hero_ext) = &m.hero.ext {
        if let Some(dtm) = hero_ext.get("dtm") {
            let dtm = dtm.as_table().ok_or_else(|| one_error(format!("{file}: hero ext.dtm is not a table")))?;
            for (key, value) in dtm {
                match key.as_str() {
                    "heroes" => {
                        let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: hero ext.dtm field `heroes` is not an array")))?;
                        if arr.len() != m.hero.classes.len() {
                            return Err(one_error(format!("{file}: hero ext.dtm `heroes` holds {} presets: {} offered classes", arr.len(), m.hero.classes.len())));
                        }
                        for (i, class) in m.hero.classes.iter().enumerate() {
                            let k = CLASSES.iter().position(|c| c == class).ok_or_else(|| one_error(format!("{file}: hero class `{class}` is unknown")))?;
                            header.heroes[k] = ext_hero_preset(file, &format!("heroes[{i}]"), &arr[i])?;
                        }
                    }
                    "unoffered" => {
                        let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: hero ext.dtm field `unoffered` is not an array")))?;
                        for (i, entry) in arr.iter().enumerate() {
                            let table = entry.as_table().ok_or_else(|| one_error(format!("{file}: hero ext.dtm field `unoffered[{i}]` is not a table")))?;
                            let slot = ext_int(file, &format!("unoffered[{i}].slot"), table.get("slot").ok_or_else(|| one_error(format!("{file}: hero ext.dtm field `unoffered[{i}]` is missing `slot`")))?, 0, 2)? as usize;
                            if m.hero.classes.iter().any(|c| CLASSES.iter().position(|x| x == c) == Some(slot)) {
                                return Err(one_error(format!("{file}: hero ext.dtm field `unoffered[{i}]`: slot {slot} is offered")));
                            }
                            let mut stripped = table.clone();
                            stripped.remove("slot");
                            header.heroes[slot] = ext_hero_preset(file, &format!("unoffered[{i}]"), &toml::Value::Table(stripped))?;
                        }
                    }
                    other => return Err(one_error(format!("{file}: unknown hero ext.dtm field `{other}`"))),
                }
            }
        }
    }
    Ok(())
}

/// A point's raw facts (`point.ext.dtm`): applied after the typed fields, by field name.
/// Every field except the raw ones is in the typed spec; unknown key = compile error.
fn apply_point_ext(file: &str, p: &mut Point, ext: &toml::Table, key: &str) -> Result<(), Report> {
    let Some(dtm) = ext.get("dtm") else {
        return Ok(());
    };
    let dtm = dtm.as_table().ok_or_else(|| one_error(format!("{file}: {key}: ext.dtm is not a table")))?;
    for (k, v) in dtm {
        match k.as_str() {
            "id" => p.id = ext_u8(file, key, v)?,
            "model" => p.model = ext_u8(file, key, v)?,
            "serial" => p.serial = ext_u16(file, key, v)?,
            "event_slots" => p.event_slots = ext_u16_array::<10>(file, key, v)?,
            "priorities" => p.priorities = ext_u16_array::<4>(file, key, v)?,
            "active_duration" => p.active_duration = ext_u16(file, key, v)?,
            "event_count" => p.event_count = ext_u8(file, key, v)?,
            "unknown_41" => p.unknown_41 = ext_bytes::<58>(file, key, v)?,
            other => return Err(one_error(format!("{file}: {key}: unknown ext.dtm field `{other}`"))),
        }
    }
    Ok(())
}


/// One signed i8 (`-128..=127`) of a raw ext.dtm field.
fn ext_i8(file: &str, key: &str, value: &toml::Value) -> Result<i8, Report> {
    Ok(ext_int(file, key, value, -128, 127)? as i8)
}

/// One signed i8 array (`[-3, 1, 0, 2]`) of a fixed size.
fn ext_i8_array<const N: usize>(file: &str, key: &str, value: &toml::Value) -> Result<[i8; N], Report> {
    let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an array of {N} integers")))?;
    if arr.len() != N {
        return Err(one_error(format!("{file}: ext.dtm field `{key}` holds {} values: {N} expected", arr.len())));
    }
    let mut out = [0i8; N];
    for (i, v) in arr.iter().enumerate() {
        out[i] = ext_int(file, key, v, -128, 127)? as i8;
    }
    Ok(out)
}

/// A building's raw facts (`building.ext.dtm`): applied after the typed fields, by field name.
/// Every field the typed spec cannot produce is raw; an unknown key is a compile error.
fn apply_building_ext(file: &str, b: &mut Building, ext: &toml::Table, key: &str) -> Result<(), Report> {
    let Some(dtm) = ext.get("dtm") else {
        return Ok(());
    };
    let dtm = dtm.as_table().ok_or_else(|| one_error(format!("{file}: {key}: ext.dtm is not a table")))?;
    for (k, v) in dtm {
        let label = format!("{key}.{k}");
        match k.as_str() {
            "picture_variant" => b.picture_variant = ext_u8(file, &label, v)?,
            "picture_type" => b.picture_type = ext_u8(file, &label, v)?,
            "unknown_7" => b.unknown_7 = ext_u8(file, &label, v)?,
            "event_slots" => b.event_slots = ext_u16_array::<64>(file, &label, v)?,
            "artifact_slots" => b.artifact_slots = ext_u16_array::<64>(file, &label, v)?,
            "unknown_286" => b.unknown_286 = ext_u16(file, &label, v)?,
            "event_count" => b.event_count = ext_u8(file, &label, v)?,
            "unknown_291" => b.unknown_291 = ext_u8(file, &label, v)?,
            "owner_army" => b.owner_army = ext_u16(file, &label, v)?,
            "linked_building" => b.linked_building = ext_u8(file, &label, v)?,
            "has_barracks" => b.has_barracks = ext_u8(file, &label, v)?,
            "random_artifacts_for_sale" => b.random_artifacts_for_sale = ext_u8(file, &label, v)?,
            "stale_artifacts" => b.stale_artifacts = ext_bytes::<6>(file, &label, v)?,
            "unknown_302" => b.unknown_302 = ext_bytes::<6>(file, &label, v)?,
            "spells_for_sale" => b.spells_for_sale = ext_u16_array::<6>(file, &label, v)?,
            "garrison_extra_defence" => b.garrison_extra_defence = ext_u8(file, &label, v)?,
            "price_min" => b.price_min = ext_u16(file, &label, v)?,
            "price_max" => b.price_max = ext_u16(file, &label, v)?,
            "relations" => b.relations = ext_i8_array::<4>(file, &label, v)?,
            "unknown_342" => b.unknown_342 = ext_bytes::<8>(file, &label, v)?,
            "mana_per_day" => b.mana_per_day = ext_u8(file, &label, v)?,
            "mana_max" => b.mana_max = ext_u8(file, &label, v)?,
            "unknown_352" => b.unknown_352 = ext_u8(file, &label, v)?,
            "start_for" => b.start_for = ext_bytes::<3>(file, &label, v)?,
            "recruit_all_types" => b.recruit_all_types = ext_u8(file, &label, v)?,
            "garrison_ai_only" => b.garrison_ai_only = ext_u8(file, &label, v)?,
            "owner_name" => b.owner_name = ext_string(file, &label, v)?,
            "garrison" => {
                b.garrison = ext_troop_slots(file, &label, v)?;
            }
            "barracks" => {
                b.barracks = ext_recruit_slots(file, &label, v)?;
            }
            other => return Err(one_error(format!("{file}: {key}: unknown ext.dtm field `{other}`"))),
        }
    }
    Ok(())
}

/// An army's raw facts (`army.ext.dtm`): applied after the typed fields, by field name.
/// Every field the typed spec cannot produce is raw; an unknown key is a compile error.
fn apply_army_ext(file: &str, a: &mut Army, ext: &toml::Table, key: &str) -> Result<(), Report> {
    let Some(dtm) = ext.get("dtm") else {
        return Ok(());
    };
    let dtm = dtm.as_table().ok_or_else(|| one_error(format!("{file}: {key}: ext.dtm is not a table")))?;
    for (k, v) in dtm {
        let label = format!("{key}.{k}");
        match k.as_str() {
            "id" => a.id = ext_u8(file, &label, v)?,
            "model" => a.model = ext_u8(file, &label, v)?,
            "faction" => a.faction = ext_u8(file, &label, v)?,
            "ship" => a.ship = ext_u8(file, &label, v)?,
            "tactical_cost_1" => a.tactical_cost_1 = ext_u16(file, &label, v)?,
            "speed_correction" => a.speed_correction = ext_i8(file, &label, v)?,
            "exp_like_player" => a.exp_like_player = ext_u8(file, &label, v)?,
            "hire_bonus_exp" => a.hire_bonus_exp = ext_u16(file, &label, v)?,
            "home_building" => a.home_building = ext_u16(file, &label, v)?,
            "artifacts" => a.artifacts = ext_u16_array::<3>(file, &label, v)?,
            "behaviour" => a.behaviour = ext_u8(file, &label, v)?,
            "patrols" => a.patrols = ext_u8(file, &label, v)?,
            "patrol_radius" => a.patrol_radius = ext_u8(file, &label, v)?,
            "no_money" => a.no_money = ext_u8(file, &label, v)?,
            "inactive" => a.inactive = ext_u8(file, &label, v)?,
            "relations" => a.relations = ext_i8_array::<4>(file, &label, v)?,
            "aggression" => a.aggression = ext_i8(file, &label, v)?,
            "respawn_days" => a.respawn_days = ext_u8(file, &label, v)?,
            "exp_correction" => a.exp_correction = ext_u8(file, &label, v)?,
            "tactical_cost_2" => a.tactical_cost_2 = ext_u16(file, &label, v)?,
            "ignored_by_ai" => a.ignored_by_ai = ext_u8(file, &label, v)?,
            "hunts_player_only" => a.hunts_player_only = ext_u8(file, &label, v)?,
            "no_random_targets" => a.no_random_targets = ext_u8(file, &label, v)?,
            "no_socialising" => a.no_socialising = ext_u8(file, &label, v)?,
            "unknown_80" => a.unknown_80 = ext_u8(file, &label, v)?,
            "no_building_interest" => a.no_building_interest = ext_u8(file, &label, v)?,
            "garrison_strength" => a.garrison_strength = ext_u8(file, &label, v)?,
            "respawn_all" => a.respawn_all = ext_u8(file, &label, v)?,
            "spell" => a.spell = ext_u16(file, &label, v)?,
            "target_model" => a.target_model = ext_u8(file, &label, v)?,
            "unknown_8" => a.unknown_8 = ext_u8(file, &label, v)?,
            "unknown_9" => a.unknown_9 = ext_bytes::<4>(file, &label, v)?,
            "unknown_15" => a.unknown_15 = ext_bytes::<2>(file, &label, v)?,
            "unknown_21" => a.unknown_21 = ext_bytes::<4>(file, &label, v)?,
            "unknown_46" => a.unknown_46 = ext_bytes::<4>(file, &label, v)?,
            "unknown_53" => a.unknown_53 = ext_bytes::<5>(file, &label, v)?,
            "unknown_73" => a.unknown_73 = ext_u8(file, &label, v)?,
            "unknown_86" => a.unknown_86 = ext_bytes::<3>(file, &label, v)?,
            "description" => a.description = ext_string(file, &label, v)?,
            "leader_unit" => a.leader_unit = ext_u16(file, &label, v)?,
            "named_character" => a.named_character = ext_u16(file, &label, v)?,
            "leader_level" => a.leader_level = ext_u8(file, &label, v)?,
            "leader_name" => a.leader_name = ext_string(file, &label, v)?,
            "troops" => {
                a.troops = ext_troop_slots(file, &label, v)?;
            }
            other => return Err(one_error(format!("{file}: {key}: unknown ext.dtm field `{other}`"))),
        }
    }
    Ok(())
}

/// A raw whole-list `named_characters` override (`ext.dtm`): every named character of the
/// scenario, in scenario order, each its unit code and its name as a text key. Applied after the
/// typed leaders are built and the raw header slots are in place (see `scenario_of`).
fn ext_named_characters(file: &str, key: &str, value: &toml::Value) -> Result<Vec<(u8, String)>, Report> {
    let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, slot) in arr.iter().enumerate() {
        let table = slot.as_table().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}[{i}]` is not a table")))?;
        let mut unit: Option<u8> = None;
        let mut name: Option<String> = None;
        for (k, v) in table {
            match k.as_str() {
                "unit" => unit = Some(ext_u8(file, &format!("{key}[{i}].unit"), v)?),
                "name" => name = Some(ext_string(file, &format!("{key}[{i}].name"), v)?),
                other => return Err(one_error(format!("{file}: ext.dtm field `{key}[{i}]` has an unknown field `{other}`"))),
            }
        }
        let unit = unit.ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}[{i}]` is missing `unit`")))?;
        let name = name.ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}[{i}]` is missing `name`")))?;
        out.push((unit, name));
    }
    Ok(out)
}

/// A raw `garrison` array: exactly 6 slots, each an inline table of the troop's fields.
fn ext_troop_slots(file: &str, key: &str, value: &toml::Value) -> Result<[Troop; TROOP_SLOTS], Report> {
    let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an array")))?;
    if arr.len() != TROOP_SLOTS {
        return Err(one_error(format!("{file}: ext.dtm field `{key}` holds {} slots: {TROOP_SLOTS} expected", arr.len())));
    }
    let mut out = [Troop::default(); TROOP_SLOTS];
    for (i, slot) in arr.iter().enumerate() {
        let slot = slot.as_table().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}[{i}]` is not a table")))?;
        for (k, v) in slot {
            match k.as_str() {
                "unit" => out[i].unit = ext_u16(file, &format!("{key}[{i}].unit"), v)?,
                "level" => out[i].level = ext_u8(file, &format!("{key}[{i}].level"), v)?,
                "count" => out[i].count = ext_u8(file, &format!("{key}[{i}].count"), v)?,
                other => return Err(one_error(format!("{file}: ext.dtm field `{key}[{i}]` has an unknown field `{other}`"))),
            }
        }
    }
    Ok(out)
}

/// A raw `barracks` array: exactly 6 slots, each an inline table of the recruit slot's fields.
fn ext_recruit_slots(file: &str, key: &str, value: &toml::Value) -> Result<[RecruitSlot; TROOP_SLOTS], Report> {
    let arr = value.as_array().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}` is not an array")))?;
    if arr.len() != TROOP_SLOTS {
        return Err(one_error(format!("{file}: ext.dtm field `{key}` holds {} slots: {TROOP_SLOTS} expected", arr.len())));
    }
    let mut out = [RecruitSlot::default(); TROOP_SLOTS];
    for (i, slot) in arr.iter().enumerate() {
        let slot = slot.as_table().ok_or_else(|| one_error(format!("{file}: ext.dtm field `{key}[{i}]` is not a table")))?;
        for (k, v) in slot {
            match k.as_str() {
                "unit" => out[i].unit = ext_u16(file, &format!("{key}[{i}].unit"), v)?,
                "start_count" => out[i].start_count = ext_u8(file, &format!("{key}[{i}].start_count"), v)?,
                "max_count" => out[i].max_count = ext_u8(file, &format!("{key}[{i}].max_count"), v)?,
                other => return Err(one_error(format!("{file}: ext.dtm field `{key}[{i}]` has an unknown field `{other}`"))),
            }
        }
    }
    Ok(out)
}

/// The scenario of one map of the package.
/// The scenario of a map, and the index in its objects of each `[[object]]` row (see [`ObjectOrder`]).
fn scenario_of(pkg: &Package, ids: &BTreeMap<&str, u32>, texts: &Texts, file: &str, map_id: &str, m: &MapFile) -> Result<(Scenario, Vec<usize>), Report> {
    let mut r = Report::default();
    let palette = match Palette::with_overrides(&m.terrain_palette) {
        Ok(p) => p,
        Err(e) => return Err(one_error(format!("{file}: {e}"))),
    };
    let png = pkg.files.get(&format!("maps/{map_id}/terrain.png")).ok_or_else(|| one_error(format!("maps/{map_id}/terrain.png is missing")))?;
    let terrain = terrain::decode(png, &palette).map_err(|ps| {
        let mut r = Report::default();
        for p in ps {
            r.error(&format!("maps/{map_id}/terrain.png"), None, p.message);
        }
        r
    })?;
    let (year, month, day) = parse_date(&m.start_date).map_err(|e| one_error(format!("{file}: {e}")))?;
    let start_time = GameDate { year, month, day, hour: 0, minute: 0 }.to_minutes();
    let text = |key: &str| texts.get(key).map_err(|e| one_error(format!("{file}: {e}")));
    // Every campaign hand-over byte is set: a package's campaign masks what carries (`[carry]` in
    // `campaign.toml`, `rules::campaign`), so the header takes all of it.
    let mut header = Header { width: terrain.width, height: terrain.height, start_time, relations: m.relations, carry_over: [1; 7], ..Header::default() };

    // The hero: each offered class gets the same start, gold, mana and troops.
    let troops = troop_slots(&m.hero.troops, ids).map_err(|e| one_error(format!("{file}: hero: {e}")))?;
    for class in &m.hero.classes {
        let k = CLASSES.iter().position(|c| c == class).ok_or_else(|| one_error(format!("{file}: hero class `{class}` is unknown")))?;
        header.heroes[k] = HeroPreset {
            gold: m.hero.gold,
            mana: m.hero.mana,
            x: m.hero.cell[0] as u16,
            y: m.hero.cell[1] as u16,
            troops,
            ..HeroPreset::default()
        };
    }

    let mut objects: Vec<MapObject> = Vec::new();
    for o in &m.object {
        objects.push(object_of(file, o.get_ref())?);
    }
    // A hand-written package's objects are sorted as the engine sorts them; an imported package
    // keeps the `[[object]]` file order (the importer writes them in scenario order).
    let sorted = pkg.manifest.as_ref().and_then(|m| m.imported_from.as_deref()).is_none();
    let (objects, rows) = order_objects(objects, sorted);

    let mut buildings: Vec<Building> = Vec::new();
    for (i, b) in m.building.iter().enumerate() {
        let b: &BuildingSpec = b.get_ref();
        let faction = faction_code(&b.faction).ok_or_else(|| one_error(format!("{file}: building `{}`: faction `{}`", b.id, b.faction)))?;
        let kind = building_code(&b.kind).ok_or_else(|| one_error(format!("{file}: building `{}`: type `{}`", b.id, b.kind)))?;
        let garrison = troop_slots(&b.garrison, ids).map_err(|e| one_error(format!("{file}: building `{}`: {e}", b.id)))?;
        let (width, height) = footprint_of(b);
        // The picture is a look: `picture` when set, else the picture of the kind.
        let [picture_type, picture_variant] = b.picture.unwrap_or([kind, 0]);
        let mut barracks = [RecruitSlot::default(); TROOP_SLOTS];
        for (slot, rec) in barracks.iter_mut().zip(&b.recruit) {
            let unit = unit_of(&rec.unit, ids).map_err(|e| one_error(format!("{file}: building `{}`: {e}", b.id)))?;
            *slot = RecruitSlot { unit: u16::from(unit as u8), start_count: rec.start, max_count: rec.max };
        }
        buildings.push(Building {
            x: b.cell[0] as u16,
            y: b.cell[1] as u16,
            kind,
            picture_type,
            picture_variant,
            size_x: width as u8,
            size_y: height as u8,
            faction,
            relations: header.relations[faction as usize - 1],
            gold_per_day: b.income,
            gold_max: gold_max_of(b),
            // A `player` building is the hero's from the start (owner army 0, the hero's); the others are neutral
            // until the story or the AI takes them.
            owner_army: if faction == 1 { 0 } else { 0xFF },
            garrison,
            barracks,
            has_barracks: u8::from(!b.recruit.is_empty()),
            name: text(&b.name)?,
            description: match &b.description {
                Some(d) => text(d)?,
                None => String::new(),
            },
            ..Building::default()
        });
        let mut building = buildings.pop().expect("building just pushed");
        if let Some(ext) = &b.ext {
            apply_building_ext(file, &mut building, ext, &format!("building[{i}]"))?;
        }
        buildings.push(building);
    }

    let mut armies: Vec<Army> = Vec::new();
    let mut named: Vec<NamedCharacter> = Vec::new();
    let mut typed_leader: Vec<bool> = Vec::new();
    for (i, a) in m.army.iter().enumerate() {
        let a: &ArmySpec = a.get_ref();
        let faction = faction_code(&a.faction).ok_or_else(|| one_error(format!("{file}: army `{}`: faction `{}`", a.id, a.faction)))?;
        let (_, model, behaviour) = *ARMY_MODELS.iter().find(|m| m.0 == a.model).ok_or_else(|| one_error(format!("{file}: army `{}`: model `{}`", a.id, a.model)))?;
        let ship = ship_code(a.ship.as_deref().unwrap_or("none")).ok_or_else(|| one_error(format!("{file}: army `{}`: ship", a.id)))?;
        let troops_of = troop_slots(&a.troops, ids).map_err(|e| one_error(format!("{file}: army `{}`: {e}", a.id)))?;
        let first = troops_of.iter().find(|t| !t.is_empty()).copied().unwrap_or_default();
        let (leader_unit, leader_level, leader_name, named_character) = match &a.leader {
            Some(l) => {
                let unit = unit_of(&l.unit, ids).map_err(|e| one_error(format!("{file}: army `{}`: leader: {e}", a.id)))?;
                let name = text(&l.name)?;
                named.push(NamedCharacter { unit: u16::from(unit as u8), name: name.clone() });
                (u16::from(unit as u8), l.level.saturating_sub(1), name, named.len() as u16)
            }
            None => (first.unit, first.level, String::new(), 0),
        };
        let mut army = Army {
            x: a.cell[0] as u16,
            y: a.cell[1] as u16,
            id: (i + 1) as u8,
            model,
            faction,
            relations: header.relations[faction as usize - 1],
            troops: troops_of,
            leader_unit,
            leader_level,
            leader_name,
            named_character,
            name: text(&a.name)?,
            gold_income: a.gold as u16,
            ship,
            behaviour,
            inactive: u8::from(a.model == "inactive"),
            garrison_strength: 50,
            exp_correction: 100,
            ..Army::default()
        };
        if let Some(ext) = &a.ext {
            apply_army_ext(file, &mut army, ext, &format!("army[{i}]"))?;
        }
        typed_leader.push(a.leader.is_some());
        armies.push(army);
    }

    let mut points: Vec<Point> = Vec::new();
    for (i, p) in m.point.iter().enumerate() {
        let p = p.get_ref();
        let mut point = Point {
            x: p.cell[0] as u16,
            y: p.cell[1] as u16,
            id: (i + 1) as u8,
            model: if p.active { 8 } else { 9 },
            radius: p.radius,
            active: u8::from(p.active),
            ..Point::default()
        };
        if let Some(ext) = &p.ext {
            apply_point_ext(file, &mut point, ext, &format!("point[{i}]"))?;
        }
        points.push(point);
    }

    // The victory: one event, scanned globally (its conditions), or local at a point (reach). An
    // imported map with `events.dtm.toml` carries its events raw: the victory event is kept in
    // the file like every other, so nothing is generated here.
    let victory = m.victory.get_ref();
    let raw_events = pkg.maps.get(map_id).and_then(|e| e.events.as_ref());
    let mut conditions = EventConditions::default();
    let mut kind = 1u8;
    if raw_events.is_none() {
        match victory {
        Victory::DefeatAll { .. } => {
            let enemies: Vec<u16> = armies.iter().filter(|a| a.faction == 4).map(|a| u16::from(a.id)).collect();
            conditions.beaten_check = 1;
            conditions.beaten_armies = [enemies.first().copied().unwrap_or(0), enemies.get(1).copied().unwrap_or(0)];
        }
        Victory::DefeatArmy { army, .. } => {
            let idx = m.army.iter().position(|s| s.get_ref().id == *army).ok_or_else(|| one_error(format!("{file}: victory: no army `{army}`")))?;
            conditions.beaten_check = 1;
            conditions.beaten_armies = [(idx + 1) as u16, 0];
        }
        Victory::Capture { building, .. } => {
            // Buildings keep the file's order: the id is the position + 1.
            let idx = m.building.iter().position(|b| b.get_ref().id == *building).ok_or_else(|| one_error(format!("{file}: victory: no building `{building}`")))?;
            conditions.buildings_check = 1;
            conditions.buildings = [(idx + 1) as u16, 0, 0];
            conditions.buildings_owner = [1, 0, 0];
        }
        Victory::Reach { cell, .. } => {
            kind = 2;
            points.push(Point {
                x: cell[0] as u16,
                y: cell[1] as u16,
                id: (points.len() + 1) as u8,
                model: 9,
                event_slots: std::array::from_fn(|k| u16::from(k == 0)),
                event_count: 1,
                ..Point::default()
            });
        }
        Victory::Dtm => {
            r.error(file, None, "victory: kind = \"dtm\" needs `events.dtm.toml` in the map folder");
            return Err(r);
        }
        }
    }
    let message = match victory.message() {
        Some(key) => text(key)?,
        None => String::new(),
    };
    let title = text(&m.title)?;
    let mut campaign_name = String::new();
    let mut next_map = String::new();
    apply_ext(file, m, &mut header, &mut campaign_name, &mut next_map)?;
    // A raw whole-list `named_characters` override (`ext.dtm`) replaces the leader-derived list:
    // every named character of the scenario, in scenario order, with its unit code and resolved
    // name. Typed leaders keep their `named_character` index by matching (unit, name); every
    // untyped army keeps it at 0. The header slots re-fill from the list below.
    if let Some(raw) = m
        .ext
        .as_ref()
        .and_then(|e| e.get("dtm"))
        .and_then(|d| d.as_table())
        .and_then(|d| d.get("named_characters"))
    {
        let raw = ext_named_characters(file, "named_characters", raw)?;
        let mut resolved = Vec::with_capacity(raw.len());
        for (unit, key) in &raw {
            resolved.push(NamedCharacter { unit: u16::from(*unit), name: text(key)? });
        }
        for (i, army) in armies.iter_mut().enumerate() {
            if !typed_leader[i] {
                continue;
            }
            let pos = resolved
                .iter()
                .position(|nc| nc.unit == army.leader_unit && nc.name == army.leader_name)
                .ok_or_else(|| one_error(format!("{file}: army[{i}] leader is not in the raw named_characters list")))?;
            army.named_character = (pos + 1) as u16;
        }
        named = resolved;
    }
    let events: Vec<Event> = match raw_events {
        Some(events_file) => {
            let mut out = Vec::with_capacity(events_file.event.len());
            for (i, spec) in events_file.event.iter().enumerate() {
                let ev_title = texts.get(&format!("event.{i}.title")).unwrap_or_default();
                let ev_question = texts.get(&format!("event.{i}.question")).unwrap_or_default();
                let ev_message = texts.get(&format!("event.{i}.message")).unwrap_or_default();
                out.push(spec.to_event(ev_title, ev_question, ev_message));
            }
            // The header's victory/defeat slots must point at an event the file carries.
            for (field, id) in [("victory_event", header.victory_event), ("defeat_event", header.defeat_event)] {
                if id > out.len() as u16 {
                    r.error(file, None, format!("[ext.dtm] {field} is {id}, but the events file holds {} event{}", out.len(), if out.len() == 1 { "" } else { "s" }));
                    return Err(r);
                }
            }
            out
        }
        None => vec![Event {
            kind,
            start_time: header.start_time,
            once: 1,
            conditions,
            results: EventResults { picture: 201, ..EventResults::default() },
            title: format!("{title}#VICTORY"),
            message,
            ..Event::default()
        }],
    };
    if raw_events.is_none() {
        header.victory_event = 1;
    }
    // The header keeps the named characters' units in its slots (`Scenario::parse_payload` reads
    // them back from there).
    for (slot, nc) in header.named_character_slots.iter_mut().zip(&named) {
        *slot = u8::try_from(nc.unit).unwrap_or(0);
    }
    if named.len() > NAMED_LIMIT {
        r.error(file, None, format!("{} named characters: a scenario holds {NAMED_LIMIT}", named.len()));
        return Err(r);
    }
    let scenario = Scenario {
        header,
        terrain: terrain.cells,
        objects,
        buildings,
        armies,
        points,
        events,
        title,
        description: match &m.description {
            Some(d) => text(d)?,
            None => String::new(),
        },
        campaign_name,
        next_map,
        named_characters: named,
        scenario_picture: None,
        long_events: vec![],
        wide: Default::default(),
    };
    Ok((scenario, rows))
}

/// One `[[object]]` row as the scenario holds it.
pub fn object_of(file: &str, o: &ObjectSpec) -> Result<MapObject, Report> {
    let (class, default_sprite) = match &o.kind {
        Some(kind) => {
            let (_, class, sprite) = *OBJECT_KINDS.iter().find(|k| k.0 == kind).ok_or_else(|| one_error(format!("{file}: object kind `{kind}`")))?;
            (class, Some(sprite))
        }
        None => {
            // A raw object: only the dt class travels, in `object.ext.dtm`.
            let ext = o.ext.as_ref().ok_or_else(|| one_error(format!("{file}: object at ({}, {}): a raw object needs `object.ext.dtm` (class)", o.cell[0], o.cell[1])))?;
            let table = ext.get("dtm").ok_or_else(|| one_error(format!("{file}: object at ({}, {}): `object.ext.dtm` is missing its `dtm` table", o.cell[0], o.cell[1])))?;
            let table = table.as_table().ok_or_else(|| one_error(format!("{file}: object at ({}, {}): `object.ext.dtm` is not a table", o.cell[0], o.cell[1])))?;
            if table.len() != 1 || !table.contains_key("class") {
                let other = table.keys().find(|k| *k != "class").map(|k| k.as_str()).unwrap_or("?");
                return Err(one_error(format!("{file}: object at ({}, {}): unknown or missing ext.dtm field `{other}`", o.cell[0], o.cell[1])));
            }
            let class = ext_int(file, "class", table.get("class").unwrap(), 0, 255)? as u8;
            (class, None)
        }
    };
    let sprite = o.sprite.or(default_sprite).ok_or_else(|| one_error(format!("{file}: object at ({}, {}): a raw object needs a sprite", o.cell[0], o.cell[1])))?;
    Ok(MapObject { x: o.cell[0] as u16, y: o.cell[1] as u16, sprite, class })
}

/// The objects in the scenario's order, and the index in that order of each object in file order:
/// a stable sort by cell (row, then column) when `sort`, else the file order.
pub fn order_objects(objects: Vec<MapObject>, sort: bool) -> (Vec<MapObject>, Vec<usize>) {
    let mut order: Vec<usize> = (0..objects.len()).collect();
    if sort {
        order.sort_by_key(|&i| (objects[i].y, objects[i].x));
    }
    let mut rows = vec![0; objects.len()];
    for (pos, &row) in order.iter().enumerate() {
        rows[row] = pos;
    }
    (order.into_iter().map(|i| objects[i]).collect(), rows)
}

/// The `[[object]]` tables of a fragment of a map file (the text an insert adds), as scenario
/// objects in file order. An error when the fragment holds anything but `[[object]]` tables.
pub fn objects_of_fragment(file: &str, fragment: &str) -> Result<Vec<MapObject>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fragment {
        #[serde(default)]
        object: Vec<ObjectSpec>,
    }
    let f: Fragment = toml::from_str(fragment).map_err(|e| e.to_string())?;
    f.object.iter().map(|o| object_of(file, o).map_err(|_| "an object the compile refuses".to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dt::dtm::{BuildingType, Event, HeroPreset, Scenario};

    #[test]
    fn ids_start_after_the_base_game() {
        assert_eq!(UNIT_BASE as usize + UNIT_LIMIT - 1, 254, "the last unit id is 254 (255 is `any unit`)");
        assert_eq!(ITEM_BASE as usize + ITEM_LIMIT - 1, 255, "item ids fit a byte");
    }

    use crate::dt::data::{ArtefactDef, UnitDef};
    use crate::pack::files::Files;
    use crate::pack::terrain::{encode_rgb, DEFAULT_PALETTE};
    use crate::rules::content::Content;

    /// The demo's units and items as the base game (no install needed).
    fn demo() -> (Vec<UnitDef>, Vec<ArtefactDef>) {
        let c = Content::builtin();
        (c.units.clone(), c.items.clone())
    }

    /// Any frame: a unit's picture is its root base's frame (`picture(1)` is 10).
    fn picture(id: u32) -> Option<usize> {
        Some(id as usize * 10)
    }

    const MANIFEST: &str = "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"title\"\nauthor = \"A\"\nlicense = \"MIT\"\n";

    /// The texts of the package: the map's, and a name for each unit id and the item.
    fn texts(unit_ids: &[&str]) -> String {
        let mut t = String::from("title = \"Map\"\ndescription = \"About\"\n[town]\nname = \"Town\"\n[army]\nname = \"Army\"\n[win]\nmessage = \"Won\"\n[leader]\nname = \"Leader\"\n[item.i]\nname = \"Item\"\n");
        for id in unit_ids {
            t.push_str(&format!("[unit.{id}]\nname = \"Unit {id}\"\n"));
        }
        t
    }

    /// A map with hero troops `troops` (inline table items), one enemy army `e`, the extra text
    /// `rest` (buildings, armies, victory) and a plain 50×50 grass picture.
    fn map_toml(troops: &str, rest: &str) -> String {
        // A map needs a victory: a reach at (20, 20) unless the test gives one.
        let victory = if rest.contains("[victory]") { "" } else { "[victory]\nkind = \"reach\"\ncell = [20, 20]\n" };
        format!(
            "title = \"title\"\ndescription = \"description\"\nstart_date = \"1300-04-01\"\nrelations = [[3,3,0,-3],[3,3,0,-3],[0,0,3,-3],[-3,-3,-3,3]]\n\n[hero]\ncell = [5, 5]\nclasses = [\"knight\", \"ranger\"]\ngold = 100\ntroops = [{troops}]\n\n{rest}{victory}"
        )
    }

    fn enemy_army() -> &'static str {
        "[[army]]\nid = \"e\"\nname = \"army.name\"\ncell = [30, 30]\nfaction = \"enemy\"\nmodel = \"bandits\"\ntroops = [{ unit = \"dt:bandit\", count = 2 }]\n\n"
    }

    /// A package with units `(id, base)`, the item `i`, and `map` (its `maps/m/map.toml`).
    fn package(units: &[(&str, &str)], map: &str) -> Package {
        let mut f = Files::default();
        f.insert("package.toml", MANIFEST);
        let ids: Vec<&str> = units.iter().map(|u| u.0).collect();
        f.insert("texts/en.toml", texts(&ids));
        let mut us = String::new();
        for (id, base) in units {
            us.push_str(&format!("[[unit]]\nid = \"{id}\"\nbase = \"{base}\"\nname = \"unit.{id}.name\"\n\n"));
        }
        f.insert("units/a.toml", us);
        f.insert("items/i.toml", "[[item]]\nid = \"i\"\nbase = \"dt:item/viking_sword\"\nname = \"item.i.name\"\ncost = 500\n");
        f.insert("maps/m/map.toml", map);
        f.insert("maps/m/terrain.png", encode_rgb(50, 50, |_, _| DEFAULT_PALETTE[6].1));
        Package::parse(f).0
    }

    fn compile_demo(pkg: &Package) -> Result<Compiled, Report> {
        let (units, items) = demo();
        let picture: &dyn Fn(u32) -> Option<usize> = &picture;
        compile_with(pkg, &Base { units: &units, items: &items, picture }, "en", "m")
    }

    #[test]
    fn units_and_items_get_ids_from_200_and_keep_their_base() {
        let pkg = package(&[("a", "dt:knight"), ("b", "a")], &map_toml("{ unit = \"a\", count = 2 }", ""));
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        assert_eq!(c.units.iter().map(|u| u.id).collect::<Vec<_>>(), vec![200, 201]);
        assert_eq!(c.units[1].name, "Unit b", "the name comes from the texts");
        assert_eq!(c.units[1].hits, c.units[0].hits, "b is based on a, which is based on the knight");
        assert_eq!(c.pictures, vec![(200, 10), (201, 10)], "both draw the knight's picture (frame of unit 1)");
        assert_eq!(c.items.len(), 1);
        assert_eq!(c.items[0].id, 200);
        assert!(c.units.iter().all(|u| picture_id(&u.extra, u.id) == 1), "both draw unit 1's portrait");
        assert!(picture_id(&c.items[0].extra, 200) < 200, "the item draws its base's icon");
        assert_eq!(picture_id(&BTreeMap::new(), 7), 7, "a unit of the game draws its own");
        assert_eq!(c.items[0].cost, 500, "the item's cost overrides its base");
        assert_eq!(c.scenario.header.heroes[0].troops[0].unit, 200, "a troop slot holds the package's id");
    }

    #[test]
    fn a_package_has_at_most_55_units() {
        let ids: Vec<String> = (0..56).map(|i| format!("u{i}")).collect();
        let units: Vec<(&str, &str)> = ids.iter().map(|id| (id.as_str(), "dt:knight")).collect();
        let pkg = package(&units[..55], &map_toml("{ unit = \"u0\", count = 2 }", ""));
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        assert_eq!(c.units.last().map(|u| u.id), Some(254), "the 55th unit is 254");
        let pkg = package(&units, &map_toml("{ unit = \"u0\", count = 2 }", ""));
        let report = compile_demo(&pkg).unwrap_err();
        assert!(report.to_text().contains("56 units: 55 at most"), "{}", report.to_text());
    }

    #[test]
    fn a_package_unit_in_the_wrong_kind_of_slot_is_an_error() {
        let pkg = package(&[("a", "dt:knight")], &map_toml("{ unit = \"dt:knight\", count = 2 }", ""));
        let report = compile_demo(&pkg).unwrap_err();
        assert!(report.to_text().contains("is a hero class"), "{}", report.to_text());
    }

    /// The victory event of a compiled map.
    fn victory_of(c: &Compiled) -> &Event {
        &c.scenario.events[0]
    }

    #[test]
    fn defeat_all_beats_the_enemy_armies() {
        let rest = format!("{}[victory]\nkind = \"defeat_all\"\nmessage = \"win.message\"\n", enemy_army());
        let c = compile_demo(&package(&[], &map_toml("", &rest))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let e = victory_of(&c);
        assert_eq!(c.scenario.header.victory_event, 1);
        assert_eq!((e.kind, e.conditions.beaten_check), (1, 1));
        assert_eq!(e.conditions.beaten_armies, [1, 0]);
        assert_eq!(e.message, "Won");
        assert!(e.title.ends_with("#VICTORY"), "the victory look: {}", e.title);
    }

    #[test]
    fn defeat_army_beats_one_army() {
        let rest = format!("{}[victory]\nkind = \"defeat_army\"\narmy = \"e\"\n", enemy_army());
        let c = compile_demo(&package(&[], &map_toml("", &rest))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        assert_eq!(victory_of(&c).conditions.beaten_armies, [1, 0]);
    }

    #[test]
    fn a_village_takes_the_original_footprint_and_a_size_overrides_it() {
        let village = |size: &str| format!("[[building]]\nid = \"v\"\ntype = \"village\"\nname = \"town.name\"\ncell = [18, 18]\n{size}faction = \"neighbour\"\n\n");
        let rest = |size: &str| format!("{}{}[victory]\nkind = \"defeat_all\"\n", village(size), enemy_army());
        let c = compile_demo(&package(&[], &map_toml("", &rest("")))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let b = &c.scenario.buildings[0];
        assert_eq!((b.x, b.y), (18, 18), "the stored cell is the bottom-right one");
        assert_eq!((b.size_x, b.size_y), (4, 4), "a village's default: the original maps' most common 4×4");
        let c = compile_demo(&package(&[], &map_toml("", &rest("size = [2, 3]\n")))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        assert_eq!((c.scenario.buildings[0].size_x, c.scenario.buildings[0].size_y), (2, 3), "a size overrides the default");
    }

    #[test]
    fn a_building_picture_is_a_look_and_the_kind_keeps_its_rules() {
        let village = |picture: &str| format!("[[building]]\nid = \"v\"\ntype = \"village\"\nname = \"town.name\"\ncell = [18, 18]\n{picture}faction = \"neighbour\"\n\n");
        let rest = |picture: &str| format!("{}{}[victory]\nkind = \"defeat_all\"\n", village(picture), enemy_army());
        let c = compile_demo(&package(&[], &map_toml("", &rest("picture = [3, 2]\n")))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let b = &c.scenario.buildings[0];
        assert_eq!((b.picture_type, b.picture_variant), (3, 2), "the picture the table gives");
        assert_eq!(b.kind, building_code("village").unwrap(), "the kind stays the village");
        assert_eq!((b.size_x, b.size_y), (4, 4), "the footprint stays the village's");
        let c = compile_demo(&package(&[], &map_toml("", &rest("")))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        assert_eq!((c.scenario.buildings[0].picture_type, c.scenario.buildings[0].picture_variant), (2, 0), "left out: the kind's picture, variant 0");
    }

    #[test]
    fn a_dark_mountains_object_is_class_6_with_its_default_sprite() {
        let rest = "[[object]]\nkind = \"dark_mountains\"\ncell = [12, 12]\n\n".to_string() + enemy_army() + "[victory]\nkind = \"defeat_all\"\n";
        let c = compile_demo(&package(&[], &map_toml("", &rest))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let o = c.scenario.objects.iter().find(|o| (o.x, o.y) == (12, 12)).expect("the object");
        assert_eq!((o.class, o.sprite), (6, 10), "class 6, the default sprite 10");
    }

    /// On the install: each cell of Brod's reedmere (a 4×4 village, bottom-right cell 9, 38) is
    /// the village, not only its anchor (skipped without `RAZDOR_DT_DIR`).
    #[test]
    fn a_non_anchor_cell_of_a_package_village_is_the_village() {
        let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
        let install = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/pepelnaya-marka");
        let mut pkg = Package::parse(crate::pack::Files::from_dir(&root).unwrap()).0;
        // The example's story uses actions cut in the Studio round (T005, fd0cb432); this test is about the map.
        pkg.triggers.clear();
        pkg.dialogs.clear();
        let c = compile(&pkg, &install, "en", "brod").unwrap_or_else(|r| panic!("{}", r.to_text()));
        let world = crate::rules::world::World::from_scenario(&c.scenario, &crate::rules::content::Content::from_dt(&install));
        let village = world.location_covering((9, 38)).expect("the anchor is a building");
        assert_eq!(world.locations[village].kind, crate::rules::world::LocationKind::Village);
        for cell in crate::rules::world::footprint_cells((9, 38), (4, 4)) {
            assert_eq!(world.location_covering(cell), Some(village), "the village covers {cell:?}");
        }
        assert_eq!(world.location_covering((5, 35)), None, "the cell beyond its footprint is no building");
    }

    #[test]
    fn capture_wants_the_building_to_be_the_players() {
        let building = "[[building]]\nid = \"t\"\ntype = \"town\"\nname = \"town.name\"\ncell = [18, 18]\nfaction = \"enemy\"\n\n";
        let rest = format!("{building}[victory]\nkind = \"capture\"\nbuilding = \"t\"\n");
        let c = compile_demo(&package(&[], &map_toml("", &rest))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let e = victory_of(&c);
        assert_eq!(e.conditions.buildings_check, 1);
        assert_eq!(e.conditions.buildings, [1, 0, 0], "the first building of the file");
        assert_eq!(e.conditions.buildings_owner, [1, 0, 0], "owned by the player");
        assert_eq!(c.scenario.buildings[0].garrison[0].count, 0);
        let rest = rest.replace("faction = \"enemy\"", "faction = \"player\"");
        let report = compile_demo(&package(&[], &map_toml("", &rest))).unwrap_err();
        assert!(report.to_text().contains("from the start"), "{}", report.to_text());
    }

    #[test]
    fn reach_is_an_event_point_with_a_local_event() {
        let rest = format!("{}[victory]\nkind = \"reach\"\ncell = [20, 21]\n", enemy_army());
        let c = compile_demo(&package(&[], &map_toml("", &rest))).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let e = victory_of(&c);
        assert_eq!(e.kind, 2, "local: only the point fires it, not every scan");
        assert_eq!(e.conditions.beaten_check, 0);
        let p = c.scenario.points.last().expect("the reach point");
        assert_eq!((p.x, p.y, p.event_count, p.event_slots[0]), (20, 21, 1, 1));
        assert_eq!(p.events().collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn the_compiled_scenario_survives_the_payload() {
        let leader = "[[army]]\nid = \"l\"\nname = \"army.name\"\ncell = [31, 31]\nfaction = \"enemy\"\nmodel = \"feudal\"\ntroops = [{ unit = \"a\", count = 1 }]\nleader = { unit = \"dt:swordsman\", level = 3, name = \"leader.name\" }\n\n";
        let rest = format!(
            "{leader}{}[[building]]\nid = \"t\"\ntype = \"town\"\nname = \"town.name\"\ncell = [18, 18]\nfaction = \"player\"\ngarrison = [{{ unit = \"a\", count = 2 }}]\nrecruit = [{{ unit = \"a\", start = 1, max = 3 }}]\n\n[[object]]\nkind = \"trees\"\ncell = [3, 4]\n\n[[point]]\ncell = [9, 9]\nradius = 3\nactive = true\n\n[victory]\nkind = \"defeat_all\"\n",
            enemy_army()
        );
        let pkg = package(&[("a", "dt:knight")], &map_toml("{ unit = \"a\", level = 2, count = 3 }", &rest));
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let s = c.scenario;
        let back = Scenario::parse_payload(&s.to_payload()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.header.heroes[0].troops[0].level, 1, "level 2 is stored 0-based");
        assert_eq!(back.header.heroes[1], HeroPreset::default(), "the archmage is not offered: no preset");
        assert_eq!(back.title, "Map");
        assert_eq!(back.named_characters.len(), 1, "the named leader survives the payload");
    }

    #[test]
    fn a_map_that_names_no_such_map_is_an_error() {
        let pkg = package(&[], &map_toml("", &format!("{}[victory]\nkind = \"defeat_all\"\n", enemy_army())));
        let (units, items) = demo();
        let picture: &dyn Fn(u32) -> Option<usize> = &picture;
        let report = compile_with(&pkg, &Base { units: &units, items: &items, picture }, "en", "nope").unwrap_err();
        assert!(report.to_text().contains("no map `nope`"), "{}", report.to_text());
    }

    #[test]
    fn faction_and_building_names() {
        assert_eq!(faction_code("player"), Some(1));
        assert_eq!(faction_code("enemy"), Some(4));
        assert_eq!(faction_code("neutral"), None);
        assert_eq!(building_code("town"), Some(1));
        assert_eq!(building_code("wooden_bridge"), Some(14));
        assert_eq!(BuildingType::from_code(14), Some(BuildingType::WoodenBridge));
    }
}
