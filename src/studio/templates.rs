//! Trigger templates for the «Сюжет» tab: ready `[[trigger]]` blocks with placeholder names
//! (`my_dialog`, `my_army`, `my_var`) that the author then renames. Pure: no egui, no files.

use toml_edit::{DocumentMut, Item, Value};

/// A template: its English name (the catalog key) and its `[[trigger]]` block. The block carries
/// `id` and `map` placeholders, replaced by the new trigger's id and map when it is inserted.
pub struct Template {
    pub name: &'static str,
    pub body: &'static str,
}

pub const TEMPLATES: [Template; 4] = [
    Template {
        name: "Hero enters an area: dialog",
        body: "[[trigger]]\nid = \"my_trigger\"\nmap = \"my_map\"\nwhen = { event = \"hero_enters\", at = [10, 10] }\nthen = [{ dialog = \"my_dialog\" }]\n",
    },
    Template {
        name: "Every week: message",
        body: "[[trigger]]\nid = \"my_trigger\"\nmap = \"my_map\"\nwhen = { event = \"week_start\" }\nthen = [{ dialog = \"my_dialog\" }]\n",
    },
    Template {
        name: "Army defeated: victory",
        body: "[[trigger]]\nid = \"my_trigger\"\nmap = \"my_map\"\nwhen = { event = \"army_defeated\", army = \"my_army\" }\nthen = [{ victory = true }]\n",
    },
    Template {
        name: "Dialog choice: set a variable",
        body: "[[trigger]]\nid = \"my_trigger\"\nmap = \"my_map\"\nwhen = { event = \"dialog_choice\", dialog = \"my_dialog\", choice = \"my_choice\" }\nthen = [{ set = \"my_var\", value = 1 }]\n",
    },
];

/// The fields of the template's trigger table, with `id` and `map` set to the new trigger's.
pub fn trigger_fields(body: &str, id: &str, map: &str) -> Result<Vec<(String, Value)>, String> {
    let doc: DocumentMut = body.parse().map_err(|e| format!("the template does not parse: {e}"))?;
    let table = doc
        .get("trigger")
        .and_then(Item::as_array_of_tables)
        .and_then(|a| a.iter().next())
        .ok_or_else(|| "the template has no [[trigger]] table".to_string())?;
    let mut fields: Vec<(String, Value)> = Vec::new();
    for (key, item) in table.iter() {
        let value = match key {
            "id" => Value::from(id),
            "map" => Value::from(map),
            _ => item.as_value().cloned().ok_or_else(|| format!("the template key `{key}` is not a value"))?,
        };
        fields.push((key.to_string(), value));
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{check, files::Files, load::Package};

    #[test]
    fn every_template_has_its_trigger_fields_with_the_new_id_and_map() {
        for t in &TEMPLATES {
            let fields = trigger_fields(t.body, "trigger_7", "map_x").expect("template parses");
            let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.to_string());
            assert_eq!(get("id").as_deref(), Some("\"trigger_7\""), "{}", t.name);
            assert_eq!(get("map").as_deref(), Some("\"map_x\""), "{}", t.name);
            assert!(get("when").is_some() && get("then").is_some(), "{}", t.name);
        }
    }

    #[test]
    fn every_template_written_as_a_triggers_file_checks_to_placeholder_codes_only() {
        for t in &TEMPLATES {
            let mut files = Files::default();
            files.insert("triggers/my_map.toml", t.body);
            let (pkg, _) = Package::parse(files);
            let report = check::check(&pkg);
            let other: Vec<String> = report
                .diagnostics
                .iter()
                .filter(|d| d.file.starts_with("triggers/"))
                .filter(|d| d.code.as_deref().is_none_or(|c| c != "T004" && c != "V001"))
                // The placeholder map is not in the test package: its own message, not a template error.
                .filter(|d| !(d.code.is_none() && d.message.ends_with("is not a map id")))
                .map(|d| format!("{:?} {}", d.code, d.message))
                .collect();
            assert!(other.is_empty(), "{}: {other:?}", t.name);
        }
    }
}
