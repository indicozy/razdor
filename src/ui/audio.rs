//! Sound effects and music from the player's install (`_Sounds.ini`, `Sounds/`), played with
//! macroquad's audio.
//!
//! - Screens ask for effects with [`cue`]: a small per-frame queue that [`Audio::frame`]
//!   drains, so screens need no audio handle and the rules know nothing of sound.
//! - Music follows the [`Mood`] the app derives from the current screen ([`super::jukebox`]).
//!   Effects are loaded when the install is known ([`Audio::new`], [`Audio::set_install`], so a
//!   game downloaded while the program runs plays at once); a music track is decoded when it
//!   starts and dropped once it has faded out under the next one (a few MB each). Changes
//!   crossfade, as the original's do ([`jukebox::Fade`]).
//! - Silent without an install, with `RAZDOR_NO_AUDIO=1`, when built without the `audio`
//!   feature, or when no sound device opens. `RAZDOR_AUDIO_LOG=1` prints every sound played.
//! - Volumes and mutes ([`Settings`]) are kept in `audio.json` in the save folder.
//! - On Windows the output follows the system's default output device: when it changes, the
//!   sounds move to the new one ([`output`], [`follow`]), at once and without a restart.

mod follow;
mod output;

use razdor::local;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

use output::{load_decoded, play_sound, set_sound_volume, stop_sound, PlaySoundParams, Sound};
use serde::{Deserialize, Serialize};

use razdor::dt::data::ArtefactType;
use razdor::dt::install::DtInstall;
use razdor::dt::DtError;
use razdor::dt::sound::{self, parse_ogg_within, Pcm, SoundTable};

pub use super::jukebox::Mood;
use super::jukebox::{self, Change, Fade, Jukebox};

/// A sound effect asked for by a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// Any button (`InterfaceButtonDown`).
    Button,
    /// A bottom panel icon is pressed (`InterfacePanelDown`; only there in the original,
    /// interface.md §14), or a Razdor window opens without one.
    Panel,
    /// A main menu item or a hero class is pressed (`MainMenuPress`).
    MenuPress,
    /// The pointer comes onto a main menu item (`MainMenuSelect-1`: the original reads only
    /// that key, for all five, interface.md §4).
    MenuSelect,
    /// A world spell is cast, or a building window's tab highlighted (`InterfaceCastSpell`),
    /// then a spell's effect on the own army
    /// (`Spell-Good`) or on an enemy army (`Spell-Evil`).
    CastSpell,
    SpellGood,
    SpellEvil,
    /// A battle begins (`Global-Battle`, the horn).
    BattleHorn,
    /// An event window, the village or the shipyard window opens (`Global-Event-1..3`): the
    /// chord the game's generator drew (`Game::event_chord`).
    Event(u8),
    /// A card moves in deployment or battle (`Card-Move`).
    CardMove,
    /// A level gained or a promotion (`Unit-Upgrade`).
    Upgrade,
    /// Battle actions: melee (`Battle-Fight`), bow or crossbow (`Battle-Shoot`), cannon
    /// (`Battle-Strike`), heal (`Battle-Cure`), bless (`Battle-Bless`), curse or magic strike
    /// (`Battle-Sorcery`).
    Fight,
    Shoot,
    Cannon,
    Cure,
    Bless,
    Sorcery,
    /// An item of this type bought, equipped or drunk (`Item-<Type>`).
    Item(ArtefactType),
    /// A money button (trade, hire, heal, learn, a ship) or a village's tribute taken
    /// (`Item-Gold`).
    Gold,
    /// A battle won: the triumph music, looped until the next map track.
    Triumph,
}

impl Cue {
    /// The `[SFX-Effects]` key.
    pub(crate) fn key(self) -> String {
        let key = match self {
            Cue::Button => "InterfaceButtonDown",
            Cue::Panel => "InterfacePanelDown",
            Cue::MenuPress => "MainMenuPress",
            Cue::MenuSelect => "MainMenuSelect-1",
            Cue::CastSpell => "InterfaceCastSpell",
            Cue::SpellGood => "Spell-Good",
            Cue::SpellEvil => "Spell-Evil",
            Cue::BattleHorn => "Global-Battle",
            Cue::Event(k) => return format!("Global-Event-{}", k % 3 + 1),
            Cue::CardMove => "Card-Move",
            Cue::Upgrade => "Unit-Upgrade",
            Cue::Fight => "Battle-Fight",
            Cue::Shoot => "Battle-Shoot",
            Cue::Cannon => "Battle-Strike",
            Cue::Cure => "Battle-Cure",
            Cue::Bless => "Battle-Bless",
            Cue::Sorcery => "Battle-Sorcery",
            Cue::Item(kind) => return format!("Item-{kind:?}"),
            Cue::Gold => "Item-Gold",
            Cue::Triumph => jukebox::TRIUMPH,
        };
        key.to_string()
    }
}

local! {
    static CUES: RefCell<Vec<Cue>> = const { RefCell::new(Vec::new()) };
}

local! {
    /// The settings written while the files are moved, kept until the move ends ([`flush_deferred`]).
    static DEFERRED: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// Writes the settings to `audio.json`, where the save folder is now.
fn write_file(bytes: &[u8]) {
    let Some(path) = Settings::path() else { return };
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, bytes));
    if let Err(e) = written {
        razdor::diag!("{}: {e}", path.display());
    }
}

/// The settings kept back while the files were moved are written once the move has ended (in the
/// app's folder when it moved). Nothing happens while the move runs, or when nothing waits.
pub fn flush_deferred() {
    if super::saves_move::busy() {
        return;
    }
    if let Some(bytes) = DEFERRED.with_borrow_mut(Option::take) {
        write_file(&bytes);
    }
}

/// Asks for a sound effect; it plays at the start of the next frame.
pub fn cue(c: Cue) {
    CUES.with(|q| q.borrow_mut().push(c));
}

/// [`cue`]s `c` and gives back `value` (for use inside expressions).
pub fn cued<T>(c: Cue, value: T) -> T {
    cue(c);
    value
}

local! {
    static ON_RELEASE: RefCell<Option<Cue>> = const { RefCell::new(None) };
}

/// Asks for `c` again when the left mouse button that pressed a button is let go: the
/// original's hire button plays `Item-Gold` on its press and again in its click action, which
/// runs on the release (0x4c7370, 0x4c7380), so the one buffer restarts there.
pub fn cue_on_release(c: Cue) {
    ON_RELEASE.with(|r| *r.borrow_mut() = Some(c));
}

/// The cue waiting for the release, once the button is up (`held` false), else nothing.
fn released_cue(waiting: &mut Option<Cue>, held: bool) -> Option<Cue> {
    if held {
        None
    } else {
        waiting.take()
    }
}

/// The cues of this frame, each once, in order.
fn take_cues() -> Vec<Cue> {
    let mut cues = CUES.with(|q| std::mem::take(&mut *q.borrow_mut()));
    let mut seen = Vec::new();
    cues.retain(|c| {
        let new = !seen.contains(c);
        seen.push(*c);
        new
    });
    cues
}

/// Volumes (0..1) and mutes, whether the frame rate shows in the corner and the battle AI's
/// level, saved in `audio.json` in the save folder.
/// The default of «Записывать игру»: on.
fn record_game_default() -> bool {
    true
}

/// The default of «Частота анимации воды»: every other frame on a phone, every frame on desktop
/// (`water::default_rate`). A saved file with its own rate keeps it.
fn default_water_rate() -> super::water::FrameRate {
    super::water::default_rate(razdor::platform::MOBILE)
}

/// The default of «Смешивание земли»: on (the look of the ground as it always was).
fn ground_blend_default() -> bool {
    true
}

/// «Снегопад» is on for an older file too (`Settings::map_snowfall`).
fn map_snowfall_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub music_volume: f32,
    pub sfx_volume: f32,
    pub music_muted: bool,
    pub sfx_muted: bool,
    pub show_fps: bool,
    /// Phones and tablets, Razdor's: the touchpad mode (`ui::touchpad`), on only at `Some(true)`;
    /// off, the touch is the gestures (`ui::gestures`).
    pub touchpad: Option<bool>,
    /// Phones, Razdor's: the screen's orientation (`ui::android::follow_orientation`); `None`
    /// (the default) is Auto, the system's rotation. Android only (`main_menu::options_window`).
    pub orientation: Option<Orientation>,
    /// The enemy's battle AI: `Some(true)` expert (the original's "improved enemy AI in
    /// battle"), `Some(false)` easy; `None` until chosen: the install's `OptValue9`.
    pub expert_ai: Option<bool>,
    /// Razdor's «Максимум» for the enemy's battle AI (the owner's request, `main_menu::AiStrength`);
    /// on, `expert_ai` is on too.
    pub max_ai: bool,
    /// Advanced, «Максимум бережёт магов» (`Battle::set_max_guard`): «Максимум» does not step a
    /// caster into a lethal hit while another move does not. On by default: the owner shipped it
    /// without the experimental track (2026-10-31); the switch stays to turn it off.
    pub max_guard: bool,
    /// The front row's width for new games: `Some(true)` 6 cells (the Community's wide row),
    /// `Some(false)` 4 (its two edge places are the reserve's, as the back row's are);
    /// `None` until chosen: the install's `OptValue11`. A save keeps the width it was
    /// started with.
    pub wide_row: Option<bool>,
    /// Windowed, borderless or full screen.
    pub display: super::display::DisplayMode,
    /// The interface scale (`display::SCALES`); `0` is Auto, the largest that fits.
    pub ui_scale: f32,
    /// The long texts' size (`display::TEXT_SIZES`): messages, descriptions, the diary, the
    /// tips and the items' texts. Razdor's; on phones 1.25 by default.
    pub text_size: f32,
    /// The 634-px pop-up message windows take the largest scale that fits the screen
    /// (`display::popup_o`). Razdor's; on phones by default.
    pub large_windows: bool,
    /// The layout defaults' version (`LAYOUT_VERSION`): a file without it, saved before the
    /// defaults were reset, reads 0 and is reset once by `migrated`. Field-level so a missing
    /// key reads 0, not the current version.
    #[serde(default)]
    pub layout_version: u32,
    /// The minimap window's size dragged by the player, in pixels of the 960×720 video;
    /// `None`: the original's square.
    pub minimap_size: Option<(f32, f32)>,
    /// The corner the minimap window was dragged to (Razdor's); the original's top right.
    pub minimap_corner: super::minimap::Corner,
    /// The bottom bar's size on a phone held sideways (`display::BarSize`, the default: largest).
    pub bottom_bar_size: super::display::BarSize,
    /// The old «Опыт при повышении» setting (2026-11-23 it moved to the «...» window as the rules switch
    /// `keep_xp`, and its row is gone). Read only to seed the remembered rules once (`ui::language`) and
    /// to give a save from before the switch its rule at load (`Game::take_old_keep_xp`).
    pub keep_xp_on_promotion: bool,
    /// Advanced, Razdor's deviation: «Сохранять расстановку после боя». On (the default), every
    /// unit goes back after a battle to the cell it had before it (`Game::keep_formation`); off,
    /// the original's write-back, where the battle's cells stay.
    pub keep_formation: bool,
    /// Advanced, Razdor's, off by default: «Тряска от ударов». A unit that takes a hit shakes the
    /// battle field a moment, more on a heavy hit and a kill (`battle_view::Shake`). Style only.
    pub hit_shake: bool,
    /// Advanced, Razdor's: «Битвы армий на карте». On (the default), a battle between map
    /// parties that the AI plays out shows a crossed-swords mark on its cell (where the player
    /// sees it) and a notice; off, nothing of it (`Game::take_clashes` still drains).
    pub battle_marks: bool,
    /// Advanced, Razdor's: «Список армий у миникарты». On, the armies the player sees are
    /// listed under the minimap; off (the default), the minimap stands alone.
    pub army_list: bool,
    /// Advanced, Razdor's: the world map's 2.5D view (`world_view::tilt_view`): a tilted camera
    /// over the map, the standing sprites as billboards. Off (the default), the flat map as before.
    pub map_tilt: bool,
    /// Advanced, Razdor's: the first-person views («От третьего лица» and «От первого лица», see
    /// `map_eyes`), within the tilted view (`map_tilt` on): the camera stands low behind the hero, or
    /// at his eyes, and the far ground bends with it. Off (the default), the 2.5D view as before.
    /// Without `map_tilt` it has no effect.
    pub map_first_person: bool,
    /// Advanced, Razdor's: the first-person view's far ground («Даль»): «Горизонт» on (the ground
    /// curves down like the earth's horizon, the sky above), «Вверх» off (the default: it rolls up
    /// to the top-down map). Read with `map_globe` (see [`Settings::far_ground`]); only with
    /// `map_first_person`.
    pub map_horizon: bool,
    /// Advanced, Razdor's: the first-person view's far ground «Шар» on: the ground curves away on
    /// every side from the hero, like a small planet, so the horizon is a circle. It wins over
    /// `map_horizon`; off (the default) the far ground is «Горизонт» or «Вверх» as `map_horizon` says.
    /// Only with `map_first_person`.
    #[serde(default)]
    pub map_globe: bool,
    /// Advanced, Razdor's: the camera of the first-person view (the map view row, `MapView`): «От первого
    /// лица» on, the camera stands at the hero's eyes and turns with his walk; «От третьего лица» off (the
    /// default: the low camera behind him). Only with `map_first_person`.
    pub map_eyes: bool,
    /// Advanced, Razdor's: the third person's curve («Начало изгиба», «Сила изгиба», `view25::CameraTune`), for
    /// the far ground whichever it is. The defaults are today's constants.
    #[serde(deserialize_with = "super::view25::third_tune_from")]
    pub map_third_tune: super::view25::CameraTune,
    /// Advanced, Razdor's: the third person's camera turns by itself toward the hero's walk («Камера
    /// поворачивается за героем»). Off (the default), the camera turns only by the player's own turns.
    pub map_auto_turn: bool,
    /// Advanced, Razdor's: the first person's curve, as `map_third_tune`, for the eyes camera.
    #[serde(deserialize_with = "super::view25::first_tune_from")]
    pub map_first_tune: super::view25::CameraTune,
    /// Advanced, Razdor's: the standing sprites' size in the 2.5D view, 1.5 by default (the owner's
    /// decision, 2026-11-05); `world_view::next_sprite_size` cycles it (1×, 1.5×, 2×).
    pub map_sprite_size: f32,
    /// Advanced, Razdor's: «Разрешение карты», the world map's drawing resolution: 1.0 (100%, the default), 0.75 or
    /// 0.5. Below 100% the map is drawn into a smaller target and laid over the screen (`map_scale`); the
    /// bar, the windows and the text stay at native resolution. A value not in the list is 100%.
    pub map_render_scale: f32,
    /// Advanced, Razdor's: «Ограничение FPS», the frame rate cap: 0 (off, the default), 30 or 60. With a cap the
    /// frames start no closer than 1/cap s apart (`frame_cap`); a value not in the list is off.
    pub frame_cap: u32,
    /// Advanced, Razdor's: «Поворот двумя пальцами». On, a two-finger twist on a phone turns the
    /// 2.5D map (`gestures`); off (the default), a twist is a pinch or a slide as before.
    pub map_twist: bool,
    /// Advanced, Razdor's: the leader's name under the event picture. On (the default), an event
    /// met on an army names its leader under the window's picture (`Game::leader_caption`); off,
    /// the picture stands alone.
    pub leader_caption: bool,
    /// Razdor's: after a map ends (a victory, a defeat, the hero's fall) the «Итоги» page sums the
    /// map up (the route, the battles, the highlights, the totals) before the next screen. Off,
    /// the original's flow exactly. On by default (it adds a screen the original lacks).
    pub chronicle_summary: bool,
    /// Razdor's, the owner's request 2026-11-11: «Экономия батареи». On, a map frame that changes nothing
    /// (no walk, no camera motion, no input) is followed by the idle frame rate (`frame_cap::IDLE_FPS`),
    /// so the map's animations tick slowly and the frames in between are not drawn. Off (the default).
    pub battery_saver: bool,
    /// Razdor's «Записывать игру»: the game is recorded to a replay file beside its saves. On by
    /// default: recording changes nothing a player sees and takes little room (`ui::recording`).
    #[serde(default = "record_game_default")]
    pub record_game: bool,
    /// Razdor's «Режим отладки» (Settings → «Прочее»): off by default. On, the performance log is written
    /// (slow frames and loads, the frame probe: `diag::profiling`) and a strip over every screen says so.
    /// Takes effect at once (`diag::set_debug`, each frame).
    #[serde(default)]
    pub debug_mode: bool,
    /// Razdor's, the owner's decision 2026-11-11: «Анимация карты». On (the default): everything on the map moves.
    /// «Только вблизи»: the animations fade out when the map is zoomed out. Off: the map is still (`map_anim`).
    pub map_anim: super::map_anim::Mode,
    /// Advanced: new releases are offered (`Ask`), put in place without a word (`Always`), or
    /// not looked for (`Off`); `razdor::update`.
    pub updates: razdor::update::Mode,
    /// The map's own zoom (Razdor's): the wheel steps from it and 0 comes back to it.
    pub map_zoom: f32,
    /// The wheel and the +/- keys leave the map's zoom alone: it stays `map_zoom`.
    pub zoom_locked: bool,
    /// «Продолжать карту за краем» (Razdor's, off by default): the ground goes on past the map's
    /// edges, a short stretch and then fog, where the original shows black (`world_view`).
    pub map_extended: bool,
    /// Advanced, Razdor's, off by default: «Освещение». The map's light follows the time of day
    /// (`daylight`): the game's clock, a real-time cycle, or a fixed hour. Style only.
    pub map_light: super::daylight::LightMode,
    /// The real minutes of one game day in the cycle mode (12, 24 or 48).
    pub map_light_cycle: u32,
    /// The hour the fixed-hour mode shows (0..24, in steps of 3).
    pub map_light_hour: u32,
    /// Advanced, Razdor's, on by default, under «Освещение»: «Ровная яркость». The light keeps its colour
    /// (blue at night, warm at dawn and dusk) but its brightness is held at every hour (`daylight::steady_light`).
    /// Only with the light on. Style only. A file without the key (`Settings`' `serde(default)`) gets the default.
    pub map_steady: bool,
    /// Advanced, Razdor's, off by default with the light: «Тени». The painted shadows of the original
    /// (the default), or «От солнца»: every building, tree and rock casts its own, turning and
    /// lengthening with the hour (`daylight::ShadowMode`, `shadow`). Style only.
    pub map_shadows: super::daylight::ShadowMode,
    /// Advanced, Razdor's, with the light: «Качество света» (`lights::Quality`): how many point lights
    /// cast shadows and make the windows glow. `None` (the default) is the device's: high on the desktop,
    /// medium on a phone (`lights::default_quality`).
    pub map_light_quality: Option<super::lights::Quality>,
    /// Advanced, Razdor's, off by default: «Туман вместо черноты»: «Нет» (the original's black),
    /// «Простой» (a plain mist) or «Облака» (soft clouds) over the unexplored land (`mist`). The old
    /// bool (`true`: «Облака») is read too. Style only.
    #[serde(default, deserialize_with = "super::mist::de_mode")]
    pub map_mist: super::mist::MistMode,
    /// Advanced, Razdor's, off by default: «Живая вода». The water ripples, foam runs along the
    /// shores, the sky's colour lies on it and ships leave a wake (`water`). Style only.
    pub map_live_water: bool,
    /// Advanced, Razdor's, on by default: «Смешивание земли». The ground's cells blend into each other (the four
    /// nearest cells' textures mixed). Off: the nearest cell's texture only (`terrain`'s cheap ground): faster on weak
    /// phones, the edges of roads and fields are stepped. Style only. A file without the key gets the default: on.
    /// Not part of any «Качество графики» preset (`quality_preset`): the preset match ignores it.
    #[serde(default = "ground_blend_default")]
    pub map_ground_blend: bool,
    /// Advanced, Razdor's, off by default: «Улучшенная земля». The field edges, shores and roads are uneven, and «Сильно»
    /// also tints the meadows (`terrain::NaturalGround`). Style only; not shown without «Смешивание земли». A file without
    /// the key gets «Выкл». Set only by the «Оригинал» preset (`quality_preset`).
    #[serde(default)]
    pub map_natural_ground: super::terrain::NaturalGround,
    /// Advanced, Razdor's, off by default: «Тени облаков». Soft cloud shadows drift slowly over the map, faster while the
    /// hero walks; they stand still without «Анимация карты». Style only (`cloud_shadow`). Set by «Среднее» and «Высокое».
    #[serde(default)]
    pub map_cloud_shadows: bool,
    /// Advanced, Razdor's, off by default: «Украшения карты». Grass, flowers, reeds by the water and bushes at the forest's
    /// edge, from the game's own sprites (`world_view::decor`). Look only. Set by «Среднее» (few) and «Высокое» (normal).
    #[serde(default)]
    pub map_decor: super::world_view::decor::DecorLevel,
    /// Advanced, Razdor's, off by default: «ЭЛТ-эффект». An old monitor's look over the whole screen: scanlines, a soft
    /// glow and darker edges (`crt`). Look only.
    #[serde(default)]
    pub crt: super::crt::Strength,
    /// Advanced, Razdor's: «Качество ЭЛТ». `None` takes the platform's (`crt::platform_default`). The cost of the look;
    /// nothing while «ЭЛТ-эффект» is off.
    #[serde(default)]
    pub crt_quality: Option<super::crt::Quality>,
    /// Advanced, Razdor's, off by default: «Скруглённый экран». The picture bends and its corners are rounded (`crt`).
    /// Look only; nothing while «ЭЛТ-эффект» is off.
    #[serde(default)]
    pub crt_curve: bool,
    /// Razdor's, the owner's decision 2026-11-22: «Фон меню». Stretched (the default, as before) or
    /// cropped to the picture's own proportions (`main_menu::MenuFrame`). Look only.
    #[serde(default)]
    pub menu_frame: super::main_menu::MenuFrame,
    /// Advanced, Razdor's, off by default: «Погода». Snow over snow and ice, rain over swamps and
    /// lowlands, heat haze over deserts, ash over fire lands, cloud shadows everywhere (`weather`).
    /// Style only.
    pub map_weather: bool,
    /// Advanced, Razdor's, off by default: «Живая карта». Smoke rises from the chimneys, the mill
    /// sails turn, the flags wave and birds cross the explored map (`living`). Style only.
    pub map_living: bool,
    /// Advanced, Razdor's, off by default: «Новогодний вид» (`holiday`): snow, garlands and festive hats on the
    /// map, and the Christmas menu theme on the main menu. Style only. From 1 December the game turns it on
    /// itself, once a season (`holiday_asked`).
    #[serde(default)]
    pub map_holiday: bool,
    /// Razdor's, on by default: «Снегопад». The falling snow of the holiday look on the map and in the main
    /// menu, and the weather's snow spells (`holiday::snowfall`, `weather::without_snowfall`). Off: no falling snow
    /// anywhere; the snow on the land stays. «Низкое» quality turns it off (`quality_preset`). Style only.
    #[serde(default = "map_snowfall_default")]
    pub map_snowfall: bool,
    /// The season year (`holiday::season_now`) the season start (the Christmas mod, the look, the welcome) was
    /// last done for; `None` until it is done. The look or the mod switched off later is not redone this season.
    #[serde(default)]
    pub holiday_asked: Option<i64>,
    /// The season year (`holiday::season_now`) the new year's map offer (`holiday_map`) was answered for; `None`
    /// until it is. Yes or No both answer it: the offer is not made again this season.
    #[serde(default)]
    pub holiday_map_asked: Option<i64>,
    /// The holiday switch still owes its work: the Christmas mod's download and the switch of the game to it
    /// (`holiday_start`). Set on the turn-on, cleared when it is done; a failure leaves it for the next launch.
    #[serde(default)]
    pub holiday_pending: bool,
    /// The game played before the switch turned it to the Christmas mod (`None`: the base game). The switch
    /// off goes back to it (`holiday::off_target`).
    #[serde(default)]
    pub holiday_previous: Option<String>,
    /// Advanced, Razdor's: «Частота анимации воды» (every other frame on a phone, every frame elsewhere, by
    /// default: `default_water_rate`), with «Живая вода» on: the moving water is redrawn every frame, every
    /// other or every third (`water::FrameRate`). Style only; flat map.
    #[serde(default = "default_water_rate")]
    pub map_water_rate: super::water::FrameRate,
    /// Advanced, Razdor's: «Качество воды» (high by default), with «Живая вода» on: the water's picture is drawn
    /// at the full, three-quarter or half size of the screen and upscaled (`water::Quality`). Style only; flat map.
    pub map_water_quality: super::water::Quality,
    /// The Community's battle animation speed (`AnimationSpeed`, percent 0..99); `None`
    /// until chosen: the install's.
    pub anim_speed: Option<f32>,
    /// The interface's fonts (Razdor's choice): the original's sheets, modern or pixel.
    pub font: super::dt_font::FontMode,
    /// The original's settings window (interface.md §16), each `None` until chosen there:
    /// then the install's `[Options]` value. "Скорость скроллинга карты" (`ScrollSpeed`, 0..100).
    pub scroll_speed: Option<f32>,
    /// "Скорость перемещения героя" (`WalkSpeed`, 0..`WALK_SPEED_MAX`: 0..100 is the original's
    /// range, above it is Razdor's extra speed).
    pub walk_speed: Option<f32>,
    /// The original's «Не загружать музыку и звуки» (`OptValue4`) is removed (the owner's decision,
    /// 2026-11-10): sound always loads; volume 0 silences it. The field stays so an old save still
    /// reads; nothing reads it now.
    pub no_sound: Option<bool>,
    /// "Отключить всплывающие подсказки" (`OptValue6`).
    pub hints_off: Option<bool>,
    /// "Автоматически преследовать выбранную армию" (`OptValue7`).
    pub pursue: Option<bool>,
    /// "Автоматически сохранять текущую игру" (`OptValue8`).
    pub autosave: Option<bool>,
    /// "Невозможный уровень сложности игры" (`OptValue10`; read at start, as the original).
    pub impossible: Option<bool>,
    /// Advanced «Расстановка армии»: how the army grids outside battle are arranged
    /// (`unit_drag::Controls`): clicks, dragging, or both (the default; also for a file
    /// without the key).
    pub formation_controls: super::unit_drag::Controls,
    /// Razdor's, the owner's request: the keys the player rebound (`keymap::overrides`, the
    /// action's name and the key's), the rest on their defaults.
    pub keys: Vec<(String, String)>,
    /// Razdor Studio's package folder opened last: the main menu's «Редактор» reopens it
    /// (`ui::studio`); none until a package is opened. Never a failure: a folder that is gone is never opened twice.
    pub studio_package: Option<String>,
    /// Razdor Studio's own settings (`ui::studio`): the dock layout, the shortcuts, the recent
    /// packages and the interface scale.
    pub studio: StudioPrefs,
}

/// Razdor Studio's settings, kept with the game's (the owner's machine, not the package): the dock
/// layout of the Map workspace as its JSON (keyed by the workspace, the settings' `StudioPrefs::layouts`),
/// the shortcuts the author changed (the command's id and its binding text), the packages opened most
/// recently first, and the interface scale in per cent (`0` is the default, 100).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioPrefs {
    pub layouts: BTreeMap<String, String>,
    pub keys: BTreeMap<String, String>,
    pub recent: Vec<RecentPackage>,
    pub scale: u32,
    /// The Inspector shows each field's file key under its label («Ключи файла в подписях»).
    pub field_keys: bool,
}

/// A package folder the studio opened: its path and when (seconds since the Unix epoch).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentPackage {
    pub path: String,
    pub opened: u64,
}

/// The version of the layout defaults (text size, large windows, interface scale). Bumped when
/// those defaults change and must reach the players who saved older settings. v1 (1.0.2):
/// interface scale back to Auto, text size and large windows to their platform defaults.
pub const LAYOUT_VERSION: u32 = 1;

/// The screen's orientation the player chose on a phone: Auto turns with the device, the others
/// stay in landscape or in portrait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Landscape,
    Portrait,
}

/// `ActivityInfo`'s screen orientations (the Android side asks the activity for them): the system's
/// full user rotation (the manifest's `fullUser`, Auto), the sensor's landscape and the sensor's portrait.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const ORIENTATION_AUTO: i32 = 13;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const ORIENTATION_LANDSCAPE: i32 = 6;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const ORIENTATION_PORTRAIT: i32 = 7;

/// The `ActivityInfo` orientation the setting asks for.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn requested_orientation(setting: Option<Orientation>) -> i32 {
    match setting {
        None => ORIENTATION_AUTO,
        Some(Orientation::Landscape) => ORIENTATION_LANDSCAPE,
        Some(Orientation::Portrait) => ORIENTATION_PORTRAIT,
    }
}

/// Whether `want` must be asked of the system, given the one last asked (`asked`: None before the
/// first ask and after the app resumed, so the orientation is asked again then).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn must_request(asked: Option<i32>, want: i32) -> bool {
    asked != Some(want)
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { music_volume: 0.6, sfx_volume: 0.8, music_muted: false, sfx_muted: false, show_fps: false, touchpad: None, orientation: None, expert_ai: None, max_ai: false, max_guard: true, wide_row: None, display: Default::default(), ui_scale: 0.0, text_size: super::display::default_text_size(), large_windows: super::display::default_large_windows(), layout_version: LAYOUT_VERSION, minimap_size: None, minimap_corner: Default::default(), bottom_bar_size: Default::default(), keep_xp_on_promotion: false, keep_formation: true, hit_shake: false, battle_marks: true, army_list: false, map_tilt: false, map_first_person: false, map_horizon: false, map_globe: false, map_eyes: false, map_third_tune: super::view25::THIRD_TUNE, map_first_tune: super::view25::FIRST_TUNE, map_auto_turn: false, map_light: Default::default(), map_light_cycle: 24, map_light_hour: 18, map_steady: true, map_shadows: Default::default(), map_light_quality: None, map_mist: Default::default(), map_sprite_size: super::world_view::DEFAULT_SPRITE_SIZE, map_render_scale: 1.0, frame_cap: 0, map_twist: false, leader_caption: true, updates: Default::default(), map_zoom: 1.0, zoom_locked: false, map_extended: false, anim_speed: None, font: Default::default(), scroll_speed: None, walk_speed: None, no_sound: None, hints_off: None, pursue: None, autosave: None, impossible: None, formation_controls: Default::default(), keys: Vec::new(), studio_package: None, studio: StudioPrefs::default(), map_live_water: false, map_ground_blend: true, map_natural_ground: Default::default(), map_cloud_shadows: false, map_decor: Default::default(), crt: super::crt::Strength::Off, crt_quality: None, crt_curve: false, menu_frame: Default::default(), map_weather: false, map_living: false, map_holiday: false, map_snowfall: true, holiday_asked: None, holiday_map_asked: None, holiday_pending: false, holiday_previous: None, chronicle_summary: true, battery_saver: false, map_anim: Default::default(), map_water_rate: default_water_rate(), map_water_quality: Default::default(), record_game: true, debug_mode: false }
    }
}


/// The world map's views, in the order the view row cycles them: flat, the 2.5D view, the first-person
/// view from behind the hero («От третьего лица»), and from the hero's eyes («От первого лица»).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapView {
    Flat,
    TwoAndHalfD,
    Third,
    First,
}

impl Settings {
    /// The far ground's shape of the first-person view: «Шар» when `map_globe` is on, else «Горизонт» when
    /// `map_horizon` is, else «Вверх». A file from before «Шар» has `map_globe` off, so it keeps its shape.
    pub fn far_ground(&self) -> super::view25::FarGround {
        if self.map_globe {
            super::view25::FarGround::Globe
        } else if self.map_horizon {
            super::view25::FarGround::Horizon
        } else {
            super::view25::FarGround::Up
        }
    }

    /// The world map's view, as its row shows it. The three flags stay the storage (a file from before the
    /// separate views reads the same): flat without `map_tilt`; the 2.5D view with `map_tilt` alone; the
    /// first-person view's camera is `map_eyes` (on: «От первого лица», through the hero's eyes; off:
    /// «От третьего лица», behind him). `map_eyes` is read only with `map_first_person`.
    pub fn map_view(&self) -> MapView {
        match (self.map_tilt, self.map_first_person, self.map_eyes) {
            (false, _, _) => MapView::Flat,
            (true, false, _) => MapView::TwoAndHalfD,
            (true, true, false) => MapView::Third,
            (true, true, true) => MapView::First,
        }
    }

    /// Sets the map's view: the flags [`Settings::map_view`] reads back.
    pub fn set_map_view(&mut self, view: MapView) {
        (self.map_tilt, self.map_first_person, self.map_eyes) = match view {
            MapView::Flat => (false, false, false),
            MapView::TwoAndHalfD => (true, false, false),
            MapView::Third => (true, true, false),
            MapView::First => (true, true, true),
        };
    }

    /// The gameplay settings that make a run's mark (`rules::marks`), the one place that says what
    /// counts as gameplay for it (the owner's decisions, 1532 and 2026-11-23). Only «Максимум» (Razdor's
    /// AI, not the original's, a fix: green with a «Р»). DT's own options (the improved AI, the wide front
    /// row, the impossible difficulty, the pursuit) never count, at any value: they are DT. «Опыт при
    /// повышении» is a rules switch of the «...» window now (`ExperimentalRules::keep_xp`), not a setting.
    ///
    /// Not counted: the battle AI's levels other than «Максимум», the «Сохранять расстановку» and the
    /// «Бережёт магов» (`max_guard`, which acts only under «Максимум»), and every interface, sound or
    /// presentation setting (the screen, the scale, the font, the minimap, the army list, the battle
    /// animation speed, the walk's pace, the hints, the autosave, the language, the keys).
    ///
    /// Returns each counted setting as (its catalog name, its value's catalog key: the label the window
    /// shows for the value, backlog 1678).
    pub fn gameplay_differs_from_original(&self) -> Vec<(&'static str, &'static str)> {
        use razdor::i18n::n_;
        let mut differs = Vec::new();
        if self.max_ai {
            differs.push((n_("Battle AI strength"), n_("Maximum (Razdor)")));
        }
        differs
    }
}

/// One volume step of the settings' sliders: 1%.
pub const VOLUME_STEP: f32 = 0.01;

fn step_volume(v: f32, steps: i32) -> f32 {
    ((v / VOLUME_STEP).round() + steps as f32).clamp(0.0, 1.0 / VOLUME_STEP) * VOLUME_STEP
}

impl Settings {
    fn path() -> Option<PathBuf> {
        razdor::rules::save::default_dir().map(|d| d.join("audio.json"))
    }

    /// The saved settings, or the defaults. A file saved before the layout defaults were reset
    /// is migrated once, and saved again so that it stays.
    pub fn load() -> Settings {
        let read = Settings::path().and_then(|p| std::fs::read(p).ok());
        let (settings, migrated) = read
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default()
            .clamped()
            .migrated();
        if migrated {
            settings.save();
        }
        settings
    }

    /// Resets the layout defaults of a file older than `LAYOUT_VERSION` (Razdor's, the owner's
    /// request: after the phones' text came out too small): the interface scale back to Auto,
    /// the text size and the large windows to their platform defaults. Returns whether it did.
    fn migrated(self) -> (Settings, bool) {
        if self.layout_version >= LAYOUT_VERSION {
            return (self, false);
        }
        let settings = Settings {
            ui_scale: 0.0,
            text_size: super::display::default_text_size(),
            large_windows: super::display::default_large_windows(),
            layout_version: LAYOUT_VERSION,
            ..self
        };
        (settings, true)
    }

    fn clamped(self) -> Settings {
        let fix = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 };
        let ui_scale = if super::display::SCALES.contains(&self.ui_scale) { self.ui_scale } else { 0.0 };
        let text_size = if super::display::TEXT_SIZES.contains(&self.text_size) {
            self.text_size
        } else {
            super::display::default_text_size()
        };
        let (lo, hi) = super::world_view::ZOOM_RANGE;
        let map_zoom = if self.map_zoom.is_finite() { self.map_zoom.clamp(lo, hi) } else { 1.0 };
        let anim_speed = self.anim_speed.filter(|s| s.is_finite()).map(|s| s.clamp(0.0, 99.0));
        let pct = |v: Option<f32>| v.filter(|s| s.is_finite()).map(|s| s.clamp(0.0, 100.0));
        let walk = |v: Option<f32>| v.filter(|s| s.is_finite()).map(|s| s.clamp(0.0, razdor::rules::game::WALK_SPEED_MAX as f32));
        let map_sprite_size = if self.map_sprite_size.is_finite() && (0.5..=3.0).contains(&self.map_sprite_size) {
            self.map_sprite_size
        } else {
            super::world_view::DEFAULT_SPRITE_SIZE
        };
        let map_third_tune = self.map_third_tune.valid(super::view25::THIRD_TUNE, false);
        let map_first_tune = self.map_first_tune.valid(super::view25::FIRST_TUNE, true);
        Settings { music_volume: fix(self.music_volume), sfx_volume: fix(self.sfx_volume), ui_scale, text_size, map_zoom, anim_speed, scroll_speed: pct(self.scroll_speed), walk_speed: walk(self.walk_speed), map_sprite_size, map_render_scale: super::map_scale::valid(self.map_render_scale), frame_cap: super::frame_cap::valid(self.frame_cap), map_third_tune, map_first_tune, ..self }
    }

    pub fn save(&self) {
        // The performance test plays with its own settings for the run: they are not written (`bench`).
        if super::bench::running() {
            return;
        }
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        // While the files are moved (`ui::migrate`) the folder is being copied: the write waits.
        if super::saves_move::busy() {
            DEFERRED.with_borrow_mut(|deferred| *deferred = Some(bytes));
            return;
        }
        write_file(&bytes);
    }

    pub fn step_music(&mut self, steps: i32) {
        self.music_volume = step_volume(self.music_volume, steps);
    }

    pub fn step_sfx(&mut self, steps: i32) {
        self.sfx_volume = step_volume(self.sfx_volume, steps);
    }

    pub fn music_gain(&self) -> f32 {
        if self.music_muted { 0.0 } else { self.music_volume }
    }

    pub fn sfx_gain(&self) -> f32 {
        if self.sfx_muted { 0.0 } else { self.sfx_volume }
    }
}

/// The mixer's rate: sounds are resampled to it here, as its own resampler repeats samples.
const OUTPUT_RATE: u32 = 44100;

/// Loads a sound from WAV bytes. On native targets macroquad's loader never waits, so one
/// poll finishes it; a decoder panic is caught and gives `None`.
fn load_now(wav: &[u8]) -> Option<Sound> {
    let run = std::panic::AssertUnwindSafe(|| output::load(wav));
    razdor::diag::quiet(|| std::panic::catch_unwind(run)).ok().flatten()
}

/// Whether a playback device opens (the audio thread of quad-snd panics without one, and
/// every sound sent to it is lost).
#[cfg(all(feature = "audio", target_os = "linux"))]
fn device_ok() -> bool {
    use std::os::raw::{c_char, c_int, c_void};
    #[link(name = "asound")]
    extern "C" {
        fn snd_pcm_open(pcm: *mut *mut c_void, name: *const c_char, stream: c_int, mode: c_int) -> c_int;
        fn snd_pcm_close(pcm: *mut c_void) -> c_int;
    }
    const PLAYBACK: c_int = 0;
    const NONBLOCK: c_int = 1;
    // The devices quad-snd tries.
    [c"default", c"pipewire"].iter().any(|name| {
        let mut pcm = std::ptr::null_mut();
        // SAFETY: plain ALSA calls with a valid out-pointer and a NUL-terminated name; the
        // handle is closed right away.
        unsafe {
            let ok = snd_pcm_open(&mut pcm, name.as_ptr(), PLAYBACK, NONBLOCK) >= 0;
            if ok {
                snd_pcm_close(pcm);
            }
            ok
        }
    })
}

#[cfg(all(feature = "audio", not(target_os = "linux")))]
fn device_ok() -> bool {
    true
}

#[cfg(not(feature = "audio"))]
fn device_ok() -> bool {
    false
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Whether the sounds must be read again for `install` (`None`: no install): `loaded` is the folder
/// they came from (`None` when nothing is loaded). A folder loaded already is kept, its music going on;
/// another folder, or no folder with sounds still loaded, is read anew.
pub fn needs_load(loaded: Option<&Path>, install: Option<&Path>) -> bool {
    match install {
        Some(dir) => loaded != Some(dir),
        None => loaded.is_some(),
    }
}

/// A music track playing, with its fade.
struct Track {
    track: &'static str,
    sound: Sound,
    fade: Fade,
    /// When it was started (the player's clock) and how long it lasts, for the jukebox.
    start: f64,
    secs: f64,
    /// The volume last applied.
    volume: f32,
    /// The holiday look's setting when it started: a change of the setting restarts the menu's music.
    holiday: bool,
    /// Whether the menu's music was read from the holiday file (`holiday_menu_file`) when it started:
    /// when the file lands later (`holiday_start::take_landed`), the music starts again from it.
    file: bool,
}

impl Track {
    /// Whether this track plays `track` from the same source as now: the same look (`holiday`) and the
    /// same file (`file`), so a fade back or a loop's replay may reuse it.
    fn same_source(&self, track: &str) -> bool {
        self.track == track && self.holiday == super::holiday::on() && self.file == holiday_menu_file(track).is_some()
    }
    /// Applies the fade's level of the music volume `gain`.
    fn set_volume(&mut self, gain: f32) {
        let volume = self.fade.level() * gain;
        if volume != self.volume {
            set_sound_volume(&self.sound, volume);
            self.volume = volume;
        }
    }
}

/// A track being read on the music-load thread (`Backend::start_load`), not yet played.
struct Pending {
    track: &'static str,
    file: String,
    /// The fade in's seconds, as the change asked.
    secs: f32,
    /// The holiday look and whether its file was the source, as they were when the load started.
    holiday: bool,
    from_file: bool,
    started: web_time::Instant,
    rx: mpsc::Receiver<Loaded>,
}

/// What the music-load thread sends: the WAV and its length in seconds, or the failure
/// (message, and whether a retry may help), plus the holiday file's read error if it failed.
struct Loaded {
    result: Result<(output::Decoded, f64), (String, bool)>,
    holiday: Option<String>,
}

/// The loaded sounds of an install.
struct Backend {
    dir: PathBuf,
    table: SoundTable,
    raw_rate: u32,
    /// Effects by `[SFX-Effects]` key.
    sfx: HashMap<String, Sound>,
    /// The jukebox's track (fading in or at full volume).
    music: Option<Track>,
    /// Earlier tracks fading out; each stops and is dropped once silent.
    fading: Vec<Track>,
    /// The next change's crossfade: the rotation's, once it has picked, else a screen change's.
    next_fade: f32,
    /// A track has been started: the program's first one starts without a fade, as the
    /// original's.
    played: bool,
    jukebox: Jukebox,
    /// The holiday look's bell for the main menu's buttons, read on the first hover (`holiday_bell`).
    bell: Option<Sound>,
    /// The bell's file could not be read: the normal sound plays for the rest of the run.
    bell_failed: bool,
    /// A holiday music file that could not be read was logged (once per run).
    holiday_warned: bool,
    /// The jukebox's track being read on the music-load thread, not yet played.
    pending: Option<Pending>,
    /// The beta's function 25's sounds of the map being played.
    map: MapSounds,
}

pub struct Audio {
    backend: Option<Backend>,
    /// The install's folder and the output's state, for following the default output (Windows).
    follow: Option<follow::DeviceFollow>,
    pub settings: Settings,
    saved: Settings,
    log: bool,
    /// Razdor's package feature: the package's own music, read and decoding (or decoded).
    package: Option<PackageSlot>,
    /// The package's track, looped, while it plays (see [`playing`]).
    package_track: Option<Track>,
    /// Package tracks fading out; each stops and is dropped once silent.
    package_fading: Vec<Track>,
}

/// Track name of a package's music (for the job log and the fades).
const PACKAGE: &str = "package";

/// A package's music file, read through the package's own files (`pack::open`'s `music`).
#[derive(Clone)]
pub struct PackageMusic {
    /// The path in the package, for the log.
    pub name: String,
    pub bytes: Arc<Vec<u8>>,
}

/// What the screen plays: the package's track, or the jukebox's mood.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playing {
    Package,
    Jukebox(Mood),
}

/// The track a screen plays (pure). With a package track set, the world map, its windows and the
/// battles play it in place of the map rotation and the battle themes; other screens keep their
/// own music.
pub fn playing(mood: Mood, package: bool) -> Playing {
    match mood {
        Mood::Map | Mood::Battle { .. } if package => Playing::Package,
        m => Playing::Jukebox(m),
    }
}

/// The longest package track, in seconds: about 100 MB once at the output's rate. Packages come from
/// other players, so a longer one is refused as it is read.
const PACKAGE_TRACK_SECS: u32 = 600;

/// Decodes a package's `.ogg` bytes (at most [`PACKAGE_TRACK_SECS`]) to a sound's WAV form and
/// decodes it for the output. Runs on the music-load thread. Each stage's samples go before the next.
fn decode_package(bytes: &[u8]) -> Result<(output::Decoded, f64), String> {
    let pcm = parse_ogg_within(bytes, PACKAGE_TRACK_SECS).map_err(|e| e.to_string())?;
    let len = pcm.duration();
    let at_rate = pcm.resampled(OUTPUT_RATE);
    drop(pcm);
    let wav = at_rate.to_wav();
    drop(at_rate);
    output::decode(&wav).map(|d| (d, len)).ok_or_else(|| "cannot be played".to_string())
}

/// The track fades out over the screen's fade; it stops once silent.
fn fade_track_out(mut t: Track) -> Track {
    t.fade = t.fade.toward(0.0, jukebox::SCREEN_FADE);
    t
}

/// A package's music being read on the music-load thread, then made a sound on the UI thread.
struct PackageSlot {
    music: PackageMusic,
    rx: Option<mpsc::Receiver<Result<(output::Decoded, f64), String>>>,
    /// The sound once made: kept, so the track starts again when the screen comes back to it.
    ready: Option<(Sound, f64)>,
}

impl PackageSlot {
    fn start(music: PackageMusic) -> PackageSlot {
        let (tx, rx) = mpsc::channel();
        let bytes = music.bytes.clone();
        let job = move || {
            let _job = razdor::jobs::begin(razdor::jobs::Job::Music, PACKAGE);
            // The receiver is gone when the package was cleared: nothing to do then.
            let _ = tx.send(decode_package(&bytes));
        };
        if let Err(e) = std::thread::Builder::new().name("music-load".into()).spawn(job) {
            // The job was dropped with the sender: the poll reads that as "cannot be played".
            razdor::diag!("package music thread: {e}");
        }
        PackageSlot { music, rx: Some(rx), ready: None }
    }
}

impl Audio {
    /// The map rotation's track from now on (`rules::music`): the world theme at a map start
    /// or load, then the app's picks (`rotated`: crossfaded over the rotation's longer
    /// [`jukebox::ROTATION_FADE`]). A triumph still playing ends.
    pub fn set_map_track(&mut self, track: &'static str, rotated: bool) {
        super::trailer::map_track(track);
        if let Some(b) = self.backend.as_mut() {
            b.jukebox.set_map_track(track);
            b.next_fade = if rotated { jukebox::ROTATION_FADE } else { jukebox::SCREEN_FADE };
        }
    }

    /// The package's music from now on (`None`: the package has none, or it is left). Its track
    /// fades out; the new one starts where the screen plays it ([`playing`]). It is read and decoded
    /// off the UI thread.
    pub fn set_package_music(&mut self, music: Option<PackageMusic>) {
        self.package = music.map(PackageSlot::start);
        if let Some(t) = self.package_track.take() {
            self.package_fading.push(fade_track_out(t));
        }
    }

    /// Moves the package's track on: a loaded track starts (looped) when `on`, a playing one fades
    /// out when not; the fades step by `dt` at the music volume `gain`. A track that cannot be
    /// made is logged and dropped: the normal music plays.
    fn step_package(&mut self, on: bool, dt: f32, gain: f32, log: bool) {
        let mut failed = None;
        if let Some(slot) = self.package.as_mut() {
            let polled = slot.rx.as_ref().map(|rx| rx.try_recv());
            match polled {
                None | Some(Err(mpsc::TryRecvError::Empty)) => {}
                Some(Ok(Ok((d, len)))) => {
                    slot.rx = None;
                    match load_decoded(d) {
                        Some(sound) => slot.ready = Some((sound, len)),
                        None => failed = Some("cannot be played".to_string()),
                    }
                }
                Some(Ok(Err(e))) => failed = Some(e),
                Some(Err(mpsc::TryRecvError::Disconnected)) => failed = Some("cannot be played".to_string()),
            }
        }
        if let Some(e) = failed {
            if let Some(slot) = self.package.take() {
                razdor::diag!("package music {}: {e}", slot.music.name);
            }
            return;
        }
        // The old track's fade ends first: it may be the same sound, and its stop would stop both.
        if on && self.package_track.is_none() && self.package_fading.is_empty() {
            if let Some((sound, len)) = self.package.as_ref().and_then(|s| s.ready.clone()) {
                let fade = Fade::fade_in(jukebox::SCREEN_FADE);
                let volume = fade.level() * gain;
                play_sound(&sound, PlaySoundParams { looped: true, volume });
                let now = crate::ui::clock::now();
                if log {
                    razdor::diag!("audio: package music {} ({len:.1} s) at {gain:.1}", self.package.as_ref().map_or("", |s| s.music.name.as_str()));
                }
                self.package_track = Some(Track { track: PACKAGE, sound, fade, start: now, secs: len, volume, holiday: false, file: false });
            }
        }
        if !on {
            if let Some(t) = self.package_track.take() {
                self.package_fading.push(fade_track_out(t));
            }
        }
        for t in self.package_track.iter_mut().chain(self.package_fading.iter_mut()) {
            t.fade.step(dt);
            t.set_volume(gain);
        }
        self.package_fading.retain(|t| {
            if t.fade.silent() {
                stop_sound(&t.sound);
            }
            !t.fade.silent()
        });
    }

    /// No sound at all.
    pub fn silent() -> Audio {
        let settings = Settings::load();
        Audio { backend: None, follow: None, settings: settings.clone(), saved: settings, log: env_flag("RAZDOR_AUDIO_LOG"), package: None, package_track: None, package_fading: Vec::new() }
    }

    /// The audio of `install` (if any): its effects loaded and its music ready.
    pub fn new(install: Option<&DtInstall>) -> Audio {
        let mut audio = Audio::silent();
        audio.backend = audio.load_for(install);
        audio
    }

    /// The install the sounds come from changed (the game was downloaded or imported, a mod was
    /// switched, a phone found the game): its effects and music files are read now, and the menu's
    /// music starts on the next frame. The player's settings stay as they are. The same folder
    /// loaded already keeps its effects and its music playing (`needs_load`).
    pub fn set_install(&mut self, install: Option<&DtInstall>) {
        let loaded = self.backend.as_ref().map(|b| b.dir.as_path());
        if !needs_load(loaded, install.map(|d| d.dir.as_path())) {
            return;
        }
        // The old sounds are deleted from their output before it is replaced (`retire`).
        if let Some(old) = self.backend.take() {
            old.retire();
        }
        self.backend = self.load_for(install);
    }

    /// The sounds of `install`, read and loaded; `None` (the reason logged) with no install, no
    /// sound device or no sound table. The output is opened first (on Windows, the default one).
    fn load_for(&mut self, install: Option<&DtInstall>) -> Option<Backend> {
        self.follow = None;
        let why = match install {
            _ if !cfg!(feature = "audio") => "built without the audio feature",
            _ if env_flag("RAZDOR_NO_AUDIO") => "RAZDOR_NO_AUDIO is set",
            None => "no install",
            // The original's «Не загружать музыку и звуки» (`OptValue4`) is removed (the owner's
            // decision, 2026-11-10): sound always loads; volume 0 silences it.
            Some(_) if !device_ok() => "no sound device",
            Some(dt) => {
                let opened = output::open();
                self.follow = Some(follow::DeviceFollow::new(dt.dir.clone(), output::opened_on()));
                if !opened {
                    "no sound device"
                } else if let Some(b) = Backend::load_dir(&dt.dir) {
                    return Some(b);
                } else {
                    "no sound table"
                }
            }
        };
        if self.log || why == "no sound device" {
            razdor::diag!("audio: silent ({why})");
        }
        None
    }

    /// Writes the changed settings now (the minimap's placement, as its drag ends: the OS may
    /// kill a phone's app without a clean exit, so it cannot wait for `shutdown`).
    pub fn save_now(&mut self) {
        if self.settings != self.saved {
            self.settings = self.settings.clone().clamped();
            self.settings.save();
            self.saved = self.settings.clone();
        }
    }

    /// Stops the music and writes changed settings (the app is quitting).
    pub fn shutdown(&mut self) {
        if let Some(b) = self.backend.as_mut() {
            b.stop_music();
        }
        self.package = None;
        for t in self.package_track.take().into_iter().chain(self.package_fading.drain(..)) {
            stop_sound(&t.sound);
        }
        if self.settings != self.saved {
            self.settings.clone().clamped().save();
            self.saved = self.settings.clone();
        }
        if self.log {
            razdor::diag!("audio: shut down");
        }
    }

    /// The system's default output changed (Windows): the sounds move to the new output, once for
    /// each change (`follow`). The music starts again from its beginning; the settings stay.
    fn follow_output(&mut self) {
        let now = web_time::Instant::now();
        let Some(f) = self.follow.as_ref() else { return };
        let current = output::current();
        if !f.state.wants(now, current.as_deref()) {
            return;
        }
        let Some(id) = current else { return };
        let dir = f.dir.clone();
        if let Some(old) = self.backend.take() {
            old.retire();
        }
        let opened = output::open();
        self.backend = if opened { Backend::load_dir(&dir) } else { None };
        let ok = self.backend.is_some();
        if let Some(f) = self.follow.as_mut() {
            f.state.reopened(now, &id, ok);
        }
        razdor::diag!("audio: the default output is now {id}: {}", if ok { "the sounds moved to it" } else { "silent; tried again later" });
    }

    /// The synced settings a cloud pull wrote to the files take effect in the running game too: the
    /// next save would otherwise write this copy's old values back. The save of the frame writes
    /// the result (`saved` stays as it was, so an unsaved change of this copy is kept).
    pub fn take_cloud_pulled(&mut self) {
        for (key, value) in super::cloud_store::take_pulled() {
            super::cloud_store::apply_synced_audio(&mut self.settings, &key, &value);
            if key == "keys" {
                super::keymap::load(&self.settings.keys);
            }
        }
    }

    /// The beta's function 25 (0x48b59c0, 0x48a90b9): the map's sound folder follows the map
    /// being played; a different map stops the old one's sounds.
    pub fn set_map_stem(&mut self, stem: Option<&str>) {
        if let Some(b) = self.backend.as_mut() {
            b.map.set_stem(stem.map(str::to_string));
        }
    }

    /// A battle starts with the music the beta's function 25 set for it
    /// (`Game::battle_tracks`): the first track whose file is there loops until
    /// [`Audio::battle_over`]; −1 is the game's own battle theme. No file: as if nothing was set.
    pub fn battle_started(&mut self, tracks: &[(i16, i16)]) {
        if let Some(b) = self.backend.as_mut() {
            b.map.battle_started(&b.dir, tracks);
        }
    }

    /// The battle ended: the function 25's battle music stops and the map's looped sound goes on.
    pub fn battle_over(&mut self) {
        if let Some(b) = self.backend.as_mut() {
            b.map.battle_over();
        }
    }

    /// A game loaded or the map left: the function 25's sounds stop; the looped map sound does
    /// not go on by itself after a load.
    pub fn forget_map_sounds(&mut self) {
        if let Some(b) = self.backend.as_mut() {
            b.map.stop_every();
        }
    }

    /// Plays this frame's cues and keeps the music of `mood` going.
    pub fn frame(&mut self, mood: Mood) {
        self.follow_output();
        let held = crate::ui::input::is_mouse_button_down(macroquad::input::MouseButton::Left);
        if let Some(c) = ON_RELEASE.with(|r| released_cue(&mut r.borrow_mut(), held)) {
            cue(c);
        }
        let cues = take_cues();
        let requests = take_sound_requests();
        // A trailer render logs the sounds it would play, frame by frame, and plays none (`ui::trailer`).
        if super::trailer::records_sound() {
            super::trailer::record_sound(mood, &cues);
            return;
        }
        // Written once the slider is let go, not on every frame of a drag.
        if self.settings != self.saved && !held {
            self.settings = self.settings.clone().clamped();
            self.settings.save();
            self.saved = self.settings.clone();
        }
        let Some(b) = self.backend.as_mut() else {
            if self.log {
                for c in cues {
                    razdor::diag!("audio (silent): {}", c.key());
                }
            }
            return;
        };
        for c in cues {
            if c == Cue::Triumph {
                b.jukebox.triumph();
            } else {
                b.play_effect(c, &self.settings, self.log);
            }
        }
        // The beta's function 25 (0x48b59c0, 0x48a90b9): the map's own sounds and music.
        let gain = self.settings.sfx_gain();
        for r in requests {
            b.map.request(&b.dir, r);
        }
        b.map.poll(gain, self.log);
        b.map.step(gain);
        // A package's track plays in place of the rotation's: the jukebox is silent meanwhile.
        let on_package = playing(mood, self.package.is_some()) == Playing::Package;
        // Function 25 takes the map music over: its mode 1 or 2 sound or its battle music
        // replaces the map's music and the battle theme while they run.
        let fn25_takes = matches!(mood, Mood::Map | Mood::Battle { .. }) && b.map.music_taken();
        let jukebox_mood = if on_package || fn25_takes { Mood::Silent } else { mood };
        let mut change = b.jukebox.update(jukebox_mood, crate::ui::clock::now());
        // The holiday look switched on or off while the menu's music plays, or its holiday file landed
        // after the music started (the launch's download): it starts again from the other file.
        // While a load is pending this waits: no second load of the same source each frame, and the
        // landed flag is kept for the frame after the load lands.
        let waiting = b.pending.is_some();
        let landed = !waiting && super::holiday_start::take_landed();
        let file_now = landed && holiday_menu_file(jukebox::MENU).is_some();
        if change.is_none()
            && !waiting
            && b.music.as_ref().is_some_and(|t| t.track == jukebox::MENU && (t.holiday != super::holiday::on() || super::holiday_start::pickup_due(landed, file_now, t.file)))
        {
            change = Some(Change::Play(jukebox::MENU));
        }
        b.apply(change, self.log);
        b.poll_pending(self.settings.music_gain(), self.log);
        // A long frame moves the fades at most a tenth of a second.
        let dt = crate::ui::clock::frame_dt().min(0.1);
        b.fade(dt, self.settings.music_gain());
        self.step_package(on_package, dt, self.settings.music_gain(), self.log);
    }
}

impl Backend {
    /// The sounds of `dir` read and loaded into the open output, with the time it took; `None`
    /// (the reason logged) when the sound table cannot be read.
    fn load_dir(dir: &Path) -> Option<Backend> {
        let t0 = web_time::Instant::now();
        match Backend::load(dir) {
            Ok(b) => {
                let (fx, tracks, ms) = (b.sfx.len(), b.table.backgrounds.len(), t0.elapsed().as_millis());
                razdor::diag!("audio: {fx} effects loaded in {ms} ms from {}, {tracks} music tracks, raw music at {} Hz", dir.display(), b.raw_rate);
                Some(b)
            }
            Err(e) => {
                razdor::diag!("{}: {e}; playing without sound", sound::SOUNDS_INI);
                None
            }
        }
    }

    /// Stops the sounds and drops the backend: its sounds are deleted from their output, so that
    /// output can be replaced.
    fn retire(mut self) {
        self.stop_music();
        self.map.stop_every();
        for s in self.sfx.values() {
            stop_sound(s);
        }
    }

    fn load(dir: &Path) -> Result<Backend, razdor::dt::DtError> {
        let table = sound::read_table(dir)?;
        let raw_rate = sound::raw_rate_from_env();
        let mut sfx = HashMap::new();
        for (key, file) in &table.effects {
            match sound::read_sound(dir, file, raw_rate) {
                Ok(pcm) => {
                    let at_rate = pcm.resampled(OUTPUT_RATE);
                    drop(pcm);
                    match load_now(&at_rate.to_wav()) {
                        Some(s) => {
                            sfx.insert(key.to_ascii_lowercase(), s);
                        }
                        None => razdor::diag!("{file}: cannot be played"),
                    }
                }
                Err(e) => razdor::diag!("{key}={file}: {e}"),
            }
        }
        let jukebox = Jukebox::new(|t| table.background(t).is_some());
        Ok(Backend { dir: dir.to_path_buf(), table, raw_rate, sfx, music: None, fading: Vec::new(), next_fade: jukebox::SCREEN_FADE, played: false, jukebox, bell: None, bell_failed: false, holiday_warned: false, pending: None, map: MapSounds::default() })
    }

    fn play_effect(&mut self, c: Cue, settings: &Settings, log: bool) {
        let key = c.key();
        let gain = settings.sfx_gain();
        // The main menu's hover sound (`Cue::MenuSelect` is only asked for there) is the holiday bell
        // while the look is on and its file is there; otherwise the install's sound.
        if c == Cue::MenuSelect && super::holiday::on() {
            if let Some(bell) = self.holiday_bell() {
                if gain > 0.0 {
                    stop_sound(bell);
                    play_sound(bell, PlaySoundParams { looped: false, volume: gain });
                }
                if log {
                    razdor::diag!("audio: holiday bell at {gain:.1}");
                }
                return;
            }
        }
        match self.sfx.get(&key.to_ascii_lowercase()) {
            Some(s) if gain > 0.0 => {
                // One buffer per sound, as the original's (engine.md §8): playing a sound that
                // is still playing restarts it instead of layering a second copy on top.
                stop_sound(s);
                play_sound(s, PlaySoundParams { looped: false, volume: gain });
                if log {
                    razdor::diag!("audio: sfx {key} ({}) at {gain:.1}", self.table.effect(&key).unwrap_or("?"));
                }
            }
            Some(_) if log => razdor::diag!("audio: sfx {key} muted"),
            None if log => razdor::diag!("audio: sfx {key} has no sound"),
            _ => {}
        }
    }

    /// The holiday bell, read on the first call that finds its file (`holiday_hover_file`); `None`
    /// when there is no file or it cannot be played (logged once).
    fn holiday_bell(&mut self) -> Option<&Sound> {
        if self.bell.is_none() && !self.bell_failed {
            let path = holiday_hover_file()?;
            let loaded = read_ogg_pcm(&path).map_err(|e| e.to_string()).and_then(|pcm| {
                let at_rate = pcm.resampled(OUTPUT_RATE);
                drop(pcm);
                load_now(&at_rate.to_wav()).ok_or_else(|| "cannot be played".to_string())
            });
            match loaded {
                Ok(sound) => self.bell = Some(sound),
                Err(e) => {
                    self.bell_failed = true;
                    razdor::diag!("holiday hover {}: {e}; the normal sound", path.display());
                }
            }
        }
        self.bell.as_ref()
    }

    /// Starts reading `track` (its `file`) on the music-load thread. `poll_pending` plays it when it
    /// lands; a later change drops it. The holiday file is picked here, on the UI thread.
    fn start_load(&mut self, track: &'static str, file: String, secs: f32) {
        let holiday_path = holiday_menu_file(track);
        let holiday = super::holiday::on();
        let from_file = holiday_path.is_some();
        let (tx, rx) = mpsc::channel();
        let (dir, raw_rate, job_file) = (self.dir.clone(), self.raw_rate, file.clone());
        let job = move || {
            // The guard names the track (a file name, no secret) for the job log.
            let _job = razdor::jobs::begin(razdor::jobs::Job::Music, track);
            let (read, holiday) = read_track_pcm(&dir, &job_file, raw_rate, holiday_path.as_deref());
            // The receiver is gone when the load was dropped: nothing to do then.
            // The decode runs here too: the UI thread only makes the sound (`land`).
            let result = wav_of(read).and_then(|(wav, len)| output::decode(&wav).map(|d| (d, len)).ok_or_else(|| ("cannot be played".to_string(), false)));
            let _ = tx.send(Loaded { result, holiday });
        };
        if let Err(e) = std::thread::Builder::new().name("music-load".into()).spawn(job) {
            // The job was dropped with the sender: the poll reads that as "cannot be played".
            razdor::diag!("music-load thread: {e}");
        }
        self.pending = Some(Pending { track, file, secs, holiday, from_file, started: web_time::Instant::now(), rx });
    }

    /// Plays the pending load if it has landed. Nothing is played for a load that was dropped.
    fn poll_pending(&mut self, gain: f32, log: bool) {
        let Some(p) = self.pending.take() else { return };
        let Some(loaded) = received(p.rx.try_recv()) else {
            self.pending = Some(p);
            return;
        };
        if let Some(msg) = first_warning(&mut self.holiday_warned, loaded.holiday) {
            razdor::diag!("{msg}");
        }
        self.land(p, loaded.result, gain, log);
    }

    /// Plays a track read on the music-load thread: the same as the old decode-then-play path.
    fn land(&mut self, p: Pending, result: Result<(output::Decoded, f64), (String, bool)>, gain: f32, log: bool) {
        let track = p.track;
        let loaded = result.and_then(|(d, len)| load_decoded(d).map(|s| (s, len)).ok_or_else(|| ("cannot be played".to_string(), false)));
        match loaded {
            Ok((sound, len)) => {
                let now = crate::ui::clock::now();
                let fade = if self.played { Fade::fade_in(p.secs) } else { Fade::FULL };
                let volume = fade.level() * gain;
                play_sound(&sound, PlaySoundParams { looped: false, volume });
                self.played = true;
                self.music = Some(Track { track, sound, fade, start: now, secs: len, volume, holiday: p.holiday, file: p.from_file });
                self.jukebox.started(track, now, len);
                if log {
                    razdor::diag!("audio: music {track} ({}, {len:.1} s, decoded in {} ms) at {gain:.1}, fading in over {:.1} s", p.file, p.started.elapsed().as_millis(), p.secs);
                }
            }
            Err((e, false)) => {
                razdor::diag!("{track}={}: {e}", p.file);
                self.jukebox.failed(track);
            }
            Err((e, true)) => {
                let wait = self.jukebox.retry_later(track, crate::ui::clock::now());
                razdor::diag!("{track}={}: {e} (will retry in {wait:.0} s)", p.file);
            }
        }
    }

    /// Stops every track at once (the app is quitting). A pending load is dropped.
    fn stop_music(&mut self) {
        self.pending = None;
        for t in self.music.take().into_iter().chain(self.fading.drain(..)) {
            stop_sound(&t.sound);
        }
    }

    /// The jukebox's track starts fading out over `secs`.
    fn fade_out(&mut self, secs: f32) {
        if let Some(mut t) = self.music.take() {
            t.fade = t.fade.toward(0.0, secs);
            self.fading.push(t);
        }
    }

    /// Moves the fades on by `dt` seconds at the music volume `gain`; faded-out tracks stop.
    fn fade(&mut self, dt: f32, gain: f32) {
        for t in self.music.iter_mut().chain(self.fading.iter_mut()) {
            t.fade.step(dt);
            t.set_volume(gain);
        }
        self.fading.retain(|t| {
            if t.fade.silent() {
                stop_sound(&t.sound);
            }
            !t.fade.silent()
        });
    }

    fn apply(&mut self, change: Option<Change>, log: bool) {
        // Any change makes a pending load's result unwanted, the same track again included.
        if !keeps_pending(change) {
            self.pending = None;
        }
        let Some(change) = change else { return };
        let now = crate::ui::clock::now();
        // A looping track that came to its end starts again where its fade is.
        if let (Change::Play(track), Some(t)) = (change, self.music.as_mut()) {
            if t.same_source(track) {
                stop_sound(&t.sound);
                play_sound(&t.sound, PlaySoundParams { looped: false, volume: t.volume });
                t.start = now;
                self.jukebox.started(track, now, t.secs);
                if log {
                    razdor::diag!("audio: music {track} again");
                }
                return;
            }
        }
        let secs = std::mem::replace(&mut self.next_fade, jukebox::SCREEN_FADE);
        self.fade_out(secs);
        match change {
            Change::Stop => {
                if log {
                    razdor::diag!("audio: music fades out over {secs:.1} s");
                }
            }
            // A track still fading out comes back from the level it has reached.
            Change::Play(track) if self.fading.iter().any(|t| t.same_source(track)) => {
                let k = self.fading.iter().position(|t| t.same_source(track)).unwrap_or_default();
                let mut t = self.fading.remove(k);
                t.fade = t.fade.toward(1.0, secs);
                self.jukebox.started(track, t.start, t.secs);
                self.music = Some(t);
                if log {
                    razdor::diag!("audio: music {track} fades back in over {secs:.1} s");
                }
            }
            Change::Play(track) => {
                let file = self.table.background(track).unwrap_or_default().to_string();
                self.start_load(track, file, secs);
            }
        }
    }
}

/// Whether a music file that could not be read may be read later. Only an I/O error is: after
/// the app sat in the background, Android's shared storage can be briefly unavailable, and a
/// folder listing can fail; a missing file reads the same way, and a retry is cheap. A file that
/// is there but is malformed or in a format Razdor does not play (`DtError::Sound`,
/// `BadMagic`, and the rest) fails the same way every time, so it is not retried.
fn transient(e: &DtError) -> bool {
    matches!(e, DtError::Io { .. })
}

/// Whether a pending load survives `change` (the mood's, from the jukebox): only no change at
/// all keeps it.
fn keeps_pending(change: Option<Change>) -> bool {
    change.is_none()
}

/// Reads a music track on the music-load thread (owned inputs only): the holiday file at
/// `holiday` when it reads, else the install's `file` in `dir`. A holiday file that cannot be read
/// comes back as its message, for the caller to log once.
fn read_track_pcm(dir: &Path, file: &str, raw_rate: u32, holiday: Option<&Path>) -> (Result<Pcm, DtError>, Option<String>) {
    let mut holiday_err = None;
    if let Some(path) = holiday {
        match read_ogg_pcm(path) {
            Ok(pcm) => return (Ok(pcm), None),
            Err(e) => holiday_err = Some(format!("holiday menu music {}: {e}; the install's track", path.display())),
        }
    }
    (sound::read_sound(dir, file, raw_rate), holiday_err)
}

/// A read track as the WAV at the output rate and its length in seconds; a failed read as
/// `apply` logs it, with whether a retry may help.
fn wav_of(read: Result<Pcm, DtError>) -> Result<(Vec<u8>, f64), (String, bool)> {
    match read {
        Ok(pcm) => {
            let secs = pcm.duration();
            let at_rate = pcm.resampled(OUTPUT_RATE);
            drop(pcm);
            Ok((at_rate.to_wav(), secs))
        }
        Err(e) => Err((e.to_string(), transient(&e))),
    }
}

/// The landed load, or `None` while it is still being read. A worker that stopped without a
/// result counts as a file that cannot be played.
fn received(r: Result<Loaded, mpsc::TryRecvError>) -> Option<Loaded> {
    match r {
        Ok(l) => Some(l),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Loaded { result: Err(("cannot be played".to_string(), false)), holiday: None }),
    }
}

/// The holiday file's read error to log now: only the first one of the run.
fn first_warning(warned: &mut bool, msg: Option<String>) -> Option<String> {
    let msg = msg?;
    if *warned {
        return None;
    }
    *warned = true;
    Some(msg)
}

/// The file that plays instead of a track's own, if any: the holiday look's menu music on the
/// main menu theme, when the look is on and its file is there. Pure: the caller checks the file.
pub fn menu_override(track: &str, holiday_on: bool, file_ok: bool, path: &Path) -> Option<PathBuf> {
    (track == jukebox::MENU && holiday_on && file_ok).then(|| path.to_path_buf())
}

/// The holiday file to play: the env override's path (`RAZDOR_HOLIDAY_MUSIC`, `RAZDOR_HOLIDAY_HOVER`)
/// when it is set, else the hub's `hub` path; `None` unless that file is there (`is_file`). Pure: the
/// caller reads the env and the hub folder.
pub fn holiday_source(env: Option<&str>, hub: Option<PathBuf>, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let path = match env.filter(|p| !p.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => hub,
    };
    path.filter(|p| is_file(p))
}

/// The holiday look's menu music for `track`, when the look is on and its file is there.
fn holiday_menu_file(track: &str) -> Option<PathBuf> {
    if !super::holiday::on() {
        return None;
    }
    let env = std::env::var("RAZDOR_HOLIDAY_MUSIC").ok();
    let hub = razdor::hub::local_dir().map(|local| razdor::hub::holiday_music_path(&local));
    let src = holiday_source(env.as_deref(), hub, |p| p.is_file())?;
    menu_override(track, true, true, &src)
}

/// The holiday look's bell file, when there is one (`RAZDOR_HOLIDAY_HOVER`, else the hub's).
fn holiday_hover_file() -> Option<PathBuf> {
    let env = std::env::var("RAZDOR_HOLIDAY_HOVER").ok();
    let hub = razdor::hub::local_dir().map(|local| razdor::hub::holiday_hover_path(&local));
    holiday_source(env.as_deref(), hub, |p| p.is_file())
}

/// An Ogg Vorbis file as PCM (the holiday look's files; the install's own are `Sounds/*.ogg` the same way).
fn read_ogg_pcm(path: &Path) -> Result<Pcm, DtError> {
    let bytes = std::fs::read(path).map_err(|source| DtError::Io { path: path.to_path_buf(), source })?;
    sound::parse_ogg(&bytes)
}

// The beta's function 25 (0x48b59c0, 0x48a90b9): the sounds and music a map plays beside its own.

/// A map sound the rules asked for: the file's number beside the map (`None`: stop), the play
/// mode 0..=3 and the volume in percent. Queued per frame like [`cue`]; [`Audio::frame`] drains
/// them, so the rules know nothing of sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundRequest {
    pub file: Option<u32>,
    pub mode: u8,
    pub volume: u8,
}

local! {
    static SOUND_REQUESTS: RefCell<Vec<SoundRequest>> = const { RefCell::new(Vec::new()) };
}

/// The beta's function 25 asks for a map sound: `file` is the number beside the map's folder
/// (`None` stops this function's sounds), `mode` 0..=3 (any other: 0), `volume` percent (0 or
/// above 100: 100).
pub fn map_sound(file: Option<u32>, mode: u8, volume: u8) {
    SOUND_REQUESTS.with(|r| r.borrow_mut().push(SoundRequest { file, mode, volume }));
}

fn take_sound_requests() -> Vec<SoundRequest> {
    SOUND_REQUESTS.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// Which of the two output slots a request plays in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SoundSlot {
    /// Stop the slot.
    Stop,
    /// The single sound: once, then nothing.
    Single,
    /// The looped sound: until the function stops it or the map ends.
    Looped,
}

/// What a [`SoundRequest`] does, as a pure function of the mode and the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SoundAction {
    slot: SoundSlot,
    /// The mode is 1: the map music and the looped sound pause while this single plays.
    pauses: bool,
    /// The mode is 2: the looped sound plays instead of the map music.
    takes_music: bool,
    /// The volume in percent, 0 or above 100 as 100.
    volume: u8,
}

/// What a request does: mode 0 (and any other) plays the file once with the map music on,
/// mode 1 once while the map music and the looped sound pause, mode 2 looped instead of the map
/// music, mode 3 looped with the map music on. No file stops both slots.
fn sound_action(req: SoundRequest) -> SoundAction {
    let volume = if req.volume == 0 || req.volume > 100 { 100 } else { req.volume };
    if req.file.is_none() {
        return SoundAction { slot: SoundSlot::Stop, pauses: false, takes_music: false, volume: 100 };
    }
    match req.mode {
        1 => SoundAction { slot: SoundSlot::Single, pauses: true, takes_music: false, volume },
        2 => SoundAction { slot: SoundSlot::Looped, pauses: false, takes_music: true, volume },
        3 => SoundAction { slot: SoundSlot::Looped, pauses: false, takes_music: false, volume },
        _ => SoundAction { slot: SoundSlot::Single, pauses: false, takes_music: false, volume },
    }
}

/// The folder of the map `stem` among the install's maps (`Maps_Rus/<map's name>`, the name
/// compared ignoring case, like the install's own lookups). `None` when the folder is missing or
/// the name is a path: the name can come from another player's save, so only a plain file name is
/// looked up, never a path. Shared by the map sounds (function 25) and the map's GIF (function
/// 26).
pub(super) fn map_folder(dir: &Path, stem: &str) -> Option<PathBuf> {
    let mut parts = Path::new(stem).components();
    let plain = matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None));
    if !plain || stem.contains(['/', '\\', ':']) {
        return None;
    }
    razdor::dt::install::find_path(dir, &format!("{}/{stem}", razdor::dt::install::MAPS_DIR)).ok()
}

/// The file of map sound `n` beside the map: `Maps_Rus/<map's name>/N.mp3`, else `N.wav`, else
/// `N.raw`. `None` when the folder or the file is missing: the function's sound is silence.
fn map_sound_file(dir: &Path, stem: &str, n: u32) -> Option<PathBuf> {
    let folder = map_folder(dir, stem)?;
    for ext in ["mp3", "wav", "raw"] {
        let path = folder.join(format!("{n}.{ext}"));
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// The longest map sound, in seconds, and the biggest file read: maps come from other players. A
/// longer sound is cut there, a bigger file is an error.
const MAP_SOUND_SECS: usize = PACKAGE_TRACK_SECS as usize;
const MAP_SOUND_BYTES: u64 = 256 << 20;

/// The rate of the headerless `.raw` map sounds.
const MAP_RAW_RATE: u32 = 22050;

/// The mp3's samples as interleaved 16-bit PCM at its own rate. Runs on the music-load thread;
/// a file that cannot be read or decoded is an error, and the caller logs it and plays silence.
#[cfg(feature = "audio")]
fn mp3_pcm(bytes: &[u8]) -> Result<Pcm, String> {
    use symphonia::core::audio::{SampleBuffer, SignalSpec};
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let mut hint = Hint::new();
    hint.with_extension("mp3");
    // The stream owns its bytes: the reader's `&[u8]` cannot live as a `'static` media source.
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), MediaSourceStreamOptions::default());
    let mut probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|e| format!("not a readable mp3: {e}"))?;
    let track = probed.format.default_track().ok_or_else(|| "no track".to_string())?;
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| format!("cannot decode the mp3: {e}"))?;
    let mut data: Vec<u8> = Vec::new();
    let mut spec: Option<SignalSpec> = None;
    loop {
        // A map sound is read from its beginning to its end: any error of the reader ends it, and
        // an undecodable packet is dropped; the next one may still decode.
        let Ok(packet) = probed.format.next_packet() else { break };
        let Ok(decoded) = decoder.decode(&packet) else { continue };
        // The buffer's shape and length are read before the copy moves it.
        let spec_here = *decoded.spec();
        if spec.is_some_and(|s| s != spec_here) {
            continue;
        }
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let mut buf = SampleBuffer::<i16>::new(frames as u64, spec_here);
        buf.copy_interleaved_ref(decoded);
        for sample in buf.samples() {
            data.extend_from_slice(&sample.to_le_bytes());
        }
        spec = Some(spec_here);
        if data.len() >= MAP_SOUND_SECS * spec_here.rate as usize * spec_here.channels.count() * 2 {
            break;
        }
    }
    let Some(spec) = spec else { return Err("no audio".to_string()) };
    Ok(Pcm { rate: spec.rate, channels: spec.channels.count() as u16, bits: 16, data })
}

/// Without the audio feature there is no decoder and no card: an mp3 is an error, and the
/// caller logs it and plays silence, as for a file it cannot read.
#[cfg(not(feature = "audio"))]
fn mp3_pcm(_bytes: &[u8]) -> Result<Pcm, String> {
    Err("no audio".to_string())
}

/// A map sound within its limits: an odd shape is an error, more than [`MAP_SOUND_SECS`] is cut.
fn cut_map_sound(mut pcm: Pcm) -> Result<Pcm, String> {
    if !(4000..=192_000).contains(&pcm.rate) || !(1..=2).contains(&pcm.channels) {
        return Err(format!("{} Hz, {} channels: not a sound to play", pcm.rate, pcm.channels));
    }
    pcm.data.truncate(MAP_SOUND_SECS * pcm.rate as usize * pcm.channels as usize * (pcm.bits as usize / 8));
    Ok(pcm)
}

/// Reads a map sound file on the music-load thread (owned inputs only): `.mp3` decodes with
/// symphonia, `.wav` parses, anything else is headerless 16-bit mono at [`MAP_RAW_RATE`]. The
/// samples go to the output's rate as a WAV, ready to decode for the output.
fn decode_map_sound(path: &Path) -> Result<(output::Decoded, f64), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAP_SOUND_BYTES {
        return Err(format!("too big: {} MB", size >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    let pcm = cut_map_sound(match ext.as_deref() {
        Some("mp3") => mp3_pcm(&bytes)?,
        Some("wav") => sound::parse_wav(&bytes).map_err(|e| e.to_string())?,
        _ => Pcm::from_raw(&bytes, MAP_RAW_RATE),
    })?;
    drop(bytes);
    let len = pcm.duration();
    let at_rate = pcm.resampled(OUTPUT_RATE);
    drop(pcm);
    let wav = at_rate.to_wav();
    drop(at_rate);
    output::decode(&wav).map(|d| (d, len)).ok_or_else(|| "cannot be played".to_string())
}

/// A map sound made for the output: the sound, when a single one ends, the volume it was asked
/// for (percent) and the one last applied.
struct MapSound {
    sound: Sound,
    ends: f64,
    volume: u8,
    applied: f32,
}

/// Which slot a pending map sound load is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoadSlot {
    /// A single sound of mode 0 or 1.
    Single(u8),
    /// The looped sound; the `bool`: whether it plays instead of the map music (mode 2).
    Looped(bool),
    /// The battle music.
    Battle,
}

/// A map sound being read on the music-load thread, not yet played.
struct MapLoad {
    path: PathBuf,
    slot: LoadSlot,
    volume: u8,
    rx: mpsc::Receiver<Result<(output::Decoded, f64), String>>,
}

/// The beta's function 25's sounds of the map being played: one looped and one single at a time,
/// the battle music, and what they do to the map music. A new sound replaces its own kind. The
/// output cannot pause a sound, so a looped sound that has to wait runs on unheard.
#[derive(Default)]
struct MapSounds {
    /// The map file's name without extension (`None`: no map, no folder, no sounds).
    stem: Option<String>,
    /// The single sound, with its mode.
    single: Option<(MapSound, u8)>,
    /// The looped sound, with whether it takes the map music (mode 2).
    looped: Option<(MapSound, bool)>,
    /// The battle music (loops until [`MapSounds::battle_over`]).
    battle: Option<MapSound>,
    /// The battle under way plays the game's own theme (file −1), over a looped sound too.
    battle_theme: bool,
    /// The sounds being read, not yet played: one of a kind at most.
    loading: Vec<MapLoad>,
}

impl MapSounds {
    /// The map changed: a different map stops the old one's sounds.
    fn set_stem(&mut self, stem: Option<String>) {
        if self.stem == stem {
            return;
        }
        self.stem = stem;
        self.stop_every();
    }

    /// A request from the rules: the file beside the map, or silence when the folder or the file
    /// is missing.
    fn request(&mut self, dir: &Path, req: SoundRequest) {
        let action = sound_action(req);
        let slot = match action.slot {
            SoundSlot::Stop => return self.stop_all(),
            SoundSlot::Single => LoadSlot::Single(u8::from(action.pauses)),
            SoundSlot::Looped => LoadSlot::Looped(action.takes_music),
        };
        let Some(stem) = self.stem.as_deref() else { return };
        let Some(path) = map_sound_file(dir, stem, req.file.unwrap_or(0)) else { return };
        self.start_load(path, slot, action.volume);
    }

    /// The battle's music: the first of `tracks` that is the game's own theme (−1) or whose file
    /// is there.
    fn battle_started(&mut self, dir: &Path, tracks: &[(i16, i16)]) {
        self.battle_over();
        for &(file, volume) in tracks {
            if file == -1 {
                self.battle_theme = true;
                return;
            }
            let path = self.stem.as_deref().zip(u32::try_from(file).ok()).and_then(|(stem, n)| map_sound_file(dir, stem, n));
            if let Some(path) = path {
                self.start_load(path, LoadSlot::Battle, volume.clamp(1, 100) as u8);
                return;
            }
        }
    }

    /// The battle ended: its music stops, one still being read is dropped.
    fn battle_over(&mut self) {
        if let Some(b) = self.battle.take() {
            stop_sound(&b.sound);
        }
        self.battle_theme = false;
        self.loading.retain(|l| l.slot != LoadSlot::Battle);
    }

    /// Stops the looped and the single sound and their loads (the rules' stop); the battle music
    /// is left to [`MapSounds::battle_over`].
    fn stop_all(&mut self) {
        if let Some((s, _)) = self.single.take() {
            stop_sound(&s.sound);
        }
        if let Some((s, _)) = self.looped.take() {
            stop_sound(&s.sound);
        }
        self.loading.retain(|l| l.slot == LoadSlot::Battle);
    }

    /// Stops everything this function started, with its loads: the map is left or a game loaded.
    fn stop_every(&mut self) {
        self.stop_all();
        self.battle_over();
    }

    /// Starts reading `path` for `slot` on the music-load thread. A load of the same kind on the
    /// way is dropped: the new sound replaces it.
    fn start_load(&mut self, path: PathBuf, slot: LoadSlot, volume: u8) {
        self.loading.retain(|l| std::mem::discriminant(&l.slot) != std::mem::discriminant(&slot));
        let (tx, rx) = mpsc::channel();
        let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "map sound".into());
        let job_path = path.clone();
        let job = move || {
            // The guard names the file (no secret) for the job log.
            let _job = razdor::jobs::begin(razdor::jobs::Job::Music, &name);
            // The receiver is gone when the load was dropped: nothing to do then.
            let _ = tx.send(decode_map_sound(&job_path));
        };
        if let Err(e) = std::thread::Builder::new().name("music-load".into()).spawn(job) {
            // The job was dropped with the sender: the poll reads that as "cannot be read".
            razdor::diag!("music-load thread: {e}");
        }
        self.loading.push(MapLoad { path, slot, volume, rx });
    }

    /// Plays the loads that have landed. A file that is there but broken is silence and a line in
    /// the log; a missing folder or file never gets here ([`MapSounds::request`]).
    fn poll(&mut self, gain: f32, log: bool) {
        for l in std::mem::take(&mut self.loading) {
            match l.rx.try_recv() {
                Ok(loaded) => self.land(l, loaded, gain, log),
                Err(mpsc::TryRecvError::Empty) => self.loading.push(l),
                Err(mpsc::TryRecvError::Disconnected) => razdor::diag!("{}: cannot be read", l.path.display()),
            }
        }
    }

    fn land(&mut self, l: MapLoad, loaded: Result<(output::Decoded, f64), String>, gain: f32, log: bool) {
        let made = loaded.and_then(|(d, secs)| load_decoded(d).map(|sound| (sound, secs)).ok_or_else(|| "cannot be played".to_string()));
        let (sound, secs) = match made {
            Ok(v) => v,
            Err(e) => {
                razdor::diag!("{}: {e}", l.path.display());
                return;
            }
        };
        let volume = match l.slot {
            LoadSlot::Looped(takes_music) if self.loop_waits(takes_music) => 0.0,
            _ => map_volume(gain, l.volume),
        };
        if log {
            razdor::diag!("audio: map sound {} at {volume:.2}", l.path.display());
        }
        play_sound(&sound, PlaySoundParams { looped: !matches!(l.slot, LoadSlot::Single(_)), volume });
        let new = MapSound { sound, ends: crate::ui::clock::now() + secs, volume: l.volume, applied: volume };
        let old = match l.slot {
            LoadSlot::Single(mode) => self.single.replace((new, mode)).map(|s| s.0),
            LoadSlot::Looped(takes_music) => self.looped.replace((new, takes_music)).map(|s| s.0),
            LoadSlot::Battle => self.battle.replace(new),
        };
        if let Some(s) = old {
            stop_sound(&s.sound);
        }
    }

    /// Moves the function's sounds on: a single that has run its length is over, and every
    /// sound's volume follows the slider, the looped one's what it waits for too.
    fn step(&mut self, gain: f32) {
        let now = crate::ui::clock::now();
        if self.single.as_ref().is_some_and(|(s, _)| s.ends <= now) {
            self.single = None;
        }
        let looped = if self.looped.as_ref().is_some_and(|(_, takes)| self.loop_waits(*takes)) { 0.0 } else { gain };
        let sounds = self.single.iter_mut().map(|(s, _)| (s, gain)).chain(self.looped.iter_mut().map(|(s, _)| (s, looped))).chain(self.battle.iter_mut().map(|s| (s, gain)));
        for (s, gain) in sounds {
            let volume = map_volume(gain, s.volume);
            if volume != s.applied {
                set_sound_volume(&s.sound, volume);
                s.applied = volume;
            }
        }
    }

    /// The battle has its own music, playing or still being read.
    fn battle_has_music(&self) -> bool {
        self.battle.is_some() || self.loading.iter().any(|l| l.slot == LoadSlot::Battle)
    }

    /// A looped sound is not heard: a mode 1 single plays, or the battle has music of its own. The
    /// game's theme asked for (file −1) silences only a mode 2 one (`takes_music`), a mode 3 one
    /// plays on with it (0x48b4fc2).
    fn loop_waits(&self, takes_music: bool) -> bool {
        self.single.as_ref().is_some_and(|(_, mode)| *mode == 1) || (self.battle_theme && takes_music) || self.battle_has_music()
    }

    /// Whether the game's own map music or battle theme yields to this function's sounds: to a
    /// mode 1 single, to the battle's music, and to a mode 2 looped sound that is heard.
    fn music_taken(&self) -> bool {
        self.single.as_ref().is_some_and(|(_, mode)| *mode == 1)
            || self.battle_has_music()
            || (!self.battle_theme && self.looped.as_ref().is_some_and(|(_, takes)| *takes))
    }
}

/// The volume of a map sound: the sound-effects slider's gain times the percent it was asked for.
fn map_volume(gain: f32, percent: u8) -> f32 {
    gain * percent as f32 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_holiday_menu_track_replaces_only_the_menu_and_only_when_on_and_present() {
        let p = Path::new("/x/hub/holiday/menu.ogg");
        assert_eq!(menu_override(jukebox::MENU, true, true, p), Some(p.to_path_buf()));
        assert_eq!(menu_override(jukebox::MENU, false, true, p), None, "the look is off");
        assert_eq!(menu_override(jukebox::MENU, true, false, p), None, "the file is missing");
        assert_eq!(menu_override(jukebox::MAP[0], true, true, p), None, "a map track keeps its own music");
    }

    #[test]
    fn the_holiday_file_is_the_env_override_else_the_hub_one_and_only_when_it_is_there() {
        let hub = Some(PathBuf::from("/hub/holiday/menu.ogg"));
        let there = |_: &Path| true;
        assert_eq!(holiday_source(Some("/t/x.ogg"), hub.clone(), there), Some(PathBuf::from("/t/x.ogg")), "the override wins");
        assert_eq!(holiday_source(Some(""), hub.clone(), there), hub, "an empty override is no override");
        assert_eq!(holiday_source(None, hub.clone(), there), hub, "the hub's file");
        assert_eq!(holiday_source(None, None, there), None, "no hub folder");
        assert_eq!(holiday_source(None, hub.clone(), |_| false), None, "the hub's file is missing");
        assert_eq!(holiday_source(Some("/t/gone.ogg"), hub, |p| p != Path::new("/t/gone.ogg")), None, "a missing override is not replaced by the hub's file");
    }

    /// A saved file's settings after `clamped` and `migrated`, as `load` reads them.
    fn read_back(json: &str) -> (Settings, bool) {
        serde_json::from_str::<Settings>(json).unwrap().clamped().migrated()
    }

    #[test]
    fn a_file_saved_before_the_layout_defaults_is_reset_once() {
        let (s, migrated) = read_back(r#"{"ui_scale": 2.0, "text_size": 1.0, "large_windows": false}"#);
        assert!(migrated);
        assert_eq!(s.ui_scale, 0.0, "the interface scale goes back to Auto");
        assert_eq!(s.text_size, super::super::display::default_text_size());
        assert_eq!(s.large_windows, super::super::display::default_large_windows());
        assert_eq!(s.layout_version, LAYOUT_VERSION);
    }

    #[test]
    fn a_walking_speed_above_100_survives_loading() {
        let kept = Settings { walk_speed: Some(180.0), ..Settings::default() }.clamped();
        assert_eq!(kept.walk_speed, Some(180.0));
        let capped = Settings { walk_speed: Some(250.0), ..Settings::default() }.clamped();
        assert_eq!(capped.walk_speed, Some(200.0));
    }

    #[test]
    fn a_current_file_keeps_its_layout_settings() {
        let (s, migrated) = read_back(r#"{"ui_scale": 1.5, "text_size": 1.5, "large_windows": true, "layout_version": 1}"#);
        assert!(!migrated);
        assert_eq!((s.ui_scale, s.text_size, s.large_windows), (1.5, 1.5, true));
    }

    #[test]
    fn an_empty_file_is_migrated_to_the_current_version() {
        let (s, migrated) = read_back("{}");
        assert!(migrated, "a file without the version is older");
        assert_eq!(s.layout_version, 1);
    }

    #[test]
    fn a_bad_text_size_goes_to_the_default() {
        let (s, _) = read_back(r#"{"text_size": 0.3, "layout_version": 1}"#);
        assert_eq!(s.text_size, super::super::display::default_text_size());
    }

    #[test]
    fn the_sounds_are_read_again_only_for_another_folder() {
        let base = Path::new("/games/DiscordTimes");
        let mod_folder = Path::new("/hub/mods/x/game");
        assert!(needs_load(None, Some(base)), "an install found after the start is read");
        assert!(!needs_load(Some(base), Some(base)), "the same folder keeps its music playing");
        assert!(needs_load(Some(base), Some(mod_folder)), "a switched install is read");
        assert!(needs_load(Some(base), None), "no install drops the sounds");
        assert!(!needs_load(None, None), "no install and nothing loaded: nothing to do");
    }

    #[test]
    fn cue_keys_match_the_ini() {
        assert_eq!(Cue::Item(ArtefactType::BlowWeapon).key(), "Item-BlowWeapon");
        assert_eq!(Cue::Item(ArtefactType::Potion).key(), "Item-Potion");
        assert_eq!(Cue::Cannon.key(), "Battle-Strike");
        let chords: Vec<String> = (0..3).map(|k| Cue::Event(k).key()).collect();
        assert_eq!(chords, ["Global-Event-1", "Global-Event-2", "Global-Event-3"]);
    }

    #[test]
    fn cues_are_played_once_per_frame() {
        cue(Cue::Button);
        cue(Cue::Panel);
        cue(Cue::Button);
        assert_eq!(take_cues(), [Cue::Button, Cue::Panel]);
        assert!(take_cues().is_empty());
    }

    /// The hire's second `Item-Gold` waits while the button is held and comes once, at the
    /// release (a press and release in one frame give one play: the restart is at once).
    #[test]
    fn a_release_cue_waits_for_the_button_to_go_up() {
        let mut waiting = Some(Cue::Gold);
        assert_eq!(released_cue(&mut waiting, true), None);
        assert_eq!(released_cue(&mut waiting, true), None);
        assert_eq!(released_cue(&mut waiting, false), Some(Cue::Gold));
        assert_eq!(released_cue(&mut waiting, false), None);
        cue(Cue::Gold);
        cue(Cue::Gold);
        assert_eq!(take_cues(), [Cue::Gold]);
    }

    #[test]
    fn volume_steps_and_settings_file() {
        let mut s = Settings::default();
        s.step_music(50);
        assert!((s.music_volume - 1.0).abs() < 1e-6);
        s.step_music(-33);
        assert!((s.music_volume - 0.67).abs() < 1e-6);
        s.step_music(-1);
        assert!((s.music_volume - 0.66).abs() < 1e-6);
        s.step_sfx(-100);
        assert_eq!(s.sfx_volume, 0.0);
        s.music_muted = true;
        s.show_fps = true;
        s.expert_ai = Some(true);
        assert_eq!(s.music_gain(), 0.0);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        // Missing fields take the defaults; out-of-range volumes are clamped.
        let partial: Settings = serde_json::from_str(r#"{"music_volume": 3.0}"#).unwrap();
        // (A file without `layout_version` reads 0: `load` migrates it, `clamped` does not.)
        assert_eq!(partial.clone().clamped(), Settings { music_volume: 1.0, layout_version: 0, ..Settings::default() });
        // The army's arrangement: both (the default) unless the file says otherwise.
        use crate::ui::unit_drag::Controls::Both;
        assert_eq!(partial.formation_controls, Both);
    }

    /// «Расстановка армии»: a file's own values load as their choice, the key round-trips, and
    /// the value from before the three choices («original», presses with dragging on top) loads
    /// as «Оба», its matching choice.
    #[test]
    fn the_army_arrangement_setting_round_trips_and_old_values_load() {
        use crate::ui::unit_drag::Controls::{Both, Clicks, Drag};
        for (value, want) in [("clicks", Clicks), ("drag", Drag), ("both", Both), ("original", Both)] {
            let file = format!(r#"{{"formation_controls": "{value}", "music_volume": 0.5}}"#);
            let s: Settings = serde_json::from_str(&file).expect("a settings file must parse");
            assert_eq!(s.formation_controls, want, "{value}");
            assert_eq!(s.music_volume, 0.5);
        }
        let s = Settings { formation_controls: Clicks, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.formation_controls, Clicks);
        assert!(serde_json::to_string(&s).unwrap().contains(r#""formation_controls":"clicks""#));
    }

    /// «Опыт при повышении» is off by default, the original's reset (backlog 1529): a settings
    /// file without the key reads so, and the key round-trips when it is on.
    #[test]
    fn the_promotion_xp_setting_defaults_to_the_original() {
        let old: Settings = serde_json::from_str("{}").expect("an old settings file must load");
        assert!(!old.keep_xp_on_promotion && !Settings::default().keep_xp_on_promotion);
        let on: Settings = serde_json::from_str(r#"{"keep_xp_on_promotion": true}"#).unwrap();
        assert!(on.keep_xp_on_promotion);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.keep_xp_on_promotion);
    }

    /// The passing options «Шаг на дружественный отряд» and «Отряды на мостах» are gone (backlog
    /// 1530): an old settings file that still has their keys loads, the keys ignored, and the
    /// original's rules hold (`Game` has no such flags; noclip is the way past).
    #[test]
    fn the_removed_passing_options_are_ignored_on_load() {
        let file = r#"{"friends_let_pass": true, "pass_on_bridges": true, "music_volume": 0.3}"#;
        let s: Settings = serde_json::from_str(file).expect("an old settings file must still load");
        assert_eq!(s.music_volume, 0.3);
        assert!(!serde_json::to_string(&s).unwrap().contains("friends_let_pass"));
    }

    /// «Сила ИИ в бою» and the improved AI's checkbox (`OptValue9`) stay in step: «Максимум»
    /// keeps the checkbox on, unticking it ends «Максимум».
    #[test]
    fn the_ai_strength_follows_the_improved_ai_checkbox() {
        use crate::ui::main_menu::{ai_strength, expert_ai, set_ai_strength, AiStrength};
        let mut s = Settings { expert_ai: Some(false), ..Settings::default() };
        assert_eq!(ai_strength(&s), AiStrength::Original);
        for want in [AiStrength::Improved, AiStrength::Max, AiStrength::Original] {
            let next = ai_strength(&s).next();
            set_ai_strength(&mut s, next);
            assert_eq!(ai_strength(&s), want);
            assert_eq!(expert_ai(&s), want != AiStrength::Original);
        }
        set_ai_strength(&mut s, AiStrength::Max);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(ai_strength(&back), AiStrength::Max);
        set_ai_strength(&mut s, AiStrength::Original);
        assert!(!s.max_ai && s.expert_ai == Some(false));
        let old: Settings = serde_json::from_str(r#"{"expert_ai": true}"#).unwrap();
        assert_eq!(ai_strength(&old), AiStrength::Improved, "an older file: no «Максимум»");
    }

    /// #19: a battle restored from a save (a pending foe, the battle's «Рестарт») is fought
    /// by the AI the settings choose, as the battle itself was; the save keeps no AI level.
    #[test]
    fn a_restored_battle_follows_the_ai_strength() {
        use crate::ui::main_menu::{follow_settings, set_ai_strength, AiStrength};
        use razdor::rules::content::{Content, HeroClass};
        use razdor::rules::game::{Foe, Game};
        use razdor::rules::save::{self, SaveKind};
        use std::sync::Arc;
        let demo = Arc::new(Content::builtin());
        let mut s = Settings::default();
        set_ai_strength(&mut s, AiStrength::Max);
        let mut g = Game::new(demo.clone(), HeroClass::Knight);
        follow_settings(&s, &mut g);
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        assert!(g.start_battle().max_ai(), "the battle as first fought");
        let meta = save::meta_of(&g, SaveKind::Auto, "battle").unwrap();
        let bytes = save::encode(&meta, &g).unwrap();
        let (meta, game) = save::decode(&bytes).unwrap();
        let mut restored = save::restore(&meta, game, demo, None).unwrap();
        assert!(!restored.max_ai && !restored.improved_ai, "the save keeps no AI level");
        follow_settings(&s, &mut restored);
        assert!(restored.improved_ai && restored.max_ai);
        assert!(restored.start_battle().max_ai(), "its «Рестарт» is fought by the same AI");
    }

    #[test]
    fn an_old_settings_file_with_the_retired_benching_key_still_loads() {
        // «Отключение бойцов» is gone (2026-11-15: sitting out is normal play); its key is ignored.
        let old: Settings = serde_json::from_str(r#"{"allow_unit_benching": true, "music_volume": 0.3}"#).unwrap();
        assert!((old.music_volume - 0.3).abs() < 1e-6);
        assert!(!serde_json::to_string(&old).unwrap().contains("allow_unit_benching"));
    }

    /// The option «Обход армий на пути» is gone (backlog 1530): an old settings file that still
    /// has its key loads, the key ignored, and the original's route holds (no flag in `Game`).
    #[test]
    fn the_removed_avoid_armies_option_is_ignored_on_load() {
        let file = r#"{"avoid_armies": true, "music_volume": 0.3}"#;
        let s: Settings = serde_json::from_str(file).expect("an old settings file must still load");
        assert_eq!(s.music_volume, 0.3);
        assert!(!serde_json::to_string(&s).unwrap().contains("avoid_armies"));
    }

    #[test]
    fn keep_formation_defaults_on_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.keep_formation, "an older file: the units go back to their cells");
        assert!(Settings::default().keep_formation);
        let off = Settings { keep_formation: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.keep_formation);
    }

    #[test]
    fn map_extended_defaults_off_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_extended, "an older file: the map's edges stay black, as the original's");
        assert!(!Settings::default().map_extended);
        let on = Settings { map_extended: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.map_extended);
    }

    #[test]
    fn menu_frame_defaults_to_stretched_and_survives_serialization() {
        use super::super::main_menu::MenuFrame;
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.menu_frame, MenuFrame::Stretched, "an older file: the menu's picture stays stretched, as before");
        assert_eq!(Settings::default().menu_frame, MenuFrame::Stretched);
        let cropped = Settings { menu_frame: MenuFrame::Cropped, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&cropped).unwrap()).unwrap();
        assert_eq!(back.menu_frame, MenuFrame::Cropped);
    }

    #[test]
    fn map_anim_defaults_to_on_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_anim, super::super::map_anim::Mode::On, "an older file: the map moves as before");
        assert_eq!(Settings::default().map_anim, super::super::map_anim::Mode::On);
        let set = Settings { map_anim: super::super::map_anim::Mode::Near, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!(back.map_anim, super::super::map_anim::Mode::Near);
    }

    #[test]
    fn map_live_water_defaults_off_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_live_water, "an older file: the water stays still, as the original's");
        assert!(!Settings::default().map_live_water);
        let on = Settings { map_live_water: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.map_live_water);
    }

    #[test]
    fn map_weather_defaults_off_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_weather, "an older file: no weather, as the original's");
        assert!(!Settings::default().map_weather);
        let on = Settings { map_weather: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.map_weather);
    }

    #[test]
    fn map_living_defaults_off_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_living, "an older file: the map stays as it was");
        assert!(!Settings::default().map_living);
        let on = Settings { map_living: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.map_living);
    }

    #[test]
    fn map_snowfall_defaults_on_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.map_snowfall, "an older file: the falling snow stays on, as before");
        assert!(Settings::default().map_snowfall);
        let off = Settings { map_snowfall: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.map_snowfall, "a player's «Снегопад» off survives a save and load");
    }

    #[test]
    fn map_holiday_defaults_off_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_holiday, "an older file: the look stays off");
        assert_eq!(old.holiday_asked, None, "an older file: the question is not answered yet");
        assert_eq!(old.holiday_map_asked, None, "an older file: the map offer is not answered yet");
        assert!(!Settings::default().map_holiday);
        assert!(!old.holiday_pending && old.holiday_previous.is_none(), "an older file: nothing pending, nothing remembered");
        let kept = Settings { holiday_pending: true, holiday_previous: Some("evolution".into()), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
        assert!(back.holiday_pending);
        assert_eq!(back.holiday_previous.as_deref(), Some("evolution"), "the game played before the switch is remembered");
        let on = Settings { map_holiday: true, holiday_asked: Some(2026), holiday_map_asked: Some(2026), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.map_holiday);
        assert_eq!(back.holiday_asked, Some(2026));
        assert_eq!(back.holiday_map_asked, Some(2026), "the map offer's answer is kept");
    }

    #[test]
    fn the_water_rate_defaults_per_platform() {
        use super::super::water::{default_rate, FrameRate};
        // Phones: every other frame; desktop: every frame (the owner's decision, 2026-11-14).
        assert_eq!(default_rate(true), FrameRate::EveryOther);
        assert_eq!(default_rate(false), FrameRate::EveryFrame);
        assert_eq!(default_water_rate(), default_rate(razdor::platform::MOBILE));
        assert_eq!(Settings::default().map_water_rate, default_water_rate());
    }

    #[test]
    fn a_file_without_the_water_rate_gets_the_platform_default_and_a_saved_rate_is_kept() {
        use super::super::water::{default_rate, FrameRate};
        let old: Settings = serde_json::from_str(r#"{"map_live_water": true}"#).unwrap();
        assert_eq!(old.map_water_rate, default_rate(razdor::platform::MOBILE));
        let kept: Settings = serde_json::from_str(r#"{"map_water_rate": "EveryFrame"}"#).unwrap();
        assert_eq!(kept.map_water_rate, FrameRate::EveryFrame, "an explicit choice is kept on a phone too");
        let kept: Settings = serde_json::from_str(r#"{"map_water_rate": "EveryThird"}"#).unwrap();
        assert_eq!(kept.map_water_rate, FrameRate::EveryThird);
    }

    #[test]
    fn a_fresh_phone_settings_still_shows_the_original_preset() {
        // The water rate is only read by the presets that set it («Среднее», «Высокое»); «Оригинал» has
        // live water off, so a fresh phone install with the phone's rate still shows «Оригинал».
        use super::super::quality_preset::{current, Preset};
        use super::super::water::{default_rate, FrameRate};
        let phone = Settings { map_water_rate: default_rate(true), ..Settings::default() };
        assert_eq!(phone.map_water_rate, FrameRate::EveryOther);
        assert_eq!(current(&phone), Some(Preset::Original));
    }

    #[test]
    fn the_water_levels_default_to_the_platform_rate_and_full_size_and_survive_serialization() {
        use super::super::water::{default_rate, FrameRate, Quality};
        // A file from before the rows: the platform's rate, the water at full size, as before.
        let old: Settings = serde_json::from_str(r#"{"map_live_water": true}"#).unwrap();
        assert_eq!(old.map_water_rate, default_rate(razdor::platform::MOBILE));
        assert_eq!(old.map_water_quality, Quality::High);
        let set = Settings { map_water_rate: FrameRate::EveryThird, map_water_quality: Quality::Low, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!((back.map_water_rate, back.map_water_quality), (FrameRate::EveryThird, Quality::Low));
    }

    #[test]
    fn map_light_defaults_off_and_survives_serialization() {
        use super::super::daylight::LightMode;
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_light, LightMode::Off, "an older file: the map keeps its plain light");
        assert_eq!((old.map_light_cycle, old.map_light_hour), (24, 18));
        let on = Settings { map_light: LightMode::Cycle, map_light_cycle: 12, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert_eq!((back.map_light, back.map_light_cycle), (LightMode::Cycle, 12));
    }

    #[test]
    fn map_light_quality_defaults_to_the_device_and_survives_serialization() {
        use super::super::lights::Quality;
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_light_quality, None, "an older file: the device's level");
        let low = Settings { map_light_quality: Some(Quality::Low), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&low).unwrap()).unwrap();
        assert_eq!(back.map_light_quality, Some(Quality::Low));
    }

    #[test]
    fn map_ground_blend_defaults_on_and_survives_serialization() {
        // A file without the key (an older one included) blends the ground, as it always did.
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.map_ground_blend, "an older file: the ground blends");
        assert!(Settings::default().map_ground_blend);
        let off = Settings { map_ground_blend: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.map_ground_blend, "a player's «выключено» survives a save");
    }

    #[test]
    fn map_natural_ground_defaults_off_and_survives_serialization() {
        use super::super::terrain::NaturalGround;
        // A file without the key (an older one included) keeps the ground as it was: off.
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_natural_ground, NaturalGround::Off, "an older file: the natural ground is off");
        assert_eq!(Settings::default().map_natural_ground, NaturalGround::Off);
        let strong = Settings { map_natural_ground: NaturalGround::Strong, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&strong).unwrap()).unwrap();
        assert_eq!(back.map_natural_ground, NaturalGround::Strong, "«Сильно» survives a save");
        let soft: Settings = serde_json::from_str(r#"{"map_natural_ground": "Soft"}"#).unwrap();
        assert_eq!(soft.map_natural_ground, NaturalGround::Soft);
    }

    #[test]
    fn the_crt_fields_default_off_and_survive_serialization() {
        use super::super::crt::{Quality, Strength};
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!((old.crt, old.crt_quality, old.crt_curve), (Strength::Off, None, false), "an older file: no effect");
        assert_eq!((Settings::default().crt, Settings::default().crt_quality, Settings::default().crt_curve), (Strength::Off, None, false));
        let on = Settings { crt: Strength::Strong, crt_quality: Some(Quality::High), crt_curve: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert_eq!((back.crt, back.crt_quality, back.crt_curve), (Strength::Strong, Some(Quality::High), true), "the effect survives a save");
        let light: Settings = serde_json::from_str(r#"{"crt": "Light"}"#).unwrap();
        assert_eq!(light.crt, Strength::Light);
    }

    #[test]
    fn map_cloud_shadows_and_map_decor_default_off_and_survive_serialization() {
        use super::super::world_view::decor::DecorLevel;
        // A file without the keys (an older one included) keeps the map as it was: no clouds, no decorations.
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_cloud_shadows, "an older file: no cloud shadows");
        assert_eq!(old.map_decor, DecorLevel::Off, "an older file: no decorations");
        assert!(!Settings::default().map_cloud_shadows);
        assert_eq!(Settings::default().map_decor, DecorLevel::Off);
        let on = Settings { map_cloud_shadows: true, map_decor: DecorLevel::Few, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.map_cloud_shadows, "the cloud shadows survive a save");
        assert_eq!(back.map_decor, DecorLevel::Few, "«Мало» survives a save");
        let normal: Settings = serde_json::from_str(r#"{"map_decor": "Normal"}"#).unwrap();
        assert_eq!(normal.map_decor, DecorLevel::Normal);
    }

    #[test]
    fn map_steady_defaults_on_and_survives_serialization() {
        // A file without the key (an older one included) gets the default: on.
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.map_steady, "an older file: the steady brightness is on");
        assert!(Settings::default().map_steady);
        let off = Settings { map_steady: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.map_steady, "a player's «выключено» survives a save");
    }

    #[test]
    fn map_shadows_default_painted_and_survive_serialization() {
        use super::super::daylight::ShadowMode;
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_shadows, ShadowMode::Painted, "an older file: the painted shadows");
        let sun = Settings { map_shadows: ShadowMode::Sun, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&sun).unwrap()).unwrap();
        assert_eq!(back.map_shadows, ShadowMode::Sun);
    }

    #[test]
    fn map_mist_defaults_to_the_original_black_and_survives_serialization() {
        use super::super::mist::MistMode;
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_mist, MistMode::Off, "an older file: the unexplored land stays black");
        assert_eq!(Settings::default().map_mist, MistMode::Off);
        let clouds = Settings { map_mist: MistMode::Clouds, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&clouds).unwrap()).unwrap();
        assert_eq!(back.map_mist, MistMode::Clouds);
        let flat: Settings = serde_json::from_str(r#"{"map_mist": "Flat"}"#).unwrap();
        assert_eq!(flat.map_mist, MistMode::Flat);
        let billows = Settings { map_mist: MistMode::Billows, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&billows).unwrap()).unwrap();
        assert_eq!(back.map_mist, MistMode::Billows, "«Клубы» saves and loads");
    }

    #[test]
    fn map_mist_reads_the_old_bool_as_clouds() {
        use super::super::mist::MistMode;
        let on: Settings = serde_json::from_str(r#"{"map_mist": true}"#).unwrap();
        assert_eq!(on.map_mist, MistMode::Clouds, "the old «on» is «Облака»");
        let off: Settings = serde_json::from_str(r#"{"map_mist": false}"#).unwrap();
        assert_eq!(off.map_mist, MistMode::Off);
    }

    #[test]
    fn leader_caption_defaults_on_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.leader_caption, "an older file: the leader's name shows under the event picture");
        assert!(Settings::default().leader_caption);
        let off = Settings { leader_caption: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.leader_caption);
    }

    #[test]
    fn hit_shake_defaults_off_and_survives_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.hit_shake, "an older file: the battle field stays still");
        assert!(!Settings::default().hit_shake);
        let on = Settings { hit_shake: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.hit_shake);
    }

    #[test]
    fn battle_marks_default_on_and_army_list_off_and_survive_serialization() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.battle_marks, "an older file: the battle notices are on");
        assert!(!old.army_list, "an older file: no army list under the minimap");
        assert!(Settings::default().battle_marks);
        assert!(!Settings::default().army_list);
        let changed = Settings { battle_marks: false, army_list: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&changed).unwrap()).unwrap();
        assert!(!back.battle_marks);
        assert!(back.army_list);
    }

    /// The 2.5D options: flat and no twist for a file without them, the sprites at 1.5; a size
    /// outside 0.5..=3 is the default.
    /// The views: a file from before the first-person view keeps its 2.5D (or flat) view and the
    /// far ground's default («Вверх»); the new keys read back.
    #[test]
    fn a_file_from_before_the_first_person_view_keeps_its_view() {
        let old: Settings = serde_json::from_str(r#"{"map_tilt": true, "map_sprite_size": 1.0}"#).unwrap();
        let old = old.clamped();
        assert!(old.map_tilt && !old.map_first_person && !old.map_horizon);
        let fp: Settings = serde_json::from_str(r#"{"map_tilt": true, "map_first_person": true, "map_horizon": true}"#).unwrap();
        let fp = fp.clamped();
        assert!(fp.map_tilt && fp.map_first_person && fp.map_horizon);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&fp).unwrap()).unwrap();
        assert_eq!((back.map_first_person, back.map_horizon), (true, true));
    }

    /// The far ground's shape: a file with only `map_horizon` reads as «Горизонт», `map_globe` as «Шар»
    /// (which wins over `map_horizon`), and a file with neither as «Вверх»; `map_globe` round-trips.
    #[test]
    fn the_far_ground_reads_as_horizon_or_globe_from_the_settings_files() {
        use super::super::view25::FarGround;
        let old: Settings = serde_json::from_str(r#"{"map_tilt": true, "map_first_person": true, "map_horizon": true}"#).unwrap();
        assert_eq!(old.far_ground(), FarGround::Horizon);
        assert!(!old.map_globe, "a file from before «Шар» has no globe");
        let globe: Settings = serde_json::from_str(r#"{"map_tilt": true, "map_first_person": true, "map_globe": true}"#).unwrap();
        assert_eq!(globe.far_ground(), FarGround::Globe);
        let both: Settings = serde_json::from_str(r#"{"map_first_person": true, "map_horizon": true, "map_globe": true}"#).unwrap();
        assert_eq!(both.far_ground(), FarGround::Globe);
        let up: Settings = serde_json::from_str(r#"{"map_first_person": true}"#).unwrap();
        assert_eq!(up.far_ground(), FarGround::Up);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&globe).unwrap()).unwrap();
        assert!(back.map_globe && !back.map_horizon);
        assert_eq!(back.far_ground(), FarGround::Globe);
    }

    /// A curve from a file is kept within its ranges, a missing one is its camera's default, and a file from
    /// before the curves gets the constants.
    #[test]
    fn the_curves_are_kept_in_range_and_default_per_camera() {
        use super::super::view25::{CameraTune, FIRST_TUNE, THIRD_TUNE};
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!((old.map_third_tune, old.map_first_tune), (THIRD_TUNE, FIRST_TUNE));
        let wild: Settings = serde_json::from_str(r#"{"map_third_tune": {"flat": 99, "strength": 0}, "map_first_tune": {"flat": -3, "strength": 1e9}}"#).unwrap();
        let wild = wild.clamped();
        assert_eq!(wild.map_third_tune, CameraTune { flat: 30.0, strength: 0.25, ..THIRD_TUNE });
        assert_eq!(wild.map_first_tune, CameraTune { flat: 0.0, strength: 4.0, ..FIRST_TUNE });
        let partial: Settings = serde_json::from_str(r#"{"map_third_tune": {"flat": 6}}"#).unwrap();
        assert_eq!(partial.clamped().map_third_tune, CameraTune { flat: 6.0, ..THIRD_TUNE });
    }

    /// The map's view: a file's flags read as the four views (`map_first_person` with `map_eyes` on is
    /// «От первого лица», with it off «От третьего лица»; `map_eyes` alone does nothing), and each view
    /// writes back the flags it reads from.
    #[test]
    fn the_map_view_reads_the_flags_of_a_file_as_one_of_the_four_views() {
        use super::MapView;
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap().map_view();
        assert_eq!(read("{}"), MapView::Flat);
        assert_eq!(read(r#"{"map_tilt": true}"#), MapView::TwoAndHalfD);
        assert_eq!(read(r#"{"map_tilt": true, "map_eyes": true}"#), MapView::TwoAndHalfD, "the eyes need the first-person flag");
        assert_eq!(read(r#"{"map_tilt": true, "map_first_person": true, "map_eyes": false}"#), MapView::Third);
        assert_eq!(read(r#"{"map_tilt": true, "map_first_person": true, "map_eyes": true}"#), MapView::First);
        assert_eq!(read(r#"{"map_first_person": true, "map_eyes": true}"#), MapView::Flat, "no tilt, no view");
        for view in [MapView::Flat, MapView::TwoAndHalfD, MapView::Third, MapView::First] {
            let mut s = Settings::default();
            s.set_map_view(view);
            let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(back.map_view(), view);
        }
    }

    #[test]
    fn the_2_5d_options_default_to_flat_one_and_a_half_and_no_twist() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.map_tilt && !old.map_twist);
        assert_eq!(old.map_sprite_size, 1.5);
        assert_eq!(old.clamped().map_sprite_size, 1.5);
        let odd: Settings = serde_json::from_str(r#"{"map_sprite_size": 9.0}"#).unwrap();
        assert_eq!(odd.clamped().map_sprite_size, 1.5);
        let kept: Settings = serde_json::from_str(r#"{"map_sprite_size": 2.0, "map_tilt": true, "map_twist": true}"#).unwrap();
        let kept = kept.clamped();
        assert_eq!((kept.map_sprite_size, kept.map_tilt, kept.map_twist), (2.0, true, true));
    }

    #[test]
    fn the_map_resolution_defaults_to_full_and_a_stored_value_is_checked() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.map_render_scale, 1.0);
        let odd: Settings = serde_json::from_str(r#"{"map_render_scale": 0.6}"#).unwrap();
        assert_eq!(odd.clamped().map_render_scale, 1.0, "a value not in the list is 100%");
        let kept: Settings = serde_json::from_str(r#"{"map_render_scale": 0.75, "map_tilt": true}"#).unwrap();
        let kept = kept.clamped();
        assert_eq!((kept.map_render_scale, kept.map_tilt), (0.75, true));
        let back: Settings = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
        assert_eq!(back.map_render_scale, 0.75);
    }

    #[test]
    fn the_frame_cap_defaults_to_off_and_a_stored_value_is_checked() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.frame_cap, 0);
        let odd: Settings = serde_json::from_str(r#"{"frame_cap": 45}"#).unwrap();
        assert_eq!(odd.clamped().frame_cap, 0, "a value not in the list is off");
        let kept: Settings = serde_json::from_str(r#"{"frame_cap": 60, "map_render_scale": 0.5}"#).unwrap();
        let kept = kept.clamped();
        assert_eq!((kept.frame_cap, kept.map_render_scale), (60, 0.5));
        let back: Settings = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
        assert_eq!(back.frame_cap, 60);
    }

    /// The front row's width: the install's `OptValue11` until chosen, then the choice; an
    /// older file without it keeps following the install.
    #[test]
    fn the_front_row_setting_falls_back_on_the_install() {
        use crate::ui::main_menu::wide_row;
        let old: Settings = serde_json::from_str(r#"{"music_volume": 0.5, "expert_ai": true}"#).unwrap();
        assert_eq!(old.wide_row, None);
        assert!(wide_row(&old, true) && !wide_row(&old, false));
        let four = Settings { wide_row: Some(false), ..Settings::default() };
        assert!(!wide_row(&four, true));
        let back: Settings = serde_json::from_str(&serde_json::to_string(&four).unwrap()).unwrap();
        assert_eq!(back.wide_row, Some(false));
    }

    #[test]
    fn a_read_error_is_transient_and_a_bad_file_is_not() {
        let io = DtError::Io { path: "Sounds/x.raw".into(), source: std::io::ErrorKind::NotFound.into() };
        assert!(transient(&io), "a failed read or listing may pass");
        assert!(!transient(&DtError::Sound("WAV has no data".into())), "a malformed file stays malformed");
        assert!(!transient(&DtError::BadMagic { what: "WAV file" }));
        assert!(!transient(&DtError::Bzip2("corrupt".into())));
    }

    #[test]
    fn a_read_failure_is_transient_only_for_io_when_the_load_thread_reports_it() {
        let io = DtError::Io { path: "Sounds/x.raw".into(), source: std::io::ErrorKind::NotFound.into() };
        assert!(matches!(wav_of(Err(io)), Err((_, true))));
        assert!(matches!(wav_of(Err(DtError::Sound("bad".into()))), Err((_, false))));
    }

    #[test]
    fn a_pending_load_is_kept_only_while_no_change_comes() {
        assert!(keeps_pending(None));
        assert!(!keeps_pending(Some(Change::Stop)));
        assert!(!keeps_pending(Some(Change::Play(jukebox::MENU))), "the same track again drops it");
        assert!(!keeps_pending(Some(Change::Play(jukebox::AUTHORS))), "another track drops it");
    }

    #[test]
    fn a_load_thread_that_stopped_without_a_result_is_a_file_that_cannot_be_played() {
        let (tx, rx) = mpsc::channel::<Loaded>();
        assert!(received(rx.try_recv()).is_none(), "still loading");
        drop(tx);
        let l = received(rx.try_recv()).expect("the channel is closed");
        assert!(matches!(&l.result, Err((e, false)) if e == "cannot be played"));
        assert!(l.holiday.is_none());
    }

    #[test]
    fn a_holiday_read_error_is_logged_once() {
        let mut warned = false;
        assert_eq!(first_warning(&mut warned, Some("a".into())), Some("a".to_string()));
        assert_eq!(first_warning(&mut warned, Some("b".into())), None);
        assert_eq!(first_warning(&mut warned, None), None);
    }

    #[test]
    fn the_load_thread_writes_the_same_wav_as_the_old_path() {
        let dir = std::env::temp_dir().join(format!("razdor-music-load-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Sounds")).unwrap();
        let raw: Vec<u8> = (0..4410u32).flat_map(|i| (((i as i32) * 37 % 3000 - 1500) as i16).to_le_bytes()).collect();
        std::fs::write(dir.join("Sounds").join("tone.wav"), sound::raw_to_wav(&raw, 22050)).unwrap();
        // The old path: read, resample, WAV, and the length of the read.
        let pcm = sound::read_sound(&dir, "tone.wav", 22050).unwrap();
        let want = (pcm.resampled(OUTPUT_RATE).to_wav(), pcm.duration());
        // The load thread's path, with a holiday file that does not read: the install's track plays.
        let (read, holiday) = read_track_pcm(&dir, "tone.wav", 22050, Some(Path::new("/nonexistent/holiday.ogg")));
        let got = wav_of(read);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!want.0.is_empty());
        assert_eq!(got, Ok(want));
        assert!(holiday.is_some_and(|m| m.contains("holiday menu music")));
    }

    #[test]
    fn every_cue_has_a_real_sound() {
        let Some(dir) = std::env::var_os(razdor::dt::install::ENV_VAR) else { return };
        let dt = DtInstall::load(Path::new(&dir)).unwrap();
        let t = dt.sound_table().unwrap();
        let kinds = [
            ArtefactType::BlowWeapon, ArtefactType::ShotWeapon, ArtefactType::Staff, ArtefactType::Armor,
            ArtefactType::Helm, ArtefactType::Shield, ArtefactType::Ring, ArtefactType::Amulet,
            ArtefactType::Potion, ArtefactType::Item,
        ];
        let mut cues = vec![
            Cue::Button, Cue::Panel, Cue::MenuPress, Cue::MenuSelect, Cue::CastSpell, Cue::SpellGood, Cue::SpellEvil,
            Cue::BattleHorn, Cue::CardMove, Cue::Upgrade, Cue::Fight, Cue::Shoot, Cue::Cannon,
            Cue::Cure, Cue::Bless, Cue::Sorcery, Cue::Gold,
        ];
        cues.extend(kinds.map(Cue::Item));
        for c in cues {
            assert!(t.effect(&c.key()).is_some(), "{c:?}");
        }
        assert!((0..3).all(|k| t.effect(&Cue::Event(k).key()).is_some()));
        let tracks = [jukebox::MENU, jukebox::AUTHORS, jukebox::TRIUMPH, jukebox::DEFEAT].into_iter().chain(jukebox::MAP).chain(jukebox::BATTLE);
        for track in tracks {
            assert!(t.background(track).is_some(), "{track}");
        }
    }
}

#[cfg(test)]
mod gameplay_mark_tests {
    use super::*;

    /// The defaults: nothing gameplay-side differs.
    fn clean() -> Settings {
        Settings::default()
    }

    #[test]
    fn a_default_run_is_green_and_keep_formation_is_only_a_convenience() {
        assert_eq!(Settings::default().gameplay_differs_from_original(), Vec::new());
        let off = Settings { keep_formation: false, ..Settings::default() };
        assert_eq!(off.gameplay_differs_from_original(), Vec::new(), "keep formation counts for nothing either way");
    }

    #[test]
    fn only_maximum_counts_and_it_is_named() {
        let max = Settings { max_ai: true, ..clean() };
        assert_eq!(max.gameplay_differs_from_original(), vec![("Battle AI strength", "Maximum (Razdor)")]);
    }

    #[test]
    fn dt_s_own_options_never_count_at_any_value() {
        for s in [
            Settings { expert_ai: Some(true), ..clean() },
            Settings { expert_ai: Some(false), ..clean() },
            Settings { wide_row: Some(false), impossible: Some(true), pursue: Some(false), ..clean() },
            Settings { wide_row: Some(true), impossible: Some(false), pursue: Some(true), ..clean() },
        ] {
            assert_eq!(s.gameplay_differs_from_original(), Vec::new(), "{s:?}");
        }
    }

    #[test]
    fn kept_xp_is_a_rules_switch_now_not_a_setting() {
        assert_eq!(Settings { keep_xp_on_promotion: true, ..clean() }.gameplay_differs_from_original(), Vec::new());
    }

    #[test]
    fn max_guard_counts_only_under_maximum_and_adds_no_mark_of_its_own() {
        assert_eq!(Settings { max_guard: false, ..clean() }.gameplay_differs_from_original(), Vec::new());
        assert_eq!(Settings { max_guard: true, ..clean() }.gameplay_differs_from_original(), Vec::new());
        let max = Settings { max_ai: true, max_guard: true, ..clean() };
        assert_eq!(max.gameplay_differs_from_original(), vec![("Battle AI strength", "Maximum (Razdor)")]);
    }

    #[test]
    fn interface_settings_never_count() {
        let interface = Settings {
            hit_shake: true,
            battle_marks: false,
            army_list: true,
            leader_caption: false,
            anim_speed: Some(90.0),
            walk_speed: Some(300.0),
            music_volume: 0.1,
            sfx_muted: true,
            hints_off: Some(true),
            autosave: Some(false),
            no_sound: Some(true),
            formation_controls: super::super::unit_drag::Controls::Clicks,
            ui_scale: 1.25,
            map_zoom: 1.5,
            ..clean()
        };
        assert_eq!(interface.gameplay_differs_from_original(), Vec::new());
    }
}

#[cfg(test)]
mod orientation_tests {
    use super::*;

    /// The setting asks for Auto, landscape or portrait.
    #[test]
    fn the_setting_asks_for_its_orientation() {
        assert_eq!(requested_orientation(None), ORIENTATION_AUTO);
        assert_eq!(requested_orientation(Some(Orientation::Landscape)), ORIENTATION_LANDSCAPE);
        assert_eq!(requested_orientation(Some(Orientation::Portrait)), ORIENTATION_PORTRAIT);
    }

    /// The same orientation asked once is not asked again; after the app resumed the cache is
    /// empty (None) and the orientation is asked again.
    #[test]
    fn a_resumed_app_asks_its_orientation_again() {
        let want = requested_orientation(Some(Orientation::Landscape));
        assert!(!must_request(Some(want), want), "the same orientation is skipped");
        assert!(must_request(None, want), "asked again after the resume");
        assert!(must_request(Some(ORIENTATION_PORTRAIT), want), "a change is asked");
    }
}

/// Razdor's package feature: the package's music (`music` in map.toml) plays on the world map,
/// its windows (which the mood reads as the map) and in battles; the choice is pure, so these need
/// no sound device.
#[cfg(test)]
mod package_music_tests {
    use super::*;

    #[test]
    fn package_track_plays_on_map_window_and_battle() {
        assert_eq!(playing(Mood::Map, true), Playing::Package, "the world map and its windows");
        assert_eq!(playing(Mood::Battle { garrison: false }, true), Playing::Package, "a battle against an army");
        assert_eq!(playing(Mood::Battle { garrison: true }, true), Playing::Package, "a battle against a garrison");
    }

    #[test]
    fn other_screens_keep_their_own_music() {
        for mood in [Mood::Menu, Mood::Credits, Mood::Won, Mood::Lost, Mood::Silent] {
            assert_eq!(playing(mood, true), Playing::Jukebox(mood), "{mood:?} plays its own music, package or not");
        }
    }

    #[test]
    fn without_a_package_track_the_mood_plays() {
        assert_eq!(playing(Mood::Map, false), Playing::Jukebox(Mood::Map));
        assert_eq!(playing(Mood::Battle { garrison: true }, false), Playing::Jukebox(Mood::Battle { garrison: true }));
        assert_eq!(playing(Mood::Menu, false), Playing::Jukebox(Mood::Menu), "the main menu");
    }

    #[test]
    fn a_broken_track_does_not_decode() {
        assert!(decode_package(b"not an ogg file").is_err(), "garbage is refused");
        assert!(decode_package(&[]).is_err(), "an empty file is refused");
        assert!(razdor::dt::sound::parse_ogg(b"RIFF....WAVE").is_err(), "a WAV is not an Ogg Vorbis");
    }
}

#[cfg(all(test, feature = "audio", not(target_arch = "wasm32")))]
mod real_install_bytes {
    use super::*;

    /// The bytes of the install's effects and music tracks, as stereo f32 (`frames() * 8`, what the
    /// mixer kept before) and as kept now (`bytes()`). Skipped without `RAZDOR_DT_DIR`; run alone.
    #[test]
    #[ignore = "reads the real install; run alone with --ignored --nocapture"]
    fn sizes_of_the_install_sounds() {
        let Ok(dir) = std::env::var("RAZDOR_DT_DIR") else { return };
        let dir = PathBuf::from(dir);
        let table = sound::read_table(&dir).unwrap();
        let raw_rate = sound::raw_rate_from_env();

        let (mut fx_f32, mut fx_kept, mut fx_n) = (0usize, 0usize, 0usize);
        for (_, file) in &table.effects {
            if let Some((f32_bytes, kept)) = measure(&dir, file, raw_rate) {
                fx_f32 += f32_bytes;
                fx_kept += kept;
                fx_n += 1;
            }
        }
        eprintln!("effects: {fx_n} of {} read, stereo f32 {fx_f32} bytes, kept {fx_kept} bytes", table.effects.len());

        for (key, file) in &table.backgrounds {
            match measure(&dir, file, raw_rate) {
                Some((f32_bytes, kept)) => eprintln!("music {key} ({file}): stereo f32 {f32_bytes} bytes, kept {kept} bytes"),
                None => eprintln!("music {key} ({file}): not decoded"),
            }
        }
    }

    /// Reads, resamples and decodes one sound as the game does; its (stereo f32, kept) bytes.
    fn measure(dir: &Path, file: &str, raw_rate: u32) -> Option<(usize, usize)> {
        let (wav, _) = wav_of(sound::read_sound(dir, file, raw_rate)).ok()?;
        let d = output::decode(&wav)?;
        Some((d.frames() * 8, d.bytes()))
    }

    /// The beta's function 25 (0x48b59c0, 0x48a90b9): what each mode does, as a pure function
    /// of the request, without a sound card.
    #[test]
    fn the_function_25_modes_pick_their_slot_and_their_music() {
        let req = |file, mode, volume| SoundRequest { file, mode, volume };
        // Mode 0: once, with the map music on; any other mode plays as mode 0.
        assert_eq!(sound_action(req(Some(3), 0, 50)), SoundAction { slot: SoundSlot::Single, pauses: false, takes_music: false, volume: 50 });
        assert_eq!(sound_action(req(Some(3), 7, 50)), SoundAction { slot: SoundSlot::Single, pauses: false, takes_music: false, volume: 50 });
        // Mode 1: once, pausing the map music and the looped sound meanwhile.
        assert_eq!(sound_action(req(Some(3), 1, 50)), SoundAction { slot: SoundSlot::Single, pauses: true, takes_music: false, volume: 50 });
        // Mode 2: looped, instead of the map music.
        assert_eq!(sound_action(req(Some(3), 2, 50)), SoundAction { slot: SoundSlot::Looped, pauses: false, takes_music: true, volume: 50 });
        // Mode 3: looped, with the map music on.
        assert_eq!(sound_action(req(Some(3), 3, 50)), SoundAction { slot: SoundSlot::Looped, pauses: false, takes_music: false, volume: 50 });
        // No file stops both slots.
        assert_eq!(sound_action(req(None, 2, 50)), SoundAction { slot: SoundSlot::Stop, pauses: false, takes_music: false, volume: 100 });
        // A volume below 1 or above 100 is 100.
        assert_eq!(sound_action(req(Some(3), 0, 0)).volume, 100);
        assert_eq!(sound_action(req(Some(3), 0, 101)).volume, 100);
        assert_eq!(sound_action(req(Some(3), 0, 100)).volume, 100);
        assert_eq!(sound_action(req(Some(3), 0, 1)).volume, 1);
    }

    /// A broken mp3 is an error and no panic (a good one, with a cover picture inside too, was
    /// checked by hand: no sound files go in the repo).
    #[cfg(feature = "audio")]
    #[test]
    fn a_broken_map_mp3_is_an_error() {
        assert!(mp3_pcm(b"not an mp3").is_err());
        assert!(mp3_pcm(&[]).is_err());
    }

    /// A map sound longer than the limit is cut, an odd shape refused.
    #[test]
    fn a_map_sound_keeps_within_its_limits() {
        let pcm = |rate, channels, secs: usize| Pcm { rate, channels, bits: 8, data: vec![128; rate as usize * channels as usize * secs] };
        assert_eq!(cut_map_sound(pcm(4000, 2, MAP_SOUND_SECS + 5)).unwrap().duration(), MAP_SOUND_SECS as f64);
        assert_eq!(cut_map_sound(pcm(4000, 1, 2)).unwrap().duration(), 2.0);
        assert!(cut_map_sound(pcm(100, 1, 2)).is_err());
        assert!(cut_map_sound(pcm(8000, 6, 2)).is_err());
    }

    /// Who is heard without a sound made: the battle's own theme (-1) silences a mode 2 looped
    /// sound, not a mode 3 one, and gives the music back to the game; the stop leaves the battle's choice; its end drops it.
    #[test]
    fn the_battles_theme_of_the_game_beats_the_looped_sound() {
        let mut m = MapSounds::default();
        assert!(!m.loop_waits(true) && !m.music_taken());
        m.battle_started(Path::new("/nowhere"), &[(7, 100), (-1, 100)]);
        assert!(m.loop_waits(true) && !m.music_taken(), "file 7 is not there, the game's theme follows");
        assert!(!m.loop_waits(false), "mode 3 plays on with the game's theme");
        m.stop_all();
        assert!(m.loop_waits(true));
        m.battle_over();
        assert!(!m.loop_waits(true));
        m.battle_started(Path::new("/nowhere"), &[(7, 100)]);
        assert!(!m.loop_waits(true) && !m.music_taken(), "a missing file: as if nothing was set");
    }

    /// The function 25's file beside the map: the folder with the map's name (compared ignoring
    /// case), `N.mp3` before `N.wav` before `N.raw`; a missing folder or file is silence.
    #[test]
    fn the_map_sound_folder_sits_beside_the_map_and_mp3_wins_over_wav_over_raw() {
        let root = std::env::temp_dir().join(format!("razdor-map-sound-test-{}", std::process::id()));
        let maps = root.join(razdor::dt::install::MAPS_DIR);
        std::fs::create_dir_all(maps.join("MyMap")).unwrap();
        let stem = "mymap";
        // Nothing there yet: silence, not an error.
        assert_eq!(map_sound_file(&root, stem, 1), None);
        // The wav before the raw...
        std::fs::write(maps.join("MyMap").join("2.wav"), []).unwrap();
        std::fs::write(maps.join("MyMap").join("2.raw"), []).unwrap();
        assert_eq!(map_sound_file(&root, stem, 2), Some(maps.join("MyMap").join("2.wav")));
        // ...and the mp3 before both.
        std::fs::write(maps.join("MyMap").join("3.mp3"), []).unwrap();
        std::fs::write(maps.join("MyMap").join("3.wav"), []).unwrap();
        std::fs::write(maps.join("MyMap").join("3.raw"), []).unwrap();
        assert_eq!(map_sound_file(&root, stem, 3), Some(maps.join("MyMap").join("3.mp3")));
        // The raw alone is the last of the three.
        std::fs::write(maps.join("MyMap").join("4.raw"), []).unwrap();
        assert_eq!(map_sound_file(&root, stem, 4), Some(maps.join("MyMap").join("4.raw")));
        // A path in the name leads nowhere, also to a folder that is there.
        for stem in ["../Maps_Rus/MyMap", "..", "", "/", "MyMap/../MyMap", "a\\b", "C:x"] {
            assert_eq!(map_sound_file(&root, stem, 3), None, "{stem}");
        }
        // No folder at all: silence.
        assert_eq!(map_sound_file(&root, "gone", 1), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
