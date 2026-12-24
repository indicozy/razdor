//! The AI on the player's maps; skipped without `RAZDOR_DT_DIR`. Numbers only.
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use web_time::Instant;

use super::*;
use crate::dt::dtm::Scenario;
use crate::dt::install::{DtInstall, MapEntry};
use crate::rules::content::HeroClass;
use crate::rules::game::BattleResult;

/// Days simulated on every map.
pub(crate) const DAYS: u64 = 30;
/// Seconds a map may take in a release build, times `RAZDOR_PERF_BUDGET_SCALE` (a float,
/// 1 by default) for slower cores: the E-cores the tests are pinned to need 2 (РК6 takes ~8 s).
const RELEASE_BUDGET_SECS: f64 = 5.0;

/// [`RELEASE_BUDGET_SECS`] scaled by `RAZDOR_PERF_BUDGET_SCALE`.
fn release_budget_secs() -> f64 {
    let scale = std::env::var("RAZDOR_PERF_BUDGET_SCALE").ok().and_then(|s| s.trim().parse::<f64>().ok()).filter(|s| *s > 0.0);
    RELEASE_BUDGET_SECS * scale.unwrap_or(1.0)
}

/// Auto-plays the player's pending battle, the AI on both sides.
pub(crate) fn fight_it_out(g: &mut Game) -> Outcome {
    let mut b = g.start_battle();
    b.auto_play_to_end();
    g.resolve_battle(&b);
    b.outcome()
}

/// Quick battle against the first armies of every shipped map: each reaches an outcome and
/// resolves (XP, loot, capture, events) as a battle played to its end.
#[test]
fn quick_battles_against_real_armies() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = DtInstall::load(std::path::Path::new(&dir)).unwrap();
    let c = Arc::new(Content::from_dt(&dt));
    let mut fought = 0;
    for m in &dt.maps {
        let s = m.load().unwrap();
        let g0 = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
        for i in 0..g0.world.armies.len().min(4) {
            let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
            g.drain_events();
            g.foe = Some(Foe::Army(i));
            let mut b = g.start_battle();
            let outcome = b.auto_play_to_end();
            assert_ne!(outcome, Outcome::Ongoing, "{}: army {i}", m.name);
            let result = g.resolve_battle(&b);
            match outcome {
                Outcome::Victory => assert!(matches!(result, BattleResult::Victory { .. }), "{}: army {i}", m.name),
                _ => assert!(matches!(result, BattleResult::Defeat | BattleResult::Withdrew { .. }), "{}: army {i}", m.name),
            }
            fought += 1;
        }
    }
    assert!(fought > 0);
}

/// What [`play_days`] saw on one map.
pub(crate) struct DaysRun {
    /// The AI's counts over the run.
    pub(crate) ai: AiStats,
    /// [`fingerprint`] of the game at the end of the run.
    pub(crate) fingerprint: u64,
    /// Armies at the start and at the end of the run.
    pub(crate) armies: usize,
    pub(crate) armies_after: usize,
    /// Armies waiting to respawn at the end.
    pub(crate) waiting: usize,
    pub(crate) player_battles: usize,
    /// The hero lost a battle (the world went on without him).
    pub(crate) player_lost: bool,
    /// The clock did not reach the end within the call budget (a softlock).
    pub(crate) stalled: bool,
    pub(crate) secs: f64,
}

/// Plays `days` days of `s` with the hero standing at his start: he fights whoever comes and
/// answers yes to every question.
pub(crate) fn play_days(c: &Arc<Content>, s: &Scenario, days: u64) -> DaysRun {
    let t0 = Instant::now();
    let mut g = Game::from_scenario(c.clone(), s, HeroClass::Knight);
    let end = g.clock.total_minutes() + (days * MINUTES_PER_DAY) as f64;
    let armies = g.world.armies.len();
    let mut player_battles = 0;
    let mut player_lost = false;
    let mut calls = 0;
    while g.clock.total_minutes() < end && calls < 200_000 {
        calls += 1;
        if g.pending_question().is_some() {
            g.answer_question(true);
            continue;
        }
        if g.foe.is_some() {
            player_battles += 1;
            if fight_it_out(&mut g) == Outcome::Defeat {
                // The game would be over; the world goes on without the player.
                player_lost = true;
                g.world.armies.iter_mut().for_each(|a| a.ignore_until = f64::MAX);
            }
            continue;
        }
        if player_lost {
            g.world.armies.iter_mut().for_each(|a| a.ignore_until = f64::MAX);
        }
        g.drain_events();
        g.wait(4);
    }
    DaysRun {
        fingerprint: fingerprint(&g),
        ai: g.ai_stats,
        armies,
        armies_after: g.world.armies.len(),
        waiting: g.world.respawns.len(),
        player_battles,
        player_lost,
        stalled: g.clock.total_minutes() < end,
        secs: t0.elapsed().as_secs_f64(),
    }
}

/// A stable hash of the AI's whole state at a moment: every army's record (its Debug text, which
/// holds its position, path, countdown, scores, talk counters and path weights), the game's
/// generator state, the clock and the AI's plan count. FNV-1a over that text; the maps in the
/// records are ordered (`BTreeMap`), so the text, and the hash, does not depend on the run.
/// `ai_fingerprint` prints it for every map (`bigmap_bench.rs`).
pub(crate) fn fingerprint(g: &Game) -> u64 {
    use std::fmt::Write;
    let mut text = String::new();
    for a in &g.world.armies {
        let _ = writeln!(text, "{:?} {:?} {a:?}", a.tile(&g.world.map), a.path);
    }
    // A Razdor package's goal and pace (`ai::goals`, 2026-12-01) are left out while unset, so the
    // hash of a game without a package stays the one recorded before they existed.
    let mut text = text.replace(", goal: None, pace: 0", "");
    let _ = writeln!(text, "rng {} clock {} day {} plans {}", g.rng.state(), g.clock.total_minutes().to_bits(), g.clock.day_index(), g.ai_stats.paths);
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Every shipped map for 30 days with the hero standing at his start (he fights whoever
/// comes, answers yes to every question): no panic, every map within the time budget
/// (release builds), and the AI does something.
#[test]
fn thirty_days_on_every_map() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = DtInstall::load(std::path::Path::new(&dir)).unwrap();
    let c = Arc::new(Content::from_dt(&dt));
    let mut totals = AiStats::default();
    for m in &dt.maps {
        let s = m.load().unwrap();
        let r = play_days(&c, &s, DAYS);
        let st = r.ai;
        println!(
            "{:<28} {:>3}x{:<3} armies {:>2}→{:>2} waiting {:>2}: AI battles {:>3}, captures {:>2}, respawns {:>2}, hired {:>3}, bought {:>2}, routes {:>5}; player battles {:>2}{}; {:.2} s",
            m.name,
            s.width(),
            s.height(),
            r.armies,
            r.armies_after,
            r.waiting,
            st.battles,
            st.captures,
            st.respawns,
            st.hired,
            st.bought,
            st.paths,
            r.player_battles,
            if r.player_lost { " (lost)" } else { "" },
            r.secs
        );
        assert!(!r.stalled, "{}: the simulation stalled", m.name);
        if !cfg!(debug_assertions) {
            assert!(r.secs < release_budget_secs(), "{}: {:.2} s for {DAYS} days (set RAZDOR_PERF_BUDGET_SCALE on slow cores)", m.name, r.secs);
        }
        totals.battles += st.battles;
        totals.captures += st.captures;
        totals.respawns += st.respawns;
        totals.paths += st.paths;
        totals.hired += st.hired;
        totals.bought += st.bought;
    }
    println!("total: {totals:?}");
    assert!(totals.paths > 0 && totals.hired > 0, "the AI moved and hired somewhere");
}

/// РК1's sea robbers (army 9, a ship) sail into the shore village Соленая, as in the original
/// (building footprints are open on the SHIP map, world.md §1; ai.md §13), and are caught
/// there: from next to the village one step onto any of its cells engages the army standing
/// in it (world.md §4.2 rule 2, 0x4ad94c); with the hero inside his village they assault it
/// and fight him (ai.md §9.1, 0x4a548c). Playtest 2026-10-08: "they cannot be caught".
/// Backlog 1450 («Другой берег»): a merchant ship in the bridge fort and an army on the bridge
/// cell in front of it, its target across the bridge. The report's jam did not come back here:
/// the ship leaves the fort and the army leaves the bridge within three days (no save of the
/// report exists, so this is the state it describes, not a replay of it).
#[test]
fn other_shore_bridge_fort_does_not_jam() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = DtInstall::load(std::path::Path::new(&dir)).unwrap();
    let Some(m) = dt.maps.iter().find(|m| m.name == "Другой берег") else { return };
    let c = Arc::new(Content::from_dt(&dt));
    let s = m.load().unwrap();
    let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
    let fort: Tile = (190, 157);
    let bridge: Tile = (191, 155);
    let town = g.world.locations.iter().position(|l| l.name == "Город Голденбург").expect("the town across the bridge");
    let ship = g.world.armies.iter().position(|a| a.id == 27).expect("the merchant ship");
    let army = g.world.armies.iter().position(|a| a.id == 4).expect("an army of the enemy faction");
    for (i, t) in [(ship, fort), (army, bridge)] {
        let (x, y) = g.world.map.center(t);
        g.world.armies[i].pos = (x, y);
        g.world.armies[i].post = t;
        g.world.armies[i].patrols = false;
        g.world.armies[i].ai.no_random = true;
        g.world.armies[i].mind.buildings = vec![0; g.world.locations.len()];
        g.world.armies[i].mind.buildings[town] = 100;
    }
    let (mut ship_left_fort, mut army_left_bridge) = (false, false);
    let end = g.clock.total_minutes() + (3 * MINUTES_PER_DAY) as f64;
    let mut calls = 0;
    while g.clock.total_minutes() < end && calls < 200_000 {
        calls += 1;
        if g.pending_question().is_some() {
            g.answer_question(true);
            continue;
        }
        ship_left_fort |= g.world.armies[ship].tile(&g.world.map) != fort;
        army_left_bridge |= g.world.armies[army].tile(&g.world.map) != bridge;
        g.drain_events();
        g.wait(4);
    }
    assert!(ship_left_fort, "the merchant ship stayed in the fort for three days");
    assert!(army_left_bridge, "the army stayed on the bridge cell for three days");
}

#[test]
fn rk1_sea_robbers_are_caught_in_the_village() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = DtInstall::load(std::path::Path::new(&dir)).unwrap();
    let c = Arc::new(Content::from_dt(&dt));
    let s = dt.maps.iter().find(|m| m.name.starts_with("РК1")).unwrap().load().unwrap();
    let robbers = |g: &Game| g.world.armies.iter().position(|a| a.id == 9).expect("the robbers");
    // Hours waited (1 h at a time) until `done`, at most 10 days.
    let wait_until = |g: &mut Game, done: &dyn Fn(&Game) -> bool| {
        for h in 0..240 {
            if g.pending_question().is_some() {
                g.answer_question(true);
            }
            g.drain_events();
            if done(g) {
                return h;
            }
            g.wait(1);
        }
        panic!("not within 10 days");
    };
    // The hero waits next to the village; once they stand in it, one step in catches them.
    let mut g = Game::from_scenario(c.clone(), &s, HeroClass::Knight);
    let village = g.world.locations.iter().position(|l| l.name == "Деревня Соленая").unwrap();
    assert!(g.world.armies[robbers(&g)].sails());
    g.pos = g.world.map.center((27, 38));
    wait_until(&mut g, &|g| g.world.armies[robbers(g)].mind.standing == Some(village));
    let i = robbers(&g);
    let inside = g.world.armies[i].tile(&g.world.map);
    assert_eq!(g.world.location_covering(inside), Some(village));
    assert_ne!(inside, (26, 38), "on another cell than the one stepped onto");
    assert!(g.set_destination((26, 38)));
    for _ in 0..100 {
        g.tick(0.05);
        if g.foe.is_some() || !g.moving() {
            break;
        }
    }
    assert_eq!(g.foe, Some(Foe::Army(i)));
    assert_eq!(g.tile(), (27, 38), "he stays on the cell he was leaving");
    // The hero waits inside his village: they sail in and attack him.
    let mut g = Game::from_scenario(c, &s, HeroClass::Knight);
    g.pos = g.world.map.center((28, 36));
    assert!(g.set_destination((25, 36)));
    for _ in 0..400 {
        g.tick(0.05);
        if !g.moving() {
            break;
        }
    }
    assert_eq!(g.location, Some(village));
    wait_until(&mut g, &|g| g.foe.is_some());
    assert_eq!(g.foe, Some(Foe::Army(robbers(&g))));
}

/// Text of a caught panic's payload.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic with a non-text payload".to_string()
    }
}

/// Community map smoke test, the community part of the Definition of Done in CLAUDE.md (the
/// owner's decision, 2026-10-28). Every map of every install in `RAZDOR_COMMUNITY_DIR` plays
/// 30 days with the AI; every failing map is reported, not just the first.
///
/// Layout: `$RAZDOR_COMMUNITY_DIR/<entry>/install` is a Discord Times install dir (a mod is a
/// modified install; a symlink is fine), and `$RAZDOR_COMMUNITY_DIR/<entry>/maps/*.DTm` are
/// optional extra community maps played with that install's data. Prints one line per map.
/// No time budget: a compatibility check, not a speed check. Passes without the variable.
#[test]
fn community_maps_smoke() {
    let Some(root) = std::env::var_os("RAZDOR_COMMUNITY_DIR") else { return };
    let root = std::path::PathBuf::from(root);
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("RAZDOR_COMMUNITY_DIR {}: {e}", root.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    let mut failures: Vec<String> = Vec::new();
    let mut played = 0;
    for entry in entries {
        let name = entry.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let install = entry.join("install");
        if !install.exists() {
            continue;
        }
        let loaded = std::panic::catch_unwind(AssertUnwindSafe(|| DtInstall::load(&install).map(|dt| (Arc::new(Content::from_dt(&dt)), dt))));
        let (c, dt) = match loaded {
            Ok(Ok((c, dt))) => (c, dt),
            Ok(Err(e)) => {
                failures.push(format!("{name}: install does not load: {e}"));
                continue;
            }
            Err(payload) => {
                failures.push(format!("{name}: install does not load: {}", panic_text(&*payload)));
                continue;
            }
        };
        let mut maps = dt.maps.clone();
        if let Ok(read) = std::fs::read_dir(entry.join("maps")) {
            let mut extra: Vec<MapEntry> = read
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(crate::dt::install::MAP_EXTENSION)))
                .map(|p| MapEntry { name: p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), path: p })
                .collect();
            extra.sort_by(|a, b| a.name.cmp(&b.name));
            maps.extend(extra);
        }
        for m in &maps {
            played += 1;
            let label = format!("{name}/{}", m.name);
            let t0 = Instant::now();
            let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| -> Result<DaysRun, String> {
                let s = m.load().map_err(|e| format!("does not load: {e}"))?;
                Ok(play_days(&c, &s, DAYS))
            }));
            let wall = t0.elapsed().as_secs_f64();
            let why = match outcome {
                Err(payload) => format!("panic: {}", panic_text(&*payload)),
                Ok(Err(why)) => why,
                Ok(Ok(r)) if r.stalled => {
                    println!("{label}: FAIL stalled (softlock), {DAYS} days, AI battles {}, player battles {}, {:.2} s", r.ai.battles, r.player_battles, r.secs);
                    failures.push(format!("{label}: stalled (softlock)"));
                    continue;
                }
                Ok(Ok(r)) => {
                    println!("{label}: ok, {DAYS} days, AI battles {}, player battles {}, {:.2} s", r.ai.battles, r.player_battles, r.secs);
                    continue;
                }
            };
            println!("{label}: FAIL {why}, {DAYS} days, AI battles -, player battles -, {wall:.2} s");
            failures.push(format!("{label}: {why}"));
        }
    }
    if !failures.is_empty() {
        panic!("{} failing item(s) in RAZDOR_COMMUNITY_DIR:\n{}", failures.len(), failures.join("\n"));
    }
    assert!(played > 0, "RAZDOR_COMMUNITY_DIR {} has no <entry>/install with a map to play", root.display());
}

/// The temp hub of [`hub_real_catalog`], removed when the test ends (also when it fails).
struct TempHub(std::path::PathBuf);

impl Drop for TempHub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The bytes under `dir` (recursively; hard links count once per name, as the disk shows them
/// the same way for a copy).
fn tree_bytes(dir: &std::path::Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else { return 0 };
    read.filter_map(|e| e.ok()).map(|e| match e.metadata() {
        Ok(m) if m.is_dir() => tree_bytes(&e.path()),
        Ok(m) => m.len(),
        Err(_) => 0,
    }).sum()
}

/// Installs and plays a catalog's mod: its requirements and it install through the normal path,
/// its folder is built over the base, the result loads as an install, and its first map plays 3
/// days. Returns a summary line, or why not.
fn install_mod_and_play(hub: &crate::hub::Hub, catalog: &crate::hub::Catalog, base: &std::path::Path, id: &str) -> Result<String, String> {
    hub.install(catalog, id, crate::i18n::Lang::Ru)?;
    let game = crate::hub::prepare_mod(&hub.local, base, id)?;
    let dt = DtInstall::load(&game).map_err(|e| format!("the folder does not load as an install: {e}"))?;
    // Every sound the mod's table names that has a `.ogg` stand-in (the packages re-encode
    // their sounds) decodes to something playable.
    let table = dt.sound_table().map_err(|e| format!("its sound table does not read: {e}"))?;
    let mut oggs = 0;
    for (_, file) in table.backgrounds.iter().chain(&table.effects).filter(|(_, f)| !f.trim().is_empty()) {
        let stem = std::path::Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or(file);
        if crate::dt::install::find_path(&game, &format!("{}/{stem}.ogg", crate::dt::sound::SOUNDS_DIR)).is_err() {
            continue;
        }
        let pcm = dt.read_sound(file, crate::dt::sound::DEFAULT_RAW_RATE).map_err(|e| format!("sound {file}: {e}"))?;
        if pcm.frames() == 0 {
            return Err(format!("sound {file}: its .ogg decodes to nothing"));
        }
        oggs += 1;
    }
    let c = Arc::new(Content::from_dt(&dt));
    let first = dt.maps.first().ok_or("the install has no map to play")?;
    let s = first.load().map_err(|e| format!("{}: does not load: {e}", first.name))?;
    let run = std::panic::catch_unwind(AssertUnwindSafe(|| play_days(&c, &s, 3))).map_err(|p| format!("{}: panic: {}", first.name, panic_text(&*p)))?;
    if run.stalled {
        return Err(format!("{}: stalled (softlock) over 3 days", first.name));
    }
    Ok(format!("{} maps, {oggs} .ogg sounds decode, {} played 3 days, AI battles {}, {:.2} s", dt.maps.len(), first.name, run.ai.battles, run.secs))
}

/// The community release's catalog, end to end (env-gated: passes without
/// `RAZDOR_HUB_CATALOG_DIR`, which names a catalog folder: `index.json` and the flat files it
/// names, as the release's assets). `RAZDOR_DT_DIR` names the base install. In a temp hub
/// (`RAZDOR_HUB_TEST_DIR`, else the system temp folder; removed at the end):
///
/// 1. the catalog parses (its counts are printed);
/// 2. every mod installs through the normal path (with its requirements), its folder is built
///    over the base (`prepare_mod`), the result loads as an install, every sound with a `.ogg`
///    stand-in decodes, and its first map plays 3 days;
/// 3. every map and campaign installs (with its requirements); every installed map loads as a
///    scenario and its SHA-256 is still the catalog's (a name another entry took is caught); each
///    campaign chapter's next-map name is an installed file, unless the campaign is marked partial
///    (it breaks off there on purpose).
///
/// Prints one line per entry (`ok` or `FAIL reason`), then fails listing every failure. Run it with
/// `RAZDOR_HUB_CATALOG_DIR=<catalog folder> RAZDOR_DT_DIR=<base install> cargo test --release
/// --lib hub_real_catalog -- --nocapture`.
#[test]
fn hub_real_catalog() {
    let Some(catalog_dir) = std::env::var_os("RAZDOR_HUB_CATALOG_DIR") else { return };
    let catalog_dir = std::path::PathBuf::from(catalog_dir);
    let base = std::path::PathBuf::from(std::env::var_os(crate::dt::install::ENV_VAR).expect("RAZDOR_DT_DIR must name the base install"));
    let t0 = Instant::now();
    let scratch = std::env::var_os("RAZDOR_HUB_TEST_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let temp = TempHub(scratch.join(format!("razdor-hub-real-{}", std::process::id())));
    let hub = crate::hub::Hub { source: crate::hub::Source::Dir(catalog_dir.clone()), local: temp.0.clone() };
    let catalog = hub.catalog().unwrap_or_else(|e| panic!("the catalog does not parse: {e}"));
    let count = |k| catalog.entries.iter().filter(|e| e.kind == k).count();
    let (mods, campaigns, maps) = (count(crate::hub::Kind::Mod), count(crate::hub::Kind::Campaign), count(crate::hub::Kind::Map));
    println!("catalog: {} entries parse: {mods} mods, {campaigns} campaigns, {maps} maps", catalog.entries.len());
    let mut failures: Vec<String> = Vec::new();
    let fail = |what: String, why: String, failures: &mut Vec<String>| {
        println!("{what}: FAIL {why}");
        failures.push(format!("{what}: {why}"));
    };

    // 2. The mods, each played.
    for e in catalog.entries.iter().filter(|e| e.kind == crate::hub::Kind::Mod) {
        let what = format!("mod {}", e.id);
        match std::panic::catch_unwind(AssertUnwindSafe(|| install_mod_and_play(&hub, &catalog, &base, &e.id))) {
            Ok(Ok(line)) => println!("{what}: ok ({line})"),
            Ok(Err(why)) => fail(what, why, &mut failures),
            Err(p) => fail(what, format!("panic: {}", panic_text(&*p)), &mut failures),
        }
        // Its built folder is a full copy of the base where the hub is on another disk: gone
        // after the check (its files stay; the install of the next entries does not need it).
        crate::hub::drop_game_folder(&hub.local, &e.id);
    }

    // 3. The maps and campaigns, each installed and checked.
    let maps_dir = crate::hub::maps_dir(&temp.0);
    let install = crate::dt::install::DtInstall::load(&base).expect("the base install loads");
    let mut installed_maps: Vec<(String, std::path::PathBuf, String)> = Vec::new(); // (entry, file, sha256)
    for e in catalog.entries.iter().filter(|e| e.kind != crate::hub::Kind::Mod) {
        let what = format!("{} {}", if e.kind == crate::hub::Kind::Campaign { "campaign" } else { "map" }, e.id);
        if let Err(why) = hub.install(&catalog, &e.id, crate::i18n::Lang::Ru) {
            fail(what, format!("does not install: {why}"), &mut failures);
            continue;
        }
        let files = e.files_for("ru");
        let mut problem = None;
        for f in &files {
            // A package map (`.rzpack`) is installed in its own folder and opened as the game opens it.
            let package = f.name.to_lowercase().ends_with(".rzpack");
            let path = if package { crate::hub::packages_dir(&temp.0) } else { maps_dir.clone() }.join(&f.name);
            let load = || if package { crate::pack::open::open(&path, None, "ru", &install).map(|_| ()) } else { Scenario::load(&path).map(|_| ()).map_err(|e| e.to_string()) };
            match std::panic::catch_unwind(AssertUnwindSafe(load)) {
                Ok(Ok(())) => installed_maps.push((e.id.clone(), path.clone(), f.sha256.to_lowercase())),
                Ok(Err(err)) => problem = Some(format!("{}: does not load: {err}", f.name)),
                Err(p) => problem = Some(format!("{}: panic loading: {}", f.name, panic_text(&*p))),
            }
        }
        // A campaign marked partial may break off at a missing next map (its status note says why);
        // any other campaign must have every next map installed.
        let mut broke_off = None;
        if e.kind == crate::hub::Kind::Campaign && problem.is_none() {
            let installed: Vec<String> = std::fs::read_dir(&maps_dir).map(|r| r.filter_map(|x| x.ok()).map(|x| x.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
            for f in &files {
                let Ok(s) = Scenario::load(&maps_dir.join(&f.name)) else { continue };
                if !s.next_map.trim().is_empty() && !installed.contains(&s.next_map.trim().to_lowercase()) {
                    if e.status == crate::hub::Status::Partial {
                        broke_off = Some(format!("{} breaks off at {:?}", f.name, s.next_map));
                        continue;
                    }
                    problem = Some(format!("{}: its next map {:?} is not installed", f.name, s.next_map));
                    break;
                }
            }
        }
        match problem {
            Some(why) => fail(what, why, &mut failures),
            None => match broke_off {
                Some(note) => println!("{what}: ok (partial: {note}; {} files)", files.len()),
                None => println!("{what}: ok ({} files)", files.len()),
            },
        }
    }

    // Every installed map still has the catalog's bytes: a later entry with the same name would
    // have overwritten it.
    for (entry, path, sum) in &installed_maps {
        let on_disk = crate::update::sha256_file(path).unwrap_or_default();
        if on_disk != *sum {
            fail(format!("map file {}", path.display()), format!("the file of {entry} is no longer the catalog's (another entry took its name)"), &mut failures);
        }
    }

    println!(
        "summary: {mods} mods, {campaigns} campaigns, {maps} maps; {} failure(s); {:.1} s; temp hub {:.1} MB",
        failures.len(),
        t0.elapsed().as_secs_f64(),
        tree_bytes(&temp.0) as f64 / 1e6
    );
    assert!(failures.is_empty(), "{} failure(s) in the real catalog:\n{}", failures.len(), failures.join("\n"));
}
