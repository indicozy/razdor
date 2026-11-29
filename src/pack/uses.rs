//! Who names an army, a building or a travel point of a map: the triggers, the dialogs' choices and
//! the map's own victory that refer to it by its id (the reference graph of
//! `docs/reference/rzpack-editor-guide.md` §2). The scan reads the files' text, so each use carries
//! the line it is on. Triggers that name another map (`map = "…"`) are left out; dialogs are read
//! whatever map opens them (a dialog has no map of its own).

use toml::Value;

use super::load::{line_of, Package};

/// What is looked for: an army, a building or a travel point, by its id in the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    Army(&'a str),
    Building(&'a str),
    Point(&'a str),
}

/// One reference: the file, its 1-based line and what holds it (`trigger `id``, `dialog `d`, choice `c``, `the map's victory`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub file: String,
    pub line: u32,
    pub what: String,
}

/// The kind of object a key's value names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    Army,
    Building,
}

/// Facts of one table that decide what a key names (`to` is a building in `teleport_army`, an
/// entity's `of = "building"` makes it one).
#[derive(Default)]
struct Flags {
    teleport: bool,
    of_building: bool,
    travel: bool,
}

impl Flags {
    fn of(pairs: &[(&str, &Value)]) -> Flags {
        Flags {
            teleport: pairs.iter().any(|(k, _)| *k == "teleport_army"),
            of_building: pairs.iter().any(|(k, v)| *k == "of" && v.as_str() == Some("building")),
            travel: pairs.iter().any(|(k, _)| *k == "travel"),
        }
    }
}

/// Where a scan is: the file, its text (for the lines), what holds the tables, and the target.
struct Ctx<'a> {
    file: &'a str,
    text: &'a str,
    what: String,
    target: Target<'a>,
}

/// A byte range of one table in a file: its header line through the next header line. Line lookups
/// are bounded by it, so a table never picks up an occurrence a neighbour table owns.
#[derive(Clone)]
struct Range {
    start: usize,
    end: usize,
}

impl Range {
    fn whole(text: &str) -> Self {
        Range { start: 0, end: text.len() }
    }
}

/// The byte offset of line `n` (0-based) in `text`.
fn line_offset(text: &str, n: usize) -> usize {
    text.lines().take(n).map(|l| l.len() + 1).sum()
}

/// The byte ranges of each `header`-line in `text`, from the header to the next `header`-line
/// (or the end of the file). The header must be the same string for every table (e.g. `[[trigger]]`).
fn ranges_for(text: &str, header: &str) -> Vec<Range> {
    let mut starts = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with(header) {
            starts.push(line_offset(text, i));
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = starts.get(i + 1).copied().unwrap_or(text.len());
            Range { start, end }
        })
        .collect()
}

/// The array of tables under `key` of a table (`[[name]]`), or none.
fn table_array<'a>(value: &'a toml::Table, key: &str) -> Option<Vec<&'a Value>> {
    let obj = value;
    let arr = obj.get(key)?.as_array()?;
    let v: Vec<&Value> = arr.iter().filter(|v| v.as_table().is_some()).collect();
    if v.is_empty() {
        return None;
    }
    Some(v)
}

fn victory_range(text: &str) -> Range {
    let mut start = 0usize;
    let mut found = false;
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("[victory]") {
            start = line_offset(text, i);
            found = true;
            break;
        }
    }
    if !found {
        return Range::whole(text);
    }
    let mut end = text.len();
    for (i, line) in text.lines().enumerate() {
        let off = line_offset(text, i);
        if off > start && line.trim_start().starts_with('[') {
            end = off;
            break;
        }
    }
    Range { start, end }
}

fn str_of<'a>(t: &'a Value, key: &str) -> &'a str {
    t.get(key).and_then(Value::as_str).unwrap_or("?")
}

/// The references to `target` on map `map` of the package, in file and line order.
pub fn uses(pkg: &Package, map: &str, target: Target) -> Vec<Use> {
    let mut out = Vec::new();
    let map_file = format!("maps/{map}/map.toml");
    if let Some(text) = pkg.files.text(&map_file) {
        if let Ok(doc) = toml::from_str::<toml::Table>(text) {
            if let Some(victory) = doc.get("victory").filter(|v| v.is_table()) {
                let range = victory_range(text);
                let ctx = Ctx { file: &map_file, text, what: "the map's victory".to_string(), target };
                scan_table(victory, &ctx, &mut out, &range);
            }
        }
    }
    let mut paths: Vec<&str> = pkg.files.paths().filter(|p| (p.starts_with("triggers/") || p.starts_with("dialogs/")) && p.ends_with(".toml")).collect();
    paths.sort_unstable();
    for path in paths {
        let Some(text) = pkg.files.text(path) else { continue };
        let Ok(doc) = toml::from_str::<toml::Table>(text) else { continue };
        if path.starts_with("triggers/") {
            let Some(triggers) = table_array(&doc, "trigger") else { continue };
            let ranges = ranges_for(text, "[[trigger]]");
            for (i, t) in triggers.iter().enumerate() {
                let id = str_of(t, "id");
                if t.get("map").and_then(Value::as_str).is_some_and(|m| m != map) {
                    continue;
                }
                let range = ranges.get(i).map(|r| Range { start: r.start, end: r.end }).unwrap_or_else(|| Range::whole(text));
                let ctx = Ctx { file: path, text, what: format!("trigger `{id}`"), target };
                scan_table(t, &ctx, &mut out, &range);
            }
        } else {
            let Some(dialogs) = table_array(&doc, "dialog") else { continue };
            let ranges = ranges_for(text, "[[dialog]]");
            for (i, d) in dialogs.iter().enumerate() {
                let dialog = str_of(d, "id");
                let Some(dt) = d.as_table() else { continue };
                let Some(choices) = table_array(dt, "choice") else { continue };
                // The choices of this dialog are the sub-arrays of `[[dialog.choice]]` headers,
                // in file order, nested under this dialog's range.
                let dialog_range = ranges.get(i).map(|r| Range { start: r.start, end: r.end }).unwrap_or_else(|| Range::whole(text));
                let choice_ranges = ranges_for(&text[dialog_range.start..dialog_range.end], "[[dialog.choice]]");
                for (j, c) in choices.iter().enumerate() {
                    let choice = str_of(c, "id");
                    let range = choice_ranges.get(j).map(|r| Range { start: dialog_range.start + r.start, end: dialog_range.start + r.end }).unwrap_or(dialog_range.clone());
                    let ctx = Ctx { file: path, text, what: format!("dialog `{dialog}`, choice `{choice}`"), target };
                    scan_table(c, &ctx, &mut out, &range);
                }
            }
        }
    }
    out.sort_by(|a, b| (a.file.as_str(), a.line).cmp(&(b.file.as_str(), b.line)));
    out
}

/// A table's keys and values, with its sub-tables read as inline tables are.
fn scan_table(t: &Value, ctx: &Ctx, out: &mut Vec<Use>, range: &Range) {
    let Some(obj) = t.as_table() else { return };
    let pairs: Vec<(&str, &Value)> = obj.iter().map(|(k, v)| (k.as_str(), v)).collect();
    scan_pairs(&pairs, ctx, out, range);
}

fn scan_pairs(pairs: &[(&str, &Value)], ctx: &Ctx, out: &mut Vec<Use>, range: &Range) {
    let flags = Flags::of(pairs);
    for (key, value) in pairs {
        if names(key, value, &flags, ctx.target) {
            if let Some(name) = value.as_str() {
                let needle = format!("{key} = \"{name}\"");
                let offset = find_in_range(ctx.text, range.start, range.end, &needle);
                out.push(Use { file: ctx.file.to_string(), line: line_of(ctx.text, offset.unwrap_or(range.start)), what: ctx.what.clone() });
            }
        }
        match value {
            Value::Table(inner) => {
                let inner_pairs: Vec<(&str, &Value)> = inner.iter().map(|(k, v)| (k.as_str(), v)).collect();
                scan_pairs(&inner_pairs, ctx, out, range);
            }
            Value::Array(a) => {
                for v in a.iter() {
                    if let Value::Table(inner) = v {
                        let inner_pairs: Vec<(&str, &Value)> = inner.iter().map(|(k, v)| (k.as_str(), v)).collect();
                        scan_pairs(&inner_pairs, ctx, out, range);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The byte offset of the first `needle` in `text[start..end]`, if any.
fn find_in_range(text: &str, start: usize, end: usize, needle: &str) -> Option<usize> {
    let slice = &text[start..end.min(text.len())];
    slice.find(needle).map(|off| start + off)
}

/// Whether `key = value` in a table with `flags` names the target.
fn names(key: &str, value: &Value, flags: &Flags, target: Target) -> bool {
    let Some(name) = value.as_str() else { return false };
    if let Target::Point(id) = target {
        return key == "at" && flags.travel && name == id;
    }
    let (id, want) = match target {
        Target::Army(id) => (id, Named::Army),
        Target::Building(id) => (id, Named::Building),
        Target::Point(_) => return false,
    };
    if name != id {
        return false;
    }
    let kind = match key {
        "army" | "army_at" | "army_alive" | "army_goal" | "army_speed" | "army_figure" | "remove_army" | "teleport_army" | "start_battle" | "follow"
        | "attack" | "in" => Named::Army,
        "to" if flags.teleport => Named::Building,
        "to" => Named::Army,
        "building" | "garrison" | "go_to_building" | "building_owner" | "hero_enters_building" | "building_captured" | "building_lost" => Named::Building,
        "set_faction" | "set_relation" | "add_units" if flags.of_building => Named::Building,
        "set_faction" | "set_relation" | "add_units" => Named::Army,
        _ => return false,
    };
    kind == want
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::files::Files;

    fn package(files: &[(&str, &str)]) -> Package {
        let mut f = Files::default();
        for (p, t) in files {
            f.insert(p, *t);
        }
        Package::parse(f).0
    }

    #[test]
    fn finds_armies_buildings_and_travel_points_with_their_lines() {
        let pkg = package(&[
            ("maps/m/map.toml", "title = \"t\"\n[victory]\nkind = \"defeat_army\"\narmy = \"toll\"\n"),
            (
                "triggers/a.toml",
                "[[trigger]]\nid = \"ambush\"\nwhen = { event = \"army_defeated\", army = \"toll\" }\nthen = [\n  { army_goal = \"toll\", go_to_building = \"gate\" },\n  { set_faction = \"toll\", faction = \"ally\" },\n]\n\n[[trigger]]\nid = \"elsewhere\"\nmap = \"other\"\nwhen = { event = \"hero_enters_building\", building = \"gate\" }\n\n[[trigger]]\nid = \"walls\"\nwhen = { event = \"hero_enters_building\", building = \"gate\" }\nthen = [{ give_item = \"x\", to = \"toll\" }, { teleport_army = \"toll\", to = \"gate\" }]\n",
            ),
            (
                "dialogs/d.toml",
                "[[dialog]]\nid = \"d\"\ntitle = \"t\"\ntext = \"x\"\n[[dialog.choice]]\nid = \"c\"\ntext = \"x\"\nthen = [{ add_units = \"garrison\", garrison = \"gate\", troops = [] }]\n",
            ),
            ("triggers/t.toml", "[[trigger]]\nid = \"walk\"\nwhen = { event = \"hero_enters\", at = [1, 2] }\nthen = [{ travel = \"marka\", at = \"gate\" }]\n"),
        ]);
        let armies = uses(&pkg, "m", Target::Army("toll"));
        let whats: Vec<(&str, u32)> = armies.iter().map(|u| (u.what.as_str(), u.line)).collect();
        assert!(whats.contains(&("the map's victory", 4)), "{whats:?}");
        assert!(whats.contains(&("trigger `ambush`", 3)), "army_defeated: {whats:?}");
        assert!(whats.contains(&("trigger `ambush`", 5)), "army_goal: {whats:?}");
        assert!(whats.contains(&("trigger `ambush`", 6)), "set_faction names an army: {whats:?}");
        assert!(whats.contains(&("trigger `walls`", 17)), "give_item to an army: {whats:?}");

        let gates = uses(&pkg, "m", Target::Building("gate"));
        let whats: Vec<&str> = gates.iter().map(|u| u.what.as_str()).collect();
        assert!(whats.contains(&"trigger `ambush`"), "go_to_building names a building: {whats:?}");
        assert!(whats.contains(&"trigger `walls`"), "{whats:?}");
        assert!(whats.contains(&"dialog `d`, choice `c`"), "garrison names a building: {whats:?}");
        assert!(!whats.contains(&"trigger `elsewhere`"), "a trigger of another map is left out");
        let teleport = gates.iter().filter(|u| u.what == "trigger `walls`").count();
        assert_eq!(teleport, 2, "the event's building and teleport_army's `to`");

        let points = uses(&pkg, "marka", Target::Point("gate"));
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].file, "triggers/t.toml");
    }
}
