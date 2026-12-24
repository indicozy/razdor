//! Opening a package's map as a game: the package read from its folder or `.rzpack`, checked, its
//! map compiled on the install, its story compiled for that map, and the package's hash. The game
//! plays the result; a save names the map by [`Opened::origin`] and finds the package again by its
//! hash, never from the save's path as it is.
//!
//! Studio S3-I: the first map only (no campaign, no routes, no travel points).

use std::path::{Path, PathBuf};

use super::check::check;
use super::compile::{self, Compiled};
use super::files::Files;
use super::load::Package;
use crate::dt::data::{ArtefactDef, UnitDef};
use crate::dt::dtm::Scenario;
use crate::dt::install::DtInstall;
use crate::rules::game::Game;
use crate::rules::save::{fnv1a, ScenarioRef};
use crate::rules::triggers::{self, Story};
use crate::trf;

/// A package's map, opened: what a game of it needs.
#[derive(Clone, Debug)]
pub struct Opened {
    /// The package's id and version (`package.toml`).
    pub id: String,
    pub version: String,
    /// The package's title: the manifest's `title` text in [`lang`] of the open, else in another
    /// language, else the id ([`title_of`]).
    pub title: String,
    /// The package's content hash ([`package_hash`]). It identifies the package in a save; the
    /// story's seed does not come from it ([`story_seed`]).
    pub hash: u64,
    /// The path the package was read from: its folder or its `.rzpack`.
    pub path: PathBuf,
    /// The map's id (its folder name).
    pub map: String,
    pub scenario: Scenario,
    /// The package's units and items, with their new ids (`Content::with_package`).
    pub units: Vec<UnitDef>,
    pub items: Vec<ArtefactDef>,
    /// `(new unit id, picture frame)` of each package unit with a picture.
    pub pictures: Vec<(u32, usize)>,
    /// The map's music (`music` in map.toml): a path under `music/` in the package, or none.
    pub music: Option<String>,
    /// The package's triggers and dialogs for this map.
    pub story: Story,
}

impl Opened {
    /// The map's title and its `[victory]` message, for the window of the story's `victory`; none
    /// when the map has no message.
    pub fn victory_words(&self) -> Option<(String, String)> {
        let slot = usize::from(self.scenario.header.victory_event).checked_sub(1)?;
        let event = self.scenario.events.get(slot)?;
        if event.message.trim().is_empty() {
            return None;
        }
        let title = event.title.strip_suffix("#VICTORY").unwrap_or(&event.title);
        Some((title.to_string(), event.message.clone()))
    }
}

/// The language the package's texts are read in: Russian when the game is, else English.
pub fn lang() -> &'static str {
    if matches!(crate::i18n::lang(), crate::i18n::Lang::Ru) {
        "ru"
    } else {
        "en"
    }
}

/// A package's title: the text of the manifest's `title` key in `lang`; with none in `lang`, the
/// text in another language (the first found); with none at all, the package's id.
pub fn title_of(package: &Package, lang: &str, key: &str, id: &str) -> String {
    let preferred = package.texts.get(lang).and_then(|t| t.get(key));
    let any = || package.texts.values().find_map(|t| t.get(key));
    preferred.or_else(any).filter(|s| !s.trim().is_empty()).cloned().unwrap_or_else(|| id.to_string())
}

/// The content hash of a package: FNV-1a over each file's path and bytes, in path order.
pub fn package_hash(files: &Files) -> u64 {
    let mut bytes = Vec::new();
    for path in files.paths() {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(files.get(path).unwrap_or_default());
        bytes.push(0);
    }
    fnv1a(&bytes)
}

/// The run seed a game is opened with when none is named.
pub const RUN_SEED: u32 = 1;

/// The seed of a package's story generator for a map and a run: FNV-1a over `id/map/run`, odd so
/// never zero. It comes from the package's id, never its content: a text or unit edit leaves every
/// battle and roll of the run as it was. (The content hash stays for the save's package check.)
pub fn story_seed(id: &str, map: &str, run: u32) -> u32 {
    (fnv1a(format!("{id}/{map}/{run}").as_bytes()) as u32) | 1
}

impl Opened {
    /// This map's story seeded for run `run` ([`story_seed`]); the rest of the map is unchanged.
    pub fn with_run(mut self, run: u32) -> Opened {
        self.story.seed = story_seed(&self.id, &self.map, run);
        self
    }
}

/// Reads the package at `path` and opens its first map (`map` names another) on `install`. The
/// errors are for a person: the package does not read or check, or the map does not compile.
/// The message for a package that needs a Razdor newer than this build, or None. Reads only `min_razdor`
/// from package.toml, leniently: the table's other fields may be ones this build does not know, so the
/// package is refused here before it is parsed (and before an unknown field would fail the parse).
pub fn too_new(files: &Files) -> Option<String> {
    let table: toml::Table = toml::from_str(files.text("package.toml")?).ok()?;
    let min = table.get("min_razdor")?.as_str()?;
    if !crate::cloud::merge::newer_version(min, env!("CARGO_PKG_VERSION")) {
        return None;
    }
    Some(trf!("This map needs Razdor {version} or newer: update the game.", version = min))
}

pub fn open(path: &Path, map: Option<&str>, lang: &str, install: &DtInstall) -> Result<Opened, String> {
    let files = Files::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(text) = too_new(&files) {
        return Err(text);
    }
    let hash = package_hash(&files);
    let (package, _) = Package::parse(files);
    let report = check(&package);
    if report.has_errors() {
        return Err(format!("{} does not check:\n{}", path.display(), report.to_text()));
    }
    let map_id = match map {
        Some(m) => m.to_string(),
        None => package.maps.keys().next().cloned().ok_or("the package has no map (maps/<id>/map.toml)")?,
    };
    let compiled = compile::compile(&package, install, lang, &map_id).map_err(|r| r.to_text())?;
    build(&package, hash, path, &map_id, compiled, lang)
}

/// The opened map from a compiled map of `package`: its story is compiled against the map's ids.
/// `hash` is the package's [`package_hash`]. The tests open packages this way without an install.
pub fn build(package: &Package, hash: u64, path: &Path, map: &str, compiled: Compiled, lang: &str) -> Result<Opened, String> {
    let manifest = package.manifest.as_ref().ok_or("the package has no package.toml")?;
    let story = triggers::compile(package, lang, map, &compiled.names, story_seed(&manifest.id, map, RUN_SEED)).map_err(|errors| errors.iter().map(|e| e.text()).collect::<Vec<_>>().join("\n"))?;
    Ok(Opened {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        title: title_of(package, lang, &manifest.title, &manifest.id),
        hash,
        path: path.to_path_buf(),
        map: map.to_string(),
        scenario: compiled.scenario,
        units: compiled.units,
        items: compiled.items,
        pictures: compiled.pictures,
        music: package.maps.get(map).and_then(|e| e.spec.as_ref()).and_then(|m| m.music.clone()),
        story,
    })
}

impl Opened {
    /// The reference a save names this map by.
    pub fn origin(&self) -> ScenarioRef {
        ScenarioRef::Pack { id: self.id.clone(), version: self.version.clone(), hash: self.hash, path: self.path.display().to_string(), map: self.map.clone() }
    }

    /// Starts the game of this map: its story is attached and its `game_start` moment raised (the
    /// events wait in `Game::drain_events`, as the scenario's opening events do).
    pub fn start(&self, g: &mut Game) {
        g.set_origin(self.origin());
        g.attach_story(self.story.clone());
        g.start_story();
    }

    /// Whether this is the package a save names: the same id, version, content hash and map. The
    /// path does not count: a save's path is a hint, and the package is found again by its hash.
    pub fn same_package(&self, origin: &ScenarioRef) -> bool {
        matches!(origin, ScenarioRef::Pack { id, version, hash, map, .. } if *id == self.id && *version == self.version && *hash == self.hash && *map == self.map)
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::pack::compile::compile_with;
    use crate::pack::compile::Base;
    use crate::pack::terrain::{encode_rgb, DEFAULT_PALETTE};
    use crate::rules::content::Content;

    /// The package `story-test` with one map `m`: a 50×50 meadow, a knight hero, a bandit army and
    /// a story. At the start a dialog «intro» (take, refuse); «take» sets `dread` to 2 and gives 50
    /// gold; each week with `dread` at 2 or more spawns the host `host` (militiamen, stand-ins for the dead) at (10, 10), once;
    /// beating the host is a victory.
    pub fn story_package() -> Package {
        let manifest = "id = \"story-test\"\nversion = \"0.1.0\"\nformat = 1\ntitle = \"story.title\"\nauthor = \"Razdor\"\nlicense = \"MIT\"\n";
        let map = "title = \"map.title\"\nstart_date = \"1300-04-01\"\nrelations = [[3,3,0,-3],[3,3,0,-3],[0,0,3,-3],[-3,-3,-3,3]]\n\n[hero]\ncell = [5, 5]\nclasses = [\"knight\"]\ngold = 100\ntroops = [{ unit = \"dt:militiaman\", level = 1, count = 3 }]\n\n[[army]]\nid = \"e\"\nname = \"army.e\"\ncell = [30, 30]\nfaction = \"enemy\"\nmodel = \"bandits\"\ntroops = [{ unit = \"robber\", level = 1, count = 2 }]\n\n[victory]\nkind = \"reach\"\ncell = [45, 45]\nmessage = \"win.message\"\n";
        let triggers = "[vars]\ndread = 0\n\n[[trigger]]\nid = \"start\"\nwhen = { event = \"game_start\" }\nthen = [ { dialog = \"intro\" } ]\n\n[[trigger]]\nid = \"take\"\nwhen = { event = \"dialog_choice\", dialog = \"intro\", choice = \"take\" }\nthen = [ { set = \"dread\", value = 2 }, { give_gold = 50 } ]\n\n[[trigger]]\nid = \"host\"\nwhen = { event = \"week_start\" }\nif = [ { var = \"dread\", op = \">=\", value = 2 } ]\nthen = [ { spawn_army = \"host\", at = [10, 10], faction = \"enemy\", model = 11, troops = [\"dt:militiaman\"] } ]\n\n[[trigger]]\nid = \"won\"\nwhen = { event = \"army_defeated\", army = \"host\" }\nthen = [ { victory = true } ]\n";
        let dialog = "[[dialog]]\nid = \"intro\"\ntitle = \"intro.title\"\ntext = \"intro.text\"\n\n[[dialog.choice]]\nid = \"take\"\ntext = \"intro.take\"\n\n[[dialog.choice]]\nid = \"refuse\"\ntext = \"intro.refuse\"\n";
        let texts = "[story]\ntitle = \"Story test\"\n\n[map]\ntitle = \"Map\"\n\n[intro]\ntitle = \"Intro\"\ntext = \"A rider waits.\"\ntake = \"Take the purse\"\nrefuse = \"Refuse\"\n\n[win]\nmessage = \"Won\"\n\n[army]\ne = \"Bandits\"\n";
        let mut f = Files::default();
        f.insert("package.toml", manifest);
        f.insert("texts/en.toml", texts);
        f.insert("maps/m/map.toml", map);
        f.insert("maps/m/terrain.png", encode_rgb(50, 50, |_, _| DEFAULT_PALETTE[6].1));
        f.insert("triggers/main.toml", triggers);
        f.insert("dialogs/intro.toml", dialog);
        // The army's unit is the package's own: the install lacks its id.
        f.insert("units/robber.toml", "[[unit]]\nid = \"robber\"\nbase = \"dt:militiaman\"\nname = \"army.e\"\n");
        Package::parse(f).0
    }

    /// The package's map `m` opened on the demo content.
    pub fn opened(pkg: &Package) -> Opened {
        let content = Content::builtin();
        let picture = |_: u32| -> Option<usize> { None };
        let base = Base { units: &content.units, items: &content.items, picture: &picture };
        let compiled = compile_with(pkg, &base, "en", "m").unwrap_or_else(|r| panic!("{}", r.to_text()));
        build(pkg, package_hash(&pkg.files), Path::new("story-test"), "m", compiled, "en").unwrap_or_else(|e| panic!("{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::files::Files;
    use crate::rules::game::Event;

    #[test]
    fn the_hash_follows_the_content_not_the_order() {
        let mut a = Files::default();
        a.insert("package.toml", "x");
        a.insert("texts/en.toml", "y");
        let mut b = Files::default();
        b.insert("texts/en.toml", "y");
        b.insert("package.toml", "x");
        assert_eq!(package_hash(&a), package_hash(&b));
        b.insert("package.toml", "z");
        assert_ne!(package_hash(&a), package_hash(&b));
    }

    #[test]
    fn the_story_seed_is_the_ids_map_and_run_not_the_content() {
        assert_eq!(story_seed("pkg", "brod", 1), story_seed("pkg", "brod", 1));
        assert_ne!(story_seed("pkg", "brod", 1), story_seed("pkg", "brod", 2), "the run seed counts");
        assert_ne!(story_seed("pkg", "brod", 1), story_seed("pkg", "salt", 1), "the map counts");
        assert_ne!(story_seed("pkg", "brod", 1), story_seed("other", "brod", 1), "the id counts");
        assert_eq!(story_seed("pkg", "brod", 3) & 1, 1, "odd, so never zero");
    }

    /// The map's `music` file is opened with the map; a map without one opens with none.
    #[test]
    fn the_map_music_is_opened_with_the_map() {
        let original = super::test_support::story_package();
        assert_eq!(super::test_support::opened(&original).music, None, "no music in the map");
        let mut files = original.files.clone();
        let map = std::str::from_utf8(files.get("maps/m/map.toml").expect("the map")).expect("UTF-8").to_string();
        files.insert("maps/m/map.toml", format!("music = \"music/theme.ogg\"\n{map}"));
        files.insert("music/theme.ogg", b"OggS\0 vorbis".to_vec());
        let (pkg, _) = Package::parse(files);
        assert_eq!(super::test_support::opened(&pkg).music.as_deref(), Some("music/theme.ogg"));
    }

    /// Two packages that differ only in a text file: the same story seed for the same map and run.
    #[test]
    fn a_text_edit_leaves_the_story_seed() {
        let original = super::test_support::story_package();
        let mut files = original.files.clone();
        let text = std::str::from_utf8(original.files.get("texts/en.toml").expect("the texts")).expect("UTF-8").to_string();
        files.insert("texts/en.toml", format!("{text}\n[extra]\nnote = \"An edit that changes no key the map uses.\"\n"));
        let (edited, _) = Package::parse(files);
        assert_ne!(package_hash(&original.files), package_hash(&edited.files), "the hash follows the edit");
        let a = super::test_support::opened(&original);
        let b = super::test_support::opened(&edited);
        assert_eq!(a.story.seed, b.story.seed, "the seed does not follow the content");
        assert_eq!(a.clone().with_run(5).story.seed, b.clone().with_run(5).story.seed, "the same run seed");
        assert_ne!(a.clone().with_run(5).story.seed, a.story.seed, "another run seed, another seed");
    }

    /// Plays `days` days of a package game on the real content: the hero fights whoever comes,
    /// answers yes to every question and takes the first choice of every story dialog. Returns the
    /// days played, the battles fought and whether the clock stopped short of the end (a softlock).
    fn play_package_days(g: &mut Game, days: u64) -> (u64, usize, bool) {
        use crate::rules::ai::real_maps::fight_it_out;
        use crate::rules::battle::Outcome;
        use crate::rules::clock::MINUTES_PER_DAY;
        use crate::rules::game::Event;
        let start = g.clock.total_minutes();
        let end = start + (days * MINUTES_PER_DAY) as f64;
        let (mut battles, mut calls, mut lost) = (0usize, 0u32, false);
        while g.clock.total_minutes() < end && calls < 200_000 {
            calls += 1;
            if g.pending_question().is_some() {
                g.answer_question(true);
                continue;
            }
            if g.foe.is_some() {
                battles += 1;
                if fight_it_out(g) == Outcome::Defeat {
                    lost = true;
                    g.world.armies.iter_mut().for_each(|a| a.ignore_until = f64::MAX);
                }
                continue;
            }
            if lost {
                g.world.armies.iter_mut().for_each(|a| a.ignore_until = f64::MAX);
            }
            for e in g.drain_events() {
                if let Event::Package(d) = e {
                    let choice = d.choices.first().cloned();
                    g.answer_story_dialog(&d.id, choice.as_deref());
                }
            }
            g.wait(4);
        }
        let played = ((g.clock.total_minutes() - start) / MINUTES_PER_DAY as f64) as u64;
        (played, battles, g.clock.total_minutes() < end)
    }

    /// Every package in `examples/packs` opens as a game on the real install and plays 30 days.
    /// Prints the check report and one line per package. Asserts no panic and that hello-story
    /// opens and plays 30 days; pepelnaya-marka may fail on the features cut this round (its
    /// failures are findings). Skipped without `RAZDOR_DT_DIR`.
    #[test]
    #[ignore]
    fn every_example_package_opens_and_plays_thirty_days() {
        use crate::dt::install::ENV_VAR;
        use crate::pack::diag::Severity;
        use crate::rules::content::{Content, HeroClass};
        use crate::rules::game::Game;
        use std::collections::BTreeMap;
        use std::panic::AssertUnwindSafe;
        use std::sync::Arc;
        let Some(dir) = std::env::var_os(ENV_VAR) else { return };
        let dt = DtInstall::load(Path::new(&dir)).unwrap();
        let base = Arc::new(Content::from_dt(&dt));
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs");
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&root).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
        folders.sort();
        let mut any_panic = false;
        let mut hello_plays = false;
        for folder in &folders {
            let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let files = match Files::from_dir(folder) {
                Ok(f) => f,
                Err(e) => {
                    println!("PACKAGE {name}: cannot read: {e}");
                    continue;
                }
            };
            let (package, _) = Package::parse(files);
            let report = check(&package);
            println!("--- check {name}\n{}", report.to_text());
            let mut codes: BTreeMap<String, usize> = BTreeMap::new();
            for d in report.diagnostics.iter().filter(|d| d.severity == Severity::Error) {
                *codes.entry(d.code.clone().unwrap_or_else(|| "-".into())).or_default() += 1;
            }
            let run = crate::diag::catching(|| std::panic::catch_unwind(AssertUnwindSafe(|| -> Result<(u64, usize, bool, usize), String> {
                let opened = open(folder, None, lang(), &dt)?;
                let content = Arc::new(base.with_package(opened.units.clone(), opened.items.clone()));
                let mut g = Game::from_scenario(content, &opened.scenario, HeroClass::Knight);
                opened.start(&mut g);
                let (days, battles, stalled) = play_package_days(&mut g, 30);
                Ok((days, battles, stalled, g.triggers.fired.len()))
            })));
            let panicked = run.is_err();
            any_panic |= panicked;
            let line = match &run {
                Ok(Ok((days, battles, stalled, fired))) => format!(
                    "opened yes, days played {days}{}, battles {battles}, triggers fired {fired}",
                    if *stalled { " (STALLED)" } else { "" }
                ),
                Ok(Err(e)) => format!("opened no: {}", e.replace('\n', " | ")),
                Err(_) => "opened no: panicked".to_string(),
            };
            if name == "hello-story" {
                hello_plays = matches!(&run, Ok(Ok((days, _, stalled, _))) if *days == 30 && !*stalled);
            }
            println!("PACKAGE {name}: check errors {codes:?} | {line} | panicked {panicked}");
        }
        assert!(!any_panic, "a package panicked (see the PACKAGE lines)");
        assert!(hello_plays, "hello-story opens and plays 30 days");
    }

    /// Prints the trace lines since `printed` (each once).
    fn route_print_trace(g: &Game, printed: &mut usize) {
        use crate::rules::triggers::Trace;
        let Some(trace) = g.triggers.trace.as_ref() else { return };
        for (at, t) in &trace[*printed..] {
            match t {
                Trace::Fired { trigger, moment } => println!("FIRED {trigger} (on {moment}) at minute {at}"),
                Trace::Dialog { id, choices } => println!("DIALOG {id} choices {choices:?} at minute {at}"),
                Trace::Answer { dialog, choice } => println!("ANSWER {dialog} {choice:?}"),
                Trace::Spawn { army } => println!("SPAWN {army} at minute {at}"),
                Trace::End(e) => println!("END {e:?} at minute {at}"),
                other => println!("TRACE {other:?} at minute {at}"),
            }
        }
        *printed = trace.len();
    }

    /// Answers what the story and the scripts ask (the first choice, «yes»), auto-plays a battle
    /// the hero walked into (`fight_it_out`, the AI on both sides), and prints the trace.
    /// `false` when the hero lost the battle.
    fn route_settle(g: &mut Game, events: Vec<Event>, printed: &mut usize) -> bool {
        use crate::rules::ai::real_maps::fight_it_out;
        use crate::rules::battle::Outcome;
        let mut queue = events;
        for _ in 0..10_000 {
            queue.extend(g.drain_events());
            if let Some(e) = (!queue.is_empty()).then(|| queue.remove(0)) {
                if let Event::Package(d) = e {
                    let choice = d.choices.first().cloned();
                    println!("DIALOG-ANSWER {} -> {:?}", d.id, choice);
                    queue.extend(g.answer_story_dialog(&d.id, choice.as_deref()));
                    route_print_trace(g, printed);
                }
                continue;
            }
            if g.pending_question().is_some() {
                queue.extend(g.answer_question(true));
                continue;
            }
            if g.foe.is_some() {
                let at = g.tile();
                if g.story.is_some() {
                    let mut b = g.start_battle();
                    if let Some(n) = g.story_stop_round() {
                        let low = play_to_stop(g, &mut b, n, &mut Fighting::Auto);
                        println!("STOP-BATTLE at ({}, {}) round {}: lowest hp player {}, enemy {}", at.0, at.1, b.round, low[0], low[1]);
                        let (events, off) = g.story_battle_round(n);
                        queue.extend(events);
                        route_print_trace(g, printed);
                        if off {
                            println!("CALLED OFF: hero at {:?}", g.tile());
                            continue;
                        }
                    }
                    b.auto_play_to_end();
                    g.resolve_battle(&b);
                    println!("BATTLE at ({}, {}): {:?}", at.0, at.1, b.outcome());
                    route_print_trace(g, printed);
                    if b.outcome() == Outcome::Defeat {
                        return false;
                    }
                    continue;
                }
                let o = fight_it_out(g);
                println!("BATTLE at ({}, {}): {o:?}", at.0, at.1);
                route_print_trace(g, printed);
                if o == Outcome::Defeat {
                    return false;
                }
                continue;
            }
            // The story's own wait (`wait_hours`), as the map screen starts it.
            if let Some(h) = g.take_story_wait() {
                println!("STORY-WAIT {h} h at minute {:.0}", g.clock.total_minutes());
                g.begin_wait(h);
            }
            if g.waiting() {
                queue.extend(g.tick(1.0));
                continue;
            }
            break;
        }
        route_print_trace(g, printed);
        true
    }

    /// Who plays the player's side of a battle that stops for the story.
    enum Fighting {
        /// The hero's auto-battle.
        Auto,
        /// Any legal action, by chance.
        Random(crate::rules::rng::Rng),
        /// Always the weakest enemy in reach (the lowest hp), to try to kill one.
        Focus,
    }

    /// The lowest share of hp a side's fighter fell to: `hp/max name`.
    struct Low(f32, String, usize);

    impl std::fmt::Display for Low {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{:.0}% ({}), dead {}", self.0 * 100.0, self.1, self.2)
        }
    }

    /// Plays `b` as the battle screen does up to the start of round `n` (or its end). Returns the
    /// lowest hp share and the dead of the player's side, then of the enemy's.
    fn play_to_stop(g: &mut Game, b: &mut crate::rules::battle::Battle, n: u32, how: &mut Fighting) -> [Low; 2] {
        use crate::rules::battle::{Outcome, Team};
        let mut low = [Low(1.0, "all whole".into(), 0), Low(1.0, "all whole".into(), 0)];
        b.begin();
        for _ in 0..5000 {
            if b.outcome() != Outcome::Ongoing || b.round >= n {
                break;
            }
            let mine = b.active().filter(|&i| b.fighters[i].team == Team::Player);
            match (mine, &mut *how) {
                (Some(i), Fighting::Focus) => {
                    let foe = b.targets(i).into_iter().filter(|&t| b.fighters[t].team == Team::Enemy).min_by_key(|&t| b.fighters[t].hp);
                    match foe {
                        Some(t) if b.act(t).is_ok() => {}
                        _ => drop(b.hero_auto_step()),
                    }
                }
                (Some(i), Fighting::Random(rng)) => {
                    let (targets, moves) = (b.targets(i), b.moves(i));
                    let k = rng.random((targets.len() * 3 + moves.len() + 1) as i32) as usize;
                    let done = if k < targets.len() * 3 {
                        b.act(targets[k / 3]).is_ok()
                    } else {
                        moves.get(k - targets.len() * 3).is_some_and(|&to| b.move_active(to).is_ok())
                    };
                    if !done {
                        b.skip();
                    }
                }
                _ => drop(b.hero_auto_step()),
            }
            g.battle_write_back(b);
            for (side, team) in low.iter_mut().zip([Team::Player, Team::Enemy]) {
                for f in b.fighters.iter().filter(|f| f.team == team) {
                    let share = f.hp.max(0) as f32 / f.max_hp().max(1) as f32;
                    if share < side.0 {
                        (side.0, side.1) = (share, format!("{}/{} {}", f.hp, f.max_hp(), f.name));
                    }
                }
                side.2 = b.fighters.iter().filter(|f| f.team == team && f.hp <= 0).count();
            }
        }
        low
    }

    /// A copy of the example package with `package.toml` edited by `edit`.
    fn example_with(edit: impl Fn(&str) -> String) -> Files {
        let mut files = Files::from_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/hello-story")).unwrap();
        let text = edit(files.text("package.toml").unwrap());
        files.insert("package.toml", text);
        files
    }

    #[test]
    fn a_package_that_needs_a_newer_razdor_is_refused_before_its_other_fields_are_read() {
        // An unknown field would fail the whole parse: the version text comes first.
        let newer = example_with(|t| format!("future_field = 1\nmin_razdor = \"999.0.0\"\n{t}"));
        assert_eq!(too_new(&newer).as_deref(), Some("This map needs Razdor 999.0.0 or newer: update the game."));
    }

    #[test]
    fn a_package_that_needs_this_razdor_or_an_older_one_is_not_refused() {
        let ours = env!("CARGO_PKG_VERSION");
        assert_eq!(too_new(&example_with(|t| format!("min_razdor = \"{ours}\"\n{t}"))), None);
        assert_eq!(too_new(&example_with(|t| format!("min_razdor = \"0.0.1\"\n{t}"))), None);
        // A mark that is not a version, and a package.toml that does not parse, are not this check's business.
        assert_eq!(too_new(&example_with(|t| format!("min_razdor = \"soon\"\n{t}"))), None);
        assert_eq!(too_new(&example_with(|_| "not = [toml".to_string())), None);
        assert_eq!(too_new(&example_with(|t| t.to_string())), None);
    }

    /// Plays the first battle of a package that stops for its story, for every class the map
    /// offers: by the auto-battle, by always hitting the weakest enemy, and by chance
    /// `RAZDOR_PACK_RUNS` times (200). A battle draws no random numbers, so only the player's choices
    /// differ. Prints how low each side fell and how many died. Env as `play_route_from_env`.
    #[test]
    #[ignore]
    fn story_battle_deaths_from_env() {
        use crate::dt::install::ENV_VAR;
        use crate::rules::content::{Content, HeroClass};
        use std::sync::Arc;
        let folder = PathBuf::from(std::env::var_os("RAZDOR_PACK_PLAY").expect("RAZDOR_PACK_PLAY is not set"));
        let dt = DtInstall::load(Path::new(&std::env::var_os(ENV_VAR).expect("RAZDOR_DT_DIR is not set"))).unwrap();
        let runs: u32 = std::env::var("RAZDOR_PACK_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        let opened = open(&folder, None, lang(), &dt).unwrap_or_else(|e| panic!("open: {e}"));
        let content = Arc::new(Content::from_dt(&dt).with_package(opened.units.clone(), opened.items.clone()));
        for (class, offered) in HeroClass::ALL.into_iter().zip(opened.scenario.header.offered_classes()) {
            if !offered {
                continue;
            }
            let mut worst = [Low(1.0, "all whole".into(), 0), Low(1.0, "all whole".into(), 0)];
            let mut early = 0;
            for run in 0..runs + 2 {
                let mut g = Game::from_scenario(content.clone(), &opened.scenario, class);
                opened.start(&mut g);
                assert!(g.foe.is_some(), "the story starts a battle");
                let mut b = g.start_battle();
                let n = g.story_stop_round().expect("the battle has a stop");
                let mut how = match run {
                    0 => Fighting::Auto,
                    1 => Fighting::Focus,
                    k => Fighting::Random(crate::rules::rng::Rng::new(k * 7919)),
                };
                let low = play_to_stop(&mut g, &mut b, n, &mut how);
                if run < 2 {
                    let sides: Vec<String> = b.fighters.iter().map(|f| format!("{:?} {} {}/{}", f.team, f.name, f.hp, f.max_hp())).collect();
                    println!("{class:?} {}: player {}, enemy {}, round {}\n  {}", ["auto", "focus"][run as usize], low[0], low[1], b.round, sides.join(", "));
                }
                early += usize::from(b.round < n);
                for (w, l) in worst.iter_mut().zip(low) {
                    w.2 += l.2;
                    if l.0 < w.0 {
                        (w.0, w.1) = (l.0, l.1);
                    }
                }
            }
            println!("{class:?} over {} runs: player lowest {}, enemy lowest {}, ended early {early}", runs + 2, worst[0], worst[1]);
        }
    }

    /// How one route line ended.
    #[derive(Debug, PartialEq, Eq)]
    enum Leg {
        Arrived,
        Unreachable,
        Timeout,
        Dead,
    }

    /// The explored cell a click can target that is nearer to `to` than the hero is, the nearest
    /// such to `to`. `None` when the hero stands at the closest point he can reach.
    fn route_frontier(g: &Game, to: crate::rules::map::Tile) -> Option<crate::rules::map::Tile> {
        let dist = |a: crate::rules::map::Tile, b: crate::rules::map::Tile| (a.0 - b.0).abs().max((a.1 - b.1).abs());
        let here = dist(g.tile(), to);
        let (w, h) = (g.world.map.w, g.world.map.h);
        let mut best: Option<(i32, crate::rules::map::Tile)> = None;
        for y in 0..h {
            for x in 0..w {
                let t = (x, y);
                let k = dist(t, to);
                if k < here && best.is_none_or(|(bk, _)| k < bk) && g.can_target(t) {
                    best = Some((k, t));
                }
            }
        }
        best.map(|(_, t)| t)
    }

    /// Walks the hero to `to` with the game's own planner (`set_destination`, then `tick`), as a
    /// click does; re-plans after a stop, like the replay walker.
    fn route_walk(g: &mut Game, to: crate::rules::map::Tile, printed: &mut usize) -> Leg {
        for _ in 0..400 {
            if g.tile() == to {
                return Leg::Arrived;
            }
            if !g.moving() && !g.set_destination(to) {
                // The planner targets explored cells only: walk to the fog's edge nearest `to`
                // (a normal click, the hero sees more on the way), then ask again.
                let Some(step) = route_frontier(g, to) else { return Leg::Unreachable };
                println!("FRONTIER {step:?} on the way to {to:?}");
                if !g.set_destination(step) {
                    return Leg::Unreachable;
                }
            }
            for _ in 0..2000 {
                let ev = g.tick(1.0);
                if !route_settle(g, ev, printed) || g.hero().hp <= 0 {
                    return Leg::Dead;
                }
                if !g.moving() {
                    break;
                }
            }
        }
        if g.tile() == to {
            Leg::Arrived
        } else {
            Leg::Timeout
        }
    }

    /// Waits `days` days (the game's wait, battles and dialogs answered as they come).
    fn route_wait_days(g: &mut Game, days: u64, printed: &mut usize) -> Leg {
        use crate::rules::clock::MINUTES_PER_DAY;
        let end = g.clock.total_minutes() + (days * MINUTES_PER_DAY) as f64;
        for _ in 0..200_000 {
            if g.clock.total_minutes() >= end {
                return Leg::Arrived;
            }
            let ev = g.wait(4);
            if !route_settle(g, ev, printed) || g.hero().hp <= 0 {
                return Leg::Dead;
            }
        }
        Leg::Timeout
    }

    /// Walks to the army the story calls `id` until it is met (`hero_meets_army`), following it.
    fn route_meet(g: &mut Game, id: &str, printed: &mut usize) -> Leg {
        use crate::rules::triggers::Trace;
        let Some(army) = g.story.as_ref().and_then(|s| s.army_names.iter().find(|(_, n)| *n == id).map(|(k, _)| *k)) else {
            panic!("no army `{id}` in the story");
        };
        let met = format!("hero_meets_army {id}");
        let from = *printed;
        for _ in 0..3000 {
            let Some(at) = g.world.armies.iter().find(|a| a.id == army).map(|a| a.tile(&g.world.map)) else {
                return Leg::Unreachable;
            };
            if !g.set_destination(at) {
                let ev = g.wait(1);
                if !route_settle(g, ev, printed) {
                    return Leg::Dead;
                }
            }
            for _ in 0..3 {
                let ev = g.tick(1.0);
                if !route_settle(g, ev, printed) {
                    return Leg::Dead;
                }
                let trace = g.triggers.trace.as_deref().unwrap_or_default();
                if trace[from.min(trace.len())..].iter().any(|(_, t)| matches!(t, Trace::Fired { moment, .. } if *moment == met)) {
                    g.stop();
                    return Leg::Arrived;
                }
            }
        }
        Leg::Timeout
    }

    /// Every army on the map: its story name (or id), cell and goal.
    fn route_where(g: &Game) {
        for a in &g.world.armies {
            let name = g.story.as_ref().and_then(|s| s.army_names.get(&a.id).cloned()).unwrap_or_else(|| a.id.to_string());
            println!("ARMY {name} at {:?}", a.tile(&g.world.map));
        }
    }

    /// Plays a package's route at the rules level, no window. Env: `RAZDOR_DT_DIR` (the install),
    /// `RAZDOR_PACK_PLAY` (the package folder), `RAZDOR_PACK_ROUTE` (a text file, one `x,y` waypoint
    /// per line; `#` lines are comments, `wait N` waits N days, `hours N` N hours, `meet ID` walks to an army of
    /// the story until it is met, `where` prints the armies, `expect VAR VALUE` checks a story variable). Each waypoint is walked with the
    /// normal planner; an unreachable one is reported and skipped. Prints each fired trigger, each
    /// dialog and its answer (the first choice), each battle (auto-played) and the ending. Stops
    /// when the hero dies. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn play_route_from_env() {
        use crate::dt::install::ENV_VAR;
        use crate::rules::content::{Content, HeroClass};
        use crate::rules::game::Game;
        use crate::rules::map::Tile;
        use std::sync::Arc;
        let folder = PathBuf::from(std::env::var_os("RAZDOR_PACK_PLAY").expect("RAZDOR_PACK_PLAY is not set"));
        let route_file = PathBuf::from(std::env::var_os("RAZDOR_PACK_ROUTE").expect("RAZDOR_PACK_ROUTE is not set"));
        let dt_dir = std::env::var_os(ENV_VAR).expect("RAZDOR_DT_DIR is not set");
        let route = std::fs::read_to_string(&route_file).unwrap_or_else(|e| panic!("route file: {e}"));
        let dt = DtInstall::load(Path::new(&dt_dir)).unwrap();
        let base = Arc::new(Content::from_dt(&dt));
        let opened = open(&folder, None, lang(), &dt).unwrap_or_else(|e| panic!("open: {e}"));
        let content = Arc::new(base.with_package(opened.units.clone(), opened.items.clone()));
        let mut g = Game::from_scenario(content, &opened.scenario, HeroClass::Knight);
        g.triggers.trace = Some(Vec::new());
        opened.start(&mut g);
        let mut printed = 0usize;
        route_settle(&mut g, Vec::new(), &mut printed);
        let mut unreachable: Vec<String> = Vec::new();
        let mut dead = false;
        for (n, raw) in route.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line == "where" {
                route_where(&g);
                continue;
            }
            if let Some((var, value)) = line.strip_prefix("expect ").and_then(|r| r.split_once(' ')) {
                let is = g.story_var(var).map(|v| format!("{v:?}")).unwrap_or_default();
                let bare = is.trim_end_matches(')').rsplit('(').next().unwrap_or_default().to_string();
                assert_eq!(bare, value.trim(), "route line {}: the variable {var}", n + 1);
                continue;
            }
            let leg = if let Some(id) = line.strip_prefix("meet ") {
                route_meet(&mut g, id.trim(), &mut printed)
            } else if let Some(h) = line.strip_prefix("hours ") {
                let ev = g.wait(h.trim().parse().unwrap_or_else(|_| panic!("route line {}: bad hours", n + 1)));
                if route_settle(&mut g, ev, &mut printed) { Leg::Arrived } else { Leg::Dead }
            } else if let Some(days) = line.strip_prefix("wait ") {
                let days: u64 = days.trim().parse().unwrap_or_else(|_| panic!("route line {}: bad wait", n + 1));
                route_wait_days(&mut g, days, &mut printed)
            } else {
                let (x, y) = line.split_once(',').unwrap_or_else(|| panic!("route line {}: want x,y", n + 1));
                let to: Tile = (
                    x.trim().parse().unwrap_or_else(|_| panic!("route line {}: bad x", n + 1)),
                    y.trim().parse().unwrap_or_else(|_| panic!("route line {}: bad y", n + 1)),
                );
                route_walk(&mut g, to, &mut printed)
            };
            println!("LEG {} {line}: {leg:?} (hero at {:?}, minute {:.0})", n + 1, g.tile(), g.clock.total_minutes());
            match leg {
                Leg::Unreachable => unreachable.push(line.to_string()),
                Leg::Dead => {
                    dead = true;
                    break;
                }
                _ => {}
            }
        }
        route_print_trace(&g, &mut printed);
        println!("FIRED ONCE IDS: {:?}", g.triggers.fired);
        println!("UNREACHABLE WAYPOINTS: {unreachable:?}");
        println!("HERO DIED: {dead}");
        println!("STORY END: {:?}", g.story_end());
    }
}

/// Razdor's package feature: the title of a package is the manifest's title text, in the language
/// the package is opened in, falling back to another language and then to the id.
#[cfg(test)]
mod title_tests {
    use super::*;
    use crate::pack::files::Files;

    fn hello_story() -> Package {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/hello-story");
        Package::parse(Files::load(&dir).expect("the example package reads")).0
    }

    #[test]
    fn the_title_is_the_manifest_title_in_the_language() {
        let p = hello_story();
        assert_eq!(title_of(&p, "ru", "story.title", "hello-story"), "Привет, история");
        assert_eq!(title_of(&p, "en", "story.title", "hello-story"), "Hello, story");
    }

    #[test]
    fn a_title_missing_in_the_language_comes_from_another_language() {
        let mut p = hello_story();
        p.texts.get_mut("en").expect("en texts").remove("story.title");
        assert_eq!(title_of(&p, "en", "story.title", "hello-story"), "Привет, история");
    }

    #[test]
    fn with_no_title_text_the_title_is_the_id() {
        let mut p = hello_story();
        p.texts.clear();
        assert_eq!(title_of(&p, "en", "story.title", "hello-story"), "hello-story");
    }
}
