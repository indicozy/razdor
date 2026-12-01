//! The Inspector's model: the editable fields of one map entry (the hero, a building, an army, a
//! point or an object) and the edits that set or reset one of them. Pure: no egui, no macroquad.
//!
//! The keys are the format's (`Kind::keys`), the current values come from the map's TOML text.
//! A set or a reset is an [`Edit`], so `Workspace::apply` makes it one undo step.

use toml_edit::{Document, Item, Value};

use super::edit::{self, Edit, Locator};

/// How the Inspector reads and writes a field's value. Taken from what `edit` writes for each key:
/// `cell` is a `SetCell`, the array keys are written whole (`SetArray`), the counts are integers,
/// `active` is a bool, and every other key is text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldTy {
    /// A string, written as given.
    Text,
    /// A whole number (`gold`, `mana`, `income`, `gold_max`, `radius`).
    Integer,
    /// `true` or `false`.
    Bool,
    /// `[x, y]`, a map cell (`SetCell`).
    Cell,
    /// A TOML array or inline table, written whole (`troops`, `garrison`, `recruit`, `classes`,
    /// `size`, `leader`).
    Array,
}

/// One editable key of a map entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub key: &'static str,
    pub ty: FieldTy,
    /// The current value as `set` takes it (a string unquoted, other values as TOML text), or
    /// `None` when the key is not in the entry.
    pub value: Option<String>,
    /// The format's default when the key is left out. The format states these in its prose, not in
    /// code, so this is `None` for now.
    pub default: Option<String>,
}

/// The fields of the entry `loc` in `text`: every key the format allows for its table, in the
/// format's order, with its current value. A text that does not parse, or a missing table, gives
/// every field with no value.
pub fn fields_of(text: &str, loc: &Locator) -> Vec<Field> {
    let doc = Document::parse(text).ok();
    let table = doc.as_ref().and_then(|d| edit::table_ref(d, loc).ok());
    loc.kind
        .keys()
        .iter()
        .map(|&key| {
            let value = table.and_then(|t| t.get(key)).and_then(Item::as_value).map(show);
            Field { key, ty: ty_of(key), value, default: None }
        })
        .collect()
}

/// The edit that sets `key` of the entry `loc` to `value` (text as the Inspector shows it: a
/// string as is, a number or `true`/`false`, `x, y` or `[x, y]` for a cell, TOML for an array).
/// An error when the format has no such key or the value does not fit its type; nothing is
/// written then. A value the format refuses (a negative cell) is refused when the edit is applied.
pub fn set(loc: &Locator, key: &str, value: &str) -> Result<Edit, String> {
    known(loc, key)?;
    let at = loc.clone();
    let key = key.to_string();
    match ty_of(&key) {
        FieldTy::Text => Ok(Edit::SetValue { at, key, value: Value::from(value) }),
        FieldTy::Integer => {
            let n: i64 = value.trim().parse().map_err(|_| format!("`{key}` takes a whole number, not \"{value}\""))?;
            Ok(Edit::SetValue { at, key, value: Value::from(n) })
        }
        FieldTy::Bool => {
            let b: bool = value.trim().parse().map_err(|_| format!("`{key}` takes true or false, not \"{value}\""))?;
            Ok(Edit::SetValue { at, key, value: Value::from(b) })
        }
        FieldTy::Cell => {
            let cell = parse_cell(value).ok_or_else(|| format!("`{key}` takes x, y, not \"{value}\""))?;
            Ok(Edit::SetCell { at, cell })
        }
        FieldTy::Array => match value.trim().parse::<Value>().map_err(|e| format!("`{key}`: {}", e.message()))? {
            Value::Array(items) => Ok(Edit::SetArray { at, key, items: items.into_iter().collect() }),
            other => Ok(Edit::SetValue { at, key, value: other }),
        },
    }
}

/// The edit that removes `key` from the entry `loc`, so the format's default applies. The key's
/// line goes; the comment lines above it stay. An error when the format has no such key. When
/// the entry does not have the key, applying the edit is an error and the text is unchanged.
pub fn reset(loc: &Locator, key: &str) -> Result<Edit, String> {
    known(loc, key)?;
    Ok(Edit::RemoveKey { at: loc.clone(), key: key.to_string() })
}

fn known(loc: &Locator, key: &str) -> Result<(), String> {
    if loc.kind.keys().contains(&key) {
        Ok(())
    } else {
        Err(format!("[[{}]] has no key `{key}`", loc.kind.key()))
    }
}

fn ty_of(key: &str) -> FieldTy {
    match key {
        "cell" => FieldTy::Cell,
        "gold" | "mana" | "income" | "gold_max" | "radius" => FieldTy::Integer,
        "active" => FieldTy::Bool,
        "classes" | "troops" | "garrison" | "recruit" | "size" | "leader" => FieldTy::Array,
        _ => FieldTy::Text,
    }
}

/// A value as the Inspector shows it: a string unquoted, anything else as its TOML text.
fn show(v: &Value) -> String {
    match v.as_str() {
        Some(s) => s.to_string(),
        None => v.to_string().trim().to_string(),
    }
}

/// `x, y` or `[x, y]` as a cell.
fn parse_cell(value: &str) -> Option<(i32, i32)> {
    let inner = value.trim().trim_start_matches('[').trim_end_matches(']');
    let nums = inner.split(',').map(|p| p.trim().parse::<i32>().ok()).collect::<Option<Vec<i32>>>()?;
    match nums[..] {
        [x, y] => Some((x, y)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::studio::Workspace;
    use crate::studio::edit::Kind;

    const SAMPLE: &str = "title = \"x\"\n\n# the hero\n[hero]\ncell = [1, 2] # start\n\n[[army]]\nid = \"toll\"\ncell = [5, 6]\n\n[[point]]\ncell = [9, 9]\n";
    const FILE: &str = "maps/x/map.toml";

    fn army() -> Locator {
        Locator { file: FILE.into(), kind: Kind::Army, id: Some("toll".into()), index: 0 }
    }

    #[test]
    fn fields_of_lists_the_armys_keys_with_their_values() {
        let fields = fields_of(SAMPLE, &army());
        assert_eq!(fields.iter().map(|f| f.key).collect::<Vec<_>>(), Kind::Army.keys());
        let value = |key: &str| fields.iter().find(|f| f.key == key).unwrap().value.clone();
        assert_eq!(value("id").as_deref(), Some("toll"));
        assert_eq!(value("cell").as_deref(), Some("[5, 6]"));
        assert_eq!(value("gold"), None, "a key the entry does not have");
        let cell = fields.iter().find(|f| f.key == "cell").unwrap();
        assert_eq!(cell.ty, FieldTy::Cell);
        assert_eq!(fields.iter().find(|f| f.key == "troops").unwrap().ty, FieldTy::Array);
        assert_eq!(fields.iter().find(|f| f.key == "gold").unwrap().ty, FieldTy::Integer);
    }

    #[test]
    fn set_then_undo_restores_the_text_byte_for_byte() {
        let dir = std::env::temp_dir().join(format!("razdor-inspect-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("maps/x")).unwrap();
        fs::write(dir.join("package.toml"), "title = \"inspect test\"\n").unwrap();
        fs::write(dir.join(FILE), SAMPLE).unwrap();
        let mut ws = Workspace::open(&dir).unwrap();

        ws.apply(set(&army(), "gold", "40").unwrap()).unwrap();
        let changed = ws.text_of(FILE).unwrap();
        assert!(changed.contains("gold = 40"), "{changed}");
        ws.undo().unwrap();
        assert_eq!(ws.text_of(FILE).unwrap(), SAMPLE);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_removes_the_key_line_and_keeps_the_comments() {
        let text = "[[army]]\nid = \"toll\"\n# the gold\ngold = 40\ncell = [5, 6]\n";
        let edit = reset(&army(), "gold").unwrap();
        let out = edit::apply_to_text(text, &edit).unwrap();
        assert_eq!(out, "[[army]]\nid = \"toll\"\n# the gold\ncell = [5, 6]\n");
    }

    #[test]
    fn an_unknown_key_is_an_error_and_no_edit() {
        assert!(set(&army(), "colour", "red").unwrap_err().contains("colour"));
        assert!(reset(&army(), "colour").unwrap_err().contains("colour"));
        // The value must fit the field's type too.
        assert!(set(&army(), "gold", "lots").is_err());
        assert!(set(&army(), "cell", "5").is_err());
    }

    #[test]
    fn set_writes_a_cell_through_set_cell() {
        let edit = set(&army(), "cell", "[7, 8]").unwrap();
        let out = edit::apply_to_text(SAMPLE, &edit).unwrap();
        assert!(out.contains("id = \"toll\"\ncell = [7, 8]\n"), "{out}");
    }
}
