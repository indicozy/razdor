//! The rules of a package's maps: `maps/<id>/map.toml` and `maps/<id>/terrain.png`. Called by
//! [`super::check::check`]. The checks need the terrain, so a map whose picture does not decode is
//! checked for its file only.
//!
//! The rules follow the engine: a cell is water (ships only, and a bridge or a ship may be on it),
//! land a unit walks, or blocked (lava, impassable swamp and snowdrifts, the deep sea for a walker).
//! A hero, an army without a ship, a town and a reach cell stand on land; an object does not stand
//! on water.

use std::collections::{BTreeMap, BTreeSet};

use super::compile::{self, ARMY_MODELS, BUILDING_NAMES, CLASSES, NAMED_LIMIT, OBJECT_KINDS, TROOP_SLOTS};
use super::diag::{ImportedWarnings, Report};
use super::load::{key_line, line_of, Package};
use super::map::{parse_date, MAP_PICTURE_LIGHT_MAX, MAP_PICTURE_MAX, PictureSpec, ArmySpec, BuildingSpec, MapEntry, ObjectSpec, TroopSpec, Victory};
use super::terrain::{self, Palette, Terrain, MAP_SIZES};
use crate::dt::dtm::Surface;
use crate::rules::map::{is_water, surface_minutes};
use crate::rules::world::footprint_cells;

/// Files a map folder holds.
const MAP_FILES: [&str; 3] = ["map.toml", "terrain.png", "events.dtm.toml"];
/// Cells a lantern's visibility may reach.
const MAX_RADIUS: u8 = 24;
/// Enemy armies `defeat_all` can count: one event checks two armies (`beaten_armies`).
pub const DEFEAT_ALL_LIMIT: usize = 2;

/// What a cell is for the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ground {
    /// Water: ships sail it, walkers do not.
    Water,
    /// Land a walker stands on.
    Land,
    /// Blocked: no one stands on it.
    Blocked,
}

fn ground(s: Surface) -> Ground {
    if is_water(s) {
        Ground::Water
    } else if surface_minutes(s).is_none() {
        Ground::Blocked
    } else {
        Ground::Land
    }
}

/// A hand-authored map fixes a rule violation; an imported map holds the original game's facts
/// (a tree on water, an empty army, a recruit over its max), so those rules become warnings.
fn err_or_warn(r: &mut Report, imported: bool, file: &str, line: Option<u32>, message: String, hint: &str) {
    if imported {
        r.warning_hint(file, line, message, hint);
    } else {
        r.error_hint(file, line, message, hint);
    }
}


/// One record of a rule that an imported map holds as-is, before it is turned into a warning.
/// `warning_for_hand` marks the rules that are warnings even for a hand-authored map.
struct Fact<'a> {
    phrase: &'static str,
    hint: &'static str,
    line: Option<u32>,
    place: &'a str,
    message: String,
    warning_for_hand: bool,
}

/// The rules whose records an imported map holds as-is: one grouped warning per map per kind,
/// instead of one per record. The hint and the first record's line are kept.
fn imported_warn(groups: &mut Option<ImportedWarnings>, r: &mut Report, imported: bool, file: &str, f: Fact<'_>) {
    if imported {
        groups.as_mut().expect("imported warnings are gathered").record(f.phrase, f.hint, f.line, f.place, f.message);
    } else if f.warning_for_hand {
        r.warning_hint(file, f.line, f.message, f.hint);
    } else {
        r.error_hint(file, f.line, f.message, f.hint);
    }
}

/// The line of a `[table]` header (`[terrain_palette]`), or of the first `key =` line.
fn table_line(text: &str, table: &str) -> Option<u32> {
    text.lines().position(|l| l.trim() == format!("[{table}]")).map(|i| i as u32 + 1)
}

/// The rules of every map of the package, and the folders' files.
pub(super) fn check_maps(pkg: &Package, r: &mut Report) {
    let mut folders: BTreeSet<&str> = BTreeSet::new();
    for path in pkg.files.paths() {
        let Some(rest) = path.strip_prefix("maps/") else { continue };
        let Some((id, file)) = rest.split_once('/') else { continue };
        folders.insert(id);
        if file.contains('/') {
            r.warning_hint(path, None, format!("not read: a map folder holds {} only", MAP_FILES.join(", ")), "move the file or remove it");
        } else if !MAP_FILES.contains(&file) && !super::load::is_game_file(path) {
            r.warning_hint(path, None, format!("not read: a map folder holds {} only", MAP_FILES.join(" and ")), "move the file or remove it");
        }
    }
    for id in &folders {
        if !pkg.maps.contains_key(*id) {
            r.error_hint(&format!("maps/{id}"), None, "the map has no map.toml", format!("add maps/{id}/map.toml and maps/{id}/terrain.png"));
        }
    }
    let imported = pkg.manifest.as_ref().and_then(|m| m.imported_from.as_deref()).is_some();
    for entry in pkg.maps.values() {
        if imported && entry.events.is_some() {
            r.warning_hint(&entry.file, None, "carries raw events from an import: the file `events.dtm.toml` is read as-is", "keep it, or replace the map with a hand-written one");
        }
        check_map(pkg, entry, r);
    }
}

/// A map's music: a path under `music/` inside the package (M003), present, an Ogg file (M004). A
/// later check stops at the first problem with the file.
pub(super) fn check_music(pkg: &Package, file: &str, line: Option<u32>, path: &str, r: &mut Report) {
    let inside = path.starts_with("music/") && std::path::Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    if !inside {
        r.error_at("M003", file, line, Some("music"), format!("music `{path}` is not a path under music/"), Some("write a path such as music/theme.ogg".to_string()));
        return;
    }
    match pkg.files.get(path) {
        None => r.error_at("M003", file, line, Some("music"), format!("music `{path}` is not in the package"), Some("add the Ogg file at that path, or fix the name".to_string())),
        Some(bytes) if !bytes.starts_with(b"OggS") => r.error_at("M004", file, line, Some("music"), format!("music `{path}` is not an Ogg file"), Some("save the music as an Ogg Vorbis file".to_string())),
        Some(_) => {}
    }
}

/// A picture standing on the map: a PNG inside the package of at most [`MAP_PICTURE_MAX`] pixels a side (M005),
/// its flags declared as true/false variables (M006).
fn check_map_picture(pkg: &Package, file: &str, line: Option<u32>, p: &PictureSpec, r: &mut Report) {
    let path = p.picture.as_str();
    let inside = !path.is_empty() && std::path::Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    let problem = match pkg.files.get(path) {
        _ if !inside => Some(format!("picture `{path}` is not a path inside the package")),
        None => Some(format!("picture `{path}` is not in the package")),
        Some(bytes) => match png::Decoder::new(std::io::Cursor::new(bytes)).read_info() {
            Err(e) => Some(format!("picture `{path}` is not a PNG ({e})")),
            Ok(png) => {
                let (w, h) = (png.info().width, png.info().height);
                (w > MAP_PICTURE_MAX || h > MAP_PICTURE_MAX).then(|| format!("picture `{path}` is {w} by {h} pixels: {MAP_PICTURE_MAX} a side at most"))
            }
        },
    };
    if let Some(message) = problem {
        r.error_at("M005", file, line, Some("picture"), message, Some(format!("add a PNG of at most {MAP_PICTURE_MAX} by {MAP_PICTURE_MAX} pixels at that path, or fix the name")));
    }
    for (key, flag) in [("if_true", &p.if_true), ("if_false", &p.if_false)] {
        let Some(flag) = flag else { continue };
        if !pkg.vars.iter().any(|v| v.value.name == *flag && v.value.kind == super::triggers::VarKind::Bool) {
            r.error_at("M006", file, line, Some(key), format!("`{flag}` is not a true/false variable of the story"), Some("declare it in [vars], such as `lit = false`".to_string()));
        }
    }
}

/// A look's hour (0 to `max` inclusive) or snow (0 to 1): a value out of range or not a number is M007.
fn check_look_value(file: &str, line: Option<u32>, key: &str, value: Option<f32>, max: f32, r: &mut Report) {
    let Some(v) = value else { return };
    if !(0.0..=max).contains(&v) {
        r.error_at("M007", file, line, Some(key), format!("{key} {v} is not between 0 and {max}"), Some(format!("write a {key} from 0 to {max}")));
    }
}

fn check_map(pkg: &Package, entry: &MapEntry, r: &mut Report) {
    let Some(m) = &entry.spec else { return };
    let file = entry.file.as_str();
    let text = pkg.files.text(file).unwrap_or("");
    let line = |key: &str| key_line(text, key);
    if let Some(path) = &m.music {
        check_music(pkg, file, line("music"), path, r);
    }
    let at = |span: usize| Some(line_of(text, span));
    let units = compile::unit_ids(pkg);
    let png_path = format!("maps/{}/terrain.png", entry.id);
    // A package that came from the importer holds the original game's facts: its rules that a
    // hand-authored map is expected to fix are warnings, not errors. The marker is the manifest's
    // `imported_from`, not the presence of raw .DTm data: a hand-written map may not carry any.
    let imported = pkg.manifest.as_ref().and_then(|m| m.imported_from.as_deref()).is_some();
    // The warnings of an imported map, gathered by rule kind: one line per kind per map.
    let mut groups = imported.then(|| ImportedWarnings::new(&entry.id));
    if !imported {
        let has_raw = entry.events.is_some()
            || m.ext.is_some()
            || m.hero.ext.is_some()
            || m.object.iter().any(|o| o.get_ref().ext.is_some())
            || m.point.iter().any(|p| p.get_ref().ext.is_some())
            || m.building.iter().any(|b| b.get_ref().ext.is_some())
            || m.army.iter().any(|a| a.get_ref().ext.is_some());
        if has_raw {
            r.error_hint(file, None, "only imported packages may carry raw .DTm data", "add `imported_from = \"<source file name>\"` to package.toml (the importer does), or drop the raw data");
        }
    }

    // The terrain and its palette.
    let palette = match Palette::with_overrides(&m.terrain_palette) {
        Ok(p) => Some(p),
        Err(e) => {
            r.error_hint(file, table_line(text, "terrain_palette"), e, "the kinds are the palette's names, the colours #rrggbb");
            None
        }
    };
    let terrain: Option<Terrain> = match (pkg.files.get(&png_path), &palette) {
        (None, _) => {
            r.error_hint(&png_path, None, "terrain.png is missing", "paint the map's terrain: one colour per terrain kind (docs/reference/rzpack-format.md)");
            None
        }
        (Some(bytes), Some(p)) => match terrain::decode(bytes, p) {
            Ok(t) => Some(t),
            Err(problems) => {
                for p in problems {
                    r.error_hint(&png_path, None, p.message, p.hint);
                }
                None
            }
        },
        (Some(_), None) => None,
    };
    let (w, h) = terrain.as_ref().map_or((MAP_SIZES[0], MAP_SIZES[0]), |t| (t.width, t.height));
    let inside = |c: &[u32; 2]| c[0] < w && c[1] < h;
    let at_cell = |c: &[u32; 2]| terrain.as_ref().map(|t| Surface::from_code(t.cells[(c[1] * t.width + c[0]) as usize]).unwrap_or(Surface::DeepSea));
    let bad_cell = |r: &mut Report, what: &str, c: &[u32; 2], span: usize| {
        if !inside(c) {
            r.error_hint(file, at(span), format!("{what} at ({}, {}) is outside the map ({w}×{h})", c[0], c[1]), "cells count from 0 at the top left");
            return true;
        }
        false
    };

    // The dates and the relations.
    if let Err(e) = parse_date(&m.start_date) {
        r.error_hint(file, line("start_date"), e, "write the start as YYYY-MM-DD");
    }
    if m.relations.iter().flatten().any(|v| !(-3..=3).contains(v)) {
        r.error_hint(file, line("relations"), "a relation is outside −3..3", "use whole numbers from -3 to 3");
    }

    // The texts are checked with the others (`check::check_text_keys`, `text_keys`).

    // The hero.
    let hero_line = table_line(text, "hero");
    if !bad_cell(r, "the hero's start", &m.hero.cell, text.find("[hero]").unwrap_or(0)) {
        if let Some(s) = at_cell(&m.hero.cell) {
            if ground(s) != Ground::Land {
                err_or_warn(r, imported, file, hero_line, format!("the hero starts on {} (no walking there)", terrain::surface_name(s)), "start him on land");
            }
        }
    }
    if m.hero.classes.is_empty() {
        r.error_hint(file, table_line(text, "hero"), "the hero is offered no class", "list one or more of: knight, archmage, ranger");
    }
    let mut classes = BTreeSet::new();
    for c in &m.hero.classes {
        if !CLASSES.contains(&c.as_str()) {
            r.error_hint(file, table_line(text, "hero"), format!("hero class `{c}` is unknown"), "use knight, archmage or ranger");
        } else if !classes.insert(c) {
            r.error(file, table_line(text, "hero"), format!("hero class `{c}` is listed twice"));
        }
    }
    check_troops(&m.hero.troops, &units, file, table_line(text, "hero"), "the hero", r);

    // Objects.
    for o in &m.object {
        let span = o.span().start;
        let o: &ObjectSpec = o.get_ref();
        if let Some(kind) = &o.kind {
            if !OBJECT_KINDS.iter().any(|k| k.0 == kind) {
                r.error_hint(file, at(span), format!("object kind `{kind}` is unknown"), format!("use one of: {}", OBJECT_KINDS.map(|k| k.0).join(", ")));
                continue;
            }
            if o.ext.is_some() {
                r.error_hint(file, at(span), "object.ext.dtm is only for a raw object", "drop the ext.dtm table (or write the object raw)");
                continue;
            }
        } else {
            // A raw object: only `ext.dtm` (class) and the sprite, no typed kind.
            let class_ok = o.ext.as_ref()
                .and_then(|e| e.get("dtm"))
                .and_then(|t| t.as_table())
                .filter(|t| t.len() == 1 && t.contains_key("class"))
                .and_then(|t| t.get("class"))
                .and_then(|v| v.as_integer())
                .is_some_and(|n| (0..=255).contains(&n));
            if !class_ok {
                r.error_hint(file, at(span), "a raw object needs `object.ext.dtm` with `class` (0..255)", "an object kept raw writes class = <n> under object.ext.dtm.dtm");
            }
            if o.sprite.is_none() {
                r.error_hint(file, at(span), "a raw object needs a sprite", "write `sprite = <n>` — the dt's picture id");
            }
        }
        if bad_cell(r, "an object", &o.cell, span) {
            continue;
        }
        if at_cell(&o.cell).is_some_and(|s| ground(s) == Ground::Water) {
            imported_warn(&mut groups, r, imported, file, Fact { phrase: "objects stand on water", hint: "trees and hills stand on land: move it", line: at(span), place: &format!("({}, {})", o.cell[0], o.cell[1]), message: format!("an object on water at ({}, {})", o.cell[0], o.cell[1]), warning_for_hand: false });
        }
    }

    // Buildings.
    let mut building_ids: BTreeMap<&str, usize> = BTreeMap::new();
    // Every footprint cell and the building that covers it (`rules::world`: a building covers
    // `size` cells up and left of its cell, one more row above when wider than tall).
    let mut covered: BTreeMap<(i32, i32), &str> = BTreeMap::new();
    for (i, b) in m.building.iter().enumerate() {
        let span = b.span().start;
        let b: &BuildingSpec = b.get_ref();
        if building_ids.insert(&b.id, i).is_some() {
            r.error_hint(file, at(span), format!("building id `{}` is listed twice", b.id), "give each building its own id");
        }
        if !BUILDING_NAMES.contains(&b.kind.as_str()) {
            r.error_hint(file, at(span), format!("building type `{}` is unknown", b.kind), format!("use one of: {}", BUILDING_NAMES.join(", ")));
        }
        if let Some(picture) = b.picture.filter(|p| !compile::building_picture_exists(*p)) {
            r.error_hint(file, at(span), format!("building `{}`: picture {} {} does not exist", b.id, picture[0], picture[1]), "a picture is [type, variant]: type 1 to 14, variant from 0 (the counts are in compile::BUILDING_PICTURES)");
        }
        if compile::faction_code(&b.faction).is_none() {
            r.error_hint(file, at(span), format!("building `{}`: faction `{}` is unknown", b.id, b.faction), "use player, ally, neighbour or enemy");
        }
        if bad_cell(r, &format!("building `{}`", b.id), &b.cell, span) {
            continue;
        }
        let (fw, fh) = compile::footprint_of(b);
        if !(1..=MAX_FOOTPRINT).contains(&fw) || !(1..=MAX_FOOTPRINT).contains(&fh) {
            r.error_hint(file, at(span), format!("building `{}`: size {fw}×{fh} is outside 1 to {MAX_FOOTPRINT}", b.id), format!("a footprint is 1 to {MAX_FOOTPRINT} cells a side: size = [width, height]"));
        } else {
            let anchor = (b.cell[0] as i32, b.cell[1] as i32);
            for t in footprint_cells(anchor, (fw as i32, fh as i32)) {
                if t.0 < 0 || t.1 < 0 {
                    r.error_hint(file, at(span), format!("building `{}`: its footprint goes past the top or left edge", b.id), "move the building's cell down or right, or make it smaller");
                    break;
                }
                // The engine paves every footprint cell (`rules::world`): a cell of water or of
                // blocked ground under a footprint would become a road.
                // (The cells are at or up and left of the anchor, which is on the map.)
                let on_bad_ground = at_cell(&[t.0 as u32, t.1 as u32]).map(ground).is_some_and(|g| matches!(g, Ground::Water | Ground::Blocked));
                if on_bad_ground && !matches!(b.kind.as_str(), "stone_bridge" | "wooden_bridge") {
                    imported_warn(&mut groups, r, imported, file, Fact { phrase: "buildings' footprints cover water or blocked ground", hint: "the cell would be paved into a road: make the footprint smaller or move the building", line: at(span), place: &format!("({}, {})", t.0, t.1), message: format!("building `{}`: its footprint covers water or blocked ground at ({}, {})", b.id, t.0, t.1), warning_for_hand: true });
                }
                if let Some(other) = covered.insert(t, &b.id) {
                    if other != b.id {
                        imported_warn(&mut groups, r, imported, file, Fact { phrase: "buildings overlap", hint: "one building per cell: move one of them or make it smaller", line: at(span), place: &format!("({}, {})", t.0, t.1), message: format!("building `{}` overlaps building `{other}` at ({}, {})", b.id, t.0, t.1), warning_for_hand: false });
                    }
                }
            }
        }
        let bridge = matches!(b.kind.as_str(), "stone_bridge" | "wooden_bridge");
        match at_cell(&b.cell).map(ground) {
            Some(Ground::Water) if !bridge => imported_warn(&mut groups, r, imported, file, Fact { phrase: "buildings stand on water", hint: "only bridges stand on water: move the building onto land", line: at(span), place: &format!("({}, {})", b.cell[0], b.cell[1]), message: format!("building `{}` stands on water", b.id), warning_for_hand: false }),
            Some(Ground::Blocked) => imported_warn(&mut groups, r, imported, file, Fact { phrase: "buildings stand on blocked ground", hint: "a building needs ground a walker can stand on", line: at(span), place: &format!("({}, {})", b.cell[0], b.cell[1]), message: format!("building `{}` stands on blocked ground", b.id), warning_for_hand: false }),
            _ => {}
        }
        check_troops(&b.garrison, &units, file, at(span), &format!("building `{}`", b.id), r);
        if b.recruit.len() > TROOP_SLOTS {
            r.error_hint(file, at(span), format!("building `{}` recruits {} kinds: six at most", b.id, b.recruit.len()), "keep six recruit slots");
        }
        for rec in &b.recruit {
            if let Err(e) = compile::unit_of(&rec.unit, &units) {
                r.error_hint(file, at(span), format!("building `{}`: recruit: {e}", b.id), "name a dt: unit or a unit of this package");
            }
            if rec.start > rec.max {
                err_or_warn(r, imported, file, at(span), format!("building `{}`: recruit `{}` starts with {} and holds {} at most", b.id, rec.unit, rec.start, rec.max), "the stock at the start is at most the maximum");
            }
        }
    }

    // The footprints: the hero's start and the objects stay off them (an object inside a footprint
    // is drawn over the building; the armies and the lanterns are checked with their own).
    let covering = |c: &[u32; 2]| covered.get(&(c[0] as i32, c[1] as i32)).copied();
    if let Some(b) = covering(&m.hero.cell) {
        err_or_warn(r, imported, file, table_line(text, "hero"), format!("the hero starts inside building `{b}`'s footprint"), "start him on a cell no building covers");
    }
    for o in &m.object {
        let span = o.span().start;
        let o: &ObjectSpec = o.get_ref();
        if let Some(b) = covering(&o.cell) {
            imported_warn(&mut groups, r, imported, file, Fact { phrase: "objects stand inside buildings' footprints", hint: "it is drawn over the building: move it off the footprint", line: at(span), place: &format!("({}, {})", o.cell[0], o.cell[1]), message: format!("an object at ({}, {}) is inside building `{b}`'s footprint", o.cell[0], o.cell[1]), warning_for_hand: true });
        }
    }

    // Armies.
    let mut army_ids: BTreeMap<&str, usize> = BTreeMap::new();
    // Each army with its line and whether it stands on or next to a building (the greeters' lint).
    let mut sites: Vec<(&str, Option<u32>, bool)> = Vec::new();
    let mut named = 0usize;
    if m.army.len() > 255 {
        r.error_hint(file, None, format!("{} armies: a map holds 255 at most", m.army.len()), "an army is one byte in the file");
    }
    for (i, a) in m.army.iter().enumerate() {
        let span = a.span().start;
        let a: &ArmySpec = a.get_ref();
        if army_ids.insert(&a.id, i).is_some() {
            r.error_hint(file, at(span), format!("army id `{}` is listed twice", a.id), "give each army its own id");
        }
        let faction = compile::faction_code(&a.faction);
        if faction.is_none() {
            r.error_hint(file, at(span), format!("army `{}`: faction `{}` is unknown", a.id, a.faction), "use player, ally, neighbour or enemy");
        }
        if faction == Some(1) {
            imported_warn(&mut groups, r, imported, file, Fact { phrase: "armies are the player's", hint: "the hero is the player's army: a player army is not a map army", line: at(span), place: &format!("({}, {})", a.cell[0], a.cell[1]), message: format!("army `{}` is the player's", a.id), warning_for_hand: false });
        }
        if !ARMY_MODELS.iter().any(|m| m.0 == a.model) {
            r.error_hint(file, at(span), format!("army `{}`: model `{}` is unknown", a.id, a.model), format!("use one of: {}", ARMY_MODELS.map(|m| m.0).join(", ")));
        }
        let ship = a.ship.as_deref().unwrap_or("none");
        if compile::ship_code(ship).is_none() {
            r.error_hint(file, at(span), format!("army `{}`: ship `{ship}` is unknown", a.id), "use none, hero, pirate or merchant");
        }
        if a.troops.is_empty() {
            imported_warn(&mut groups, r, imported, file, Fact { phrase: "armies have no troops", hint: "give it one to six troop slots", line: at(span), place: &format!("({}, {})", a.cell[0], a.cell[1]), message: format!("army `{}` has no troops", a.id), warning_for_hand: false });
        }
        check_troops(&a.troops, &units, file, at(span), &format!("army `{}`", a.id), r);
        if let Some(l) = &a.leader {
            named += 1;
            if let Err(e) = compile::unit_of(&l.unit, &units) {
                r.error_hint(file, at(span), format!("army `{}`: leader: {e}", a.id), "name a dt: unit or a unit of this package");
            }
            if l.level == 0 {
                r.error_hint(file, at(span), format!("army `{}`: leader level 0", a.id), "levels start at 1");
            }
        }
        if bad_cell(r, &format!("army `{}`", a.id), &a.cell, span) {
            continue;
        }
        if let Some(b) = covering(&a.cell) {
            imported_warn(&mut groups, r, imported, file, Fact { phrase: "armies stand inside buildings' footprints", hint: "move it onto a cell no building covers", line: at(span), place: &format!("({}, {})", a.cell[0], a.cell[1]), message: format!("army `{}` stands inside building `{b}`'s footprint", a.id), warning_for_hand: false });
        }
        let (ax, ay) = (a.cell[0] as i32, a.cell[1] as i32);
        let near_building = (-1..=1).any(|dx| (-1..=1).any(|dy| covered.contains_key(&(ax + dx, ay + dy))));
        sites.push((a.id.as_str(), at(span), near_building));
        let ships = ship != "none";
        match at_cell(&a.cell).map(ground) {
            Some(Ground::Water) if !ships => err_or_warn(
                r, imported, file, at(span), format!("army `{}` stands on water without a ship", a.id),
                "set ship = \"pirate\" (or hero, merchant), or move it onto land",
            ),
            Some(g) if ships && g != Ground::Water => err_or_warn(r, imported, file, at(span), format!("army `{}` has a ship but stands on land", a.id), "a ship sails water: move it or drop the ship"),
            Some(Ground::Blocked) => err_or_warn(r, imported, file, at(span), format!("army `{}` stands on blocked ground", a.id), "move it onto ground a walker can stand on"),
            _ => {}
        }
    }
    if named > NAMED_LIMIT {
        r.error_hint(file, None, format!("{named} named leaders: a scenario holds {NAMED_LIMIT} at most"), "keep up to 32 named characters");
    }

    // Pictures.
    for p in &m.picture {
        let span = p.span().start;
        bad_cell(r, "a picture", &p.get_ref().cell, span);
        check_map_picture(pkg, file, at(span), p.get_ref(), r);
        if !(0.0..=MAP_PICTURE_LIGHT_MAX).contains(&p.get_ref().light) {
            r.error_at("M007", file, at(span), Some("light"), format!("light {} is not between 0 and {MAP_PICTURE_LIGHT_MAX} cells", p.get_ref().light), Some("write a light from 0 to 8, in cells".to_string()));
        }
    }
    // The map's look (`[look]`).
    if let Some(look) = &m.look {
        check_look_value(file, None, "hour", look.hour, 24.0, r);
        check_look_value(file, None, "snow", look.snow, 1.0, r);
        for a in &look.at {
            let (line, a) = (at(a.span().start), a.get_ref());
            check_look_value(file, line, "hour", a.hour, 24.0, r);
            check_look_value(file, line, "snow", a.snow, 1.0, r);
            for (key, flag) in [("if_true", &a.if_true), ("if_false", &a.if_false)] {
                let Some(flag) = flag else { continue };
                if !pkg.vars.iter().any(|v| v.value.name == *flag && v.value.kind == super::triggers::VarKind::Bool) {
                    r.error_at("M008", file, line, Some(key), format!("`{flag}` is not a true/false variable of the story"), Some("declare it in [vars], such as `lit = false`".to_string()));
                }
            }
        }
    }

    // Points.
    for p in &m.point {
        let span = p.span().start;
        let p = p.get_ref();
        if p.radius > MAX_RADIUS {
            err_or_warn(r, imported, file, at(span), format!("a lantern's radius is {} cells: 24 at most", p.radius), "use a radius from 0 to 24");
        }
        if bad_cell(r, "a lantern", &p.cell, span) {
            continue;
        }
        if let Some(b) = covering(&p.cell) {
            imported_warn(&mut groups, r, imported, file, Fact { phrase: "lanterns stand inside buildings' footprints", hint: "move it onto a cell no building covers", line: at(span), place: &format!("({}, {})", p.cell[0], p.cell[1]), message: format!("a lantern stands inside building `{b}`'s footprint"), warning_for_hand: false });
        }
    }

    // The victory.
    let vspan = m.victory.span().start;
    let v: &Victory = m.victory.get_ref();
    let vline = at(vspan);
    match v {
        Victory::DefeatAll { .. } => {
            let enemies = m.army.iter().filter(|a| a.get_ref().faction == "enemy").count();
            if enemies == 0 {
                r.error_hint(file, vline, "defeat_all: the map has no enemy army to beat", "add an army with faction = \"enemy\", or use another victory");
            } else if enemies > DEFEAT_ALL_LIMIT {
                r.error_hint(
                    file,
                    vline,
                    format!("defeat_all counts {enemies} enemy armies: at most {DEFEAT_ALL_LIMIT} in this slice (one event checks two armies)"),
                    "use defeat_army for the armies that matter, or keep two enemy armies",
                );
            }
        }
        Victory::DefeatArmy { army, .. } => {
            if !army_ids.contains_key(army.as_str()) {
                r.error_hint(file, vline, format!("victory: no army `{army}`"), format!("the armies are: {}", army_ids.keys().copied().collect::<Vec<_>>().join(", ")));
            }
        }
        Victory::Capture { building, .. } => match building_ids.get(building.as_str()) {
            None => r.error_hint(file, vline, format!("victory: no building `{building}`"), "name a building's id from [[building]]"),
            Some(&i) => {
                if m.building[i].get_ref().faction == "player" {
                    err_or_warn(r, imported, file, vline, format!("capture: `{building}` is the player's from the start"), "a building the player holds at the start is already won: choose another or change its faction");
                }
            }
        },
        Victory::Reach { cell, .. } => {
            if !bad_cell(r, "the reach cell", cell, vspan) && at_cell(cell).is_some_and(|s| ground(s) != Ground::Land) {
                r.error_hint(file, vline, "reach: the cell is not land a walker can stand on", "choose a cell on land");
            }
        }
        Victory::Dtm => {
            if entry.events.is_none() {
                r.error_hint(file, vline, "victory: kind = \"dtm\" needs `events.dtm.toml` in the map folder", "add the events file, or use a typed victory kind");
            }
        }
    }

    super::triggers::check_greeters(pkg, &entry.id, &sites, file, r);
    // The package's triggers and dialogs that apply to this map name its armies and buildings, and
    // their cells lie inside it: the map's size is known only now (`triggers::check_map_refs`).
    if let Some(t) = &terrain {
        let armies: BTreeSet<String> = army_ids.keys().map(|k| k.to_string()).collect();
        let buildings: BTreeSet<String> = building_ids.keys().map(|k| k.to_string()).collect();
        super::triggers::check_map_refs(pkg, &entry.id, (t.width, t.height), &armies, &buildings, r);
        // Walking: every named cell the hero's start reaches on foot (`reach`).
        super::reach::check_map(&pkg.files, &entry.id, t, r, groups.as_mut());
    }
    if let Some(mut groups) = groups.take() {
        groups.flush(file, r);
    }
}

/// The widest or tallest footprint a building may have: the original towns' 9×9 (the most common
/// town size in the install's maps) is the largest default.
pub const MAX_FOOTPRINT: u32 = 9;

/// Troop slots: at most six, each with a unit reference and a count; a hero class cannot be a
/// troop (the engine skips unit ids 1–3 in troop slots).
fn check_troops(list: &[TroopSpec], units: &BTreeMap<&str, u32>, file: &str, line: Option<u32>, who: &str, r: &mut Report) {
    if list.len() > TROOP_SLOTS {
        r.error_hint(file, line, format!("{who} has {} troop slots: six at most", list.len()), "merge the kinds into six slots");
    }
    for t in list {
        match compile::unit_of(&t.unit, units) {
            Err(e) => r.error_hint(file, line, format!("{who}: troop `{}`: {e}", t.unit), "name a dt: unit or a unit of this package"),
            Ok(id) if (1..=3).contains(&id) => {
                r.error_hint(file, line, format!("{who}: troop `{}` is a hero class", t.unit), "hero classes are not troops: use a unit such as dt:swordsman")
            }
            Ok(_) => {}
        }
        if t.level == 0 {
            r.error_hint(file, line, format!("{who}: troop `{}` has level 0", t.unit), "levels start at 1 (the first level the game shows)");
        }
        if t.count == 0 {
            r.error_hint(file, line, format!("{who}: troop `{}` has count 0", t.unit), "a slot with no units is left out");
        }
    }
}

/// The text keys of the maps: the map's title and description, the buildings' and armies' names
/// and descriptions, the named leaders' names and the victory messages. As `(key, file, line)`.
pub(super) fn text_keys(pkg: &Package) -> Vec<(String, String, Option<u32>)> {
    let mut out = Vec::new();
    for entry in pkg.maps.values() {
        let Some(m) = &entry.spec else { continue };
        let file = entry.file.clone();
        let text = pkg.files.text(&file).unwrap_or("");
        let mut push = |key: &str, line: Option<u32>| out.push((key.to_string(), file.clone(), line));
        push(&m.title, key_line(text, "title"));
        if let Some(d) = &m.description {
            push(d, key_line(text, "description"));
        }
        for b in &m.building {
            let l = Some(line_of(text, b.span().start));
            push(&b.get_ref().name, l);
            if let Some(d) = &b.get_ref().description {
                push(d, l);
            }
        }
        for a in &m.army {
            let l = Some(line_of(text, a.span().start));
            push(&a.get_ref().name, l);
            if let Some(leader) = &a.get_ref().leader {
                push(&leader.name, l);
            }
        }
        if let Some(message) = m.victory.get_ref().message() {
            push(message, Some(line_of(text, m.victory.span().start)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::files::Files;
    use crate::pack::terrain::{encode_rgb, DEFAULT_PALETTE};
    use crate::pack::Severity;

    /// Texts for every key the test map uses.
    const TEXTS: &str = "[map]\ntitle = \"Map\"\n[town]\nname = \"Town\"\n[army]\nname = \"Army\"\n[leader]\nname = \"Leader\"\n[win]\nmessage = \"Won\"\n";

    fn map_toml(extra: &str) -> String {
        format!(
            "title = \"map.title\"\nstart_date = \"1300-04-01\"\nrelations = [[3,3,0,-3],[3,3,0,-3],[0,0,3,-2],[-3,-3,-2,3]]\n\n[hero]\ncell = [5, 5]\nclasses = [\"knight\"]\ngold = 100\n\n{extra}"
        )
    }

    fn grass_png(w: u32, h: u32) -> Vec<u8> {
        encode_rgb(w, h, |_, _| DEFAULT_PALETTE[6].1)
    }

    fn pkg(map: &str, png: Vec<u8>) -> Package {
        let mut f = Files::default();
        f.insert("package.toml", "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"map.title\"\nauthor = \"A\"\nlicense = \"MIT\"\n");
        f.insert("texts/en.toml", TEXTS);
        f.insert("maps/m1/map.toml", map);
        f.insert("maps/m1/terrain.png", png);
        Package::parse(f).0
    }

    fn imported_pkg(map: &str, png: Vec<u8>, extra: &[(&str, &str)]) -> Package {
        let mut f = Files::default();
        f.insert("package.toml", "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"map.title\"\nauthor = \"A\"\nlicense = \"MIT\"\nimported_from = \"demo.DTm\"\n");
        f.insert("texts/en.toml", TEXTS);
        f.insert("maps/m1/map.toml", map);
        f.insert("maps/m1/terrain.png", png);
        for (path, text) in extra {
            f.insert(path, *text);
        }
        Package::parse(f).0
    }

    fn errors(r: &Report) -> Vec<String> {
        r.diagnostics.iter().filter(|d| d.severity == Severity::Error).map(|d| d.message.clone()).collect()
    }

    #[test]
    fn defeat_all_needs_an_enemy() {
        let p = pkg(&map_toml("[victory]\nkind = \"defeat_all\"\n"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("no enemy army")), "{}", r.to_text());
    }

    #[test]
    fn a_map_with_a_reach_victory_and_a_plain_hero_is_clean() {
        let p = pkg(&map_toml("[victory]\nkind = \"reach\"\ncell = [20, 20]\n"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(r.diagnostics.is_empty(), "{}", r.to_text());
    }

    #[test]
    fn a_cell_outside_the_map_is_an_error() {
        let extra = "[victory]\nkind = \"reach\"\ncell = [50, 1]\n";
        let p = pkg(&map_toml(extra), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("outside the map")), "{}", r.to_text());
    }

    #[test]
    fn a_footprint_is_one_to_nine_cells_and_stays_apart() {
        let extra = "[[building]]\nid = \"a\"\ntype = \"village\"\nname = \"town.name\"\ncell = [20, 20]\nfaction = \"neighbour\"\nsize = [10, 2]\n\n\
            [[building]]\nid = \"b\"\ntype = \"fort\"\nname = \"town.name\"\ncell = [3, 3]\nfaction = \"neighbour\"\n\n\
            [[building]]\nid = \"c\"\ntype = \"tavern\"\nname = \"town.name\"\ncell = [4, 4]\nfaction = \"neighbour\"\n\n\
            [[building]]\nid = \"d\"\ntype = \"village\"\nname = \"town.name\"\ncell = [1, 1]\nfaction = \"neighbour\"\n\n\
            [victory]\nkind = \"reach\"\ncell = [45, 45]\n";
        let p = pkg(&map_toml(extra), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        let errs = errors(&r);
        assert!(errs.iter().any(|m| m.contains("size 10×2 is outside 1 to 9")), "{}", r.to_text());
        assert!(errs.iter().any(|m| m.contains("building `c` overlaps building `b` at (3, 3)")), "{}", r.to_text());
        assert!(errs.iter().any(|m| m.contains("building `d`: its footprint goes past the top or left edge")), "{}", r.to_text());
    }

    #[test]
    fn the_hero_and_the_armies_stay_off_the_footprints() {
        let extra = "[[building]]\nid = \"v\"\ntype = \"village\"\nname = \"town.name\"\ncell = [9, 9]\nfaction = \"neighbour\"\n\n\
            [[army]]\nid = \"e\"\nname = \"army.name\"\ncell = [7, 7]\nfaction = \"enemy\"\nmodel = \"bandits\"\ntroops = [{ unit = \"dt:bandit\", count = 2 }]\n\n\
            [[point]]\ncell = [8, 8]\nradius = 1\n\n\
            [[object]]\nkind = \"trees\"\ncell = [6, 6]\n\n[victory]\nkind = \"defeat_all\"\n";
        let p = pkg(&map_toml(extra).replace("cell = [5, 5]", "cell = [7, 8]"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        let errs = errors(&r);
        assert!(errs.iter().any(|m| m.contains("the hero starts inside building `v`")), "{}", r.to_text());
        assert!(errs.iter().any(|m| m.contains("army `e` stands inside building `v`")), "{}", r.to_text());
        assert!(errs.iter().any(|m| m.contains("a lantern stands inside building `v`")), "{}", r.to_text());
        assert!(r.diagnostics.iter().any(|d| d.message.contains("object at (6, 6)") && d.message.contains("footprint")), "{}", r.to_text());
    }

    #[test]
    fn an_object_on_water_is_an_error_with_its_line() {
        let blue = DEFAULT_PALETTE[1].1;
        let png = encode_rgb(50, 50, |x, _| if x == 3 { blue } else { DEFAULT_PALETTE[6].1 });
        let extra = "[[object]]\nkind = \"trees\"\ncell = [3, 4]\n\n[victory]\nkind = \"defeat_all\"\n";
        let p = pkg(&map_toml(extra), png);
        let mut r = Report::default();
        check_maps(&p, &mut r);
        let d = r.diagnostics.iter().find(|d| d.message.contains("on water")).expect("reported");
        assert_eq!(d.line, Some(10), "the object's table line");
    }

    #[test]
    fn a_building_picture_that_does_not_exist_is_an_error() {
        let extra = "[[building]]\nid = \"a\"\ntype = \"village\"\nname = \"town.name\"\ncell = [18, 18]\npicture = [5, 1]\nfaction = \"neighbour\"\n\n\
            [[building]]\nid = \"b\"\ntype = \"village\"\nname = \"town.name\"\ncell = [9, 9]\npicture = [5, 0]\nfaction = \"neighbour\"\n\n\
            [victory]\nkind = \"defeat_all\"\n";
        let p = pkg(&map_toml(extra), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        let errs = errors(&r);
        assert!(errs.iter().any(|m| m.contains("building `a`: picture 5 1 does not exist")), "{}", r.to_text());
        assert!(!errs.iter().any(|m| m.contains("building `b`")), "{}", r.to_text());
    }

    #[test]
    fn dark_mountains_is_an_object_kind() {
        let extra = "[[object]]\nkind = \"dark_mountains\"\ncell = [6, 6]\n\n[victory]\nkind = \"defeat_all\"\n";
        let p = pkg(&map_toml(extra), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(!errors(&r).iter().any(|m| m.contains("dark_mountains")), "{}", r.to_text());
    }

    #[test]
    fn an_imported_map_gathers_a_kind_of_fact_into_one_warning() {
        let blue = DEFAULT_PALETTE[1].1;
        let png = encode_rgb(50, 50, |x, y| if x == 11 && y != 20 && y != 30 && y != 40 { blue } else { DEFAULT_PALETTE[6].1 });
        let extra = "[[building]]\nid = \"a\"\ntype = \"village\"\nname = \"town.name\"\ncell = [11, 20]\nfaction = \"neighbour\"\nsize = [1, 2]\n\n[[building]]\nid = \"b\"\ntype = \"village\"\nname = \"town.name\"\ncell = [11, 30]\nfaction = \"neighbour\"\nsize = [1, 2]\n\n[[building]]\nid = \"c\"\ntype = \"village\"\nname = \"town.name\"\ncell = [11, 40]\nfaction = \"neighbour\"\nsize = [1, 2]\n\n[[army]]\nid = \"e\"\nname = \"army.name\"\ncell = [20, 20]\nfaction = \"enemy\"\nmodel = \"bandits\"\n\n[victory]\nkind = \"defeat_all\"\n";
        let p = imported_pkg(&map_toml(extra), png.clone(), &[]);
        let mut r = Report::default();
        check_maps(&p, &mut r);
        let grouped: Vec<_> = r.diagnostics.iter().filter(|d| d.message.contains("as in the original map")).collect();
        assert_eq!(grouped.len(), 1, "{}", r.to_text());
        assert!(grouped[0].message.contains("3 buildings' footprints cover water or blocked ground"), "{}", grouped[0].message);
        assert!(grouped[0].message.contains("first at (11, 19)"), "{}", grouped[0].message);
        // The army without troops occurs once: its single warning is kept.
        assert!(r.diagnostics.iter().any(|d| d.message.contains("army `e` has no troops") && !d.message.contains("as in the original map")), "{}", r.to_text());
        // No warning per record, no error: the package imported.
        assert!(!r.diagnostics.iter().any(|d| d.message.contains("footprint covers water") && !d.message.contains("as in the original map")), "{}", r.to_text());
        assert!(errors(&r).is_empty(), "{}", r.to_text());

        // The same map without `imported_from`: one problem per record, as before.
        let p = pkg(&map_toml(extra), png);
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert_eq!(r.diagnostics.iter().filter(|d| d.message.contains("footprint covers water")).count(), 3, "{}", r.to_text());
        assert!(errors(&r).iter().any(|m| m.contains("army `e` has no troops")), "{}", r.to_text());
        assert!(!r.diagnostics.iter().any(|d| d.message.contains("as in the original map")), "{}", r.to_text());
    }

    #[test]
    fn an_army_on_water_needs_a_ship() {
        let blue = DEFAULT_PALETTE[1].1;
        let png = encode_rgb(50, 50, |x, _| if x == 9 { blue } else { DEFAULT_PALETTE[6].1 });
        let army = "[[army]]\nid = \"a\"\nname = \"army.name\"\ncell = [9, 1]\nfaction = \"enemy\"\nmodel = \"feudal\"\ntroops = [{ unit = \"dt:swordsman\", count = 2 }]\n";
        let p = pkg(&map_toml(&format!("{army}\n[victory]\nkind = \"defeat_all\"\n")), png.clone());
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("without a ship")), "{}", r.to_text());
        let ship = army.replace("model = \"feudal\"", "model = \"feudal\"\nship = \"pirate\"");
        let p = pkg(&map_toml(&format!("{ship}\n[victory]\nkind = \"defeat_all\"\n")), png);
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(!errors(&r).iter().any(|m| m.contains("ship")), "{}", r.to_text());
    }

    #[test]
    fn a_unit_ref_and_a_hero_troop_are_checked() {
        let victory = "[victory]\nkind = \"reach\"\ncell = [20, 20]\n";
        let with_troops = |unit: &str| map_toml(victory).replace("gold = 100\n", &format!("gold = 100\ntroops = [{{ unit = \"{unit}\", count = 2 }}]\n"));
        let p = pkg(&with_troops("dt:swordsmen"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("unknown unit `dt:swordsmen`")), "{}", r.to_text());
        let p = pkg(&with_troops("dt:knight"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("is a hero class")), "{}", r.to_text());
        let p = pkg(&with_troops("dt:swordsman"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(r.diagnostics.is_empty(), "{}", r.to_text());
    }

    #[test]
    fn defeat_all_counts_at_most_two_enemies() {
        let mut extra = String::new();
        for i in 0..3 {
            extra.push_str(&format!("[[army]]\nid = \"e{i}\"\nname = \"army.name\"\ncell = [{}, 9]\nfaction = \"enemy\"\nmodel = \"bandits\"\ntroops = [{{ unit = \"dt:bandit\", count = 2 }}]\n\n", 10 + i));
        }
        extra.push_str("[victory]\nkind = \"defeat_all\"\n");
        let p = pkg(&map_toml(&extra), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("at most 2 in this slice")), "{}", r.to_text());
    }

    #[test]
    fn a_bad_size_and_an_unknown_colour_are_reported_by_check() {
        let p = pkg(&map_toml("[victory]\nkind = \"defeat_all\"\n"), grass_png(51, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("51×50 cells")), "{}", r.to_text());
    }

    #[test]
    fn raw_dtm_data_needs_imported_from() {
        let ext = "[victory]\nkind = \"defeat_all\"\n\n[ext.dtm]\nvictory_event = 1\n";
        let p = pkg(&map_toml(ext), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(errors(&r).iter().any(|m| m.contains("only imported packages")), "{}", r.to_text());

        let p = pkg(&map_toml("[victory]\nkind = \"defeat_all\"\n"), grass_png(50, 50));
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(!errors(&r).iter().any(|m| m.contains("only imported packages")), "{}", r.to_text());

        let p = imported_pkg(&map_toml("[victory]\nkind = \"defeat_all\"\n"), grass_png(50, 50), &[("maps/m1/events.dtm.toml", "\n[[event]]\nkind = 1\n")]);
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(!errors(&r).iter().any(|m| m.contains("only imported packages")), "{}", r.to_text());
        let p = imported_pkg(&map_toml(ext), grass_png(50, 50), &[]);
        let mut r = Report::default();
        check_maps(&p, &mut r);
        assert!(!errors(&r).iter().any(|m| m.contains("only imported packages")), "{}", r.to_text());
    }

    #[test]
    fn the_text_keys_of_a_map_are_listed() {
        let extra = "[[building]]\nid = \"t\"\ntype = \"town\"\nname = \"town.name\"\ncell = [7, 7]\nfaction = \"player\"\n\n[victory]\nkind = \"capture\"\nbuilding = \"t\"\nmessage = \"win.message\"\n";
        let p = pkg(&map_toml(extra), grass_png(50, 50));
        let keys: Vec<String> = text_keys(&p).into_iter().map(|k| k.0).collect();
        assert!(keys.contains(&"map.title".to_string()) && keys.contains(&"town.name".to_string()) && keys.contains(&"win.message".to_string()), "{keys:?}");
    }

    /// A package with a map of `music` (its top-level key) and the extra files.
    fn music_pkg(music: &str, extra: Vec<(&str, Vec<u8>)>) -> Package {
        let mut f = Files::default();
        f.insert("package.toml", "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"map.title\"\nauthor = \"A\"\nlicense = \"MIT\"\n");
        f.insert("texts/en.toml", TEXTS);
        f.insert("maps/m1/map.toml", format!("music = \"{music}\"\n{}", map_toml("[victory]\nkind = \"defeat_all\"\n")));
        f.insert("maps/m1/terrain.png", grass_png(50, 50));
        for (path, bytes) in extra {
            f.insert(path, bytes);
        }
        Package::parse(f).0
    }

    /// The codes of the music checks (M003, M004) of a package's maps.
    fn music_codes(p: &Package) -> Vec<String> {
        let mut r = Report::default();
        check_maps(p, &mut r);
        r.diagnostics.iter().filter_map(|d| d.code.clone()).filter(|c| c.starts_with("M00")).collect()
    }

    /// The codes of a map with one `[[picture]]` (its lines after the cell) and a `[vars]` flag `lit`.
    fn picture_codes(lines: &str, png: Vec<u8>) -> Vec<String> {
        let mut f = Files::default();
        f.insert("package.toml", "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"map.title\"\nauthor = \"A\"\nlicense = \"MIT\"\n");
        f.insert("texts/en.toml", TEXTS);
        f.insert("triggers/main.toml", "[vars]\nlit = false\ncount = 0\n");
        f.insert("maps/m1/map.toml", map_toml(&format!("[[picture]]\ncell = [7, 7]\n{lines}\n\n[victory]\nkind = \"defeat_all\"\n")));
        f.insert("maps/m1/terrain.png", grass_png(50, 50));
        f.insert("art/fir.png", png);
        music_codes(&Package::parse(f).0)
    }

    #[test]
    fn a_map_picture_is_a_small_png_with_a_declared_flag() {
        let ok = "picture = \"art/fir.png\"\nif_true = \"lit\"";
        assert!(picture_codes(ok, grass_png(50, 50)).is_empty(), "{:?}", picture_codes(ok, grass_png(50, 50)));
        assert_eq!(picture_codes(ok, b"GIF89a".to_vec()), ["M005"]);
        assert_eq!(picture_codes(ok, grass_png(257, 50)), ["M005"], "too wide");
        assert_eq!(picture_codes("picture = \"../fir.png\"", grass_png(50, 50)), ["M005"]);
        assert_eq!(picture_codes("picture = \"art/none.png\"", grass_png(50, 50)), ["M005"]);
        assert_eq!(picture_codes("picture = \"art/fir.png\"\nif_false = \"count\"", grass_png(50, 50)), ["M006"], "a number is no flag");
        assert_eq!(picture_codes("picture = \"art/fir.png\"\nif_true = \"none\"", grass_png(50, 50)), ["M006"]);
    }

    #[test]
    fn a_map_music_ogg_file_under_music_is_clean() {
        let p = music_pkg("music/theme.ogg", vec![("music/theme.ogg", b"OggS\0\x02 vorbis".to_vec())]);
        assert!(music_codes(&p).is_empty(), "{:?}", music_codes(&p));
        assert_eq!(p.maps.get("m1").and_then(|e| e.spec.as_ref()).and_then(|m| m.music.as_deref()), Some("music/theme.ogg"));
    }

    #[test]
    fn a_map_music_outside_music_is_m003() {
        let p = music_pkg("theme.ogg", vec![("theme.ogg", b"OggS\0".to_vec())]);
        assert_eq!(music_codes(&p), vec!["M003".to_string()]);
    }

    #[test]
    fn a_map_music_with_dot_dot_is_m003() {
        let p = music_pkg("music/../theme.ogg", vec![("theme.ogg", b"OggS\0".to_vec())]);
        assert_eq!(music_codes(&p), vec!["M003".to_string()]);
    }

    #[test]
    fn a_map_music_not_in_the_package_is_m003() {
        let p = music_pkg("music/none.ogg", vec![]);
        assert_eq!(music_codes(&p), vec!["M003".to_string()]);
    }

    #[test]
    fn a_map_music_that_is_not_ogg_is_m004() {
        let p = music_pkg("music/theme.ogg", vec![("music/theme.ogg", b"RIFF....WAVE".to_vec())]);
        assert_eq!(music_codes(&p), vec!["M004".to_string()]);
    }

    /// The codes of a map with a `[look]` (its lines) and a `[vars]` flag `lit` and an int `count`.
    fn look_codes(lines: &str) -> Vec<String> {
        let mut f = Files::default();
        f.insert("package.toml", "id = \"demo\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"map.title\"\nauthor = \"A\"\nlicense = \"MIT\"\n");
        f.insert("texts/en.toml", TEXTS);
        f.insert("triggers/main.toml", "[vars]\nlit = false\ncount = 0\n");
        f.insert("maps/m1/map.toml", map_toml(&format!("{lines}\n\n[victory]\nkind = \"defeat_all\"\n")));
        f.insert("maps/m1/terrain.png", grass_png(50, 50));
        music_codes(&Package::parse(f).0)
    }

    #[test]
    fn a_look_in_range_is_clean() {
        assert!(look_codes("[look]\nhour = 0\nsnow = 1").is_empty(), "{:?}", look_codes("[look]\nhour = 0\nsnow = 1"));
        assert!(look_codes("[look]\nhour = 24\n\n[[look.at]]\nif_true = \"lit\"\nhour = 6.5\nsnow = 0").is_empty());
        assert!(look_codes("[look]\nhour = 6").is_empty(), "a look may set one field");
    }

    #[test]
    fn a_look_out_of_range_is_m007() {
        assert_eq!(look_codes("[look]\nhour = 24.5"), ["M007"]);
        assert_eq!(look_codes("[look]\nhour = -1"), ["M007"]);
        assert_eq!(look_codes("[look]\nsnow = 1.5"), ["M007"]);
        assert_eq!(look_codes("[look]\n\n[[look.at]]\nif_true = \"lit\"\nhour = 25"), ["M007"], "the same in an entry");
        assert_eq!(look_codes("[look]\n\n[[look.at]]\nif_true = \"lit\"\nsnow = -0.1"), ["M007"]);
    }

    #[test]
    fn a_look_flag_that_is_no_true_false_variable_is_m008() {
        assert_eq!(look_codes("[look]\n\n[[look.at]]\nif_true = \"count\"\nhour = 6"), ["M008"], "an int is no flag");
        assert_eq!(look_codes("[look]\n\n[[look.at]]\nif_false = \"none\"\nsnow = 1"), ["M008"], "an undeclared name");
        assert!(look_codes("[look]\n\n[[look.at]]\nif_false = \"lit\"\nsnow = 1").is_empty());
    }

    #[test]
    fn a_picture_light_in_cells_is_0_to_8() {
        let ok = "picture = \"art/fir.png\"";
        assert!(picture_codes(&format!("{ok}\nlight = 8"), grass_png(50, 50)).is_empty());
        assert!(picture_codes(&format!("{ok}\nlight = 0"), grass_png(50, 50)).is_empty());
        assert_eq!(picture_codes(&format!("{ok}\nlight = 9"), grass_png(50, 50)), ["M007"]);
        assert_eq!(picture_codes(&format!("{ok}\nlight = -1"), grass_png(50, 50)), ["M007"]);
        assert_eq!(picture_codes(&format!("{ok}\nlight = nan"), grass_png(50, 50)), ["M007"], "not a number");
    }
}
