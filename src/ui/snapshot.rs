//! Debug snapshots, for comparing screens with the original without playing to them:
//! `RAZDOR_SCENE` sets the screen up, `RAZDOR_SNAPSHOT=<file.png>` saves the frame after
//! `RAZDOR_SNAPSHOT_FRAMES` frames (default 20) and quits. Meant for an invisible display,
//! e.g. `xvfb-run -s "-screen 0 1024x768x24" razdor` with `RAZDOR_SIZE=1024x768`.
//! `RAZDOR_LOADER=holiday|catalog` shows the main menu's bottom-left loader as that background job runs (`holiday_start::loader_label`).
//! `RAZDOR_SNOWFALL=0` turns the falling snow off (the setting «Снегопад»; the snow on the land stays) on the map and in the menu.
//!
//! Scenes (`<map>` is a map file name of the install without `.DTm`, e.g. `РК3-Столица`):
//! `title`, `fonts` (sample lines in many scripts), `update` (a made-up release on offer), `authors[:<seconds>]`, `options[:<group>]`, `scenarios[:<map>]`, `import-notice[:<state>]` (the scenario list with «Добавить карту…»'s notice; with a state, the refused map «Дальняя провинция» needs the mod «Evolution» and its window shows the offer: `checking`, `installed`, `download`, `busy` (the download runs), `missing` (not in the catalog), `unknown`), `start-notice:download` (the start's window with the download offer), `tutorial`, `holiday-welcome` (the main menu with the holiday look's welcome window up), `load[:manual|auto[:<row>]]`, `editor[:<map>[:<text to find>]]`, `classes:<map>`, `map:<map>[:x,y]`, `minimap:<map>`, `clash:<map>` (the first two armies fight on the explored map), `walk:<map>:dx,dy` (the
//! hero sets off that many cells away), `building:<map>:<n>`
//! (the hero in the n-th building; `:barracks`, `:garrison`, `:market`, `:sanctuary` open that tab; `:store` makes it his with loot and opens its store (the store tab shows only with `RAZDOR_SCENE_EXPERIMENTAL=store`, the switch «Склад в своих зданиях»); `:market-pack` the market's pack list), `army:<map>[:<n>[:<unit id>[:<level>]]]` (squad member n selected, made that unit at that level), `journal:<map>` / `hero:<map>[:<tab>]`, `spells:<map>` (`spells-pages:<map>`: 20 spells, page 2 open),
//! `menu:<map>`, `defeat:<map>` (the lost battle's report), `event:<map>:<n>` (the map's event n's window; `RAZDOR_SCENE_LOST=<id>,…` adds its lost-items row; `RAZDOR_SCENE_JOINED=<id>,…` and `RAZDOR_SCENE_LEFT=<id>,…` its units rows),`learnt:<map>[:<id>,…]` (the event window with new spells, the hero with no mana), `report:<map>[:<gold>]` (the noon report), `settings:<map>[:<group>|keys]` (`<group>`: map, battle, screen, controls, other; `keys`: Razdor's keys window over the controls group), `battle:<map>:<n>` (against the n-th army), `hub[:<tab>[:<id>[:<search>]]]` ("Maps and mods"), `studio-start` (Razdor Studio's start page), `studio[:<folder>][:<map>][:<army>][:<option>…]` (Razdor Studio on a package folder, the hello-story sample by default: that map shown, that army selected; options `drawer`, `scale=<pct>`, `tool=<name>`, `brush=<n>`), `custom` (the custom battle
//! setup), `custom-battle` (its first round; `custom-battle:watch` watches the AI play it). `RAZDOR_SCENE_DEBUG=1` turns the map's debug overlay (F3) on; `RAZDOR_SCENE_SHOW=x,y,r` shows
//! a place as a lantern event does; `RAZDOR_SCENE_CONSOLE=help;gold 100` opens the cheat
//! console after those commands, `RAZDOR_SCENE_CONSOLE_LINE=go` opens it with that line typed (the
//! completion list under it); `RAZDOR_SCENE_FILTER=text` fills the inventory filter
//! (army screen, market); `RAZDOR_SCENE_QUIET=1` drops
//! the scenario's messages every frame, to see the screen under them; `RAZDOR_MOUSE=x,y`
//! puts the pointer there (`RAZDOR_MOUSE_RIGHT=1` also holds the right button there: the map's tooltips); `RAZDOR_SCENE_SPELLS=<id>,…` puts those spells on every unit; `RAZDOR_SCENE_TARGET=<id>` starts the targeting of that enemy spell on the map; `RAZDOR_SCENE_MANA=<n>` sets the hero's mana in the `spells` scene; `RAZDOR_SCENE_PREVIEW=1` shows the first spell's card at the pointer in the `learnt` scene; `RAZDOR_SCENE_POTION=1` gives every unit of the army a
//! drunk potion. `RAZDOR_SCENE_LANGUAGE=1` opens the language list (`options:<group>`, `settings:<map>:<group>`). `RAZDOR_SCENE_LANG_LIST=1` opens the new-game list's map-language drop-down (`scenarios`). `replay:<step>` with `RAZDOR_REPLAY=<actions.jsonl>`: the diff
//! `RAZDOR_SCENE_EXPERIMENTAL=bonuses,items,potions,cells,free,auto,undying,fast,bless,poison,spells,merchant,rear,store,counter,corpse` enables selected playthrough rules;
//! `RAZDOR_SCENE_RULES=1` opens their menu over `scenarios`. `RAZDOR_SCENE_CARD=1` opens the picked map's card
//! in the `scenarios:<map>` scene on a phone held upright (its list view otherwise). `RAZDOR_SCENE_BONUS_ITEMS=1`
//! equips the hero with available distinct bonus items to exercise the trait scrollbar.
//! test's action list played to that step. `RAZDOR_SCENE_BATTLE_EXIT=1` opens a battle
//! scene's leave-battle window, `RAZDOR_SCENE_BATTLE_RESTART=1` the same with its «Рестарт»
//! question open; `menu:<map>:restart` is the map's exit window with its question open, and
//! `RAZDOR_SCENE_READER=1` opens the diary reader of a `hero` scene (a phone's, with `RAZDOR_DP`).
//! `RAZDOR_SCENE_LIST_READER=1` opens the whole-list reader of a `hero` scene (a phone's).
//! `RAZDOR_SCENE_PACK_AT=<cell>:<id>,…` puts items in those pack
//! cells; `RAZDOR_SCENE_HELD=<id>` puts an item on the pointer (hero and army windows); `RAZDOR_SCENE_PREVIEW=1` in `message:` (with `RAZDOR_MOUSE` on an item and `RAZDOR_MOUSE_RIGHT=1`) shows the first item's card at the pointer over the window;
//! `RAZDOR_SCENE_WEAR=<id>,…` wears those items on the squad member of `army:<map>:<n>:<unit>`.
//! `RAZDOR_SCENE_CONSENT=1` draws the analytics' «Помочь Раздору?» question over any scene, and
//! `RAZDOR_SCENE_CRASH=save|none` the crash question with or without its save (`telemetry_view`).
//! `RAZDOR_SCENE_SIGN_OFF=1` switches that member's promotion sign off (`army:<map>:<n>:<unit>`).
//! `RAZDOR_SCENE_DEAD=1` makes that member a corpse (`army:<map>:<n>`).
//! `RAZDOR_SCENE_SELECT=<n>` selects squad member n in the `building:` window (its card shows).
//! `RAZDOR_SCENE_EVO=line|web` opens the «Дерево развития» window over the `army:` scene's member n, on its
//! line or at the whole tree.
//! `RAZDOR_SCENE_PAN=dx,dy` holds the interface's pan at that offset (windows larger than the screen).
//! `RAZDOR_SCENE_MAP_PAN=<cells>` moves the map's camera east by that many cells a frame, half the map's width in the view.
//! `RAZDOR_SCENE_SAVE=<file.rzsave>` takes the game of a map scene (`walk`, `map`, …) from that
//! save, loaded as the Load screen loads one, instead of a fresh scenario; the scene's map name is
//! then not used (only `classes` needs it). A save that does not load is logged with its reason.
//! `RAZDOR_TEXT_SIZE=<1|1.25|1.5>` sets the text size and `RAZDOR_LARGE_WINDOWS=1` turns the large
//! pop-up message windows on (the original's size and off otherwise; the saved settings are ignored).
//! `RAZDOR_SCENE_SCROLL=<px>` starts a scrolled list (the phone's options, the F1 list) that far down.
//! `RAZDOR_SCENE_EVENT_SCROLL=<rows>` starts the event window's text that many rows down (with `event:`).
//! `RAZDOR_DP=<f32>` is a phone's density (screen px per dp): the phone layout of the pop-ups and
//! the event window (their size in dp, the window's width following the screen), on the desktop.
//! `RAZDOR_TOUCHPAD=1` turns the touchpad mode on (also off the phone: `touchpad::allow_offscreen`), so its cursor shows in a snapshot.
//! `RAZDOR_SNAPSHOT_FPS=1` and `RAZDOR_SNAPSHOT_DEBUG=1` turn the FPS counter and the debug mode's strip on, whatever the scene.
//! `pack:<folder>[:<map>]` starts the package at that folder as a game (the hero a knight, `App::start_package`) and shows its first dialog (`story::package_dialog`). `RAZDOR_SCENE_STEPS=24,31;hours 6;show gate` plays its story on first, every dialog answered with its first choice and a battle that stops for the story stopped at once: a walk to a cell, a wait, and last a dialog to show.
//! `RAZDOR_KEYBOARD=<px>` is the on-screen keyboard's height (physical px) a phone reports: the
//! windows with a name field (`classes:<map>`, `save:<map>`) move above it.
//!
//! Every map scene starts its map as a new game (`Game::from_scenario`): nothing is carried
//! over from a campaign's map before, so a later map whose opening events check for what it
//! should have brought ends at once by its own defeat event (РК2 does without the herald,
//! so `battle:РК2-…:0` shows the defeat screen). The game is not at fault there.

use razdor::local;
use razdor::rules::content::HeroClass;
use razdor::rules::game::{Foe, Game};
use razdor::rules::town::first_tab;

use super::items_view::DiaryTab;

use super::battle_view::BattleView;
use super::building_view::BuildingView;
use super::saves::{Back, LoadView};
use super::{App, Screen};

local! {
    /// The `fonts` scene is on.
    static FONTS_SCENE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The `fonts` scene's lines: one per script a translated map may carry.
const FONT_SAMPLES: &[&str] = &[
    "English: The hero enters the town of Ravenhold.",
    "Русский: Герой входит в город «Вороний холм» — 120 золота.",
    "Deutsch: Größere Übermacht, schöne Grüße aus Köln.",
    "Ελληνικά: Ο ήρωας μπαίνει στην πόλη.",
    "हिन्दी: नायक शहर में प्रवेश करता है।",
    "中文: 英雄进入了城镇。",
    "日本語: 勇者は町に入った。カタカナ",
    "Tiếng Việt: Người anh hùng vào thành phố.",
];

/// Draws the `fonts` scene over the frame: the samples in each of the interface's faces,
/// with a line under each as wide as `widgets::measure` says (drawing and measuring must
/// agree), centred and shortened copies, and the fallback chain.
pub fn draw_overlay() {
    use super::dt_font::{with_face, Face};
    use super::widgets;
    use macroquad::prelude::*;
    if !FONTS_SCENE.with(|f| f.get()) {
        return;
    }
    draw_rectangle(0.0, 0.0, screen_width(), screen_height(), Color::new(0.08, 0.07, 0.06, 1.0));
    let mut y = 22.0;
    let mode = format!("{:?}", super::dt_font::mode());
    // A developer's caption (snapshots only), not an interface text.
    let caption = format!("mode {mode}; chain: {}", super::script_font::chain_names().join(", "));
    widgets::text(&caption, 10.0, y, 13.0, widgets::DIM);
    y += 8.0;
    for (face, size) in [(Face::Body, 18.0), (Face::Title, 18.0), (Face::Subtitle, 16.0)] {
        with_face(face, || {
            for (i, s) in FONT_SAMPLES.iter().enumerate() {
                y += size * 1.35;
                let x = if i % 2 == 0 { 10.0 } else { 20.0 };
                let w = widgets::measure(s, size).width;
                draw_line(x, y + 3.0, x + w, y + 3.0, 1.0, Color::new(0.9, 0.3, 0.2, 0.8));
                if face == Face::Title {
                    super::chrome::shadow_text(s, x, y, size, widgets::INK);
                } else {
                    widgets::text(s, x, y, size, widgets::INK);
                }
            }
        });
    }
    // Centred and shortened to a box: the box's edges must hold the text.
    y += 30.0;
    for (i, s) in FONT_SAMPLES.iter().enumerate().skip(4).take(3) {
        let bx = 10.0;
        let by = y + (i - 4) as f32 * 26.0;
        draw_rectangle_lines(bx, by - 18.0, 260.0, 24.0, 1.0, widgets::DIM);
        widgets::text_fit(s, bx + 2.0, by, 256.0, 18.0, widgets::ACCENT);
        draw_rectangle_lines(300.0, by - 18.0, 400.0, 24.0, 1.0, widgets::DIM);
        widgets::text_centered(s, 500.0, by, 18.0, widgets::ACCENT);
    }
}

/// Where to save the snapshot and after how many frames.
pub fn target() -> Option<(String, u64)> {
    let path = std::env::var("RAZDOR_SNAPSHOT").ok()?;
    let frames = std::env::var("RAZDOR_SNAPSHOT_FRAMES").ok().and_then(|f| f.trim().parse().ok()).unwrap_or(20);
    Some((path, frames))
}

/// `RAZDOR_SNAPSHOT_SERIES=<count>:<every>`: a picture every `every` frames from the snapshot's frame count, `count` of
/// them, for the frames of a moving scene (the water's GIFs). None unless set.
pub fn series() -> Option<(u64, u64)> {
    let v = std::env::var("RAZDOR_SNAPSHOT_SERIES").ok()?;
    let (count, every) = v.split_once(':')?;
    let (count, every): (u64, u64) = (count.trim().parse().ok()?, every.trim().parse().ok()?);
    (count > 0 && every > 0).then_some((count, every))
}

/// The file of picture `k` of a series: `path` with `-<k>` before its extension.
pub fn series_path(path: &str, k: u64) -> String {
    match path.rfind('.') {
        Some(dot) => format!("{}-{k:03}{}", &path[..dot], &path[dot..]),
        None => format!("{path}-{k:03}"),
    }
}

/// The window size asked for by `RAZDOR_SIZE=<w>x<h>`.
pub fn size() -> Option<(i32, i32)> {
    let s = std::env::var("RAZDOR_SIZE").ok()?;
    let (w, h) = s.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// The scenario's messages are dropped every frame (`RAZDOR_SCENE_QUIET`).
pub fn quiet() -> bool {
    std::env::var("RAZDOR_SCENE_QUIET").is_ok_and(|v| !v.is_empty())
}

local! {
    /// `RAZDOR_SCENE_LANGUAGE` has opened the language list.
    static LANGUAGE_OPENED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// `RAZDOR_SCENE_MOD_LIST` has opened the «Мод» list of the new-game window.
    static MOD_LIST_OPENED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The same for the language filter (1675).
    static LANG_LIST_OPENED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// `RAZDOR_SCENE_BASE_MAPS` has scrolled the new-game list to the base game's group.
    static BASE_MAPS_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `RAZDOR_SCENE_MOD_LIST=1`: the new-game window's «Мод» drop-down opens, once (1441: the phone
/// check of the filter that must not bring the keyboard up).
pub fn open_mod_list() -> bool {
    if MOD_LIST_OPENED.with(|o| o.get()) || !std::env::var("RAZDOR_SCENE_MOD_LIST").is_ok_and(|v| v == "1") {
        return false;
    }
    MOD_LIST_OPENED.with(|o| o.set(true));
    true
}

/// `RAZDOR_SCENE_LANG_LIST=1`: the new-game window's map-language drop-down opens, once (1675).
pub fn open_lang_list() -> bool {
    if LANG_LIST_OPENED.with(|o| o.get()) || !std::env::var("RAZDOR_SCENE_LANG_LIST").is_ok_and(|v| v == "1") {
        return false;
    }
    LANG_LIST_OPENED.with(|o| o.set(true));
    true
}

/// `RAZDOR_SCENE_BASE_MAPS=end|open`: the new-game list is scrolled to its end, where the base
/// game's group is (1445b), once; `open` opens that group too. Returns whether it opens (`None`:
/// the scene does not ask).
pub fn base_maps_scene() -> Option<bool> {
    let mode = std::env::var("RAZDOR_SCENE_BASE_MAPS").ok()?;
    if BASE_MAPS_SHOWN.with(|o| o.get()) {
        return None;
    }
    BASE_MAPS_SHOWN.with(|o| o.set(true));
    match mode.as_str() {
        "end" => Some(false),
        "open" => Some(true),
        _ => None,
    }
}

/// `RAZDOR_SCENE_CARD=1`: the picked map of the `scenarios:<map>` scene opens its card (a phone held
/// upright; `new_game`).
pub fn card_scene() -> bool {
    std::env::var("RAZDOR_SCENE_CARD").is_ok_and(|v| v == "1")
}

/// `RAZDOR_SCENE_MOD_BUSY=1`: the new-game window shows a mod being built («Готовлю мод…»).
pub fn mod_busy() -> bool {
    std::env::var("RAZDOR_SCENE_MOD_BUSY").is_ok_and(|v| v == "1")
}

/// `RAZDOR_SCENE_LANGUAGE=1`: the first language button drawn (the advanced
/// settings') opens its list, once.
pub fn open_language_list() -> bool {
    if LANGUAGE_OPENED.with(|o| o.get()) || !std::env::var("RAZDOR_SCENE_LANGUAGE").is_ok_and(|v| v == "1") {
        return false;
    }
    LANGUAGE_OPENED.with(|o| o.set(true));
    true
}

/// `RAZDOR_SCENE_PACK_VIEW=<group>,<order>`: the item group (`all`, `weapons`, `armour`,
/// `helms`, `shields`, `rings`, `amulets`, `potions`, `other`) and order (`shown`, `name-up`, `name-down`,
/// `price-down`, `price-up`) the backpack and the market show; an unknown word leaves it out.
fn pack_view_from_env() -> Option<(razdor::rules::pack_order::ItemGroup, razdor::rules::pack_order::PackSort)> {
    use razdor::rules::pack_order::{ItemGroup, PackSort};
    let v = std::env::var("RAZDOR_SCENE_PACK_VIEW").ok()?;
    let (group, sort) = v.split_once(',').unwrap_or((v.as_str(), "shown"));
    let group = match group {
        "all" => ItemGroup::All,
        "weapons" => ItemGroup::Weapons,
        "armour" => ItemGroup::Armour,
        "helms" => ItemGroup::Helms,
        "shields" => ItemGroup::Shields,
        "rings" => ItemGroup::Rings,
        "amulets" => ItemGroup::Amulets,
        "potions" => ItemGroup::Potions,
        "other" => ItemGroup::Other,
        _ => return None,
    };
    let sort = match sort {
        "shown" => PackSort::Shown,
        "name-up" => PackSort::NameUp,
        "name-down" => PackSort::NameDown,
        "price-down" => PackSort::PriceDown,
        "price-up" => PackSort::PriceUp,
        _ => return None,
    };
    Some((group, sort))
}

/// `RAZDOR_MOUSE=x,y`: the pointer stands there (tooltips, hover looks).
fn pointer() -> Option<(f32, f32)> {
    let s = std::env::var("RAZDOR_MOUSE").ok()?;
    let (x, y) = s.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// `RAZDOR_SCENE_PAN=dx,dy`: the interface's pan holds that offset (a window panned over the
/// screen at an interface scale above the fit, `ui::pan`).
fn pan_offset() -> Option<(f32, f32)> {
    let s = std::env::var("RAZDOR_SCENE_PAN").ok()?;
    let (x, y) = s.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// `RAZDOR_SCENE_MAP_PAN=<cells>`: the map's camera moves east by that many cells every frame, on the explored map, half
/// the map's width in the view (`world_view::world_frame`). Snapshots only.
pub fn map_pan() -> Option<f32> {
    static STEP: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *STEP.get_or_init(|| {
        std::env::var_os("RAZDOR_SNAPSHOT")?;
        std::env::var("RAZDOR_SCENE_MAP_PAN").ok()?.trim().parse().ok()
    })
}

/// `replay:<step>`: the action list `RAZDOR_REPLAY` (the diff test's, `razdor --replay`)
/// played up to and including action `<step>` (all of it without a step), and its screen:
/// the map, the building window or the battle. Dialogs still waiting are not shown.
fn stage_replay(app: &mut App, step: Option<&str>) -> Result<(), String> {
    use razdor::difftest::{read_action_list, Runner, Source};
    let list = std::env::var("RAZDOR_REPLAY").map_err(|_| "RAZDOR_REPLAY names no action list")?;
    let actions = read_action_list(std::path::Path::new(&list), None, None)?;
    let last = match step {
        Some(s) => s.parse::<usize>().map_err(|_| "bad step")?,
        None => actions.len().saturating_sub(1),
    };
    let dt = app.assets.dt.as_ref().ok_or("no install")?;
    let mut r = Runner::new(Source::Install(&dt.install));
    for a in actions.iter().take(last + 1) {
        r.apply(a)?;
    }
    let (mut game, battle, building) = r.into_view().ok_or("the list has no new_game")?;
    game.pos = game.world.map.center(game.tile());
    app.screen = match (battle, building) {
        (Some(b), _) => Screen::Battle(Box::new(BattleView::new(*b))),
        (None, true) => {
            let loc = game.location.map(|l| &game.world.locations[l]).ok_or("no building")?;
            Screen::Building(BuildingView::new(first_tab(loc, &game.content).ok_or("the building has no window")?))
        }
        (None, false) => Screen::WorldMap,
    };
    game.look_around();
    app.assets.set_content(game.content.clone());
    app.dt_content = Some(game.content.clone());
    app.game = Some(game);
    Ok(())
}

/// `RAZDOR_WATCH=<.rzreplay>` with the watching screen (`ui::watch`) at the step named by `arg`,
/// comma-separated: `play` (the game runs), `battle` (the playback runs to a battle's choice),
/// `day=<n>` (seek to that day), `speed=<index>`, `drift` (the drift window: the playback runs to
/// its first mismatch).
fn stage_watch(app: &mut App, arg: Option<&str>) -> Result<(), String> {
    use super::watch::{Mode, WatchView};
    let path = std::env::var("RAZDOR_WATCH").map_err(|_| "RAZDOR_WATCH names no replay file")?;
    let content = app.dt_content.clone().ok_or("no install")?;
    let install = razdor::rules::save::install_dir();
    // `corrupt`: the second day-end check changed in memory, and its checkpoint cannot be restored, so the
    // playback stops at a drift (a mismatch alone heals to that checkpoint, see `ReplayPlayer::set_healing`).
    let player = if arg.is_some_and(|a| a.split(',').any(|s| s == "corrupt")) {
        let mut file = razdor::rules::recording::file::read(std::path::Path::new(&path))?;
        let k = file.segments[0].keyframes.get(1).ok_or("no second keyframe")?.after - 1;
        if let razdor::rules::recording::stream::Input::Engine(razdor::rules::recording::stream::EngineInput::Check { hash }) = &mut file.segments[0].entries[k].input {
            *hash ^= 1;
        }
        file.segments[0].keyframes[1].snapshot = vec![0u8; 8];
        razdor::rules::recording::watch::ReplayPlayer::new(file, content.clone(), install.as_deref(), None)
    } else {
        razdor::rules::recording::watch::ReplayPlayer::open(std::path::Path::new(&path), content.clone(), install.as_deref(), None)?
    };
    let mut view = WatchView::with_player(player, Some(Screen::WorldMap))?;
    for step in arg.unwrap_or("").split(',').filter(|s| !s.is_empty()) {
        match step.split_once('=') {
            Some(("day", n)) => {
                // The day counts from the record's first day, as the timeline does.
                let (first, _) = view.days();
                view.seek_day(first + n.parse::<u64>().map_err(|_| "bad day")?);
                while view.mode() == Mode::Seeking {
                    view.tick(1.0 / 30.0);
                }
            }
            Some(("speed", i)) => view.set_speed(i.parse::<usize>().map_err(|_| "bad speed")?),
            _ => match step {
                "play" => view.playing = true,
                "corrupt" => {}
                "watch-battle" => view.choose(super::watch::Choice::Watch),
                "skip-battle" => view.choose(super::watch::Choice::Skip),
                "battle" | "drift" => {
                    view.playing = true;
                    let done = |v: &WatchView| if step == "battle" { v.choosing() } else { v.mode() == Mode::Drifted };
                    while !done(&view) && !matches!(view.mode(), Mode::Ended | Mode::Drifted) {
                        view.tick(1.0 / 30.0);
                    }
                    view.playing = false;
                }
                other => return Err(format!("unknown watch step {other}")),
            },
        }
    }
    app.assets.set_content(content);
    app.screen = Screen::Watch(Box::new(view));
    Ok(())
}

/// `RAZDOR_SCENE_PRESET=<frame>:<preset>`: at that frame the settings take the quality preset (`original`, `low`,
/// `medium` or `high`), as the settings window's row sets it: a snapshot of the change over an open window (the
/// frozen map's copy follows it, `map_freeze`).
pub fn preset_later(app: &mut App, frame: u64) {
    let Ok(spec) = std::env::var("RAZDOR_SCENE_PRESET") else { return };
    let Some((at, name)) = spec.split_once(':') else { return };
    if at.trim().parse::<u64>().ok() != Some(frame) {
        return;
    }
    use super::quality_preset::{set, Preset};
    let preset = match name.trim() {
        "original" => Preset::Original,
        "low" => Preset::Low,
        "medium" => Preset::Medium,
        "high" => Preset::High,
        _ => return,
    };
    set(&mut app.audio.settings, preset);
}

/// `RAZDOR_SCENE_OPEN=<frame>:<window>[,<frame>:<window>…]`: at that frame the window
/// opens over the scene, as its button opens it (`load`, `army`, `spells`, `journal`,
/// `menu`, `keys` (the F1 list), `minimap`, `building:<n>`; `map` closes it), for the frame timer (`RAZDOR_PROFILE`) to time
/// its opening. Returns true at such a frame.
pub fn open_later(app: &mut App, frame: u64) -> bool {
    let Ok(specs) = std::env::var("RAZDOR_SCENE_OPEN") else { return false };
    let Some((spec, what)) = specs.split(',').find_map(|spec| {
        let (at, what) = spec.split_once(':')?;
        (at.trim().parse::<u64>().ok() == Some(frame)).then_some((spec, what))
    }) else {
        return false;
    };
    let started = web_time::Instant::now();
    // The F1 key list (`keys`) over the scene: the phones' «Клавиши» opens it the same way.
    if what == "keys" {
        app.help = true;
        return true;
    }
    // The minimap (`M`) over the map: its first open is timed by the frame probe.
    if what == "minimap" {
        app.map_view.minimap = true;
        return true;
    }
    let mut parts = what.split(':');
    let next = match parts.next().unwrap_or_default() {
        "load" => Some(Screen::Load(LoadView::new(if app.game.is_some() { Back::Map } else { Back::Title }))),
        "army" => Some(Screen::Squad { selected: Default::default(), scroll: 0, back: None }),
        "spells" => Some(Screen::Spellbook { selected: 0, page: 0, filter: Default::default() }),
        "journal" => Some(Screen::Hero(Default::default())),
        "hero" => Some(Screen::Hero(Default::default())),
        "menu" => Some(Screen::Menu(false)),
        "map" => Some(Screen::WorldMap),
        "building" => app.game.as_mut().and_then(|game| {
            let l: usize = parts.next()?.parse().ok()?;
            let tab = first_tab(game.world.locations.get(l)?, &game.content)?;
            game.location = Some(l);
            Some(Screen::Building(BuildingView::new(tab)))
        }),
        _ => None,
    };
    match next {
        Some(next) => {
            app.screen = next;
            razdor::diag!("opened {what}: {:.1} ms to set up", started.elapsed().as_secs_f64() * 1000.0);
            true
        }
        None => {
            razdor::diag!("RAZDOR_SCENE_OPEN={spec}: cannot open that here");
            false
        }
    }
}

/// `RAZDOR_SCENE_ARMY_HOVER=enemy`: the hero stands two cells off the first enemy army on the
/// map and the pointer sits on that army with the right button held (`RAZDOR_MOUSE_RIGHT=1`),
/// so its hover card shows (the spells on its units).
fn hover_army_for_snapshot(app: &mut App) {
    if std::env::var("RAZDOR_SCENE_ARMY_HOVER").is_err() {
        return;
    }
    let Some(game) = app.game.as_mut() else { return };
    let Some(i) = game.world.armies.iter().position(|a| a.hostile()) else {
        razdor::diag!("RAZDOR_SCENE_ARMY_HOVER: no enemy army on the map");
        return;
    };
    let tile = game.world.armies[i].tile(&game.world.map);
    game.pos = game.world.map.center((tile.0 + 2, tile.1));
    // `RAZDOR_SCENE_ARMY_DEAD=1`: troop 1 is a corpse with its hurt at the maximum (the report's
    // case), troop 2 a battle's corpse whose hurt stays as it was (0): their cards show dead.
    if std::env::var("RAZDOR_SCENE_ARMY_DEAD").is_ok_and(|v| v == "1") {
        let content = game.content.clone();
        let troops = &mut game.world.armies[i].troops;
        if let Some(t) = troops.get_mut(1) {
            t.hurt = razdor::rules::ai::troop_max_hp(&content, t);
            t.died_at = Some(0);
        }
        if let Some(t) = troops.get_mut(2) {
            t.died_at = Some(0);
        }
    }
    // The hero's sight opens the fog round him, so the army is explored (its tooltip needs it).
    game.look_around();
    if let Some(p) = super::world_view::army_pointer(game, i) {
        super::widgets::set_pointer(Some(p));
    }
}

/// Sets up the scene of `RAZDOR_SCENE`, if any; a scene that cannot be set up is reported.
pub fn stage(app: &mut App) {
    // `RAZDOR_SNAPSHOT_LANG=ru`: the player's language for the shots (the Russian catalog, no override).
    if std::env::var("RAZDOR_SNAPSHOT_LANG").is_ok_and(|l| l == "ru") {
        super::language::set(None);
    }
    super::widgets::set_pointer(pointer());
    super::pan::force_for_snapshot(pan_offset());
    // `RAZDOR_SNAPSHOT_FPS=1` / `RAZDOR_SNAPSHOT_DEBUG=1`: the FPS counter and the debug mode (its strip)
    // on, whatever the scene. They only turn them on: a settings file (`audio.json`) left in the save
    // folder by an earlier run still sets them, so a debug-off shot needs a clean save folder.
    if std::env::var("RAZDOR_SNAPSHOT_FPS").is_ok_and(|v| v == "1") {
        app.audio.settings.show_fps = true;
    }
    if std::env::var("RAZDOR_SNAPSHOT_DEBUG").is_ok_and(|v| v == "1") {
        app.audio.settings.debug_mode = true;
    }
    // `RAZDOR_MOUSE_RIGHT=1`: the right button held where `RAZDOR_MOUSE` stands (the map's
    // tooltips, as the original shows them while it is held).
    super::input::hold_right_for_snapshot(std::env::var("RAZDOR_MOUSE_RIGHT").is_ok_and(|v| v == "1"));
    let Ok(scene) = std::env::var("RAZDOR_SCENE") else { return };
    // Reproducible menu, save and stacked-trait screenshots without changing defaults.
    if let Ok(flags) = std::env::var("RAZDOR_SCENE_EXPERIMENTAL") {
        let has = |key| flags.split(',').any(|f| f.trim() == key);
        super::new_game::snapshot_experimental(razdor::rules::content::ExperimentalRules {
            simultaneous_bonuses: has("bonuses"), two_potions: has("potions"), six_cells: has("cells"), unlimited_items: has("items"),
            free_units: has("free"), auto_promotion: has("auto"), undying_units: has("undying"),
            fast_ai: has("fast"), bless_once: has("bless"), undead_poison_immune: has("poison"), unlimited_spells: has("spells"),
            merchant_item: has("merchant"), rear_service_flat: has("rear"), building_store: has("store"), death_curse_counter: has("counter"), no_corpse_garrison: has("corpse"), strict_initiative: has("initiative"), arrange_new_units: has("arrange"), keep_xp: has("keep_xp"),
            inherited: 0,
        });
    }
    if let Err(e) = try_stage(app, &scene) {
        razdor::diag!("RAZDOR_SCENE={scene}: {e}");
    }
    // RAZDOR_SCENE_PHOTO=1: photo mode is on from the scene's first map frame (ui::photo).
    super::photo::snapshot_request();
    hover_army_for_snapshot(app);
    // `RAZDOR_SCENE_ARCHIVES=a.7z,b.zip`: the not-found block with those game archives found;
    // `RAZDOR_SCENE_UNPACK=<pct>` with it: the unpacking at that percentage (`ui::mobile`).
    if let Ok(names) = std::env::var("RAZDOR_SCENE_ARCHIVES") {
        super::mobile::snapshot_archives(&names, std::env::var("RAZDOR_SCENE_UNPACK").ok().and_then(|p| p.parse().ok()));
    }
    // `RAZDOR_SCENE_DESCRIPTION=<text>`: the scenario window's description is that text (a fixture of a
    // long description: the install's own are all shorter than the box).
    if let Ok(text) = std::env::var("RAZDOR_SCENE_DESCRIPTION") {
        super::new_game::scene_description(text);
    }
    // `RAZDOR_SCENE_DESC_SCROLL=<units>`: the scenario window's description scrolled that far down.
    if let Some(units) = std::env::var("RAZDOR_SCENE_DESC_SCROLL").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
        super::new_game::scene_desc_scroll(units);
    }
    if std::env::var("RAZDOR_SCENE_RULES").is_ok_and(|v| v == "1") {
        super::new_game::open_experimental_menu();
        if let Some(px) = std::env::var("RAZDOR_SCENE_SCROLL").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
            super::new_game::scene_scroll(px);
        }
    }
    // `RAZDOR_SCENE_BATTLE_EXIT=1`: a battle scene with its leave-battle window open (Esc); `plain` the
    // fallback window without the install's picture (`saves::battle_exit_dialog`).
    if std::env::var("RAZDOR_SCENE_BATTLE_EXIT").is_ok_and(|v| v == "1" || v == "plain") {
        if let Screen::Battle(v) | Screen::CustomBattle(v) = &mut app.screen {
            v.open_exit_window();
        }
    }
    // `RAZDOR_SCENE_BATTLE_CODE=1`: the leave window's «Код боя» pressed (the message shows in the window).
    if std::env::var("RAZDOR_SCENE_BATTLE_CODE").is_ok_and(|v| v == "1") {
        if let Screen::Battle(v) = &mut app.screen {
            v.press_battle_code();
        }
    }
    // `RAZDOR_SCENE_BATTLE_RESTART=1`: the same window with its «Рестарт» question open.
    if std::env::var("RAZDOR_SCENE_BATTLE_RESTART").is_ok_and(|v| v == "1") {
        if let Screen::Battle(v) | Screen::CustomBattle(v) = &mut app.screen {
            v.open_restart_question();
        }
    }
    // `RAZDOR_SCENE_FILTER=меч`: the inventory filter (army screen, market) holds that.
    if let Ok(q) = std::env::var("RAZDOR_SCENE_FILTER") {
        super::items_view::set_pack_filter(&q);
        if let Screen::Building(v) = &mut app.screen {
            v.filter = q;
        }
    }
    // `RAZDOR_SCENE_PACK_VIEW=weapons,price-up`: the backpack's group and order (army screen)
    // and the market's group, as the player chose them (`rules::pack_order`).
    if let Some((group, sort)) = pack_view_from_env() {
        super::items_view::set_pack_view(group, sort);
        if let Screen::Building(v) = &mut app.screen {
            v.group = group;
        }
    }
    // `RAZDOR_SCENE_CONSOLE=help;gold 100`: the cheat console open, after those commands.
    if let Ok(lines) = std::env::var("RAZDOR_SCENE_CONSOLE") {
        app.console.open = true;
        for line in lines.split(';').map(str::trim).filter(|l| !l.is_empty()) {
            app.console.print(format!("> {line}"), super::console::Kind::Typed);
            if let Some(next) = app.run_cheat(line) {
                app.screen = next;
            }
        }
    }
    // `RAZDOR_SCENE_CONSOLE_LINE=go`: the console open with that line typed (its completion list shows).
    if let Ok(line) = std::env::var("RAZDOR_SCENE_CONSOLE_LINE") {
        app.console.open = true;
        app.console.preset_line(&line);
    }
}

/// `RAZDOR_SCENE_SAVE=<file.rzsave>`: the game of that save, loaded as the Load screen loads one
/// (`save::load` with the install, then the settings' follow). `Ok(None)` when it is not set; a
/// save that does not load (another install, another version, a damaged file) is an error, and
/// its message names the file.
/// Writes the map slot (`save::write_map_slot`) of a new game on scenario `index`, as the game
/// writes it at its autosaves, into the save folder: the hero window then offers «Продолжить».
fn seed_map_slot(app: &App, index: usize) -> Result<(), String> {
    use razdor::rules::save::{self, ScenarioRef};
    let content = app.dt_content.clone().ok_or("no install content")?;
    let content = std::sync::Arc::new(content.with_experimental(super::new_game::experimental_rules()));
    let e = &app.scenarios[index];
    let mut game = Game::from_scenario(content, &e.scenario, HeroClass::Knight);
    let (origin, bytes) = ScenarioRef::of_map(&e.path, &e.file).map_err(|err| err.to_string())?;
    game.set_map(origin, bytes);
    game.seed_events(0x5EED);
    let dir = save::games_dir().ok_or("no save folder")?;
    save::write_map_slot(&dir, &save::date_name(&game.clock), &game).map_err(|err| err.to_string())?;
    Ok(())
}

/// The install's scenario index of map `map` (the scene's map name).
fn index_of(app: &App, map: &str) -> Result<usize, String> {
    app.scenarios.iter().position(|e| e.file == map).ok_or_else(|| format!("no map {map} in the install"))
}

/// A sample record for the chronicle and summary scenes: four days of the map's own events (its
/// texts), a route walked from the hero's cell, a battle won and one lost, a capture, hirings,
/// a level-up, noon reports. The route's cells are explored, so the page's map shows them.
fn sample_record(game: &mut Game, title: &str) {
    use razdor::rules::chronicle::{Chronicle, FoeRef, MINUTES_PER_DAY};
    use razdor::rules::content::{ItemId, UnitId};
    let t0 = game.clock.total_minutes() as u64;
    let mut c = Chronicle::default();
    c.start(title, t0);
    let texts: Vec<u16> = (1..=400u16).filter(|&id| game.script().and_then(|s| s.event(id)).is_some_and(|e| !e.message.trim().is_empty())).take(6).collect();
    let captured = game.world.locations.iter().find(|l| !l.kind.is_bridge()).map(|l| l.id);
    let army = game.world.armies.first().map(|a| FoeRef::Army(a.id));
    let start = game.tile();
    for day in 0..4u64 {
        let day_t = t0 + day * MINUTES_PER_DAY;
        for k in 0..40u64 {
            let cell = (start.0 + (k % 16) as i32 - 6 + day as i32 * 2, start.1 + (k / 16) as i32 + day as i32);
            c.route_step(day_t + 60 + k * 9, cell);
            game.fog.mark(cell);
        }
        for (w, &id) in texts.iter().enumerate().filter(|(w, _)| w % 4 == day as usize) {
            c.note_text(day_t + 300 + w as u64, id);
        }
        if day == 1 {
            c.note_text(day_t + 320, texts.first().copied().unwrap_or(1));
            c.note_answer(day_t + 320, texts.first().copied().unwrap_or(1), true);
        }
        let at = day_t + 500;
        let cell = c.chapters[0].route.last().copied().unwrap_or(start);
        c.record(at, razdor::rules::chronicle::EntryKind::Battle { at: cell, foe: army, won: day != 2, own_losses: 2 + day as u32, foe_losses: 6 });
        if let Some(l) = captured.filter(|_| day == 1) {
            c.record(at + 5, razdor::rules::chronicle::EntryKind::Captured { location: l });
        }
        c.record(at + 20, razdor::rules::chronicle::EntryKind::Hired { unit: UnitId(4), count: 2 + day as u32 });
        c.record(at + 21, razdor::rules::chronicle::EntryKind::Hired { unit: UnitId(5), count: 1 });
        if day == 3 {
            c.record(at + 40, razdor::rules::chronicle::EntryKind::LevelUp { level: 2 });
            c.record(at + 41, razdor::rules::chronicle::EntryKind::ArtefactFound { item: ItemId(1) });
        }
        c.record(day_t + 720, razdor::rules::chronicle::EntryKind::Noon { gold: 800 + 150 * day as i32, income: 300, wages: 120 });
    }
    game.chronicle = c;
}

fn game_from_save(app: &mut App) -> Result<Option<Game>, String> {
    let Some(path) = std::env::var("RAZDOR_SCENE_SAVE").ok().filter(|p| !p.is_empty()) else { return Ok(None) };
    let install = app.assets.dt.as_ref().zip(app.dt_content.clone()).map(|(d, content)| razdor::rules::save::Install { dir: &d.install.dir, content, pack: None });
    let mut game = razdor::rules::save::load(std::path::Path::new(&path), app.demo.clone(), install.as_ref())
        .map_err(|e| format!("cannot load the save {path}: {e}"))?;
    super::main_menu::follow_settings(&app.audio.settings, &mut game);
    Ok(Some(game))
}

/// The window of a map that needs a mod (`import-notice:<state>`, `start-notice:<state>`): the
/// offer its `state` names (see the header); the map and the mod are made up, no hub is read.
fn map_lacking_scene(start: bool, state: &str) {
    use razdor::hub::save_mod::Offer;
    let download = || Offer::Download { id: "evolution".into(), size: 12_862_927 };
    let (offer, checked, busy) = match state {
        "checking" => (Offer::Unknown, false, false),
        "installed" => (Offer::Installed { id: "evolution".into() }, true, false),
        "download" => (download(), true, false),
        "busy" => (download(), true, true),
        "missing" => (Offer::NotInCatalog { id: "evolution".into() }, true, false),
        _ => (Offer::Unknown, true, false),
    };
    super::map_lacking::show_scene(start, offer, checked, busy);
}

fn try_stage(app: &mut App, scene: &str) -> Result<(), String> {
    let mut parts = scene.split(':');
    let kind = parts.next().unwrap_or_default();
    match kind {
        "title" => return Ok(()),
        // `holiday-welcome`: the main menu with the season's welcome window up (`ui::holiday_windows`).
        "holiday-welcome" => {
            super::holiday_windows::open_greeting();
            return Ok(());
        }
        // `holiday-map[:ask|busy|failed]`: the main menu with the New Year's map offer up (`ui::holiday_map`).
        "holiday-map" => {
            super::holiday_map::show_scene(parts.next().unwrap_or("ask"));
            return Ok(());
        }
        // `fonts`: sample lines in many scripts over the title screen (`draw_overlay`).
        "fonts" => {
            FONTS_SCENE.with(|f| f.set(true));
            return Ok(());
        }
        // `update`: the title screen with a made-up newer release on offer.
        "update" => {
            super::update_view::stage_offer();
            return Ok(());
        }
        "authors" => {
            // `authors:<seconds>`: that far into the credits' scroll (25 by default).
            let into = parts.next().and_then(|t| t.parse::<f64>().ok()).unwrap_or(25.0);
            app.screen = Screen::Authors(crate::ui::clock::now() - into);
            return Ok(());
        }
        "options" => {
            app.screen = Screen::Options;
            // `options:<group>`: that settings group's window over it (`map`, `battle`, `screen`,
            // `controls`, `other`).
            if let Some(group) = parts.next().and_then(super::main_menu::Group::from_name) {
                super::main_menu::open_group(group);
                // `RAZDOR_SCENE_HELP=<row>`: that row's «?» pop-up pinned (its name as `main_menu::Row` spells it).
                if let Ok(row) = std::env::var("RAZDOR_SCENE_HELP") {
                    super::main_menu::scene_help(row.trim());
                }
            }
            // `RAZDOR_SCENE_SCROLL` starts the settings pane that far down, the General tab too (this branch
            // returns early, so the generic handling below does not reach it).
            if let Some(px) = std::env::var("RAZDOR_SCENE_SCROLL").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
                super::main_menu::scene_scroll(px);
            }
            return Ok(());
        }
        "scenarios" => {
            // `scenarios:<map>`: that map's row picked.
            if let Some(name) = parts.next() {
                super::new_game::pick_map(name);
            }
            if mod_busy() {
                // A mod being built: a worker whose result never comes (its sender is kept alive).
                let (tx, job) = std::sync::mpsc::channel();
                std::mem::forget(tx);
                app.mod_switch = Some(super::ModSwitch { id: None, job });
            }
            app.screen = Screen::ScenarioSelect;
            return Ok(());
        }
        // `import-notice`: the scenario list with «Добавить карту…»'s notice over it (the maps
        // written, and a map that needs a mod and cannot be started), as an import leaves it.
        "import-notice" => {
            app.screen = Screen::ScenarioSelect;
            if let Some(state) = parts.next() {
                map_lacking_scene(false, state);
                return Ok(());
            }
            super::map_import::notice(
                razdor::i18n::tr("Add a map…"),
                vec![
                    razdor::trf!("Maps added: {n}", n = 2),
                    "Fresh.DTm, Other.DTm".to_string(),
                    razdor::trf!("«{file}» uses units or items that are not in your game ({ids}): it needs a mod. It cannot be started.", file = "Mod.DTm", ids = "units 104; items 35"),
                ],
            );
            return Ok(());
        }
        // `start-notice:download`: the start's window of a map whose mod is in the catalog (the
        // download offer; the other states of `import-notice` work here too).
        "start-notice" => {
            app.screen = Screen::ScenarioSelect;
            map_lacking_scene(true, parts.next().unwrap_or("download"));
            return Ok(());
        }
        "tutorial" => {
            app.screen = Screen::TutorialOffer;
            return Ok(());
        }
        "load" => {
            let mut view = LoadView::new(Back::Title);
            // `load:auto`: the autosaves' tab; `load:<tab>:<row>`: scrolled to that row.
            match parts.next() {
                Some("auto") => {
                    view.tab = razdor::rules::save::SaveKind::Auto;
                    view.refresh();
                }
                // `load:cloud`: the «Облако» tab, its list made up by `RAZDOR_SCENE_CLOUD` (`cloud_view::cloud_tab`).
                Some("cloud") => view.cloud = true,
                _ => {}
            }
            if let Some(n) = parts.next().and_then(|n| n.parse().ok()) {
                view.scroll = n;
            }
            app.screen = Screen::Load(view);
            return Ok(());
        }
        // `load-lacking`: the load window with the box a save made with another mod gets (the
        // error `App::load` shows for `SaveError::Lacking`, as the game words it).
        "load-lacking" => {
            let e = razdor::rules::save::SaveError::Lacking { name: "Осенний поход".into(), unknown: razdor::rules::map_refs::Unknown { units: vec![104, 105, 106], items: vec![35] }, played_mod: None };
            app.load_error = Some(e.to_string());
            // `load-lacking:<state>`: the mod row as the App shows it. `installed`: the mod is there;
            // `downloadable`: it is in the catalog (its button downloads it); `confirm`: the question
            // of that download is up; anything else (the default): no mod is known, the button is off.
            let state = parts.next().unwrap_or("");
            let offer = match state {
                "installed" | "installed-long" => razdor::hub::save_mod::Offer::Installed { id: "evolution".into() },
                "downloadable" | "confirm" => razdor::hub::save_mod::Offer::Download { id: "evolution".into(), size: 14_300_000 },
                _ => razdor::hub::save_mod::Offer::Unknown,
            };
            app.lacking_scene(super::lacking::Lacking::scene(std::path::PathBuf::from("Осенний поход.rzsave"), offer, if state == "installed-long" { "Эволюция: расширенное издание для долгих походов" } else { "Эволюция" }, state == "confirm"));
            app.screen = Screen::Load(LoadView::new(Back::Title));
            return Ok(());
        }
        "editor" => {
            app.open_editor();
            // `editor:<map>[:find text]`: that map of the install open, the find window
            // searching for the text.
            if let (Some(map), Some(ed)) = (parts.next(), app.editor.as_mut()) {
                let path = app.scenarios.iter().find(|e| e.file == map).map(|e| e.path.clone()).ok_or_else(|| format!("no map {map} in the install"))?;
                ed.open_for_snapshot(path, parts.next());
            }
            return Ok(());
        }
        // `hub[:<tab 0-3>[:<entry id>]]`: "Maps and mods" on that tab with that entry picked.
        "hub" => {
            let mut view = super::hub_view::HubView::new();
            let tab = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0);
            view.stage(tab, parts.next().filter(|p| !p.is_empty()));
            // `hub:<tab>:<id>:<search>`: the search field's text (a list, not the entry's card).
            if let Some(q) = parts.next() {
                view.search_for_snapshot(q);
            }
            app.screen = Screen::Hub(Box::new(view));
            return Ok(());
        }
        // `studio-start`: Razdor Studio's start page (no package open).
        #[cfg(all(feature = "studio", not(any(target_os = "android", target_os = "ios"))))]
        "studio-start" => {
            app.open_studio_start();
            return Ok(());
        }
        // `studio[:<folder>][:<map>][:<army id>][:<option>…]`: Razdor Studio on a package folder (the
        // hello-story sample by default), that map shown and that army selected. The options are
        // `StudioScreen::preselect`'s (`drawer`, `scale=`, `tool=`, `brush=`). An empty folder means the default.
        #[cfg(all(feature = "studio", not(any(target_os = "android", target_os = "ios"))))]
        "studio" => {
            let folder = parts.next().filter(|f| !f.is_empty()).map_or_else(|| std::path::PathBuf::from(super::studio::DEFAULT_PACKAGE), std::path::PathBuf::from);
            let rest: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
            let (map, rest) = match rest.split_first() {
                Some((m, after)) if !m.contains('=') => (Some(*m), after),
                _ => (None, &rest[..]),
            };
            let (army, opts) = match rest.split_first() {
                Some((a, after)) if !a.contains('=') => (Some(*a), after),
                _ => (None, rest),
            };
            app.open_studio(&folder)?;
            app.studio_preselect(map, army, opts)?;
            return Ok(());
        }
        // `pack:<folder>[:<map>]`: the package started as a game (`App::start_package`); its first dialogs are shown.
        "pack" => {
            let folder = parts.next().filter(|f| !f.is_empty()).ok_or("pack: name a package folder")?;
            let map = parts.next().filter(|m| !m.is_empty());
            app.start_package(std::path::Path::new(folder), map, razdor::rules::content::HeroClass::Knight, "", razdor::rules::content::ExperimentalRules::default())?;
            let Some(game) = app.game.as_mut() else { return Err("pack: no game".into()) };
            let events = match std::env::var("RAZDOR_SCENE_STEPS") {
                Ok(steps) => package_steps(game, &steps)?,
                Err(_) => game.drain_events(),
            };
            let mut message = None;
            super::world_view::handle_events(game, events, &mut message, &mut app.dialogs);
            return Ok(());
        }
        "custom" => {
            app.open_custom();
            return Ok(());
        }
        "custom-battle" => {
            app.open_custom();
            let Some(Screen::CustomBattle(mut view)) = app.custom_round() else { return Err("no custom battle".into()) };
            if parts.next() == Some("watch") {
                // `custom-battle:watch:<1|2|4>`: the watched pace (4× when not given).
                let speed = parts.next().and_then(|s| s.trim().parse::<u8>().ok()).unwrap_or(4);
                view.watch_for_snapshot(speed);
            }
            app.screen = Screen::CustomBattle(view);
            return Ok(());
        }
        // `bench:choice` (the default), `bench:running`, `bench:results`: the performance test's windows over the
        // settings' «Прочее» tab, with stand-in numbers. `bench:run:mine|all`: a real run from that tab (the lab's
        // run: pair it with `RAZDOR_BENCH_END=<png>`, and `RAZDOR_BENCH_SAVE=1` to save the file).
        "bench" => {
            app.screen = Screen::Options;
            super::main_menu::open_group(super::main_menu::Group::Other);
            match parts.next() {
                Some("run") => {
                    let choice = if parts.next() == Some("all") { super::bench::Choice::All } else { super::bench::Choice::Mine };
                    super::bench::start(app, choice)?;
                }
                Some(which) => super::bench::snapshot_stage(which),
                None => super::bench::snapshot_stage("choice"),
            }
            return Ok(());
        }
        "replay" => return stage_replay(app, parts.next()),
        "watch" => return stage_watch(app, parts.next()),
        _ => {}
    }
    let map = parts.next().ok_or("no map named")?;
    // `RAZDOR_SCENE_SAVE=<file.rzsave>`: the game is that save's, and the scene's map name is then
    // not used (only `classes` needs it: the map must still be in the install).
    let saved = if kind == "classes" { None } else { game_from_save(app)? };
    let index = app.scenarios.iter().position(|e| e.file == map);
    if kind == "classes" {
        let index = index.ok_or_else(|| format!("no map {map} in the install"))?;
        // `RAZDOR_SCENE_SLOT=1`: the map has its save slot (a new game of it written to the save
        // folder, `RAZDOR_SAVE_DIR`), so the hero window offers «Продолжить».
        if std::env::var("RAZDOR_SCENE_SLOT").is_ok_and(|v| v == "1") {
            seed_map_slot(app, index)?;
        }
        // `RAZDOR_SCENE_ASK=1`: the «Начать» question of a map with a slot is up.
        if std::env::var("RAZDOR_SCENE_ASK").is_ok_and(|v| v == "1") {
            super::new_game::snapshot_hero_ask();
        }
        app.screen = Screen::ClassSelect { scenario: Some(index) };
        return Ok(());
    }
    let mut game = match saved {
        Some(game) => game,
        None => {
            let index = index.ok_or_else(|| format!("no map {map} in the install"))?;
            let content = app.dt_content.clone().ok_or("no install content")?;
            let content = std::sync::Arc::new(content.with_experimental(super::new_game::experimental_rules()));
            let mut game = Game::from_scenario(content, &app.scenarios[index].scenario, HeroClass::Knight);
            // The event generator's fixed seed (its clock seed would differ on every run).
            game.seed_events(0x5EED);
            game
        }
    };
    // `RAZDOR_SCENE_MAX=1`: the battles of the scene are «Максимум»'s (`Game::max_ai`, as a new game takes it).
    if std::env::var("RAZDOR_SCENE_MAX").is_ok_and(|v| v == "1") {
        game.max_ai = true;
    }
    if let Some(index)=std::env::var("RAZDOR_SCENE_BENCHED").ok().and_then(|s| s.parse::<usize>().ok()).filter(|&i| i>0) {
        if let Some(unit)=game.squad.get_mut(index) { unit.battle_disabled=true; }
    }
    // `RAZDOR_SCENE_FORMATION=clicks|drag|both`: the army arrangement setting («Расстановка армии»,
    // `unit_drag::Controls`) as the player chose it; the scene ignores the saved settings, so this is
    // how a run tests the other choices. Unset, the default (both).
    if let Some(c) = std::env::var("RAZDOR_SCENE_FORMATION").ok().and_then(|v| match v.trim() {
        "clicks" => Some(super::unit_drag::Controls::Clicks),
        "drag" => Some(super::unit_drag::Controls::Drag),
        "both" => Some(super::unit_drag::Controls::Both),
        _ => None,
    }) {
        app.audio.settings.formation_controls = c;
    }
    // `RAZDOR_TOUCHPAD=1`: the touchpad mode on (a phone's, `ui::touchpad`), also off the phone: its
    // cursor is drawn at the middle of the screen until a `RAZDOR_MOUSE` says otherwise.
    if std::env::var("RAZDOR_TOUCHPAD").is_ok_and(|v| v == "1") {
        super::touchpad::allow_offscreen(true);
        app.audio.settings.touchpad = Some(true);
    }
    // `RAZDOR_SCENE_TRAIT_SCROLL=<px>`: the unit band's ability list starts that far down.
    if let Some(px) = std::env::var("RAZDOR_SCENE_TRAIT_SCROLL").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
        super::unit_sheet::scene_trait_scroll(px);
    }
    if std::env::var("RAZDOR_SCENE_BONUS_ITEMS").is_ok_and(|v| v == "1") {
        let c=game.content.clone();
        let mut seen=game.hero().stats(&c).bonuses;
        for item in &c.items {
            let Some(bonus)=item.bonus.as_ref().filter(|b| !seen.contains(b)) else { continue };
            if let Ok(slot)=razdor::rules::items::slot_for(&c,&game.squad[0],razdor::rules::content::ItemId(item.id)) {
                game.squad[0].items[slot]=Some(razdor::rules::content::ItemId(item.id));
                seen.push(bonus.clone());
            }
        }
    }
    // `RAZDOR_SCENE_QUIET=1`: the map's opening windows are not shown.
    if std::env::var_os("RAZDOR_SCENE_QUIET").is_some() {
        game.drain_events();
    }
    // `RAZDOR_SCENE_HURT=<percent>`: the hero's army keeps that share of its hits (wounds).
    if let Some(pct) = std::env::var("RAZDOR_SCENE_HURT").ok().and_then(|v| v.trim().parse::<i32>().ok()) {
        let content = game.content.clone();
        for (i, u) in game.squad.iter_mut().enumerate() {
            // A different share for each, to see the fill vary.
            u.hp = (u.max_hp(&content) * (pct - 15 * i as i32).clamp(0, 100) / 100).max(1);
        }
    }
    // `RAZDOR_SCENE_TARGET=<spell id>`: the map is in the targeting of that enemy spell, as after
    // a click in the book (`world_view::begin_targeting`), to see the aim's ring and hint.
    if let Some(id) = std::env::var("RAZDOR_SCENE_TARGET").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        super::world_view::begin_targeting(id);
    }
    // `RAZDOR_SCENE_SPELLS=<id>,<id>…`: those spells running on every unit of the hero's army
    // and of the map's armies (the n-th for 10 h + n days), to see the cards' spell badges.
    if let Ok(v) = std::env::var("RAZDOR_SCENE_SPELLS") {
        let ids: Vec<u32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        let now = game.clock.total_minutes() as u64;
        let slots: Vec<_> = ids.iter().enumerate().map(|(n, &spell)| razdor::rules::units::SpellSlot { spell, until: now + 600 + n as u64 * 1440 }).collect();
        let fill = |spells: &mut [Option<razdor::rules::units::SpellSlot>]| {
            for (slot, s) in spells.iter_mut().zip(&slots) {
                *slot = Some(*s);
            }
        };
        for u in &mut game.squad {
            fill(&mut u.spells);
            u.drain = 20;
        }
        // `RAZDOR_SCENE_SPELLS_ENDLESS=1`: the map armies' spells are their own endless ones
        // (until `MAP_ARMY_SPELL_END`), as the map's own spells are.
        let endless = std::env::var("RAZDOR_SCENE_SPELLS_ENDLESS").is_ok_and(|v| v == "1");
        for t in game.world.armies.iter_mut().flat_map(|a| a.troops.iter_mut()) {
            fill(&mut t.spells);
            if endless {
                for s in t.spells.iter_mut().flatten() {
                    s.until = razdor::rules::world::MAP_ARMY_SPELL_END;
                }
            }
        }
    }
    // `RAZDOR_SCENE_POTION=1`: every unit of the hero's army has drunk the install's first
    // potion (the cards' potion sign; its effect is not applied).
    if std::env::var("RAZDOR_SCENE_POTION").is_ok_and(|v| !v.is_empty()) {
        let potion = game.content.items.iter().find(|d| d.kind == razdor::dt::data::ArtefactType::Potion).map(|d| razdor::rules::content::ItemId(d.id));
        for u in game.squad.iter_mut() {
            u.potions.extend(potion);
        }
    }
    // `RAZDOR_SCENE_ITEMS=<id>,<id>…`: those items in the hero's pack (the army window's
    // pack, its item hover and pick).
    if let Ok(v) = std::env::var("RAZDOR_SCENE_ITEMS") {
        for item in v.split(',').filter_map(|p| p.trim().parse::<u32>().ok()).map(razdor::rules::content::ItemId) {
            game.pack.add(item);
        }
    }
    // `RAZDOR_SCENE_PACK_AT=<cell>:<id>,…`: those items in those pack cells (holes between
    // them); `RAZDOR_SCENE_HELD=<id>`: that item on the pointer.
    if let Ok(v) = std::env::var("RAZDOR_SCENE_PACK_AT") {
        for (cell, id) in v.split(',').filter_map(|p| p.split_once(':')) {
            if let (Ok(cell), Ok(id)) = (cell.trim().parse::<usize>(), id.trim().parse::<u32>()) {
                game.pack.set(cell.min(razdor::rules::game::PACK_SIZE - 1), Some(razdor::rules::content::ItemId(id)));
            }
        }
    }
    if let Some(id) = std::env::var("RAZDOR_SCENE_HELD").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        game.held_item = Some(razdor::rules::content::ItemId(id));
    }
    // `RAZDOR_SCENE_DEBUG=1`: the map's debug overlay (F3) on.
    if std::env::var("RAZDOR_SCENE_DEBUG").is_ok_and(|v| !v.is_empty()) {
        app.map_view.debug = true;
    }
    let arg = parts.next();
    let n = || arg.and_then(|a| a.parse::<usize>().ok()).ok_or("no index given");
    app.screen = match kind {
        "minimap" => {
            // The whole map explored, to see the minimap's colours and symbols.
            for y in 0..game.world.map.h {
                for x in 0..game.world.map.w {
                    game.fog.mark((x, y));
                }
            }
            app.map_view.minimap = true;
            Screen::WorldMap
        }
        "clash" => {
            // The whole map explored and the first two armies fight (the AI's battle): the map
            // shows the crossed-swords mark and the notice of Battles on the map.
            for y in 0..game.world.map.h {
                for x in 0..game.world.map.w {
                    game.fog.mark((x, y));
                }
            }
            if game.world.armies.len() >= 2 {
                game.ai_battle(0, razdor::rules::ai::Defender::Army(1));
            }
            Screen::WorldMap
        }
        "map" => {
            if let Some((x, y)) = arg.and_then(|a| a.split_once(',')) {
                let t = (x.parse().map_err(|_| "bad x")?, y.parse().map_err(|_| "bad y")?);
                game.pos = game.world.map.center(t);
            }
            // `RAZDOR_TRAILER_TARGET=x,y` (dev-only, the trailer's stills): the camera looks at that
            // cell rather than at the hero, so the hero stands in the lower part of the frame.
            if let Some((x, y)) = std::env::var("RAZDOR_TRAILER_TARGET").ok().as_deref().and_then(|v| v.split_once(',')) {
                let t: (i32, i32) = (x.trim().parse().map_err(|_| "bad target x")?, y.trim().parse().map_err(|_| "bad target y")?);
                app.map_view.aim_at(game.world.map.center(t));
            }
            // `RAZDOR_SCENE_EXPLORED=1`: the whole map explored, so the fog shows no more than the
            // ground (the map's edges, for the «Продолжать карту за краем» renders).
            if std::env::var("RAZDOR_SCENE_EXPLORED").is_ok_and(|v| v.trim() == "1") {
                for y in 0..game.world.map.h {
                    for x in 0..game.world.map.w {
                        game.fog.mark((x, y));
                    }
                }
            }
            Screen::WorldMap
        }
        // `gif[:full]`: the beta's function 26 (0x48a97b4) — a GIF built in code over the map,
        // at its own size, or (`full`) scaled to the whole screen.
        "gif" => {
            super::gif_player::scene(arg.map(|a| a == "full").unwrap_or(false));
            Screen::WorldMap
        }
        "walk" => {
            let (x, y) = arg.and_then(|a| a.split_once(',')).ok_or("no offset dx,dy")?;
            let (dx, dy): (i32, i32) = (x.parse().map_err(|_| "bad dx")?, y.parse().map_err(|_| "bad dy")?);
            let t = (game.tile().0 + dx, game.tile().1 + dy);
            game.look_around();
            if !game.set_destination(t) {
                return Err("no way there".into());
            }
            Screen::WorldMap
        }
        "building" => {
            let l = n()?;
            let loc = game.world.locations.get(l).ok_or("no such building")?;
            let mut tab = first_tab(loc, &game.content).ok_or("the building has no window")?;
            // `building:<map>:<n>:barracks`: that tab.
            let mut store = false;
            match parts.next() {
                Some("barracks") => tab = razdor::rules::town::Tab::Barracks,
                Some("garrison") => tab = razdor::rules::town::Tab::Garrison,
                Some("market") | Some("market-pack") => tab = razdor::rules::town::Tab::Market,
                Some("sanctuary") => tab = razdor::rules::town::Tab::Sanctuary,
                Some("store") => store = true,
                _ => {}
            }
            // `…:store`: his building with four items of loot in its store (a scene's fixture),
            // the store tab open.
            if store {
                let loot: Vec<_> = game.content.item_ids().take(4).collect();
                let b = &mut game.world.locations[l];
                b.owner = razdor::rules::world::Owner::Player;
                b.treasure = loot;
                tab = razdor::rules::town::Tab::Store;
            }
            let loc = &game.world.locations[l];
            // `…:market-pack`: the market showing the pack ("Инвентарь").
            let pack = scene.ends_with(":market-pack");
            game.pos = game.world.map.center(loc.anchor);
            game.location = Some(l);
            // The map's opening windows are not shown over the building. Their places are
            // cleared too: a place still due (the start's flight to the capital) makes the
            // building window step aside for the map (`world_view::building_flight`), which
            // left the scene a black map with no window.
            game.drain_events();
            game.shown.clear();
            let mut view = BuildingView::new(tab);
            view.selling |= pack;
            // `…:sanctuary:<row>` (or any tab): that row of its list picked; the main hall's
            // list is its quests and rumours.
            let row = parts.next().and_then(|p| p.parse().ok());
            if tab == razdor::rules::town::Tab::MainHall {
                view.hall_pick = row;
                // `RAZDOR_SCENE_TAKE=1`: that row taken («Взять задание»), its windows shown.
                if std::env::var_os("RAZDOR_SCENE_TAKE").is_some() {
                    if let Some(id) = row.and_then(|r| game.hall_here().get(r).copied()) {
                        let events = game.take_hall_entry(id).map_err(|e| format!("{e:?}"))?;
                        let mut message = None;
                        super::world_view::handle_events(&mut game, events, &mut message, &mut app.dialogs);
                        view.hall_pick = None;
                    }
                }
            } else {
                view.pick = row;
            }
            // `RAZDOR_SCENE_SELECT=<n>`: squad member n selected in the building window (its card
            // shows where the tab keeps it: the picture pane of the barracks and garrison, a phone
            // held upright).
            if let Some(i) = std::env::var("RAZDOR_SCENE_SELECT").ok().and_then(|v| v.trim().parse::<usize>().ok()) {
                if i < game.squad.len() {
                    view.garrison_sel = Some((false, i));
                }
            }
            Screen::Building(view)
        }
        "army" => {
            // `army:<map>:<n>[:<unit id>[:<level>]]`: squad member n pressed (its promotion
            // tree up), first made a unit of that `GlobalIndex` at that level (default 2).
            let mut selected = super::items_view::ArmySel::default();
            if let Some(i) = arg.and_then(|a| a.parse::<usize>().ok()) {
                if i >= game.squad.len() {
                    return Err("no such squad member".into());
                }
                if let Some(id) = parts.next().and_then(|v| v.parse::<u32>().ok()) {
                    let def = razdor::rules::content::UnitId(id);
                    game.content.try_unit(def).ok_or("no such unit")?;
                    let slot = game.squad[i].slot;
                    let mut u = razdor::rules::units::Unit::new(&game.content, def, slot);
                    u.level = parts.next().and_then(|v| v.parse().ok()).unwrap_or(2);
                    // The hero keeps his kind (`WageKind::Leader`): that is what makes him the hero.
                    if i == 0 {
                        u.wage_kind = razdor::rules::content::WageKind::Leader;
                    }
                    game.squad[i] = u;
                }
                // `RAZDOR_SCENE_SIGN_OFF=1`: the promotion sign of that member switched off (its
                // tree's «Не напоминать» lit).
                if std::env::var_os("RAZDOR_SCENE_SIGN_OFF").is_some() {
                    game.squad[i].set_sign_off(true);
                }
                // `RAZDOR_SCENE_DEAD=1`: that member is a corpse (hp 0 and its death, as the rules
                // leave it): its big portrait and its Bury row show the army window's death veil.
                if std::env::var("RAZDOR_SCENE_DEAD").is_ok_and(|v| v == "1") {
                    game.squad[i].hp = 0;
                    game.squad[i].died_at = Some(0);
                }
                // `RAZDOR_SCENE_WEAR=<id>,<id>…`: those items worn by the squad member n.
                if let Ok(v) = std::env::var("RAZDOR_SCENE_WEAR") {
                    let c = game.content.clone();
                    for id in v.split(',').filter_map(|p| p.trim().parse::<u32>().ok()).map(razdor::rules::content::ItemId) {
                        if let Ok(slot) = razdor::rules::items::slot_for(&c, &game.squad[i], id) {
                            game.squad[i].items[slot] = Some(id);
                        }
                    }
                }
                selected = super::items_view::ArmySel { selected: Some(i), shown: Some(i) };
                // `RAZDOR_SCENE_EVO=line|web`: the «Дерево развития» window of that member open (on its
                // line, or at the whole tree).
                if let Ok(v) = std::env::var("RAZDOR_SCENE_EVO") {
                    super::evo_tree::open(&game.content, i, game.squad[i].def, v.trim() == "web");
                }
            }
            Screen::Squad { selected, scroll: 0, back: None }
        }
        // `hero:<map>[:<tab>]`: the diary on tab 0..4 (quests, completed, rumours, messages, chronicle).
        // `chronicle:<map>`: the diary on the chronicle, over a sample record (`sample_record`).
        // `summary:<map>[:defeat]`: the «Итоги» page after a victory (or a defeat), over the same record.
        "chronicle" => {
            sample_record(&mut game, &app.scenarios[index_of(app, map)?].scenario.title);
            Screen::Hero(super::items_view::switched(&Default::default(), DiaryTab::Chronicle))
        }
        "summary" => {
            sample_record(&mut game, &app.scenarios[index_of(app, map)?].scenario.title);
            let defeat = arg == Some("defeat");
            let after = if defeat { super::summary::After::Defeat } else { super::summary::After::Victory };
            super::summary::open(&game, after, defeat).ok_or("no chronicle")?
        }
        "journal" | "hero" => {
            // `RAZDOR_SCENE_QUEST=1`: one completed quest, with a long text, for the diary's box
            // (the «Выполнено» tab, `journal:<map>:1`; the quests under way come from the script).
            if std::env::var_os("RAZDOR_SCENE_QUEST").is_some() {
                game.journal.record(
                    razdor::rules::journal::EntryKind::Completed,
                    1,
                    0,
                    "Защитить деревню Солёную от разбойников",
                    "Староста Тилион просит защитить деревню от разбойничьего отряда, который каждую ночь нападает на рыбаков. Разбойники укрылись в старом форте на севере; до их прихода осталось немного времени.",
                );
            }
            let tab = arg.and_then(|t| t.parse::<usize>().ok()).and_then(|i| DiaryTab::ALL.get(i).copied()).unwrap_or(DiaryTab::Journal(razdor::rules::journal::Tab::Active));
            // `RAZDOR_SCENE_READER=1`: a phone's diary reader open on the picked entry (`RAZDOR_DP`).
            let reader = std::env::var_os("RAZDOR_SCENE_READER").is_some();
            // `RAZDOR_SCENE_LIST_READER=1`: a phone's whole-list reader open («Весь список»).
            let list_reader = std::env::var_os("RAZDOR_SCENE_LIST_READER").is_some();
            Screen::Hero(super::items_view::HeroView { tab, reader, list_reader, ..Default::default() })
        }
        "spells" | "spells-pages" => {
            // A book full of the install's spells, to see their pictures. `spells-pages`: 20 of
            // them, with the second page open (Razdor's paged book, the owner's 2026-10-22).
            let (count, page) = if kind == "spells-pages" { (20, 1) } else { (15, 0) };
            game.spells = game.content.spells.iter().filter_map(|s| u16::try_from(s.id).ok()).take(count).collect();
            // `RAZDOR_SCENE_MANA=<n>` sets the hero's mana (default 500: every card affordable).
            game.mana = std::env::var("RAZDOR_SCENE_MANA").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(500);
            Screen::Spellbook { selected: 0, page, filter: Default::default() }
        }
        // `menu:<map>[:restart]`: the exit window over the map, with its «Рестарт» question open.
        "menu" => Screen::Menu(arg == Some("restart")),
        "save" => {
            // `save:<map>`: the save window over the map (the bar's save button).
            Screen::Save(super::saves::SaveView::new(&game, Back::Map))
        }
        "victory" => {
            // `victory:<map>[:<gold>[:loot]]`: the report after a won battle over the map
            // (Dialog::victory), the map's first army beaten, `gold` won (default 160). `:loot`
            // adds mana 50 (the surrendered troops) and four items of loot (as `:store` does).
            let gold = arg.and_then(|a| a.parse::<i32>().ok()).unwrap_or(160);
            let loot: Vec<razdor::rules::content::ItemId> = if parts.next() == Some("loot") { game.content.item_ids().take(4).collect() } else { Vec::new() };
            let mana = if loot.is_empty() { 0 } else { 50 };
            let name = game.world.armies.first().map(|a| a.name.clone()).unwrap_or_default();
            let result = razdor::rules::game::BattleResult::Victory {
                reward: gold,
                mana,
                lost: 0,
                loot,
                left_behind: 0,
                level_ups: Vec::new(),
                captured: None,
                over: razdor::rules::game::Beat::Army(name),
            };
            app.dialogs.extend(super::dialog::Dialog::victory(&result));
            Screen::WorldMap
        }
        "report" => {
            // `report:<map>[:<gold>]`: the noon report over the map (Dialog::day_report), the
            // gold `gold` (default 19260), mana 2000, income 500 and wages 595.
            let gold = arg.and_then(|a| a.parse::<i32>().ok()).unwrap_or(19260);
            let report = razdor::rules::game::DayReport { day: 0, income: 500, wages: 595, mana_wages: 0, unpaid: 0, deserted: Vec::new(), gold, mana_total: 2000 };
            app.dialogs.push_back(super::dialog::Dialog::day_report(&game, &report));
            Screen::WorldMap
        }
        "defeat" => {
            // `defeat:<map>`: the report after a lost battle over the map (Dialog::defeat).
            // A save exists (the usual case, and the snapshot must not depend on the folder).
            app.dialogs.push_back(super::dialog::Dialog::defeat(true));
            Screen::WorldMap
        }
        "message" => {
            // `message:<map>`: a plain message window with the text of `RAZDOR_SCENE_TEXT` (a
            // short or a long one), title `RAZDOR_SCENE_TITLE`, over the map.
            let mut d = super::dialog::Dialog::new(std::env::var("RAZDOR_SCENE_TITLE").unwrap_or_else(|_| "Сообщение".into()));
            d.text = vec![std::env::var("RAZDOR_SCENE_TEXT").unwrap_or_default()];
            // `RAZDOR_SCENE_UNIT=<id>`: the unit's portrait at the side, as an event's picture.
            if let Some(u) = std::env::var("RAZDOR_SCENE_UNIT").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
                d.picture = Some(super::dialog::Picture::Unit(razdor::rules::content::UnitId(u)));
            }
            // The event window's reward rows, as an event's outcome gives them: `RAZDOR_SCENE_MANA=<n>`
            // (a «Мана + n» row), `RAZDOR_SCENE_GOLD=<n>`, and the id lists `RAZDOR_SCENE_ITEMS`,
            // `RAZDOR_SCENE_JOINED`, `RAZDOR_SCENE_LEFT` (units), `RAZDOR_SCENE_LOST` (items),
            // `RAZDOR_SCENE_SPELLS`, comma-separated.
            let ids = |var: &str| -> Vec<u32> { std::env::var(var).map(|v| v.split(',').filter_map(|p| p.trim().parse::<u32>().ok()).collect()).unwrap_or_default() };
            let signed = |v: i32| if v < 0 { format!("- {}", -v) } else { format!("+ {v}") };
            if let Some(n) = std::env::var("RAZDOR_SCENE_GOLD").ok().and_then(|v| v.trim().parse::<i32>().ok()) {
                d.resources.push((super::dialog::Resource::Gold, format!("Деньги {}", signed(n))));
            }
            if let Some(n) = std::env::var("RAZDOR_SCENE_MANA").ok().and_then(|v| v.trim().parse::<i32>().ok()) {
                d.resources.push((super::dialog::Resource::Mana, format!("Мана {}", signed(n))));
            }
            d.items = ids("RAZDOR_SCENE_ITEMS").into_iter().map(razdor::rules::content::ItemId).collect();
            d.lost = ids("RAZDOR_SCENE_LOST").into_iter().map(razdor::rules::content::ItemId).collect();
            d.joined = ids("RAZDOR_SCENE_JOINED").into_iter().map(razdor::rules::content::UnitId).collect();
            d.left = ids("RAZDOR_SCENE_LEFT").into_iter().map(razdor::rules::content::UnitId).collect();
            d.spells = ids("RAZDOR_SCENE_SPELLS");
            // `RAZDOR_SCENE_PREVIEW=1`: the card of the first item is up at RAZDOR_MOUSE, as after a
            // press on its icon (the press's edge is never seen in a snapshot; with
            // RAZDOR_MOUSE_RIGHT=1 the button stays held, so the card stays).
            if let (Some((x, y)), Some(first)) = (pointer(), d.items.first()) {
                if std::env::var("RAZDOR_SCENE_PREVIEW").is_ok_and(|v| v == "1") {
                    d.preview.set(Some((false, first.0, macroquad::math::Vec2::new(x, y))));
                }
            }
            app.dialogs.push_back(d);
            Screen::WorldMap
        }
        "event" => {
            // `event:<map>:<n>`: the map's event n as its window opens (story::event_dialog),
            // with the lost row of the items in `RAZDOR_SCENE_LOST=<id>,…` (what the engine
            // reports as taken, `EventOutcome::ItemsLost`).
            let id = n()? as u16;
            let mut d = super::story::event_dialog(&game, id, false);
            if let Ok(v) = std::env::var("RAZDOR_SCENE_LOST") {
                d.lost = v.split(',').filter_map(|p| p.trim().parse::<u32>().ok()).map(razdor::rules::content::ItemId).collect();
            }
            // `RAZDOR_SCENE_JOINED=<unit id>,…` / `RAZDOR_SCENE_LEFT=…`: the units rows (what the
            // engine reports as joined or departed, `EventOutcome`).
            if let Ok(v) = std::env::var("RAZDOR_SCENE_JOINED") {
                d.joined = v.split(',').filter_map(|p| p.trim().parse::<u32>().ok()).map(razdor::rules::content::UnitId).collect();
            }
            if let Ok(v) = std::env::var("RAZDOR_SCENE_LEFT") {
                d.left = v.split(',').filter_map(|p| p.trim().parse::<u32>().ok()).map(razdor::rules::content::UnitId).collect();
            }
            // `RAZDOR_SCENE_EVENT_SCROLL=<rows>`: the event text starts scrolled that many rows down
            // (a floating picture moves with it on a phone upright).
            if let Some(rows) = std::env::var("RAZDOR_SCENE_EVENT_SCROLL").ok().and_then(|v| v.trim().parse::<usize>().ok()) {
                d.scroll.set(rows);
            }
            // `RAZDOR_SCENE_EVENT_TEXT=<markup>`: the event's text is that (a longer one, to scroll it).
            if let (Some(text), Some(_)) = (std::env::var("RAZDOR_SCENE_EVENT_TEXT").ok(), d.marked.as_ref()) {
                d.marked = Some(text);
            }
            app.dialogs.push_back(d);
            // `RAZDOR_SCENE_MEET=<army id>`: the event as met on that army, through the outcome the
            // engine sends (its window names the army's leader under the picture).
            if let Some(army) = std::env::var("RAZDOR_SCENE_MEET").ok().and_then(|v| v.trim().parse::<u16>().ok()) {
                // `RAZDOR_SCENE_LEADER=<name>`: that army's leader is named so (a long name, to see the
                // caption fit its picture's column).
                if let Ok(name) = std::env::var("RAZDOR_SCENE_LEADER") {
                    if let Some(a) = game.world.armies.iter_mut().find(|a| a.id == army) {
                        a.leader_name = name;
                    }
                }
                super::story::show(&game, &razdor::rules::events::EventOutcome::MeetingArmy { event: id, army }, &mut app.dialogs);
            }
            Screen::WorldMap
        }
        "learnt" => {
            // `learnt:<map>[:<id>,…]`: the event window «Выучены новые заклинания» with those
            // spells (default: the first two of the install), the hero with no mana, over the map.
            // The spell icons' preview is the card at the pointer (RAZDOR_MOUSE).
            let ids: Vec<u32> = match arg {
                Some(a) => a.split(',').filter_map(|v| v.trim().parse().ok()).collect(),
                None => game.content.spells.iter().take(2).map(|s| s.id).collect(),
            };
            game.mana = 0;
            let mut d = super::dialog::Dialog::new("Hermit's gift");
            // `RAZDOR_SCENE_PREVIEW=1`: the card of the first spell is up at RAZDOR_MOUSE, as after
            // a press on its icon (the press's edge is never seen in a snapshot).
            if let (Some((x, y)), Some(&first)) = (pointer(), ids.first()) {
                if std::env::var("RAZDOR_SCENE_PREVIEW").is_ok_and(|v| v == "1") {
                    d.preview.set(Some((true, first, macroquad::math::Vec2::new(x, y))));
                }
            }
            // `RAZDOR_SCENE_PREVIEW=item:<id>`: the item's pop-up at the pointer instead (the item
            // tooltip's text, to compare the spell card's text with it).
            if let (Some((x, y)), Ok(v)) = (pointer(), std::env::var("RAZDOR_SCENE_PREVIEW")) {
                if let Some(id) = v.strip_prefix("item:").and_then(|n| n.parse::<u32>().ok()) {
                    d.preview.set(Some((false, id, macroquad::math::Vec2::new(x, y))));
                }
            }
            d.spells = ids;
            app.dialogs.push_back(d);
            Screen::WorldMap
        }
        "settings" => {
            // `settings:<map>[:<group>]`: the settings over the map (the bar's gears), with that
            // settings group's window over them.
            if let Some(group) = arg.and_then(super::main_menu::Group::from_name) {
                super::main_menu::open_group(group);
            } else if arg == Some("keys") {
                super::main_menu::open_keys();
            }
            Screen::Settings
        }
        "battle" => {
            let i = n()?;
            if i >= game.world.armies.len() {
                return Err("no such army".into());
            }
            game.foe = Some(Foe::Army(i));
            // `RAZDOR_SCENE_BATTLE_END=1`: the hero's auto-battle played to its end, so the battle's
            // experience cards show (the hero at least level 3, the level that can take a promotion).
            let end = std::env::var_os("RAZDOR_SCENE_BATTLE_END").is_some();
            if end {
                game.squad[0].level = game.squad[0].level.max(3);
            }
            // `RAZDOR_SCENE_HERO=<unit id>`: the hero made that class (at his level), still the hero.
            if let Some(id) = std::env::var("RAZDOR_SCENE_HERO").ok().and_then(|v| v.parse::<u32>().ok()) {
                let def = razdor::rules::content::UnitId(id);
                game.content.try_unit(def).ok_or("no such unit")?;
                let mut hero = razdor::rules::units::Unit::new(&game.content, def, game.squad[0].slot);
                hero.level = game.squad[0].level.max(if end { 3 } else { 1 });
                hero.wage_kind = razdor::rules::content::WageKind::Leader;
                game.squad[0] = hero;
            }
            let retreat = game.can_retreat();
            let mut battle = game.start_battle();
            if end {
                battle.hero_auto_play_to_end();
            }
            Screen::Battle(Box::new(BattleView::new(battle).with_retreat(retreat)))
        }
        _ => return Err(format!("unknown scene {kind}")),
    };
    game.look_around();
    // `RAZDOR_SCENE_SCROLL=<px>`: the phone's options list and the F1 list start that far down (a
    // large value shows their ends; each clamps it when drawn).
    if let Some(px) = std::env::var("RAZDOR_SCENE_SCROLL").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
        super::main_menu::scene_scroll(px);
        super::hotkeys::scene_scroll(px);
        super::new_game::scene_scroll(px);
    }
    // `RAZDOR_SCENE_SHOW=x,y,r`: an event shows that place (as a lantern does), to see the
    // camera fly there and the area fade in (or, explored already, Razdor's red ring).
    if let Some((x, y, r)) = std::env::var("RAZDOR_SCENE_SHOW").ok().and_then(|v| {
        let n: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        (n.len() == 3).then(|| (n[0], n[1], n[2]))
    }) {
        game.reveal_area((x, y), r);
    }
    app.assets.set_content(game.content.clone());
    app.game = Some(game);
    Ok(())
}

/// Plays a package's story on for a snapshot (`RAZDOR_SCENE_STEPS`, see the top). Returns the events
/// whose windows the scene shows: a `show` step's dialog, or none.
fn package_steps(game: &mut razdor::rules::game::Game, steps: &str) -> Result<Vec<razdor::rules::game::Event>, String> {
    use razdor::rules::game::Event;
    // Answers what waits, then lets time run until the hero stands still.
    fn settle(game: &mut razdor::rules::game::Game, mut queue: Vec<Event>) {
        for _ in 0..20_000 {
            queue.extend(game.drain_events());
            if !queue.is_empty() {
                if let Event::Package(d) = queue.remove(0) {
                    queue.extend(game.answer_story_dialog(&d.id, d.choices.first().map(String::as_str)));
                }
            } else if game.foe.is_some() {
                let _ = game.start_battle();
                let Some(n) = game.story_stop_round() else { return };
                queue.extend(game.story_battle_round(n).0);
            } else {
                if let Some(h) = game.take_story_wait() {
                    game.begin_wait(h);
                }
                if !game.moving() && !game.waiting() {
                    return;
                }
                queue.extend(game.tick(razdor::rules::game::STEP_SECONDS));
            }
        }
    }
    settle(game, Vec::new());
    for step in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(id) = step.strip_prefix("show ") {
            let story = game.story.clone().ok_or("RAZDOR_SCENE_STEPS: no story")?;
            let d = story.dialogs.iter().find(|d| d.id == id).ok_or_else(|| format!("RAZDOR_SCENE_STEPS: no dialog `{id}`"))?;
            let choices = d.choices.iter().map(|c| c.id.clone()).collect();
            return Ok(vec![Event::Package(razdor::rules::triggers::PendingDialog { id: d.id.clone(), choices })]);
        } else if let Some(h) = step.strip_prefix("hours ") {
            game.begin_wait(h.parse().map_err(|_| format!("RAZDOR_SCENE_STEPS: bad hours `{h}`"))?);
            settle(game, Vec::new());
        } else {
            let cell = step.split_once(',').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
            let to = cell.ok_or_else(|| format!("RAZDOR_SCENE_STEPS: bad step `{step}`"))?;
            // A meeting on the way stops the walk: it is asked for again.
            for _ in 0..60 {
                if game.tile() == to || !game.set_destination(to) {
                    break;
                }
                settle(game, Vec::new());
            }
        }
    }
    Ok(Vec::new())
}
