//! `import-dtm`: a `.DTm` scenario → a package folder (the slice the field table gives).
//!
//! Pure core: no file I/O. The caller hands in a parsed scenario and gets back the package's
//! files (a `Files`) and the gaps (`Gap`s); the binary writes them. Determinism: ids come from
//! the file order, keys keep a fixed order, no floats, no timestamps.
//!
//! What this slice converts: the terrain picture, the start date, the relations, the hero
//! (typed fields from the first offered preset, the rest raw in `ext.dtm`), the title and
//! description (text keys), and the victory (`reach` at the hero's cell, not converted yet).
//! Everything else is raw (`ext.dtm`) or dropped (`gaps.md`).

use crate::dt::dtm::{GameDate, Scenario, Surface};
use crate::pack::aliases::{names as unit_names, resolve as unit_resolve};
use crate::pack::refs::DtKind;
use crate::pack::terrain::{self};
use crate::pack::Files;
use crate::pack::write;

/// The class order of the header's hero presets (`compile::CLASSES`).
const CLASSES: [&str; 3] = ["knight", "archmage", "ranger"];

/// A gap: one thing the importer could not carry, with where it is and what it is missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub kind: &'static str,
    pub path: String,
    pub note: String,
}

/// The result of an import: the package's files and the gaps.
#[derive(Clone, Debug)]
pub struct Imported {
    pub files: Files,
    pub gaps: Vec<Gap>,
}

/// A fact: `x → y` where the importer could not know the original's value.
fn gap(kind: &'static str, path: impl Into<String>, note: impl Into<String>) -> Gap {
    Gap { kind, path: path.into(), note: note.into() }
}

/// Imports `s` as one map of a package named `map_id` (the `.DTm` file's stem, or the given
/// `--id`). Pure: returns the files and the gaps, or an error naming the problem.
pub fn import(s: &Scenario, map_id: &str, source_name: &str) -> Result<Imported, String> {
    let mut gaps: Vec<Gap> = Vec::new();

    // Size: only the sizes the engine loads.
    let (w, h) = (s.header.width, s.header.height);
    if !terrain::MAP_SIZES.contains(&w) || !terrain::MAP_SIZES.contains(&h) {
        return Err(format!("the map is {w}×{h} cells: a map is 50, 100 or 200 cells on each side"));
    }
    if s.terrain.len() != (w * h) as usize {
        return Err(format!("terrain holds {} codes: the {w}×{h} map holds {}", s.terrain.len(), w * h));
    }

    // Terrain codes: every one must name a surface (the palette).
    for (i, &code) in s.terrain.iter().enumerate() {
        if Surface::from_code(code).is_none() {
            return Err(format!("terrain cell ({}, {}) has code {code}: the engine has no surface with that code", i % w as usize, i / w as usize));
        }
    }

    // The start time: the clock's date as `start_date`; a non-midnight start keeps the raw
    // `start_time` (u32 minutes) in `ext.dtm` so no data is lost.
    let start = GameDate::from_minutes(s.header.start_time);
    let start_date = format!("{:04}-{:02}-{:02}", start.year, start.month, start.day);
    let start_time = if start.hour != 0 || start.minute != 0 {
        gaps.push(gap("raw", "header.start_time", "kept raw, not editable yet"));
        Some(s.header.start_time)
    } else {
        None
    };

    // The hero: the offered classes, and the first offered preset for the typed fields.
    let offered: Vec<usize> = s.header.offered_classes().iter().enumerate().filter_map(|(i, &o)| o.then_some(i)).collect();
    let Some(&first) = offered.first() else {
        return Err("the scenario offers no hero class: the new-game window has nothing to offer".into());
    };
    let preset = &s.header.heroes[first];
    let mut classes: Vec<&str> = Vec::new();
    for &i in &offered {
        classes.push(CLASSES[i]);
    }
    let mut troops: Vec<(u8, u8, u8)> = Vec::new();
    for t in preset.troops.iter().filter(|t| !t.is_empty()) {
        if unit_alias(t.unit).is_none() {
            return Err(format!("hero troop unit {0} has no alias in the dt: table: a unit id is not in it", t.unit));
        }
        troops.push((t.unit, t.level, t.count));
    }


    // The victory is not converted yet (step 8): reach at the hero's cell.
    let hero_cell = [preset.x as u32, preset.y as u32];
    gaps.push(gap("victory", "victory", "the victory is not converted yet (step 8): a reach at the hero's cell, not the original's"));

    // The texts.
    let title = s.title.clone();
    let description = s.description.clone();

    // The files.
    let mut files = Files::default();
    files.insert("package.toml", manifest(map_id, source_name));
    files.insert("texts/ru.toml", texts(map_id, &title, &description));
    files.insert(&format!("maps/{map_id}/map.toml"), map_toml(s, map_id, hero_cell, &classes, &troops, preset, (&start_date, start_time)));
    let png = terrain::encode(&terrain::Terrain { width: w, height: h, cells: s.terrain.clone() }, &terrain::Palette::default());
    files.insert(&format!("maps/{map_id}/terrain.png"), png);

    // The raw header fields, per class of gap.
    let raw_fields: Vec<(&str, &'static str)> = vec![
        ("generator_seed", "header.generator_seed"),
        ("unknown_0x34", "header.unknown_0x34"),
        ("victory_event", "header.victory_event"),
        ("defeat_event", "header.defeat_event"),
        ("unknown_0xd4", "header.unknown_0xd4"),
        ("unknown_0xda", "header.unknown_0xda"),
        ("named_character_slots", "header.named_character_slots"),
        ("scenario_kind", "header.scenario_kind"),
        ("carry_over", "header.carry_over"),
        ("unknown_0x117", "header.unknown_0x117"),
        ("scenario_picture_index", "header.scenario_picture_index"),
        ("unknown_0x121", "header.unknown_0x121"),
        ("campaign_name", "campaign_name"),
        ("next_map", "next_map"),
    ];
    for (_key, path) in &raw_fields {
        gaps.push(gap("raw", *path, "kept raw, not editable yet"));
    }

    // The hero preset raw fields, per offered class.
    for (i, &class) in offered.iter().enumerate() {
        gaps.push(gap("raw", format!("heroes[{class}]"), format!("the preset of `{}` is kept raw, not editable yet", CLASSES[class])));
        let _ = i;
    }

    // The dropped sections.
    if !s.objects.is_empty() {
        gaps.push(gap("dropped", "objects", format!("{} objects are not converted yet (slice 2)", s.objects.len())));
    }
    if !s.buildings.is_empty() {
        gaps.push(gap("dropped", "buildings", format!("{} buildings are not converted yet (slice 2)", s.buildings.len())));
    }
    if !s.armies.is_empty() {
        gaps.push(gap("dropped", "armies", format!("{} armies are not converted yet (slice 2)", s.armies.len())));
    }
    if !s.points.is_empty() {
        gaps.push(gap("dropped", "points", format!("{} points are not converted yet (slice 2)", s.points.len())));
    }
    if s.scenario_picture.is_some() {
        gaps.push(gap("dropped", "scenario_picture", "the scenario picture is not converted yet (the package carries pictures only after the asset overlay, D5)"));
    }

    // The events: one gap each, with the index, kind and archetype (never the texts).
    for (i, e) in s.events.iter().enumerate() {
        gaps.push(gap("event", format!("events[{i}]"), format!("kind {}, archetype {}: not converted yet (slice 2)", e.kind, e.archetype)));
    }

    // The license: the map author's rights are not known to the importer.
    gaps.push(gap("license", "package.toml", "the map author's rights are not known: the package is MIT-licensed by the importer; check the map's licence"));

    files.insert("gaps.md", gaps_markdown(&gaps));

    Ok(Imported { files, gaps })
}

/// The dt: alias of `unit` (the unit's Latin name), or `None` when the table has no entry.
fn unit_alias(unit: u8) -> Option<&'static str> {
    unit_names(DtKind::Unit).find(|name| unit_resolve(DtKind::Unit, name) == Some(unit as u32))
}

/// `package.toml`: fixed key order, `<map_id>.title` as the manifest's title.
fn manifest(map_id: &str, source_name: &str) -> String {
    let mut t = String::new();
    t.push_str(&write::line("id", &write::string(map_id)));
    t.push('\n');
    t.push_str(&write::line("version", &write::string("0.1.0")));
    t.push('\n');
    t.push_str(&write::line("format", "1"));
    t.push('\n');
    t.push_str(&write::line("title", &write::string(&format!("{map_id}.title"))));
    t.push('\n');
    t.push_str(&write::line("author", &write::string(&format!("Imported from {source_name}"))));
    t.push('\n');
    t.push_str(&write::line("license", &write::string("MIT")));
    t.push('\n');
    t
}

/// `texts/ru.toml`: the map's title and description, as dotted keys under one table.
fn texts(map_id: &str, title: &str, description: &str) -> String {
    let mut t = String::new();
    t.push_str(&write::nested_table_header(map_id));
    t.push('\n');
    t.push_str(&write::line("title", &write::string(title)));
    t.push('\n');
    t.push_str(&write::line("description", &write::string(description)));
    t.push('\n');
    t
}

/// `maps/<id>/map.toml`: fixed key order, the hero's typed fields and the raw ext.
fn map_toml(s: &Scenario, map_id: &str, hero_cell: [u32; 2], classes: &[&str], troops: &[(u8, u8, u8)], hero_preset: &crate::dt::dtm::HeroPreset, start: (&str, Option<u32>)) -> String {
    let (start_date, start_time) = start;
    let mut t = String::new();
    t.push_str(&write::line("title", &write::string(&format!("{map_id}.title"))));
    t.push('\n');
    t.push_str(&write::line("description", &write::string(&format!("{map_id}.description"))));
    t.push('\n');
    t.push_str(&write::line("start_date", &write::string(start_date)));
    t.push('\n');
    t.push_str(&write::line("relations", &relations(&s.header.relations)));
    t.push('\n');

    // The raw fields at the top (ext.dtm): the header's raw fields, the scenario's strings, the
    // facts the game keeps but the format does not hold yet.
    t.push('\n');
    t.push_str(&write::nested_table_header("ext.dtm"));
    t.push('\n');
    if let Some(st) = start_time {
        t.push_str(&write::line("start_time", &write::int(st as i64)));
        t.push('\n');
    }
    t.push_str(&write::line("generator_seed", &write::int(s.header.generator_seed as i64)));
    t.push('\n');
    t.push_str(&write::line("unknown_0x34", &write::int(s.header.unknown_0x34 as i64)));
    t.push('\n');
    t.push_str(&write::line("victory_event", &write::int(s.header.victory_event as i64)));
    t.push('\n');
    t.push_str(&write::line("defeat_event", &write::int(s.header.defeat_event as i64)));
    t.push('\n');
    t.push_str(&write::line("unknown_0xd4", &write::int_array(&arr4(s.header.unknown_0xd4))));
    t.push('\n');
    t.push_str(&write::line("unknown_0xda", &write::int_array(&arr4(s.header.unknown_0xda))));
    t.push('\n');
    t.push_str(&write::line("named_character_slots", &write::int_array(&slots32(&s.header.named_character_slots))));
    t.push('\n');
    t.push_str(&write::line("scenario_kind", &write::int(s.header.scenario_kind as i64)));
    t.push('\n');
    t.push_str(&write::line("carry_over", &write::int_array(&carry_over(&s.header.carry_over))));
    t.push('\n');
    t.push_str(&write::line("unknown_0x117", &write::int_array(&arr5(s.header.unknown_0x117))));
    t.push('\n');
    t.push_str(&write::line("scenario_picture_index", &write::int(s.header.scenario_picture_index as i64)));
    t.push('\n');
    t.push_str(&write::line("unknown_0x121", &write::int_array(&arr14(s.header.unknown_0x121))));
    t.push('\n');
    t.push_str(&write::line("campaign_name", &write::string(&s.campaign_name)));
    t.push('\n');
    t.push_str(&write::line("next_map", &write::string(&s.next_map)));
    t.push('\n');

    // The hero (typed) and the raw preset (`hero.ext.dtm`), one per offered class.
    t.push('\n');
    t.push_str(&write::table_header("hero"));
    t.push('\n');
    t.push_str(&write::line("cell", &format!("[{}, {}]", hero_cell[0], hero_cell[1])));
    t.push('\n');
    let classes_text = classes.iter().map(|c| write::string(c)).collect::<Vec<_>>().join(", ");
    t.push_str(&write::line("classes", &format!("[{classes_text}]")));
    t.push('\n');
    t.push_str(&write::line("gold", &write::int(hero_preset.gold as i64)));
    t.push('\n');
    t.push_str(&write::line("mana", &write::int(hero_preset.mana as i64)));
    t.push('\n');
    let troop_text = troops.iter().filter_map(|&(unit, level, count)| unit_alias(unit).map(|a| format!("{{ unit = {}, level = {}, count = {} }}", write::string(&format!("dt:{a}")), (level as i64) + 1, count))).collect::<Vec<_>>().join(", ");
    t.push_str(&write::line("troops", &format!("[{troop_text}]")));
    t.push('\n');

    t.push('\n');
    t.push_str(&write::nested_table_header("hero.ext.dtm"));
    t.push('\n');
    let heroes = offered_presets(s, classes);
    let heroes_text = heroes.iter().map(|p| preset_value(p)).collect::<Vec<_>>().join(", ");
    t.push_str(&write::line("heroes", &format!("[{heroes_text}]")));
    t.push('\n');

    // The victory: a reach at the hero's cell, not converted yet.
    t.push('\n');
    t.push_str(&write::table_header("victory"));
    t.push('\n');
    t.push_str(&write::line("kind", &write::string("reach")));
    t.push('\n');
    t.push_str(&write::line("cell", &format!("[{}, {}]", hero_cell[0], hero_cell[1])));
    t.push('\n');

    t
}

/// The presets of the offered classes, in `classes` order.
fn offered_presets<'a>(s: &'a Scenario, classes: &[&str]) -> Vec<&'a crate::dt::dtm::HeroPreset> {
    classes
        .iter()
        .filter_map(|c| s.header.offered_classes().iter().enumerate().find(|(i, &o)| o && CLASSES[*i] == *c).map(|(i, _)| &s.header.heroes[i]))
        .collect()
}

/// An integer array (`[1, 2, 3]`) of a `[u8; 4]`.
fn arr4(a: [u8; 4]) -> Vec<i64> {
    a.iter().map(|&b| b as i64).collect()
}

fn arr5(a: [u8; 5]) -> Vec<i64> {
    a.iter().map(|&b| b as i64).collect()
}

fn arr14(a: [u8; 14]) -> Vec<i64> {
    a.iter().map(|&b| b as i64).collect()
}

fn slots32(a: &[u8; 32]) -> Vec<i64> {
    a.iter().map(|&b| b as i64).collect()
}

fn carry_over(a: &[u8; 7]) -> Vec<i64> {
    a.iter().map(|&b| b as i64).collect()
}

/// The relations matrix as `[[rows…] …]`, one row per line's worth of cells.
fn relations(m: &[[i8; 4]; 4]) -> String {
    let rows = m.iter().map(|row| format!("[{}]", row.iter().map(i8::to_string).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(", ");
    format!("[{rows}]")
}

/// One preset as an inline table: every field, the integers the engine holds.
fn preset_value(p: &crate::dt::dtm::HeroPreset) -> String {
    let troops = p.troops.iter().map(|t| format!("{{ unit = {}, level = {}, count = {} }}", t.unit, t.level, t.count)).collect::<Vec<_>>().join(", ");
    let artifacts = p.artifacts.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
    let spells = p.spells.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
    format!(
        "{{ unknown_0 = {}, unknown_4 = {}, gold = {}, mana = {}, start_building = {}, unknown_17 = [{}], troops = [{}], x = {}, y = {}, artifacts = [{}], spells = [{}] }}",
        p.unknown_0, p.unknown_4, p.gold, p.mana, p.start_building, p.unknown_17.iter().map(u8::to_string).collect::<Vec<_>>().join(", "), troops, p.x, p.y, artifacts, spells
    )
}

/// The gaps as `gaps.md`: grouped by kind, in the order the gaps were found.
pub fn gaps_markdown(gaps: &[Gap]) -> String {
    let mut out = String::from("# Gaps, in this slice\n\n");
    if gaps.is_empty() {
        out.push_str("Nothing was left out.\n");
        return out;
    }
    let mut kinds: Vec<&'static str> = Vec::new();
    for g in gaps {
        if !kinds.contains(&g.kind) {
            kinds.push(g.kind);
        }
    }
    for kind in kinds {
        let entries: Vec<&Gap> = gaps.iter().filter(|g| g.kind == kind).collect();
        out.push_str(&format!("## {kind} ({})\n\n", entries.len()));
        for g in entries {
            out.push_str(&format!("- `{}`: {}\n", g.path, g.note));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dt::dtm::{Header, HeroPreset, Scenario};
    use crate::pack::compile::Base;
    use crate::pack::load::Package;
    use crate::rules::content::Content;
    use crate::pack::check;
    use crate::dt::dtm_dump::diff;

    /// A 50×50 scenario: varied terrain, three offered presets, every raw header field non-zero.
    fn demo_scenario() -> Scenario {
        let mut terrain = vec![0u8; 50 * 50];
        for y in 0..50 {
            for x in 0..50 {
                terrain[y * 50 + x] = match (x / 10, y / 10) {
                    (0, 0) => 6,        // grass_plain: the hero's start
                    (1, 0) => 5,        // grass_lowland
                    (2, 0) => 4,        // road
                    (3, 0) => 8,        // marsh
                    (0, 1) => 10,       // sand_dunes
                    (1, 1) => 3,        // lava_fields
                    (2, 1) => 2,        // deep_sea
                    (3, 1) => 14,       // snowy_ground
                    (0, 2) => 9,        // impassable_swamp
                    (1, 2) => 12,       // stony_soil
                    (2, 2) => 0,        // shallows_fords
                    (3, 2) => 11,       // clay_soil
                    (0, 3) => 13,       // scorched_land
                    (1, 3) => 7,        // dry_plain
                    (2, 3) => 1,        // coastal_water
                    (3, 3) => 15,       // impassable_snowdrifts
                    (0, 4) => 0,
                    (1, 4) => 8,
                    (2, 4) => 5,
                    (3, 4) => 4,
                    _ => 6,
                };
            }
        }
        let mut preset_knight = HeroPreset { gold: 150, mana: 3, start_building: 1, unknown_17: [1, 2], x: 5, y: 5, artifacts: [4, 5, 6], spells: [1, 2, 0, 0, 0, 0], ..Default::default() };
        preset_knight.troops[0] = crate::dt::dtm::Troop { unit: 12, level: 2, count: 3 };
        preset_knight.troops[1] = crate::dt::dtm::Troop { unit: 11, level: 1, count: 2 };
        let mut preset_ranger = HeroPreset { gold: 120, mana: 2, start_building: 2, unknown_17: [3, 4], x: 6, y: 5, artifacts: [7, 0, 0], spells: [0, 0, 0, 0, 0, 0], ..Default::default() };
        preset_ranger.troops[0] = crate::dt::dtm::Troop { unit: 22, level: 0, count: 1 };
        let mut preset_archmage = HeroPreset { gold: 100, mana: 5, start_building: 3, unknown_17: [5, 6], x: 5, y: 6, artifacts: [8, 0, 0], spells: [9, 0, 0, 0, 0, 0], ..Default::default() };
        preset_archmage.troops[0] = crate::dt::dtm::Troop { unit: 3, level: 3, count: 1 };
        preset_archmage.troops[1] = crate::dt::dtm::Troop { unit: 4, level: 1, count: 2 };
        // hero presets in header order: knight, archmage, ranger
        let heroes = [preset_knight, preset_archmage, preset_ranger];

        let mut named_character_slots = [0u8; 32];
        for (i, slot) in named_character_slots.iter_mut().enumerate().take(5) {
            *slot = (i + 1) as u8;
        }
        let mut unknown_0x121 = [0u8; 14];
        for (i, b) in unknown_0x121.iter_mut().enumerate() {
            *b = (i + 1) as u8;
        }
        let header = Header {
            width: 50,
            height: 50,
            generator_seed: 42,
            unknown_0x34: 7,
            start_time: GameDate { year: 1300, month: 4, day: 1, hour: 9, minute: 30 }.to_minutes(),
            heroes,
            victory_event: 1,
            unknown_0xd4: [1, 2, 3, 4],
            defeat_event: 2,
            unknown_0xda: [5, 6, 7, 8],
            relations: [[3, 1, 0, -3], [1, 2, 1, -2], [0, 1, 2, -1], [-3, -2, -1, 3]],
            named_character_slots,
            scenario_kind: 1,
            carry_over: [1, 0, 1, 1, 0, 1, 1],
            unknown_0x117: [9, 8, 7, 6, 5],
            scenario_picture_index: 3,
            unknown_0x121,
        };
        let mut scenario = Scenario {
            header,
            terrain,
            objects: Vec::new(),
            buildings: Vec::new(),
            armies: Vec::new(),
            points: Vec::new(),
            events: vec![crate::dt::dtm::Event { kind: 1, archetype: 1, ..Default::default() }],
            title: "The demo map".into(),
            description: "A demo scenario.".into(),
            campaign_name: "Demo campaign".into(),
            next_map: "next.DTm".into(),
            named_characters: Vec::new(),
            scenario_picture: Some(vec![0xde, 0xad, 0xbe, 0xef]),
        };
        scenario.events[0].start_time = scenario.header.start_time;
        scenario
    }

    /// The package of a test scenario, and the imported files.
    fn import_demo() -> (Scenario, Package, crate::pack::import_dtm::Imported) {
        let scenario = demo_scenario();
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let pkg = Package::parse(imported.files.clone()).0;
        (scenario, pkg, imported)
    }

    fn picture(id: u32) -> Option<usize> {
        Some(id as usize * 10)
    }

    fn compile_demo(pkg: &Package) -> Result<crate::pack::compile::Compiled, crate::pack::diag::Report> {
        let (units, items) = {
            let c = Content::builtin();
            (c.units.clone(), c.items.clone())
        };
        let picture: &dyn Fn(u32) -> Option<usize> = &picture;
        crate::pack::compile::compile_with(pkg, &Base { units: &units, items: &items, picture }, "en", "demo")
    }

    #[test]
    fn a_scenario_imports_and_compiles_back_to_the_same_one() {
        let (scenario, pkg, _imported) = import_demo();
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let skip = ["objects", "buildings", "armies", "points", "events", "named_characters", "scenario_picture", "header.victory_event", "header.defeat_event"];
        let diff = diff(&scenario, &c.scenario, &skip);
        assert!(diff.is_empty(), "the round trip differs: {diff:?}");
    }

    #[test]
    fn the_import_is_deterministic() {
        let scenario = demo_scenario();
        let a = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let b = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let paths_a: Vec<_> = a.files.paths().collect();
        let paths_b: Vec<_> = b.files.paths().collect();
        assert_eq!(paths_a, paths_b);
        for p in paths_a {
            assert_eq!(a.files.get(p), b.files.get(p), "file {p} differs");
        }
        assert_eq!(a.gaps, b.gaps);
    }

    #[test]
    fn a_map_with_the_wrong_size_is_refused() {
        let mut s = demo_scenario();
        s.header.width = 60;
        s.header.height = 60;
        s.terrain = vec![6; 60 * 60];
        let err = super::import(&s, "demo", "demo.DTm").unwrap_err();
        assert!(err.contains("60×60") && err.contains("50, 100 or 200"), "{err}");
    }

    #[test]
    fn a_terrain_code_without_a_surface_is_refused() {
        let mut s = demo_scenario();
        s.terrain[10] = 42;
        let err = super::import(&s, "demo", "demo.DTm").unwrap_err();
        assert!(err.contains("code 42") && err.contains("no surface"), "{err}");
    }

    #[test]
    fn a_midnight_start_writes_no_start_time_key() {
        let mut scenario = demo_scenario();
        scenario.header.start_time = GameDate { year: 1300, month: 4, day: 1, hour: 0, minute: 0 }.to_minutes();
        scenario.events[0].start_time = scenario.header.start_time;
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert!(!map.contains("start_time"), "{map}");
        assert!(!imported.gaps.iter().any(|g| g.path == "header.start_time"));
    }

    #[test]
    fn gaps_markdown_groups_by_kind_with_counts() {
        let scenario = demo_scenario();
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let md = imported.files.text("gaps.md").expect("gaps.md");
        assert!(md.contains("# Gaps"));
        let raw_count = imported.gaps.iter().filter(|g| g.kind == "raw").count();
        let dropped_count = imported.gaps.iter().filter(|g| g.kind == "dropped").count();
        let event_count = imported.gaps.iter().filter(|g| g.kind == "event").count();
        assert!(md.contains(&format!("## raw ({raw_count})")));
        assert!(md.contains(&format!("## dropped ({dropped_count})")));
        assert!(md.contains(&format!("## event ({event_count})")));
        assert!(md.contains("## victory (1)"));
        assert!(md.contains("## license (1)"));
    }
}
