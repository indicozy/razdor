//! macroquad presentation layer. Reads rules state and calls rules methods.
pub mod assets;
pub mod audio;
pub mod bench;
pub mod bench_autorun;
pub mod bench_view;
pub mod debug_banner;
pub mod analytics;
pub mod battle_view;
pub mod building_view;
mod ads;
pub mod chrome;
pub mod recording;
pub mod clock;
pub mod console;
pub mod cursor;
pub mod custom_battle;
pub mod dialog;
pub mod display;
pub mod frame_state;
pub mod perf_analytics;
pub mod perf_log;
pub mod quality_preset;
pub mod atlas_cut;
pub mod dt_art;
pub mod dt_font;
pub mod daylight;
pub mod lights;
pub mod editor;
pub mod game_bar;
pub mod gamepad;
pub mod fake_touch;
pub mod gestures;
pub mod gif_player;
pub mod hall_ink;
pub mod hotkeys;
pub mod hub_view;
pub mod input;
pub mod item_filter;
pub mod item_pull;
pub mod item_text;
pub mod evo_tree;
pub mod items_view;
pub mod jukebox;
pub mod keymap;
pub mod lacking;
pub mod map_lacking;
pub mod language;
pub mod game_import;
pub mod launch;
pub mod main_menu;
pub mod menu_art;
pub mod menu_backdrop;
pub mod map_import;
pub mod frame_cap;
pub mod map_anim;
pub mod map_freeze;
pub mod map_scale;
pub mod memo;
pub mod minimap;
pub mod living;
pub mod holiday;
pub mod holiday_start;
pub mod en_pack;
pub mod holiday_map;
pub mod holiday_frame;
pub mod holiday_windows;
pub mod cloud_shadow;
pub mod crt;
pub mod mist;
pub mod new_game;
pub mod pan;
pub mod photo;
pub mod render_cache;
pub mod replay_floor;
pub mod static_draw;
pub mod popup;
pub mod prep_line;
pub mod rest;
pub mod cloud_store;
pub mod cloud_view;
pub mod saves;
pub mod screens;
pub mod session;
pub mod script_font;
pub mod gpu_probe;
pub mod shadow;
pub mod sharp;
pub mod sprite_alpha;
pub mod sprite_fog;
pub mod snapshot;
pub mod spell_badges;
pub mod spellbook;
pub mod story;
pub mod summary;
pub mod subtract16;
pub mod text_probe;
pub mod touch_probe;
pub mod touchpad;
pub mod terrain;
pub mod text_edit;
pub mod typography;
pub mod unit_drag;
pub mod unit_sheet;
pub mod update_view;
pub mod trailer;
pub mod view25;
pub mod watch;
#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "android")]
pub mod transfer;
#[cfg(target_os = "ios")]
pub mod ios;
pub mod saves_move;
pub mod telemetry_view;
pub mod mobile;
pub mod water;
pub mod weather;
pub mod widgets;
pub mod window_layout;
pub mod world_view;
#[cfg(feature = "studio")]
pub mod studio;

use razdor::local;
use std::collections::VecDeque;

use input::is_key_pressed;
use keymap::Action;
use std::path::PathBuf;
use std::sync::Arc;

use razdor::dt::dtm::Scenario;
use razdor::i18n::{n_, tr};
use razdor::rules::content::Content;
use razdor::rules::formation::Formation;
use razdor::rules::events::EventOutcome;
use razdor::rules::game::{Foe, Game};
use razdor::rules::save::{self, Install};
use razdor::rules::script::ScriptEnd;
use razdor::rules::world::LocationKind;

use assets::Assets;
use audio::{Audio, Cue, Mood};
use battle_view::BattleView;
use building_view::BuildingView;
use dialog::{Close, Dialog};
use world_view::MapView;

pub enum Screen {
    /// The original's main menu (the first screen).
    MainMenu,
    /// The authors' window over the main menu, opened at this time (`get_time`).
    Authors(f64),
    /// The settings window over the main menu.
    Options,
    /// The built-in demo or a map of the install.
    ScenarioSelect,
    /// "Обучающий сценарий": the offer to play the tutorial, before the first new game.
    TutorialOffer,
    /// Hero class for the demo (`None`) or for `scenarios[i]`.
    ClassSelect { scenario: Option<usize> },
    WorldMap,
    /// The window of the building the hero stands in.
    Building(BuildingView),
    /// Hero and army screen: selected squad member, backpack scroll, and the building window
    /// "Back" returns to (the map if none).
    Squad { selected: items_view::ArmySel, scroll: usize, back: Option<BuildingView> },
    Battle(Box<BattleView>),
    /// The journal: its tab, selected line and scrolling.
    /// The hero window (the bar's flag, the original's side window 5).
    Hero(items_view::HeroView),
    /// The spell book, with the selected cell, its page and its filter.
    Spellbook { selected: usize, page: usize, filter: spellbook::BookFilter },
    /// "Выход из игры" over the map (the bar's X, Esc); `true` while the restart question
    /// is open.
    Menu(bool),
    /// The settings window over the map (the bar's gears).
    Settings,
    Save(saves::SaveView),
    Load(saves::LoadView),
    Victory,
    /// The «Итоги» page of a map (`ui::summary`), after a map ends or from the chronicle tab.
    Summary(Box<summary::View>),
    /// The replay's watching screen (`ui::watch`): «Выход» returns to the screen it was opened from.
    Watch(Box<watch::WatchView>),
    /// The map editor (`ui::editor`).
    Editor,
    /// Razdor Studio, the package editor (`ui::studio`).
    #[cfg(feature = "studio")]
    Studio,
    /// The custom battle setup over the main menu (`ui::custom_battle`).
    CustomSetup,
    /// A round of a custom battle.
    CustomBattle(Box<BattleView>),
    /// "Maps and mods", the hub's window over the main menu (`ui::hub_view`).
    Hub(Box<hub_view::HubView>),
}

/// A map's list entry. `catalog_lang`: the hub's language tag of the file, if its catalog gives one
/// (`hub::cached_file_langs`). The language is read here, once per entry (`dt::map_lang`).
fn load_entry(m: &razdor::dt::install::MapEntry, catalog_lang: Option<&str>) -> Option<ScenarioEntry> {
    match m.load() {
        Ok(scenario) => {
            let file_name = m.path.file_name().and_then(|f| f.to_str()).unwrap_or(&m.name);
            let lang = razdor::dt::map_lang::language_of(catalog_lang, razdor::dt::map_lang::of_scenario(&scenario), file_name);
            Some(ScenarioEntry { file: m.name.clone(), path: m.path.clone(), scenario, base_game: false, lang, package: None })
        }
        Err(e) => {
            razdor::diag!("{}: {e}", m.name);
            None
        }
    }
}

/// The maps installed from the hub (`razdor::hub`), after the install's in the new-game list: the
/// ones the list shows (`MapGate`, `map_group`: the mod played's, and with a mod played the base
/// game's, flagged `base_game`), each once, not where the install has the same map (the same bytes).
fn hub_entries(install: Option<&razdor::dt::install::DtInstall>) -> Vec<ScenarioEntry> {
    let Some(dir) = razdor::hub::local_dir() else { return Vec::new() };
    let gate = razdor::hub::MapGate::read(&dir);
    let install_maps: Vec<PathBuf> = install.iter().flat_map(|d| d.maps.iter()).map(|m| m.path.clone()).collect();
    let install = razdor::hub::InstallMaps::new(&install_maps);
    let langs = razdor::hub::cached_file_langs(&dir);
    // A map whose file is missing, changed or unreadable is not listed until it is fetched again
    // (`hub::Hub::repair_maps`, started at launch and after each change): it is never played damaged.
    let damaged = razdor::hub::damaged_map_files(&dir);
    razdor::editor::files::list_dir(&razdor::hub::maps_dir(&dir))
        .iter()
        .filter_map(|m| {
            if damaged.contains(&m.path) {
                return None;
            }
            let group = gate.group(&m.name, install.has_same(&m.path));
            let catalog_lang = m.path.file_name().and_then(|f| f.to_str()).and_then(|f| langs.get(&f.to_ascii_lowercase()));
            (group != razdor::hub::MapGroup::Hidden).then(|| load_entry(m, catalog_lang.map(String::as_str)).map(|e| ScenarioEntry { base_game: group == razdor::hub::MapGroup::Base, ..e })).flatten()
        })
        .collect()
}

/// The hub's damaged maps are fetched again on a worker at launch (`Hub::repair_maps`: nothing
/// is fetched when all are intact); the App takes the result on the UI thread (`poll_map_repair`).
fn start_map_repair() -> Option<std::sync::mpsc::Receiver<razdor::hub::MapRepair>> {
    let local = razdor::hub::local_dir()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("hub-maps".into())
        .spawn(move || {
            let hub = razdor::hub::Hub { source: razdor::hub::Source::from_env(), local };
            let _ = tx.send(hub.repair_maps());
        })
        .ok()?;
    Some(rx)
}

/// The installed mods (id and title) for the new-game window's picker.
fn hub_mods() -> Vec<(String, razdor::hub::Text)> {
    razdor::hub::local_dir().map(|dir| razdor::hub::installed_mods(&dir)).unwrap_or_default()
}

/// The mod the game plays, if any.
fn hub_active() -> Option<String> {
    razdor::hub::local_dir().and_then(|dir| razdor::hub::active_mod(&dir))
}

/// A mod switch on its worker (1441): the mod's folder is built and the install read there, and
/// the App applies the result on the UI thread (`poll_mod_switch`). The new-game window waits for
/// it and starts nothing meanwhile, so a folder is never played half-built.
struct ModSwitch {
    /// The mod asked for (`None`: the base game).
    id: Option<String>,
    job: std::sync::mpsc::Receiver<ModBuilt>,
}

/// What a mod switch's worker made.
struct ModBuilt {
    /// The folder built (`razdor::hub::use_mod`), or why not.
    built: Result<(), ModFault>,
    /// Whether the mod's damaged files were restored first (`Hub::repair_mod`).
    repaired: bool,
    /// The install read again (the mod's folder when it plays), if it reads.
    install: Option<razdor::dt::install::DtInstall>,
    /// The scenario list of that install (`scenarios_of`).
    scenarios: Vec<ScenarioEntry>,
}

/// Why a mod does not play: its files could not be restored, or its folder does not build.
enum ModFault {
    Repair(String),
    Play(String),
}

/// The worker's work of a mod switch: the choice `id` made (its folder built, `use_mod`; only
/// when that fails are its damaged files restored, `Hub::repair_mod`, and the build tried again),
/// then the install read again and its scenario list. A choice that does not build reads nothing.
fn build_mod(local: &std::path::Path, base: &std::path::Path, id: Option<&str>) -> ModBuilt {
    let mut repaired = false;
    let mut built = razdor::hub::use_mod(local, base, id).map(|_| ()).map_err(ModFault::Play);
    if let (Some(mod_id), Err(_)) = (id, &built) {
        let hub = razdor::hub::Hub { source: razdor::hub::Source::from_env(), local: local.to_path_buf() };
        match hub.repair_mod(mod_id) {
            Ok(true) => {
                repaired = true;
                built = razdor::hub::use_mod(local, base, id).map(|_| ()).map_err(ModFault::Play);
            }
            Ok(false) => {}
            Err(e) => return ModBuilt { built: Err(ModFault::Repair(e)), repaired: false, install: None, scenarios: Vec::new() },
        }
    }
    if built.is_err() {
        return ModBuilt { built, repaired: false, install: None, scenarios: Vec::new() };
    }
    razdor::dt::preload::forget_ready();
    let install = match razdor::dt::install::DtInstall::from_env() {
        Ok(install) => Some(install),
        Err(e) => {
            razdor::diag!("Discord Times install not usable, using placeholders: {e}");
            None
        }
    };
    let scenarios = scenarios_of(install.as_ref());
    ModBuilt { built, repaired, install, scenarios }
}

/// A worker's result once it is there: `None` while it runs; `Err` when it ended without one.
fn finished<T>(job: &std::sync::mpsc::Receiver<T>) -> Option<Result<T, ()>> {
    match job.try_recv() {
        Ok(v) => Some(Ok(v)),
        Err(std::sync::mpsc::TryRecvError::Empty) => None,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(())),
    }
}

/// A scenario of the player's install, loaded for the select screen.
/// The play log's line for a game that starts: how, the map, the hero, the money.
pub(super) fn play_game_line(game: &Game, how: &str) -> String {
    let map = match &game.origin {
        Some(save::ScenarioRef::Map { file, .. }) => file.clone(),
        Some(save::ScenarioRef::Pack { id, map, .. }) => format!("{id}/{map}"),
        Some(save::ScenarioRef::Demo) | None => "demo".into(),
    };
    format!(
        "GAME {how}: map «{map}», hero {} «{}» at {:?}, gold {}, mana {}, squad {}",
        game.hero().name(&game.content),
        game.hero_name.clone().unwrap_or_default(),
        game.tile(),
        game.gold,
        game.mana,
        game.squad.len()
    )
}

pub struct ScenarioEntry {
    /// File name without the extension.
    pub file: String,
    pub path: PathBuf,
    pub scenario: Scenario,
    /// A hub map made for the base game, listed while a mod is played (1445b): under the new-game
    /// list's «Карты обычной игры» group. False for every other map.
    pub base_game: bool,
    /// The map's language (`dt::map_lang`): the new-game list's language filter.
    pub lang: razdor::dt::map_lang::MapLang,
    /// Razdor's package feature: the package the entry plays (its map is the package's first or
    /// named one). None for every map; a package entry is never saved or restarted as a map file.
    pub package: Option<PackageRef>,
}

impl ScenarioEntry {
    /// The units and items the map names that `content` lacks, when there are any: such a map is not started (the
    /// game would panic on them). None for a package: its units are its own, checked with them when it starts
    /// (`App::start_package`).
    pub fn lacking(&self, content: &Content) -> Option<razdor::rules::map_refs::Unknown> {
        if self.package.is_some() {
            return None;
        }
        Some(razdor::rules::map_refs::unknown(&self.scenario, content)).filter(|u| !u.is_empty())
    }
}

/// A listed package (`package_entries`): its file or folder, its id and the map the entry plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageRef {
    pub path: PathBuf,
    pub id: String,
    pub map: String,
}

/// The map music's rotation as the original runs it (interface.md §13): the last pick, when
/// the next change is due (in macroquad's clock, seconds), and whether a won battle's triumph
/// is playing (the world map waits for it; closing a dialog changes the track at once).
#[derive(Default)]
struct MapMusic {
    pick: usize,
    due: f64,
    triumph: bool,
}

pub struct App {
    pub assets: Assets,
    /// The built-in demo content.
    pub demo: Arc<Content>,
    /// Content of the player's install, if present.
    pub dt_content: Option<Arc<Content>>,
    /// Maps of the install (read at start, never written).
    pub scenarios: Vec<ScenarioEntry>,
    pub game: Option<Game>,
    pub screen: Screen,
    /// One-line notice shown on the world map / town screens.
    pub message: Option<String>,
    /// The holiday switch's worker (`holiday_start`), and whether it was tried since the last turn-on.
    holiday_job: Option<std::sync::mpsc::Receiver<Result<holiday_start::Start, String>>>,
    holiday_tried: bool,
    /// The holiday update check waited for the cached catalog (`holiday_start::Start::stale`): it runs again
    /// when the launch's fresh catalog comes.
    holiday_stale: bool,
    /// The mods updated in the Hub window (`hub_view::HubView::updated`), taken once the window closed.
    hub_updated: Vec<String>,
    /// The switch as the App last acted on it (`holiday::edge`), and whether the welcome opens on success.
    holiday_seen: bool,
    holiday_greet: bool,
    /// The last `holiday::game_generation` the App took notice of (the live reload hook).
    holiday_generation: u64,
    /// The Christmas mod the holiday switch is switching to (`holiday_start`), until the game plays it
    /// (`holiday_switch_check`).
    holiday_awaiting: Option<String>,
    /// The English maps pack's worker (`en_pack`), whether it was tried for this trigger (a launch, a switch to
    /// English) and the interface language the App last saw.
    en_job: Option<std::sync::mpsc::Receiver<Result<bool, String>>>,
    en_tried: bool,
    en_seen: Option<razdor::i18n::Lang>,
    /// Modal windows waiting to be read (noon reports, victories), first on top.
    pub dialogs: VecDeque<Dialog>,
    pub map_view: MapView,
    /// A save file the load window picked: loaded after the frame.
    pub pending_load: Option<PathBuf>,
    /// Why the last load failed (shown in the load window).
    pub load_error: Option<String>,
    pub audio: Audio,
    /// The map music's rotation (`rules::music`).
    map_music: MapMusic,
    /// The screen of the last frame, to hear windows open and battles begin.
    last_screen: Option<std::mem::Discriminant<Screen>>,
    /// Whether the last frame was a battle: the beta's function 25 picks the map's battle
    /// music at a battle's start and stops it at its end (0x48b59c0).
    in_battle: bool,
    /// The minimap's picture is made ahead once per game (see [`minimap::prebuild`]).
    minimap_prebuilt: bool,
    /// The texture uploads' pacing across frames, shared by `chrome::warm` and `DtArt::warm` ([`razdor::dt::preload::WarmPacer`]).
    warm_pacer: razdor::dt::preload::WarmPacer,
    /// Where the last left press went down (screen pixels), for the outside tap (`frame_content`).
    tap_press: Option<(f32, f32)>,
    /// The play log's last screen and message, to write each change once.
    play_last: (&'static str, Option<String>),
    /// The map editor, kept while a test play runs.
    editor: Option<Box<editor::EditorScreen>>,
    /// The notice that the editor is abandoned is up over it: shown at each opening.
    editor_notice: bool,
    /// Razdor Studio on a package folder (`ui::studio`), while its screen is open.
    #[cfg(feature = "studio")]
    studio: Option<Box<studio::StudioScreen>>,
    /// Razdor Studio's start page, shown while no package folder is open.
    #[cfg(feature = "studio")]
    studio_start: Option<Box<studio::start::StartPage>>,
    /// The game is a test play of the editor's map: leaving it returns to the editor.
    test_play: bool,
    /// The package folder the game was started from with the studio's «Играть»: leaving the
    /// game returns to the studio on it (Studio round S9).
    #[cfg(feature = "studio")]
    studio_return: Option<std::path::PathBuf>,
    /// Razdor's package feature: the package opened for the game on screen (`start_package`). Its
    /// story is attached to saves (`save::Install::pack`), so a package save loads with it. Cleared
    /// when the game is left for the main menu. None without a package.
    pack: Option<razdor::pack::open::Opened>,
    /// The folders of the packages this run opened (`start_package`: the list, `--pack`, the studio),
    /// newest last, at most [`OPENED_PACKAGES_KEPT`]. A save's package is looked for among them.
    opened_packages: Vec<std::path::PathBuf>,
    /// The package music path set last (`None`: no package music), so the music is set once per change
    /// of the game's path, not every frame (Razdor's package feature, see [`Self::follow_package_music`]).
    package_music_set: Option<String>,
    /// The F1 key list is open over the screen.
    help: bool,
    /// The key list was opened this frame by a button (`ExitChoice::Keys`): the press that
    /// opened it does not close it.
    help_fresh: bool,
    /// The custom battles of this run: their setup and score, kept from round to round.
    custom: Option<custom_battle::SetupView>,
    /// The cheat console (`~` on the map and in battle).
    console: console::Console,
    /// The console holds the keys this frame (open, or just closed by them).
    console_held: bool,
    /// The interface language the demo content was built in, and the data language the
    /// install's content was (`language::data_prefix`).
    lang: (razdor::i18n::Lang, Option<String>),
    /// "Выход" was picked in the main menu: the process ends after this frame.
    pub quit: bool,
    /// The update window (`update_view`) is over the screen this frame.
    update_open: bool,
    /// The session slot's writer (`session`), and whether the launch looked for an unfinished
    /// session yet (again once the install is adopted on a phone).
    session: session::Keeper,
    session_checked: bool,
    /// The installed mods (id and title) for the new-game window's «Мод» picker.
    mods: Vec<(String, razdor::hub::Text)>,
    /// The mod the game plays (`razdor::hub::use_mod`), if any.
    active_mod: Option<String>,
    /// A mod switch whose folder is built on a worker (`choose_mod`, 1441), until it is applied.
    mod_switch: Option<ModSwitch>,
    /// A mod choice made while a switch runs (`choose_mod`): the latest one, started when that switch lands
    /// (`poll_mod_switch`). The outer Option is "one is queued"; the inner is the mod (None: the base game).
    mod_queued: Option<Option<String>>,
    /// A refused save waiting for its mod (1552, `lacking.rs`).
    lacking: Option<lacking::Lacking>,
    /// The refusal window's mod row for this frame (set by `poll_lacking`).
    lacking_box: saves::LackingBox,
    /// The hub's damaged maps being fetched again on a worker (`start_map_repair`), until it is done.
    map_repair: Option<std::sync::mpsc::Receiver<razdor::hub::MapRepair>>,
    /// A finished repair waiting until the new-game list is closed (`poll_map_repair`).
    map_repair_done: Option<razdor::hub::MapRepair>,
}

/// The install's content for the new-game windows (`None` without an install).
fn dt_content_of(assets: &Assets, impossible: Option<bool>) -> Option<Arc<Content>> {
    assets.dt.as_ref().map(|d| {
        // In another language, the names made by razdor-translate when the install has them.
        let mut c = Content::from_dt_in(&d.install, language::data_prefix().as_deref());
        // "Невозможный уровень сложности игры" from the settings window, read at start as the
        // original reads `OptValue10` (interface.md §16): F = 100 instead of 120.
        if let Some(on) = impossible {
            c.options.difficulty_factor = if on { 100 } else { 120 };
        }
        Arc::new(c)
    })
}

/// The install's maps, each read once (a map that fails to load is logged and left out), then the
/// hub's maps.
fn scenarios_of(install: Option<&razdor::dt::install::DtInstall>) -> Vec<ScenarioEntry> {
    install_entries(install).into_iter().chain(hub_entries(install)).chain(package_entries(install)).collect()
}

/// Razdor's package feature: the packages in the hub's packages folder (`hub::packages_dir`), each
/// a `.rzpack` file or a folder, listed as the package's map. A package that fails to open is
/// logged and left out.
fn package_entries(install: Option<&razdor::dt::install::DtInstall>) -> Vec<ScenarioEntry> {
    let Some(dir) = razdor::hub::local_dir() else { return Vec::new() };
    package_entries_in(&razdor::hub::packages_dir(&dir), install)
}

/// The packages in `folder` (see `package_entries`). Two packages of one id (a folder and a
/// `.rzpack`, or two files) are listed as one (`one_per_id`).
fn package_entries_in(folder: &std::path::Path, install: Option<&razdor::dt::install::DtInstall>) -> Vec<ScenarioEntry> {
    let Some(install) = install else { return Vec::new() };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() || p.extension().is_some_and(|x| x.eq_ignore_ascii_case("rzpack")))
        .collect();
    paths.sort();
    let opened: Vec<razdor::pack::open::Opened> = paths
        .iter()
        .filter_map(|path| match razdor::pack::open::open(path, None, razdor::pack::open::lang(), install) {
            Ok(o) => Some(o),
            Err(e) => {
                razdor::diag!("package {}: {e}", path.display());
                None
            }
        })
        .collect();
    one_per_id(opened, |o| (o.id.as_str(), o.version.as_str(), is_rzpack(&o.path)))
        .into_iter()
        .map(|o| {
            let lang = razdor::dt::map_lang::language_of(None, razdor::dt::map_lang::of_scenario(&o.scenario), &o.id);
            let package = PackageRef { path: o.path.clone(), id: o.id.clone(), map: o.map.clone() };
            let mut scenario = o.scenario;
            scenario.title = o.title;
            ScenarioEntry { file: format!("package:{}", o.id), path: o.path, scenario, base_game: false, lang, package: Some(package) }
        })
        .collect()
}

/// Whether `path` is a `.rzpack` file.
fn is_rzpack(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|x| x.eq_ignore_ascii_case("rzpack"))
}

/// One item of each package id, in the order the ids first come: the newer version
/// (`cloud::merge::newer_version`); with equal or unreadable versions, the `.rzpack` one. `key` gives
/// an item's (id, version, is a `.rzpack`).
fn one_per_id<T>(items: Vec<T>, key: impl Fn(&T) -> (&str, &str, bool)) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for item in items {
        let (id, version, rzpack) = key(&item);
        match out.iter().position(|k| key(k).0 == id) {
            None => out.push(item),
            Some(i) => {
                let (_, kept_version, kept_rzpack) = key(&out[i]);
                let wins = if razdor::cloud::merge::newer_version(version, kept_version) {
                    true
                } else if razdor::cloud::merge::newer_version(kept_version, version) {
                    false
                } else {
                    rzpack && !kept_rzpack
                };
                if wins {
                    out[i] = item;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod package_list {
    use super::{one_per_id, PackageRef, ScenarioEntry};

    /// A package's map names its own units, which the install lacks: the list must still start it.
    #[test]
    fn a_package_with_its_own_units_is_not_refused_as_a_map_of_a_missing_mod() {
        let mut scenario = razdor::dt::dtm::Scenario::default();
        scenario.armies.push(razdor::dt::dtm::Army { leader_unit: 250, ..Default::default() });
        let mut e = ScenarioEntry { file: "m".into(), path: "m".into(), scenario, base_game: false, lang: razdor::dt::map_lang::MapLang::Unknown, package: None };
        let content = razdor::rules::content::Content::builtin();
        assert!(e.lacking(&content).is_some(), "a map file that needs a mod");
        e.package = Some(PackageRef { path: "m".into(), id: "m".into(), map: "m".into() });
        assert!(e.lacking(&content).is_none());
    }

    #[test]
    fn a_package_of_one_id_is_listed_once_the_newer_version() {
        let items = [("a", "0.1.0", false), ("b", "1.0.0", false), ("a", "0.2.0", false), ("b", "0.9.0", true)];
        let kept = one_per_id(items.to_vec(), |t| (t.0, t.1, t.2));
        assert_eq!(kept, vec![("a", "0.2.0", false), ("b", "1.0.0", false)]);
    }

    #[test]
    fn with_equal_versions_the_rzpack_is_listed() {
        let folder_first = [("a", "0.1.0", false), ("a", "0.1.0", true)];
        assert_eq!(one_per_id(folder_first.to_vec(), |t| (t.0, t.1, t.2)), vec![("a", "0.1.0", true)]);
        let rzpack_first = [("a", "0.1.0", true), ("a", "0.1.0", false)];
        assert_eq!(one_per_id(rzpack_first.to_vec(), |t| (t.0, t.1, t.2)), vec![("a", "0.1.0", true)]);
    }

    #[test]
    fn the_versions_compare_by_number() {
        let items = [("a", "1.5.2", false), ("a", "1.10.0", false)];
        assert_eq!(one_per_id(items.to_vec(), |t| (t.0, t.1, t.2)), vec![("a", "1.10.0", false)]);
    }
}

/// The install's maps for the list (1445c). The folder read is the played one, a mod's merged
/// folder, which holds the base install's maps too: with a mod played, a map the base install has
/// unchanged is the base game's (`base_game`, under its group), a map the mods added or changed is
/// the mod's, in the main part. With no mod played every map is in the main part.
fn install_entries(install: Option<&razdor::dt::install::DtInstall>) -> Vec<ScenarioEntry> {
    let Some(install) = install else { return Vec::new() };
    let gate = razdor::hub::local_dir().map(|dir| razdor::hub::MapGate::read(&dir)).filter(razdor::hub::MapGate::plays_mod);
    let base = gate.as_ref().and_then(|_| razdor::dt::install::base_dir()).and_then(|dir| razdor::dt::install::list_maps(&dir).ok()).map(|maps| {
        let paths: Vec<PathBuf> = maps.into_iter().map(|m| m.path).collect();
        razdor::hub::BaseMaps::new(&paths)
    });
    install
        .maps
        .iter()
        .filter_map(|m| {
            let origin = base.as_ref().map_or(razdor::hub::MapOrigin::Mod, |b| b.origin(&m.path));
            let base_game = gate.as_ref().is_some_and(|g| g.install_group(origin) == razdor::hub::MapGroup::Base);
            load_entry(m, None).map(|e| ScenarioEntry { base_game, ..e })
        })
        .collect()
}

/// How many opened packages' folders the run keeps for the saves that name them.
const OPENED_PACKAGES_KEPT: usize = 64;

/// The folders a save's package is looked for in, in order, from the trusted folders only (the
/// packages folder, the packages this run opened, the studio's). The path the save names is never a
/// candidate and is never opened, statted or canonicalised: it is compared as text with the trusted
/// folders, so an equal one is tried first. A save may come from another player (a network path).
fn package_candidates(saved: &str, trusted: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let equal = trusted.iter().filter(|p| p.display().to_string() == saved);
    let others = trusted.iter().filter(|p| p.display().to_string() != saved);
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    for p in equal.chain(others) {
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// The package a save of `origin` was made with, among the trusted folders (see [`package_candidates`]).
/// Only the same package counts: id, version, hash and map.
fn package_of_saved_path(install: &razdor::dt::install::DtInstall, origin: &save::ScenarioRef, trusted: &[std::path::PathBuf]) -> Option<razdor::pack::open::Opened> {
    let save::ScenarioRef::Pack { path, .. } = origin else { return None };
    package_of_save(install, origin, &package_candidates(path, trusted))
}

/// The package a save of `origin` was made with, among `folders` in order. Only the same package
/// counts: id, version, hash and map.
fn package_of_save(install: &razdor::dt::install::DtInstall, origin: &save::ScenarioRef, folders: &[std::path::PathBuf]) -> Option<razdor::pack::open::Opened> {
    let save::ScenarioRef::Pack { map, .. } = origin else { return None };
    folders.iter().find_map(|p| razdor::pack::open::open(p, Some(map), razdor::pack::open::lang(), install).ok().filter(|o| o.same_package(origin)))
}

impl App {
    pub fn new(assets: Assets, demo: Arc<Content>) -> Self {
        let audio = Audio::new(assets.dt.as_ref().map(|d| &d.install));
        let dt_content = dt_content_of(&assets, audio.settings.impossible);
        let scenarios = scenarios_of(assets.dt.as_ref().map(|d| &d.install));
        minimap::set_size(audio.settings.minimap_size);
        minimap::set_corner(audio.settings.minimap_corner);
        keymap::load(&audio.settings.keys);
        let mut app = App {
            assets,
            demo,
            dt_content,
            scenarios,
            game: None,
            screen: Screen::MainMenu,
            message: None,
            holiday_job: None,
            holiday_tried: false,
            holiday_stale: false,
            hub_updated: Vec::new(),
            holiday_seen: false,
            holiday_greet: false,
            holiday_generation: 0,
            holiday_awaiting: None,
            en_job: None,
            en_tried: false,
            en_seen: None,
            dialogs: VecDeque::new(),
            map_view: MapView::default(),
            pending_load: None,
            load_error: None,
            audio,
            map_music: MapMusic::default(),
            last_screen: None,
            in_battle: false,
            minimap_prebuilt: false,
            warm_pacer: Default::default(),
            tap_press: None,
            play_last: ("", None),
            editor: None,
            editor_notice: false,
            #[cfg(feature = "studio")]
            studio: None,
            #[cfg(feature = "studio")]
            studio_start: None,
            test_play: false,
            #[cfg(feature = "studio")]
            studio_return: None,
            pack: None,
            opened_packages: Vec::new(),
            package_music_set: None,
            help: false,
            help_fresh: false,
            custom: None,
            console: console::Console::default(),
            console_held: false,
            lang: (razdor::i18n::lang(), language::data_prefix()),
            quit: false,
            update_open: false,
            session: session::Keeper::default(),
            session_checked: false,
            mods: hub_mods(),
            active_mod: hub_active(),
            mod_switch: None,
            mod_queued: None,
            map_repair: start_map_repair(),
            map_repair_done: None,
            lacking: None,
            lacking_box: Default::default(),
        };
        app.follow_row_setting();
        app.record_played_mod();
        holiday::set_running_mod(app.active_mod.as_deref());
        // The switch as it stands at launch is not an edge: a switch left on (or RAZDOR_HOLIDAY=1) is
        // acted on only when it is pending (`holiday_switch_tick`).
        app.holiday_seen = holiday::wanted(app.audio.settings.map_holiday);
        app
    }

    /// The new-game list after the hub installed or removed maps: the install's maps, then
    /// the hub's again.
    fn reload_hub_maps(&mut self) {
        // A mod played may have changed or gone: the install is read again, which rebuilds its
        // folder or, when the mod is gone, goes back to the base.
        if self.active_mod.is_some() {
            self.reload_install();
        }
        self.refresh_mods();
        let dir = razdor::hub::local_dir().map(|d| razdor::hub::maps_dir(&d));
        self.scenarios.retain(|e| dir.as_ref().is_none_or(|d| !e.path.starts_with(d)));
        self.scenarios.extend(hub_entries(self.assets.dt.as_ref().map(|d| &d.install)));
    }

    /// Reads the installed mods and the one played again (after the hub or a switch changed them).
    fn refresh_mods(&mut self) {
        self.mods = hub_mods();
        let previous = self.active_mod.clone();
        let was = holiday::mod_running();
        self.active_mod = hub_active();
        holiday::set_running_mod(self.active_mod.as_deref());
        self.follow_christmas_mod(was, previous);
        self.record_played_mod();
    }

    /// The new-game window's «Мод» choice: `None` is the base game. The mod's folder is built and
    /// the install read again on a worker (`build_mod`: a big mod takes seconds, 1441); the App
    /// applies it when it lands (`poll_mod_switch`). Meanwhile the window says so and starts nothing.
    fn choose_mod(&mut self, id: Option<String>) {
        if self.mod_switch.is_some() {
            self.mod_queued = Some(id);
            return;
        }
        // The mod's choice is written into the hub's folder, which is being moved (`migrate`).
        if saves_move::busy() {
            saves_move::refuse();
            return;
        }
        let (Some(local), Some(base)) = (razdor::hub::local_dir(), razdor::dt::install::base_dir()) else { return };
        let (job_local, job_base, asked) = (local.clone(), base.clone(), id.clone());
        let (tx, job) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("mod-switch".into()).spawn(move || {
            let _ = tx.send(build_mod(&job_local, &job_base, asked.as_deref()));
        });
        if spawned.is_ok() {
            self.mod_switch = Some(ModSwitch { id, job });
        } else {
            // No thread to be had: the switch is made here, as before.
            let built = build_mod(&local, &base, id.as_deref());
            self.apply_mod(id, built);
            self.lacking_switched();
            self.map_offer_switched();
        }
    }

    /// Takes the worker's result once it is there (each frame, on the UI thread).
    fn poll_mod_switch(&mut self) {
        let Some(switch) = self.mod_switch.as_ref() else { return };
        let Some(done) = finished(&switch.job) else { return };
        let id = switch.id.clone();
        self.mod_switch = None;
        match done {
            Ok(built) => self.apply_mod(id, built),
            Err(()) => {
                // The worker ended without a result: the base game's list stays, and the player is told.
                self.refresh_mods();
                self.message = Some(tr("The mod does not play; the base game is played.").into());
            }
        }
        self.lacking_switched();
        self.map_offer_switched();
        // A choice made meanwhile starts now (a holiday switch that landed during this one keeps its turn).
        if let Some(next) = holiday::queued_next(self.mod_queued.take(), self.active_mod.as_deref()) {
            self.choose_mod(next);
        }
    }

    /// Razdor package feature: a `wait_hours` action's wait starts once the world map shows with no window
    /// open and no story end waiting (each frame). The window of a wait ends it as any wait; the player stops it.
    fn poll_story_wait(&mut self) {
        if !matches!(self.screen, Screen::WorldMap) || !self.dialogs.is_empty() {
            return;
        }
        let Some(g) = self.game.as_mut() else { return };
        if g.story_end().is_some() {
            return;
        }
        if let Some(hours) = g.take_story_wait() {
            g.begin_wait(hours);
        }
    }

    /// Takes the hub maps' repair once it is done (each frame): the restored maps join the list, and
    /// a map that could not be restored is said so.
    fn poll_map_repair(&mut self) {
        if let Some(job) = self.map_repair.as_ref() {
            if let Some(done) = finished(job) {
                self.map_repair = None;
                if let Ok(repair) = done {
                    self.map_repair_done = Some(repair);
                }
            }
        }
        // While the new-game list (or what picks from it) is on the screen, its indexes must not move:
        // the repair waits until it closes.
        let list_open = matches!(self.screen, Screen::ScenarioSelect | Screen::ClassSelect { .. } | Screen::TutorialOffer);
        let Some(repair) = razdor::hub::MapRepair::take_when_closed(&mut self.map_repair_done, list_open) else { return };
        if !repair.restored.is_empty() {
            let dir = razdor::hub::local_dir().map(|d| razdor::hub::maps_dir(&d));
            self.scenarios.retain(|e| dir.as_ref().is_none_or(|d| !e.path.starts_with(d)));
            self.scenarios.extend(hub_entries(self.assets.dt.as_ref().map(|d| &d.install)));
            self.message = Some(tr("The hub's damaged or missing maps were restored.").into());
        }
        if let Some(first) = repair.failed.first() {
            self.message = Some(razdor::trf!("A hub map is damaged or missing and could not be restored: {e}.", e = first));
        }
    }

    /// Applies a finished switch: the install the worker read is adopted (the art is made here,
    /// it is cheap), the list is the one it made, and the others' built folders go, as the
    /// game reads the new one now.
    fn apply_mod(&mut self, id: Option<String>, built: ModBuilt) {
        let repaired = built.repaired;
        match built.built {
            Ok(()) => {}
            Err(ModFault::Repair(e)) => {
                self.message = Some(razdor::trf!("The mod's files are damaged or missing (an antivirus may have removed them) and could not be restored: {e}.", e));
                return;
            }
            Err(ModFault::Play(e)) => {
                self.message = Some(razdor::trf!("Cannot play the mod: {e}.", e));
                return;
            }
        }
        if let Some(install) = built.install {
            self.assets.adopt_install(dt_art::DtArt::load(install));
            self.audio.set_install(self.assets.dt.as_ref().map(|d| &d.install));
            self.dt_content = dt_content_of(&self.assets, self.audio.settings.impossible);
            self.scenarios = built.scenarios;
        }
        self.refresh_mods();
        if self.active_mod != id {
            self.message = Some(tr("The mod does not play; the base game is played.").into());
            return;
        }
        if repaired {
            self.message = Some(tr("The mod's damaged or missing files were restored.").into());
        }
        if let Some(local) = razdor::hub::local_dir() {
            // The two mods played most recently keep their folders (the active one always), so
            // switching between them is instant.
            razdor::hub::keep_recent_game_folders(&local, 2);
        }
    }

    /// Opens the map editor (`--editor`). Its notice that the editor is abandoned (the owner's
    /// decision, 2026-11-06) comes up each time it opens.
    pub fn open_editor(&mut self) {
        if self.editor.is_none() {
            self.editor = Some(Box::new(editor::EditorScreen::new(&self.assets, self.dt_content.clone(), self.demo.clone())));
        }
        self.screen = Screen::Editor;
        self.editor_notice = true;
    }

    /// The editor's notice is read ([`editor_frame`]): the editor stays on screen.
    fn close_editor_notice(&mut self) {
        self.editor_notice = false;
    }

    /// Opens Razdor Studio on a package folder (`--studio`).
    #[cfg(feature = "studio")]
    pub fn open_studio(&mut self, folder: &std::path::Path) -> Result<(), String> {
        self.studio = Some(Box::new(studio::StudioScreen::open(folder)?));
        self.studio_start = None;
        self.screen = Screen::Studio;
        // The package played last is the one the main menu's «Editor» opens.
        self.audio.settings.studio_package = Some(folder.display().to_string());
        studio::start::remember(&mut self.audio.settings.studio, folder);
        self.audio.save_now();
        Ok(())
    }

    /// The studio's entry from the main menu: the package played last, else the start page.
    /// The studio's screen is set here.
    #[cfg(feature = "studio")]
    pub fn open_studio_entry(&mut self) {
        let recent = self.audio.settings.studio_package.clone().map(PathBuf::from);
        match recent.filter(|p| p.join("package.toml").is_file()) {
            Some(folder) if self.open_studio(&folder).is_ok() => {}
            _ => self.open_studio_start(),
        }
    }

    /// Shows Razdor Studio's start page (no package open).
    #[cfg(feature = "studio")]
    pub fn open_studio_start(&mut self) {
        self.studio = None;
        if self.studio_start.is_none() {
            // The recent packages (the ones still on disk) are the start page's list.
            self.studio_start = Some(Box::new(studio::start::StartPage::with_recent(&self.audio.settings.studio.recent)));
        }
        self.screen = Screen::Studio;
    }

    /// Shows map `map` and selects `army` in the open studio, for the snapshot (`ui::snapshot`).
    #[cfg(feature = "studio")]
    pub fn studio_preselect(&mut self, map: Option<&str>, army: Option<&str>, opts: &[&str]) -> Result<(), String> {
        match self.studio.as_mut() {
            Some(studio) => studio.preselect(map, army, opts),
            None => Err("the studio is not open".into()),
        }
    }

    /// A frame of the studio: the start page while no package folder is open, else the studio.
    /// Leaving it goes back to the main menu.
    #[cfg(feature = "studio")]
    fn studio_frame(&mut self) {
        if self.studio.is_none() {
            let action = match self.studio_start.as_mut() {
                Some(page) => studio::start::frame(page, &self.audio.settings.studio),
                None => studio::start::Action::Back,
            };
            match action {
                studio::start::Action::None => {}
                studio::start::Action::Back => {
                    self.studio_start = None;
                    self.screen = Screen::MainMenu;
                }
                studio::start::Action::Open(folder) => {
                    if let Err(e) = self.open_studio(&folder) {
                        if let Some(page) = self.studio_start.as_mut() {
                            page.set_error(e);
                        }
                    }
                }
            }
            return;
        }
        let Some(studio) = self.studio.as_mut() else { return };
        let asked = studio.frame(self.assets.dt.as_ref(), &mut self.audio.settings.studio);
        // The studio's own settings (layouts, shortcuts, scale) are written when they changed.
        self.audio.save_now();
        match asked {
            studio::Action::None => {}
            studio::Action::Exit => {
                self.studio = None;
                self.screen = Screen::MainMenu;
            }
            studio::Action::Play { folder, map } => self.play_package(&folder, &map, razdor::rules::content::HeroClass::Knight),
        }
    }

    /// The studio's «Играть»: the package's map `map` opened as a game with its story and the hero
    /// `hero` (the studio keeps a Knight for now). The game goes back to the studio when it is left.
    /// What stops it goes to the studio's log.
    #[cfg(feature = "studio")]
    fn play_package(&mut self, folder: &std::path::Path, map: &str, hero: razdor::rules::content::HeroClass) {
        match self.start_package(folder, Some(map), hero, "", razdor::rules::content::ExperimentalRules::default()) {
            Ok(()) => {
                self.message = Some(tr("Playing from Razdor Studio: Esc > Main menu returns to the studio.").to_string());
                self.studio_return = Some(folder.to_path_buf());
            }
            Err(e) => {
                if let Some(s) = self.studio.as_mut() {
                    s.report(e);
                }
            }
        }
    }

    /// The game on screen is the studio's play (`play_package`): its saves start no map run and its
    /// time is not counted as time in a map (`analytics`).
    pub(crate) fn studio_play(&self) -> bool {
        #[cfg(feature = "studio")]
        {
            self.studio_return.is_some()
        }
        #[cfg(not(feature = "studio"))]
        {
            false
        }
    }

    /// Razdor's package feature: opens the package in `folder` (its map `map`, else the first) as a
    /// game with its story and the hero `hero`, on the install's content plus the package's units and
    /// items. The package is kept in `self.pack` for the game's saves. Errors come back as text.
    pub fn start_package(&mut self, folder: &std::path::Path, map: Option<&str>, hero: razdor::rules::content::HeroClass, name: &str, rules: razdor::rules::content::ExperimentalRules) -> Result<(), String> {
        let Some(dt) = self.assets.dt.as_ref() else {
            return Err(tr("Playing needs the game's install (RAZDOR_DT_DIR).").to_string());
        };
        let opened = razdor::pack::open::open(folder, map, razdor::pack::open::lang(), &dt.install)?;
        let base = self.dt_content.clone().unwrap_or_else(|| self.demo.clone());
        let content = Arc::new(base.with_experimental(rules).with_package(opened.units.clone(), opened.items.clone()));
        // Razdor's crash guard, as a save's restore has it: units or items the content lacks.
        let lacking = razdor::rules::map_refs::unknown(&opened.scenario, &content);
        if !lacking.is_empty() {
            return Err(razdor::trf!("The map uses units or items the game lacks: {ids}", ids = lacking.text()));
        }
        let mut game = Game::from_scenario(content, &opened.scenario, hero);
        // The hero's name is the class window's (an empty name keeps the game's own, as the studio's Play).
        if !name.is_empty() {
            game.set_hero_name(name);
        }
        items_view::reset_pack_view();
        opened.start(&mut game);
        self.dialogs.clear();
        self.message = None;
        self.map_view.reset();
        self.map_view.forget_map();
        self.audio.forget_map_sounds();
        self.map_view.open_around_hero(&game);
        razdor::diag::play(&game.clock.label(), &play_game_line(&game, "package play"));
        self.game = Some(game);
        story::set_package_root(Some(opened.path.clone()));
        if !self.opened_packages.contains(&opened.path) {
            self.opened_packages.push(opened.path.clone());
            if self.opened_packages.len() > OPENED_PACKAGES_KEPT {
                self.opened_packages.remove(0);
            }
        }
        // Razdor's package feature: the package's music plays on the map, its windows and in battles.
        self.audio.set_package_music(package_music(&opened, opened.music.as_deref()));
        self.package_music_set = opened.music.clone();
        self.pack = Some(opened);
        self.screen = Screen::WorldMap;
        Ok(())
    }

    /// The content custom battles are fought with: the install's, else the demo's.
    fn custom_content(&self) -> Arc<Content> {
        self.dt_content.clone().unwrap_or_else(|| self.demo.clone())
    }

    /// Opens the custom battle setup (the main menu's link), as it was left last time.
    pub fn open_custom(&mut self) {
        let content = self.custom_content();
        self.custom.get_or_insert_with(|| custom_battle::SetupView::new(&content));
        self.screen = Screen::CustomSetup;
    }

    /// A round of the custom battle, with the setup as it stands (`None` while an army is
    /// empty). The round before it has put the battle globals back.
    pub fn custom_round(&mut self) -> Option<Screen> {
        let content = self.custom_content();
        let expert = main_menu::expert_ai(&self.audio.settings);
        let view = self.custom.get_or_insert_with(|| custom_battle::SetupView::new(&content));
        view.session.end_round();
        let mut battle = view.session.start_round(&content, expert)?;
        battle.set_max_ai(main_menu::ai_strength(&self.audio.settings) == main_menu::AiStrength::Max);
        battle.set_max_guard(self.audio.settings.max_guard);
        Some(Screen::CustomBattle(Box::new(BattleView::custom(battle, view.session.setup.control))))
    }

    /// A new game may run on other content: its pictures are drawn (a custom battle's are
    /// its own).
    fn show_content(&mut self) {
        let shown = if self.in_custom() { Some(self.custom_content()) } else { self.game.as_ref().map(|g| g.content.clone()) };
        if let Some(c) = shown {
            if !Arc::ptr_eq(&c, self.assets.content()) {
                self.assets.set_content(c);
            }
        }
    }

    /// The setup or a round of a custom battle is on screen.
    fn in_custom(&self) -> bool {
        matches!(self.screen, Screen::CustomSetup | Screen::CustomBattle(_))
    }

    /// After the language changed: the demo's names and descriptions in the new interface
    /// language (for the next new game or load; a running demo game keeps its content), the
    /// install's in the new data language.
    fn follow_language(&mut self) {
        language::follow_pick();
        let now = (razdor::i18n::lang(), language::data_prefix());
        if now != self.lang {
            self.lang = now.clone();
            let demo_game = self.game.as_ref().is_some_and(|g| Arc::ptr_eq(&g.content, &self.demo));
            self.demo = Arc::new(Content::builtin());
            // The install's names and descriptions in the new language (from the files
            // razdor-translate made, if any), for new games and the game under way.
            if let Some(d) = self.assets.dt.as_ref() {
                let data = now.1.as_deref();
                if let Some(c) = self.dt_content.as_mut() {
                    *c = Arc::new(c.retitled(&d.install, data));
                }
                if let Some(g) = self.game.as_mut().filter(|_| !demo_game) {
                    g.content = Arc::new(g.content.retitled(&d.install, data));
                }
                // A battle on the screen holds its own copy of the content, its fighters' names
                // copied at its start: it follows too (F2 during a fight; the trailer's `lang`).
                if let (false, Screen::Battle(v)) = (demo_game, &mut self.screen) {
                    v.retitle(&d.install, data);
                }
            }
        }
    }

    /// The maps folder changed (`written`: the names copied in): the install's list and the
    /// scenario list are read again, and the first map copied in is picked.
    fn maps_written(&mut self, written: &[String]) {
        // The maps went into the base install; a mod's folder is laid over it again first.
        if self.active_mod.is_some() {
            self.reload_install();
        }
        if let Some(d) = self.assets.dt.as_mut() {
            match razdor::dt::install::list_maps(&d.install.dir) {
                Ok(maps) => d.install.maps = maps,
                Err(e) => razdor::diag!("maps: {e}"),
            }
        }
        self.scenarios = scenarios_of(self.assets.dt.as_ref().map(|d| &d.install));
        // A package copied in is not a map: the scenario list above is what it changes.
        if let Some(first) = written.first().filter(|f| !f.to_ascii_lowercase().ends_with(".rzpack")) {
            new_game::pick_map(first.rsplit_once('.').map_or(first.as_str(), |(stem, _)| stem));
        }
    }

    /// A frame of the editor; test play starts a game on the edited map.
    fn editor_frame(&mut self) {
        if hotkeys::allowed(hotkeys::Place::Editor, hotkeys::Global::Language, self.guard())
            && !widgets::popup_open()
            && !self.editor_notice
            && is_key_pressed(keymap::key(Action::Language))
        {
            language::cycle();
        }
        let Some(ed) = self.editor.as_mut() else {
            self.open_editor();
            return;
        };
        // Under the notice the editor is drawn but takes no input; the notice reads it after.
        let notice = self.editor_notice;
        input::hold(notice);
        let action = ed.frame(&self.assets);
        input::hold(false);
        // The notice each time the editor opens: Razdor's decision of 2026-11-06.
        if notice && map_import::notice_window(tr("Map editor"), &[tr("Razdor's map editor is abandoned and no longer updated. It may have bugs. To make maps, use the original editor, DTMapEdit.").to_string()]) {
            self.close_editor_notice();
        }
        match action {
            editor::EditorAction::None => {}
            editor::EditorAction::Exit => {
                self.editor = None;
                self.screen = Screen::MainMenu;
            }
            editor::EditorAction::TestPlay { scenario, content, class } => {
                let mut game = Game::from_scenario(content, &scenario, class);
                game.set_hero_name("");
                self.dialogs.clear();
                self.message = Some(tr("Test play: Esc > Main menu returns to the editor.").to_string());
                self.map_view.reset();
                self.map_view.forget_map();
                self.audio.forget_map_sounds();
                self.map_view.open_around_hero(&game);
                razdor::diag::play(&game.clock.label(), &play_game_line(&game, "editor test play"));
                self.game = Some(game);
                self.test_play = true;
                self.screen = Screen::WorldMap;
            }
        }
    }

    /// The mark of the game on screen when it plays the same map as `next` (its run may go on
    /// in `next`): a load or a battle's restart keeps the worse of the two (`Game::keep_run_mark`).
    fn run_mark_of_same_map(&self, next: &Game) -> Option<razdor::rules::marks::RunMark> {
        self.game.as_ref().filter(|old| old.origin == next.origin).map(Game::run_mark)
    }

    /// Loads save file `path`: the demo from the built-in data, a map from the install (the
    /// same map file only). A pending battle starts again; a pending question is asked again.
    /// The battle under way played again from the game as it began (`BattleView::restart_state`).
    fn restart_battle(&mut self, meta: &save::SaveMeta, bytes: &[u8]) {
        let install = self.assets.dt.as_ref().zip(self.dt_content.clone()).map(|(d, content)| Install { dir: &d.install.dir, content, pack: self.pack.as_ref() });
        let restored = save::decode(bytes).and_then(|(_, game)| save::restore(meta, game, self.demo.clone(), install.as_ref()));
        match restored {
            Ok(mut game) => {
                // A battle's restart is the same run: it keeps what the run has used (1532).
                game.keep_run_mark(self.run_mark_of_same_map(&game).as_ref());
                // A save from before the «Опыт при повышении» rule takes the player's old setting (2026-11-23).
                game.take_old_keep_xp(self.audio.settings.keep_xp_on_promotion);
                main_menu::follow_settings(&self.audio.settings, &mut game);
                self.dialogs.clear();
                self.message = None;
                self.screen = saves::battle(&mut game, (!self.test_play).then_some(&mut self.session));
                self.game = Some(game);
            }
            Err(e) => self.message = Some(razdor::trf!("Cannot load: {e}.", e)),
        }
    }

    /// The package a save of `origin` was made with, from the trusted folders only: the packages
    /// folder, the packages this run opened, the one on screen and the studio's. The path the save
    /// names is never opened (see [`package_candidates`]). Only the same package counts (id, version,
    /// hash and map), see [`Opened::same_package`].
    fn saved_package(&self, origin: &save::ScenarioRef) -> Option<razdor::pack::open::Opened> {
        let install = &self.assets.dt.as_ref()?.install;
        let mut trusted: Vec<std::path::PathBuf> = self.opened_packages.clone();
        trusted.extend(self.pack.as_ref().map(|p| p.path.clone()));
        trusted.extend(self.audio.settings.studio_package.as_ref().map(std::path::PathBuf::from));
        if let Some(local) = razdor::hub::local_dir() {
            if let Ok(dir) = std::fs::read_dir(razdor::hub::packages_dir(&local)) {
                trusted.extend(dir.flatten().map(|e| e.path()));
            }
        }
        package_of_saved_path(install, origin, &trusted)
    }

    fn load(&mut self, path: &std::path::Path) {
        // A package save loads with its package: the open one, else the one it was made with. The
        // package is kept only after the load succeeds; a missing or changed one gives PackageMissing.
        let meta = save::read_meta(path).ok();
        let found = match meta.as_ref().map(|m| &m.scenario) {
            Some(origin @ save::ScenarioRef::Pack { .. }) if !self.pack.as_ref().is_some_and(|p| p.same_package(origin)) => self.saved_package(origin),
            _ => None,
        };
        let pack = found.as_ref().or(self.pack.as_ref());
        let install = self.assets.dt.as_ref().zip(self.dt_content.clone()).map(|(d, content)| Install { dir: &d.install.dir, content, pack });
        match save::load(path, self.demo.clone(), install.as_ref()) {
            Ok(mut game) => {
                // The loaded map's look starts at its value at once (`daylight::forget_look`, `weather::forget`).
                daylight::forget_look();
                weather::forget();
                if let Some(save::ScenarioRef::Pack { .. }) = meta.as_ref().map(|m| &m.scenario) {
                    if let Some(p) = found {
                        self.pack = Some(p);
                    }
                    story::set_package_root(self.pack.as_ref().map(|p| p.path.clone()));
                } else {
                    self.pack = None;
                    story::set_package_root(None);
                }
                // Loading a save made earlier in the same run does not clear what the run has used (1532).
                game.keep_run_mark(self.run_mark_of_same_map(&game).as_ref());
                game.take_old_keep_xp(self.audio.settings.keep_xp_on_promotion);
                main_menu::follow_settings(&self.audio.settings, &mut game);
                self.dialogs.clear();
                self.message = None;
                self.load_error = None;
                self.lacking = None;
                self.map_view.reset();
                self.map_view.forget_map();
                self.map_view.forget_shows();
                // The loaded game's map brings its own sounds: the old map's stop, and the
                // looped map sound does not go on by itself after a load (0x48a90b9).
                self.audio.forget_map_sounds();
                self.in_battle = false;
                items_view::reset_pack_view();
                razdor::diag::play(&game.clock.label(), &play_game_line(&game, "loaded"));
                self.dt_content = saves::session_content(self.dt_content.take(), &game);
                if let Some(q) = game.pending_question() {
                    story::show(&game, &EventOutcome::Question(q), &mut self.dialogs);
                } else if let Some(event) = game.event_window() {
                    // A window saved open: its finish-time results wait for its OK.
                    story::show(&game, &EventOutcome::Fired { event, message: true }, &mut self.dialogs);
                }
                self.screen = if game.foe.is_some() {
                    // The leave window's «Отступить» where the game allows it (as `saves::battle`).
                    let retreat = game.can_retreat();
                    Screen::Battle(Box::new(BattleView::new(game.start_battle()).with_retreat(retreat).with_story_stop(game.story_stop_round())))
                } else {
                    Screen::WorldMap
                };
                analytics::save_loaded(self, path, &game);
                // Razdor's package feature: a save made in a package plays that package's music.
                // The save's music is the one its game last changed to (`music` action), else the package's own.
                let rel = game.triggers.music.clone().or_else(|| self.pack.as_ref().and_then(|p| p.music.clone()));
                self.audio.set_package_music(self.pack.as_ref().and_then(|p| package_music(p, rel.as_deref())));
                self.package_music_set = rel;
                self.game = Some(game);
            }
            // A save made with another mod is told with its own words (the save names its ids).
            Err(e @ razdor::rules::save::SaveError::Lacking { .. }) => self.load_error = Some(e.to_string()),
            Err(e) => {
                // A save made with another mod (1552): its mod is looked for, and the window offers it.
                if let razdor::rules::save::SaveError::Lacking { name, unknown, played_mod } = &e {
                    self.lacking_start(path.to_path_buf(), name.clone(), played_mod.clone(), unknown.clone());
                }
                self.load_error = Some(match &e {
                    razdor::rules::save::SaveError::Lacking { .. } => e.to_string(),
                    _ => razdor::trf!("Cannot load: {e}.", e),
                });
            }
        }
    }

    /// "Рестарт": the scenario under way from its beginning (the map is found again by its
    /// file name), as the original's restart snapshot holds it ([`Game::restart`]).
    fn restart(&mut self) {
        let Some(old) = self.game.as_ref() else { return };
        // A package game starts its package again with the same hero, name and rules, never the demo.
        if let Some(save::ScenarioRef::Pack { map, .. }) = &old.origin {
            let (origin, map) = (old.origin.clone(), map.clone());
            let (hero, name, rules) = (old.start_class(), old.hero_name.clone().unwrap_or_default(), old.experimental);
            let folder = self.pack.as_ref().filter(|p| origin.as_ref().is_some_and(|o| p.same_package(o))).map(|p| p.path.clone());
            let Some(folder) = folder else {
                self.message = Some(tr("The map of this game is not in the install.").into());
                self.screen = Screen::WorldMap;
                return;
            };
            if let Err(e) = self.start_package(&folder, Some(&map), hero, &name, rules) {
                self.message = Some(e);
                self.screen = Screen::WorldMap;
            }
            return;
        }
        let game = match &old.origin {
            Some(save::ScenarioRef::Map { file, .. }) => {
                // The install's map, else the map the save carries (saves-data §12.2): a save
                // from another player's install loads and restarts without the map file.
                let installed = self.scenarios.iter().find(|e| &e.file == file);
                let carried;
                let scenario = match (installed, old.map_bytes.as_deref().map(Scenario::from_file_bytes)) {
                    (Some(e), _) => Some(&e.scenario),
                    (None, Some(Ok(s))) => {
                        carried = s;
                        Some(&carried)
                    }
                    _ => None,
                };
                let (Some(scenario), Some(c)) = (scenario, self.dt_content.clone()) else {
                    self.message = Some(tr("The map of this game is not in the install.").into());
                    self.screen = Screen::WorldMap;
                    return;
                };
                // The original's restart snapshot: a campaign map starts again with what
                // the map before carried over (0x4b5ff8).
                let g = old.restart(c, scenario);
                razdor::diag::play(&g.clock.label(), &play_game_line(&g, "restart"));
                g
            }
            _ => {
                let name = old.hero_name.clone().unwrap_or_default();
                screens::start_game_with_rules(&self.demo, None, old.start_class(), &name, old.experimental)
            }
        };
        self.map_view.open_around_hero(&game);
        self.game = Some(game);
        self.dialogs.clear();
        self.message = None;
        self.map_view.reset();
        self.map_view.forget_map();
        self.audio.forget_map_sounds();
        self.screen = Screen::WorldMap;
    }

    /// Before the process ends: the music stops and the settings are written.
    pub fn shutdown(&mut self) {
        // A performance test cut short by the quit: the player's settings come back before they are written.
        bench::abort(self);
        let t0 = web_time::Instant::now();
        // The game's replay is closed first: its last entries and end state are written.
        razdor::diag::log("exit: closing the replay");
        recording::quit(&mut self.game);
        self.session.end();
        razdor::diag::log("exit: replay closed, session end done");
        let t1 = web_time::Instant::now();
        razdor::diag::log("exit: stopping the music");
        self.audio.shutdown();
        razdor::diag::log("exit: music stopped, changed settings written");
        if razdor::diag::profiling() {
            razdor::diag!("exit timing: session end {:.1} ms, audio shutdown {:.1} ms", (t1 - t0).as_secs_f64() * 1000.0, t1.elapsed().as_secs_f64() * 1000.0);
        }
    }

    /// The launch after the app ended without a proper exit (the session marker is still there):
    /// the marker goes, and the session slot, if there is one, is offered as «Продолжить игру?».
    fn check_session(&mut self) {
        let Some(dir) = save::games_dir() else { return };
        if !save::session_marker(&dir).exists() {
            return;
        }
        let _ = std::fs::remove_file(save::session_marker(&dir));
        let Ok(meta) = save::read_meta(&save::session_path(&dir)) else { return };
        let mut d = Dialog::new(tr(n_("Continue the game?")));
        d.question = true;
        d.resume = true;
        d.text = vec![meta.title, meta.date];
        self.dialogs.push_back(d);
    }

    /// The music the current screen wants.
    fn mood(&self) -> Mood {
        match &self.screen {
            Screen::Authors(_) => Mood::Credits,
            Screen::MainMenu | Screen::Options | Screen::ScenarioSelect | Screen::TutorialOffer | Screen::ClassSelect { .. } | Screen::Editor | Screen::CustomSetup | Screen::Hub(_) => Mood::Menu,
            #[cfg(feature = "studio")]
            Screen::Studio => Mood::Menu,
            Screen::CustomBattle(_) => Mood::Battle { garrison: false },
            Screen::Load(v) if v.back == saves::Back::Title || self.game.is_none() => Mood::Menu,
            Screen::Battle(_) => Mood::Battle { garrison: matches!(self.game.as_ref().and_then(|g| g.foe.as_ref()), Some(Foe::Garrison(_))) },
            Screen::Victory => Mood::Won,
            Screen::Summary(v) if v.after == summary::After::Victory => Mood::Won,
            Screen::Summary(v) if v.after == summary::After::Defeat => Mood::Lost,
            // The defeat report plays the defeat theme (4c57ad, 0x4a8ae8's mode 2 → 0x482290).
            _ if self.dialogs.iter().any(|d| d.defeat) => Mood::Lost,
            _ if self.game.is_some() => Mood::Map,
            _ => Mood::Menu,
        }
    }

    /// The map music's change when it is due (interface.md §13): the pick and its time are
    /// draws of the game's generator, as in the original, so they shift the rolls that follow.
    fn rotate_music(&mut self) {
        let Some(game) = self.game.as_mut() else { return };
        let (pick, ms) = game.music_rotate(self.map_music.pick);
        self.map_music = MapMusic { pick, due: crate::ui::clock::now() + ms as f64 / 1000.0, triumph: false };
        self.audio.set_map_track(razdor::rules::music::ROTATION[pick], true);
    }

    /// Sounds that follow from what changed this frame (a window opened, a battle began, gold
    /// came in, a dialog appeared), then the audio frame.
    fn sounds(&mut self) {
        // A map start or a load starts the world theme; its first change was drawn then.
        let clock = crate::ui::clock::now();
        if let Some(wait) = self.game.as_mut().and_then(|g| g.take_music_wait()) {
            let pick = razdor::rules::music::WORLD_THEME;
            self.map_music = MapMusic { pick, due: clock + wait as f64 / 1000.0, triumph: false };
            self.audio.set_map_track(razdor::rules::music::ROTATION[pick], false);
        }
        // The change is checked by the map and its windows, not in battle or the menus; the
        // world map alone waits while the triumph plays.
        // A battle's theme replaces the triumph of an earlier win; a win starts it.
        if let Screen::Battle(v) = &self.screen {
            self.map_music.triumph = v.won();
        }
        let waits = self.map_music.triumph && matches!(self.screen, Screen::WorldMap);
        if self.mood() == Mood::Map && clock >= self.map_music.due && !waits {
            self.rotate_music();
        }
        let now = std::mem::discriminant(&self.screen);
        if self.last_screen != Some(now) {
            // The village and shipyard windows open with an event chord (a draw).
            let chord_window = match (&self.screen, self.game.as_ref()) {
                (Screen::Building(_), Some(g)) => g.location.is_some_and(|l| matches!(g.world.locations[l].kind, LocationKind::Village | LocationKind::Shipyard)),
                _ => false,
            };
            // The side windows sound only as their panel icon is pressed (`game_bar`).
            match self.screen {
                Screen::Building(_) if chord_window => {
                    let k = self.game.as_mut().map_or(0, |g| g.event_chord());
                    audio::cue(Cue::Event(k as u8));
                }
                // The building window opens on its first tab, highlighted (interface.md §14).
                Screen::Building(_) => audio::cue(Cue::CastSpell),
                Screen::Battle(_) | Screen::CustomBattle(_) => audio::cue(Cue::BattleHorn),
                _ => {}
            }
        }
        self.last_screen = Some(now);
        // The beta's function 25 (0x48b59c0, 0x48a90b9): the battle music the map set plays
        // from a battle's start and stops at its end; -1 leaves the game's own theme to it.
        let in_battle = matches!(self.screen, Screen::Battle(_));
        if in_battle != self.in_battle {
            if in_battle {
                if let Some(g) = &self.game {
                    self.audio.battle_started(g.battle_tracks());
                }
            } else {
                self.audio.battle_over();
            }
            self.in_battle = in_battle;
        }
        // The map's sound folder follows the map being played.
        let stem = self.game.as_ref().and_then(|g| match &g.origin {
            Some(save::ScenarioRef::Map { file, .. }) => Some(file.as_str()),
            _ => None,
        });
        self.audio.set_map_stem(stem);
        // A window waits while the camera flies to the places of the event before it.
        let held = matches!(self.screen, Screen::WorldMap) && self.map_view.holds_dialogs(&self.dialogs);
        if let Some(d) = self.dialogs.front_mut().filter(|d| !d.cued && !held && !d.waiting(clock)) {
            d.cued = true;
            if d.event.is_some() || d.chord {
                let k = self.game.as_mut().map_or(0, |g| g.event_chord());
                audio::cue(Cue::Event(k as u8));
            } else {
                audio::cue(Cue::Panel);
            }
        }
        // A stop's snap of the armies and its idle draws, after the chords of the windows the
        // stop opened (0x4ad8a0).
        if let Some(g) = self.game.as_mut() {
            g.armies_snap();
        }
        // N: music on/off (not while typing or answering a question: there any key answers).
        // A key that cuts a wait on the map does nothing else (`world_view::frame`).
        let cuts_wait = matches!(self.screen, Screen::WorldMap) && self.dialogs.is_empty() && self.game.as_ref().is_some_and(|g| g.waiting());
        if !self.help && !cuts_wait && keymap::listening().is_none() && hotkeys::shortcuts_allowed(self.guard()) && is_key_pressed(keymap::key(Action::Music)) {
            self.audio.settings.music_muted = !self.audio.settings.music_muted;
        }
        self.audio.take_cloud_pulled();
        let mood = self.mood();
        self.audio.frame(mood);
    }

    /// An event read in a building window (a quest taken in the main hall) shows its places
    /// at once, as the original does: its OK queues the camera's glides (0x4ab1ec → 0x4af96c,
    /// 0x4af83c) and they play over the world map, then the building window comes back as it
    /// was, without a sound (checked live on РК1, interface.md §9.8). `leaving`: the screen
    /// changes this frame anyway.
    fn fly_from_building(&mut self, leaving: bool) {
        if leaving {
            self.map_view.back_to = None;
            return;
        }
        let Some(game) = self.game.as_ref() else { return };
        let in_building = matches!(self.screen, Screen::Building(_));
        let on_map = matches!(self.screen, Screen::WorldMap);
        let aside = self.map_view.back_to.is_some();
        let due = in_building && self.map_view.shows_due(game, &self.dialogs);
        match world_view::building_flight(in_building, aside && on_map, due, self.map_view.flying()) {
            world_view::BuildingFlight::StepAside => {
                if let Screen::Building(view) = std::mem::replace(&mut self.screen, Screen::WorldMap) {
                    self.map_view.back_to = Some(view);
                }
                self.map_view.reset();
            }
            world_view::BuildingFlight::ComeBack => {
                if let Some(view) = self.map_view.back_to.take() {
                    self.screen = Screen::Building(view);
                }
            }
            world_view::BuildingFlight::Stay => return,
        }
        // Silent both ways: the map has no sound of its own, the window is not opened anew.
        self.last_screen = Some(std::mem::discriminant(&self.screen));
    }

    /// The current screen, by what its keys do.
    fn place(&self) -> hotkeys::Place {
        Self::place_of(&self.screen)
    }

    /// The place of a screen, by what its keys do.
    fn place_of(screen: &Screen) -> hotkeys::Place {
        use hotkeys::Place;
        match screen {
            Screen::MainMenu | Screen::Authors(_) | Screen::Options | Screen::ScenarioSelect | Screen::TutorialOffer | Screen::Hub(_) => Place::Title,
            Screen::ClassSelect { .. } => Place::ClassSelect,
            Screen::WorldMap => Place::WorldMap,
            Screen::Building(_) => Place::Building,
            Screen::Squad { .. } => Place::Army,
            Screen::Battle(_) | Screen::CustomBattle(_) => Place::Battle,
            Screen::CustomSetup => Place::Custom,
            Screen::Hero(_) => Place::Hero,
            Screen::Spellbook { .. } => Place::Spellbook,
            Screen::Menu(_) | Screen::Settings => Place::Menu,
            Screen::Save(_) => Place::Save,
            Screen::Load(_) => Place::Load,
            Screen::Victory => Place::End,
            Screen::Summary(v) => match v.after {
                summary::After::Diary(_) => Place::Hero,
                summary::After::Victory | summary::After::Defeat => Place::End,
            },
            Screen::Editor => Place::Editor,
            #[cfg(feature = "studio")]
            Screen::Studio => Place::Editor,
            Screen::Watch(_) => Place::Watch,
        }
    }

    /// What stands in the way of shortcut keys this frame.
    fn guard(&self) -> hotkeys::Guard {
        hotkeys::Guard {
            typing: hotkeys::typing(self.place(), widgets::typing()) || self.console.open || self.console_held,
            dialog: !self.dialogs.is_empty() || self.map_view.back_to.is_some() || self.update_open,
            game: self.game.is_some(),
            foe: self.game.as_ref().is_some_and(|g| g.foe.is_some()),
            endless: self.game.as_ref().is_some_and(|g| g.endless_waiting()),
        }
    }

    /// Runs a command of the cheat console on the game and the battle on screen (a custom
    /// battle has no game behind it); its answer goes to the console and the play log. The
    /// screen the time it let pass leads to, if any.
    fn run_cheat(&mut self, line: &str) -> Option<Screen> {
        use razdor::rules::cheats;
        let when = self.game.as_ref().map_or_else(|| "menu".to_string(), |g| g.clock.label());
        let cheat = match cheats::parse(line) {
            Ok(c) => c,
            Err(e) => {
                self.console.print(e.to_string(), console::Kind::Error);
                return None;
            }
        };
        let custom = self.in_custom();
        let battle = match &mut self.screen {
            Screen::Battle(v) | Screen::CustomBattle(v) => Some(v.battle_mut()),
            _ => None,
        };
        let game = self.game.as_mut().filter(|_| !custom);
        match cheats::run(&cheat, game, battle) {
            Ok(done) => {
                if cheat != cheats::Cheat::Help {
                    razdor::diag::play(&when, &format!("CHEAT {line}: {}", done.lines.join(" / ")));
                }
                for l in done.lines {
                    self.console.print(l, console::Kind::Said);
                }
                let game = self.game.as_mut()?;
                world_view::handle_events(game, done.events, &mut self.message, &mut self.dialogs)
            }
            Err(e) => {
                razdor::diag::play(&when, &format!("CHEAT {line}: refused: {e}"));
                self.console.print(e, console::Kind::Error);
                None
            }
        }
    }

    /// F5: writes a quick save (one of five, over the oldest; `save::quick_save`).
    fn quick_save(&mut self) {
        let Some(game) = &self.game else { return };
        self.message = Some(saves::quick_save_message(game));
    }

    /// F9: loads the newest quick save, if there is one.
    fn quick_load(&mut self) {
        match save::games_dir().and_then(|d| save::quick_save_path(&d)) {
            Some(path) => {
                self.load(&path);
                self.message = Some(self.load_error.take().unwrap_or_else(|| tr("Quick save loaded.").to_string()));
            }
            None => self.message = Some(tr("No quick save yet: F5 writes one.").to_string()),
        }
    }

    /// F10 (Razdor's, the owner's request): loads the autosave written last, pinned or not.
    fn load_latest_autosave(&mut self) {
        let latest = save::games_dir().and_then(|d| latest_save(save::list_files(&d, save::SaveKind::Auto).into_iter().map(|e| (e.written, e.path))));
        match latest {
            Some(path) => {
                self.load(&path);
                self.message = Some(self.load_error.take().unwrap_or_else(|| tr("Latest autosave loaded.").to_string()));
            }
            None => self.message = Some(tr("No autosave yet.").to_string()),
        }
    }

    /// The defeat report's «Загрузить последнее сохранение» (Razdor's, the owner's request): loads
    /// the save written last, of every kind, as F10 does.
    fn load_last_save(&mut self) {
        match last_save_path() {
            Some(path) => {
                self.load(&path);
                self.message = Some(self.load_error.take().unwrap_or_else(|| tr("Save loaded.").to_string()));
            }
            None => self.message = Some(tr("No save yet.").to_string()),
        }
    }

    /// The frame rate in the top right corner, when the settings ask for it: frames counted
    /// over each half second, so the number stays readable.
    pub fn draw_fps(&self) {
        local! {
            /// (frames so far, when counting began, the last rate shown)
            static COUNT: std::cell::Cell<(u32, f64, u32)> = const { std::cell::Cell::new((0, 0.0, 0)) };
        }
        // A run counts the real frames (the trailer's `fps_counter on`): the shot's clock is the frame count.
        let now = if trailer::active() { trailer::wall_seconds() } else { crate::ui::clock::now() };
        let (mut n, mut since, mut shown) = COUNT.with(|c| c.get());
        n += 1;
        if now - since >= 0.5 {
            shown = (n as f64 / (now - since)).round() as u32;
            (n, since) = (0, now);
        }
        COUNT.with(|c| c.set((n, since, shown)));
        if !self.audio.settings.show_fps {
            return;
        }
        let k = chrome::strip_k();
        let label = format!("FPS {shown}");
        let size = (14.0 * k).round();
        let w = widgets::measure(&label, size).width;
        // Inside the safe area (zeros on desktop): the rounded corner and the cutout stay clear.
        let (_, top, right, _) = razdor::platform::safe_insets();
        // With the debug mode on, the label goes under its strip (`debug_banner::bottom`, 0 otherwise).
        let top = top.max(debug_banner::bottom());
        chrome::shadow_text(&label, macroquad::prelude::screen_width() - right - w - 8.0 * k, top + 8.0 * k + size, size, chrome::GOLD);
    }

    /// The play log (`diag::play`): the screen when it changes and every new message line.
    fn play_log_frame(&mut self) {
        let when = self.game.as_ref().map_or_else(|| "menu".to_string(), |g| g.clock.label());
        let screen = self.screen_name();
        if self.play_last.0 != screen {
            razdor::diag::play(&when, &format!("SCREEN {screen}"));
            self.play_last.0 = screen;
        }
        if self.message.is_some() && self.message != self.play_last.1 {
            razdor::diag::play(&when, &format!("MESSAGE {}", self.message.as_deref().unwrap_or_default()));
        }
        self.play_last.1 = self.message.clone();
    }

    /// The current screen's name, for the frame timer (`RAZDOR_PROFILE`).
    pub fn screen_name(&self) -> &'static str {
        match self.screen {
            Screen::MainMenu => "main menu",
            Screen::Authors(_) => "authors",
            Screen::Options => "options",
            Screen::ScenarioSelect => "scenario select",
            Screen::TutorialOffer => "tutorial offer",
            Screen::ClassSelect { .. } => "class select",
            Screen::WorldMap => "world map",
            Screen::Building(_) => "building",
            Screen::Squad { .. } => "army",
            Screen::Battle(_) => "battle",
            Screen::Hero(_) => "hero",
            Screen::Spellbook { .. } => "spell book",
            Screen::Menu(_) => "menu",
            Screen::Settings => "settings",
            Screen::Save(_) => "save",
            Screen::Load(_) => "load",
            Screen::Victory => "victory",
            Screen::Summary(_) => "summary",
            Screen::Watch(_) => "watch",
            Screen::Editor => "editor",
            #[cfg(feature = "studio")]
            Screen::Studio => "studio",
            Screen::CustomSetup => "custom battle setup",
            Screen::CustomBattle(_) => "custom battle",
            Screen::Hub(_) => "hub",
        }
    }

    /// The install's "wide front row in battle" (`OptValue11`; wide without an install).
    fn install_wide_row(&self) -> bool {
        self.assets.dt.as_ref().is_none_or(|d| d.install.settings.wide_row)
    }

    /// The front row's width of the settings, at once: new games take it, and so does the game
    /// under way from its next battle (not during one; its saves then record the new width).
    fn follow_row_setting(&mut self) {
        let wide = main_menu::wide_row(&self.audio.settings, self.install_wide_row());
        let want = if wide { Formation::WIDE } else { Formation::VANILLA };
        if let Some(c) = self.dt_content.as_mut().filter(|c| c.formation != want) {
            *c = Arc::new(c.with_formation(want));
        }
        if !matches!(self.screen, Screen::Battle(_)) {
            if let Some(g) = self.game.as_mut() {
                g.set_formation(want);
            }
        }
    }

    /// The install's files were replaced by an import (`ui::game_import`): the decoded pictures of
    /// the old files are dropped, and the install, the content and the maps are read again. The
    /// audio follows the install (`Audio::set_install`): its sounds are read again when the folder
    /// is another one, and the menu's music starts.
    fn reload_install(&mut self) {
        razdor::dt::preload::forget_ready();
        // The install's own `ads/` (the promo) is looked for again (`ads::forget`).
        ads::forget();
        if let Some(dt) = dt_art::DtArt::from_env() {
            self.assets.adopt_install(dt);
            self.audio.set_install(self.assets.dt.as_ref().map(|d| &d.install));
            self.dt_content = dt_content_of(&self.assets, self.audio.settings.impossible);
            self.scenarios = scenarios_of(self.assets.dt.as_ref().map(|d| &d.install));
        }
        // The install read may have dropped a stale mod choice.
        self.refresh_mods();
    }

    /// One frame of the start's wait (`prep_line::wait`): the main menu drawn with the install's look (not
    /// the not-found block), its picks dropped and its hover off while the conversion runs.
    pub(super) fn draw_menu_while_waiting(&mut self) {
        display::follow_settings(&self.audio.settings);
        // The screen's orientation from the settings, as `frame` does: the first start after an update waits here,
        // and without this the phone stayed in the system's orientation until the wait ended (a player's report).
        #[cfg(target_os = "android")]
        android::follow_orientation(self.audio.settings.orientation);
        widgets::set_input_blocked(true);
        let _ = main_menu::frame(false, &self.mods, self.active_mod.as_deref(), true);
        widgets::set_input_blocked(false);
    }

    /// The install a start's wait read is the app's from now on: the steps of the mod switch (`apply_mod`)
    /// and of the first install found after the start (`mobile_install_poll`); the art is replaced
    /// (`Assets::adopt_install`, `announce_install`).
    pub(super) fn adopt_started_install(&mut self, install: razdor::dt::install::DtInstall) {
        razdor::dt::preload::forget_ready();
        ads::forget();
        self.assets.adopt_install(dt_art::DtArt::load(install));
        self.audio.set_install(self.assets.dt.as_ref().map(|d| &d.install));
        self.dt_content = dt_content_of(&self.assets, self.audio.settings.impossible);
        self.scenarios = scenarios_of(self.assets.dt.as_ref().map(|d| &d.install));
        self.session_checked = false;
        self.refresh_mods();
    }

    /// The install was not there at start. On the menus, loads it when the player asks ("Check
    /// again", or the unpacking's end on the desktop) or, on the phones, when the poll finds it
    /// listed (an install in the game folder or a search root; `mobile::install_listed`). No
    /// storage permission is waited for: a new player's game folder is the app's own. Game
    /// archives found in the folders are looked for here too (`ui::mobile`).
    fn mobile_install_poll(&mut self) {
        if self.dt_content.is_some() {
            return;
        }
        if !matches!(self.screen, Screen::MainMenu | Screen::ScenarioSelect) {
            return;
        }
        let now = macroquad::time::get_time();
        mobile::unpack_tick();
        // The files are being written: the install is loaded when they are all there.
        if mobile::unpacking() {
            return;
        }
        let asked = mobile::take_recheck();
        mobile::look_for_archives(now, asked);
        let due = mobile::poll_due(now);
        if due {
            razdor::diag::reopen_log();
        }
        if !(asked || (due && mobile::install_listed())) {
            return;
        }
        if let Some(dt) = dt_art::DtArt::from_env() {
            self.assets.adopt_install(dt);
            ads::forget();
            // Android: the data folder (and so the log) is made once the install is loaded.
            razdor::diag::reopen_log();
            // The player's settings stay as they are; the install's sounds come now (`Audio::set_install`).
            self.audio.set_install(self.assets.dt.as_ref().map(|d| &d.install));
            self.dt_content = dt_content_of(&self.assets, self.audio.settings.impossible);
            self.scenarios = scenarios_of(self.assets.dt.as_ref().map(|d| &d.install));
            // The saves are the install's now: its session slot is looked for again.
            self.session_checked = false;
        }
    }

    /// The saves of an older release (Android, `ui::saves_move`): the popup is offered on the main menu
    /// (once in a run), the folder picker's answer is taken, and the flushed settings are written.
    fn saves_tick(&mut self) {
        if matches!(self.screen, Screen::MainMenu) {
            saves_move::offer_if_due(self.assets.dt.is_some());
        }
        audio::flush_deferred();
        saves_move::tick();
        // A move brought in maps and mods: the new-game list and the mod choice are read again.
        if saves_move::take_finished() {
            self.reload_hub_maps();
        }
        // The log export started from Settings (`transfer::start_log_export`): its answer, for its note.
        #[cfg(target_os = "android")]
        {
            transfer::settings_poll();
        }
    }

    pub fn frame(&mut self) {
        // The map under a windows' copy (`map_freeze`) lives while a window over the map is drawn: a frame
        // with none releases it at the next frame's start.
        map_freeze::begin_frame();
        // The play events (a no-op without the analytics): the screens, the dialogs and one poll a second.
        analytics::frame(self);
        // Esc (or Back) closes the performance test's windows, or stops its run: the key is used here.
        if bench::handle_escape(self) {
            return;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        mobile::refresh_safe_insets();
        #[cfg(target_os = "android")]
        mobile::refresh_keyboard_inset();
        // The polls of each frame (the frame probe's `hub_poll`): the saves, the install's look, the bench's trigger,
        // the hub's promo ad and catalog, the mod switch, the lacking check and the map repair.
        razdor::frame_probe::time(razdor::frame_probe::Stage::HubPoll, || {
            self.saves_tick();
            self.mobile_install_poll();
            // A performance test started from the trigger file, once the install is up and the menu is quiet (`bench_autorun`).
            bench_autorun::tick(self);
            // The hub's promo ad is kept in the app folder once the launch's catalog has come (`ui::ads::sync_tick`).
            ads::sync_tick();
            // The holiday look's files (the music, the bell, the sleigh) are kept the same way (`holiday_start::files_tick`).
            holiday_start::files_tick(holiday::start_due(&self.audio.settings, holiday::today()), holiday_start::game_ready(self.assets.dt.is_some(), game_import::busy()));
            self.poll_mod_switch();
            self.poll_map_lacking();
            self.poll_lacking();
            self.poll_map_repair();
            self.poll_story_wait();
        });
        // The screen's orientation from the settings (Android; applied at start and on each change).
        #[cfg(target_os = "android")]
        android::follow_orientation(self.audio.settings.orientation);
        // A performance test's cell is set up before the screen draws (`bench::before_frame`).
        bench::before_frame(self);
        if matches!(self.screen, Screen::Editor) {
            self.frame_content();
        } else {
            dt_font::with_native_metrics(|| self.frame_content());
        }
    }

    /// The bar's windows an outside tap closes (`widgets::outside_tap`): the ones opened from the
    /// bottom bar over a game, with no dialog, message, popup or pending load over them. Not the
    /// minimap: the map around it stays live, so a tap there already acts on the map.
    fn bar_window_open(&self) -> bool {
        let quiet = self.dialogs.is_empty()
            && self.message.is_none()
            && !widgets::input_blocked()
            && !widgets::popup_open()
            && self.pending_load.is_none()
            && self.load_error.is_none()
            && !self.help
            && !self.update_open
            && !self.console.open
            && self.map_view.back_to.is_none();
        let game = self.game.is_some();
        quiet
            && match &self.screen {
                Screen::Menu(_) | Screen::Settings | Screen::Save(_) | Screen::Hero(_) | Screen::Squad { .. } | Screen::Spellbook { .. } => game,
                Screen::Load(v) => game && v.back == saves::Back::Map,
                _ => false,
            }
    }

    /// A campaign map's victory once its window is read: the «Итоги» page first (Razdor's, when the
    /// setting is on; not in the editor's test play), then [`App::finish_victory`].
    fn victory_end(&mut self) -> Screen {
        if !self.test_play && self.audio.settings.chronicle_summary {
            if let Some(screen) = self.game.as_ref().and_then(|g| summary::open(g, summary::After::Victory, false)) {
                return screen;
            }
        }
        self.finish_victory()
    }

    /// The end of a lost game (a map's defeat event, or the hero's fall: the defeat report's OK): the
    /// «Итоги» page first (Razdor's, when the setting is on), which then goes to the main menu; else
    /// the main menu at once, as the original does.
    fn defeat_end(&mut self, died: bool) -> Screen {
        if !self.test_play && self.audio.settings.chronicle_summary {
            if let Some(screen) = self.game.as_ref().and_then(|g| summary::open(g, summary::After::Defeat, died)) {
                return screen;
            }
        }
        self.game = None;
        Screen::MainMenu
    }

    /// The campaign's victory is over once its window and the page are read: the next map starts at
    /// once with what it carries over (the hand-over, 0x4b5b64); with no next map, the victory
    /// screen in the editor's test play, else the main menu.
    fn finish_victory(&mut self) -> Screen {
        let handed = (!self.test_play).then(|| screens::hand_over(&self.game, &self.scenarios, self.dt_content.clone())).flatten();
        match handed {
            Some(g) => {
                self.map_view.reset();
                self.map_view.forget_map();
                self.audio.forget_map_sounds();
                self.map_view.open_around_hero(&g);
                items_view::reset_pack_view();
                self.message = None;
                self.game = Some(g);
                Screen::WorldMap
            }
            None if self.test_play => Screen::Victory,
            None => {
                self.game = None;
                Screen::MainMenu
            }
        }
    }

    /// Razdor's package feature: the package's music follows the game's `music` action. The path wanted is
    /// the game's trigger state music, else the package's own; when it differs from the one set last, the
    /// track is set once (a missing file is logged once and not retried every frame).
    fn follow_package_music(&mut self) {
        let (Some(game), Some(pack)) = (self.game.as_ref(), self.pack.as_ref()) else { return };
        let want = game.triggers.music.clone().or_else(|| pack.music.clone());
        if want == self.package_music_set {
            return;
        }
        self.package_music_set = want.clone();
        self.audio.set_package_music(package_music(pack, want.as_deref()));
    }

    fn frame_content(&mut self) {
        display::follow_settings(&self.audio.settings);
        self.follow_package_music();
        // The settings' look, for the frozen map under a window (`map_freeze::look_key`).
        map_freeze::note_settings(&self.audio.settings);
        recording::follow(&mut self.game, &self.audio.settings);
        // A minimap resized or moved by the player (or set in the settings) is kept, and written
        // to the settings file once the drag ends: a phone's app may be killed with no clean exit.
        let moving = minimap::resizing();
        let live = (minimap::size(), minimap::corner());
        let saved = (self.audio.settings.minimap_size, self.audio.settings.minimap_corner);
        if minimap::placement_to_write(saved, live, moving) {
            self.audio.settings.minimap_size = live.0;
            self.audio.settings.minimap_corner = live.1;
            self.audio.save_now();
        }
        // The key bindings the player changed (saved with the settings, as the minimap's).
        self.audio.settings.keys = keymap::overrides();
        // The pan first: the pointer below is read on the canvas (`ui::pan`). The editor and the
        // map alone are not panned; a dialog over the map is. The finger's pan is last frame's.
        let pannable = match &self.screen {
            Screen::Editor => false,
            Screen::WorldMap => !self.dialogs.is_empty(),
            _ => true,
        };
        pan::begin_frame(pannable, std::mem::discriminant(&self.screen), self.dialogs.len());
        input::begin_frame();
        // A press acts on the game as the step leaves it: an AI move paused at a frame's budget
        // finishes first (`Game::tick_within`, `Game::finish_pause`). Not in photo mode: nothing
        // moves there, the paused move waits for the mode's end (`photo::may_tick`).
        if input::any_press() && photo::may_tick() {
            if let Some(g) = self.game.as_mut() {
                g.finish_pause();
            }
        }
        rest::tick();
        item_pull::tick();
        chrome::begin_frame();
        // The install's pictures are queued for the background decoders at start
        // (`Assets::load`). Each frame uploads the textures of those decoded so far, within one
        // 4 ms budget shared by the window art and the install's textures.
        // Paced (`preload::WarmPacer`): an upload over the budget leaves debt, and the frames after it make none
        // until the debt is paid back, so one slow upload costs one slow frame, not a run of them.
        if self.warm_pacer.may_upload() {
            let used = razdor::frame_probe::time(razdor::frame_probe::Stage::TextureWarm, || chrome::warm(4.0));
            let rest = match self.assets.dt.as_ref() {
                Some(d) => razdor::frame_probe::time(razdor::frame_probe::Stage::TextureWarm, || d.warm((4.0 - used).max(0.0))),
                None => 0.0,
            };
            self.warm_pacer.spent(used + rest, 4.0);
        } else {
            self.warm_pacer.spent(0.0, 4.0);
        }
        // The minimap's picture is made once the game starts, not at its first open.
        if self.game.is_none() {
            self.minimap_prebuilt = false;
        } else if !self.minimap_prebuilt {
            self.minimap_prebuilt = true;
            if let Some(game) = self.game.as_ref() {
                minimap::prebuild(game, self.assets.dt.as_ref(), world_view::surface_color);
            }
        }
        cursor::begin_frame();
        widgets::track_held_key();
        // Alt+Enter: the next display mode on any screen; the screens do not see its Enter.
        if display::hotkey_pressed() {
            self.audio.settings.display = self.audio.settings.display.next();
            display::notice(self.audio.settings.display);
            widgets::swallow_input();
        }
        // Ctrl+0: the interface scale back to Auto on any screen (a player who scaled the
        // settings off the screen in 1.0.0 had no way back).
        if display::scale_reset_pressed() {
            self.audio.settings.ui_scale = 0.0;
            display::notice_scale();
            widgets::swallow_input();
        }
        self.follow_language();
        // A screen opened from outside the frame (a snapshot scene) draws its content.
        self.show_content();
        // A custom round left in any way (its buttons, F9) puts the battle globals back.
        if !matches!(self.screen, Screen::CustomBattle(_)) {
            if let Some(c) = self.custom.as_mut() {
                c.session.end_round();
            }
        }
        // The launch after an unfinished session offers to continue it (once, at the first frame
        // the files are not being moved: a continued game is a load, see `migrate`).
        if !self.session_checked && !saves_move::busy() {
            self.session_checked = true;
            self.check_session();
        }
        self.sounds();
        // The battle AI's level from the settings: the next battle uses it.
        if let Some(g) = self.game.as_mut() {
            main_menu::follow_settings(&self.audio.settings, g);
        }
        battle_view::set_anim_speed(main_menu::anim_speed(&self.audio.settings));
        battle_view::set_hit_shake(self.audio.settings.hit_shake);
        // The settings window's options the interface reads from the install's `[Options]`.
        main_menu::apply_options(&self.audio.settings);
        // The front row's width from the settings: the next new game uses it.
        self.follow_row_setting();
        // Updates: the check at start, and "Always" putting a new release in place.
        update_view::tick(self.audio.settings.updates);
        if matches!(self.screen, Screen::Editor) {
            // The map editor is DTMapEdit's: a Windows program with the system's pointers.
            cursor::system(macroquad::miniquad::CursorIcon::Default);
            self.editor_frame();
            return;
        }
        #[cfg(feature = "studio")]
        if matches!(self.screen, Screen::Studio) {
            self.studio_frame();
            return;
        }
        // The cheat console on the map and in battle: while it is open the screen takes no keys.
        let place = self.place();
        let console_here = matches!(place, hotkeys::Place::WorldMap | hotkeys::Place::Battle) && (self.game.is_some() || self.in_custom());
        // The update window opens only at a calm moment: nothing else on top, no battle due.
        let calm = match &self.screen {
            Screen::MainMenu | Screen::Options | Screen::Settings => true,
            Screen::WorldMap => self.game.as_ref().is_some_and(|g| g.foe.is_none() && !g.step_playing()),
            _ => false,
        } && self.dialogs.is_empty()
            && !self.help
            && !self.console.open
            && self.map_view.back_to.is_none()
            && !widgets::popup_open();
        self.update_open = update_view::wanted(self.audio.settings.updates, calm);
        // The console's completion names are the game's; they are built again only for another game.
        if self.console.open {
            self.console.set_content(self.game.as_ref().map(|g| &g.content));
        }
        let (held, entered) = self.console.input(console_here && self.dialogs.is_empty() && !self.help && !self.update_open && !widgets::typing());
        self.console_held = held;
        if held {
            // A key the console took is not held for the map once it closes.
            widgets::forget_held_key();
        }
        let console_next = entered.and_then(|line| self.run_cheat(&line));
        // A dialog or the key list on top: the screen below is drawn but takes no input.
        let guard = self.guard();
        // The flights of an event read in a building window take no input either.
        // «Добавить карту…»: a picked map is copied into the install's maps folder, and the list is read again.
        if let Some(written) = map_import::tick(self.assets.dt.as_ref().map(|d| &d.install), self.dt_content.as_deref()) {
            self.maps_written(&written);
        }
        // «Обновить игру из архива…» (the settings' row): a picked game is examined and imported on a
        // thread; a finished import reloads the install.
        // The game is imported into the base install, never a mod's folder built over it.
        // Only a loaded install counts as one: a located folder that did not load never blocks the
        // automatic download (`game_import::tick`).
        // The debug mode (Settings → «Прочее») takes effect at once: the profiling log follows it.
        razdor::diag::set_debug(self.audio.settings.debug_mode);
        let loaded = self.assets.dt.is_some();
        let base = razdor::dt::install::base_dir();
        let install = if loaded { base.as_deref().or(self.assets.dt.as_ref().map(|d| d.install.dir.as_path())) } else { None };
        if game_import::tick(install, loaded) {
            self.reload_install();
        }
        widgets::set_input_blocked(!self.dialogs.is_empty() || self.help || held || self.map_view.back_to.is_some() || self.update_open || map_import::open() || game_import::busy() || saves_move::open() || widgets::popup_open() || bench::window_open() || telemetry_view::up());
        let mut restart = false;
        let mut custom_round = false;
        let custom_content = self.custom_content();
        let install_wide = self.install_wide_row();
        // The save window's «Быстрое сохранение» is the F5 key's quick save, allowed as on the map (its Back).
        let quick_save_ok = hotkeys::allowed(hotkeys::Place::WorldMap, hotkeys::Global::QuickSave, hotkeys::Guard { typing: false, ..self.guard() });
        // Razdor's choice (the owner's request, 2026-10-28), not parity: a tap outside a window
        // opened from the bottom bar, and off the bar, closes it as Esc does; the original keeps
        // it open. The press is kept; the release is judged against the windows drawn last frame.
        let pointer = input::screen_pointer();
        if input::is_mouse_button_pressed(macroquad::input::MouseButton::Left) {
            self.tap_press = Some(pointer);
        }
        let windows = chrome::take_drawn_windows();
        let release = input::is_mouse_button_released(macroquad::input::MouseButton::Left);
        let press = if release { self.tap_press.take() } else { None };
        // The slop: 12 px on a phone (a finger), 6 px on the desktop (in the screen's pixels).
        let slop = display::dp_px().map_or(6.0, |d| 12.0 * d);
        let outside = match press {
            Some(p) => self.bar_window_open() && widgets::outside_tap(macroquad::math::Vec2::from(p), macroquad::math::Vec2::from(pointer), &windows, game_bar::bar_rect(), slop),
            None => false,
        };
        widgets::set_outside_tap(outside);
        // The season start (once a season, on the main menu only; nothing is loaded yet).
        if matches!(self.screen, Screen::MainMenu) {
            self.holiday_switch_tick();
            self.en_pack_tick();
            self.holiday_map_tick();
        }
        // The mods updated in the Hub while it was open: the one played is loaded again, as the holiday path does.
        for id in std::mem::take(&mut self.hub_updated) {
            if self.active_mod.as_deref() == Some(id.as_str()) {
                razdor::diag!("hub: the played mod {id} is updated; it is loaded again");
                self.choose_mod(Some(id));
            }
        }
        // The «Итоги» page's exit, taken after the match (it may start the next map, which needs the app).
        let mut summary_exit = None;
        // The screen's own draw and input (the frame probe's `screen_body`; the menu's stages are nested in it).
        let mut next = razdor::frame_probe::time(razdor::frame_probe::Stage::ScreenBody, || match (&mut self.screen, &mut self.game) {
            (Screen::MainMenu, _) => match main_menu::frame(self.dt_content.is_none(), &self.mods, self.active_mod.as_deref(), self.mod_switch.is_some()) {
                Some(main_menu::Pick::NewGame) if new_game::tutorial_map(&self.scenarios).is_some() => {
                    new_game::open_list();
                    Some(Screen::TutorialOffer)
                }
                Some(main_menu::Pick::NewGame) => {
                    new_game::open_list();
                    Some(Screen::ScenarioSelect)
                }
                Some(main_menu::Pick::Load) if saves_move::busy() => {
                    saves_move::refuse();
                    None
                }
                Some(main_menu::Pick::Load) => Some(Screen::Load(saves::LoadView::new(saves::Back::Title))),
                Some(main_menu::Pick::Custom) => {
                    self.custom.get_or_insert_with(|| custom_battle::SetupView::new(&custom_content));
                    Some(Screen::CustomSetup)
                }
                Some(main_menu::Pick::Hub) => Some(Screen::Hub(Box::default())),
                Some(main_menu::Pick::HubMods) => Some(Screen::Hub(Box::new(hub_view::HubView::on_mods()))),
                Some(main_menu::Pick::Exit) => {
                    self.quit = true;
                    None
                }
                Some(main_menu::Pick::Options) => Some(Screen::Options),
                Some(main_menu::Pick::Authors) => Some(Screen::Authors(crate::ui::clock::now())),
                #[cfg(feature = "studio")]
                Some(main_menu::Pick::Studio) => {
                    self.open_studio_entry();
                    None
                }
                None => None,
            },
            (Screen::Authors(started), _) => main_menu::authors(*started).then_some(Screen::MainMenu),
            // While the import's question or progress is up, the settings under it are only drawn.
            (Screen::Options, _) if game_import::busy() => {
                main_menu::backdrop();
                None
            }
            (Screen::Options, _) => main_menu::options(&mut self.audio.settings, install_wide).then_some(Screen::MainMenu),
            (Screen::ScenarioSelect, _) => {
                let next = new_game::scenario_select(&self.scenarios, self.dt_content.is_some(), &self.mods, self.active_mod.as_deref(), self.mod_switch.is_some());
                match new_game::take_mod_request() {
                    // A mod picked: it is played from the next frame, on the list it brings.
                    Some(id) => {
                        self.choose_mod(id);
                        None
                    }
                    None => next,
                }
            }
            (Screen::TutorialOffer, _) => new_game::tutorial_offer(&self.scenarios),
            (Screen::ClassSelect { scenario }, game) => {
                let pick = scenario.and_then(|i| Some((self.scenarios.get(i)?, self.dt_content.clone()?)));
                // A map that names units or items the install lacks (a mod's files damaged or removed)
                // is not started: the game would panic on them (`map_refs`), so the list stays.
                let unknown = pick.as_ref().and_then(|(e, c)| Some((*e, e.lacking(c)?)));
                if let Some((entry, unknown)) = unknown {
                    map_lacking::show_start(entry, &unknown);
                    Some(Screen::ScenarioSelect)
                } else {
                    new_game::class_select(game, &self.demo, pick, &self.assets)
                }
            }
            // The map itself stays where it is; a dialog over it is panned (`ui::pan`).
            (Screen::WorldMap, Some(game)) => pan::unpanned(|| {
                world_view::frame(game, &self.assets, &mut self.map_view, &mut self.message, &mut self.dialogs, (!self.test_play).then_some(&mut self.session))
            }),
            (Screen::Building(view), Some(game)) => window_layout::scaled(building_view::stack_at(game, view), || {
                building_view::frame(game, &self.assets, view, &mut self.message, &mut self.dialogs)
            }),
            (Screen::Squad { selected, scroll, back }, Some(game)) => window_layout::scaled(window_layout::Stack::Army, || {
                items_view::squad(game, &self.assets, selected, scroll, back, &mut self.message)
            }),
            (Screen::Battle(view), Some(game)) => view.frame(game, &self.assets, &mut self.message, &mut self.dialogs),
            (Screen::Hero(view), Some(game)) => window_layout::scaled(window_layout::Stack::Army, || items_view::hero_window(game, &self.assets, view, &mut self.message)),
            (Screen::Spellbook { selected, page, filter }, Some(game)) => {
                spellbook::frame(game, &self.assets, selected, page, filter, &mut self.message)
            }
            (Screen::Menu(asking), Some(game)) => match saves::exit_window(game, &self.assets, asking) {
                (Some(saves::ExitChoice::Quit), _) => {
                    self.quit = true;
                    None
                }
                (Some(saves::ExitChoice::MainMenu), _) => Some(Screen::MainMenu),
                (Some(saves::ExitChoice::Restart), _) => {
                    restart = true;
                    None
                }
                // «Клавиши»: the key list over the map (Razdor's; phones have no F1).
                (Some(saves::ExitChoice::Keys), _) => {
                    self.help = true;
                    self.help_fresh = true;
                    // The tap that opened the list must not press a key in it: its press edge is this
                    // frame's, and the list's tiles would capture it (`widgets::button_state`).
                    widgets::swallow_input();
                    Some(Screen::WorldMap)
                }
                // «Фото»: the map with photo mode on (the map frame takes the request).
                (Some(saves::ExitChoice::Photo), _) => {
                    photo::request();
                    Some(Screen::WorldMap)
                }
                // The battle's «Отступить» (backlog 1607): the game menu never offers it.
                (Some(saves::ExitChoice::Retreat), _) => None,
                // «Код боя» is the battle's window only (`BattleView::frame` copies it there).
                (Some(saves::ExitChoice::BattleCode), _) => None,
                (None, next) => next,
            },
            (Screen::Settings, Some(game)) => {
                // The bar's settings button closes its window with the changes kept (as «Принять»),
                // a second press of the button that opened it.
                if world_view::settings_backdrop(game, &self.assets) {
                    main_menu::close_options_kept();
                    Some(Screen::WorldMap)
                } else if main_menu::options_window(&mut self.audio.settings, install_wide, true) {
                    // The keys window opened from the F1 list closed the settings: the list reopens over the map.
                    if main_menu::take_back_to_help() {
                        self.help = true;
                        self.help_fresh = true;
                        // As the list's other openings: the closing tap must not reach the list's tiles.
                        widgets::swallow_input();
                    }
                    Some(Screen::WorldMap)
                } else {
                    None
                }
            }
            (Screen::Save(view), Some(game)) => saves::save_screen(game, &self.assets, view, quick_save_ok, &mut self.message),
            (Screen::Load(view), game) => saves::load_screen(game.as_ref(), &self.assets, view, &mut self.pending_load, &mut self.load_error, &mut self.lacking_box),
            (Screen::Victory, game) => screens::victory(game, &self.scenarios, self.dt_content.clone()),
            (Screen::Summary(view), Some(game)) => {
                summary_exit = summary::frame(view, game, &self.assets);
                None
            }
            (Screen::Summary(_), None) => Some(Screen::MainMenu),
            (Screen::Watch(view), _) => view.frame(&self.assets, crate::ui::clock::frame_dt()).map(|watch::Exit::Close| view.close()),
            (Screen::Editor, _) => None,
            #[cfg(feature = "studio")]
            (Screen::Studio, _) => None,
            (Screen::CustomSetup, _) => {
                let view = self.custom.get_or_insert_with(|| custom_battle::SetupView::new(&custom_content));
                match custom_battle::frame(view, &custom_content, &self.assets, &mut self.audio.settings) {
                    Some(custom_battle::Pick::Fight) => {
                        custom_round = true;
                        None
                    }
                    Some(custom_battle::Pick::Back) => Some(Screen::MainMenu),
                    None => None,
                }
            }
            (Screen::Hub(view), _) => {
                if hub_view::frame(view) {
                    let updated = std::mem::take(&mut view.updated);
                    let changed = view.changed;
                    if changed {
                        self.reload_hub_maps();
                    }
                    self.hub_updated.extend(updated);
                    Some(Screen::MainMenu)
                } else {
                    None
                }
            }
            (Screen::CustomBattle(view), _) => {
                let session = &mut self.custom.get_or_insert_with(|| custom_battle::SetupView::new(&custom_content)).session;
                match view.frame_custom(&self.assets, session) {
                    Some(battle_view::CustomEnd::Again) => {
                        custom_round = true;
                        None
                    }
                    Some(battle_view::CustomEnd::Setup) => Some(Screen::CustomSetup),
                    Some(battle_view::CustomEnd::MainMenu) => Some(Screen::MainMenu),
                    None => None,
                }
            }
            (_, None) => Some(Screen::MainMenu),
        });
        // A mod picked from the title's link (`main_menu::frame`) is played from the next frame, as
        // a pick in the new-game window is.
        if let Some(id) = new_game::take_mod_request() {
            self.choose_mod(id);
        }
        // «Продолжить» of the hero window: the map's slot loads as a save picked in the load window
        // does (`App::load`); a failed load is told in a dialog on the main menu, as the launch's
        // «Продолжить игру?» tells its own.
        // Razdor's package feature: «Начать» in the class window of a package's map (`new_game::take_package_request`).
        if let Some(req) = new_game::take_package_request() {
            match self.start_package(&req.path, Some(&req.map), req.hero, &req.name, req.rules) {
                // Only the class window's start counts: `start_package`'s other callers (the studio's play,
                // the snapshots, `--pack`, a restart) start no run.
                Ok(()) => {
                    if let Some(game) = self.game.as_ref() {
                        analytics::campaign_started(game);
                    }
                }
                Err(e) => {
                    self.screen = Screen::ScenarioSelect;
                    self.message = Some(e);
                }
            }
            return;
        }
        if let Some(path) = new_game::take_continue_request() {
            self.load(&path);
            if let Some(error) = self.load_error.take() {
                self.screen = Screen::MainMenu;
                let mut d = Dialog::new(tr(n_("Continue the game?")));
                d.text = vec![error];
                self.dialogs.push_back(d);
            }
            return;
        }
        // A spell badge's hint over the screen that drew it (under the dialogs).
        spell_badges::flush();
        widgets::set_input_blocked(false);
        widgets::set_outside_tap(false);
        next = next.or(console_next);
        match summary_exit {
            Some(summary::Exit::Back(screen)) => next = next.or(Some(*screen)),
            Some(summary::Exit::Victory) => next = next.or(Some(self.finish_victory())),
            Some(summary::Exit::Defeat) => {
                self.game = None;
                next = next.or(Some(Screen::MainMenu));
            }
            // «Смотреть запись»: the page is the watching screen's back.
            Some(summary::Exit::Watch) => {
                let back = std::mem::replace(&mut self.screen, Screen::WorldMap);
                match self.game.as_ref() {
                    Some(g) => match watch::open_record(g, back) {
                        Ok(screen) => next = next.or(Some(screen)),
                        // The summary stays, and the dialog says why the record does not open.
                        Err((e, back)) => {
                            razdor::diag!("watch: cannot open the record: {e}");
                            self.screen = *back;
                            let mut d = Dialog::new(tr("Watch the record"));
                            d.text = vec![razdor::trf!("Cannot open the record: {e}.", e = e)];
                            self.dialogs.push_back(d);
                        }
                    },
                    None => self.screen = back,
                }
            }
            None => {}
        }
        // "Варианты выхода из битвы" chose.
        if let Screen::Battle(v) = &mut self.screen {
            match v.exit.take() {
                Some(saves::ExitChoice::Quit) => self.quit = true,
                Some(saves::ExitChoice::MainMenu) => next = Some(Screen::MainMenu),
                // «Фото» is the game menu's only (the map's): never a battle's.
                Some(saves::ExitChoice::Photo) => {}
                // «Отступить» is carried out by the battle's frame (`BattleView::frame`).
                Some(saves::ExitChoice::Retreat) => {}
                // «Код боя» is carried out by the battle's frame, which keeps the window open.
                Some(saves::ExitChoice::BattleCode) => {}
                // «Клавиши» (phones): the battle stays, the key list opens over it (Place::Battle).
                Some(saves::ExitChoice::Keys) => {
                    self.help = true;
                    self.help_fresh = true;
                    // As above: the tap's press edge does not reach the keys window's tiles.
                    widgets::swallow_input();
                }
                // «Рестарт» in a battle: this battle again from the moment it began (Razdor's;
                // the scenario's restart when that moment was not kept).
                Some(saves::ExitChoice::Restart) => match v.restart_state.take() {
                    Some((meta, bytes)) => {
                        self.restart_battle(&meta, &bytes);
                        return;
                    }
                    None => restart = true,
                },
                None => {}
            }
        }
        if restart {
            self.restart();
            return;
        }
        if custom_round {
            if matches!(self.screen, Screen::CustomBattle(_)) {
                // "Again": the horn as for any battle that begins.
                audio::cue(Cue::BattleHorn);
            }
            next = self.custom_round();
        }
        // F1: the key list; F5 / F9: quick save and load (when the screen did not move on).
        // Nothing fires while the keys window waits for a new key (`keymap::listen`).
        let pressed = |k: hotkeys::Global| next.is_none() && !widgets::input_swallowed() && !widgets::popup_open() && keymap::listening().is_none() && hotkeys::allowed(place, k, guard) && is_key_pressed(k.key());
        if self.help {
            // Over the screen the list was opened from (a button's list opens over the map).
            let here = next.as_ref().map_or(place, Self::place_of);
            if hotkeys::help_overlay(here, guard, std::mem::take(&mut self.help_fresh)) {
                self.help = false;
                // «Изменить клавиши…» (the list over the map): the settings open over the map with the
                // keys window on top, as the bar's gears and «Ещё…» → «Клавиши…» do.
                if main_menu::take_keys_request() {
                    // Closing that window returns to this list (`take_back_to_help`).
                    main_menu::open_keys_from_help();
                    widgets::swallow_input();
                    next = Some(Screen::Settings);
                }
            }
        } else if pressed(hotkeys::Global::Help) {
            self.help = true;
        } else if pressed(hotkeys::Global::Language) {
            language::cycle();
        } else if pressed(hotkeys::Global::QuickSave) {
            self.quick_save();
        } else if pressed(hotkeys::Global::QuickLoad) {
            self.quick_load();
            return;
        } else if pressed(hotkeys::Global::LatestAutosave) {
            self.load_latest_autosave();
            return;
        }
        let held = matches!(self.screen, Screen::WorldMap) && self.map_view.holds_dialogs(&self.dialogs);
        let clock = crate::ui::clock::now();
        if let Some(d) = self.dialogs.front().filter(|d| !held && !d.waiting(clock)) {
            // A message window takes the arrow (EventDialog_OpenModal 0x4ac427).
            cursor::set(cursor::Shape::Arrow);
            // A trailer run draws no window: its events are answered by the shot's choices (`ui::trailer`).
            let close = if trailer::active() { trailer::auto_close(d) } else { dialog::draw(d, &self.assets, self.game.as_ref()) };
            if let Some(close) = close {
                let closed = self.dialogs.pop_front();
                let offer = closed.as_ref().is_some_and(|d| d.offer);
                let offer_result = closed.as_ref().is_some_and(|d| d.village_event && !d.offer);
                // Razdor's package feature: a package dialog's answer goes to its story, not the event engine.
                let package = closed.as_ref().and_then(|d| d.package.clone().map(|id| (id, d.package_choices.clone())));
                let asked = closed.as_ref().is_some_and(|d| d.question && !d.offer && !d.resume && d.package.is_none());
                // «Продолжить игру?» (the launch after the app ended): Yes loads the session slot;
                // a failed load is told in a plain window (this is the main menu).
                if let (true, Some(Close::Yes)) = (closed.as_ref().is_some_and(|d| d.resume), Some(close)) {
                    if let Some(path) = save::games_dir().map(|dir| save::session_path(&dir)) {
                        self.load(&path);
                        if let Some(error) = self.load_error.take() {
                            let mut d = Dialog::new(tr(n_("Continue the game?")));
                            d.text = vec![error];
                            self.dialogs.push_back(d);
                        }
                    }
                }
                let read = closed.as_ref().is_some_and(|d| d.event.is_some() && !d.question);
                // The defeat report's OK ends the game: back to the main menu (0x4c206c with
                // the defeat mark 0xae6d23 → 0x4bfb34). Razdor's «Загрузить последнее
                // сохранение» loads the newest save instead (the owner's request).
                // Razdor's package feature: the package's victory window's OK goes to the main menu (or the studio).
                if closed.as_ref().is_some_and(|d| d.package_end) {
                    self.dialogs.clear();
                    self.game = None;
                    next = Some(Screen::MainMenu);
                }
                if closed.as_ref().is_some_and(|d| d.defeat && d.event.is_none()) {
                    if close == Close::LoadLast {
                        self.load_last_save();
                    } else {
                        self.dialogs.clear();
                        next = Some(self.defeat_end(true));
                    }
                }
                // Closing a dialog while the triumph plays changes the map track at once
                // (0x4c20b3).
                if self.map_music.triumph {
                    self.rotate_music();
                }
                // A village offer's result window: its OK pays the witch's mana.
                if let (true, Some(game)) = (offer_result, self.game.as_mut()) {
                    game.finish_offer();
                }
                // A village's offer: the answer goes to the village.
                if let (true, Some(game)) = (offer, self.game.as_mut()) {
                    next = next.or(building_view::answer_offer(game, close == Close::Yes, &mut self.dialogs));
                }
                if let (Some((id, choices)), Some(game)) = (package, self.game.as_mut()) {
                    let events = story::answer_package(game, &id, &choices, close);
                    let after = world_view::handle_events(game, events, &mut self.message, &mut self.dialogs);
                    next = next.or(after);
                }
                // A scenario question: the answer goes to the event engine.
                if let (true, Some(game)) = (asked, self.game.as_mut()) {
                    let events = game.answer_question(close == Close::Yes);
                    let after = world_view::handle_events(game, events, &mut self.message, &mut self.dialogs);
                    next = next.or(after);
                }
                // A scenario event's window: the events after it run now (0x4ab1ec).
                if let (true, Some(game)) = (read, self.game.as_mut()) {
                    let events = game.event_window_closed();
                    if !events.is_empty() {
                        let after = world_view::handle_events(game, events, &mut self.message, &mut self.dialogs);
                        next = next.or(after);
                    }
                }
                // The windows are read: the building he walked into while one opened is
                // entered now (0x4bbc84).
                if let (true, Some(game)) = (self.dialogs.is_empty(), self.game.as_mut()) {
                    let events = game.enter_waiting_building();
                    if !events.is_empty() {
                        let after = world_view::handle_events(game, events, &mut self.message, &mut self.dialogs);
                        next = next.or(after);
                    }
                }
            }
        }
        // A scenario event's window the screen does not show (none queued) holds the
        // event scan no longer.
        let shown = self.dialogs.iter().any(|d| d.event.is_some() && !d.question);
        if let Some(game) = self.game.as_mut() {
            let events = game.release_unshown_window(shown);
            if !events.is_empty() {
                let after = world_view::handle_events(game, events, &mut self.message, &mut self.dialogs);
                next = next.or(after);
            }
        }
        self.fly_from_building(next.is_some());
        self.console.draw();
        display::draw_notice();
        // The language list over everything but the pointer (`language::open_list`).
        if widgets::popup_open() {
            let blocked = widgets::input_blocked();
            widgets::set_input_blocked(false);
            widgets::draw_popup();
            widgets::set_input_blocked(blocked);
        }
        // A newer release on offer, or how the update the player chose went.
        if self.update_open && next.is_none() && update_view::frame(matches!(self.screen, Screen::MainMenu | Screen::Options), &mut self.audio.settings.updates) {
            self.quit = true;
        }
        // The map import's question or notice, over the screen.
        if let Some(written) = map_import::modal() {
            self.maps_written(&written);
        }
        self.map_lacking_frame();
        // «Обновить игру из архива…»: its question, progress or notice, over the settings.
        game_import::modal();
        // The saves of an older release (`ui::saves_move`): its popup or its result, over the screen.
        saves_move::modal();
        // The analytics' questions («Помочь Раздору?», the crash report's question; `telemetry`).
        telemetry_view::modal();
        // The cloud saves' windows (the settings' «Облачные сохранения», `cloud_view`).
        cloud_view::modal();
        // The note of a transfer started from Settings («Прочее», «Отправить журнал…»).
        #[cfg(target_os = "android")]
        {
            transfer::note_window();
        }
        // The performance test's windows (`bench_view`): the choice, the run's progress, the results.
        bench_view::modal(self);
        // A fight decided on the map or in a building begins once the messages of that moment
        // are read (the original shows a meeting's words over the map, then the battle), and
        // on the map once the step that brought it has played: the attacker is seen arriving.
        if next.is_none() && self.dialogs.is_empty() && matches!(self.screen, Screen::WorldMap | Screen::Building(_)) {
            if let Some(game) = self.game.as_mut().filter(|g| g.foe.is_some() && !(matches!(self.screen, Screen::WorldMap) && g.step_playing())) {
                // A trailer shot fights its battle on the map (`battles map`), or hands it to the battle screen.
                next = match trailer::battle_on_map(game, &mut self.message, &mut self.dialogs) {
                    Some(screen) => Some(screen),
                    None => Some(saves::battle(game, (!self.test_play).then_some(&mut self.session))),
                };
            }
        }
        // A victory or defeat event ends the game once its window is read (not while a custom
        // battle, which has no game behind it, is on screen). The window of an event a step
        // brought is held until the step has played (`Game::tick_shown`), so it is waited for
        // too: the end comes after it, never before (events.md §11).
        let unshown = self.game.as_ref().is_some_and(Game::holds_events);
        // (While the «Итоги» page is up, or the record is watched over it, the game has ended already:
        // it is not ended again, which would reopen the page and repeat its records. See `ends_checked_on`.)
        if next.is_none() && self.dialogs.is_empty() && !unshown && !self.in_custom() && ends_checked_on(&self.screen) {
            let end = self.game.as_ref().and_then(Game::script_end);
            match end {
                // A campaign map: the next map starts at once (0x4b5b64), as in the original.
                // With no next map (not a campaign map, or its next map not in the install)
                // the original goes to the main menu once the window is read (0x4aba30 →
                // 0x4bfb34); Razdor's victory screen stays for the editor's test play.
                Some(ScriptEnd::Victory(_)) if !matches!(self.screen, Screen::Victory) => {
                    // The scenario list marks the map as won under the mod played (Razdor's, kept in the settings).
                    if let Some(razdor::rules::save::ScenarioRef::Map { file, .. }) = self.game.as_ref().and_then(|g| g.origin.as_ref()).filter(|_| !self.test_play) {
                        language::mark_completed(self.active_mod.as_deref(), file);
                        // The map's best mark ever, with the run's mark as it is now (Razdor's, 1532).
                        if let Some(game) = self.game.as_ref() {
                            razdor::rules::marks::record_victory(file, &game.run_mark());
                        }
                    }
                    next = Some(self.victory_end());
                }
                // The map's defeat event: its window was the last thing shown; the game
                // returns to the main menu (events.md §11, 0x4bfb34), after the «Итоги» page.
                Some(ScriptEnd::Defeat(_)) => next = Some(self.defeat_end(true)),
                _ => {}
            }
            // Razdor's package feature: a package story's ending (`victory` or `defeat` action) opens its
            // window once the others are read; its OK leaves the game (P3). Only a package has an ending.
            if let (true, Some(end)) = (self.pack.is_some(), self.game.as_ref().and_then(Game::story_end)) {
                let d = match end {
                    razdor::rules::triggers::Ending::Victory => dialog::Dialog::package_victory(self.pack.as_ref().and_then(|p| p.victory_words())),
                    razdor::rules::triggers::Ending::Defeat => dialog::Dialog::defeat(last_save_path().is_some()),
                };
                self.dialogs.push_back(d);
            }
            // A world spell that killed the whole army loses the game: the defeat report,
            // 250 ms later (0x4906eb → 0x4af658).
            if next.is_none() && !matches!(self.screen, Screen::Battle(..)) && self.game.as_ref().is_some_and(Game::army_fallen) {
                let due = crate::ui::clock::now() + razdor::av::BATTLE_REPORT_GAP_MS as f64 / 1000.0;
                self.dialogs.push_back(dialog::Dialog { not_before: Some(due), ..dialog::Dialog::defeat(last_save_path().is_some()) });
            }
        }
        // The noon report asks for an autosave, named by the date.
        if let Some(g) = self.game.as_mut().filter(|g| !g.ai_pending() && !bench::running()) {
            if let Some(name) = g.autosave_due.take() {
                razdor::frame_probe::time(razdor::frame_probe::Stage::Autosave, || saves::autosave_at_noon(g, &name));
            }
        }
        // The session slot (`session`): kept fresh while the game is played; no game on screen
        // (the main menu, the editor) ends the session. Razdor's own: a lost game is never kept, so
        // no state is taken while a battle's defeat report is queued or shown (a surrender loses with
        // the army alive; its report is `Dialog::defeat`).
        let session_ok = quick_save_ok && !self.test_play && !matches!(self.screen, Screen::Battle(_) | Screen::CustomBattle(_) | Screen::Editor) && !self.game.as_ref().is_some_and(|g| g.ai_pending()) && !self.dialogs.iter().any(|d| d.defeat);
        // Not during a performance test: its game is not the player's, so the session slot keeps the player's.
        if !bench::running() {
            razdor::frame_probe::time(razdor::frame_probe::Stage::Session, || self.session.tick(self.game.as_ref(), session_ok, crate::ui::clock::now()));
        }
        if let Some(path) = self.pending_load.take() {
            self.load(&path);
            return;
        }
        // Leaving a game started from the studio's «Играть» returns to the studio (Studio round S9).
        // Razdor's package feature: leaving the game for the main menu (or the selection) clears its package.
        if matches!(next, Some(Screen::MainMenu | Screen::ScenarioSelect)) {
            self.pack = None;
            story::set_package_root(None);
            self.audio.set_package_music(None);
            self.package_music_set = None;
        }
        #[cfg(feature = "studio")]
        if self.studio_return.is_some() && matches!(next, Some(Screen::MainMenu | Screen::ScenarioSelect)) {
            self.studio_return = None;
            self.game = None;
            self.dialogs.clear();
            self.message = None;
            self.screen = if self.studio.is_some() { Screen::Studio } else { Screen::MainMenu };
            return;
        }
        // Leaving a test play (main menu, or "new game" on an end screen) returns to the editor.
        if self.test_play && matches!(next, Some(Screen::MainMenu | Screen::ScenarioSelect)) {
            self.test_play = false;
            self.game = None;
            self.dialogs.clear();
            self.message = None;
            self.screen = Screen::Editor;
            return;
        }
        if let Some(next) = next {
            if matches!(next, Screen::Load(_)) {
                self.load_error = None;
            }
            if matches!(next, Screen::MainMenu | Screen::ScenarioSelect) {
                self.dialogs.clear();
            }
            // Back from a window over the map, the camera stays where it was (it never moved
            // under the window); from a battle or a menu it is on the hero again.
            let over_map = matches!(
                self.screen,
                Screen::Building(_) | Screen::Squad { .. } | Screen::Hero(_) | Screen::Spellbook { .. } | Screen::Menu(_) | Screen::Settings | Screen::Save(_) | Screen::Load(_)
            );
            if matches!(next, Screen::WorldMap) && !matches!(self.screen, Screen::WorldMap) && !over_map {
                self.map_view.reset();
            }
            if matches!(self.screen, Screen::WorldMap) && !matches!(next, Screen::WorldMap) {
                self.map_view.drop_grab();
            }
            // A window over the map closed: after a heal, a raise or a trade in the building
            // window the events are checked now (0x4b8d28(0) → 0x4b8f63).
            let side_window = matches!(
                self.screen,
                Screen::Building(_) | Screen::Squad { .. } | Screen::Hero(_) | Screen::Spellbook { .. } | Screen::Menu(_) | Screen::Settings | Screen::Save(_) | Screen::Load(_)
            );
            if let (true, true, Some(g)) = (matches!(next, Screen::WorldMap), side_window, self.game.as_mut()) {
                let events = g.window_closed();
                if !events.is_empty() {
                    let _ = world_view::handle_events(g, events, &mut self.message, &mut self.dialogs);
                }
            }
            // The development tree window (`evo_tree`) belongs to the army screen: leaving it closes the window.
            if !matches!(next, Screen::Squad { .. }) {
                evo_tree::close();
            }
            // The hero or army window closes (or gives way to the other): an item on the
            // pointer goes back into the pack's first empty cell (0x4b8d28 → 0x49a85c).
            let inventory = |s: &Screen| match s {
                Screen::Squad { .. } => 1,
                Screen::Hero(_) => 2,
                _ => 0,
            };
            if let (true, Some(g)) = (inventory(&self.screen) != inventory(&next), self.game.as_mut()) {
                g.drop_held();
            }
            // The army window opens: it recounts the hero's army (0x4d1814).
            if let (Screen::Squad { .. }, false, Some(g)) = (&next, matches!(self.screen, Screen::Squad { .. }), self.game.as_mut()) {
                g.army_window_opened();
            }
            if matches!(self.screen, Screen::ClassSelect { .. }) {
                self.message = None;
                // A map starts: the fog opens around the hero.
                if let (Screen::WorldMap, Some(g)) = (&next, self.game.as_ref()) {
                    self.map_view.open_around_hero(g);
                }
            }
            // A field that had the keyboard (the inventory filter) lets it go with its screen,
            // and the backpack's filter does not stay for the next game or the next visit.
            widgets::clear_focus();
            if matches!(self.screen, Screen::Squad { .. }) && !matches!(next, Screen::Squad { .. }) {
                items_view::clear_pack_filter();
            }
            // A battle that stands for its package's dialogs keeps its screen until they are read; the
            // screen the answer asked for goes after them (`BattleView::story_step`).
            match &mut self.screen {
                Screen::Battle(v) if v.story_holds() && !self.dialogs.is_empty() => v.defer_screen(next),
                _ => self.screen = next,
            }
        }
        self.play_log_frame();
        self.show_content();
    }
}

/// The save written last of `(written, path)` pairs (the later name when two share a second),
/// pinned or not: F10's autosave.
fn latest_save(saves: impl IntoIterator<Item = (u64, PathBuf)>) -> Option<PathBuf> {
    saves.into_iter().max().map(|(_, path)| path)
}

/// The save written last of every kind (manual and quick saves, autosaves, battle autosaves
/// included), pinned or not: the defeat report's «Загрузить последнее сохранение» (Razdor's,
/// the owner's request). None when there is no save at all.
fn last_save_path() -> Option<PathBuf> {
    let dir = save::games_dir()?;
    let kinds = [save::SaveKind::Manual, save::SaveKind::Auto];
    latest_save(kinds.into_iter().flat_map(|kind| save::list_files(&dir, kind)).map(|e| (e.written, e.path)))
}

/// Whether the game's end is looked for on `screen`: not on the «Итоги» page nor on the watching
/// screen. Both are shown over a game that has ended already (the record plays over its end state),
/// so ending it again would reopen the page and repeat its records (the owner's report).
fn ends_checked_on(screen: &Screen) -> bool {
    !matches!(screen, Screen::Summary(_) | Screen::Watch(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The end is looked for on the map and the menus. The «Итоги» page and the watching screen
    /// are excluded by `ends_checked_on`'s own arms; their values need a real page or a replay to
    /// build, so this test builds the others only.
    #[test]
    fn the_game_end_is_looked_for_on_the_map_and_the_menus() {
        assert!(ends_checked_on(&Screen::WorldMap));
        assert!(ends_checked_on(&Screen::MainMenu));
        assert!(ends_checked_on(&Screen::Settings));
    }

    /// Opening the editor shows its notice and keeps the editor on screen; the notice's close
    /// leaves the editor on screen too (the owner's decision, 2026-11-06).
    /// Ignored in the parallel run: `App::new` reads the player's real settings and switches the
    /// global language, which breaks tests running beside it that look up English names. Run it
    /// alone: `cargo test --release --bin razdor opening_the_editor -- --ignored`.
    #[test]
    #[ignore = "builds a real App (user settings, global language); run alone with --ignored"]
    fn opening_the_editor_shows_the_abandoned_notice_and_closing_it_keeps_the_editor() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let content = Arc::new(Content::builtin());
        // The assets' load awaits nothing without a window: one poll finishes it.
        let mut load = std::pin::pin!(Assets::load_with(content.clone(), dt_art::DtArt::from_env()));
        let Poll::Ready(assets) = load.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
            panic!("the assets load waits for something a test has no window for");
        };
        let mut app = App::new(assets, content);
        app.open_editor();
        assert!(matches!(app.screen, Screen::Editor));
        assert!(app.editor_notice, "the notice is up over the editor");
        app.close_editor_notice();
        assert!(!app.editor_notice, "closed");
        assert!(matches!(app.screen, Screen::Editor), "closing the notice leaves the editor");
    }

    /// The defeat report's load (Razdor's, the owner's request) takes the newest save of
    /// either kind, and none when there is no save: the button is then disabled.
    #[test]
    fn the_defeat_load_takes_the_newest_save_of_either_kind() {
        let manual = vec![(120, PathBuf::from("manual/quick")), (40, PathBuf::from("manual/old"))];
        let auto = vec![(90, PathBuf::from("auto/battle")), (30, PathBuf::from("auto/old"))];
        let all = manual.into_iter().chain(auto);
        assert_eq!(latest_save(all), Some(PathBuf::from("manual/quick")));
        let auto_last = vec![(50, PathBuf::from("manual/a")), (95, PathBuf::from("auto/b"))];
        assert_eq!(latest_save(auto_last), Some(PathBuf::from("auto/b")));
        assert_eq!(latest_save(Vec::<(u64, PathBuf)>::new()), None);
    }

    /// F10 (the owner's request) loads the autosave written last, whatever the list's order
    /// (pinned saves first) says.
    #[test]
    fn f10_takes_the_autosave_written_last() {
        let saves = vec![(50, PathBuf::from("pinned")), (90, PathBuf::from("b")), (90, PathBuf::from("c")), (70, PathBuf::from("a"))];
        assert_eq!(latest_save(saves), Some(PathBuf::from("c")));
        assert_eq!(latest_save(Vec::new()), None);
    }
}

#[cfg(test)]
mod mod_switch_tests {
    use super::*;

    /// The poll (1441): a worker's result is none while it runs, its value once it is sent, and
    /// an error when the worker ended without one (it panicked).
    #[test]
    fn a_worker_result_is_taken_once_it_is_there() {
        let (tx, rx) = std::sync::mpsc::channel::<u32>();
        assert!(finished(&rx).is_none(), "still running: nothing to apply");
        tx.send(7).unwrap();
        assert!(matches!(finished(&rx), Some(Ok(7))));
        let (tx, rx) = std::sync::mpsc::channel::<u32>();
        drop(tx);
        assert!(matches!(finished(&rx), Some(Err(()))), "a worker that ended without a result");
    }

    /// A choice that does not build reads no install and lists nothing: the list and the install
    /// stay as they were, and the reason is given (the switch is refused before the install is read).
    #[test]
    fn a_choice_that_does_not_build_reads_no_install() {
        let dir = std::env::temp_dir().join(format!("razdor-switch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let built = build_mod(&dir, &dir, Some("no/such"));
        assert!(built.built.is_err(), "a mod id that is no file name is refused");
        assert!(built.install.is_none() && built.scenarios.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A package opened straight into the game (`--pack <folder> [--map <id>] [--hero <class>]`).
pub struct PackRequest {
    pub folder: PathBuf,
    pub map: Option<String>,
    pub hero: razdor::rules::content::HeroClass,
}

/// Razdor's package feature: the `--pack` request of the command line, None without the flag.
/// The map is the package's first when none is named, the hero a Knight.
pub fn pack_requested() -> Option<Result<PackRequest, String>> {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--pack") {
        return None;
    }
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).filter(|a| !a.starts_with("--")).cloned();
    use razdor::rules::content::HeroClass;
    let hero = match value("--hero").as_deref() {
        None | Some("knight") => HeroClass::Knight,
        Some("archmage") => HeroClass::Archmage,
        Some("ranger") => HeroClass::Ranger,
        Some(other) => return Some(Err(format!("--hero: no class {other} (knight, archmage, ranger)"))),
    };
    Some(match value("--pack") {
        Some(folder) => Ok(PackRequest { folder: PathBuf::from(folder), map: value("--map"), hero }),
        None => Err("--pack: name a package folder".into()),
    })
}

/// Razdor's package feature: the package's music (`music` in map.toml), read through the package's
/// own files (its folder or its `.rzpack`) by its path in the package. A file that cannot be read
/// is logged and no music is set.
fn package_music(opened: &razdor::pack::open::Opened, rel: Option<&str>) -> Option<audio::PackageMusic> {
    let rel = rel?;
    let files = match razdor::pack::files::Files::load(&opened.path) {
        Ok(files) => files,
        Err(e) => {
            razdor::diag!("package music {rel}: {e}");
            return None;
        }
    };
    let Some(bytes) = files.get(rel) else {
        razdor::diag!("package music {rel}: not in the package");
        return None;
    };
    Some(audio::PackageMusic { name: rel.to_string(), bytes: Arc::new(bytes.to_vec()) })
}

/// Razdor's package feature: the packages listed from the hub's packages folder.
#[cfg(test)]
mod package_listing_tests {
    use super::*;

    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        if from.is_dir() {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap().flatten() {
                copy_tree(&e.path(), &to.join(e.file_name()));
            }
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }

    #[test]
    fn a_listed_package_is_an_entry_and_a_broken_one_is_skipped() {
        let Ok(install) = razdor::dt::install::DtInstall::from_env() else {
            eprintln!("skipped: no install (RAZDOR_DT_DIR)");
            return;
        };
        // A temporary folder stands for the hub's folder; the player's data is not touched.
        let root = std::env::temp_dir().join(format!("razdor-package-listing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = razdor::hub::packages_dir(&root);
        let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/hello-story");
        copy_tree(&example, &folder.join("hello-story"));
        let broken = folder.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("package.toml"), "not = [ a package").unwrap();

        let entries = package_entries_in(&folder, Some(&install));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(entries.len(), 1, "the broken package is logged and skipped");
        let e = &entries[0];
        assert!(e.file.starts_with("package:"), "a package entry is named by its id: {}", e.file);
        let p = e.package.as_ref().expect("a package entry names its package");
        assert!(!p.map.is_empty(), "the entry names the package's map");
        assert!(e.scenario.header.offered_classes().iter().any(|&c| c), "the package's map offers a class");
    }
}

#[cfg(test)]
mod package_save_tests {
    use super::*;

    /// A save's package is found by its origin (id, version, hash and map), among the trusted folders
    /// (here the packages folder); a missing or a changed package is not the save's.
    #[test]
    fn a_save_finds_its_package_by_the_same_id_version_hash_and_map() {
        let Ok(install) = razdor::dt::install::DtInstall::from_env() else {
            eprintln!("skipped: no install (RAZDOR_DT_DIR)");
            return;
        };
        // A temporary folder stands for the hub's folder; the player's data is not touched.
        let root = std::env::temp_dir().join(format!("razdor-package-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = razdor::hub::packages_dir(&root).join("hello-story");
        let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/hello-story");
        copy_example(&example, &folder);
        let opened = razdor::pack::open::open(&folder, None, razdor::pack::open::lang(), &install).expect("the example opens");
        let origin = opened.origin();
        let missing = root.join("missing");
        let found = package_of_saved_path(&install, &origin, &[missing.clone(), folder.clone()]);
        assert!(found.is_some_and(|p| p.same_package(&origin)), "the package is found in the packages folder");
        assert!(package_of_saved_path(&install, &origin, &[missing]).is_none(), "a missing package is not found");
        let mut changed = origin.clone();
        if let save::ScenarioRef::Pack { hash, .. } = &mut changed {
            *hash ^= 1;
        }
        assert!(package_of_saved_path(&install, &changed, std::slice::from_ref(&folder)).is_none(), "a changed package is not the save's");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A save naming a valid, matching package outside the trusted folders finds nothing: the path it
    /// names is not a candidate. The same package, once the run has opened it, is found.
    #[test]
    fn a_save_does_not_open_the_package_it_names_outside_the_trusted_folders() {
        let Ok(install) = razdor::dt::install::DtInstall::from_env() else {
            eprintln!("skipped: no install (RAZDOR_DT_DIR)");
            return;
        };
        let root = std::env::temp_dir().join(format!("razdor-package-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hub_packages = razdor::hub::packages_dir(&root.join("hub"));
        let outside = root.join("elsewhere").join("hello-story");
        let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packs/hello-story");
        copy_example(&example, &outside);
        let opened = razdor::pack::open::open(&outside, None, razdor::pack::open::lang(), &install).expect("the example opens");
        let origin = opened.origin();
        let none = package_of_saved_path(&install, &origin, std::slice::from_ref(&hub_packages));
        assert!(none.is_none(), "a package the save names outside the trusted folders is not found");
        let found = package_of_saved_path(&install, &origin, std::slice::from_ref(&outside));
        assert!(found.is_some_and(|p| p.same_package(&origin)), "a package the run opened is found");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The candidate builder: a saved path is never a candidate by itself (a network path too); a
    /// trusted folder equal to the saved text is tried first. Pure: nothing is opened or statted.
    #[test]
    fn a_saved_path_is_never_a_candidate() {
        let share = r"\\host\share\x";
        assert!(package_candidates(share, &[]).is_empty(), "no trusted folder, no candidate");
        let trusted = vec![std::path::PathBuf::from("/hub/packages/a"), std::path::PathBuf::from("/hub/packages/b")];
        let c = package_candidates(share, &trusted);
        assert_eq!(c, trusted, "the trusted folders only, in their order");
        assert!(!c.iter().any(|p| p.display().to_string().contains("host")), "the saved path is not a candidate");
        let c = package_candidates("/hub/packages/b", &trusted);
        assert_eq!(c.first().map(|p| p.display().to_string()), Some("/hub/packages/b".to_string()), "an equal trusted folder is tried first");
        assert_eq!(c.len(), 2, "no candidate is listed twice");
    }

    fn copy_example(from: &std::path::Path, to: &std::path::Path) {
        if from.is_dir() {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap().flatten() {
                copy_example(&e.path(), &to.join(e.file_name()));
            }
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }
}
