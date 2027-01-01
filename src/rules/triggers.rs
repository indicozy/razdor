//! Package triggers and dialogs in the running game. `pack::triggers` reads the TOML; this file
//! holds the resolved types a package's story compiles to, and the state the story keeps in a
//! game.
//!
//! Razdor package feature (not DT behaviour). Cut from the port this round: the map figures
//! of the hero and of armies, the campaign requests, the battle and script tables of the story,
//! the sim-only moment, and the state the campaign reads. The army goal and arrival types wait
//! for the AI goals port (TODO S3-G).
//!
//! A game's state is [`TriggerState`], saved in the game only while a story is in play: no story
//! means no state and no save field, so a map of 1.x plays as before.

// S3-B..F of the Studio round use these (2026-12-01); remove when they land.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::content::{ItemId, UnitId};
use super::events::ArmyId;
use super::map::Tile;

use crate::pack::triggers::{Cmp, Place, VarKind, VarValue, Until};

pub mod compile;
pub use compile::*;
mod run;
mod acts;

/// The first id of a package's army or named character: the k-th one is `PACKAGE_BASE + k`.
/// Scenario armies and named characters of the base game stay below it.
pub const PACKAGE_BASE: u8 = 200;
/// Package armies and named characters one story can hold: ids up to 255.
const PACKAGE_SLOTS: usize = 56;
/// Trigger runs one raised moment may cause (a loop guard).
const MAX_RUNS: usize = 200;

/// A dialog a trigger opened: its id, and the ids of the choices visible when it opened (none:
/// the window has one «Далее» button). Razdor package feature (not DT behaviour).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDialog {
    pub id: String,
    pub choices: Vec<String>,
}

/// How a package's story ended: its `victory` or `defeat` action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    Victory,
    Defeat,
}

/// One thing a run of the story did, for the trace (`razdor-pack sim --trace`). Kept only while a
/// trace is asked for ([`TriggerState::trace`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Trace {
    /// A trigger ran, at this moment (its `when`, as text).
    Fired { trigger: String, moment: String },
    /// A variable got a new value.
    Var { name: String, value: VarValue },
    /// A dialog opened, with the choices it shows (none: «Далее»).
    Dialog { id: String, choices: Vec<String> },
    /// The player answered a dialog: the choice, or `None` for «Далее».
    Answer { dialog: String, choice: Option<String> },
    /// A package army came onto the map.
    Spawn { army: String },
    /// The story ended.
    End(Ending),
    /// An army got a goal (`army_goal`), as the story writes it; `clear` reads «clear».
    Goal { army: String, goal: String },
    /// A goal's army arrived at a cell, or in a building (`go_to_building`).
    Arrive { army: String, cell: (i32, i32), building: Option<String> },
    /// The story asked for a travel to another campaign map.
    Travel(String),
    /// The story reached its ending (the dialog).
    Ending(String),
}

/// A moment a trigger can wait for, as the trigger says it (`when`), or as the game raises it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    GameStart,
    DayStart,
    WeekStart,
    NewMoon,
    /// As a trigger: a cell or an area. Raised with a cell (the cell the hero stepped onto).
    HeroEnters(Place),
    /// A building by its scenario id (`Location::id`).
    HeroEntersBuilding(u16),
    ArmyDefeated(ArmyId),
    BuildingCaptured(u16),
    /// A building the player owned changed owner (`building_lost`).
    BuildingLost(u16),
    /// As a trigger: an army's arrival at a cell and/or in a building, each if given (`None`:
    /// any). Raised with the cell of an arrival at its goal, and its building if it has one.
    ArmyArrives { army: ArmyId, at: Option<(i32, i32)>, building: Option<u16> },
    DialogChoice { dialog: String, choice: String },
    VarChanged(String),
    /// As a trigger: the hero meets this army (he steps onto it, or it greets him). Raised by the
    /// meeting itself, before any battle.
    HeroMeetsArmy(ArmyId),
    /// The battle against this army reaches the start of this round (Razdor package feature). Raised by
    /// `Game::story_battle_round`, also when the battle ends before that round.
    BattleRound { army: ArmyId, round: u32 },
}

/// Whose units, items or spells an action or a condition looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    /// The hero's army (and the pack, for items).
    Player,
    /// The package's own pack of units and items (`pack`).
    Pack,
    /// An army of the package, by id.
    Army(ArmyId),
    /// A named character of the package (`PACKAGE_BASE + k`).
    Named(u16),
    /// A garrison of a building, by its scenario id.
    Garrison(u16),
}

/// A holder of an army or a building: the faction or the relation is set on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entity {
    Army(ArmyId),
    Building(u16),
}

/// Where an army is teleported to: a cell, or a building's cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    Cell(i32, i32),
    Building(u16),
}

/// A condition (`if`), resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cond {
    Var { name: String, cmp: Cmp, value: VarValue },
    /// True with the given chance in percent, rolled with the package generator.
    Random(u8),
    HeroAt(Place),
    ArmyAt(ArmyId, Place),
    /// `present`: false for the absence of the named character (`value = false`).
    HasNamed { named: u16, unit: UnitId, who: Who, present: bool },
    HasItem(ItemId, Who),
    Gold(i64, Cmp),
    /// `alive`: false for an army that is gone (`value = false`).
    ArmyAlive(ArmyId, bool),
    BuildingOwner(u16, u8),
    HasSpell { spell: u32, who: Who, all: bool },
}

/// An action (`then`), resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Set(String, VarValue),
    /// `value` added to a number variable, the result clamped to `min` and `max` when given.
    Add { name: String, value: i64, min: Option<i64>, max: Option<i64> },
    RandomVar(String, i64, i64),
    Dialog(String),
    GiveGold(i64),
    GiveItem(ItemId, Who),
    /// A unit of the hero's army (`named` 0: an ordinary one; else a named character's id).
    GiveUnit(UnitId, u16),
    GiveXp(i64, Who),
    Spawn { army: ArmyId, at: Tile, faction: u8, model: u8, troops: Vec<UnitId> },
    RemoveArmy(ArmyId),
    /// Razdor package feature: a DT battle with that army, opened as a meeting; field battles
    /// (`lua:`) are not supported.
    StartBattle(ArmyId),
    TeleportHero(Tile),
    TeleportArmy(ArmyId, Dest),
    SetFaction(Entity, u8),
    SetRelation(Entity, u8, i8),
    AddUnits(Entity, Vec<UnitId>),
    Cast { spell: u32, who: Who, until: Until },
    RemoveSpells(Who),
    ForgetSpell(u32),
    End(Ending),
    /// An army's goal (`None`: clear it).
    ArmyGoal { army: ArmyId, goal: Option<crate::rules::ai::goals::Goal> },
    ArmySpeed { army: ArmyId, percent: u32 },
    /// A named character leaves the holder (the hero's army, an army or a garrison).
    RemoveUnit { named: u16, who: Who },
    /// A diary entry of the package's quest `id` (its texts are keys), added or updated.
    Quest { id: String, title: String, text: String },
    /// The diary entry of the package's quest `id` is completed.
    CompleteQuest(String),
    /// The hero's squad healed to full, and its fallen members raised (`restore_army`).
    RestoreArmy,
    /// The hero's living squad lined up as the auto-arrange puts an army (`arrange_army`).
    ArrangeArmy,
    /// The map's looped music changes to this package file (`music`).
    Music(String),
    /// The running battle ends with no winner: the armies and the squad are put back as the battle began
    /// (`call_off_battle`). Outside a battle it does nothing.
    CallOffBattle,
    /// `wait_hours = n` (1 to 24): the player's wait of `n` hours starts once the screen is the world map with
    /// no window open (`Game::take_story_wait`). A later one replaces an earlier one; the story's end clears it.
    WaitHours(u32),
    /// `reveal = [x, y], radius = n`: the cells within `radius` of `at` come out of the dark (`Game::reveal`).
    Reveal { at: Tile, radius: i32 },
}

/// A trigger of a package's story, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub id: String,
    pub when: When,
    pub cond: Vec<Cond>,
    pub then: Vec<Act>,
    pub once: bool,
    pub chance: u8,
}

/// A choice of a dialog, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    /// A text key.
    pub text: String,
    pub cond: Vec<Cond>,
    pub then: Vec<Act>,
}

/// A dialog of a package's story, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogDef {
    pub id: String,
    /// Text keys.
    pub title: String,
    pub text: String,
    /// The unit whose portrait the window shows.
    pub speaker: Option<UnitId>,
    /// The package path of the picture the window shows in place of the speaker's portrait.
    pub picture: Option<String>,
    /// A scene: the window shows its picture in full (`scene = true`).
    pub scene: bool,
    pub choices: Vec<Choice>,
}

/// A picture of the package standing on the map (`[[picture]]` in map.toml): only a look.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPicture {
    pub cell: Tile,
    /// The PNG's path in the package.
    pub path: String,
    /// It shows only while each of these flags has its value; none: always.
    pub flags: Vec<(String, bool)>,
    /// A warm pool of this many cells while it shows, at night (0: none).
    pub light: f32,
}

/// The package's `[look]` of a map (map.toml): a look only, no rule reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapLook {
    /// The hour the light is held at; None: the player's light.
    pub hour: Option<f32>,
    /// The falling snow, 0 to 1; None: the player's weather.
    pub snow: Option<f32>,
    /// The `[[look.at]]` entries in order.
    pub at: Vec<LookAt>,
}

/// One `[[look.at]]` entry: what it changes while its flags hold.
#[derive(Clone, Debug, PartialEq)]
pub struct LookAt {
    /// As `MapPicture::flags`.
    pub flags: Vec<(String, bool)>,
    pub hour: Option<f32>,
    pub snow: Option<f32>,
}

/// The look of a map at this moment (`Game::story_look`): the hour and the snow, each None where
/// the player's settings apply.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LookNow {
    pub hour: Option<f32>,
    pub snow: Option<f32>,
}

/// A package's static story, compiled with the engine's ids.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Story {
    /// The declared variables: kind and default.
    pub vars: BTreeMap<String, (VarKind, VarValue)>,
    pub triggers: Vec<Trigger>,
    pub dialogs: Vec<DialogDef>,
    /// Texts by key, in the language the game shows.
    pub texts: BTreeMap<String, String>,
    /// The display names of the package's named characters: the k-th is `PACKAGE_BASE + k`.
    pub named: Vec<String>,
    /// The names (as the story writes them) of the armies and buildings it refers to, by id: for
    /// the trace.
    pub army_names: BTreeMap<ArmyId, String>,
    pub building_names: BTreeMap<u16, String>,
    /// The seed of the package generator (not zero).
    pub seed: u32,
    /// The ids of the triggers that name a map (`map = "…"`): their fired state belongs to that
    /// map, and a campaign keeps it with the map's state.
    pub scoped: BTreeSet<String>,
    /// The package's own pictures on this map.
    pub pictures: Vec<MapPicture>,
    /// The map's own look (`[look]`), when it has one.
    pub look: Option<MapLook>,
}

impl Story {
    /// No triggers, dialogs or pictures: attaching it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.triggers.is_empty() && self.dialogs.is_empty() && self.pictures.is_empty() && self.look.is_none()
    }

    /// The triggers that have a place on the map, in the package's order: where each waits (a
    /// cell or an area, a building, an army), and whether a `once` trigger already ran (`fired`
    /// is [`TriggerState::fired`]). Read-only: for the debug overlay and the package author's tools.
    pub fn placed(&self, fired: &BTreeSet<String>) -> Vec<Placed> {
        self.triggers
            .iter()
            .filter_map(|t| {
                let (kind, spot, army) = match &t.when {
                    When::HeroEnters(p) => ("hero_enters", Spot::Place(*p), None),
                    When::HeroEntersBuilding(b) => ("hero_enters_building", Spot::Building(*b), None),
                    When::BuildingCaptured(b) => ("building_captured", Spot::Building(*b), None),
                    When::BuildingLost(b) => ("building_lost", Spot::Building(*b), None),
                    When::HeroMeetsArmy(a) => ("hero_meets_army", Spot::Army(*a), Some(*a)),
                    When::BattleRound { .. } => return None,
                    When::ArmyArrives { army, at, building } => {
                        let spot = match (at, building) {
                            (Some((x, y)), _) => Spot::Place(Place::Cell(*x, *y)),
                            (None, Some(b)) => Spot::Building(*b),
                            (None, None) => return None,
                        };
                        ("army_arrives", spot, Some(*army))
                    }
                    _ => return None,
                };
                Some(Placed { id: t.id.clone(), kind, spot, army, fired: t.once && fired.contains(&t.id) })
            })
            .collect()
    }
}

/// Where a trigger of a package's story waits on the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// A cell (`[x, y]`) or an area (`[x, y, w, h]`).
    Place(Place),
    /// A building by its scenario id.
    Building(u16),
    /// An army, where it stands (`hero_meets_army`).
    Army(ArmyId),
}

/// A trigger with a place on the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    /// The trigger's id.
    pub id: String,
    /// The moment it waits for, as the package writes it (`hero_enters`, `hero_meets_army`, ...).
    pub kind: &'static str,
    pub spot: Spot,
    /// The army the trigger is about: the meeting's (its name is `Story::army_names`).
    pub army: Option<ArmyId>,
    /// A `once` trigger that already ran.
    pub fired: bool,
}

/// The story's state in the game: saved only while a story is attached ([`TriggerState::is_empty`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TriggerState {
    /// The variables' current values.
    pub vars: BTreeMap<String, VarValue>,
    /// The ids of the `once` triggers that ran.
    pub fired: BTreeSet<String>,
    /// The package generator's state.
    pub rng: u32,
    /// Dialogs queued and not yet handed to the interface. Each call hands its dialogs on, so
    /// this is empty between calls.
    pub dialogs: Vec<PendingDialog>,
    /// The package armies on the map, by id.
    pub spawned: BTreeSet<ArmyId>,
    /// The story's end, once a `victory` or `defeat` action ran.
    pub ended: Option<Ending>,
    /// The package file the map's music changed to (`music`), kept in saves; `None` until a `music`
    /// action ran. Old saves lack it and load with `None` (the struct's serde default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<String>,
    /// The hours of a `wait_hours` action not yet handed to the interface (`take_story_wait`). Never saved.
    #[serde(skip)]
    pub wait: Option<u32>,
    /// Goal arrivals queued until the AI's tick is over (see [`crate::rules::ai::goals`]); never saved.
    #[serde(skip)]
    pub arrivals: Vec<crate::rules::ai::goals::Arrival>,
    /// Buildings the player lost to the AI, queued until the AI's tick is over (`building_lost`);
    /// never saved.
    #[serde(skip)]
    pub lost: Vec<u16>,
    /// What the run did, with the game minute of each thing, while a trace is asked for
    /// (`razdor-pack sim --trace`). Never saved.
    #[serde(skip)]
    pub trace: Option<Vec<(u64, Trace)>>,
}

impl TriggerState {
    /// Nothing recorded: the game's save omits the field.
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
            && self.fired.is_empty()
            && self.rng == 0
            && self.dialogs.is_empty()
            && self.spawned.is_empty()
            && self.ended.is_none()
            && self.music.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::clock::MINUTES_PER_DAY;
    use crate::rules::content::{Content, HeroClass};
    use crate::rules::game::Game;
    use crate::rules::ai::real_maps::fingerprint;
    use crate::rules::save::{decode, encode, encode_json, meta_of, restore, SaveKind};
    use std::sync::Arc;

    fn demo() -> Arc<Content> {
        Arc::new(Content::builtin())
    }

    fn save_and_load(g: &Game) -> Game {
        let meta = meta_of(g, SaveKind::Manual, "test").unwrap();
        let bytes = encode(&meta, g).unwrap();
        let (m, loaded) = decode(&bytes).unwrap();
        restore(&m, loaded, demo(), None).unwrap()
    }

    /// A demo game with no story keeps no trigger state, so its save has no `triggers` key,
    /// and a save without the key loads with an empty state.
    #[test]
    fn a_default_demo_game_saves_without_the_triggers_key() {
        let g = Game::new(demo(), HeroClass::Knight);
        assert!(g.triggers.is_empty());
        let meta = meta_of(&g, SaveKind::Manual, "test").unwrap();
        let json = encode_json(&meta, &g).unwrap();
        assert!(!String::from_utf8_lossy(&json).contains("\"triggers\""));
        let (_, loaded) = decode(&encode(&meta, &g).unwrap()).unwrap();
        assert_eq!(loaded.triggers, TriggerState::default());
        let mut v = serde_json::to_value(&g).unwrap();
        assert!(v.get("triggers").is_none());
        v.as_object_mut().unwrap().remove("triggers");
        let old: Game = serde_json::from_value(v).unwrap();
        assert!(old.triggers.is_empty());
    }

    #[test]
    fn a_trigger_var_survives_a_save_and_a_load() {
        let mut g = Game::new(demo(), HeroClass::Knight);
        g.triggers.vars.insert("gold_bonus".to_string(), VarValue::Int(7));
        let loaded = save_and_load(&g);
        assert_eq!(loaded.triggers.vars.get("gold_bonus"), Some(&VarValue::Int(7)));
        assert_eq!(loaded.triggers, g.triggers);
    }

    #[test]
    fn the_music_survives_a_save_and_an_old_save_loads_without_it() {
        let mut g = Game::new(demo(), HeroClass::Knight);
        g.triggers.music = Some("music/feast.ogg".into());
        assert!(!g.triggers.is_empty(), "a changed music is recorded state");
        let loaded = save_and_load(&g);
        assert_eq!(loaded.triggers.music.as_deref(), Some("music/feast.ogg"));
        assert_eq!(loaded.triggers, g.triggers);
        // A save from before the field has no `music` key in its trigger state: it loads with none.
        let mut v = serde_json::to_value(&g).unwrap();
        v["triggers"].as_object_mut().unwrap().remove("music");
        let old: Game = serde_json::from_value(v).unwrap();
        assert_eq!(old.triggers.music, None);
        assert!(old.triggers.is_empty());
    }

    #[test]
    fn two_identical_thirty_day_demo_runs_hash_the_same() {
        // `ai::real_maps::fingerprint` (BTreeMap-ordered, run-independent), not
        // `recording::snapshot::state_hash`: two fresh games hash differently there (2026-12-01).
        assert!(TriggerState::default().is_empty());
        let run = || {
            let mut g = Game::new(demo(), HeroClass::Knight);
            g.pass_time(30.0 * MINUTES_PER_DAY as f32, &mut Vec::new());
            assert!(g.triggers.is_empty(), "a game without a story keeps no trigger state");
            fingerprint(&g)
        };
        assert_eq!(run(), run());
    }
}
