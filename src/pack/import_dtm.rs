//! `import-dtm`: a `.DTm` scenario → a package folder (the slice the field table gives).
//!
//! Pure core: no file I/O. The caller hands in a parsed scenario and gets back the package's
//! files (a `Files`) and the gaps (`Gap`s); the binary writes them. Determinism: ids come from
//! the file order, keys keep a fixed order, no floats, no timestamps.
//!
//! What this slice converts: the terrain picture, the start date, the relations, the hero
//! (typed fields from the first offered preset, the rest raw in `ext.dtm`), the title and
//! description (text keys), the objects (typed `kind` and `cell`, `sprite` only when it
//! differs from the kind's default; an unknown class is kept raw in `object.ext.dtm`), the points (typed `cell`,
//! `radius` and `active`, the rest raw in `point.ext.dtm`), the events (raw in
//! `events.dtm.toml`, texts as text keys), and the victory (typed when the scenario's victory
//! event is exactly what compile would generate; `kind = "dtm"` otherwise). Everything else
//! is raw (`ext.dtm`) or dropped (`gaps.md`).

use crate::dt::dtm::{GameDate, Scenario, Surface};
use crate::pack::aliases::{names as unit_names, resolve as unit_resolve};
use crate::pack::dtm_events::events_toml;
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
    let mut troops: Vec<(u16, u8, u8)> = Vec::new();
    for t in preset.troops.iter().filter(|t| !t.is_empty()) {
        if unit_alias(t.unit).is_none() {
            return Err(format!("hero troop unit {0} has no alias in the dt: table: a unit id is not in it", t.unit));
        }
        troops.push((t.unit, t.level, t.count));
    }


    // The hero's cell (used for the legacy reach fallback; the victory itself is decided below).
    let hero_cell = [preset.x as u32, preset.y as u32];

    // The texts.
    let title = s.title.clone();
    let description = s.description.clone();

    // The events, raw: every event of the scenario in `events.dtm.toml`, in scenario order,
    // with its texts as text keys (empty texts are not written). `custom_picture` is not
    // carried (it is dropped, with a gap).
    let (events_toml_text, events_texts) = events_toml(&s.events);
    for (i, e) in s.events.iter().enumerate() {
        gaps.push(gap("raw", format!("events[{i}]"), format!("kind {}, archetype {}: kept raw in events.dtm.toml", e.kind, e.archetype)));
        if e.custom_picture.is_some() {
            gaps.push(gap("dropped", format!("events[{i}].custom_picture"), "the custom picture is not carried (the map carries pictures only after the asset overlay, D5)"));
        }
    }

    // The victory: the event the header's `victory_event` points at. When it is exactly what
    // compile would generate for a typed kind, the typed kind is written; otherwise the
    // victory is the raw event and `kind = "dtm"` is written.
    let victory_index = match s.header.victory_event {
        0 => None,
        id => s.events.get(id as usize - 1).map(|_| id as usize - 1),
    };
    let victory = victory_decision(s, &title, victory_index);

    // The buildings: typed fields and the raw facts in `building.ext.dtm`.
    let (buildings_toml, buildings_texts, mut building_gaps) = buildings(s)?;

    // The armies: typed fields, the raw ext, the texts, and the raw whole-list named characters.
    let (armies_toml, armies_texts, raw_named_characters, mut army_gaps) = armies(s)?;

    // The files.
    let mut files = Files::default();
    files.insert("package.toml", manifest(map_id, source_name));
    files.insert("texts/ru.toml", texts(map_id, &title, &description, &victory, &buildings_texts, &armies_texts, &events_texts));
    files.insert(&format!("maps/{map_id}/map.toml"), map_toml(s, map_id, hero_cell, &classes, &troops, preset, (&start_date, start_time), &buildings_toml, &armies_toml, raw_named_characters.as_deref(), &victory));
    files.insert(&format!("maps/{map_id}/events.dtm.toml"), events_toml_text);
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

    // The kept-raw sections: an object whose `class` no object kind carries.
    for (i, o) in s.objects.iter().enumerate() {
        if object_kind(o.class).is_none() {
            gaps.push(gap("raw", format!("objects[{i}]"), format!("kept raw, not editable yet: class {}, cell ({}, {}), sprite {}", o.class, o.x, o.y, o.sprite)));
        }
    }
    gaps.append(&mut building_gaps);
    gaps.append(&mut army_gaps);

    // One raw gap per point, listing the fields kept raw.
    for (i, _p) in s.points.iter().enumerate() {
        gaps.push(gap("raw", format!("points[{i}]"), "kept raw, not editable yet: id, model, serial, event_slots, priorities, active_duration, event_count, unknown_41"));
    }
    if s.scenario_picture.is_some() {
        gaps.push(gap("dropped", "scenario_picture", "the scenario picture is not converted yet (the package carries pictures only after the asset overlay, D5)"));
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
fn unit_alias(unit: u16) -> Option<&'static str> {
    unit_names(DtKind::Unit).find(|name| unit_resolve(DtKind::Unit, name) == Some(unit as u32))
}


/// The armies: typed `[[army]]` blocks and the `army.<id>.*` / `leader.<id>.name` texts.
///
/// Typed fields carry everything compile can produce from typed fields; the rest goes raw in a
/// `army.ext.dtm` table, one only when it differs from what compile would produce. Every army
/// keeps its scenario order. An army whose typed fields cannot be written (a leader index outside
/// the named characters, a leader unit without a dt: alias, a leader level that does not fit the
/// format) keeps the army and carries the leader bytes raw — including the `named_character` byte.
/// The whole `named_characters` list goes raw in the header `ext.dtm` as `[{ unit, name }, …]`,
/// in scenario order, so unused characters round-trip exactly: compile resolves every entry's
/// text key and re-fills the header slots from the list; typed leaders keep their
/// `named_character` index by matching `(unit, name)`.
fn armies(s: &Scenario) -> Result<(String, String, Option<String>, Vec<Gap>), String> {
    let mut toml_out = String::new();
    let mut texts_out = String::new();
    let mut gaps = Vec::new();
    let mut used_characters: Vec<usize> = Vec::new();
    for (i, a) in s.armies.iter().enumerate() {
        let id = format!("army-{}", a.id);
        // Faction: a known name is typed; an unknown code keeps a valid typed placeholder with
        // the raw code as an override.
        let mut raw_entries: Vec<(String, String)> = Vec::new();
        let mut raw_names: Vec<&'static str> = Vec::new();
        let mut push_raw = |name: &'static str, value: String| {
            raw_entries.push((name.to_string(), value));
            raw_names.push(name);
        };
        let faction_name = if (1..=4).contains(&a.faction) {
            crate::pack::compile::FACTIONS[a.faction as usize - 1]
        } else {
            push_raw("faction", write::int(a.faction as i64));
            crate::pack::compile::FACTIONS[3] // enemy: the placeholder, always valid
        };
        // Model: a known name is typed; an unknown code keeps a valid typed placeholder with the
        // raw code as an override. The model's default behaviour and the inactive flag come from
        // the typed model, so those raw fields are written only when they differ.
        let typed_model_name = crate::pack::compile::ARMY_MODELS.iter().find(|m| m.1 == a.model).map(|m| m.0).unwrap_or(crate::pack::compile::ARMY_MODELS[0].0);
        if crate::pack::compile::ARMY_MODELS.iter().all(|m| m.1 != a.model) {
            push_raw("model", write::int(a.model as i64));
        }
        let model_entry = crate::pack::compile::ARMY_MODELS.iter().find(|m| m.0 == typed_model_name).expect("known model");
        let behaviour_default = model_entry.2;
        let inactive_default = u8::from(typed_model_name == "inactive");
        // Ship: a known name is typed (written only when non-`none`); an unknown code is raw
        // under the `none` placeholder.
        let typed_ship_name = crate::pack::compile::SHIPS.iter().enumerate().find(|(code, _)| *code as u8 == a.ship).map(|(_, name)| *name);
        if typed_ship_name.is_none() {
            push_raw("ship", write::int(a.ship as i64));
        }
        // The typed fields' defaults: relations (the header matrix's row for the typed faction),
        // behaviour and inactive (the typed model), garrison strength, the exp correction, and
        // the typed id (the position + 1).
        let typed_faction_code = crate::pack::compile::faction_code(faction_name).unwrap_or(4);
        let relations_default = s.header.relations[typed_faction_code as usize - 1];

        // Typed troops: non-empty slots, in order, only when the slots are contiguous from slot 0
        // and every unit has a dt: alias; otherwise the whole array goes raw (raw unit codes,
        // stored levels).
        let mut troops: Vec<(u16, u8, u8)> = Vec::new();
        let mut troop_slots: Vec<usize> = Vec::new();
        for (slot, t) in a.troops.iter().enumerate() {
            if !t.is_empty() {
                troop_slots.push(slot);
                troops.push((t.unit, t.level, t.count));
            }
        }
        let contiguous = troop_slots.iter().enumerate().all(|(k, &slot)| slot == k);
        let alias_ok = troops.iter().all(|&(unit, _, _)| unit_alias(unit).is_some());
        let level_ok = troops.iter().all(|&(_, level, _)| level < 255);
        if !troop_slots.is_empty() && (!contiguous || !alias_ok || !level_ok) {
            let arr = a.troops.iter().map(|t| format!("{{ unit = {}, level = {}, count = {} }}", t.unit, t.level, t.count)).collect::<Vec<_>>().join(", ");
            push_raw("troops", format!("[{arr}]"));
            // The typed block keeps a checker-valid placeholder: the first troop when it can
            // be typed; the raw override wins at compile time. A first troop that cannot be
            // typed (no alias, or a level that cannot be written) is left out of the typed
            // block — the raw array still carries it.
            let first = a.troops.iter().find(|t| !t.is_empty()).expect("a non-empty troop exists");
            troops = if unit_alias(first.unit).is_some() && first.level < 255 {
                vec![(first.unit, first.level, first.count)]
            } else {
                Vec::new()
            };
        }

        // The named leader: a named character whose unit is the army's leader unit. The typed
        // leader carries the unit and the level; its name is a text key. The raw whole-list
        // `named_characters` override (header ext) carries the character's own entry.
        let mut leader: Option<(String, u8)> = None; // (unit alias key, stored level)
        let mut leader_raw_pushed = false;
        let mut leader_name_key = String::new();
        let mut char_text_key: Option<String> = None;
        if a.named_character != 0 {
            let entry = s.named_characters.get((a.named_character - 1) as usize);
            // The typed leader: an existing character whose unit matches the army's leader
            // unit, a unit with a dt: alias and a level that fits the format. Otherwise the
            // army is kept and the leader travels raw — the raw named_character byte is kept
            // with it, exactly like the "leader byte disagrees" case.
            let typed_ok = match entry {
                Some(e) => u16::from(e.unit) == a.leader_unit && e.name == a.leader_name && unit_alias(a.leader_unit).is_some() && a.leader_level != 255,
                None => false,
            };
            if !typed_ok {
                push_raw("leader_unit", write::int(a.leader_unit as i64));
                push_raw("leader_level", write::int(a.leader_level as i64));
                if !a.leader_name.is_empty() {
                    push_raw("leader_name", write::string(&a.leader_name));
                }
                push_raw("named_character", write::int(a.named_character as i64));
                leader_raw_pushed = true;
                leader_name_key = format!("leader.{id}.name");
                if let Some(entry) = entry {
                    used_characters.push((a.named_character - 1) as usize);
                    let char_key = format!("leader.{id}.named.name");
                    texts_out.push_str(&write::nested_table_header(&format!("leader.{id}.named")));
                    texts_out.push('\n');
                    texts_out.push_str(&write::line("name", &write::string(&entry.name)));
                    texts_out.push('\n');
                    char_text_key = Some(char_key);
                }
            } else {
                let entry = entry.expect("typed_ok implies an entry");
                let alias = unit_alias(a.leader_unit).expect("alias checked above");
                let key = format!("leader.{id}.name");
                texts_out.push_str(&write::nested_table_header(&format!("leader.{id}")));
                texts_out.push('\n');
                texts_out.push_str(&write::line("name", &write::string(&a.leader_name)));
                texts_out.push('\n');
                leader = Some((format!("dt:{alias}"), a.leader_level));
                leader_name_key = key.clone();
                used_characters.push((a.named_character - 1) as usize);
                let char_key = format!("leader.{id}.named.name");
                texts_out.push_str(&write::nested_table_header(&format!("leader.{id}.named")));
                texts_out.push('\n');
                texts_out.push_str(&write::line("name", &write::string(&entry.name)));
                texts_out.push('\n');
                char_text_key = Some(char_key);
            }
        }

        // The raw facts the typed fields cannot produce, in a fixed order.
        if a.tactical_cost_1 != 0 {
            push_raw("tactical_cost_1", write::int(a.tactical_cost_1 as i64));
        }
        if a.speed_correction != 0 {
            push_raw("speed_correction", write::int(a.speed_correction as i64));
        }
        if a.exp_like_player != 0 {
            push_raw("exp_like_player", write::int(a.exp_like_player as i64));
        }
        if a.hire_bonus_exp != 0 {
            push_raw("hire_bonus_exp", write::int(a.hire_bonus_exp as i64));
        }
        if a.home_building != 0 {
            push_raw("home_building", write::int(a.home_building as i64));
        }
        if a.artifacts.iter().any(|&v| v != 0) {
            push_raw("artifacts", write::int_array(&a.artifacts.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.behaviour != behaviour_default {
            push_raw("behaviour", write::int(a.behaviour as i64));
        }
        if a.patrols != 0 {
            push_raw("patrols", write::int(a.patrols as i64));
        }
        if a.patrol_radius != 0 {
            push_raw("patrol_radius", write::int(a.patrol_radius as i64));
        }
        if a.no_money != 0 {
            push_raw("no_money", write::int(a.no_money as i64));
        }
        if a.inactive != inactive_default {
            push_raw("inactive", write::int(a.inactive as i64));
        }
        if a.relations != relations_default {
            push_raw("relations", write::int_array(&a.relations.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.aggression != 0 {
            push_raw("aggression", write::int(a.aggression as i64));
        }
        if a.respawn_days != 0 {
            push_raw("respawn_days", write::int(a.respawn_days as i64));
        }
        if a.exp_correction != 100 {
            push_raw("exp_correction", write::int(a.exp_correction as i64));
        }
        if a.tactical_cost_2 != 0 {
            push_raw("tactical_cost_2", write::int(a.tactical_cost_2 as i64));
        }
        if a.ignored_by_ai != 0 {
            push_raw("ignored_by_ai", write::int(a.ignored_by_ai as i64));
        }
        if a.hunts_player_only != 0 {
            push_raw("hunts_player_only", write::int(a.hunts_player_only as i64));
        }
        if a.no_random_targets != 0 {
            push_raw("no_random_targets", write::int(a.no_random_targets as i64));
        }
        if a.no_socialising != 0 {
            push_raw("no_socialising", write::int(a.no_socialising as i64));
        }
        if a.unknown_80 != 0 {
            push_raw("unknown_80", write::int(a.unknown_80 as i64));
        }
        if a.no_building_interest != 0 {
            push_raw("no_building_interest", write::int(a.no_building_interest as i64));
        }
        if a.garrison_strength != 50 {
            push_raw("garrison_strength", write::int(a.garrison_strength as i64));
        }
        if a.respawn_all != 0 {
            push_raw("respawn_all", write::int(a.respawn_all as i64));
        }
        if a.spell != 0 {
            push_raw("spell", write::int(a.spell as i64));
        }
        if a.target_model != 0 {
            push_raw("target_model", write::int(a.target_model as i64));
        }
        if a.unknown_8 != 0 {
            push_raw("unknown_8", write::int(a.unknown_8 as i64));
        }
        if a.unknown_9.iter().any(|&v| v != 0) {
            push_raw("unknown_9", write::int_array(&a.unknown_9.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.unknown_15.iter().any(|&v| v != 0) {
            push_raw("unknown_15", write::int_array(&a.unknown_15.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.unknown_21.iter().any(|&v| v != 0) {
            push_raw("unknown_21", write::int_array(&a.unknown_21.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.unknown_46.iter().any(|&v| v != 0) {
            push_raw("unknown_46", write::int_array(&a.unknown_46.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.unknown_53.iter().any(|&v| v != 0) {
            push_raw("unknown_53", write::int_array(&a.unknown_53.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if a.unknown_73 != 0 {
            push_raw("unknown_73", write::int(a.unknown_73 as i64));
        }
        if a.unknown_86.iter().any(|&v| v != 0) {
            push_raw("unknown_86", write::int_array(&a.unknown_86.iter().map(|&v| v as i64).collect::<Vec<_>>()));
        }
        if !a.description.is_empty() {
            push_raw("description", write::string(&a.description));
        }
        if (i + 1) as u8 != a.id {
            push_raw("id", write::int(a.id as i64));
        }
        // A no-leader army derives its leader fields from the first troop at compile time;
        // differing bytes travel raw (leader byte mismatches keep the army, raw).
        if leader.is_none() {
            let (first_unit, first_level) = troops.first().map(|&(unit, level, _)| (unit, level)).unwrap_or((0, 0));
            if !leader_raw_pushed {
                if a.leader_unit != first_unit {
                    push_raw("leader_unit", write::int(a.leader_unit as i64));
                }
                if a.leader_level != first_level {
                    push_raw("leader_level", write::int(a.leader_level as i64));
                }
            }
            if !a.leader_name.is_empty() && leader_name_key.is_empty() {
                push_raw("leader_name", write::string(&a.leader_name));
            }
        }

        // The typed block.
        let mut t = String::new();
        t.push_str("[[army]]\n");
        t.push_str(&write::line("id", &write::string(&id)));
        t.push('\n');
        t.push_str(&write::line("name", &write::string(&format!("army.{id}.name"))));
        t.push('\n');
        t.push_str(&write::line("cell", &format!("[{}, {}]", a.x, a.y)));
        t.push('\n');
        t.push_str(&write::line("faction", &write::string(faction_name)));
        t.push('\n');
        t.push_str(&write::line("model", &write::string(typed_model_name)));
        t.push('\n');
        if a.ship != 0 {
            if let Some(name) = typed_ship_name {
                t.push_str(&write::line("ship", &write::string(name)));
                t.push('\n');
            }
        }
        t.push_str(&write::line("gold", &write::int(a.gold_income as i64)));
        t.push('\n');
        if !troops.is_empty() {
            let mut clean: Vec<String> = Vec::new();
            for (unit, level, count) in &troops {
                let alias = unit_alias(*unit).expect("alias checked above");
                clean.push(format!("{{ unit = {}, level = {}, count = {} }}", write::string(&format!("dt:{alias}")), *level as i64 + 1, *count));
            }
            t.push_str(&write::line("troops", &format!("[{}]", clean.join(", "))));
            t.push('\n');
        }
        if let Some((unit, level)) = leader {
            t.push('\n');
            t.push_str(&write::nested_table_header("army.leader"));
            t.push('\n');
            t.push_str(&write::line("unit", &write::string(&unit)));
            t.push('\n');
            t.push_str(&write::line("level", &write::int(level as i64 + 1)));
            t.push('\n');
            t.push_str(&write::line("name", &write::string(&leader_name_key)));
            t.push('\n');
        }
        if !raw_entries.is_empty() {
            t.push('\n');
            t.push_str(&write::nested_table_header("army.ext.dtm"));
            t.push('\n');
            for (name, value) in &raw_entries {
                t.push_str(&write::line(name, value));
                t.push('\n');
            }
            gaps.push(gap("raw", format!("armies[{i}]"), format!("kept raw, not editable yet: {}", raw_names.join(", "))));
        }
        toml_out.push('\n');
        toml_out.push_str(&t);

        // Texts, in scenario order.
        texts_out.push_str(&write::nested_table_header(&format!("army.{id}")));
        texts_out.push('\n');
        texts_out.push_str(&write::line("name", &write::string(&a.name)));
        texts_out.push('\n');
        // The named character entry text table is pushed inside the leader branch above.
        let _ = char_text_key;
    }

    // The unused named characters, in scenario order.
    let mut raw_entries: Vec<(u8, String)> = Vec::new();
    for (pos, nc) in s.named_characters.iter().enumerate() {
        if used_characters.contains(&pos) {
            // The typed leader's character entry: resolve its text key.
            let army_id = format!("army-{}", s.armies.iter().find(|a| a.named_character == u16::from(pos as u8) + 1).map(|a| a.id).unwrap_or(0));
            raw_entries.push((nc.unit, format!("leader.{army_id}.named.name")));
        } else {
            let key = format!("named.{}.name", pos + 1);
            texts_out.push_str(&write::nested_table_header(&format!("named.{}", pos + 1)));
            texts_out.push('\n');
            texts_out.push_str(&write::line("name", &write::string(&nc.name)));
            texts_out.push('\n');
            raw_entries.push((nc.unit, key));
        }
    }
    let raw_named = if s.named_characters.is_empty() {
        None
    } else {
        let arr = raw_entries.iter().map(|(u, k)| format!("{{ unit = {}, name = {} }}", u, write::string(k))).collect::<Vec<_>>().join(", ");
        Some(format!("[{arr}]"))
    };

    Ok((toml_out, texts_out, raw_named, gaps))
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
        // Typed garrison: non-empty slots, in order. A slot with a unit the dt: table
        // cannot name travels raw (the whole array), it is not an error.
        let mut garrison_no_alias = false;
        let mut garrison: Vec<(u16, u8, u8)> = Vec::new();
        for t in b.garrison.iter().filter(|t| !t.is_empty()) {
            if unit_alias(t.unit).is_none() { garrison_no_alias = true; }
            garrison.push((t.unit, t.level, t.count));
        }
        // Typed recruit: non-empty slots, in order (same raw fallback).
        let mut recruit_no_alias = false;
        let mut recruit: Vec<(u16, u8, u8)> = Vec::new();
        for slot in b.barracks.iter().filter(|slot| slot.unit != 0 || slot.start_count != 0 || slot.max_count != 0) {
            if unit_alias(slot.unit).is_none() { recruit_no_alias = true; }
            recruit.push((slot.unit, slot.start_count, slot.max_count));
        }
        // Raw full arrays when the slots are not contiguous from slot 0 or a unit has no
        // alias: the typed lists keep only the non-empty slots, losing positions and names,
        // so the whole array travels raw.
        let slot_indices = |filled: Vec<usize>| -> bool { filled.iter().enumerate().all(|(i, &s)| s == i) };
        let garrison_filled: Vec<usize> = b.garrison.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, _)| i).collect();
        let garrison_raw = if !garrison_filled.is_empty() && (!slot_indices(garrison_filled) || garrison_no_alias) {
            let arr = b.garrison.iter().map(|t| format!("{{ unit = {}, level = {}, count = {} }}", t.unit, t.level, t.count)).collect::<Vec<_>>().join(", ");
            Some(format!("[{arr}]"))
        } else {
            None
        };
        let recruit_filled: Vec<usize> = b.barracks.iter().enumerate().filter(|(_, slot)| slot.unit != 0 || slot.start_count != 0 || slot.max_count != 0).map(|(i, _)| i).collect();
        let barracks_raw = if !recruit_filled.is_empty() && (!slot_indices(recruit_filled) || recruit_no_alias) {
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
        let garrison_raw_present = garrison_raw.is_some();
        let barracks_raw_present = barracks_raw.is_some();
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
        let recruit_emitted = !barracks_raw_present && !recruit.is_empty();
        let has_barracks_default = u8::from(recruit_emitted);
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
        // When the raw array carries the garrison, the typed list would duplicate it (and
        // a unit without a dt: alias cannot be written typed): keep only the raw form.
        if !garrison.is_empty() && !garrison_raw_present {
            let mut clean: Vec<String> = Vec::new();
            for (unit, level, count) in &garrison {
                let alias = unit_alias(*unit).expect("alias checked above");
                clean.push(format!("{{ unit = {}, level = {}, count = {} }}", write::string(&format!("dt:{alias}")), *level as i64 + 1, *count));
            }
            t.push_str(&write::line("garrison", &format!("[{}]", clean.join(", "))));
            t.push('\n');
        }
        if !recruit.is_empty() && !barracks_raw_present {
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

/// How the victory is written in the map file: a typed kind (when the scenario's victory event
/// is exactly what compile would generate for it) or the raw event itself.
#[derive(Clone, Debug, PartialEq, Eq)]
enum VictoryDecision {
    /// A typed victory; `message` is the raw event's message (written as a text key when non-empty).
    Typed {
        kind: TypedVictory,
        message: String,
    },
    /// The victory is the raw event named by `[ext.dtm] victory_event` (`kind = "dtm"`).
    Dtm,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TypedVictory {
    DefeatArmy { army: String },
    DefeatAll,
    Capture { building: String },
}

impl VictoryDecision {
    /// The raw event's message, when a typed victory carries one (written as a text key).
    fn message_text(&self) -> Option<&str> {
        match self {
            VictoryDecision::Typed { message, .. } if !message.is_empty() => Some(message),
            _ => None,
        }
    }
}

/// Decides how the victory is written in the map file. `victory_index` is the index of the
/// raw victory event (`header.victory_event - 1`), or `None` when the header does not point
/// inside the event list.
fn victory_decision(s: &Scenario, title: &str, victory_index: Option<usize>) -> VictoryDecision {
    use crate::dt::dtm::{Event, EventConditions, EventResults};
    let Some(i) = victory_index else {
        return VictoryDecision::Dtm;
    };
    let raw = &s.events[i];
    let candidate = |conditions: EventConditions| -> Event {
        Event {
            kind: 1,
            start_time: s.header.start_time,
            once: 1,
            conditions,
            results: EventResults { picture: 201, ..EventResults::default() },
            title: format!("{title}#VICTORY"),
            message: raw.message.clone(),
            ..Event::default()
        }
    };
    // Each army, in scenario order: beaten exactly that one.
    for (pos, _a) in s.armies.iter().enumerate() {
        let conditions = EventConditions {
            beaten_check: 1,
            beaten_armies: [(pos + 1) as u16, 0],
            ..EventConditions::default()
        };
        if candidate(conditions) == *raw {
            let army = format!("army-{}", s.armies[pos].id);
            return VictoryDecision::Typed { kind: TypedVictory::DefeatArmy { army }, message: raw.message.clone() };
        }
    }
    // Every enemy beaten (the compile order: the enemies' raw ids, at most two).
    let enemies: Vec<u16> = s.armies.iter().filter(|a| a.faction == 4).map(|a| u16::from(a.id)).collect();
    let conditions = EventConditions {
        beaten_check: 1,
        beaten_armies: [enemies.first().copied().unwrap_or(0), enemies.get(1).copied().unwrap_or(0)],
        ..EventConditions::default()
    };
    if candidate(conditions) == *raw {
        return VictoryDecision::Typed { kind: TypedVictory::DefeatAll, message: raw.message.clone() };
    }
    // The building captured (scenario order, per-type counters as the builder writes them).
    let mut counters: std::collections::HashMap<&'static str, u32> = std::collections::HashMap::new();
    for (pos, b) in s.buildings.iter().enumerate() {
        if b.kind >= 16 {
            continue;
        }
        let type_name = BUILDING_NAMES[b.kind as usize];
        let counter = counters.entry(type_name).or_insert(0);
        *counter += 1;
        let id = format!("{type_name}-{counter}");
        let conditions = EventConditions {
            buildings_check: 1,
            buildings: [(pos + 1) as u16, 0, 0],
            buildings_owner: [1, 0, 0],
            ..EventConditions::default()
        };
        if candidate(conditions) == *raw {
            return VictoryDecision::Typed { kind: TypedVictory::Capture { building: id }, message: raw.message.clone() };
        }
    }
    VictoryDecision::Dtm
}

/// The victory block's lines (`kind = "…"`, the typed army/building, the message when typed).
fn victory_toml(victory: &VictoryDecision, map_id: &str) -> String {
    let mut t = String::new();
    match victory {
        VictoryDecision::Dtm => {
            t.push_str(&write::line("kind", &write::string("dtm")));
            t.push('\n');
        }
        VictoryDecision::Typed { kind, message } => {
            let (kind_str, spec) = match kind {
                TypedVictory::DefeatArmy { army } => ("defeat_army", Some(("army", army.as_str()))),
                TypedVictory::DefeatAll => ("defeat_all", None),
                TypedVictory::Capture { building } => ("capture", Some(("building", building.as_str()))),
            };
            t.push_str(&write::line("kind", &write::string(kind_str)));
            t.push('\n');
            if let Some((key, value)) = spec {
                t.push_str(&write::line(key, &write::string(value)));
                t.push('\n');
            }
            if !message.is_empty() {
                t.push_str(&write::line("message", &write::string(&format!("{map_id}.victory.message"))));
                t.push('\n');
            }
        }
    }
    t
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
    t.push_str(&write::line("imported_from", &write::string(source_name)));
    t.push('\n');
    t
}

/// `texts/ru.toml`: the map's title and description under one table, the buildings'
/// names and descriptions in `[building.<id>]` tables.
fn texts(map_id: &str, title: &str, description: &str, victory: &VictoryDecision, buildings_texts: &str, armies_texts: &str, events_texts: &str) -> String {
    let mut t = String::new();
    t.push_str(&write::nested_table_header(map_id));
    t.push('\n');
    t.push_str(&write::line("title", &write::string(title)));
    t.push('\n');
    t.push_str(&write::line("description", &write::string(description)));
    t.push('\n');
    // The victory's message (a typed victory only, when the raw event carries one).
    if let Some(m) = victory.message_text() {
        t.push('\n');
        t.push_str(&write::nested_table_header(&format!("{map_id}.victory")));
        t.push('\n');
        t.push_str(&write::line("message", &write::string(m)));
        t.push('\n');
    }
    t.push_str(buildings_texts);
    t.push_str(armies_texts);
    t.push_str(events_texts);
    t
}

/// `maps/<id>/map.toml`: fixed key order, the hero's typed fields and the raw ext.
#[allow(clippy::too_many_arguments)]
fn map_toml(s: &Scenario, map_id: &str, hero_cell: [u32; 2], classes: &[&str], troops: &[(u16, u8, u8)], hero_preset: &crate::dt::dtm::HeroPreset, start: (&str, Option<u32>), buildings_toml: &str, armies_toml: &str, raw_named_characters: Option<&str>, victory: &VictoryDecision) -> String {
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
    if let Some(named) = raw_named_characters {
        t.push_str(&write::line("named_characters", named));
        t.push('\n');
    }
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
    let heroes_text = heroes.iter().map(|p| preset_value(p, None)).collect::<Vec<_>>().join(", ");
    t.push_str(&write::line("heroes", &format!("[{heroes_text}]")));
    t.push('\n');

    // The presets the scenario does not offer: kept raw too, keyed by slot, so nothing is lost.
    let unoffered: Vec<String> = s.header.heroes.iter().enumerate().filter(|(_, p)| !p.offered() && **p != crate::dt::dtm::HeroPreset::default()).map(|(i, p)| preset_value(p, Some(i as u8))).collect();
    if !unoffered.is_empty() {
        t.push_str(&write::line("unoffered", &format!("[{}]", unoffered.join(", "))));
        t.push('\n');
    }

    // The objects: the kind, the cell, and the sprite only when it differs from the kind's.
    for o in &s.objects {
        let Some((kind, _, default_sprite)) = object_kind(o.class) else {
            // An unknown class: kept raw — `[object.ext.dtm]` carries the class.
            t.push('\n');
            t.push_str("[[object]]\n");
            t.push_str(&write::line("cell", &format!("[{}, {}]", o.x, o.y)));
            t.push('\n');
            t.push_str(&write::line("sprite", &write::int(o.sprite as i64)));
            t.push('\n');
            t.push('\n');
            t.push_str(&write::nested_table_header("object.ext.dtm"));
            t.push('\n');
            t.push_str(&write::line("class", &write::int(o.class as i64)));
            t.push('\n');
            continue;
        };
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

    // The armies: typed blocks in scenario order, each with a raw ext table only when raw.
    t.push_str(armies_toml);

    // The victory: the typed kind when the raw event matches exactly; `dtm` otherwise.
    t.push('\n');
    t.push_str(&write::table_header("victory"));
    t.push('\n');
    t.push_str(&victory_toml(victory, map_id));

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

/// One preset as an inline table: every field, the integers the engine holds. A slot
/// (the header index) is added when the preset is not offered.
fn preset_value(p: &crate::dt::dtm::HeroPreset, slot: Option<u8>) -> String {
    let troops = p.troops.iter().map(|t| format!("{{ unit = {}, level = {}, count = {} }}", t.unit, t.level, t.count)).collect::<Vec<_>>().join(", ");
    let artifacts = p.artifacts.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
    let spells = p.spells.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
    let slot_text = slot.map(|k| format!("slot = {k}, ")).unwrap_or_default();
    format!(
        "{{ {slot_text}unknown_0 = {}, unknown_4 = {}, gold = {}, mana = {}, start_building = {}, unknown_17 = [{}], troops = [{}], x = {}, y = {}, artifacts = [{}], spells = [{}] }}",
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
pub(crate) mod tests {
    use super::*;
    use crate::dt::dtm::{Header, HeroPreset, Scenario};
    use crate::pack::compile::Base;
    use crate::pack::load::Package;
    use crate::rules::content::Content;
    use crate::pack::check;
    use crate::dt::dtm_dump::diff;

    /// A 50×50 scenario: varied terrain, three offered presets, every raw header field non-zero.
    #[allow(clippy::field_reassign_with_default)]
    pub(crate) fn demo_scenario() -> Scenario {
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
        named_character_slots[0] = 12;
        named_character_slots[1] = 13;
        named_character_slots[2] = 15;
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

        // Five armies: a named-leader feudal army, an army with troops in slots 0 and 2
        // (slot 1 empty), an inactive patrolling army, a non-named model (code 3), and an
        // army carrying every raw field non-zero.
        let mut army1 = crate::dt::dtm::Army::default();
        army1.x = 6;
        army1.y = 5;
        army1.id = 1;
        army1.model = 4; // feudal
        army1.name = "Пехота".into();
        army1.faction = 4; // enemy
        army1.relations = [-3, -2, -1, 3];
        army1.gold_income = 10;
        army1.troops[0] = crate::dt::dtm::Troop { unit: 12, level: 2, count: 3 };
        army1.leader_unit = 12;
        army1.leader_level = 4;
        army1.named_character = 1; // the first named character
        army1.leader_name = "Игорь".into();
        army1.behaviour = 0;
        army1.inactive = 0;
        army1.garrison_strength = 50;
        army1.exp_correction = 100;

        let mut army2 = crate::dt::dtm::Army::default();
        army2.x = 7;
        army2.y = 5;
        army2.id = 2;
        army2.model = 4;
        army2.faction = 3; // neighbour
        army2.relations = [0, 1, 2, -1];
        army2.name = "Разведка".into();
        army2.troops[0] = crate::dt::dtm::Troop { unit: 12, level: 2, count: 2 };
        army2.troops[2] = crate::dt::dtm::Troop { unit: 22, level: 0, count: 1 };
        army2.leader_unit = 12;
        army2.leader_level = 2;
        army2.behaviour = 0;
        army2.inactive = 0;
        army2.exp_correction = 100;
        army2.garrison_strength = 50;

        let mut army3 = crate::dt::dtm::Army::default();
        army3.x = 8;
        army3.y = 5;
        army3.id = 3;
        army3.model = 7; // inactive
        army3.name = "Засада".into();
        army3.faction = 2; // ally
        army3.relations = [1, 2, 1, -2];
        army3.inactive = 1;
        army3.behaviour = 2;
        army3.patrols = 2;
        army3.patrol_radius = 3;
        army3.troops[0] = crate::dt::dtm::Troop { unit: 12, level: 1, count: 1 };
        army3.leader_unit = 12;
        army3.leader_level = 1;
        army3.exp_correction = 100;
        army3.garrison_strength = 50;

        let mut army4 = crate::dt::dtm::Army::default();
        army4.x = 9;
        army4.y = 5;
        army4.id = 4;
        army4.model = 3; // not a known model: typed feudal + raw override
        army4.name = "Чужие".into();
        army4.faction = 2; // ally
        army4.relations = [1, 2, 1, -2];
        army4.troops[0] = crate::dt::dtm::Troop { unit: 11, level: 2, count: 1 };
        army4.leader_unit = 11;
        army4.leader_level = 2;
        army4.behaviour = 0;
        army4.inactive = 0;
        army4.exp_correction = 100;
        army4.garrison_strength = 50;

        let mut army5 = crate::dt::dtm::Army::default();
        army5.x = 10;
        army5.y = 5;
        army5.id = 9; // not 5: raw id override
        army5.model = 4;
        army5.name = "Армия 5".into();
        army5.faction = 99; // not a known faction: typed enemy placeholder + raw override
        army5.relations = [1, -2, 3, -4];
        army5.ship = 5; // not a known ship: typed none placeholder + raw override
        army5.gold_income = 123;
        army5.tactical_cost_1 = 7;
        army5.speed_correction = -3;
        army5.exp_like_player = 1;
        army5.hire_bonus_exp = 9;
        army5.home_building = 2;
        army5.artifacts = [1, 2, 3];
        army5.behaviour = 5;
        army5.patrols = 5;
        army5.patrol_radius = 2;
        army5.no_money = 1;
        army5.inactive = 1;
        army5.aggression = -5;
        army5.respawn_days = 3;
        army5.exp_correction = 80;
        army5.tactical_cost_2 = 500;
        army5.ignored_by_ai = 1;
        army5.hunts_player_only = 1;
        army5.no_random_targets = 1;
        army5.no_socialising = 1;
        army5.unknown_80 = 3;
        army5.no_building_interest = 1;
        army5.garrison_strength = 60;
        army5.respawn_all = 1;
        army5.spell = 7;
        army5.target_model = 3;
        army5.unknown_8 = 1;
        army5.unknown_9 = [1, 2, 3, 4];
        army5.unknown_15 = [5, 6];
        army5.unknown_21 = [7, 8, 9, 10];
        army5.unknown_46 = [11, 12, 13, 14];
        army5.unknown_53 = [15, 16, 17, 18, 19];
        army5.unknown_73 = 1;
        army5.unknown_86 = [20, 21, 22];
        army5.description = "Army five".into();
        army5.troops[0] = crate::dt::dtm::Troop { unit: 12, level: 1, count: 1 };
        army5.leader_unit = 14;
        army5.leader_level = 3;
        army5.leader_name = "Лорд".into();

        let armies = vec![army1, army2, army3, army4, army5];
        let named_characters = vec![
            crate::dt::dtm::NamedCharacter { unit: 12, name: "Игорь".into() },
            crate::dt::dtm::NamedCharacter { unit: 13, name: "Василий".into() },
            crate::dt::dtm::NamedCharacter { unit: 15, name: "Леон".into() },
        ];

        // Events: the first is the victory (exactly what compile would generate for
        // `defeat_army army-1` — the enemy at scenario position 0); the second is the defeat
        // event; the third carries a custom picture; the fourth carries conditions, results
        // and a flag script. All events share the scenario's start time.
        let mut events = vec![
            crate::dt::dtm::Event {
                kind: 1,
                once: 1,
                conditions: crate::dt::dtm::EventConditions {
                    beaten_check: 1,
                    beaten_armies: [1, 0],
                    ..Default::default()
                },
                results: crate::dt::dtm::EventResults { picture: 201, ..Default::default() },
                title: "The demo map#VICTORY".into(),
                message: "Торг пал.".into(),
                ..Default::default()
            },
            crate::dt::dtm::Event {
                kind: 1,
                archetype: 2,
                title: "Конец пути".into(),
                question: "Продолжить?".into(),
                message: "Сражение \"проиграно\".\nИгра окончена.".into(),
                ..Default::default()
            },
            crate::dt::dtm::Event {
                kind: 2,
                archetype: 3,
                repeat: 30,
                duration: 15,
                title: "Reward".into(),
                message: "A reward.".into(),
                custom_picture: Some(vec![1, 0, 1, 0, 0xab, 0xcd]),
                ..Default::default()
            },
            crate::dt::dtm::Event {
                kind: 3,
                archetype: 1,
                conditions: crate::dt::dtm::EventConditions {
                    army_strength: 120,
                    gold: 80,
                    ..Default::default()
                },
                results: crate::dt::dtm::EventResults {
                    gold: -50,
                    experience: 10,
                    ..Default::default()
                },
                flags: crate::dt::dtm::FlagScript::from_title("Send the knights%+send_legions/sent"),
                title: "Send the knights%+send_legions/sent".into(),
                message: "Миссия выполнена.".into(),
                ..Default::default()
            },
        ];
        for e in &mut events {
            e.start_time = header.start_time;
        }
        let mut scenario = Scenario {
            header,
            terrain,
            objects,
            buildings: vec![town, castle, village, bridge, tavern],
            armies,
            points,
            events,
            title: "The demo map".into(),
            description: "A demo scenario.".into(),
            campaign_name: "Demo campaign".into(),
            next_map: "next.DTm".into(),
            named_characters,
            scenario_picture: Some(vec![0xde, 0xad, 0xbe, 0xef]),
            long_events: vec![],
            wide: Default::default(),
        };
        scenario.events[0].start_time = scenario.header.start_time;
        scenario
    }

    /// The package of a test scenario, and the imported files.
    pub(crate) fn import_demo() -> (Scenario, Package, crate::pack::import_dtm::Imported) {
        let scenario = demo_scenario();
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let pkg = Package::parse(imported.files.clone()).0;
        (scenario, pkg, imported)
    }

    fn picture(id: u32) -> Option<usize> {
        Some(id as usize * 10)
    }

    pub(crate) fn compile_demo(pkg: &Package) -> Result<crate::pack::compile::Compiled, crate::pack::diag::Report> {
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
        // The scenario picture is dropped, and the one event with a custom picture keeps it
        // raw (dropped): skip exactly those paths.
        let skip = ["scenario_picture", "events[2].custom_picture"];
        let diff = diff(&scenario, &c.scenario, &skip);
        assert!(diff.is_empty(), "the round trip differs: {diff:?}");
    }

    #[test]
    fn an_imported_scenario_keeps_the_object_order() {
        let mut scenario = demo_scenario();
        scenario.objects.swap(0, 1);
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let written: Vec<[u32; 2]> = map.split("[[object]]").skip(1).filter_map(|block| {
            let line = block.lines().find(|l| l.starts_with("cell = ["))?;
            let inner = line.strip_prefix("cell = [")?.strip_suffix(']')?;
            let mut it = inner.split(',');
            Some([it.next()?.trim().parse().ok()?, it.next()?.trim().parse().ok()?])
        }).collect();
        let want: Vec<[u32; 2]> = scenario.objects.iter().map(|o| [o.x as u32, o.y as u32]).collect();
        assert_eq!(written, want, "the map.toml writes the objects in scenario order");

        let pkg = Package::parse(imported.files.clone()).0;
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let got: Vec<(u16, u16, u8, u8)> = c.scenario.objects.iter().map(|o| (o.x, o.y, o.sprite, o.class)).collect();
        let want: Vec<(u16, u16, u8, u8)> = scenario.objects.iter().map(|o| (o.x, o.y, o.sprite, o.class)).collect();
        assert_eq!(got, want, "the objects keep the scenario order");
    }

    #[test]
    fn an_unoffered_preset_with_non_default_fields_round_trips_exactly() {
        let mut scenario = demo_scenario();
        scenario.header.heroes[1] = crate::dt::dtm::HeroPreset { gold: 111, mana: 7, start_building: 3, unknown_17: [1, 2], artifacts: [2, 0, 0], spells: [5, 0, 0, 0, 0, 0], unknown_0: 9, ..Default::default() };
        scenario.header.heroes[1].troops[0] = crate::dt::dtm::Troop { unit: 22, level: 1, count: 2 };
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert!(map.contains("unoffered"), "{map}");
        assert!(map.contains("slot = 1"), "{map}");
        let pkg = crate::pack::load::Package::parse(imported.files.clone()).0;
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let skip = ["scenario_picture", "events[2].custom_picture"];
        let diff = diff(&scenario, &c.scenario, &skip);
        assert!(diff.is_empty(), "the round trip differs: {diff:?}");
        assert_eq!(c.scenario.header.heroes[1], scenario.header.heroes[1]);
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
    fn an_unknown_object_class_is_kept_raw_with_a_gap() {
        let mut scenario = demo_scenario();
        scenario.objects.push(crate::dt::dtm::MapObject { x: 44, y: 44, sprite: 1, class: 99 });
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let raws: Vec<&Gap> = imported.gaps.iter().filter(|g| g.kind == "raw" && g.path == "objects[6]").collect();
        assert_eq!(raws.len(), 1, "{:?}", imports_gaps_kinds(&imported));
        assert!(raws[0].note.contains("(44, 44)") && raws[0].note.contains("class 99"), "{}", raws[0].note);
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert_eq!(map.matches("[[object]]").count(), 7, "{map}");
        assert!(map.contains("class = 99"), "{map}");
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

    /// A scenario whose armies all live on the grass block, with the named characters the
    /// demo has.
    fn armies_scenario() -> Scenario { demo_scenario() }

    fn army2_toml(imported: &Imported) -> toml::Value {
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        v["army"].as_array().expect("armies")[1].clone()
    }

    #[test]
    fn a_named_leader_army_round_trips_typed() {
        let imported = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let armies = v["army"].as_array().expect("armies");
        let army = &armies[0];
        assert_eq!(army["id"].as_str().unwrap(), "army-1");
        assert_eq!(army["faction"].as_str().unwrap(), "enemy");
        assert_eq!(army["model"].as_str().unwrap(), "feudal");
        assert_eq!(army["leader"]["unit"].as_str().unwrap(), "dt:swordsman");
        assert_eq!(army["leader"]["level"].as_integer().unwrap(), 5);
        assert_eq!(army["leader"]["name"].as_str().unwrap(), "leader.army-1.name");
        assert!(army.get("ext").is_none(), "army 1 keeps no raw ext: {army}");
        // The named character entry: the first entry carries the leader's text key, and the two
        // unused ones carry their own.
        let text = imported.files.text("texts/ru.toml").expect("texts");
        let texts: toml::Value = toml::from_str(text).unwrap();
        assert_eq!(texts["leader"]["army-1"]["name"].as_str().unwrap(), "Игорь");
        assert_eq!(texts["leader"]["army-1"]["named"]["name"].as_str().unwrap(), "Игорь");
        assert_eq!(texts["named"]["2"]["name"].as_str().unwrap(), "Василий");
        assert_eq!(texts["named"]["3"]["name"].as_str().unwrap(), "Леон");
        let ext = v["ext"]["dtm"]["named_characters"].as_array().expect("named_characters");
        assert_eq!(ext.len(), 3);
        assert_eq!(ext[0]["unit"].as_integer().unwrap(), 12);
        assert_eq!(ext[0]["name"].as_str().unwrap(), "leader.army-1.named.name");
        assert_eq!(ext[1]["unit"].as_integer().unwrap(), 13);
        assert_eq!(ext[1]["name"].as_str().unwrap(), "named.2.name");
        assert_eq!(ext[2]["unit"].as_integer().unwrap(), 15);
        assert_eq!(ext[2]["name"].as_str().unwrap(), "named.3.name");
    }

    #[test]
    fn a_troop_slot_gap_writes_the_full_array_raw() {
        let imported = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let army = army2_toml(&imported);
        // The typed block carries a placeholder (the first troop): the checker sees it.
        assert_eq!(army["troops"][0]["unit"].as_str().unwrap(), "dt:swordsman");
        // The raw ext carries the full six-slot array, scenario order, stored levels.
        let troops = army["ext"]["dtm"]["troops"].as_array().expect("raw troops");
        assert_eq!(troops.len(), 6);
        assert_eq!(troops[0]["unit"].as_integer().unwrap(), 12);
        assert_eq!(troops[0]["level"].as_integer().unwrap(), 2);
        assert_eq!(troops[1]["unit"].as_integer().unwrap(), 0);
        assert_eq!(troops[2]["unit"].as_integer().unwrap(), 22);
        assert_eq!(troops[2]["level"].as_integer().unwrap(), 0);
    }

    #[test]
    fn an_inactive_patrolling_army_keeps_its_raw_fields() {
        let imported = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let army = &v["army"].as_array().expect("armies")[2];
        assert_eq!(army["model"].as_str().unwrap(), "inactive");
        let dtm = army["ext"]["dtm"].as_table().expect("raw ext");
        assert_eq!(dtm["behaviour"].as_integer().unwrap(), 2);
        assert_eq!(dtm["patrols"].as_integer().unwrap(), 2);
        assert_eq!(dtm["patrol_radius"].as_integer().unwrap(), 3);
        // inactive is the typed default of the model: no raw field.
        assert_eq!(dtm.get("inactive"), None);
    }

    #[test]
    fn a_non_named_model_is_typed_feudal_with_a_raw_override() {
        let imported = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let army = &v["army"].as_array().expect("armies")[3];
        assert_eq!(army["model"].as_str().unwrap(), "feudal");
        let dtm = army["ext"]["dtm"].as_table().expect("raw ext");
        assert_eq!(dtm["model"].as_integer().unwrap(), 3);
    }

    #[test]
    fn an_unknown_faction_and_ship_keep_typed_placeholders() {
        let imported = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let army = &v["army"].as_array().expect("armies")[4];
        assert_eq!(army["faction"].as_str().unwrap(), "enemy");
        assert!(army.get("ship").is_none());
        let dtm = army["ext"]["dtm"].as_table().expect("raw ext");
        assert_eq!(dtm["faction"].as_integer().unwrap(), 99);
        assert_eq!(dtm["ship"].as_integer().unwrap(), 5);
    }

    #[test]
    fn an_army_with_no_typed_leader_carries_its_leader_bytes_raw() {
        let imported = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let army = &v["army"].as_array().expect("armies")[4];
        assert_eq!(army.get("leader"), None);
        let dtm = army["ext"]["dtm"].as_table().expect("raw ext");
        assert_eq!(dtm["leader_unit"].as_integer().unwrap(), 14);
        assert_eq!(dtm["leader_level"].as_integer().unwrap(), 3);
        assert_eq!(dtm["leader_name"].as_str().unwrap(), "Лорд");
        assert_eq!(dtm["id"].as_integer().unwrap(), 9);
    }

    #[test]
    fn a_troop_with_no_alias_goes_raw_with_the_whole_array() {
        let mut scenario = armies_scenario();
        scenario.armies[0].troops[0] = crate::dt::dtm::Troop { unit: 200, level: 0, count: 2 };
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        let v: toml::Value = toml::from_str(map).unwrap();
        let army = &v["army"].as_array().expect("armies")[0];
        let dtm = army["ext"]["dtm"].as_table().expect("raw ext");
        let troops = dtm["troops"].as_array().expect("raw troops");
        assert_eq!(troops[0]["unit"].as_integer().unwrap(), 200);
        assert_eq!(troops[0]["level"].as_integer().unwrap(), 0);
        assert_eq!(troops[0]["count"].as_integer().unwrap(), 2);
    }

    /// The kept-raw promise of the armies section: the army stays, the typed block carries no
    /// `leader`, the raw ext carries the leader bytes and the named_character byte, and the
    /// army round-trips through the package.
    fn kept_raw_army(case_index: usize, slot: &str, mutate: impl FnOnce(&mut crate::dt::dtm::Army)) {
        let mut scenario = armies_scenario();
        let army = &mut scenario.armies[case_index];
        mutate(army);
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let drops: Vec<&Gap> = imported.gaps.iter().filter(|g| g.kind == "dropped" && g.path == format!("armies[{case_index}]")).collect();
        assert!(drops.is_empty(), "{:?}", imports_gaps_kinds(&imported));
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert!(map.contains("army-1"), "{map}");
        let v: toml::Value = toml::from_str(map).unwrap();
        let army_toml = &v["army"].as_array().expect("armies")[case_index];
        assert_eq!(army_toml.get("leader"), None, "{army_toml}");
        // The package compiles and the kept army equals the original byte for byte.
        let pkg = crate::pack::load::Package::parse(imported.files.clone()).0;
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        let skip = ["scenario_picture", "events[2].custom_picture"];
        let diff = diff(&scenario, &c.scenario, &skip);
        let army_diff: Vec<&String> = diff.iter().filter(|d| d.starts_with(&format!("armies[{case_index}]"))).collect();
        assert!(army_diff.is_empty(), "{slot}: {army_diff:?}");
    }

    #[test]
    fn a_named_character_outside_the_list_keeps_the_army_raw() {
        kept_raw_army(0, "outside", |a| a.named_character = 7);
    }

    #[test]
    fn a_leader_unit_without_an_alias_keeps_the_army_raw() {
        kept_raw_army(0, "no alias", |a| a.leader_unit = 200);
    }

    #[test]
    fn a_leader_level_of_255_keeps_the_army_raw() {
        kept_raw_army(0, "level 255", |a| a.leader_level = 255);
    }

    #[test]
    fn the_import_is_deterministic_for_the_armies() {
        let a = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        let b = super::import(&armies_scenario(), "demo", "demo.DTm").expect("import");
        assert_eq!(a.gaps, b.gaps);
        for p in a.files.paths() {
            assert_eq!(a.files.get(p), b.files.get(p), "file {p} differs");
        }
    }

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
        let event_raw = imported.gaps.iter().filter(|g| g.kind == "raw" && g.path.starts_with("events[")).count();
        assert_eq!(event_raw, 4, "one raw gap per event");
        assert!(md.contains(&format!("## raw ({raw_count})")));
        assert!(md.contains(&format!("## dropped ({dropped_count})")));
        assert!(md.contains("## license (1)"));
    }

    #[test]
    fn the_victory_is_typed_when_the_raw_event_matches_exactly() {
        let imported = super::import(&demo_scenario(), "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert!(map.contains("kind = \"defeat_army\""), "{map}");
        assert!(map.contains("army = \"army-1\""), "{map}");
        assert!(map.contains("message = \"demo.victory.message\""), "{map}");
        let texts = imported.files.text("texts/ru.toml").expect("texts");
        assert!(texts.contains("[demo.victory]"), "{texts}");
        assert!(texts.contains("Торг пал."), "{texts}");
        // The round trip is exact (the victory event compiled from the typed kind equals the
        // raw one; the map carries no extra event).
        let (scenario, pkg, _) = import_demo();
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        assert_eq!(c.scenario.events.len(), scenario.events.len());
        assert_eq!(c.scenario.events[0], scenario.events[0]);
    }

    #[test]
    fn a_victory_that_matches_no_typed_kind_is_written_dtm() {
        let mut scenario = demo_scenario();
        // Break the raw victory event so no typed candidate matches: an extra condition.
        scenario.events[0].conditions.gold = 42;
        let imported = super::import(&scenario, "demo", "demo.DTm").expect("import");
        let map = imported.files.text("maps/demo/map.toml").expect("map.toml");
        assert!(map.contains("kind = \"dtm\""), "{map}");
        let v: toml::Value = toml::from_str(map).unwrap();
        let victory = v["victory"].as_table().expect("victory");
        assert_eq!(victory.len(), 1, "{victory:?}");
        assert!(!victory.contains_key("army") && !victory.contains_key("message"), "{victory:?}");
        let pkg = crate::pack::load::Package::parse(imported.files.clone()).0;
        let report = check::check(&pkg);
        assert!(!report.has_errors(), "{}", report.to_text());
        let c = compile_demo(&pkg).unwrap_or_else(|r| panic!("{}", r.to_text()));
        // The custom pictures are dropped (the package carries no event pictures yet); everything else is exact.
        let mut dropped = scenario.clone();
        dropped.events[2].custom_picture = None;
        assert_eq!(c.scenario.events, dropped.events, "the raw events round-trip exactly");
    }
}
