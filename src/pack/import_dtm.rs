//! `import-dtm`: a `.DTm` scenario → a package folder (the slice the field table gives).
//!
//! Pure core: no file I/O. The caller hands in a parsed scenario and gets back the package's
//! files (a `Files`) and the gaps (`Gap`s); the binary writes them. Determinism: ids come from
//! the file order, keys keep a fixed order, no floats, no timestamps.
//!
//! What this slice converts: the terrain picture, the start date, the relations, the hero
//! (typed fields from the first offered preset, the rest raw in `ext.dtm`), the title and
//! description (text keys), the objects (typed `kind` and `cell`, `sprite` only when it
//! differs from the kind's default; an unknown class is dropped), the points (typed `cell`,
//! `radius` and `active`, the rest raw in `point.ext.dtm`), and the victory (`reach` at the
//! hero's cell, not converted yet). Everything else is raw (`ext.dtm`) or dropped (`gaps.md`).

use crate::dt::dtm::{GameDate, Scenario, Surface};
use crate::pack::aliases::{names as unit_names, resolve as unit_resolve};
use crate::pack::compile::{BUILDING_NAMES, DEFAULT_FOOTPRINTS, OBJECT_KINDS};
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

    // The buildings: typed fields and the raw facts in `building.ext.dtm`.
    let (buildings_toml, buildings_texts, mut building_gaps) = buildings(s)?;

    // The files.
    let mut files = Files::default();
    files.insert("package.toml", manifest(map_id, source_name));
    files.insert("texts/ru.toml", texts(map_id, &title, &description, &buildings_texts));
    files.insert(&format!("maps/{map_id}/map.toml"), map_toml(s, map_id, hero_cell, &classes, &troops, preset, (&start_date, start_time), &buildings_toml));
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
    for (i, o) in s.objects.iter().enumerate() {
        if object_kind(o.class).is_none() {
            gaps.push(gap("dropped", format!("objects[{i}]"), format!("cell ({}, {}), class {}: no object kind carries it", o.x, o.y, o.class)));
        }
    }
    gaps.append(&mut building_gaps);
    if !s.armies.is_empty() {
        gaps.push(gap("dropped", "armies", format!("{} armies are not converted yet (slice 2)", s.armies.len())));
    }

    // One raw gap per point, listing the fields kept raw.
    for (i, _p) in s.points.iter().enumerate() {
        gaps.push(gap("raw", format!("points[{i}]"), "kept raw, not editable yet: id, model, serial, event_slots, priorities, active_duration, event_count, unknown_41"));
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

/// The object kind of a `class`: the kind's name, its class and default sprite, or `None`.
fn object_kind(class: u8) -> Option<(&'static str, u8, u8)> {
    OBJECT_KINDS.iter().find(|k| k.1 == class).map(|k| (k.0, k.1, k.2))
}

/// The dt: alias of `unit` (the unit's Latin name), or `None` when the table has no entry.
fn unit_alias(unit: u8) -> Option<&'static str> {
    unit_names(DtKind::Unit).find(|name| unit_resolve(DtKind::Unit, name) == Some(unit as u32))
}


/// The buildings: typed `[[building]]` blocks and the `building.<id>.*` texts.
///
/// Typed fields carry everything compile can produce from typed fields; the rest goes raw in a
/// `building.ext.dtm` table, one only when it differs from what compile would produce. Every
/// building keeps its scenario order (compile does not sort them). An unknown kind (no type
/// carries it) is dropped with a gap.
fn buildings(s: &Scenario) -> Result<(String, String, Vec<Gap>), String> {
    let mut toml_out = String::new();
    let mut texts_out = String::new();
    let mut gaps = Vec::new();
    let mut counters: std::collections::HashMap<&'static str, u32> = std::collections::HashMap::new();
    for (i, b) in s.buildings.iter().enumerate() {
        if b.kind >= 16 {
            gaps.push(gap("dropped", format!("buildings[{i}]"), format!("cell ({}, {}), kind {}: no building type carries it", b.x, b.y, b.kind)));
            continue;
        }
        let type_name = BUILDING_NAMES[b.kind as usize];
        let counter = counters.entry(type_name).or_insert(0);
        *counter += 1;
        let id = format!("{type_name}-{}", counter);
        // Faction 1..=4 (the engine's codes: player, ally, neighbour, enemy).
        let faction = match b.faction {
            1 => "player",
            2 => "ally",
            3 => "neighbour",
            4 => "enemy",
            _ => return Err(format!("building `{id}` (cell {}, {}): faction {} is unknown: use 1..=4 (player, ally, neighbour, enemy)", b.x, b.y, b.faction)),
        };
        // Typed garrison: non-empty slots, in order.
        let mut garrison: Vec<(u8, u8, u8)> = Vec::new();
        for t in b.garrison.iter().filter(|t| !t.is_empty()) {
            let alias = unit_alias(t.unit).ok_or_else(|| format!("building `{id}`: garrison unit {0} has no alias in the dt: table: a unit id is not in it", t.unit))?;
            let _ = alias;
            garrison.push((t.unit, t.level, t.count));
        }
        // Typed recruit: non-empty slots, in order.
        let mut recruit: Vec<(u8, u8, u8)> = Vec::new();
        for slot in b.barracks.iter().filter(|slot| slot.unit != 0 || slot.start_count != 0 || slot.max_count != 0) {
            let alias = unit_alias(slot.unit).ok_or_else(|| format!("building `{id}`: recruit unit {0} has no alias in the dt: table: a unit id is not in it", slot.unit))?;
            let _ = alias;
            recruit.push((slot.unit, slot.start_count, slot.max_count));
        }
        // Raw full arrays when the slots are not contiguous from slot 0: the typed lists
        // keep only the non-empty slots, losing positions, so the whole array travels raw.
        let slot_indices = |filled: Vec<usize>| -> bool { filled.iter().enumerate().all(|(i, &s)| s == i) };
        let garrison_filled: Vec<usize> = b.garrison.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, _)| i).collect();
        let garrison_raw = if !garrison_filled.is_empty() && !slot_indices(garrison_filled) {
            let arr = b.garrison.iter().map(|t| format!("{{ unit = {}, level = {}, count = {} }}", t.unit, t.level, t.count)).collect::<Vec<_>>().join(", ");
            Some(format!("[{arr}]"))
        } else {
            None
        };
        let recruit_filled: Vec<usize> = b.barracks.iter().enumerate().filter(|(_, slot)| slot.unit != 0 || slot.start_count != 0 || slot.max_count != 0).map(|(i, _)| i).collect();
        let barracks_raw = if !recruit_filled.is_empty() && !slot_indices(recruit_filled) {
            let arr = b.barracks.iter().map(|slot| format!("{{ unit = {}, start_count = {}, max_count = {} }}", slot.unit, slot.start_count, slot.max_count)).collect::<Vec<_>>().join(", ");
            Some(format!("[{arr}]"))
        } else {
            None
        };
        // Raw facts the typed fields cannot produce: one table per building, only when raw.
        let default_footprint = DEFAULT_FOOTPRINTS[b.kind as usize];
        let mut raw_entries: Vec<(String, String)> = Vec::new();
        let mut raw_names: Vec<&str> = Vec::new();
        let mut push_raw = |name: &'static str, value: String| {
            raw_entries.push((name.to_string(), value));
            raw_names.push(name);
        };
        if let Some(value) = garrison_raw {
            push_raw("garrison", value);
        }
        if let Some(value) = barracks_raw {
            push_raw("barracks", value);
        }
        if b.picture_variant != 0 {
            push_raw("picture_variant", write::int(b.picture_variant as i64));
        }
        if b.picture_type != b.kind {
            push_raw("picture_type", write::int(b.picture_type as i64));
        }
        if b.unknown_7 != 0 {
            push_raw("unknown_7", write::int(b.unknown_7 as i64));
        }
        if b.event_slots.iter().any(|&v| v != 0) {
            push_raw("event_slots", write::int_array(&b.event_slots.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.artifact_slots.iter().any(|&v| v != 0) {
            push_raw("artifact_slots", write::int_array(&b.artifact_slots.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.unknown_286 != 0 {
            push_raw("unknown_286", write::int(b.unknown_286 as i64));
        }
        if b.event_count != 0 {
            push_raw("event_count", write::int(b.event_count as i64));
        }
        if b.unknown_291 != 0 {
            push_raw("unknown_291", write::int(b.unknown_291 as i64));
        }
        let owner_army_default = if b.faction == 1 { 0 } else { 0xFF };
        if b.owner_army != owner_army_default {
            push_raw("owner_army", write::int(b.owner_army as i64));
        }
        if b.linked_building != 0 {
            push_raw("linked_building", write::int(b.linked_building as i64));
        }
        let has_barracks_default = u8::from(!recruit.is_empty());
        if b.has_barracks != has_barracks_default {
            push_raw("has_barracks", write::int(b.has_barracks as i64));
        }
        if b.random_artifacts_for_sale != 0 {
            push_raw("random_artifacts_for_sale", write::int(b.random_artifacts_for_sale as i64));
        }
        if b.stale_artifacts.iter().any(|&v| v != 0) {
            push_raw("stale_artifacts", write::int_array(&b.stale_artifacts.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.unknown_302.iter().any(|&v| v != 0) {
            push_raw("unknown_302", write::int_array(&b.unknown_302.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.spells_for_sale.iter().any(|&v| v != 0) {
            push_raw("spells_for_sale", write::int_array(&b.spells_for_sale.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.garrison_extra_defence != 0 {
            push_raw("garrison_extra_defence", write::int(b.garrison_extra_defence as i64));
        }
        if b.price_min != 0 {
            push_raw("price_min", write::int(b.price_min as i64));
        }
        if b.price_max != 0 {
            push_raw("price_max", write::int(b.price_max as i64));
        }
        let relations_default = s.header.relations[b.faction as usize - 1];
        if b.relations != relations_default {
            push_raw("relations", write::int_array(&b.relations.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.unknown_342.iter().any(|&v| v != 0) {
            push_raw("unknown_342", write::int_array(&b.unknown_342.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.mana_per_day != 0 {
            push_raw("mana_per_day", write::int(b.mana_per_day as i64));
        }
        if b.mana_max != 0 {
            push_raw("mana_max", write::int(b.mana_max as i64));
        }
        if b.unknown_352 != 0 {
            push_raw("unknown_352", write::int(b.unknown_352 as i64));
        }
        if b.start_for.iter().any(|&v| v != 0) {
            push_raw("start_for", write::int_array(&b.start_for.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if b.recruit_all_types != 0 {
            push_raw("recruit_all_types", write::int(b.recruit_all_types as i64));
        }
        if b.garrison_ai_only != 0 {
            push_raw("garrison_ai_only", write::int(b.garrison_ai_only as i64));
        }
        if !b.owner_name.is_empty() {
            push_raw("owner_name", write::string(&b.owner_name));
        }

        // Typed block.
        let mut t = String::new();
        t.push_str("[[building]]
");
        t.push_str(&write::line("id", &write::string(&id)));
        t.push('\n');
        t.push_str(&write::line("type", &write::string(type_name)));
        t.push('\n');
        let name_key = format!("building.{id}.name");
        let desc_key = format!("building.{id}.description");
        t.push_str(&write::line("name", &write::string(&name_key)));
        t.push('\n');
        if !b.description.is_empty() {
            t.push_str(&write::line("description", &write::string(&desc_key)));
            t.push('\n');
        }
        t.push_str(&write::line("cell", &format!("[{}, {}]", b.x, b.y)));
        t.push('\n');
        if (b.size_x as u32, b.size_y as u32) != default_footprint {
            t.push_str(&write::line("size", &format!("[{}, {}]", b.size_x, b.size_y)));
            t.push('\n');
        }
        t.push_str(&write::line("faction", &write::string(faction)));
        t.push('\n');
        t.push_str(&write::line("income", &write::int(b.gold_per_day as i64)));
        t.push('\n');
        let gold_max_default = b.gold_per_day.saturating_mul(4);
        if b.gold_max != gold_max_default {
            t.push_str(&write::line("gold_max", &write::int(b.gold_max as i64)));
            t.push('\n');
        }
        if !garrison.is_empty() {
            let mut clean: Vec<String> = Vec::new();
            for (unit, level, count) in &garrison {
                let alias = unit_alias(*unit).expect("alias checked above");
                clean.push(format!("{{ unit = {}, level = {}, count = {} }}", write::string(&format!("dt:{alias}")), *level as i64 + 1, *count));
            }
            t.push_str(&write::line("garrison", &format!("[{}]", clean.join(", "))));
            t.push('\n');
        }
        if !recruit.is_empty() {
            let mut clean: Vec<String> = Vec::new();
            for (unit, start, max) in &recruit {
                let alias = unit_alias(*unit).expect("alias checked above");
                clean.push(format!("{{ unit = {}, start = {}, max = {} }}", write::string(&format!("dt:{alias}")), *start, *max));
            }
            t.push_str(&write::line("recruit", &format!("[{}]", clean.join(", "))));
            t.push('\n');
        }
        if !raw_entries.is_empty() {
            t.push('\n');
            t.push_str(&write::nested_table_header("building.ext.dtm"));
            t.push('\n');
            for (name, value) in &raw_entries {
                t.push_str(&write::line(name, value));
                t.push('\n');
            }
            gaps.push(gap("raw", format!("buildings[{i}]"), format!("kept raw, not editable yet: {}", raw_names.join(", "))));
        }
        toml_out.push('\n');
        toml_out.push_str(&t);

        // Texts.
        texts_out.push_str(&write::nested_table_header(&format!("building.{id}")));
        texts_out.push('\n');
        texts_out.push_str(&write::line("name", &write::string(&b.name)));
        texts_out.push('\n');
        if !b.description.is_empty() {
            texts_out.push_str(&write::line("description", &write::string(&b.description)));
            texts_out.push('\n');
        }
    }
    Ok((toml_out, texts_out, gaps))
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

/// `texts/ru.toml`: the map's title and description under one table, the buildings'
/// names and descriptions in `[building.<id>]` tables.
fn texts(map_id: &str, title: &str, description: &str, buildings_texts: &str) -> String {
    let mut t = String::new();
    t.push_str(&write::nested_table_header(map_id));
    t.push('\n');
    t.push_str(&write::line("title", &write::string(title)));
    t.push('\n');
    t.push_str(&write::line("description", &write::string(description)));
    t.push('\n');
    t.push_str(buildings_texts);
    t
}

/// `maps/<id>/map.toml`: fixed key order, the hero's typed fields and the raw ext.
#[allow(clippy::too_many_arguments)]
fn map_toml(s: &Scenario, map_id: &str, hero_cell: [u32; 2], classes: &[&str], troops: &[(u8, u8, u8)], hero_preset: &crate::dt::dtm::HeroPreset, start: (&str, Option<u32>), buildings_toml: &str) -> String {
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

    // The objects: the kind, the cell, and the sprite only when it differs from the kind's.
    for o in &s.objects {
        let Some((kind, _, default_sprite)) = object_kind(o.class) else { continue };
        t.push('\n');
        t.push_str("[[object]]\n");
        t.push_str(&write::line("kind", &write::string(kind)));
        t.push('\n');
        t.push_str(&write::line("cell", &format!("[{}, {}]", o.x, o.y)));
        t.push('\n');
        if o.sprite != default_sprite {
            t.push_str(&write::line("sprite", &write::int(o.sprite as i64)));
            t.push('\n');
        }
    }

    // The points: the typed fields, and the raw facts in `point.ext.dtm`.
    for p in &s.points {
        t.push('\n');
        t.push_str("[[point]]\n");
        t.push_str(&write::line("cell", &format!("[{}, {}]", p.x, p.y)));
        t.push('\n');
        t.push_str(&write::line("radius", &write::int(p.radius as i64)));
        t.push('\n');
        t.push_str(&write::line("active", if p.active != 0 { "true" } else { "false" }));
        t.push('\n');
        t.push('\n');
        t.push_str(&write::nested_table_header("point.ext.dtm"));
        t.push('\n');
        t.push_str(&write::line("id", &write::int(p.id as i64)));
        t.push('\n');
        t.push_str(&write::line("model", &write::int(p.model as i64)));
        t.push('\n');
        t.push_str(&write::line("serial", &write::int(p.serial as i64)));
        t.push('\n');
        t.push_str(&write::line("event_slots", &write::int_array(&p.event_slots.iter().map(|&v| v as i64).collect::<Vec<_>>())));
        t.push('\n');
        t.push_str(&write::line("priorities", &write::int_array(&p.priorities.iter().map(|&v| v as i64).collect::<Vec<_>>())));
        t.push('\n');
        t.push_str(&write::line("active_duration", &write::int(p.active_duration as i64)));
        t.push('\n');
        t.push_str(&write::line("event_count", &write::int(p.event_count as i64)));
        t.push('\n');
        t.push_str(&write::line("unknown_41", &write::int_array(&p.unknown_41.iter().map(|&v| v as i64).collect::<Vec<_>>())));
        t.push('\n');
    }

    // The buildings: typed blocks in scenario order, each with a raw ext table only when raw.
    t.push_str(buildings_toml);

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
    #[allow(clippy::field_reassign_with_default)]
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
        // Objects, sorted by (y, x) as the engine sorts them: hills, mountains, thicket, trees,
        // stones, dead_trees; the mountains and the trees carry a non-default sprite.
        let objects = vec![
            crate::dt::dtm::MapObject { x: 3, y: 3, sprite: 10, class: 1 },
            crate::dt::dtm::MapObject { x: 10, y: 3, sprite: 12, class: 5 },
            crate::dt::dtm::MapObject { x: 30, y: 3, sprite: 0, class: 11 },
            crate::dt::dtm::MapObject { x: 3, y: 4, sprite: 3, class: 9 },
            crate::dt::dtm::MapObject { x: 8, y: 5, sprite: 10, class: 8 },
            crate::dt::dtm::MapObject { x: 20, y: 8, sprite: 108, class: 10 },
        ];
        // Three points with every raw field set non-zero.
        let fill_unknown_41 = |base: u8| -> [u8; 58] { std::array::from_fn(|i| (base.wrapping_add(i as u8)).max(1)) };
        let points = vec![
            crate::dt::dtm::Point { x: 12, y: 3, id: 7, model: 8, serial: 42, event_slots: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10], priorities: [1, 2, 3, 4], active_duration: 30, radius: 3, event_count: 2, active: 1, unknown_41: fill_unknown_41(1) },
            crate::dt::dtm::Point { x: 11, y: 4, id: 5, model: 9, serial: 13, event_slots: [2, 3, 4, 5, 6, 7, 8, 9, 10, 11], priorities: [2, 3, 4, 5], active_duration: 17, radius: 0, event_count: 3, active: 0, unknown_41: fill_unknown_41(20) },
            crate::dt::dtm::Point { x: 28, y: 3, id: 3, model: 8, serial: 7, event_slots: [3, 4, 5, 6, 7, 8, 9, 10, 11, 12], priorities: [3, 4, 5, 6], active_duration: 9, radius: 24, event_count: 1, active: 1, unknown_41: fill_unknown_41(40) },
        ];
        // Five buildings: a town (garrison and recruits), a castle (income and a non-default
        // gold_max), a village (a non-default size), a bridge on deep water, and a tavern
        // carrying every raw field non-zero. Typed fields are written; the rest is raw.
        let mut town = crate::dt::dtm::Building::default();
        town.x = 48;
        town.y = 48;
        town.kind = 1; // town
        town.picture_type = 1;
        town.size_x = 9;
        town.size_y = 9;
        town.faction = 1;
        town.gold_per_day = 0;
        town.gold_max = 0;
        town.has_barracks = 1;
        town.owner_army = 0;
        town.garrison[0] = crate::dt::dtm::Troop { unit: 12, level: 2, count: 4 };
        town.garrison[3] = crate::dt::dtm::Troop { unit: 14, level: 1, count: 2 };
        town.barracks[1] = crate::dt::dtm::RecruitSlot { unit: 4, start_count: 4, max_count: 8 };
        town.barracks[5] = crate::dt::dtm::RecruitSlot { unit: 13, start_count: 2, max_count: 6 };
        town.name = "Старый Торг".into();
        town.description = "Город где торговали.".into();
        town.relations = [3, 1, 0, -3];

        let mut castle = crate::dt::dtm::Building::default();
        castle.x = 44;
        castle.y = 14;
        castle.kind = 3; // castle
        castle.picture_type = 3;
        castle.size_x = 4;
        castle.size_y = 4;
        castle.faction = 1;
        castle.gold_per_day = 40;
        castle.gold_max = 200;
        castle.owner_army = 0;
        castle.garrison[0] = crate::dt::dtm::Troop { unit: 15, level: 1, count: 6 };
        castle.relations = [3, 1, 0, -3];
        castle.name = "Каменный замок".into();

        let mut village = crate::dt::dtm::Building::default();
        village.x = 44;
        village.y = 26;
        village.kind = 2; // village
        village.picture_type = 2;
        village.size_x = 2;
        village.size_y = 3;
        village.faction = 2;
        village.gold_per_day = 5;
        village.gold_max = 20;
        village.owner_army = 0xFF;
        village.relations = [1, 2, 1, -2];
        village.name = "Деревня".into();

        let mut bridge = crate::dt::dtm::Building::default();
        bridge.x = 29;
        bridge.y = 17;
        bridge.kind = 13; // stone_bridge
        bridge.picture_type = 13;
        bridge.size_x = 1;
        bridge.size_y = 1;
        bridge.faction = 1;
        bridge.owner_army = 0;
        bridge.relations = [3, 1, 0, -3];
        bridge.name = "Каменный мост".into();

        let mut tavern = crate::dt::dtm::Building::default();
        tavern.x = 47;
        tavern.y = 7;
        tavern.kind = 5; // tavern
        tavern.picture_type = 4;
        tavern.size_x = 2;
        tavern.size_y = 2;
        tavern.picture_variant = 3;
        tavern.unknown_7 = 2;
        tavern.event_slots[0] = 5;
        tavern.artifact_slots[0] = 42;
        tavern.unknown_286 = 9;
        tavern.event_count = 1;
        tavern.unknown_291 = 3;
        tavern.owner_army = 2;
        tavern.linked_building = 2;
        tavern.has_barracks = 1;
        tavern.random_artifacts_for_sale = 2;
        tavern.stale_artifacts[0] = 7;
        tavern.unknown_302[0] = 1;
        tavern.spells_for_sale[0] = 9;
        tavern.garrison_extra_defence = 4;
        tavern.price_min = 10;
        tavern.price_max = 20;
        tavern.faction = 4;
        tavern.relations = [2, 2, 2, 2];
        tavern.unknown_342[0] = 5;
        tavern.mana_per_day = 5;
        tavern.mana_max = 12;
        tavern.unknown_352 = 6;
        tavern.start_for[0] = 1;
        tavern.recruit_all_types = 1;
        tavern.garrison_ai_only = 1;
        tavern.owner_name = "Владелец".into();
        tavern.name = "Таверна".into();
        tavern.description = "Таверна у дороги.".into();

        let mut scenario = Scenario {
            header,
            terrain,
            objects,
            buildings: vec![town, castle, village, bridge, tavern],
            armies: Vec::new(),
            points,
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
        // The victory is a reach at the hero's cell (step 8): compile adds one extra point at
        // that cell, after the scenario's own points — skip exactly that one.
        let victory_point = format!("points[{}]", scenario.points.len());
        let skip = ["armies", "events", "named_characters", "scenario_picture", "header.victory_event", "header.defeat_event", victory_point.as_str()];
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
    fn an_unknown_object_class_is_dropped_with_a_gap() {
        let mut scenario = demo_scenario();
        scenario.objects.push(crate::dt::dtm::MapObject { x: 44, y: 44, sprite: 1, class: 99 });
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let drops: Vec<&Gap> = imported.gaps.iter().filter(|g| g.kind == "dropped" && g.path == "objects[6]").collect();
        assert_eq!(drops.len(), 1, "{:?}", imports_gaps_kinds(&imported));
        assert!(drops[0].note.contains("(44, 44)") && drops[0].note.contains("class 99"), "{}", drops[0].note);
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert_eq!(map.matches("[[object]]").count(), 6, "{map}");
    }

    #[test]
    fn an_unknown_building_kind_is_dropped_with_a_gap() {
        let mut scenario = demo_scenario();
        scenario.buildings.push(crate::dt::dtm::Building { x: 44, y: 44, kind: 16, picture_type: 16, ..Default::default() });
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let drops: Vec<&Gap> = imported.gaps.iter().filter(|g| g.kind == "dropped" && g.path == "buildings[5]").collect();
        assert_eq!(drops.len(), 1, "{:?}", imports_gaps_kinds(&imported));
        assert!(drops[0].note.contains("(44, 44)") && drops[0].note.contains("kind 16"), "{}", drops[0].note);
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert_eq!(map.matches("[[building]]").count(), 5, "{map}");
        assert!(!map.contains("kind = 16"), "{map}");
        // The package still compiles and passes the check (the dropped building is gone).
        let pkg = crate::pack::load::Package::parse(imported.files.clone()).0;
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
    }

    fn imports_gaps_kinds(imported: &Imported) -> Vec<&'static str> { imported.gaps.iter().map(|g| g.kind).collect() }

    #[test]
    fn a_contiguous_building_writes_no_raw_garrison_or_barracks() {
        let imported = super::import(&demo_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let buildings = v["building"].as_array().expect("buildings");
        let castle = &buildings[1];
        if let Some(dtm) = castle.get("ext").and_then(|e| e.get("dtm")) {
            assert!(dtm.get("garrison").is_none() && dtm.get("barracks").is_none(), "{dtm}");
        }
        let town_dtm = buildings[0].get("ext").and_then(|e| e.get("dtm")).expect("town keeps its raw ext");
        assert!(town_dtm.get("garrison").is_some() && town_dtm.get("barracks").is_some(), "{town_dtm}");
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
