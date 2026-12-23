//! Which hub mod a map needs (1744): the mod the catalog lists the map under (by the map file's
//! SHA-256, else by its name), else the one installed mod that has everything the map lacks. Pure:
//! the App hashes the map and reads the installed mods; this says what to offer.

use super::save_mod::{download_size, offer, Need, Offer};
use super::{layer_chain, plan_install, Catalog, Installed, Kind};
use crate::rules::save::SaveMod;

/// The mod a map needs. `sha256` is the map file's, `name` its file name; `installed_hits` gives the
/// installed mods that have every unit and item the map lacks (`save_mod::installed_matching`). It
/// is only asked when the catalog has no answer.
pub fn map_need(catalog: &Catalog, installed: &Installed, sha256: &str, name: &str, installed_hits: impl FnOnce() -> Vec<String>) -> Need {
    let maps = || catalog.entries.iter().filter(|e| e.kind == Kind::Map);
    let by_sha: Vec<String> = maps()
        .filter(|e| e.files.iter().any(|f| f.sha256.eq_ignore_ascii_case(sha256)))
        .flat_map(|e| e.requires.iter().cloned())
        .collect();
    let lower = name.to_lowercase();
    let by_name: Vec<String> = maps()
        .filter(|e| e.files.iter().any(|f| f.name.to_lowercase() == lower))
        .flat_map(|e| e.requires.iter().cloned())
        .collect();
    let from_catalog = |ids: Vec<String>| {
        let id = top_of(catalog, ids)?;
        let version = catalog.entry(&id).map(|e| e.version.clone()).unwrap_or_default();
        Some(Need::Recorded(SaveMod { id, version }))
    };
    if let Some(need) = from_catalog(by_sha).or_else(|| from_catalog(by_name)) {
        return need;
    }
    match base_of(installed, &installed_hits()) {
        Some(id) => Need::Inferred(id),
        None => Need::Unknown,
    }
}

/// What to offer for a map's `need` in `lang`: a recorded mod that is not installed is offered
/// with its download size (`save_mod::download_size`); an installed one is offered for the switch.
pub fn map_offer(catalog: &Catalog, installed: &Installed, need: &Need, lang: &str) -> Offer {
    let (is_installed, download) = match need {
        Need::Recorded(m) if installed.has(&m.id) => (true, None),
        Need::Recorded(m) => (false, download_size(catalog, installed, &m.id, lang)),
        _ => (false, None),
    };
    offer(need, is_installed, download)
}

/// The one mod in `ids` (catalog requirements of the map, in any order), or None when there is
/// none or several that do not sit on one another. With several, it is the mod whose install plan
/// contains all the others.
fn top_of(catalog: &Catalog, mut ids: Vec<String>) -> Option<String> {
    ids.sort();
    ids.dedup();
    match ids.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        _ => ids
            .iter()
            .find(|top| {
                let Ok(plan) = plan_install(catalog, &Installed::default(), top) else { return false };
                ids.iter().all(|o| o == *top || plan.contains(o))
            })
            .cloned(),
    }
}

/// The one installed mod in `hits`, or None when there is none or several that do not sit on one
/// another. With several, it is the base: every other one is layered on it (its layer chain has it).
fn base_of(installed: &Installed, hits: &[String]) -> Option<String> {
    match hits {
        [] => None,
        [one] => Some(one.clone()),
        _ => hits
            .iter()
            .find(|base| hits.iter().all(|o| o == *base || layer_chain(installed, o).is_ok_and(|chain| chain.contains(base))))
            .cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{Entry, FileRef, InstalledEntry, Text};

    fn file(name: &str, sha: &str) -> FileRef {
        serde_json::from_value(serde_json::json!({"path": name, "name": name, "size": 10, "sha256": sha})).unwrap()
    }

    fn map(id: &str, requires: &[&str], files: Vec<FileRef>) -> Entry {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": "map", "title": {"ru": id, "en": id}, "author": "", "version": "1.0",
            "requires": requires, "files": files
        }))
        .unwrap()
    }

    fn mod_entry(id: &str, requires: &[&str]) -> Entry {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": "mod", "title": {"ru": id, "en": id}, "author": "", "version": "2.1",
            "requires": requires, "files": [file(&format!("{id}.zip"), "00")]
        }))
        .unwrap()
    }

    fn catalog(entries: Vec<Entry>) -> Catalog {
        Catalog { format: 1, entries, ..Default::default() }
    }

    fn installed(mods: &[(&str, &[&str])]) -> Installed {
        let mut out = Installed::default();
        for (id, requires) in mods {
            out.entries.insert(
                id.to_string(),
                InstalledEntry {
                    version: "2.1".into(),
                    kind: Kind::Mod,
                    lang: "ru".into(),
                    title: Text { ru: id.to_string(), en: String::new() },
                    requires: requires.iter().map(|r| r.to_string()).collect(),
                    files: Vec::new(),
                    sources: Vec::new(),
                },
            );
        }
        out
    }

    fn recorded(id: &str) -> Need {
        Need::Recorded(SaveMod { id: id.into(), version: "2.1".into() })
    }

    #[test]
    fn a_map_with_the_same_bytes_as_a_catalog_map_needs_that_maps_mod() {
        let cat = catalog(vec![map("m1", &["evo"], vec![file("Field.DTm", "ABC")]), mod_entry("evo", &[])]);
        // The sha matches in any case, whatever the name; the hits are never asked for.
        assert_eq!(map_need(&cat, &Installed::default(), "abc", "other.DTm", || panic!("not asked")), recorded("evo"), "sha hit");
        // Several requirements: the mod whose plan holds the others.
        let cat = catalog(vec![map("m1", &["base", "evo"], vec![file("Field.DTm", "ABC")]), mod_entry("base", &[]), mod_entry("evo", &["base"])]);
        assert_eq!(map_need(&cat, &Installed::default(), "abc", "x.DTm", Vec::new), recorded("evo"), "sha hit, top of several");
    }

    #[test]
    fn a_map_with_another_sha_but_the_same_name_needs_that_maps_mod() {
        let cat = catalog(vec![map("m1", &["evo"], vec![file("Карта.DTm", "abc")]), mod_entry("evo", &[])]);
        assert_eq!(map_need(&cat, &Installed::default(), "ffff", "карта.dtm", Vec::new), recorded("evo"), "name hit, other bytes");
    }

    #[test]
    fn a_sha_hit_beats_a_name_hit() {
        let cat = catalog(vec![
            map("by-name", &["name-mod"], vec![file("Field.DTm", "111")]),
            map("by-sha", &["sha-mod"], vec![file("Other.DTm", "abc")]),
            mod_entry("name-mod", &[]),
            mod_entry("sha-mod", &[]),
        ]);
        assert_eq!(map_need(&cat, &Installed::default(), "ABC", "field.dtm", Vec::new), recorded("sha-mod"), "sha beats name");
    }

    #[test]
    fn a_catalog_map_without_requirements_is_no_hit() {
        let cat = catalog(vec![map("m1", &[], vec![file("Field.DTm", "abc")]), mod_entry("evo", &[])]);
        let need = map_need(&cat, &Installed::default(), "abc", "field.dtm", || vec!["installed-one".to_string()]);
        assert_eq!(need, Need::Inferred("installed-one".into()), "no requirement: the installed mods decide");
    }

    #[test]
    fn installed_matches_layered_on_one_another_pick_the_base_mod() {
        let inst = installed(&[("base", &[]), ("evo", &["base"])]);
        let need = map_need(&catalog(vec![]), &inst, "abc", "field.dtm", || vec!["evo".to_string(), "base".to_string()]);
        assert_eq!(need, Need::Inferred("base".into()), "the base is the one every other is layered on");
    }

    #[test]
    fn two_unrelated_installed_matches_give_no_mod() {
        let inst = installed(&[("a", &[]), ("b", &[])]);
        let need = map_need(&catalog(vec![]), &inst, "abc", "field.dtm", || vec!["a".to_string(), "b".to_string()]);
        assert_eq!(need, Need::Unknown, "never guess");
    }
}
