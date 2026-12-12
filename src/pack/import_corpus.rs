//! The corpus test over every real map (step 8): every `.DTm` of the base install, of every
//! community install and of every entry's extra `maps/`. Parses, imports, checks, compiles
//! back and diffs; imports twice to identical bytes. Skipped unless `RAZDOR_DT_DIR` and
//! `RAZDOR_COMMUNITY_DIR` are both set. The report (markdown) goes to `$RAZDOR_IMPORT_REPORT`
//! when set; the committed ratchet holds gap counts by kind.

use crate::dt::dtm::Scenario;
use crate::dt::install::{DtInstall, MapEntry, MAP_EXTENSION};
use crate::pack::{check, compile, import_dtm, load::Package};
use crate::dt::dtm_dump;

pub(crate) struct MapSample {
    pub(crate) map_id: String,
    pub(crate) map_name: String,
    pub(crate) install_name: String,
    pub(crate) path: std::path::PathBuf,
    pub(crate) install: DtInstall,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Stage {
    #[default]
    Ok,
    ParseError,
    ImportError,
    CheckError,
    CompileError,
    DiffError,
    NotDeterministic,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Stage::Ok => "ok",
            Stage::ParseError => "parse_error",
            Stage::ImportError => "import_error",
            Stage::CheckError => "check_error",
            Stage::CompileError => "compile_error",
            Stage::DiffError => "diff_error",
            Stage::NotDeterministic => "not_deterministic",
        }
    }
}

/// One map's outcome, kept for the report and the summary.
struct MapOutcome {
    map_name: String,
    install_name: String,
    stage: Stage,
    reason: String,
    gaps: Vec<(&'static str, usize)>,
}

/// The CLI's map-id sanitise: lowercase, any char that is not an ASCII letter, digit or `-`
/// becomes `-`. Same as `src/bin/razdor-pack/main.rs`.
fn sanitise_id(stem: &str) -> Option<String> {
    let mut id = String::new();
    for ch in stem.to_lowercase().chars() {
        id.push(if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' { ch } else { '-' });
    }
    if id.is_empty() { None } else { Some(id) }
}

/// Discover the maps of the base install and every community entry. The community install
/// layout is the smoke test's: `<entry>/install` plus optional `<entry>/maps/*.DTm`.
pub(crate) fn discover() -> Vec<MapSample> {
    let dt_dir = std::env::var("RAZDOR_DT_DIR").expect("RAZDOR_DT_DIR set");
    let community = std::env::var("RAZDOR_COMMUNITY_DIR").expect("RAZDOR_COMMUNITY_DIR set");
    let mut out = Vec::new();

    let base_install = DtInstall::load(std::path::Path::new(&dt_dir)).expect("base install loads");
    for m in &base_install.maps {
        out.push(MapSample {
            map_id: sanitise_id(&m.name).unwrap_or_else(|| m.name.clone()),
            map_name: m.name.clone(),
            install_name: "base".to_string(),
            path: m.path.clone(),
            install: base_install.clone(),
        });
    }

    let root = std::path::PathBuf::from(&community);
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&root)
        .expect("community dir readable")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let install_path = entry.join("install");
        if !install_path.exists() {
            continue;
        }
        let install = DtInstall::load(&install_path).expect("community install loads");
        let mut maps = install.maps.clone();
        if let Ok(read) = std::fs::read_dir(entry.join("maps")) {
            let mut extra: Vec<MapEntry> = read
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(MAP_EXTENSION)))
                .map(|p| MapEntry { name: p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), path: p })
                .collect();
            extra.sort_by(|a, b| a.name.cmp(&b.name));
            maps.extend(extra);
        }
        for m in &maps {
            out.push(MapSample {
                map_id: sanitise_id(&m.name).unwrap_or_else(|| m.name.clone()),
                map_name: m.name.clone(),
                install_name: name.clone(),
                path: m.path.clone(),
                install: install.clone(),
            });
        }
    }
    out
}

/// The skip list for the diff: the scenario picture and every event's custom picture, which
/// the package carries in neither form.
pub(crate) fn skip_paths(scenario: &Scenario) -> Vec<String> {
    let mut skip = vec!["scenario_picture".to_string()];
    for (i, e) in scenario.events.iter().enumerate() {
        if e.custom_picture.is_some() {
            skip.push(format!("events[{i}].custom_picture"));
        }
    }
    skip
}

/// A diff line with string fields reduced to the path (no game texts in the report).
fn redact(line: &str) -> String {
    let Some((path, _rest)) = line.split_once(": ") else { return line.to_string() };
    let leaf = path.rsplit('.').next().unwrap_or(path);
    let leaf = leaf.split('[').next().unwrap_or(leaf);
    const STRING_FIELDS: [&str; 10] = ["title", "question", "message", "name", "leader_name", "owner_name", "description", "campaign_name", "next_map", "raw"];
    if STRING_FIELDS.contains(&leaf) {
        return format!("{path} (text)");
    }
    line.to_string()
}

fn gap_kinds(imported: &import_dtm::Imported) -> Vec<(&'static str, usize)> {
    let mut kinds: Vec<&'static str> = Vec::new();
    let mut counts = std::collections::BTreeMap::new();
    for g in &imported.gaps {
        if !kinds.contains(&g.kind) {
            kinds.push(g.kind);
        }
        *counts.entry(g.kind).or_insert(0usize) += 1;
    }
    kinds.iter().map(|k| (*k, counts[k])).collect()
}

#[test]
fn every_map_imports_and_compiles_back() {
    if std::env::var_os("RAZDOR_DT_DIR").is_none() || std::env::var_os("RAZDOR_COMMUNITY_DIR").is_none() {
        eprintln!("RAZDOR_DT_DIR and RAZDOR_COMMUNITY_DIR both required: skipping the corpus test");
        return;
    }
    let samples = discover();
    let mut outcomes: Vec<MapOutcome> = Vec::new();

    for sample in &samples {
        let mut outcome = MapOutcome {
            map_name: sample.map_name.clone(),
            install_name: sample.install_name.clone(),
            stage: Stage::Ok,
            reason: String::new(),
            gaps: Vec::new(),
        };

        // Stage 1: parse. `discover` already loaded the scenario, so parse_error is only
        // reachable via a load failure of a map that `DtInstall` lists but that cannot be parsed;
        // those are caught here by re-loading into the outcome (not failing the test).
        // Stage 1: parse. The scenario was already loaded during discovery (an error there is
        // caught by `expect` below), so a map that does not parse is recorded here as
        // parse_error rather than failing the test.
        let scenario = match Scenario::load(&sample.path) {
            Ok(s) => s,
            Err(e) => {
                outcome.stage = Stage::ParseError;
                outcome.reason = format!("{e}");
                outcomes.push(outcome);
                continue;
            }
        };

        // Stage 2: import.
        let imported = match import_dtm::import(&scenario, &sample.map_id, &sample.map_name) {
            Ok(i) => i,
            Err(e) => {
                outcome.stage = Stage::ImportError;
                outcome.reason = e;
                outcomes.push(outcome);
                continue;
            }
        };
        outcome.gaps = gap_kinds(&imported);

        // Stage 3: check.
        let (pkg, _report) = Package::parse(imported.files.clone());
        let report = check::check(&pkg);
        if report.has_errors() {
            outcome.stage = Stage::CheckError;
            outcome.reason = report.to_text();
            outcomes.push(outcome);
            continue;
        }

        // Stage 4: compile.
        let compiled = match compile::compile(&pkg, &sample.install, "ru", &sample.map_id) {
            Ok(c) => c,
            Err(r) => {
                outcome.stage = Stage::CompileError;
                outcome.reason = r.to_text();
                outcomes.push(outcome);
                continue;
            }
        };

        // Stage 5: diff (objects in order: an imported package keeps the scenario order).
        let skip = skip_paths(&scenario);
        let diff_lines = dtm_dump::diff(&scenario, &compiled.scenario, &skip.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        if !diff_lines.is_empty() {
            outcome.stage = Stage::DiffError;
            let redacted: Vec<String> = diff_lines.iter().take(3).map(|l| redact(l)).collect();
            outcome.reason = redacted.join(" | ");
            outcomes.push(outcome);
            continue;
        }

        // Stage 6: import twice, identical bytes.
        let imported2 = match import_dtm::import(&scenario, &sample.map_id, &sample.map_name) {
            Ok(i) => i,
            Err(e) => {
                outcome.stage = Stage::NotDeterministic;
                outcome.reason = format!("second import failed: {e}");
                outcomes.push(outcome);
                continue;
            }
        };
        let mut mismatch = None;
        let paths: Vec<&str> = imported.files.paths().collect();
        let paths2: std::collections::BTreeSet<&str> = imported2.files.paths().collect();
        if paths.iter().any(|p| !paths2.contains(*p)) {
            mismatch = paths.iter().find(|p| !paths2.contains(*p)).map(|p| p.to_string());
        }
        for p in &paths {
            if mismatch.is_none() && imported.files.get(p) != imported2.files.get(p) {
                mismatch = Some(p.to_string());
                break;
            }
        }
        if paths.len() != paths2.len() || mismatch.is_some() {
            outcome.stage = Stage::NotDeterministic;
            outcome.reason = format!("files differ ({:?})", mismatch);
            outcomes.push(outcome);
            continue;
        }

        outcomes.push(outcome);
    }

    // Summary per install and the report.
    let mut per_install: std::collections::BTreeMap<String, (usize, usize)> = std::collections::BTreeMap::new();
    for o in &outcomes {
        let e = per_install.entry(o.install_name.clone()).or_default();
        e.0 += 1;
        if o.stage != Stage::Ok && o.stage != Stage::ParseError {
            e.1 += 1;
        }
    }
    for (install, (total, failed)) in &per_install {
        println!("[{install}] {total} map(s), {failed} failing (parse_error excluded from failures)");
    }

    let mut gaps_by_kind: std::collections::BTreeMap<&'static str, usize> = std::collections::BTreeMap::new();
    for o in &outcomes {
        for (kind, n) in &o.gaps {
            *gaps_by_kind.entry(kind).or_insert(0) += n;
        }
    }

    if let Some(report_path) = std::env::var_os("RAZDOR_IMPORT_REPORT") {
        let mut md = String::from("# Corpus report: every real map imports and compiles back\n\n");
        md.push_str("| map | install | stage | reason |\n|---|---|---|---|\n");
        for o in &outcomes {
            let reason = o.reason.replace('|', "\\|").replace('\n', " ");
            md.push_str(&format!("| {} | {} | {} | {} |\n", o.map_name, o.install_name, o.stage.name(), reason));
        }
        md.push_str("\n## Gaps by kind\n\n| kind | count |\n|---|---|\n");
        for (kind, n) in &gaps_by_kind {
            md.push_str(&format!("| {kind} | {n} |\n"));
        }
        md.push_str(&format!("\nMaps: {} (base + community). Failures: {}\n", outcomes.len(), outcomes.iter().filter(|o| o.stage != Stage::Ok && o.stage != Stage::ParseError).count()));
        std::fs::write(report_path, md).expect("report written");
    }

    // The ratchet: per-install, per-kind counts (`<install> <kind> <count>`). A higher count
    // or a new kind for an install that is listed is a regression; an install the corpus
    // finds but the ratchet does not list prints the lines to add, without failing.
    let ratchet_path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/pack/import_gaps_ratchet.txt");
    let ratchet_text = std::fs::read_to_string(ratchet_path).unwrap_or_else(|e| panic!("the ratchet {ratchet_path} must exist: {e}"));
    let mut ratchet: std::collections::BTreeMap<String, std::collections::BTreeMap<String, usize>> = std::collections::BTreeMap::new();
    for line in ratchet_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let install = parts.next().unwrap_or("").to_string();
        let kind = parts.next().unwrap_or("").to_string();
        let count: usize = parts.next().unwrap_or("0").parse().expect("ratchet count");
        ratchet.entry(install).or_default().insert(kind, count);
    }
    let mut per_install: std::collections::BTreeMap<String, std::collections::BTreeMap<String, usize>> = std::collections::BTreeMap::new();
    for o in &outcomes {
        for (kind, n) in &o.gaps {
            *per_install.entry(o.install_name.clone()).or_default().entry(kind.to_string()).or_insert(0) += n;
        }
    }
    let mut ratchet_fail = String::new();
    let mut notes = String::new();
    for (install, kinds) in &per_install {
        match ratchet.get(install) {
            Some(expected) => {
                for (kind, count) in kinds {
                    match expected.get(kind) {
                        Some(expected_count) if *expected_count >= *count => {}
                        Some(expected_count) => ratchet_fail.push_str(&format!("install `{install}`, gap kind `{kind}`: the corpus has {count}, the ratchet holds {expected_count}; a higher count is a regression — raise the ratchet on purpose (edit src/pack/import_gaps_ratchet.txt)\n")),
                        None => ratchet_fail.push_str(&format!("install `{install}`, new gap kind `{kind}`: the corpus has {count} — add it to src/pack/import_gaps_ratchet.txt on purpose\n")),
                    }
                }
                for (kind, expected) in expected {
                    if !kinds.contains_key(kind) || *kinds.get(kind).unwrap_or(&0) < *expected {
                        let actual = kinds.get(kind).copied().unwrap_or(0);
                        notes.push_str(&format!("ratchet note: install `{install}`, gap kind `{kind}` now holds {actual} (the ratchet holds {expected}); lower counts pass — update the ratchet to {actual} on purpose\n"));
                    }
                }
            }
            None => {
                notes.push_str(&format!("ratchet note: install `{install}` is not in src/pack/import_gaps_ratchet.txt; add:\n"));
                for (kind, count) in kinds {
                    notes.push_str(&format!("  {install} {kind} {count}\n"));
                }
            }
        }
    }
    // Installs listed in the ratchet that the corpus does not find: informational only.
    for install in ratchet.keys() {
        if !per_install.contains_key(install) {
            notes.push_str(&format!("ratchet note: ratchet install `{install}` was not found by the corpus (nothing to check)\n"));
        }
    }
    if !notes.is_empty() {
        println!("{notes}");
    }

    let failures: Vec<&MapOutcome> = outcomes.iter().filter(|o| o.stage != Stage::Ok && o.stage != Stage::ParseError).collect();

    if !ratchet_fail.is_empty() {
        panic!("the gaps ratchet is stale:\n{ratchet_fail}");
    }
    if !failures.is_empty() {
        let details = failures.iter().map(|o| format!("{}/{}: {} ({})", o.install_name, o.map_name, o.stage.name(), o.reason)).collect::<Vec<_>>().join("\n");
        panic!("{} map(s) failed:\n{details}", failures.len());
    }
}

/// Step 9: every map that passes the round trip plays 30 days on the original scenario and on
/// the compiled-back one, with the same `Content` of the install and the same hero class; the
/// compiled one must not panic or softlock, and both must end with the same fingerprint.
#[test]
fn converted_maps_play_like_the_originals() {
    if std::env::var_os("RAZDOR_DT_DIR").is_none() || std::env::var_os("RAZDOR_COMMUNITY_DIR").is_none() {
        eprintln!("RAZDOR_DT_DIR and RAZDOR_COMMUNITY_DIR both required: skipping the corpus test");
        return;
    }
    use crate::rules::ai::real_maps::play_days;
    use crate::rules::content::Content;
    use std::sync::Arc;
    let samples = discover();
    let mut mismatched: Vec<String> = Vec::new();
    let mut play_failures: Vec<String> = Vec::new();
    let mut played = 0;
    let mut skipped = 0;
    let t0 = std::time::Instant::now();

    for sample in &samples {
        // Only maps that pass the round trip.
        let scenario = match Scenario::load(&sample.path) {
            Ok(s) => s,
            Err(_) => { skipped += 1; continue; }
        };
        let imported = match import_dtm::import(&scenario, &sample.map_id, &sample.map_name) {
            Ok(i) => i,
            Err(_) => { skipped += 1; continue; }
        };
        let (pkg, _report) = Package::parse(imported.files.clone());
        let report = check::check(&pkg);
        if report.has_errors() { skipped += 1; continue; }
        let compiled = match compile::compile(&pkg, &sample.install, "ru", &sample.map_id) {
            Ok(c) => c,
            Err(_) => { skipped += 1; continue; }
        };
        let skip = skip_paths(&scenario);
        let diff_lines = dtm_dump::diff(&scenario, &compiled.scenario, &skip.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        if !diff_lines.is_empty() { skipped += 1; continue; }

        let content = Arc::new(Content::from_dt(&sample.install));
        let orig = crate::diag::catching(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play_days(&content, &scenario, 30))));
        let back = crate::diag::catching(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play_days(&content, &compiled.scenario, 30))));
        let label = format!("{}/{}", sample.install_name, sample.map_name);
        played += 1;
        match (orig, back) {
            (Ok(o), Ok(b)) => {
                if b.stalled {
                    play_failures.push(format!("{label}: compiled scenario stalled (softlock)"));
                }
                if o.fingerprint != b.fingerprint {
                    mismatched.push(format!("{label}: fingerprints differ (orig {:#x} vs compiled {:#x})", o.fingerprint, b.fingerprint));
                }
            }
            (Ok(_), Err(payload)) => {
                play_failures.push(format!("{label}: compiled scenario panicked: {}", panic_text_of(&*payload)));
            }
            (Err(payload), _) => {
                play_failures.push(format!("{label}: original scenario panicked: {}", panic_text_of(&*payload)));
            }
        }
    }

    let wall = t0.elapsed().as_secs_f64();
    println!("converted-map play-like-original: {played} maps played ({skipped} skipped), {} mismatches, {} play failures, {:.1} s",
        mismatched.len(), play_failures.len(), wall);
    for m in &mismatched { println!("MISMATCH {m}"); }
    for f in &play_failures { println!("FAIL {f}"); }

    let mut failures: Vec<String> = play_failures;
    failures.extend(mismatched.iter().cloned());
    assert!(failures.is_empty(), "{} failure(s):\n{}", failures.len(), failures.join("\n"));
}

fn panic_text_of(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() { s.to_string() }
    else if let Some(s) = payload.downcast_ref::<String>() { s.clone() }
    else { "panic with a non-text payload".to_string() }
}
