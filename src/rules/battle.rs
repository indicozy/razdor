//! Card battles, following the original's rules (original-mechanics/battle.md).
//!
//! Each side stands in a [`Formation`] (front, back and reserve rows). The turn order is the
//! original's descending initiative threshold: at each threshold the player's units are
//! scanned in army order, then the enemy's, and a unit whose initiative reaches the threshold
//! spends all its actions (`Manevres`) in a row. Every action costs one: an attack, a spell, a
//! step or a pass. Damage is deterministic, and so is the AI. Blessings, curses and other
//! modifiers last until the next turn starts. The battle ends when a side is gone, when a side
//! has only units that surrender, or after the first action of turn `BattleEndTurn`, which the
//! player wins if any of his units stand. There is no retreat.

use crate::local;
use std::sync::Arc;

use crate::i18n::tr;
use super::content::{Bonus, Build, Content, DrainRule, HeroClass, ItemId, MagicSchool, Nature, Stat, UnitId};
use super::experience::{self, Role, SideUnit};
use super::formation::{Formation, Row, Slot};
use super::units::{Stats, Unit};

/// Turn 1 starts its initiative scan here (4840ec); later turns start where the first unit of
/// the turn before acted.
const TURN_ONE_THRESHOLD: i32 = 75;
/// The knight's army takes this % of physical damage: the exe sets 80 when `[GlobalOptions]`
/// loads (4e4501), whatever the ini says.
const KNIGHT_PERCENT: i32 = 80;
/// Regeneration a poison sets: `Poison`, `PoisonS`, `PoisonArmorIgnore` (at most).
const POISON_REGEN: i32 = -20;
const STRONG_POISON_REGEN: i32 = -25;
const PIERCING_POISON_REGEN: i32 = -10;
/// `CtrPoison`: regeneration its melee attacker loses per hit (stacks).
const CTR_POISON_STEP: i32 = 20;
/// A `Poison` mage poisons when its power after protection is above this.
const MAGE_POISON_POWER: i32 = 15;
/// `Exhaustion`: points of every magic protection lost per hostile spell.
const EXHAUSTION_POINTS: i32 = 10;
/// `Drying`: extra damage of a hostile spell, % of the target's max HP.
const DRYING_PERCENT: i32 = 8;
/// `Fortify`: defence bonus per turn after the first, % of DefenceBlow, for up to 5 turns.
const FORTIFY_PERCENT: i32 = 25;
/// The older Community build's Fortify: DB × 20 / 100 (c25a51).
const OLD_FORTIFY_PERCENT: i32 = 20;
const FORTIFY_TURNS: i32 = 5;
/// Most steps [`Battle::auto_play_to_end`] plays (as the AI's simulated battles).
pub const AUTO_PLAY_STEPS: usize = 20_000;
/// `Splash`: the first hit's ×80% and the follow-ups' ×40%, the patch's 32-bit multiply-high
/// constants (see [`splash_scale`]).
const SPLASH_MAIN: u64 = 0xCCCC_CCCD;
const SPLASH_SIDE: u64 = 0x6666_6666;
/// The older Community build's Splash: the hit target ×70% and the neighbours ×30% (the
/// constants at c270c6, c27320, c27346, c2735d, c27383, c27397).
const OLD_SPLASH_MAIN: u64 = 0xB333_3333;
const OLD_SPLASH_SIDE: u64 = 0x4CCC_CCCD;
/// The Splash states (c26f16): the kind of action being splashed.
const SPLASH_MELEE: u8 = 1;
const SPLASH_SHOT: u8 = 2;
const SPLASH_MAGIC: u8 = 3;
const SPLASH_FRIENDLY: u8 = 4;
/// `Suicide`: the regeneration its unit is left with, which removes it at the next turn start.
const SUICIDE_REGEN: i32 = -99;
/// A side has at most 12 battle records.
pub(crate) const RECORDS: usize = 12;
/// The drain loader's floor for a type with magic power but no school: the unused slot of the
/// floor table holds these bytes (c28480).
const SCHOOLLESS_FLOOR: i32 = 16_777_215;
/// The floors of the original's drain block (0x484466–0x484683): Life 15, Elemental 15, Undead
/// Death 25. They are fixed in the exe, not read from `_Global.ini`.
const OLD_LIFE_FLOOR: i32 = 15;
const OLD_ELEMENTAL_FLOOR: i32 = 15;
const OLD_UNDEAD_DEATH_FLOOR: i32 = 25;
/// Community c25b63: the battle AI's factor for a melee target with 0 Manevres, 1.5 × the
/// number the four bytes at c25bc1 make (1 164 546 049).
const MANEVRES_0_FACTOR: f64 = 1_164_546_049.0 * 1.5;
/// `KillingStrike`: a target left at or below this % of max HP dies.
const KILLING_STRIKE_PERCENT: i32 = 25;
/// `Bleed`: the bleeding value a hit sets; each action start costs this % of AB + AS + MP.
const BLEED_PERCENT: i32 = 75;
/// The Community Update beta 1.2.1's Bleed: 66% of the largest of AB, AS and MP, not the sum
/// (beta fix97: 0x4792048).
const BETA_BLEED_PERCENT: i32 = 66;
/// `Stun`: initiative modifier lost per hit, % of the current initiative.
const STUN_PERCENT: i32 = 30;
/// The older Community build's Stun: melee −25% (c27e93), magic −21% (c26e44), shots none (the
/// shot path returns at 0x48b2cf).
const OLD_STUN_BLOW_PERCENT: i32 = 25;
const OLD_STUN_MAGIC_PERCENT: i32 = 21;
/// Beta 1.2.1's `Vanguard` (beta: 0x47901f0): the attack and defence percent of a living
/// own-side neighbour beside the unit: +25 with the neighbour's `Vanguard`, +33 with its
/// `Bastion`.
const BETA_VANGUARD_PERCENT: i32 = 25;
const BETA_VANGUARD_BASTION_PERCENT: i32 = 33;
/// Beta 1.2.1's `HoldLine` (beta: 0x47902a6): the attack and defence percent per living
/// `HoldLine` unit of the unit's own front or back row, itself included: +25 each.
const BETA_HOLD_LINE_PERCENT: i32 = 25;
/// Beta 1.2.1's `ArmorBreaker` per blow (beta: 0x479009f): this much of the defence goes.
const BETA_ARMOR_BREAKER_BLOW_PERCENT: i32 = 40;
/// Beta 1.2.1's blades (beta: 0x4790e64): a blow adds this many per ten thousand of the
/// attack past the target's protection; `HolyBlades` uses 66 against an Undead target (the
/// nature byte == 1 test, 0x47a3f90).
const BETA_BLADES_PER_TEN_THOUSAND: i32 = 33;
const BETA_BLADES_UNDEAD_PER_TEN_THOUSAND: i32 = 66;
/// Beta 1.2.1's `CtrPoison` (beta: 0x47905e1): the striker's poison stops at −15 instead of
/// stacking −20 a hit.
const BETA_CTR_POISON_REGEN: i32 = -15;

/// Which hit a Stun follows: a blow (melee or long strike), a shot or a spell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StunHit {
    Blow,
    Shot,
    Magic,
}

/// The percent of the target's initiative a Stun takes for `hit` in `build`; `None` for no
/// Stun. Community 1.2: 30% for every hit (c27e5a, c2899a, c26e1f).
fn stun_percent(build: Build, hit: StunHit) -> Option<i32> {
    if build.has_12_features() {
        return Some(STUN_PERCENT);
    }
    match hit {
        StunHit::Blow => Some(OLD_STUN_BLOW_PERCENT),
        StunHit::Shot => None,
        StunHit::Magic => Some(OLD_STUN_MAGIC_PERCENT),
    }
}
/// `Berserk`: attack modifier = this % of AB × the share of HP lost.
const BERSERK_PERCENT: i32 = 75;
/// `Flock`: attack modifier ± this % of AB (or AS).
const FLOCK_PERCENT: i32 = 25;
/// `Artillery` and `FirstShot`: initiative on turn 1, twice with building defence ≥ 10.
const FIRST_TURN_INITIATIVE: i32 = 30;
/// `FirstShot` on the older Community exe (the Evolution Mod's): a flat +60 on turn 1, with no
/// building-defence term. The turn-1 `ADD` of 0x3c at c26e9a (the 1.2 fix c28935 is absent).
const OLDER_FIRST_SHOT_INITIATIVE: i32 = 60;
/// `FateGift`: protections +20, regeneration +20, max HP +20%, initiative modifier +5.
const FATE_PROTECTION: i32 = 20;
const FATE_REGEN: i32 = 20;
const FATE_HP_PERCENT: i32 = 20;
const FATE_INITIATIVE: i32 = 5;
/// The beta 1.2.1's `FateGift` (beta: 0xc33749): each protection +25, and 25% of what the unit
/// began with on its attacks, defences, magic power, max HP and regeneration.
const BETA_FATE_PROTECTION: i32 = 25;
const BETA_FATE_PERCENT: i32 = 25;
/// The beta's `FateGift` raises a protection or the regeneration no further than this; one
/// already there or above stays as it is.
const BETA_FATE_CAP: i32 = 99;
/// Undead Death casters' magic power floor is raised by this.
const UNDEAD_DEATH_FLOOR: i32 = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Team {
    Player,
    Enemy,
}

impl Team {
    pub fn other(self) -> Team {
        match self {
            Team::Player => Team::Enemy,
            Team::Enemy => Team::Player,
        }
    }

    /// 0 for the player's side, 1 for the enemy's (the original's side order).
    pub fn index(self) -> usize {
        self as usize
    }

    pub const BOTH: [Team; 2] = [Team::Player, Team::Enemy];
}

/// How the battle went. There is no draw: at the turn limit the player wins if any of his
/// units stand (4c50ec has no other branch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ongoing,
    Victory,
    Defeat,
}

/// Why a finished battle ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndReason {
    /// A side has no units left.
    Wiped,
    /// The first action of turn `BattleEndTurn` was made.
    TurnLimit,
    /// Every remaining unit of this side has `Surrender > 0`: it gave up.
    Surrender(Team),
}

/// What a unit does to a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    /// Warrior strike at an enemy front cell in columns c−1..c+1.
    Melee,
    /// Warrior strike through three empty cells at the nearest front unit on either side:
    /// halves the target's defence; `FlankStrike` doubles the attack.
    LongStrike,
    Shot,
    /// Hostile magic damage: on a target that already has a negative modifier this turn.
    Strike,
    /// Hostile magic debuff: on a target without one.
    Curse,
    /// Friendly magic on a wounded ally.
    Heal,
    /// Friendly magic on anyone else.
    Bless,
}

impl ActionKind {
    /// The kind's number in a replay's record ([`crate::rules::recording::stream::MaxCode`]).
    pub(crate) fn code(self) -> u8 {
        match self {
            ActionKind::Melee => 0,
            ActionKind::LongStrike => 1,
            ActionKind::Shot => 2,
            ActionKind::Strike => 3,
            ActionKind::Curse => 4,
            ActionKind::Heal => 5,
            ActionKind::Bless => 6,
        }
    }

    pub fn from_code(c: u8) -> Option<ActionKind> {
        Some(match c {
            0 => ActionKind::Melee,
            1 => ActionKind::LongStrike,
            2 => ActionKind::Shot,
            3 => ActionKind::Strike,
            4 => ActionKind::Curse,
            5 => ActionKind::Heal,
            6 => ActionKind::Bless,
            _ => return None,
        })
    }

    pub fn is_physical(self) -> bool {
        matches!(self, ActionKind::Melee | ActionKind::LongStrike | ActionKind::Shot)
    }

    pub fn is_melee(self) -> bool {
        matches!(self, ActionKind::Melee | ActionKind::LongStrike)
    }

    pub fn is_hostile(self) -> bool {
        !matches!(self, ActionKind::Heal | ActionKind::Bless)
    }

    pub fn label(self) -> &'static str {
        match self {
            ActionKind::Melee => tr("strike"),
            ActionKind::LongStrike => tr("long strike"),
            ActionKind::Shot => tr("shoot"),
            ActionKind::Strike => tr("magic strike"),
            ActionKind::Curse => tr("curse"),
            ActionKind::Heal => tr("heal"),
            ActionKind::Bless => tr("bless"),
        }
    }
}

/// Stat changes: of a blessing (positive) or curse (negative), or a unit's per-turn
/// modifiers (`actions` unused there).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Buff {
    /// Added to melee and ranged attack (only those the unit has).
    pub attack: i32,
    /// Added to melee and ranged defence.
    pub defence: i32,
    pub initiative: i32,
    /// Actions left this turn (Elemental magic).
    pub actions: i32,
}

impl Buff {
    pub fn is_empty(&self) -> bool {
        *self == Buff::default()
    }

    /// "Attack -3, Defence -5".
    pub fn describe(&self) -> String {
        let parts: Vec<String> = [
            (tr("Attack"), self.attack),
            (tr("Defence"), self.defence),
            (tr("Initiative"), self.initiative),
            (tr("Actions"), self.actions),
        ]
        .iter()
        .filter(|(_, v)| *v != 0)
        .map(|(n, v)| format!("{n} {v:+}"))
        .collect();
        parts.join(", ")
    }

    fn negative(&self) -> bool {
        self.attack < 0 || self.defence < 0 || self.initiative < 0
    }
}

/// The expected effect of an action, for hover previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    Damage(i32),
    Heal(i32),
    Buff(Buff),
}

/// The battle AI's view of a unit (4836cc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AiRole {
    Warrior,
    Shooter,
    Mage,
}

/// Community beta 1.2.1: the three marks a marked unit's hit can put on its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MarkKind {
    Amok,
    Taunt,
    Control,
}

/// A mark on a unit (beta: 0x47a6083): `by` is the record index of the fighter that put it,
/// `until` the last round it lasts, 0 for the end of the battle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Mark {
    kind: MarkKind,
    until: u32,
    by: usize,
}

#[derive(Debug)]
pub struct Fighter {
    pub unit: UnitId,
    pub name: String,
    pub team: Team,
    pub hp: i32,
    pub slot: Slot,
    /// The player's hero (squad index 0).
    pub is_hero: bool,
    /// Index into the player's squad, for writing results back.
    pub squad_index: Option<usize>,
    /// The named character it is (unit +0x14), 0 for none: its strip is the blue one.
    pub named: u16,
    pub level: i32,
    /// XP towards the next level as the battle began (for display).
    pub xp: i32,
    /// The unit's «Не напоминать» switch (`Unit::sign_off`), for the experience card's «+». Razdor's own.
    pub sign_off: bool,
    /// Battle stats: the start of the battle (level, items, potions, spells) plus what the
    /// battle changed for good (EternalGift, ArmorBreaker, Bastion, Exhaustion …).
    pub base: Stats,
    /// Current stats: base with this turn's modifiers and the drained magic power.
    pub stats: Stats,
    /// The stats the unit began the battle with (after the deployment): the cards show
    /// every gain or loss against them.
    pub at_start: Stats,
    /// The stats as the battle record was made (beta: 0x498615), before Garrison's and Bastion's
    /// doubling: the beta 1.2.1's `FateGift` takes its parts from them.
    own: OwnStats,
    /// Magic power left after the per-turn drain.
    pub power: i32,
    /// This turn's attack, defence and initiative modifiers (blessings, curses, Stun,
    /// Berserk, Fortify, Flock …). Every turn start sets them to 0.
    pub mods: Buff,
    /// The items the unit wears (an enemy's too), for the panel.
    pub items: [Option<ItemId>; crate::rules::items::MAX_SLOTS],
    /// The unit's lasting world spells and its life loss as the battle began, for the cards'
    /// spell badges (the battle cards read the unit records, 493a64).
    pub spells: [Option<crate::rules::units::SpellSlot>; crate::rules::units::SPELL_SLOTS],
    pub drain: i32,
    /// Drank a potion before the battle (its sign on the card, unit +0xc4).
    pub potion: bool,
    /// Blessed or cursed this turn.
    pub blessed: bool,
    pub cursed: bool,
    /// Actions left this turn.
    pub actions: i32,
    /// The current initiative (+0x95), which the turn order reads with the modifier: the base
    /// initiative as of the turn start, with the turn-1 Artillery and FirstShot +30. It is
    /// not a modifier, so it does not count where the original reads the initiative modifier
    /// (the Elemental AI's haste test). An EternalGift change to the base initiative waits
    /// for the next turn start (the original's).
    cur_initiative: i32,
    /// Regeneration % per turn; a poison replaces it with a negative value.
    pub regen: i32,
    /// Community `Bleed`: % of AB + AS + MP lost at each action start (0 = not bleeding).
    pub bleed: i32,
    /// Community `LifeDebt` (beta: 0x4791461): the damage of a hit goes to the debt instead of
    /// the HP, and the regeneration drops by the rise of the owed percent.
    debt: i32,
    /// The owed percent of the debt: min(999, (100 × debt + max/2) / max). At the unit's own
    /// regeneration (beta: 0x4791504) it returns to the regeneration, the debt comes due and
    /// both go back to 0.
    owed: i32,
    /// May still move into or out of the reserve this turn.
    reserve_move: bool,
    /// Community `Suicide`: struck its blow and waits for its removal. Its HP is 0 (unless its
    /// vampirism gave some back), it has no actions, it cannot be targeted, but it still
    /// holds its cell and counts in its side's list until a removal.
    pub suicided: bool,
    /// `Surrender` of its type; a side left with only such units gives up.
    pub surrender: i32,
    /// Left the field by surrendering.
    pub surrendered: bool,
    /// The Community beta 1.2.1 mark this unit carries (Amok, Taunt, Control; 0x47a6083).
    mark: Option<Mark>,
    /// Tactical cost at the start (experience.md §1), for the sides' strength.
    pub tactical: i32,
    /// Role in the side's strength sum, set at the start.
    pub role: Role,
    /// For the XP share: attacks and spells made, all actions taken (moves and passes too)
    /// and hit points lost through the damage routine (48a354): counter blows, preventive
    /// strikes, poison, bleeding and the Community side effects write the HP directly and do
    /// not count, as in the original.
    pub useful: i32,
    pub taken: i32,
    pub lost: i32,
    ai_power: i32,
    ai_role: AiRole,
}

/// What the beta 1.2.1's `FateGift` remembers of a unit ([`Fighter::own`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct OwnStats {
    attack_blow: i32,
    attack_shot: i32,
    defence_blow: i32,
    defence_shot: i32,
    power: i32,
    hits: i32,
    regen: i32,
}

impl OwnStats {
    fn of(s: &Stats) -> OwnStats {
        OwnStats {
            attack_blow: s[Stat::AttackBlow],
            attack_shot: s[Stat::AttackShot],
            defence_blow: s[Stat::DefenceBlow],
            defence_shot: s[Stat::DefenceShot],
            power: s[Stat::MagicPower],
            hits: s[Stat::Hits],
            regen: s[Stat::Regen],
        }
    }
}

impl Fighter {
    fn new(content: &Content, unit: &Unit, team: Team, squad_index: Option<usize>) -> Fighter {
        let mut base = unit.stats(content);
        // One bonus per unit: each worn item with a bonus overwrites the unit's, the last one
        // wins (4919f0).
        if let Some(b) = base.bonuses.last().cloned().filter(|_| !content.experimental.simultaneous_bonuses) {
            base.bonuses = vec![b];
        }
        Fighter {
            unit: unit.def,
            name: unit.name(content).to_string(),
            team,
            hp: unit.hp.min(base.max_hp()),
            slot: unit.slot,
            is_hero: squad_index == Some(0),
            named: unit.named,
            squad_index,
            level: unit.level,
            xp: unit.xp,
            sign_off: unit.sign_off,
            power: base[Stat::MagicPower],
            regen: base[Stat::Regen],
            stats: base.clone(),
            at_start: base.clone(),
            own: OwnStats::of(&base),
            base,
            mods: Buff::default(),
            items: unit.items,
            spells: unit.spells,
            drain: unit.drain,
            potion: !unit.potions.is_empty(),
            blessed: false,
            cursed: false,
            actions: 0,
            cur_initiative: 0,
            bleed: 0,
            debt: 0,
            owed: 0,
            reserve_move: true,
            suicided: false,
            // A byte: the side test is "not 0" and the mana adds the bytes (48b6ba, 48bfb4).
            surrender: content.unit(unit.def).surrender as u8 as i32,
            surrendered: false,
            mark: None,
            tactical: 1,
            role: Role::Melee,
            useful: 0,
            taken: 0,
            lost: 0,
            ai_power: 0,
            ai_role: AiRole::Warrior,
        }
    }

    pub fn alive(&self) -> bool {
        self.hp > 0
    }

    /// Still in its side's list of records: alive, or a `Suicide` unit not removed yet.
    pub fn listed(&self) -> bool {
        self.alive() || self.suicided
    }

    /// On the field and able to be targeted or to act: alive and not waiting for removal.
    fn standing(&self) -> bool {
        self.alive() && !self.suicided
    }

    pub fn max_hp(&self) -> i32 {
        self.stats.max_hp()
    }

    /// Poisoned (or otherwise losing HP each turn).
    pub fn poisoned(&self) -> bool {
        self.regen < 0
    }

    /// Any negative attack, defence or initiative modifier this turn: a hostile mage strikes
    /// it instead of cursing.
    pub fn weakened(&self) -> bool {
        self.mods.negative()
    }

    fn is_warrior(&self) -> bool {
        self.base[Stat::AttackBlow] > 0
    }

    fn is_shooter(&self) -> bool {
        self.base[Stat::AttackShot] > 0
    }

    fn has_attack(&self) -> bool {
        self.is_warrior() || self.is_shooter()
    }

    fn has(&self, b: Bonus) -> bool {
        self.base.has(&b)
    }

    fn wounded(&self) -> bool {
        self.hp < self.max_hp()
    }
}

/// The result of one action, for the UI to animate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub target: usize,
    pub kind: ActionKind,
    /// Damage dealt or HP restored.
    pub amount: i32,
    /// Blessing or curse applied.
    pub buff: Buff,
    pub killed: bool,
    /// Counterblow (after) and PreventiveStrike (before) damage taken by the actor, summed
    /// over the Splash follow-ups.
    pub counter: Option<i32>,
    /// The actor is down: killed a `DeathCurse`/`Ghost` unit, fell to the counterblow, the
    /// preventive strike or its bleeding, or it is a `Suicide` unit at 0 HP.
    pub actor_died: bool,
    /// Community `Splash`: the neighbours' damage or healing (fighter, amount).
    pub splash: Vec<(usize, i32)>,
}

impl Hit {
    fn new(target: usize, kind: ActionKind) -> Hit {
        Hit { target, kind, amount: 0, buff: Buff::default(), killed: false, counter: None, actor_died: false, splash: Vec::new() }
    }
}

/// One AI action, for the UI to animate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Act { actor: usize, hit: Hit },
    Move { actor: usize, from: Slot, to: Slot },
    /// One action passed.
    Wait { actor: usize },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ActionError {
    NotDeploying,
    InvalidTarget,
    NotYourTurn,
}

/// A unit's share of the XP after the battle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XpAward {
    pub fighter: usize,
    pub xp: i32,
}

/// A side as the battle began, for the XP pool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SideStart {
    pub strength: i64,
    pub hp: i64,
    pub count: usize,
}

/// Where a player's unit ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FighterResult {
    pub squad_index: usize,
    /// 0 when dead. A fallen hero whose army survived comes back with 1.
    pub hp: i32,
    pub slot: Slot,
}

/// A cell the AI's front-row fallback may pick (489549).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrontPick {
    Move(Slot),
    Own,
    Cast(usize, ActionKind),
}

/// What the AI does with the active unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    Act(usize, ActionKind),
    Move(Slot),
    Pass,
}

/// The Community `Splash` state, globals in `.mod` (c26f16 …): the kind of action being
/// splashed (0 for none), the primary target's side, row and column, the follow-ups made, the
/// two neighbours already taken, and the attacker's column at its last melee hit (c273c4).
#[derive(Clone, Copy, Debug, Default, Hash)]
struct Splash {
    state: u8,
    line: Option<(Team, Row)>,
    col: i32,
    count: u8,
    left: bool,
    right: bool,
    actor_col: i32,
}

/// The Community patch's globals that outlive a battle (`.mod`), shared by every battle, the
/// AI's off-screen ones included. Nothing resets them between battles and saves do not hold
/// them, as in the original.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PatchGlobals {
    /// `Hunger`: the living count stored at each removal (c252e4) and the value the Hunger
    /// units last saw (c2525f). Both are 3 in the file.
    pub hunger_counter: usize,
    pub hunger_seen: usize,
    /// Both living counts summed, of the battle object of the battle on screen (668cf8): the
    /// player's battle and its pre-simulation. An off-screen battle's removal stores this.
    pub screen_living: usize,
    /// The two side blocks the battle on screen is built from (669df8, 66a64c), whose living
    /// counts `Flock` compares: refreshed after each of its actions only (48bb10).
    pub side_blocks: [usize; 2],
}

impl PatchGlobals {
    const START: PatchGlobals = PatchGlobals { hunger_counter: 3, hunger_seen: 3, screen_living: 0, side_blocks: [0; 2] };
}

local! {
    static PATCH: std::cell::Cell<PatchGlobals> = const { std::cell::Cell::new(PatchGlobals::START) };
}

/// The Community patch's globals now.
pub fn patch_globals() -> PatchGlobals {
    PATCH.with(|g| g.get())
}

/// Puts the patch's globals back as they were (a custom battle leaves them as it found them,
/// so it changes nothing in a campaign).
pub fn set_patch_globals(g: PatchGlobals) {
    PATCH.with(|p| p.set(g));
}

fn patch_update(f: impl FnOnce(&mut PatchGlobals)) {
    PATCH.with(|g| {
        let mut v = g.get();
        f(&mut v);
        g.set(v);
    });
}

/// The Splash factors (main, follow-up) of `build`: 80% and 40% in Community 1.2, 70% and 30% in
/// the older build.
fn splash_factors(build: Build) -> (u64, u64) {
    if build.has_12_features() { (SPLASH_MAIN, SPLASH_SIDE) } else { (OLD_SPLASH_MAIN, OLD_SPLASH_SIDE) }
}

/// `x` × 80% or × 40% as the patch computes it (c270ae, c27337, c27374): a 32-bit unsigned
/// multiply-high. 80% is exactly ⌊0.8x⌋; the 40% constant is a hair low, so a multiple of 5
/// gives one less (10 → 3, 100 → 39). Razdor fixes the original's bug: the multiply is
/// unsigned there, so a negative `x` wrapped (×80% gave a huge negative value, ×40% about
/// +1.7 billion); here a negative `x` scales as its absolute value does, sign kept.
fn splash_scale(x: i32, factor: u64) -> i32 {
    let scaled = ((x.unsigned_abs() as u64 * factor) >> 32) as i32;
    if x < 0 { -scaled } else { scaled }
}

/// What one run of an action's case did to its target.
struct Struck {
    kind: ActionKind,
    amount: i32,
    buff: Buff,
    killed: bool,
}

impl Struck {
    fn new(kind: ActionKind) -> Struck {
        Struck { kind, amount: 0, buff: Buff::default(), killed: false }
    }
}

pub struct Battle {
    content: Arc<Content>,
    pub formation: Formation,
    pub fighters: Vec<Fighter>,
    /// Battle turn, 1-based once the fight starts.
    pub round: u32,
    pub log: Vec<String>,
    /// Whether the log is kept: a simulated battle (the AI's off-screen fights) keeps none, its
    /// text is never shown, so it is not even made.
    log_on: bool,
    /// The side that started the fight. The original gives its +1 initiative to the player
    /// whoever attacks, so this is for information only.
    pub attacker: Team,
    building_defence: [i32; 2],
    /// The building defence the sides' unit strengths were worked out with, when it is not
    /// [`Battle::building_defence`]: an AI army's cached strengths (+0x1ae) keep the defence
    /// of its last recount (0x4a16d4), which the battle side copies as they are (49855c).
    strength_defence: [Option<i32>; 2],
    /// A side whose unit strengths were last counted from their level stats, without the
    /// items they wear: a ruins' garrison recounted at the map load before its items are
    /// given out (0x4b53dd, then 0x4a273c at 0x4b55aa), until its next recount.
    bare_strengths: [bool; 2],
    /// A side whose army's first unit is of the Knight type (49855c): it takes
    /// [`KNIGHT_PERCENT`] of physical damage, an AI lord's army as well as the player's.
    knight: [bool; 2],
    /// Lab only (`Config::OrigPlain`, [`Battle::use_plain_roles`]): a side whose battle AI
    /// roles are worked out without the bonus adds ([`experience::role_plain`]). Never set in
    /// a real battle, so it is not saved or recorded.
    plain_roles: [bool; 2],
    /// Each side's grid cells that exist (not blocked, −1 in the original), by row and
    /// column. The enemy keeps the wide row's blocks (48395c); the player's grid is rebuilt
    /// from his army's formation, which turns its blocked cells into open ones (4d2233). A
    /// collapse copies a row's blocks forward with its units (48a170).
    cells: [[[bool; 6]; 3]; 2],
    /// Mean base initiative of each side at the start of this turn (1 when 0), for the
    /// Elemental AI (4840ec).
    mean_initiative: [f64; 2],
    deploying: bool,
    /// Ended by the turn limit or a surrender (a wiped-out side needs no flag).
    ended: Option<EndReason>,
    /// The initiative scan: threshold, the threshold of the turn's first actor, and the
    /// cursor (side, position among the side's living units).
    threshold: i32,
    first_threshold: i32,
    cursor: (usize, usize),
    current: Option<usize>,
    /// Both sides at the start ([`Battle::begin`]).
    start: [SideStart; 2],
    /// The beaten army's experience correction for the player's XP (100 for a garrison).
    xp_correction: i32,
    /// The beta's function 31, kind 1 (0x48b4637): the reward rule's value scales the
    /// player's battle XP inside the float product (`None`: no rule, as today).
    reward_scale: Option<i32>,
    /// The beta's function 31, kind 2: the reward rule's value caps every unit's XP.
    reward_cap: Option<i32>,
    /// A battle on screen (4ed424): only there do melee, shots and hostile spells record a
    /// Splash, and only its actions refresh Flock's side blocks. False for AI-vs-AI battles
    /// and the pre-simulation.
    interactive: bool,
    /// Played in the battle object of the battle on screen (668cf8): the player's battle and
    /// its pre-simulation, not the AI's off-screen battles. Its removals set Hunger's counter
    /// from its own living counts.
    screen_object: bool,
    /// Community `Splash` in progress.
    splash: Splash,
    /// Community `NoHeal` marks, by side and record index (c29600): they stay on the index
    /// when a death moves the records, so a mark can pass to another unit.
    crippled: [[bool; RECORDS]; 2],
    /// The AI's level (battle B+5): 1 normally, 2 with "improved enemy AI" (`OptValue9`), 0
    /// between AI armies. It decides when a target counts as killable.
    pub(crate) ai_level: u8,
    /// Mana a side's surrender gives the winner.
    surrender_mana: [i32; 2],
    /// The HP of each side's unit records beyond its units, as the side's buffer held them
    /// when the battle was set up (the off-screen battles' static sides 0xc081ac and
    /// 0xc08a00 keep what their last use left there; 0 for the battle on screen), and each
    /// side's count of units at the start: the killable test's wrong-side read (486d03)
    /// can land beyond the units ([`Battle::set_side_records`]).
    stale: [[i32; RECORDS]; 2],
    start_count: [usize; 2],
    /// The kill tests that read an old record (side, record index, damage, killable), for
    /// the AI's cache of simulated battles: the battle plays the same from any records that
    /// give the same answers.
    stale_reads: std::cell::RefCell<Vec<(usize, usize, i32, bool)>>,
    /// The pre-simulation (48b75c): played before the first turn unless switched off.
    predict: bool,
    /// Each side's HP lost in the pre-simulation, the predicted loss of the XP pool (side +8).
    predicted: [i64; 2],
    /// Each side's HP lost this turn, and the most it lost in one turn before this one (side
    /// +0x10, +0x14; the turn in progress at the end is never counted).
    turn_lost: [i64; 2],
    max_turn_lost: [i64; 2],
    /// Cells of the player's army formation held by units that do not fight (the dead, and
    /// the unpaid when he attacks): the original's start fix sees them (4d2141).
    bench: Vec<Slot>,
    /// The player's fighters' cells as the deployment left them (squad index, cell), taken when
    /// the battle begins before the start fix ([`Battle::deployed`]): what `Game::settle_battle`
    /// returns the army to with `keep_formation`, so a rearrangement before the first action counts.
    deployed: Vec<(usize, Slot)>,
    /// The player's units sitting out this fight («Не участвует в этом бою», the owner's decision
    /// of 2026-11-15, [`Battle::sit_out`]): out of `fighters` (no turn, no target, no XP, no
    /// damage) and in squad order. Each keeps its cell as bench and is drawn dimmed there.
    sitting: Vec<Fighter>,
    /// The cheat console's `god` (`rules::cheats`): the player's units take no damage. Off
    /// in the pre-simulation.
    pub god: bool,
    /// Razdor's «Максимум» for the computer's side of the battle on screen
    /// ([`Battle::set_max_ai`], the owner's request); the rules never read it.
    max_ai: bool,
    /// The experimental «Максимум бережёт магов» (`Settings::max_guard`, [`Battle::set_max_guard`]):
    /// the rules never read it.
    max_guard: bool,
    /// The battle's number in its game (`Game::battles`, 0 for a battle no game started) and
    /// how many of the enemy's «Максимум» decisions were applied so far ([`Battle::apply_max`]):
    /// what a replay's record names them by (`rules::recording`). Not part of the rules.
    pub(crate) ordinal: u32,
    pub(crate) decisions: u32,
    /// What the battle is fought for, as «Максимум» weighs it ([`MaxStakes`]; Razdor's rule,
    /// the owner's decision of 2026-10-19); the rules never read it.
    max_stakes: MaxStakes,
}

/// A fighter in its side's strength sum.
fn side_unit(f: &Fighter) -> SideUnit {
    SideUnit { tactical: f.tactical, hp: f.hp, max_hp: f.max_hp(), row: f.slot.row, role: f.role }
}

/// Bonuses that give +1 action on the first turn (48431a).
const FAST_START: [Bonus; 3] = [Bonus::HorseAtack, Bonus::OldVampirsGist, Bonus::FastDead];
/// Piercing: the unit's own defence counts 0 (485908, hooks c2a27c and c2a3bf). Building
/// defence (and Row2Def against shots) still count.
const PIERCE_MELEE: [Bonus; 4] = [Bonus::ArmorIgnore, Bonus::VampirsGist, Bonus::OldVampirsGist, Bonus::PoisonArmorIgnore];
const PIERCE_SHOT: [Bonus; 3] = [Bonus::ArmorIgnore, Bonus::Artillery, Bonus::PoisonArmorIgnore];

/// A blessing of power `p` in `school` on a unit that has an attack (before the target's
/// nature and attack are taken into account). `magic_moves` is the caster type's `MagicMoves`
/// key, the cap on the Elemental actions (a key of 0 counts as 3).
pub fn bless_effect(o: &super::content::GlobalOptions, school: MagicSchool, p: i32, magic_moves: i32) -> Buff {
    let (bm, bn, w) = (o.bless_main_spell.max(1), o.bless_next_spell.max(1), o.wizard_main_spell.max(1));
    match school {
        MagicSchool::Life => Buff { defence: 3 * p / (2 * bm) + 1, attack: 3 * p / (2 * bn), ..Buff::default() },
        MagicSchool::Elemental => Buff { actions: actions_for(o.build, p, magic_moves), initiative: p / w + 1, ..Buff::default() },
        MagicSchool::Death => Buff { attack: p / bm + 1, defence: p / bn, ..Buff::default() },
    }
}

/// A curse of hostile power `p` (already reduced by the target's protection) in `school`,
/// on a unit that has an attack. `magic_moves` caps the Elemental actions (a key of 0 counts 3).
pub fn curse_effect(o: &super::content::GlobalOptions, school: MagicSchool, p: i32, magic_moves: i32) -> Buff {
    let (cm, cn, w) = (o.curse_main_spell.max(1), o.curse_next_spell.max(1), o.wizard_main_spell.max(1));
    // Life divides by the integer ⅔ of CurseMainSpell (4ed3a8) and a fixed 10 (4ed3b0).
    let life = (2 * cm / 3).max(1);
    match school {
        MagicSchool::Life => Buff { defence: -(p / life + 1), attack: -(p / 10), ..Buff::default() },
        MagicSchool::Elemental => Buff { actions: -actions_for(o.build, p, magic_moves), initiative: -(1 + p / w), ..Buff::default() },
        MagicSchool::Death => Buff { attack: -(1 + p / cm), defence: -(p / cn), ..Buff::default() },
    }
}

/// The beta 1.2.1's enchant (beta: 0x4790fe6): a curse-like effect of hostile power `p` (after
/// the target's protection) in `school` that a physical hit carries. No actions; the curse's
/// divisors.
fn enchant_effect(o: &super::content::GlobalOptions, school: MagicSchool, p: i32) -> Buff {
    let (cm, cn, w) = (o.curse_main_spell.max(1), o.curse_next_spell.max(1), o.wizard_main_spell.max(1));
    // Life divides by the integer ⅔ of CurseMainSpell (4ed3a8) and a fixed 10 (4ed3b0).
    let life = (2 * cm / 3).max(1);
    match school {
        MagicSchool::Life => Buff { defence: -(p / life + 1), attack: -(p / 10), ..Buff::default() },
        MagicSchool::Death => Buff { attack: -(1 + p / cm), defence: -(p / cn), ..Buff::default() },
        MagicSchool::Elemental => Buff { initiative: -(1 + p / w), ..Buff::default() },
    }
}

/// `f(P)` of mechanics.md 3.3: actions added or removed by Elemental magic (Community 1.2).
fn actions_of_power(p: i32) -> i32 {
    match p {
        ..=19 => 0,
        20..=44 => 1,
        45..=99 => 2,
        _ => 3,
    }
}

/// The beta 1.2.1's steps (0x48b716b): Community 1.2's 3 carried on to 4, 5 and 6.
fn beta_actions_of_power(p: i32) -> i32 {
    match p {
        ..=19 => 0,
        20..=44 => 1,
        45..=99 => 2,
        100..=224 => 3,
        225..=499 => 4,
        500..=999 => 5,
        _ => 6,
    }
}

/// [`actions_of_power`] for `build`. The older build's steps (483680): 20–44 → 1, 45–99 → 2,
/// 100–255 → 3, anything else → 0. The beta 1.2.1 runs its own steps (0x48b716b), never above
/// the caster type's `MagicMoves` (a key of 0 counts as 3).
fn actions_for(build: Build, p: i32, magic_moves: i32) -> i32 {
    if build.has_beta_features() {
        let cap = if magic_moves == 0 { 3 } else { magic_moves };
        return beta_actions_of_power(p).min(cap);
    }
    if build.has_12_features() {
        return actions_of_power(p);
    }
    match p {
        20..=44 => 1,
        45..=99 => 2,
        100..=255 => 3,
        _ => 0,
    }
}

fn god_bonus(s: &Stats) -> i32 {
    10 * i32::from(s.has(&Bonus::GodAnger)) + 20 * i32::from(s.has(&Bonus::GodStrike))
}

/// `n / d` rounded half to even, as Delphi's `Round`.
fn round_even(n: i64, d: i64) -> i64 {
    let (q, r) = (n.div_euclid(d), n.rem_euclid(d));
    match (2 * r).cmp(&d) {
        std::cmp::Ordering::Less => q,
        std::cmp::Ordering::Greater => q + 1,
        std::cmp::Ordering::Equal => q + (q & 1),
    }
}

/// `n / d` rounded half away from zero, as the Community `LifeDebt` settlement rounds
/// (beta: 0x4791504), not Delphi's `Round`.
fn round_away(n: i64, d: i64) -> i64 {
    let (q, r) = (n / d, n % d);
    if 2 * r.unsigned_abs() >= d.unsigned_abs() {
        q + n.signum()
    } else {
        q
    }
}

impl Battle {
    /// `player` entries are (squad index, unit); squad index 0 is the hero. Starts in the
    /// deploy phase; call [`Battle::begin`] to fight.
    pub fn new(content: Arc<Content>, player: &[(usize, &Unit)], enemies: &[Unit], attacker: Team) -> Battle {
        let mut fighters: Vec<Fighter> =
            player.iter().map(|&(idx, u)| Fighter::new(&content, u, Team::Player, Some(idx))).collect();
        fighters.extend(enemies.iter().map(|u| Fighter::new(&content, u, Team::Enemy, None)));
        let knight_led = |u: Option<&Unit>| u.is_some_and(|u| HeroClass::of_unit(u.def) == Some(HeroClass::Knight));
        let knight = [knight_led(player.first().map(|p| p.1)), knight_led(enemies.first())];
        let formation = content.formation;
        let mut cells = [[[false; 6]; 3]; 2];
        for (t, side) in cells.iter_mut().enumerate() {
            for (r, &row) in [Row::Front, Row::Back, Row::Reserve].iter().enumerate() {
                for c in 0..formation.cols.min(6) {
                    let open = formation.rows().contains(&row);
                    side[r][c as usize] = open && (t == Team::Player.index() || formation.contains(Slot::new(row, c)));
                }
            }
        }
        let mut b = Battle {
            formation: content.formation,
            content,
            fighters,
            round: 0,
            log: Vec::new(),
            log_on: true,
            attacker,
            building_defence: [0; 2],
            strength_defence: [None; 2],
            bare_strengths: [false; 2],
            knight,
            plain_roles: [false; 2],
            cells,
            mean_initiative: [1.0; 2],
            deploying: true,
            ended: None,
            threshold: 0,
            first_threshold: 0,
            cursor: (0, 0),
            current: None,
            start: [SideStart::default(); 2],
            xp_correction: 100,
            reward_scale: None,
            reward_cap: None,
            interactive: true,
            screen_object: true,
            splash: Splash::default(),
            crippled: [[false; RECORDS]; 2],
            ai_level: 1,
            surrender_mana: [0; 2],
            stale: [[0; RECORDS]; 2],
            start_count: [0; 2],
            stale_reads: Default::default(),
            predict: true,
            predicted: [0; 2],
            turn_lost: [0; 2],
            max_turn_lost: [0; 2],
            bench: Vec::new(),
            deployed: Vec::new(),
            sitting: Vec::new(),
            god: false,
            max_ai: false,
            max_guard: false,
            ordinal: 0,
            decisions: 0,
            max_stakes: MaxStakes::Campaign,
        };
        b.fit_to_formation();
        b
    }

    /// Units standing outside the formation (a blocked cell of the wide row, an old save) or
    /// on a taken cell move to the first free one.
    fn fit_to_formation(&mut self) {
        for team in Team::BOTH {
            let mut taken: Vec<Slot> = Vec::new();
            for i in 0..self.fighters.len() {
                let f = &self.fighters[i];
                if f.team != team {
                    continue;
                }
                let slot = if self.formation.contains(f.slot) && !taken.contains(&f.slot) {
                    Some(f.slot)
                } else {
                    self.formation.free_slot(&taken, f.base.preferred_row())
                };
                if let Some(s) = slot {
                    self.fighters[i].slot = s;
                    taken.push(s);
                }
            }
        }
    }

    /// The experience correction (percent) of the army the player fights: it scales the
    /// player's XP (experience.md §3). A garrison's is 100.
    pub fn set_xp_correction(&mut self, percent: i32) {
        self.xp_correction = percent;
    }

    /// The beta's function 31 (0x48b4637): kind 1's value scales the player's XP inside the
    /// float product, kind 2's caps every unit's XP after it; `None` leaves the number as
    /// today.
    pub fn set_reward_rules(&mut self, scale: Option<i32>, cap: Option<i32>) {
        self.reward_scale = scale;
        self.reward_cap = cap;
    }

    /// A battle between AI armies, played off screen in a battle object of its own: no
    /// `Splash` follow-ups but for heals and blessings, and the AI counts a target as
    /// killable only by one hit (B+5 = 0).
    pub fn set_simulation(&mut self) {
        self.interactive = false;
        self.screen_object = false;
        self.ai_level = 0;
        self.log_on = false;
    }

    /// The cells of the player's army formation whose units stay out of the battle (the dead,
    /// the unpaid of an attack). They count for the start fix in [`Battle::begin`].
    pub fn set_bench(&mut self, cells: Vec<Slot>) {
        self.bench = cells;
    }

    /// The player's units sitting out this fight (`Battle::sit_out`), in squad order. They are
    /// not in `fighters`; the screen draws them dimmed in their cells.
    pub fn sitting(&self) -> &[Fighter] {
        &self.sitting
    }

    /// Deploy phase only (the owner's decision of 2026-11-15, «Не участвует в этом бою»): the
    /// player's unit with squad index `squad` sits out this fight (`out`), or fights again. A unit
    /// out is not a fighter: it has no turn, is no target, earns no XP and takes no damage. Its
    /// cell becomes bench, so nobody moves onto it and the start fix counts it as somebody
    /// (`begin`). Fighting again puts its record back in squad order, so the battle is the one
    /// it would have been built as. The hero never sits out. Refused (false) when the battle is
    /// begun, for the hero, or for a unit not in the state the switch asks for.
    pub fn sit_out(&mut self, squad: usize, out: bool) -> bool {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::SitOut { squad: squad as u32, out });
        if !self.deploying || squad == 0 {
            return false;
        }
        if out {
            let Some(i) = self.fighters.iter().position(|f| f.team == Team::Player && f.squad_index == Some(squad)) else { return false };
            let f = self.fighters.remove(i);
            self.bench.push(f.slot);
            let at = self.sitting.partition_point(|s| s.squad_index < Some(squad));
            self.sitting.insert(at, f);
            true
        } else {
            let Some(i) = self.sitting.iter().position(|f| f.squad_index == Some(squad)) else { return false };
            let f = self.sitting.remove(i);
            if let Some(p) = self.bench.iter().position(|&s| s == f.slot) {
                self.bench.remove(p);
            }
            // The player's records come first, in squad order (`Battle::new`); the enemy's follow.
            let at = self.fighters.iter().position(|g| g.team != Team::Player || g.squad_index.is_some_and(|s| s > squad)).unwrap_or(self.fighters.len());
            self.fighters.insert(at, f);
            true
        }
    }

    /// No pre-simulation: for battles whose XP nobody receives (the AI's target scoring),
    /// where its only result, the predicted loss, would go unused.
    pub fn skip_prediction(&mut self) {
        self.predict = false;
    }

    /// "Improved enemy AI in battle" (`OptValue9`): the enemy also counts a target as
    /// killable when its actions left can do it.
    pub fn set_improved_ai(&mut self, on: bool) {
        self.ai_level = if on { 2 } else { 1 };
    }

    /// Whether the enemy plays the improved battle AI ([`Battle::set_improved_ai`]).
    pub fn improved_ai(&self) -> bool {
        self.ai_level == 2
    }

    /// The original's auto-arrange of a side (483b3c), for the enemy of a battle on screen
    /// and both sides off screen. The side's grid gets the wide row's blocks (48395c), then:
    /// the unit with the highest "front value" goes to the front row; up to 5 times the
    /// strongest unplaced non-warrior to the back row; then the rest, strongest first, a
    /// warrior to the front, else the reserve, else the back row, anyone else to the back,
    /// else the reserve, else the front. Each row fills its first free cell in the preferred
    /// column order; ties go to list order. The strength is the unit's tactical value, the
    /// roles and values are those of the side as built, its Garrison doubling included. Call
    /// after the building defence is set.
    pub fn auto_arrange(&mut self, team: Team) {
        let formation = self.formation;
        let side = &mut self.cells[team.index()];
        for (r, &row) in [Row::Front, Row::Back, Row::Reserve].iter().enumerate() {
            for c in 0..formation.cols.min(6) {
                side[r][c as usize] = formation.contains(Slot::new(row, c));
            }
        }
        let building = self.building_defence[team.index()];
        let ids = self.living_ids(team);
        let built: Vec<Stats> = ids
            .iter()
            .map(|&i| {
                let f = &self.fighters[i];
                let mut s = f.base.clone();
                s[Stat::MagicPower] = f.power;
                if f.has(Bonus::Garrison) && building >= 10 {
                    for st in [Stat::AttackBlow, Stat::DefenceBlow, Stat::DefenceShot] {
                        s[st] *= 2;
                    }
                }
                s
            })
            .collect();
        let plain = self.plain_roles[team.index()];
        let mut roles: Vec<AiRole> = built.iter().map(|s| ai_power_role(s, plain).1).collect();
        // beta ForceRow (beta: 0x479188a, 0x479189b, 0x47918b3): 1 makes the role a Warrior,
        // 2 turns a Warrior role into a Shooter.
        if self.content.options.build.has_beta_features() {
            for (k, &i) in ids.iter().enumerate() {
                match self.content.unit(self.fighters[i].unit).force_row {
                    1 => roles[k] = AiRole::Warrior,
                    2 if roles[k] == AiRole::Warrior => roles[k] = AiRole::Shooter,
                    _ => {}
                }
            }
        }
        let strength: Vec<i64> = ids.iter().map(|&i| experience::tactical(&self.content, self.fighters[i].unit, &self.fighters[i].base, building) as i64).collect();
        let mut cell: Vec<Option<Slot>> = vec![None; ids.len()];
        let order = formation.col_order();
        let place = |cell: &mut Vec<Option<Slot>>, k: usize, row: Row, open: &dyn Fn(Slot) -> bool| -> bool {
            let free = order.iter().map(|&c| Slot::new(row, c)).find(|&s| open(s) && !cell.contains(&Some(s)));
            if let Some(s) = free {
                cell[k] = Some(s);
            }
            free.is_some()
        };
        let open = |s: Slot| self.is_open(team, s);
        // Step 1: the front value, `HP × (Manevres × AB + DB, + DS for a warrior, ÷3 for a
        // shooter, ÷5 for a mage) + 1`; a Ghost's is 6 − Manevres.
        let front = |k: usize| {
            let (s, f) = (&built[k], &self.fighters[ids[k]]);
            let mut v = (s[Stat::Manevres] * s[Stat::AttackBlow] + s[Stat::DefenceBlow]) as i64;
            match roles[k] {
                AiRole::Warrior => v += s[Stat::DefenceShot] as i64,
                AiRole::Shooter => v /= 3,
                AiRole::Mage => v /= 5,
            }
            if f.has(Bonus::Ghost) { 6 - s[Stat::Manevres] as i64 } else { f.hp as i64 * v + 1 }
        };
        let best = |cell: &Vec<Option<Slot>>, value: &dyn Fn(usize) -> i64, ok: &dyn Fn(usize) -> bool| {
            let mut top: Option<(i64, usize)> = None;
            for (k, c) in cell.iter().enumerate() {
                let v = value(k);
                if c.is_none() && ok(k) && v > top.map_or(0, |t| t.0) {
                    top = Some((v, k));
                }
            }
            top.map(|t| t.1)
        };
        if let Some(k) = best(&cell, &front, &|_| true) {
            place(&mut cell, k, Row::Front, &open);
        }
        // Step 2: up to 5 tries, the strongest non-warrior to the back row (a try that finds
        // the back row full places nobody).
        for _ in 0..5 {
            if cell.iter().all(Option::is_some) {
                break;
            }
            if let Some(k) = best(&cell, &|k| strength[k], &|k| roles[k] != AiRole::Warrior) {
                place(&mut cell, k, Row::Back, &open);
            }
        }
        // Step 3: everyone else, strongest first.
        while let Some(k) = best(&cell, &|k| strength[k], &|_| true) {
            let rows = if roles[k] == AiRole::Warrior { [Row::Front, Row::Reserve, Row::Back] } else { [Row::Back, Row::Reserve, Row::Front] };
            if !rows.iter().any(|&row| place(&mut cell, k, row, &open)) {
                break;
            }
        }
        // beta ForceRow 3 (beta: 0x479193b): after everything is placed, a unit with it moves
        // to the first free cell of the reserve row, left to right; no free cell, it stays.
        if self.content.options.build.has_beta_features() {
            for (k, &i) in ids.iter().enumerate() {
                if self.content.unit(self.fighters[i].unit).force_row != 3 || cell[k].is_some_and(|s| s.row == Row::Reserve) {
                    continue;
                }
                let free = (0..formation.cols).map(|c| Slot::new(Row::Reserve, c)).find(|&s| open(s) && !cell.contains(&Some(s)));
                if let Some(s) = free {
                    cell[k] = Some(s);
                }
            }
        }
        for (k, &i) in ids.iter().enumerate() {
            if let Some(s) = cell[k] {
                self.fighters[i].slot = s;
            }
        }
    }

    /// Both sides as the battle began.
    pub fn start_of(&self, team: Team) -> SideStart {
        self.start[team.index()]
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    /// The battle with `content` for its rules: the same content in another language's names
    /// (`Content::retitled`). The fighters' names are copied at the battle's start, so they follow
    /// it too: a language changed while the battle is on the screen (F2, the trailer's `lang`).
    pub fn retitle(&mut self, content: Arc<Content>) {
        for f in &mut self.fighters {
            f.name = content.unit(f.unit).name.clone();
        }
        self.content = content;
    }

    /// The stats of fighter `i` as the cards and the panel show them: its current stats with
    /// its side's building defence added to both defences, as the damage formula adds it,
    /// and, once the fighting has begun, the actions it has left this turn for its
    /// manoeuvres (more with haste or a first-turn bonus, fewer as it acts or when slowed).
    pub fn shown_stats(&self, i: usize) -> Stats {
        self.shown_stats_of(&self.fighters[i])
    }

    /// [`Battle::shown_stats`] of `f`, one of this battle's fighters as it is or as it was
    /// (the screen shows the cards as they were until an action's effect lands).
    pub fn shown_stats_of(&self, f: &Fighter) -> Stats {
        let mut s = f.stats.clone();
        let b = self.building_defence[f.team.index()];
        s[Stat::DefenceBlow] += b;
        s[Stat::DefenceShot] += b;
        if !self.deploying && self.round > 0 && f.alive() {
            s[Stat::Manevres] = f.actions.max(0);
        }
        s
    }

    /// The defence bonus `team` has from standing in its own building (0 in the open).
    pub fn building_defence(&self, team: Team) -> i32 {
        self.building_defence[team.index()]
    }

    /// Extra defence of the building `team` fights in (garrisons). Set before [`Battle::begin`].
    pub fn set_building_defence(&mut self, team: Team, defence: i32) {
        self.building_defence[team.index()] = defence;
    }

    /// The building defence `team`'s unit strengths count (an AI army's last recount, see
    /// [`Battle::strength_defence`]); by default its [`Battle::building_defence`]. Set before
    /// [`Battle::begin`].
    pub fn set_strength_defence(&mut self, team: Team, defence: i32) {
        self.strength_defence[team.index()] = Some(defence);
    }

    /// `team`'s unit strengths count its units' level stats, not the items they wear
    /// ([`Battle::bare_strengths`]). Set before [`Battle::begin`].
    pub fn set_bare_strengths(&mut self, team: Team) {
        self.bare_strengths[team.index()] = true;
    }

    pub fn is_deploying(&self) -> bool {
        self.deploying
    }

    /// Fighter of `team` holding `slot`: a living one, or a `Suicide` unit waiting for its
    /// removal (its grid cell still holds it, c2633c).
    pub fn at(&self, team: Team, slot: Slot) -> Option<usize> {
        self.fighters.iter().position(|f| f.listed() && f.team == team && f.slot == slot)
    }

    /// Deploy phase: move a player card to `to`, swapping with whoever is there. A cell held by a
    /// unit that does not fight ([`Battle::set_bench`]) is no target: those units do not move.
    pub fn move_card(&mut self, from: Slot, to: Slot) -> Result<(), ActionError> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::MoveCard { from, to });
        if !self.deploying {
            return Err(ActionError::NotDeploying);
        }
        if !self.formation.contains(to) || self.bench.contains(&to) {
            return Err(ActionError::InvalidTarget);
        }
        let a = self.at(Team::Player, from).ok_or(ActionError::InvalidTarget)?;
        if let Some(b) = self.at(Team::Player, to) {
            self.fighters[b].slot = from;
        }
        self.fighters[a].slot = to;
        Ok(())
    }

    /// The player's first action of the battle (a click on a card, the space key, watching):
    /// the deployment ends, as [`Battle::begin`] does, and the battle records that it began, so a
    /// replay begins where the battle did (`BattleAct::Begin`). Does nothing once begun.
    pub fn start_play(&mut self) {
        if self.deploying {
            let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::Begin);
            self.begin();
        }
    }

    /// The player's fighters' cells as the deployment left them, by squad index, taken when the
    /// battle began (empty before). `Game::settle_battle` returns them to these with `keep_formation`.
    pub fn deployed(&self) -> &[(usize, Slot)] {
        &self.deployed
    }

    /// Lab only (`Config::OrigPlain`): the side's battle AI roles come from
    /// [`experience::role_plain`] from now on. A side still deploying is arranged again with
    /// the new roles; `begin` then works its roles out the same way. Call after the rebuild,
    /// before `begin`.
    pub fn use_plain_roles(&mut self, team: Team) {
        self.plain_roles[team.index()] = true;
        for f in self.fighters.iter_mut().filter(|f| f.team == team) {
            (f.ai_power, f.ai_role) = ai_power_role(&f.base, true);
        }
        // Only the enemy's cells are re-arranged: the player's cells are the recorded human
        // placement; only the enemy's were placed by the AI.
        if self.deploying && team == Team::Enemy {
            self.auto_arrange(team);
        }
    }

    /// End deployment and start turn 1.
    pub fn begin(&mut self) {
        if !self.deploying {
            return;
        }
        self.deploying = false;
        // The cells the deployment left, before the fix below moves a back row forward.
        // A unit sitting out keeps the cell it was shown in (it stands there after the fight too).
        self.deployed = self.fighters.iter().chain(self.sitting.iter()).filter(|f| f.team == Team::Player).filter_map(|f| f.squad_index.map(|i| (i, f.slot))).collect();
        // The battle window's fix of the player's formation (4d2141): with nobody in front,
        // his back row moves into the front row, same columns, and stays there after the
        // battle. The reserve does not move, and the enemy needs no fix. There is no other
        // collapse before the first action. The test reads the army's formation, so a corpse
        // or a unit sitting out in the front row counts as somebody there (the original's).
        if !self.row_occupied(Team::Player, Row::Front) && !self.bench.iter().any(|s| s.row == Row::Front) {
            for f in self.fighters.iter_mut().filter(|f| f.alive() && f.team == Team::Player && f.slot.row == Row::Back) {
                f.slot.row = Row::Front;
            }
        }
        for f in &mut self.fighters {
            f.at_start = f.stats.clone();
        }
        // Strength at the start, from the stats the units bring (items, spells) and the
        // building they stand in.
        for f in &mut self.fighters {
            let t = f.team.index();
            let bd = self.strength_defence[t].unwrap_or(self.building_defence[t]);
            f.tactical = if self.bare_strengths[t] {
                experience::tactical(&self.content, f.unit, &Stats::of_level(&self.content, f.unit, f.level), bd)
            } else {
                experience::tactical(&self.content, f.unit, &f.base, bd)
            };
            f.role = experience::role(&f.base);
        }
        for team in Team::BOTH {
            let side: Vec<&Fighter> = self.fighters.iter().filter(|f| f.team == team && f.alive()).collect();
            self.start[team.index()] = SideStart {
                strength: experience::side_strength(&side.iter().map(|f| side_unit(f)).collect::<Vec<_>>()),
                hp: side.iter().map(|f| f.hp as i64).sum(),
                count: side.len(),
            };
        }
        for i in 0..self.fighters.len() {
            let building = self.building_defence[self.fighters[i].team.index()];
            let plain = self.plain_roles[self.fighters[i].team.index()];
            let f = &mut self.fighters[i];
            // Garrison in a strong building: AB, DB and DS ×2; not AS (49861d).
            if f.has(Bonus::Garrison) && building >= 10 {
                for st in [Stat::AttackBlow, Stat::DefenceBlow, Stat::DefenceShot] {
                    f.base[st] *= 2;
                }
            }
            // The beta 1.2.1's Bastion (beta: 0x479038a): in its own building of defence
            // ≥ 10, AB, DB, DS and the magic power double once here, at the start — not AS,
            // and not every turn (the per-turn doubling of the other builds stays below).
            if self.content.options.build.has_beta_features() && f.has(Bonus::Bastion) && building >= 10 {
                for st in [Stat::AttackBlow, Stat::DefenceBlow, Stat::DefenceShot] {
                    f.base[st] = f.base[st].saturating_mul(2);
                }
                f.power = f.power.saturating_mul(2);
            }
            // Side 1, the player, gets +1 initiative whoever attacks (48b917).
            if f.team == Team::Player {
                f.base[Stat::Initiative] += 1;
            }
            // The battle AI's roles, from the setup's stats (483ecc → 4836cc).
            (f.ai_power, f.ai_role) = ai_power_role(&f.base, plain);
        }
        // The battle on screen is built from its two side blocks, whose living counts Flock
        // reads until the first action refreshes them.
        let counts = Team::BOTH.map(|t| self.living(t).count());
        if self.screen_object {
            patch_update(|g| g.screen_living = counts[0] + counts[1]);
        }
        if self.interactive {
            patch_update(|g| g.side_blocks = counts);
        }
        // The pre-simulation (48b75c): the whole battle is first played once with the AI on
        // both sides and in the same battle object, without the on-screen flag (set only
        // afterwards), so with no Splash follow-ups but for heals and blessings; only each
        // side's HP lost is kept, as the XP pool's predicted loss.
        if self.predict {
            let mut sim = self.clone();
            sim.interactive = false;
            sim.god = false;
            sim.start_turn();
            sim.advance();
            for _ in 0..AUTO_PLAY_STEPS {
                if sim.outcome() != Outcome::Ongoing {
                    break;
                }
                if sim.ai_step().is_none() {
                    sim.skip();
                }
            }
            for team in Team::BOTH {
                self.predicted[team.index()] = sim.side_lost(team);
            }
            // The battle object is restored after it (Hunger's counter keeps what the
            // pre-simulation's removals stored).
            if self.screen_object {
                patch_update(|g| g.screen_living = counts[0] + counts[1]);
            }
        }
        self.start_turn();
        self.advance();
    }

    fn opt(&self) -> &super::content::GlobalOptions {
        &self.content.options
    }

    /// `team`'s list of records: its living units and any `Suicide` unit not removed yet.
    fn living(&self, team: Team) -> impl Iterator<Item = &Fighter> {
        self.fighters.iter().filter(move |f| f.listed() && f.team == team)
    }

    fn living_ids(&self, team: Team) -> Vec<usize> {
        (0..self.fighters.len()).filter(|&i| self.fighters[i].listed() && self.fighters[i].team == team).collect()
    }

    /// The mark `id` carries while it lasts (beta: 0x47a6083): its round has not passed and
    /// the fighter that put it is still alive.
    fn mark_of(&self, id: usize) -> Option<Mark> {
        let m = self.fighters[id].mark?;
        ((m.until == 0 || m.until >= self.round) && self.fighters[m.by].hp > 0).then_some(m)
    }

    /// The mark bonus `id` carries, Amok first, then Taunt, then Control (beta: 0x47a6531).
    fn mark_bonus(&self, id: usize) -> Option<MarkKind> {
        let f = &self.fighters[id];
        if f.has(Bonus::Amok) {
            Some(MarkKind::Amok)
        } else if f.has(Bonus::Taunt) {
            Some(MarkKind::Taunt)
        } else if f.has(Bonus::Control) {
            Some(MarkKind::Control)
        } else {
            None
        }
    }

    /// Puts `kind`'s mark on `target`, put by `by`, replacing any older mark (beta:
    /// 0x47a65e6): it lasts the option's rounds past the current one, `until` 0 for the end
    /// of the battle. A second Control frees the first one the same fighter put (0x47a665e).
    fn set_mark(&mut self, target: usize, kind: MarkKind, by: usize) {
        if kind == MarkKind::Control {
            for f in self.fighters.iter_mut() {
                if f.mark.is_some_and(|m| m.kind == MarkKind::Control && m.by == by) {
                    f.mark = None;
                }
            }
        }
        let rounds = match kind {
            MarkKind::Amok => self.opt().amok_rounds,
            MarkKind::Taunt => self.opt().taunt_rounds,
            MarkKind::Control => self.opt().control_rounds,
        };
        // The last round is a byte there (0x47a66ab): past 255 the mark has no end.
        let last = self.round as i64 + rounds as i64 - 1;
        let until = if rounds > 0 && last <= 255 { last as u32 } else { 0 };
        self.fighters[target].mark = Some(Mark { kind, until, by });
    }

    /// Community beta 1.2.1 (beta: 0x47a6813): the side whose AI plays `id` — an Amok unit
    /// has none (the AI plays it for itself), a Control unit follows the side of the unit
    /// that marked it, the rest their own.
    pub fn commander(&self, id: usize) -> Option<Team> {
        let f = &self.fighters[id];
        match self.mark_of(id) {
            Some(m) if m.kind == MarkKind::Amok => None,
            Some(m) if m.kind == MarkKind::Control => Some(self.fighters[m.by].team),
            _ => Some(f.team),
        }
    }

    /// The record index (0-based) of fighter `i` in its side's list.
    fn record_index(&self, i: usize) -> usize {
        let team = self.fighters[i].team;
        self.fighters[..i].iter().filter(|f| f.listed() && f.team == team).count()
    }

    /// Fighter `i` stands on a slot marked by a `NoHeal` weapon.
    pub fn crippled(&self, i: usize) -> bool {
        let f = &self.fighters[i];
        self.crippled[f.team.index()].get(self.record_index(i)).copied().unwrap_or(false)
    }

    fn turn_limit(&self) -> u32 {
        self.opt().battle_end_turn.max(1) as u32
    }

    pub fn outcome(&self) -> Outcome {
        let player = self.living(Team::Player).next().is_some();
        let enemy = self.living(Team::Enemy).next().is_some();
        match (player, enemy) {
            (false, _) => Outcome::Defeat,
            (true, false) => Outcome::Victory,
            (true, true) if self.ended.is_some() => Outcome::Victory,
            _ => Outcome::Ongoing,
        }
    }

    /// Why the battle ended, once it has.
    pub fn end_reason(&self) -> Option<EndReason> {
        match self.outcome() {
            Outcome::Ongoing => None,
            _ => Some(self.ended.unwrap_or(EndReason::Wiped)),
        }
    }

    /// Mana `team` gets from the other side's surrender: the sum of the surrendered units'
    /// `Surrender` (units killed before give none).
    pub fn surrender_mana(&self, team: Team) -> i32 {
        self.surrender_mana[team.index()]
    }

    /// The cheat console's `win` and `lose` (`rules::cheats`): every unit of the side that
    /// loses falls where it stands, so the battle ends as any battle won or lost by arms and
    /// the normal end follows (result box, experience, losses). A battle still deploying
    /// begins first.
    pub fn force_end(&mut self, winner: Team) {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::ForceEnd { enemy_wins: winner == Team::Enemy });
        self.begin();
        let loser = winner.other();
        for f in self.fighters.iter_mut().filter(|f| f.team == loser && f.listed()) {
            let hp = f.hp.max(0);
            f.lost += hp;
            self.turn_lost[loser.index()] += hp as i64;
            f.hp = 0;
            f.suicided = false;
        }
        if self.log_on {
            self.log.push(match winner {
                Team::Player => tr("The enemy falls to a cheat").to_string(),
                Team::Enemy => tr("Your army falls to a cheat").to_string(),
            });
        }
    }

    /// Fighter whose turn it is; `None` while deploying or once the battle is over.
    pub fn active(&self) -> Option<usize> {
        if self.deploying || self.outcome() != Outcome::Ongoing {
            return None;
        }
        self.current.filter(|&i| self.fighters[i].alive())
    }

    /// Actions the active fighter has left.
    pub fn actions_left(&self) -> i32 {
        self.active().map_or(0, |i| self.fighters[i].actions)
    }

    /// Current initiative: base with this turn's modifier.
    fn initiative(&self, i: usize) -> i32 {
        self.fighters[i].stats[Stat::Initiative]
    }

    /// The expected order of the fighters still to act this turn, the active one first. With
    /// `strict_initiative` on, the rest go by their current initiative (see [`Battle::strict_next`]).
    pub fn queue(&self) -> impl Iterator<Item = usize> + '_ {
        let strict = self.content.experimental.strict_initiative;
        let (t, (side, pos)) = (self.threshold, self.cursor);
        let mut rest: Vec<(i32, usize, usize, usize)> = Vec::new();
        for (s, team) in Team::BOTH.into_iter().enumerate() {
            for (p, i) in self.living_ids(team).into_iter().enumerate() {
                let (ini, f) = (self.initiative(i), &self.fighters[i]);
                if Some(i) == self.active() || f.actions <= 0 || ini <= 0 {
                    continue;
                }
                let this_pass = (s, p) > (side, pos) && ini >= t;
                rest.push((if strict { ini } else if this_pass { t } else { ini.min(t - 1) }, s, p, i));
            }
        }
        rest.sort_by_key(|&(at, s, p, _)| (-at, s, p));
        self.active().into_iter().chain(rest.into_iter().map(|r| r.3))
    }

    // ------------------------------------------------------------------------------------
    // Turns (4840ec, 489ca0)
    // ------------------------------------------------------------------------------------

    /// Starts the next battle turn (4840ec). Unit by unit in list order, the player's side
    /// first: modifiers, actions, initiative and the reserve move reset, the turn-1 bonuses,
    /// the Community turn-start bonuses, the blessed and cursed flags cleared, then from
    /// turn 2 the magic drain and the regeneration or poison, which can kill the unit (and
    /// collapse its rows) before the next unit's bonuses. No collapse runs otherwise.
    fn start_turn(&mut self) {
        self.round += 1;
        let round = self.round;
        self.threshold = if round == 1 { TURN_ONE_THRESHOLD } else { self.first_threshold };
        self.first_threshold = 0;
        self.cursor = (0, 0);
        if self.log_on {
            self.log.push(crate::trf!("-- Turn {round} --", round));
        }
        for t in 0..2 {
            self.max_turn_lost[t] = self.max_turn_lost[t].max(self.turn_lost[t]);
            self.turn_lost[t] = 0;
        }
        let mut initiative = [0.0f64; 2];
        for i in 0..self.fighters.len() {
            if !self.fighters[i].listed() {
                continue;
            }
            let f = &mut self.fighters[i];
            // The side's mean initiative sums the base initiatives, skipping a term that
            // would leave the sum at 0 or below.
            let sum = &mut initiative[f.team.index()];
            if *sum + f.base[Stat::Initiative] as f64 > 0.0 {
                *sum += f.base[Stat::Initiative] as f64;
            }
            f.mods = Buff::default();
            f.cur_initiative = f.base[Stat::Initiative];
            f.reserve_move = true;
            f.actions = f.base[Stat::Manevres] + i32::from(round == 1 && f.base.has_any(&FAST_START));
            self.turn_bonus(i);
            let f = &mut self.fighters[i];
            f.blessed = false;
            f.cursed = false;
            if round >= 2 {
                self.drain(i);
                self.refresh(i);
                self.regenerate(i);
            }
        }
        for team in Team::BOTH {
            let n = self.living(team).count();
            let mean = if n > 0 { initiative[team.index()] / n as f64 } else { initiative[team.index()] };
            self.mean_initiative[team.index()] = if mean == 0.0 { 1.0 } else { mean };
        }
        for i in 0..self.fighters.len() {
            self.refresh(i);
        }
    }

    /// Magic power drain from turn 2, by the install's rule (see [`DrainRule`]).
    fn drain(&mut self, i: usize) {
        match self.opt().drain_rule {
            DrainRule::Community => self.drain_community(i),
            DrainRule::Old => self.drain_old(i),
        }
    }

    /// The original's own drain block (0x484466–0x484683), run by an exe without the Community
    /// patch. A unit with power loses its school's `DecSpell…` (Concentration adds it), then
    /// the school's fixed floor applies: Life and Elemental 15 (Elemental goes to 0 for an
    /// Undead or Rogue that dipped below 0), Death 25 for Undead and no floor otherwise. Then
    /// every unit's power below 0 becomes 0 (0x484683). No school: no change.
    fn drain_old(&mut self, i: usize) {
        let def = self.content.unit(self.fighters[i].unit);
        let (school, nature) = (def.magic, def.nature);
        let o = &self.content.options;
        let f = &mut self.fighters[i];
        if f.power > 0 {
            if let Some(school) = school {
                let dec = o.dec_spell(school);
                f.power = if f.has(Bonus::Concentration) { f.power.wrapping_add(dec) } else { f.power.wrapping_sub(dec) };
                match school {
                    MagicSchool::Life => f.power = f.power.max(OLD_LIFE_FLOOR),
                    MagicSchool::Elemental => {
                        if f.power < 0 && matches!(nature, Nature::Undead | Nature::Rogue) {
                            f.power = 0;
                        } else if f.power < OLD_ELEMENTAL_FLOOR {
                            f.power = OLD_ELEMENTAL_FLOOR;
                        }
                    }
                    MagicSchool::Death => {
                        if nature == Nature::Undead && f.power < OLD_UNDEAD_DEATH_FLOOR {
                            f.power = OLD_UNDEAD_DEATH_FLOOR;
                        }
                    }
                }
            }
        }
        f.power = f.power.max(0);
    }

    /// The Community drain (c2851a): `max(MP − drain, floor)`, at least 0, for units with
    /// power; the floor also raises weak casters. Concentration adds the drain instead.
    fn drain_community(&mut self, i: usize) {
        if self.fighters[i].power <= 0 {
            return;
        }
        let (dec, floor) = self.drain_of(self.fighters[i].unit);
        let f = &mut self.fighters[i];
        f.power = if f.has(Bonus::Concentration) { f.power.wrapping_add(dec) } else { f.power.wrapping_sub(dec) };
        f.power = f.power.max(floor).max(0);
    }

    /// The drain and floor of a unit type, as the patch computes them once at load (c283dc):
    /// `ManaDrain` and `MinMagicPower` when not 0, else the school's `DecSpell…` and
    /// `MinSpell…`, the latter +25 for an undead Death type (only on this default path). A
    /// type without magic power of its own has neither, even if a unit of it gains some later;
    /// a type with power but no school drains 0 and gets the floor table's unused slot.
    fn drain_of(&self, unit: UnitId) -> (i32, i32) {
        let def = self.content.unit(unit);
        if def.stat(Stat::MagicPower) == 0 {
            return (0, 0);
        }
        let o = self.opt();
        let dec = def.mana_drain.filter(|&v| v != 0).unwrap_or_else(|| def.magic.map_or(0, |s| o.dec_spell(s)));
        let floor = match def.min_magic_power.filter(|&v| v != 0) {
            Some(v) => v,
            None => match def.magic {
                None => SCHOOLLESS_FLOOR,
                Some(school) => o.min_spell(school) + if school == MagicSchool::Death && def.nature == Nature::Undead { UNDEAD_DEATH_FLOOR } else { 0 },
            },
        };
        (dec, floor)
    }

    /// Regeneration and poison from turn 2: `HP += round(maxHP × regen / 100)`, capped at
    /// max HP; a unit at 0 or less dies (4846c1).
    fn regenerate(&mut self, i: usize) {
        let f = &mut self.fighters[i];
        let max = f.base.max_hp();
        let delta;
        // A Community `LifeDebt` unit settles its debt at its own regeneration (beta:
        // 0x4791504): the owed percent goes back to the regeneration, the debt comes due
        // and clears. The settlement rounds half away from zero; without a debt the usual
        // routine runs, half to even.
        if self.content.options.build.has_beta_features() && f.debt > 0 {
            f.regen += f.owed;
            delta = round_away(max as i64 * f.regen as i64, 100) as i32 - f.debt;
            f.debt = 0;
            f.owed = 0;
        } else {
            delta = round_even(max as i64 * f.regen as i64, 100) as i32;
        }
        let spared = self.god && f.team == Team::Player && delta < 0;
        if delta == 0 || (delta > 0 && f.hp >= max) || spared {
            return;
        }
        let new = (f.hp + delta).min(max);
        let change = new - f.hp;
        f.hp = new;
        if change < 0 {
            if self.log_on {
                self.log.push(crate::trf!("{name} loses {loss} to poison", name = f.name, loss = -change));
            }
            if !self.fighters[i].alive() {
                self.died(i);
            }
        } else if self.log_on {
            self.log.push(crate::trf!("{name} regenerates +{change}", name = f.name, change));
        }
    }

    /// The turn-1 initiative bonuses and the Community turn-start bonuses of unit `i` (the
    /// hook chain in 4840ec), before its own regeneration: Berserk reads the HP the unit has
    /// before this turn's regeneration or poison.
    fn turn_bonus(&mut self, i: usize) {
        let round = self.round as i32;
        let team = self.fighters[i].team;
        let own_building = self.building_defence[team.index()];
        let their_building = self.building_defence[team.other().index()];
        let twelve = self.content.options.build.has_12_features();
        if round == 1 {
            // Cleared on turn 1, once per unit (c29fbb, c2a5ca).
            self.crippled = [[false; RECORDS]; 2];
            for f in &mut self.fighters {
                f.bleed = 0;
            }
        }
        let g = patch_globals();
        let f = &mut self.fighters[i];
        if round == 1 {
            // To the current initiative, not to the modifier (484365, c28935).
            if f.has(Bonus::FirstShot) && !twelve {
                // The older exe: flat +60, the building term is not there (c26e95, evolution-mod.md §1).
                f.cur_initiative += OLDER_FIRST_SHOT_INITIATIVE;
            } else if f.has(Bonus::Artillery) || (f.has(Bonus::FirstShot) && twelve) {
                f.cur_initiative += FIRST_TURN_INITIATIVE * if own_building >= 10 { 2 } else { 1 };
            }
        }
        // Hunger: a removal since the last look (anywhere: the counter is global) heals it to
        // full, except on turn 1, where it only looks. One look for all Hunger units, so only
        // the first one processed heals (c25370).
        if f.has(Bonus::Hunger) && g.hunger_counter != g.hunger_seen {
            patch_update(|g| g.hunger_seen = g.hunger_counter);
            if round != 1 {
                f.hp = f.base.max_hp();
            }
        }
        if f.has(Bonus::Berserk) {
            f.mods.attack = berserk(f);
        }
        if round >= 2 && f.has(Bonus::Fortify) {
            let percent = if self.content.options.build.has_12_features() { FORTIFY_PERCENT } else { OLD_FORTIFY_PERCENT };
            f.mods.defence += (f.base[Stat::DefenceBlow] * percent / 100).max(1) * (round - 1).min(FORTIFY_TURNS);
        }
        // The Community Garrison fix: +AttackShot to the attack modifier. The beta 1.2.1 gives it
        // to Bastion too (beta: 0x4790e01).
        let bastion = self.content.options.build.has_beta_features() && f.has(Bonus::Bastion);
        if (f.has(Bonus::Garrison) || bastion) && own_building == 10 {
            f.mods.attack += f.base[Stat::AttackShot];
        }
        // Bastion doubles its attacks and defences every turn, with no building check.
        // Razdor fixes the original's bug: its 32-bit values wrapped (negative) after enough
        // turns; here they stop at the largest value. The beta 1.2.1 no longer doubles every
        // turn (beta: 0xc26ed6): it doubles once at the start, in the building block of
        // [`Battle::begin`] (beta: 0x479038a).
        if f.has(Bonus::Bastion) && !self.content.options.build.has_beta_features() {
            for st in [Stat::AttackBlow, Stat::AttackShot, Stat::DefenceBlow, Stat::DefenceShot] {
                f.base[st] = f.base[st].saturating_mul(2);
            }
        }
        if round <= 2 && f.has(Bonus::FasterAttack) {
            f.actions += 1;
        }
        if round == 1 && self.content.options.build.has_12_features() && f.has(Bonus::Assault) && their_building >= 10 {
            for st in [Stat::AttackBlow, Stat::AttackShot, Stat::DefenceBlow, Stat::DefenceShot] {
                f.base[st] *= 2;
            }
        }
        // Flock compares the living counts of the side blocks of the battle on screen, as of
        // its last action (c29d08): deaths since, a turn start's included, are not seen yet.
        // Razdor fixes the original's bug: the step divided unsigned, so a negative attack
        // gave a huge step; here it is a quarter of the attack, sign kept.
        if f.has(Bonus::Flock) {
            let (own, other) = (g.side_blocks[team.index()], g.side_blocks[team.other().index()]);
            let of = if f.base[Stat::AttackBlow] != 0 { f.base[Stat::AttackBlow] } else { f.base[Stat::AttackShot] };
            let step = (of as i64 * FLOCK_PERCENT as i64 / 100) as i32;
            match own.cmp(&other) {
                std::cmp::Ordering::Greater => f.mods.attack = f.mods.attack.saturating_add(step),
                std::cmp::Ordering::Less => f.mods.attack = f.mods.attack.saturating_sub(step),
                std::cmp::Ordering::Equal => {}
            }
        }
    }

    /// The fighter Razdor's strict initiative order (`strict_initiative`, off by default) picks
    /// next: among the living fighters of both sides with actions left and a current initiative
    /// above 0, the highest initiative. A tie goes to the player's side, then to the earlier place
    /// in its living list (the same tie order as the scan). None when nobody is left this turn.
    fn strict_next(&self, lists: &[Vec<usize>; 2]) -> Option<usize> {
        let mut best: Option<(i32, usize, usize, usize)> = None;
        for (side, list) in lists.iter().enumerate() {
            for (pos, &i) in list.iter().enumerate() {
                let ini = self.initiative(i);
                if self.fighters[i].actions <= 0 || ini <= 0 {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((b, bs, bp, _)) => ini > b || (ini == b && (side, pos) < (bs, bp)),
                };
                if better {
                    best = Some((ini, side, pos, i));
                }
            }
        }
        best.map(|(_, _, _, i)| i)
    }

    /// Beta 1.2.1's `AlwaysFirst` (beta: 0x47a4348): among the living fighters of both sides
    /// with actions left whose unit type has `AlwaysFirst`, the highest initiative acts next.
    /// A tie goes to the player's side, then to the earlier place in its living list (the same
    /// tie order as [`Battle::strict_next`]). None when nobody qualifies.
    fn always_first_next(&self, lists: &[Vec<usize>; 2]) -> Option<usize> {
        let mut best: Option<(i32, usize, usize, usize)> = None;
        for (side, list) in lists.iter().enumerate() {
            for (pos, &i) in list.iter().enumerate() {
                if self.fighters[i].actions <= 0 || !self.content.unit(self.fighters[i].unit).always_first {
                    continue;
                }
                let ini = self.initiative(i);
                let better = match best {
                    None => true,
                    Some((b, bs, bp, _)) => ini > b || (ini == b && (side, pos) < (bs, bp)),
                };
                if better {
                    best = Some((ini, side, pos, i));
                }
            }
        }
        best.map(|(_, _, _, i)| i)
    }

    /// Picks the next actor with the threshold scan (489ca0), starting new turns as needed.
    /// Razdor's rule when `strict_initiative` is on (not the original's; the scan is 0x489ca0):
    /// the next actor is [`Battle::strict_next`], and the turn ends when nobody is left. The
    /// threshold is kept at the picked fighter's initiative (the turn's first actor sets
    /// `first_threshold` as the scan does), so the bookkeeping stays harmless.
    fn advance(&mut self) {
        self.current = None;
        if self.outcome() != Outcome::Ongoing {
            return;
        }
        let mut lists = [self.living_ids(Team::Player), self.living_ids(Team::Enemy)];
        loop {
            if self.content.experimental.strict_initiative {
                match self.strict_next(&lists) {
                    Some(i) => {
                        self.threshold = self.initiative(i);
                        if self.first_threshold == 0 {
                            self.first_threshold = self.threshold;
                        }
                        self.current = Some(i);
                        return;
                    }
                    None => self.threshold = 0,
                }
            } else if self.cursor == (0, 0) && self.threshold > 0 {
                // A pass that finds nobody only lowers the threshold: jump over those.
                let top = lists.iter().flatten().filter(|&&i| self.fighters[i].actions > 0).map(|&i| self.initiative(i)).max().unwrap_or(0);
                self.threshold = self.threshold.min(top.max(0));
            }
            if self.threshold <= 0 {
                if self.round >= self.turn_limit() {
                    // Nobody can act any more: the limit ends it.
                    self.ended = Some(EndReason::TurnLimit);
                    return;
                }
                self.start_turn();
                if self.outcome() != Outcome::Ongoing {
                    return;
                }
                lists = [self.living_ids(Team::Player), self.living_ids(Team::Enemy)];
                continue;
            }
            // The beta 1.2.1's AlwaysFirst (beta: 0x47a4348): before the normal choice, the
            // living fighter of both sides with actions left whose type has AlwaysFirst and the
            // highest initiative acts next; a tie keeps the player's side, then the list order.
            // The threshold bookkeeping is untouched.
            if self.content.options.build.has_beta_features() {
                if let Some(i) = self.always_first_next(&lists) {
                    self.current = Some(i);
                    return;
                }
            }
            let (side, pos) = self.cursor;
            let list = &lists[side];
            if let Some(&i) = list.get(pos) {
                if self.initiative(i) >= self.threshold && self.fighters[i].actions > 0 {
                    if self.first_threshold == 0 {
                        self.first_threshold = self.threshold;
                    }
                    self.current = Some(i);
                    return;
                }
            }
            if pos + 1 < list.len() {
                self.cursor.1 += 1;
            } else if side == 0 {
                self.cursor = (1, 0);
            } else {
                self.cursor = (0, 0);
                self.threshold -= 1;
            }
        }
    }

    /// Recomputes current stats from base, drain and this turn's modifiers.
    fn refresh(&mut self, i: usize) {
        let started = self.round > 0;
        let f = &mut self.fighters[i];
        let mut s = f.base.clone();
        s[Stat::MagicPower] = f.power;
        s[Stat::Regen] = f.regen;
        for st in [Stat::AttackBlow, Stat::AttackShot] {
            if s[st] > 0 {
                s[st] = s[st].saturating_add(f.mods.attack);
            }
        }
        s[Stat::DefenceBlow] = s[Stat::DefenceBlow].saturating_add(f.mods.defence);
        s[Stat::DefenceShot] = s[Stat::DefenceShot].saturating_add(f.mods.defence);
        // Before the first turn start the current initiative is not set yet: the base shows.
        let current = if started { f.cur_initiative } else { s[Stat::Initiative] };
        s[Stat::Initiative] = current.saturating_add(f.mods.initiative);
        // Vampirism may be negative (an item's −10%, 48b3d4 takes HP from the attacker):
        // the clamp must not floor it, as it does not floor regeneration.
        let vamp = s[Stat::Vampirizm];
        s.clamp();
        s[Stat::Regen] = f.regen;
        s[Stat::Vampirizm] = vamp;
        f.stats = s;
    }

    fn row_occupied(&self, team: Team, row: Row) -> bool {
        self.living(team).any(|f| f.slot.row == row)
    }

    /// Row collapse (48a170): with rows 1 and 2 empty the reserve moves to row 1 (same
    /// column) and loses its remaining actions; with only row 1 empty row 2 moves up and
    /// keeps them.
    fn collapse(&mut self, team: Team) {
        if self.row_occupied(team, Row::Front) {
            return;
        }
        let back = self.row_occupied(team, Row::Back);
        let from = if back { Row::Back } else { Row::Reserve };
        if !back && !self.row_occupied(team, from) {
            return;
        }
        // The whole grid row is copied, its blocked cells too, and the row left behind is
        // all open: the wide row's blocks move forward (48a170).
        let side = &mut self.cells[team.index()];
        let r = (from.number() - 1) as usize;
        side[0] = side[r];
        side[r] = [true; 6];
        let mut moved = false;
        for f in self.fighters.iter_mut().filter(|f| f.listed() && f.team == team && f.slot.row == from) {
            f.slot.row = Row::Front;
            if from == Row::Reserve {
                f.actions = 0;
            }
            moved = true;
        }
        if moved && self.log_on {
            let msg = match (team == Team::Player, back) {
                (true, true) => tr("Your rear steps forward"),
                (true, false) => tr("Your reserve steps forward"),
                (false, true) => tr("The enemy rear steps forward"),
                (false, false) => tr("The enemy reserve steps forward"),
            };
            self.log.push(msg.to_string());
        }
    }

    /// Unit `i` is removed (489f50): it leaves its side's list, Hunger's counter takes the
    /// living count of the battle on screen, and its side's rows may collapse. The bleed
    /// values move with the records (c2a95a). Razdor fixes the original's bug: its shift
    /// copied one value too many, so when the player's 12th record went, the enemy's first
    /// unit stopped bleeding.
    fn died(&mut self, i: usize) {
        let team = self.fighters[i].team;
        self.fighters[i].suicided = false;
        let living = self.fighters.iter().filter(|f| f.listed()).count();
        let own = self.screen_object;
        patch_update(|g| {
            if own {
                g.screen_living = living;
            }
            g.hunger_counter = g.screen_living;
        });
        self.collapse(team);
    }

    /// The end check after every action (48b67b): a side gone, the turn limit, or a side
    /// whose every unit has `Surrender > 0`, which then gives up.
    fn end_check(&mut self) {
        let standing = Team::BOTH.map(|t| self.living(t).next().is_some());
        let limit = self.round >= self.turn_limit();
        // Razdor fixes the original's bug: 48b6ba tested each side that still had units even
        // when the other side was gone, so a player who won with only surrender-capable units
        // left surrendered all the same, and that was a defeat. Here a side gives up only
        // while both sides stand.
        let both = standing.iter().all(|&s| s);
        let giving_up: Vec<Team> = Team::BOTH
            .into_iter()
            .filter(|&t| both && self.living(t).all(|f| f.surrender > 0))
            .collect();
        for &team in &giving_up {
            let mut mana = 0;
            for f in self.fighters.iter_mut().filter(|f| f.listed() && f.team == team) {
                mana += f.surrender;
                f.surrendered = true;
                f.hp = 0;
            }
            self.surrender_mana[team.other().index()] += mana;
            if self.log_on {
                let msg = if team == Team::Player { tr("Your army surrenders") } else { tr("The enemy surrenders") };
                self.log.push(msg.to_string());
            }
        }
        if !standing.iter().all(|&s| s) {
            // A side wiped out: the battle is over anyway (a beaten player stays beaten).
            if giving_up.contains(&Team::Player) {
                self.ended = Some(EndReason::Surrender(Team::Player));
            }
        } else if let Some(&team) = giving_up.first() {
            self.ended = Some(EndReason::Surrender(team));
        } else if limit {
            self.ended = Some(EndReason::TurnLimit);
            if self.log_on {
                self.log.push(crate::trf!("Turn {round} ends the battle", round = self.round));
            }
        }
    }

    // ------------------------------------------------------------------------------------
    // Reach (484c4c)
    // ------------------------------------------------------------------------------------

    /// Occupied front cells of `team` in columns c−1..c+1.
    /// Whether `team` has a unit in the front row within one column of `col` that stands in
    /// column `c` (no list is built for the test).
    fn front_near_at(&self, team: Team, col: u8, c: u8) -> bool {
        self.living(team).any(|f| f.slot.row == Row::Front && f.slot.col.abs_diff(col) <= 1 && f.slot.col == c)
    }

    /// Whether `team` has no unit in the front row within one column of `col`.
    fn front_near_empty(&self, team: Team, col: u8) -> bool {
        !self.living(team).any(|f| f.slot.row == Row::Front && f.slot.col.abs_diff(col) <= 1)
    }

    /// Long-strike targets from column `col`: the nearest front unit of `team` to the right
    /// (c+2, c+3 …) and to the left (c−2, c−3 …).
    fn long_strike_targets(&self, team: Team, col: u8) -> [Option<usize>; 2] {
        let front = |c: i32| (0..self.formation.cols as i32).contains(&c).then(|| self.at(team, Slot::new(Row::Front, c as u8))).flatten();
        let c = col as i32;
        let right = (c + 2..self.formation.cols as i32).find_map(front);
        let left = (0..=c - 2).rev().find_map(front);
        [right, left]
    }

    /// The enemy front row is "clear" opposite `col` (484ac8): the cells c−1, c and c+1 all
    /// exist and are empty; a blocked cell is not empty. So a unit in the first or last
    /// column never has a clear front.
    fn front_clear(&self, team: Team, col: u8) -> bool {
        col > 0
            && col + 1 < self.formation.cols
            && self.front_near_empty(team, col)
            && (col - 1..=col + 1).all(|c| self.is_open(team, Slot::new(Row::Front, c)))
    }

    /// The cell exists on `team`'s grid (it is not blocked).
    pub fn is_open(&self, team: Team, s: Slot) -> bool {
        s.col < self.formation.cols && self.cells[team.index()][(s.row.number() - 1) as usize][s.col as usize]
    }

    /// The cells of `team`'s grid that exist, row by row.
    fn grid(&self, team: Team) -> impl Iterator<Item = Slot> + '_ {
        let cols = self.formation.cols;
        [Row::Front, Row::Back, Row::Reserve]
            .into_iter()
            .flat_map(move |row| (0..cols).map(move |col| Slot::new(row, col)))
            .filter(move |&s| self.is_open(team, s))
    }

    /// The attack a marked unit makes on its own side (beta: 0x47a60b9): a shot when it has
    /// an AttackShot, a melee when an AttackBlow, a strike or a curse when a mage that hits
    /// enemies has power; `None` when it has no attack at all.
    fn own_attack(&self, id: usize, target: usize) -> Option<ActionKind> {
        let f = &self.fighters[id];
        let s = &f.stats;
        if f.base[Stat::AttackShot] > 0 {
            Some(ActionKind::Shot)
        } else if f.base[Stat::AttackBlow] > 0 {
            Some(ActionKind::Melee)
        } else if s.is_mage() && s.magic_direction().hits_enemies() && f.power > 0 {
            Some(if self.fighters[target].weakened() { ActionKind::Strike } else { ActionKind::Curse })
        } else {
            None
        }
    }

    /// The mark's distance between two cells (beta: 0x47a60eb): the greater of the row-number
    /// and the column differences.
    fn mark_distance(&self, from: Slot, to: Slot) -> i32 {
        from.row.number().abs_diff(to.row.number()).max(u32::from(from.col.abs_diff(to.col))) as i32
    }

    /// Whether `t` is within the reach of `id`'s own-side attack (beta: 0x47a610c): another
    /// living unit of its side in the front or back row, and the attack reaches it — a shot
    /// at any distance, a melee within one cell, magic from two.
    fn own_side(&self, id: usize, t: usize) -> bool {
        let f = &self.fighters[id];
        let tf = &self.fighters[t];
        if t == id || tf.team != f.team || !tf.alive() || !tf.slot.row.is_active() {
            return false;
        }
        let Some(kind) = self.own_attack(id, t) else { return false };
        let d = self.mark_distance(f.slot, tf.slot);
        match kind {
            ActionKind::Shot => true,
            ActionKind::Melee => d <= 1,
            _ => d >= 2,
        }
    }

    /// What `id`, standing on `from`, would do to `target`: one action per cell, as in the
    /// original's cell map. Where several fit, later ones win as there: melee, then a shot,
    /// then hostile magic, then Flying's melee (c29150), then a Ghost's cast (48555b).
    fn option_at(&self, id: usize, from: Slot, target: usize) -> Option<ActionKind> {
        use ActionKind::*;
        let (f, t) = (&self.fighters[id], &self.fighters[target]);
        // A Suicide unit waiting for its removal is neither an actor nor a target (guess: the
        // original's grid cell still holds it, community-patches.md, Unknowns).
        if !f.standing() || !t.standing() {
            return None;
        }
        // Community beta 1.2.1 (0x47a618e): a marked unit's cell map changes with its mark.
        if self.content.options.build.has_beta_features() {
            if let Some(m) = self.mark_of(id) {
                match m.kind {
                    // Amok off the reserve: the enemies as today; its own side only the units
                    // its own-side attack reaches, nothing on itself.
                    MarkKind::Amok if from.row != Row::Reserve => {
                        if t.team == f.team {
                            return if target != id && self.own_side(id, target) { self.own_attack(id, target) } else { None };
                        }
                    }
                    // Amok in the reserve: no enemy targets; its own side only the reserve
                    // units of another column, and only when it has nowhere to move.
                    MarkKind::Amok => {
                        if t.team != f.team || !self.moves(id).is_empty() {
                            return None;
                        }
                        return if target != id && t.slot.row == Row::Reserve && t.slot.col != from.col {
                            self.own_attack(id, target)
                        } else {
                            None
                        };
                    }
                    // Taunt: of the enemies only the unit that marked it, and only when it was
                    // a target anyway (the rules below decide); friendly actions only on
                    // itself.
                    MarkKind::Taunt => {
                        if t.team != f.team {
                            if target != m.by {
                                return None;
                            }
                        } else if target != id {
                            return None;
                        }
                    }
                    // Control off the reserve: its own side's units within the reach of its
                    // own-side attack get that attack instead of a friendly action; the
                    // reserve and everything else stay as today.
                    MarkKind::Control if from.row != Row::Reserve => {
                        if t.team == f.team && self.own_side(id, target) {
                            return self.own_attack(id, target);
                        }
                    }
                    MarkKind::Control => {}
                }
            }
        }
        let s = &f.stats;
        if t.team != f.team {
            if !t.slot.row.is_active() {
                return None;
            }
            let adjacent = t.slot.row == Row::Front && self.front_near_at(t.team, from.col, t.slot.col);
            let clear = self.front_clear(t.team, from.col);
            let magic = if t.weakened() { Strike } else { Curse };
            let mut kind = None;
            if f.is_warrior() && from.row == Row::Front {
                if adjacent {
                    kind = Some(Melee);
                } else if self.front_near_empty(t.team, from.col) && self.long_strike_targets(t.team, from.col).contains(&Some(target)) {
                    kind = Some(LongStrike);
                }
            }
            // From the front row a shooter reaches everyone only past a clear front, else just
            // the occupied cells c−1..c+1; a mage there casts only past a clear front.
            if f.is_shooter() && (from.row == Row::Back || (from.row == Row::Front && (clear || adjacent))) {
                kind = Some(Shot);
            }
            if s.is_mage() && s.magic_direction().hits_enemies() && (from.row == Row::Back || (from.row == Row::Front && clear)) {
                kind = Some(magic);
            }
            // Flying writes melee on the three front cells opposite after the shots and spells,
            // so a flying shooter or mage strikes there instead (its test of the attack type
            // is always true, c29150).
            if self.content.options.build.has_12_features() && f.has(Bonus::Flying) && from.row.is_active() && adjacent {
                kind = Some(Melee);
            }
            // A Ghost casts at the three front cells opposite from any row, whatever its
            // direction, when it has magic power. Razdor fixes the original's bug: its power
            // test read only the low byte of the power, as a signed byte (48555b), so a power
            // of 128..255 (or 256) failed it.
            if f.has(Bonus::Ghost) && f.power > 0 && adjacent {
                kind = Some(magic);
            }
            kind
        } else {
            if !(s.is_mage() && s.magic_direction().helps_allies()) {
                return None;
            }
            let heals = t.wounded() && self.heal_amount(id, target, f.power) > 0;
            // The experimental «Благословение раз в ход» (`bless_once`, Razdor's rule, the owner's
            // decision): a unit is blessed at most once a turn. Off, the original's rule: it
            // offers a blessed ally while it is wounded (48555b, flag +0x9d), and every reserve
            // unit to a reserve caster with no test at all (4857fb → 484b64 writes code 9; only
            // the caster's own cell is checked, 485854). The action then heals only when the heal
            // power is above 0 (48a8d3, tested at 48a911/48a917), else it blesses again (48a93c),
            // and the blessings add up. So a Death caster re-blesses a wounded living ally on
            // every action (its heal is 0 there), and a sorceress in the reserve stacks blessings
            // on the reserve units: the original's bug, kept as original behaviour. On, an
            // already-blessed unit is a target only for a heal that does something.
            let blessed_again = self.content.experimental.bless_once && t.blessed && !heals;
            // Off, the original's cell test still holds (485670): a friendly cell is offered only
            // while its unit is wounded or not yet blessed; in the reserve that test is left out for
            // the other reserve units (484b64 writes code 9 for all of them) but the caster's own
            // cell turns to a pass (code 1) when it is at full health and already blessed.
            let original_full_blessed = !self.content.experimental.bless_once
                && t.blessed
                && !t.wounded()
                && (from.row != Row::Reserve || target == id);
            let blessed_again = blessed_again || original_full_blessed;
            if from.row == Row::Reserve {
                // A caster in the reserve tends the reserve, and nothing else.
                if t.slot.row != Row::Reserve || blessed_again {
                    return None;
                }
                // beta TentNoBuff (0x48b720e): a reserve unit whose type has the key offers a
                // heal of a wounded living unit of its side and nothing else from there — no
                // blessing, no curse, no other spell.
                if self.content.options.build.has_beta_features() && self.content.unit(f.unit).tent_no_buff {
                    return if heals { Some(Heal) } else { None };
                }
            } else {
                // NoHeal's mark is tested only here: a reserve caster still tends a marked
                // reserve unit (c2967a).
                if !t.slot.row.is_active() || blessed_again || (self.content.options.build.has_12_features() && self.crippled(target)) {
                    return None;
                }
                if self.school(id) == Some(MagicSchool::Elemental) && t.base.magic == Some(MagicSchool::Elemental) && !t.wounded() {
                    return None;
                }
            }
            Some(if heals { Heal } else { Bless })
        }
    }

    /// What the fighter `id` can do to `target` from where it stands (at most one action).
    pub fn options(&self, id: usize, target: usize) -> Vec<ActionKind> {
        self.option_at(id, self.fighters[id].slot, target).into_iter().collect()
    }

    pub fn can_target(&self, id: usize, target: usize) -> bool {
        !self.options(id, target).is_empty()
    }

    pub fn targets(&self, id: usize) -> Vec<usize> {
        (0..self.fighters.len()).filter(|&t| self.can_target(id, t)).collect()
    }

    fn all_options(&self, id: usize) -> Vec<(usize, ActionKind)> {
        let mut v = Vec::with_capacity(self.fighters.len());
        v.extend((0..self.fighters.len()).filter_map(|t| self.option_at(id, self.fighters[id].slot, t).map(|k| (t, k))));
        v
    }

    /// A unit that could attack but cannot from where it stands (e.g. a warrior in the back
    /// row).
    pub fn helpless(&self, id: usize) -> bool {
        let f = &self.fighters[id];
        let s = &f.stats;
        let could = f.is_warrior() || f.is_shooter() || (s.is_mage() && s.magic_direction().hits_enemies());
        could && !self.all_options(id).iter().any(|o| o.1.is_hostile())
    }

    /// Whether a unit of `team` may step onto `s`, as the screen shows it. Razdor's fix (a
    /// player's report): the original opens the wide row's blocked cells on the player's
    /// grid (0x4d2233), but its screen shows 12 places (492940), and what it shows for the
    /// others is unknown. So the player's side steps only to the cells the screen shows
    /// (`formation.contains`), whether the player moves them or the AI plays his side
    /// (the hero's auto-battle, «Максимум»). The enemy's grid is unchanged. The player's
    /// input highlights and the AI's moves both read [`Battle::moves`], so they agree.
    pub fn shows_move(&self, team: Team, s: Slot) -> bool {
        team != Team::Player || self.formation.contains(s)
    }

    /// Empty own cells the fighter could step to (484c4c): from row 1 or 2, columns c−1..c+1
    /// of rows 1 and 2; any reserve cell while it may still use the reserve this turn. From
    /// the reserve (with the same permission): any cell of rows 1 and 2. No swaps. The
    /// player's side also keeps to the cells the screen shows ([`Battle::shows_move`]).
    pub fn moves(&self, id: usize) -> Vec<Slot> {
        let f = &self.fighters[id];
        if !f.standing() {
            return Vec::new();
        }
        let from = f.slot;
        // Community beta 1.2.1 (0x47a618e): a marked Amok moves only within the front and
        // back rows, and not at all while it stands on the field.
        if self.content.options.build.has_beta_features() {
            if let Some(m) = self.mark_of(id) {
                if m.kind == MarkKind::Amok {
                    if from.row != Row::Reserve {
                        return Vec::new();
                    }
                    return self
                        .grid(f.team)
                        .filter(|&s| s != from && self.at(f.team, s).is_none() && self.shows_move(f.team, s))
                        .filter(|&s| f.reserve_move && s.row.is_active())
                        .collect();
                }
            }
        }
        self.grid(f.team)
            .filter(|&s| s != from && self.at(f.team, s).is_none() && self.shows_move(f.team, s))
            .filter(|s| match (from.row, s.row) {
                (Row::Reserve, Row::Reserve) => false,
                (Row::Reserve, _) | (_, Row::Reserve) => f.reserve_move,
                _ => s.col.abs_diff(from.col) <= 1,
            })
            .collect()
    }

    // ------------------------------------------------------------------------------------
    // Damage and magic (485908, 485b3c)
    // ------------------------------------------------------------------------------------

    fn has_knight(&self, team: Team) -> bool {
        self.knight[team.index()]
    }

    /// The Splash factor on `a`'s attack for a physical hit of `kind` (c270ae, c2731a,
    /// c27337), ungated, so in every battle and in the AI's estimates: ×40% for any attacker
    /// while a splash of that kind is under way (a melee splash for blows, any splash for
    /// shots), else ×80% for a `Splash` unit.
    fn attack_factor(&self, a: usize, kind: ActionKind) -> Option<u64> {
        let state = self.splash.state;
        let follow_up = if kind == ActionKind::Shot { state != 0 } else { state == SPLASH_MELEE };
        let (main, side) = splash_factors(self.content.options.build);
        if follow_up {
            Some(side)
        } else {
            self.fighters[a].has(Bonus::Splash).then_some(main)
        }
    }

    /// Whether the attacker's stats pierce the defence: one of `list` is a bonus it has. The
    /// older build has no PoisonArmorIgnore piercing (evolution-mod.md §1, 0x485992, 0x4859f4).
    fn pierces(&self, s: &Stats, list: &[Bonus]) -> bool {
        let has12 = self.content.options.build.has_12_features();
        list.iter().any(|b| s.has(b) && (has12 || *b != Bonus::PoisonArmorIgnore))
    }

    /// `v` raised by `percent` percent toward zero, only above 0 (beta: 0x47901cc):
    /// `v + v × percent / 100`.
    fn raise_percent(v: i32, percent: i32) -> i32 {
        if v > 0 {
            v + v * percent / 100
        } else {
            v
        }
    }

    /// Beta 1.2.1 (beta: 0x47901f0): the attack and defence percent the living own-side
    /// neighbours beside `i` give it — the left and right cell of its row, on any row: +25
    /// per neighbour with `Vanguard`, +33 per neighbour with `Bastion`.
    fn neighbour_percent(&self, i: usize) -> i32 {
        let f = &self.fighters[i];
        let mut percent = 0;
        for col in f.slot.col.checked_sub(1).into_iter().chain(f.slot.col.checked_add(1)) {
            if let Some(n) = self.at(f.team, Slot::new(f.slot.row, col)).filter(|&n| self.fighters[n].alive()) {
                percent += if self.fighters[n].has(Bonus::Bastion) {
                    BETA_VANGUARD_BASTION_PERCENT
                } else if self.fighters[n].has(Bonus::Vanguard) {
                    BETA_VANGUARD_PERCENT
                } else {
                    0
                };
            }
        }
        percent
    }

    /// Beta 1.2.1 (beta: 0x47902a6): the attack and defence percent of the living `HoldLine`
    /// units of `i`'s row, itself included when it has the bonus: +25 each. The reserve row
    /// gives nothing.
    fn hold_line_percent(&self, i: usize) -> i32 {
        let f = &self.fighters[i];
        if !f.slot.row.is_active() {
            return 0;
        }
        let n = self.fighters.iter().filter(|o| o.team == f.team && o.alive() && o.slot.row == f.slot.row && o.has(Bonus::HoldLine)).count();
        BETA_HOLD_LINE_PERCENT * n as i32
    }

    /// Physical damage of `a` on `t` (before capping at the target's HP), 485908: the same
    /// routine for blows, shots, counter blows, preventive strikes and the AI's estimates.
    pub fn physical_damage(&self, a: usize, t: usize, kind: ActionKind) -> i32 {
        let (af, tf) = (&self.fighters[a], &self.fighters[t]);
        let (s, ts) = (&af.stats, &tf.stats);
        let shot = kind == ActionKind::Shot;
        let building = self.building_defence[tf.team.index()];
        let beta = self.content.options.build.has_beta_features();
        let def_stat = if shot { Stat::DefenceShot } else { Stat::DefenceBlow };
        let base_atk = if shot { af.base[Stat::AttackShot] } else { af.base[Stat::AttackBlow] };
        // The beta 1.2.1 raises the attack and the defence by the percent of the living
        // neighbours beside the fighter and of the HoldLine units of its row (beta:
        // 0x47901f0, 0x47902a6, 0x47901cc). The raise goes on the base, before this turn's
        // modifier: refresh() adds the modifier to the base, so the stats carry the modifier
        // over the base and the difference below is it.
        let raised_atk = if beta { Battle::raise_percent(base_atk, self.neighbour_percent(a) + self.hold_line_percent(a)) } else { base_atk };
        // The attack modifier is added even to an attack of 0 (a counter blow of a unit
        // without one, a flying shooter's blow).
        let mut atk = raised_atk.saturating_add(af.mods.attack);
        if let Some(factor) = self.attack_factor(a, kind) {
            atk = splash_scale(atk, factor);
        }
        let mut def = if beta {
            let mut raised = Battle::raise_percent(tf.base[def_stat], self.neighbour_percent(t) + self.hold_line_percent(t));
            // The beta's ArmorBreaker takes 40% of the defence per blow (beta: 0x479009f),
            // on the raised base, before this turn's modifier.
            if s.has(&Bonus::ArmorBreaker) {
                raised -= raised * BETA_ARMOR_BREAKER_BLOW_PERCENT / 100;
            }
            raised + (ts[def_stat] - tf.base[def_stat])
        } else {
            ts[def_stat]
        };
        if shot {
            if self.pierces(s, &PIERCE_SHOT) {
                def = 0;
            }
            if tf.slot.row == Row::Back {
                def += self.opt().row2_def;
            }
        } else {
            if self.round == 1 && ts.has(&Bonus::SpearDefense) {
                def *= 3;
            }
            if self.pierces(s, &PIERCE_MELEE) {
                def = 0;
            }
            if kind == ActionKind::LongStrike {
                def /= 2;
                if s.has(&Bonus::FlankStrike) {
                    atk = atk.saturating_mul(2);
                }
            }
        }
        def += building;
        let mut dmg = if atk > def { atk.saturating_sub(def) } else { 1 };
        // Assault's ×2/3 tests a misaligned dword of the attacker's record (c2a403): its top
        // byte is the attacker's building defence, the three below are the top three bytes of
        // its initiative modifier, and the test is "≥ 16". So it applies from a building of
        // 1–127, or in the open with a modifier below 0 or from 4096 (the original's).
        let probe = (((self.building_defence[af.team.index()] as u8 as u32) << 24) | (af.mods.initiative as u32 >> 8)) as i32;
        let assaulted = self.content.options.build.has_12_features() && ts.has(&Bonus::Assault) && probe >= 16;
        if ts.has_any(&[Bonus::Evasive, Bonus::VampirsGist, Bonus::OldVampirsGist]) || assaulted {
            dmg = dmg.saturating_mul(2) / 3;
        }
        if ts.has(&Bonus::Garrison) && building >= 10 {
            dmg = dmg.saturating_mul(2) / 3;
        }
        // The beta 1.2.1's Bastion takes two thirds in a building of defence ≥ 10, the
        // Garrison's test and place (beta: 0x4790367).
        if beta && ts.has(&Bonus::Bastion) && building >= 10 {
            dmg = dmg.saturating_mul(2) / 3;
        }
        if shot && ts.has_any(&[Bonus::Dead, Bonus::FastDead]) {
            dmg = dmg.saturating_mul(3) / 10;
        }
        if self.has_knight(tf.team) {
            dmg = dmg.saturating_mul(KNIGHT_PERCENT) / 100;
        }
        // The invulnerable (and ghosts, immune to weapons) are hit for 1, whatever the blow
        // pierces; GodAnger and GodStrike still add their 10 or 20 on top (485a8e).
        if ts.has_any(&[Bonus::Unvulnerabe, Bonus::Ghost]) {
            dmg = 1;
        }
        dmg = dmg.saturating_add(god_bonus(s));
        if dmg == 0 {
            dmg = 1;
        }
        // Evasion, last (c2a802): the type's value is a byte, so the ini's modulo 256.
        // Razdor fixes the original's bug: it divided unsigned, so a value above 100 gave
        // garbage; here the damage of an evasion of 100 or more is the floor of 1.
        // The older build does not read the type's Evasion (0x485b26, loader 0x48f5ce).
        let evasion = if self.content.options.build.has_12_features() { ts.evasion as u8 as i32 } else { 0 };
        if evasion != 0 {
            dmg = (dmg as i64 * (100 - evasion).max(0) as i64 / 100) as i32;
            if dmg == 0 {
                dmg = 1;
            }
        }
        // The beta 1.2.1's blades (beta: 0x4790e64), after the whole calculation: a blow adds
        // a share of the attack past the target's protection of the matching school. A is the
        // raised base attack of this hit's kind (the choice: the 0x47901cc raise, before the
        // modifier and the Splash). Blows, long strikes and shots only, never magic: magic
        // damage goes through [`Battle::strike_damage`], never through here. `HolyBlades`
        // takes 66 from an Undead target (the nature byte == 1 test, 0x47a3f90).
        if beta {
            let blades = if af.has(Bonus::HolyBlades) {
                Some((Stat::ProtectLife, tf.stats.nature == Nature::Undead))
            } else if af.has(Bonus::DarkBlades) {
                Some((Stat::ProtectDeath, false))
            } else if af.has(Bonus::ElementalBlades) {
                Some((Stat::ProtectElemental, false))
            } else {
                None
            };
            if let Some((prot, undead)) = blades.filter(|_| raised_atk > 0) {
                let per = if undead { BETA_BLADES_UNDEAD_PER_TEN_THOUSAND } else { BETA_BLADES_PER_TEN_THOUSAND };
                let prot = ts[prot].clamp(0, 100);
                dmg = dmg.saturating_add((raised_atk as i64 * (100 - prot) as i64 * per as i64 / 10_000) as i32);
            }
        }
        dmg
    }

    /// The caster's school. A caster with power but no school (a Ghost can be one) is not
    /// reduced by protection, has no nature table, heals by its whole power, and its
    /// blessings and curses only set the flag (485b3c, 48a87c, 48ac7e).
    fn school(&self, a: usize) -> Option<MagicSchool> {
        self.fighters[a].stats.magic
    }

    /// Caster power `p` against `t` for hostile magic: reduced by the target's protection %,
    /// except for a Community `Potent` caster.
    fn hostile_power_of(&self, a: usize, t: usize, p: i32) -> i32 {
        if self.fighters[a].has(Bonus::Potent) {
            return p;
        }
        let Some(school) = self.school(a) else { return p };
        self.power_after_protection(t, p, school)
    }

    /// Power `p` against `t`'s `school` protection.
    fn power_after_protection(&self, t: usize, p: i32, school: MagicSchool) -> i32 {
        let prot = self.fighters[t].stats.protection(school).clamp(0, 100);
        // `Round(P × (1 − prot/100))` on the FPU: Delphi's Round, half to even (485b84). The
        // FPU precision is unknown (engine.md), so the product is taken as exact.
        round_even(p as i64 * (100 - prot) as i64, 100) as i32
    }

    /// The power `a` casts with (485b3c, c27374), for every kind of spell: ×40% for any caster
    /// while a splash is under way, else ×80% for a `Splash` caster. The beta 1.2.1 raises the
    /// power by the living own-side neighbours beside the caster before the splash (beta:
    /// 0x479010e), the neighbour part of the attack raise only, no HoldLine.
    fn cast_power(&self, a: usize) -> i32 {
        let p = self.fighters[a].power;
        let p = if self.content.options.build.has_beta_features() {
            Battle::raise_percent(p, self.neighbour_percent(a))
        } else {
            p
        };
        let (main, side) = splash_factors(self.content.options.build);
        if self.splash.state != 0 {
            splash_scale(p, side)
        } else if self.fighters[a].has(Bonus::Splash) {
            splash_scale(p, main)
        } else {
            p
        }
    }

    /// The "power after protection" both mage poisons test against 15 (c26c9f): the caster's
    /// magic power, without Splash or Potent, × (99 − the target's protection) / 100, or / 114
    /// against Elemental protection, divided signed. Razdor fixes the original's bug: Life
    /// (and a caster without a school) and Elemental divided unsigned there, so a protection
    /// above 99 made the power huge and the poison worked.
    fn poison_power(&self, a: usize, t: usize) -> i32 {
        let mp = self.fighters[a].power as i64;
        let ts = &self.fighters[t].stats;
        let (prot, div) = match self.school(a) {
            Some(MagicSchool::Death) => (ts[Stat::ProtectDeath], 100),
            Some(MagicSchool::Elemental) => (ts[Stat::ProtectElemental], 114),
            _ => (ts[Stat::ProtectLife], 100),
        };
        (mp * (99 - prot as i64) / div).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }

    /// Magic strike damage of hostile power `p`, before capping at HP: Life ×2 on undead,
    /// Death ×½ on undead, Elemental ¾; ¾ on elementals for Life and Death (not for a
    /// `Potent` caster); plus GodAnger/GodStrike.
    fn strike_damage(&self, a: usize, t: usize, p: i32) -> i32 {
        let nature = self.fighters[t].stats.nature;
        let dmg = match (self.school(a), nature) {
            _ if self.fighters[a].has(Bonus::Potent) => p,
            (None, _) => p,
            (Some(MagicSchool::Life), Nature::Undead) => 2 * p,
            (Some(MagicSchool::Death), Nature::Undead) => p / 2,
            (Some(MagicSchool::Elemental), _) | (_, Nature::Elemental) => p * 3 / 4,
            _ => p,
        };
        // GodAnger and GodStrike are added whenever the caster has magic power, even to a
        // strike whose power the protection or the nature took to 0 (485b3c).
        if self.fighters[a].power > 0 {
            dmg + god_bonus(&self.fighters[a].stats)
        } else {
            dmg
        }
    }

    /// A magic strike's damage on `t` as it would be cast now, `Drying` included.
    pub fn magic_strike(&self, a: usize, t: usize) -> i32 {
        let p = self.hostile_power_of(a, t, self.cast_power(a));
        self.strike_damage(a, t, p) + self.drying(a, t)
    }

    /// Community `Drying`: 8% of the target's max HP on every hostile spell, ignoring
    /// protection (at least 1).
    fn drying(&self, a: usize, t: usize) -> i32 {
        if self.fighters[a].has(Bonus::Drying) {
            (self.fighters[t].max_hp() * DRYING_PERCENT / 100).max(1)
        } else {
            0
        }
    }

    /// HP a heal of power `p` restores before capping: Life P (not on undead or elementals),
    /// Elemental P/2, Death P on undead only.
    fn heal_amount(&self, a: usize, t: usize, p: i32) -> i32 {
        let nature = self.fighters[t].stats.nature;
        match self.school(a) {
            Some(MagicSchool::Life) if matches!(nature, Nature::Undead | Nature::Elemental) => 0,
            Some(MagicSchool::Life) | None => p,
            Some(MagicSchool::Elemental) => p / 2,
            Some(MagicSchool::Death) if nature == Nature::Undead => p,
            Some(MagicSchool::Death) => 0,
        }
    }

    /// Blessing of power `p` by school (friendly: power not reduced). The attack modifier is
    /// given to a unit without an attack too: it counts in its counter blows.
    fn bless_of(&self, a: usize, t: usize, p: i32) -> Buff {
        let target = &self.fighters[t];
        match self.school(a) {
            Some(MagicSchool::Life) if matches!(target.stats.nature, Nature::Undead | Nature::Elemental) => Buff::default(),
            Some(school) => bless_effect(self.opt(), school, p, self.magic_moves_of(a)),
            None => Buff::default(),
        }
    }

    /// Curse of hostile power `p` by school.
    fn curse_of(&self, a: usize, p: i32) -> Buff {
        self.school(a).map_or(Buff::default(), |school| curse_effect(self.opt(), school, p, self.magic_moves_of(a)))
    }

    /// The caster `a`'s type `MagicMoves` key: the cap on the actions Elemental magic gives or
    /// takes (beta: 0x48b716b). The other builds read it as 0, which the cap ignores.
    fn magic_moves_of(&self, a: usize) -> i32 {
        self.content.unit(self.fighters[a].unit).magic_moves
    }

    /// The blessing `a` would give `t` now, as the hover shows it: no attack gain for a
    /// unit without an attack (485d58).
    pub fn bless_buff(&self, a: usize, t: usize) -> Buff {
        let mut b = self.bless_of(a, t, self.cast_power(a));
        if !self.fighters[t].has_attack() {
            b.attack = 0;
        }
        b
    }

    /// The curse `a` would put on `t` now, as the hover shows it.
    pub fn curse_buff(&self, a: usize, t: usize) -> Buff {
        let mut b = self.curse_of(a, self.hostile_power_of(a, t, self.cast_power(a)));
        if !self.fighters[t].has_attack() {
            b.attack = 0;
        }
        b
    }

    /// Expected effect of `kind` by `a` on `t`, for hover previews.
    pub fn preview(&self, a: usize, t: usize, kind: ActionKind) -> Preview {
        let target = &self.fighters[t];
        match kind {
            ActionKind::Strike => Preview::Damage(self.magic_strike(a, t).min(target.hp)),
            ActionKind::Curse => Preview::Buff(self.curse_buff(a, t)),
            ActionKind::Heal => Preview::Heal(self.heal_amount(a, t, self.cast_power(a)).min(target.max_hp() - target.hp)),
            ActionKind::Bless => Preview::Buff(self.bless_buff(a, t)),
            k => Preview::Damage(self.physical_damage(a, t, k).min(target.hp)),
        }
    }

    // ------------------------------------------------------------------------------------
    // Actions (48a5c4)
    // ------------------------------------------------------------------------------------

    /// Every action starts by spending one action; a bleeding unit then bleeds, and dies
    /// before acting if that kills it. False if the actor died.
    fn start_action(&mut self, id: usize) -> bool {
        let f = &mut self.fighters[id];
        f.actions -= 1;
        f.taken += 1;
        if f.bleed > 0 {
            // `(AB + AS + MP) × bleed / 100` (c2a53c). Razdor fixes the original's bug: it
            // divided unsigned, so a negative sum (EternalGift curses) bled about 43 million
            // and the unit died; here a negative sum bleeds nothing. The beta 1.2.1 takes 66%
            // of the largest of the three instead of 75% of their sum (beta fix97: 0x4792048).
            let ab = f.base[Stat::AttackBlow] as i64;
            let as_ = f.base[Stat::AttackShot] as i64;
            let mp = f.power as i64;
            let loss = if self.content.options.build.has_beta_features() {
                (ab.max(as_).max(mp) * BETA_BLEED_PERCENT as i64 + 50) / 100
            } else {
                (ab + as_ + mp) * f.bleed as i64 / 100
            };
            let loss = loss.max(0).min(f.hp.max(0) as i64) as i32;
            let loss = if self.god && f.team == Team::Player { 0 } else { loss };
            if loss > 0 {
                f.hp -= loss;
                if self.log_on {
                    self.log.push(crate::trf!("{name} bleeds for {loss}", name = f.name, loss));
                }
                if !self.fighters[id].alive() {
                    // Removed plainly (no on-kill effects), and its bleed is cleared.
                    self.fighters[id].bleed = 0;
                    self.died(id);
                    return false;
                }
            }
        }
        true
    }

    /// After every action: the actor's side collapses once it has used its last action
    /// (48b5ac), the end check runs, the battle on screen copies its sides' living counts into
    /// the side blocks (48bb10, which Flock reads) and the next actor is picked.
    fn finish_action(&mut self, id: usize) {
        if self.fighters[id].alive() && self.fighters[id].actions <= 0 {
            let team = self.fighters[id].team;
            self.collapse(team);
        }
        self.end_check();
        if self.interactive {
            let counts = Team::BOTH.map(|t| self.living(t).count());
            patch_update(|g| g.side_blocks = counts);
        }
        self.advance();
    }

    /// Step the active fighter to an empty own cell; costs one action. Stepping into or out
    /// of the reserve uses up that unit's reserve move for the turn.
    pub fn move_active(&mut self, to: Slot) -> Result<(), ActionError> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::MoveActive { to });
        let id = self.active().ok_or(ActionError::NotYourTurn)?;
        if !self.moves(id).contains(&to) {
            return Err(ActionError::InvalidTarget);
        }
        if self.start_action(id) {
            let f = &mut self.fighters[id];
            if (f.slot.row == Row::Reserve) != (to.row == Row::Reserve) {
                f.reserve_move = false;
            }
            f.slot = to;
            if self.log_on {
                self.log.push(crate::trf!("{name} moves", name = f.name));
            }
        }
        self.finish_action(id);
        Ok(())
    }

    /// The active fighter passes one action (a click on its own cell).
    pub fn pass(&mut self) {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::Pass);
        if let Some(id) = self.active() {
            self.start_action(id);
            self.finish_action(id);
        }
    }

    /// The original's own-cell action, of a click on the active unit's own card or the space
    /// key (4c4f8c): a self-cast when its cell offers one, else a pass. One action either way.
    pub fn own_cell(&mut self) -> Option<Hit> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::OwnCell);
        let id = self.active()?;
        match self.options(id, id).first() {
            Some(&kind) => self.act_with(id, kind).ok(),
            None => {
                self.pass();
                None
            }
        }
    }

    /// The active fighter passes all its remaining actions (Razdor's, for the quick battle
    /// and tests; the original has no such key).
    pub fn skip(&mut self) {
        if let Some(id) = self.active() {
            if self.log_on {
                self.log.push(crate::trf!("{name} waits", name = self.fighters[id].name));
            }
            for _ in 0..self.fighters[id].actions {
                if self.active() != Some(id) {
                    break;
                }
                self.pass();
            }
        }
    }

    /// The active fighter's action on `target`; costs one action.
    pub fn act(&mut self, target: usize) -> Result<Hit, ActionError> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::Act { target: target as u32 });
        let id = self.active().ok_or(ActionError::NotYourTurn)?;
        let kind = *self.options(id, target).first().ok_or(ActionError::InvalidTarget)?;
        self.act_with(target, kind)
    }

    /// The active fighter does `kind` to `target` (it must be the cell's action); costs one
    /// action. The case of that kind runs (48a5c4), then the Splash neighbour loop.
    pub fn act_with(&mut self, target: usize, kind: ActionKind) -> Result<Hit, ActionError> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::ActWith { target: target as u32, kind: kind.code() });
        let id = self.active().ok_or(ActionError::NotYourTurn)?;
        if !self.options(id, target).contains(&kind) {
            return Err(ActionError::InvalidTarget);
        }
        let mut hit = Hit::new(target, kind);
        if self.start_action(id) {
            self.fighters[id].useful += 1;
            // Community beta 1.2.1 (0x47a6531): a hostile hit of an Amok, Taunt or Control
            // unit on the other side can mark its target; the target's HP before the hit is
            // remembered.
            let mark_kind = if self.content.options.build.has_beta_features() {
                self.mark_bonus(id).filter(|_| self.fighters[target].team != self.fighters[id].team && kind.is_hostile())
            } else {
                None
            };
            let mark_hp = mark_kind.map(|_| self.fighters[target].hp);
            let s = self.run_case(id, target, kind, &mut hit.counter);
            (hit.kind, hit.amount, hit.buff, hit.killed) = (s.kind, s.amount, s.buff, s.killed);
            // beta 0x47a65e6: the mark goes on while both units live, when the hit lowered the
            // target's HP or a Strike or Curse of any bonus but Taunt marks it anyway.
            if let (Some(bonus), Some(hp)) = (mark_kind, mark_hp) {
                if self.fighters[id].alive() && self.fighters[target].alive() {
                    let lowered = self.fighters[target].hp < hp;
                    let spell = matches!(kind, ActionKind::Strike | ActionKind::Curse) && bonus != MarkKind::Taunt;
                    if lowered || spell {
                        self.set_mark(target, bonus, id);
                    }
                }
            }
            self.splash_follow_ups(id, kind, &mut hit);
        }
        hit.actor_died = !self.fighters[id].alive();
        self.finish_action(id);
        Ok(hit)
    }

    /// One run of an action's case on `target`. Hostile magic decides between a strike and a
    /// curse again, and friendly magic between a heal and a blessing, at each run.
    fn run_case(&mut self, id: usize, target: usize, kind: ActionKind, counter: &mut Option<i32>) -> Struck {
        match kind {
            ActionKind::Melee | ActionKind::LongStrike => self.melee_case(id, target, kind, counter),
            ActionKind::Shot => self.shot_case(id, target, counter),
            ActionKind::Strike | ActionKind::Curse => self.magic_case(id, target),
            ActionKind::Heal | ActionKind::Bless => self.friendly_case(id, target),
        }
    }

    /// The Splash neighbour loop at the end of a hit action (c26fd2). While a splash is
    /// recorded, the primary target's side is scanned in record order from the first record
    /// each time, for a unit in the saved row (for melee also within one column of the
    /// attacker) that is the left neighbour (column − 1, not taken yet) or else the right one
    /// (+ 1): so the two are hit in record order, each once. The chosen one gets the whole
    /// case again, with no action spent: its preventive strike, the full chain, its counter
    /// blow and the kill check. The second follow-up's recording ends the splash, so its own
    /// counter blow is at full strength.
    fn splash_follow_ups(&mut self, id: usize, kind: ActionKind, hit: &mut Hit) {
        while self.splash.state != 0 {
            // The original goes on with the slot index of a removed attacker, now another
            // unit's (unknown); Razdor ends the splash.
            let Some((team, row)) = self.splash.line.filter(|_| self.fighters[id].listed()) else { break };
            let (c, melee) = (self.splash.col, self.splash.state == SPLASH_MELEE);
            let mut next = None;
            for n in self.living_ids(team) {
                let f = &self.fighters[n];
                let col = f.slot.col as i32;
                if !f.standing() || f.slot.row != row || (melee && (self.splash.actor_col - col).abs() >= 2) {
                    continue;
                }
                if !self.splash.left && col == c - 1 {
                    self.splash.left = true;
                } else if !self.splash.right && col == c + 1 {
                    self.splash.right = true;
                } else {
                    continue;
                }
                next = Some(n);
                break;
            }
            let Some(n) = next else { break };
            let again = match self.splash.state {
                SPLASH_MELEE => kind,
                SPLASH_SHOT => ActionKind::Shot,
                SPLASH_MAGIC => ActionKind::Curse,
                _ => ActionKind::Heal,
            };
            let s = self.run_case(id, n, again, &mut hit.counter);
            hit.splash.push((n, s.amount));
        }
        self.splash = Splash::default();
    }

    /// A Splash unit's hit records itself (c26f2d, c270e5, c2718d, c27274): the first one of
    /// its kind saves the target's row and column and sets the state; a follow-up counts, and
    /// the second one ends the splash. Melee, shots and hostile spells record only in the
    /// battle on screen; heals and blessings record in any battle (their hook has no gate).
    fn splash_record(&mut self, id: usize, target: usize, state: u8) {
        if !self.fighters[id].has(Bonus::Splash) || (state != SPLASH_FRIENDLY && !self.interactive) {
            return;
        }
        let t = &self.fighters[target];
        let sp = &mut self.splash;
        if sp.state != state {
            sp.line = Some((t.team, t.slot.row));
            sp.col = t.slot.col as i32;
            // An add, from 0 (c26f84).
            sp.state += state;
        } else {
            sp.count += 1;
            if sp.count == 2 {
                (sp.state, sp.count, sp.left, sp.right) = (0, 0, false, false);
            }
        }
    }

    /// Community `PreventiveStrike` (c2a181, c28aea): before a melee on it, it strikes first
    /// (a blow with an AttackBlow, else a shot); before a shot, it shoots first if it has an
    /// AttackShot. Never before a spell: that copy (c28c00) has no caller. The full damage
    /// formula with it as the attacker (Splash scaling included), no side effects, no limit
    /// per turn. False if the attacker died: removed with no on-kill effects (its action is
    /// over, the neighbour loop still runs).
    fn preventive_strike(&mut self, id: usize, target: usize, kind: ActionKind, counter: &mut Option<i32>) -> bool {
        let t = &self.fighters[target];
        if !t.alive() || !self.content.options.build.has_12_features() || !t.has(Bonus::PreventiveStrike) {
            return true;
        }
        let answer = if kind.is_melee() {
            Some(if t.base[Stat::AttackBlow] != 0 { ActionKind::Melee } else { ActionKind::Shot })
        } else {
            (t.base[Stat::AttackShot] != 0).then_some(ActionKind::Shot)
        };
        let Some(answer) = answer else { return true };
        let dmg = self.physical_damage(target, id, answer).min(self.fighters[id].hp.max(0));
        let dmg = self.spare(id, dmg);
        self.fighters[id].hp -= dmg;
        *counter = Some(counter.unwrap_or(0) + dmg);
        if self.log_on {
            self.log.push(crate::trf!("{name} strikes first for {dmg}", name = self.fighters[target].name, dmg));
        }
        if self.fighters[id].hp <= 0 {
            self.answer_kill(id, target);
            return false;
        }
        true
    }

    /// The Community `Redirect` (beta: 0x479124e): the unit that loses the HP of a hit on `i`,
    /// the first living one with the key in `i`'s row, by column. `None` when `i` keeps its
    /// loss: it has the key, sits in the reserve, or its row has no such unit.
    fn redirected(&self, i: usize) -> Option<usize> {
        if !self.content.options.build.has_beta_features() {
            return None;
        }
        let f = &self.fighters[i];
        if f.has(Bonus::Redirect) || f.slot.row == Row::Reserve {
            return None;
        }
        self.fighters
            .iter()
            .enumerate()
            .filter(|(_, g)| g.team == f.team && g.standing() && g.slot.row == f.slot.row && g.has(Bonus::Redirect))
            .min_by_key(|(_, g)| g.slot.col)
            .map(|(n, _)| n)
    }

    /// The melee case (cell codes 4 and 5, 48b2f6): the target's preventive strike, the blow
    /// and vanilla Poison, Berserk of the target, CtrPoison, Suicide and PoisonS, the Splash
    /// recording, Stun, the on-hit block, vampirism, Hunger, the counter blow and the kill
    /// check, in that order.
    fn melee_case(&mut self, id: usize, target: usize, kind: ActionKind, counter: &mut Option<i32>) -> Struck {
        let mut out = Struck::new(kind);
        if !self.preventive_strike(id, target, kind, counter) {
            return out;
        }
        let raw = self.physical_damage(id, target, kind);
        out.amount = self.wound(target, raw);
        self.apply_enchant(id, target, false);
        // The beta's Immunity blocks every poison that would take hold (beta: 0x4790590).
        if raw > 1 && self.fighters[id].has(Bonus::Poison) && self.poisonable(target) && !self.poison_proof(target) {
            self.fighters[target].regen = POISON_REGEN;
        }
        self.berserk_target(target);
        // CtrPoison: each blow on it costs the striker 20 regeneration (stacks). The beta's
        // stops the poison at −15 instead of stacking (beta: 0x47905e1).
        if self.fighters[target].has(Bonus::CtrPoison) && self.poisonable(id) && !self.poison_proof(id) {
            if self.content.options.build.has_beta_features() {
                self.fighters[id].regen = self.fighters[id].regen.min(BETA_CTR_POISON_REGEN);
            } else {
                self.fighters[id].regen -= CTR_POISON_STEP;
            }
            self.refresh(id);
        }
        // Beta (0x48b5a5): the blow ends at the Suicide site; the rest of the chain is skipped.
        if self.suicide(id, target) {
            out.killed = !self.fighters[target].alive();
            return out;
        }
        if raw > 1 && self.fighters[id].has(Bonus::PoisonS) && self.poisonable(target) && !self.poison_proof(target) {
            self.fighters[target].regen = STRONG_POISON_REGEN;
        }
        self.splash.actor_col = self.fighters[id].slot.col as i32;
        self.splash_record(id, target, SPLASH_MELEE);
        self.stun(id, target, StunHit::Blow);
        self.on_hit(id, target, raw, false);
        // Vampirism on the uncapped damage, not from undead or elementals; after a melee or
        // long strike only: the shot path never reaches it (48b3ce). Any non-zero value
        // counts: the original multiplies and divides signed (IMUL/IDIV 48b3d4–48b42a, so
        // the quotient truncates toward zero), with no sign test, so a negative value takes
        // HP from the attacker. Only the max is capped (48b460); there is no lower bound, and
        // an attacker drained to 0 or less is not removed here (48b580 tests only the target;
        // the Counterblow path removes it, 48b566). Its HP stays as it is.
        let vamp = self.fighters[id].stats[Stat::Vampirizm];
        if vamp != 0 && !matches!(self.fighters[target].stats.nature, Nature::Undead | Nature::Elemental) {
            let gain = self.vampirism_gain(id, raw.saturating_mul(vamp) / 100);
            let f = &mut self.fighters[id];
            f.hp = f.hp.saturating_add(gain).min(f.max_hp());
        }
        // Hunger: a melee kill heals the striker to full (c252e9). The original's test reads
        // the HP at a wrong address (unknown outcome); this is the intended reading.
        if !self.fighters[target].alive() && self.fighters[id].has(Bonus::Hunger) {
            let f = &mut self.fighters[id];
            f.hp = f.max_hp();
        }
        let long = kind == ActionKind::LongStrike;
        let (name, tname) = (&self.fighters[id].name, &self.fighters[target].name);
        let killed = !self.fighters[target].alive();
        let dealt = out.amount;
        if self.log_on {
            let msg = match (killed, long) {
                (true, false) => crate::trf!("{name} kills {tname} ({dealt})", name, tname, dealt),
                (true, true) => crate::trf!("{name} kills {tname} with a long strike ({dealt})", name, tname, dealt),
                (false, false) => crate::trf!("{name} hits {tname} for {dealt}", name, tname, dealt),
                (false, true) => crate::trf!("{name} hits {tname} with a long strike for {dealt}", name, tname, dealt),
            };
            self.log.push(msg);
        }
        // Counterblow: a surviving target answers with a blow, even a Suicide striker waiting
        // for its removal; a striker it kills is removed with no on-kill effects (48b4b3). The
        // original's rule; Razdor's switch `death_curse_counter` lets a curse take the answerer
        // (`answer_kill`).
        let t = &self.fighters[target];
        if t.alive() && t.has(Bonus::Counterblow) {
            let dmg = self.physical_damage(target, id, ActionKind::Melee).min(self.fighters[id].hp.max(0));
            let dmg = self.spare(id, dmg);
            self.fighters[id].hp -= dmg;
            *counter = Some(counter.unwrap_or(0) + dmg);
            if self.log_on {
                self.log.push(crate::trf!("{name} hits back for {dmg}", name = self.fighters[target].name, dmg));
            }
            if self.fighters[id].hp <= 0 {
                self.answer_kill(id, target);
            }
            return out;
        }
        out.killed = self.kill_check(target, id);
        out
    }

    /// The shot case (code 7, 48b214): the target's preventive shot, the shot and vanilla
    /// Poison, Berserk of the target, Suicide and PoisonS, the Splash recording, Stun, the
    /// on-hit block and the kill check. No vampirism, no counter blow.
    fn shot_case(&mut self, id: usize, target: usize, counter: &mut Option<i32>) -> Struck {
        let mut out = Struck::new(ActionKind::Shot);
        if !self.preventive_strike(id, target, ActionKind::Shot, counter) {
            return out;
        }
        let raw = self.physical_damage(id, target, ActionKind::Shot);
        out.amount = self.wound(target, raw);
        self.apply_enchant(id, target, true);
        // The beta's Immunity blocks every poison that would take hold (beta: 0x4790590).
        if raw > 1 && self.fighters[id].has(Bonus::Poison) && self.poisonable(target) && !self.poison_proof(target) {
            self.fighters[target].regen = POISON_REGEN;
        }
        self.berserk_target(target);
        // Beta (0x48b5a5): the blow ends at the Suicide site; the rest of the chain is skipped.
        if self.suicide(id, target) {
            out.killed = !self.fighters[target].alive();
            return out;
        }
        if raw != 1 && self.fighters[id].has(Bonus::PoisonS) && self.poisonable(target) && !self.poison_proof(target) {
            self.fighters[target].regen = STRONG_POISON_REGEN;
        }
        self.splash_record(id, target, SPLASH_SHOT);
        self.stun(id, target, StunHit::Shot);
        self.on_hit(id, target, raw, true);
        let (name, tname, dealt) = (&self.fighters[id].name, &self.fighters[target].name, out.amount);
        if self.log_on {
            let msg = if self.fighters[target].alive() {
                crate::trf!("{name} hits {tname} for {dealt}", name, tname, dealt)
            } else {
                crate::trf!("{name} kills {tname} ({dealt})", name, tname, dealt)
            };
            self.log.push(msg);
        }
        out.killed = self.kill_check(target, id);
        out
    }

    /// The hostile magic case (code 8, 48ac7e): a strike on a target with a negative modifier
    /// this turn, else a curse; then Berserk of the target, Drying, the mage Poison, Suicide,
    /// Exhaustion, PoisonS, Stun, the Splash recording, the on-hit block and the kill check.
    /// The value the chain tests is the spell's power, for a curse too.
    fn magic_case(&mut self, id: usize, target: usize) -> Struck {
        let p = self.hostile_power_of(id, target, self.cast_power(id));
        let school = self.school(id);
        let (name, tname) = (self.fighters[id].name.clone(), self.fighters[target].name.clone());
        let mut out = Struck::new(ActionKind::Curse);
        let d;
        if self.fighters[target].weakened() {
            out.kind = ActionKind::Strike;
            let raw = self.strike_damage(id, target, p);
            d = raw;
            out.amount = self.wound(target, raw);
            if self.log_on {
                self.log.push(crate::trf!("{name} hits {tname} with magic for {dealt}", name, tname, dealt = out.amount));
            }
            // Vampirism on magic: Death strikes only, not from undead or elementals.
            let vamp = self.fighters[id].stats[Stat::Vampirizm];
            if school == Some(MagicSchool::Death) && vamp > 0 && !matches!(self.fighters[target].stats.nature, Nature::Undead | Nature::Elemental) {
                let f = &mut self.fighters[id];
                f.hp = f.hp.saturating_add(raw.saturating_mul(vamp) / 100).min(f.max_hp());
            }
        } else {
            d = p;
            out.buff = self.curse_of(id, p);
            self.apply_buff(id, target, out.buff);
            self.fighters[target].cursed = true;
            // The beta's EternalGift floor: a cursed unit's base attack and defence and
            // initiative never fall below 0 (beta: 0x4791e9b).
            if self.opt().build.has_beta_features() && self.fighters[id].has(Bonus::EternalGift) {
                let t = &mut self.fighters[target];
                for s in [Stat::AttackBlow, Stat::AttackShot, Stat::DefenceBlow, Stat::DefenceShot, Stat::Initiative] {
                    t.base[s] = t.base[s].max(0);
                }
            }
            // The beta's EternalManeuvers with EternalGift: an Elemental curse takes away the
            // actions the blessing added to the target's base Manevres, never below 1
            // (beta: 0x4791826, 0x4791845).
            if self.opt().build.has_beta_features()
                && self.fighters[id].has(Bonus::EternalGift)
                && self.content.unit(self.fighters[id].unit).eternal_maneuvers
                && school == Some(MagicSchool::Elemental)
            {
                let gain = actions_for(self.opt().build, p, self.magic_moves_of(id));
                let t = &mut self.fighters[target];
                t.base[Stat::Manevres] = (t.base[Stat::Manevres] - gain).max(1);
            }
            if self.log_on {
                self.log.push(crate::trf!("{name} curses {tname}: {what}", name, tname, what = out.buff.describe()));
            }
            // An undead caster's Elemental or Death curse drains life to it.
            if self.fighters[id].base.nature == Nature::Undead && matches!(school, Some(MagicSchool::Elemental | MagicSchool::Death)) {
                // The target's loss is capped at its HP, but the caster gains the whole
                // amount (48afce, 48b100).
                let drain = p / self.opt().curse_main_spell.max(1) / 2 + 1;
                out.amount += self.wound(target, drain);
                let f = &mut self.fighters[id];
                f.hp = (f.hp + drain).min(f.max_hp());
            }
        }
        // Berserk sees the HP before Drying's loss (c258bf).
        self.berserk_target(target);
        let dry = self.spare(target, self.drying(id, target).min(self.fighters[target].hp));
        if dry > 0 {
            self.fighters[target].hp -= dry;
            out.amount += dry;
        }
        // The beta's Immunity blocks the mage's poison too (beta: 0x4790590).
        let poisoned = self.poison_power(id, target) > MAGE_POISON_POWER && self.poisonable(target) && !self.poison_proof(target);
        if poisoned && self.fighters[id].has(Bonus::Poison) {
            self.fighters[target].regen = POISON_REGEN;
        }
        // Beta (0x48b5a5): the blow ends at the Suicide site; the rest of the chain is skipped
        // (Exhaustion, PoisonS, Stun, the Splash recording, the on-hit block, the kill check).
        if self.suicide(id, target) {
            out.killed = !self.fighters[target].alive();
            return out;
        }
        if self.fighters[id].has(Bonus::Exhaustion) {
            let t = &mut self.fighters[target];
            for st in [Stat::ProtectLife, Stat::ProtectDeath, Stat::ProtectElemental] {
                t.base[st] = (t.base[st] - EXHAUSTION_POINTS).max(0);
            }
        }
        if poisoned && self.fighters[id].has(Bonus::PoisonS) {
            self.fighters[target].regen = STRONG_POISON_REGEN;
        }
        self.stun(id, target, StunHit::Magic);
        self.splash_record(id, target, SPLASH_MAGIC);
        // A Bleed caster's spell on a target that already bleeds makes the patch fault (an
        // access violation, c29a14); Razdor keeps the bleeding at 75 instead (a deviation).
        // The older build's exe has no on-hit block for a spell (it returns at 0x48b1ed).
        if self.content.options.build.has_12_features() {
            self.on_hit(id, target, d, false);
        }
        out.killed = self.kill_check(target, id);
        if out.killed && self.log_on {
            self.log.push(crate::trf!("{name} kills {tname} with magic", name, tname));
        }
        out
    }

    /// The heal and bless case (code 9, 48a87c): a heal of a wounded ally (if the heal does
    /// anything), else a blessing, then the Splash recording. No Community on-hit effects.
    fn friendly_case(&mut self, id: usize, target: usize) -> Struck {
        let p = self.cast_power(id);
        let (name, tname) = (self.fighters[id].name.clone(), self.fighters[target].name.clone());
        let t = &self.fighters[target];
        let heal = self.heal_amount(id, target, p);
        let mut out = Struck::new(ActionKind::Heal);
        if t.wounded() && heal > 0 {
            out.amount = heal.min(t.max_hp() - t.hp);
            self.fighters[target].hp += out.amount;
            if self.log_on {
                self.log.push(crate::trf!("{name} heals {tname} +{healed}", name, tname, healed = out.amount));
            }
        } else if t.blessed && self.content.experimental.bless_once {
            // The experimental «Благословение раз в ход» (`bless_once`): no second blessing in a
            // turn (see `option_at`). Only a Splash follow-up on a blessed neighbour (c26fd2 runs
            // the case again on it, 48a93c blesses it again) or a Splash heal scaled down to 0
            // gets here; it does nothing. Off, it blesses again: the original's bug, kept.
            out.kind = ActionKind::Bless;
        } else if self.content.options.build.has_beta_features()
            && self.fighters[id].slot.row == Row::Reserve
            && self.content.unit(self.fighters[id].unit).tent_no_buff
        {
            // beta TentNoBuff (0x48b720e): a reserve unit whose type has the key blesses nothing
            // from the reserve; this heal lands nowhere.
        } else {
            out.kind = ActionKind::Bless;
            out.buff = self.bless_of(id, target, p);
            // Razdor's softlock guard, not the original: with `bless_once` off a blessing may land on a
            // unit already blessed this turn (the original's stacking, kept). An Elemental blessing's
            // change to actions left is then not applied again: its stat parts still stack as the original.
            // Without it a wounded reserve Elemental caster (0x485670 keeps its own cell castable while
            // wounded) re-blessing itself, or two reserve casters blessing each other, would gain actions
            // without end. Curses are unchanged.
            let again = self.fighters[target].blessed;
            let applied = if again { Buff { actions: 0, ..out.buff } } else { out.buff };
            self.apply_buff(id, target, applied);
            self.fighters[target].blessed = true;
            // The beta's EternalManeuvers with EternalGift: an Elemental blessing adds its
            // actions to the target's base Manevres for good (beta: 0x4791826, 0x4791845).
            if self.opt().build.has_beta_features()
                && self.fighters[id].has(Bonus::EternalGift)
                && self.content.unit(self.fighters[id].unit).eternal_maneuvers
                && self.school(id) == Some(MagicSchool::Elemental)
            {
                let gain = actions_for(self.opt().build, p, self.magic_moves_of(id));
                self.fighters[target].base[Stat::Manevres] += gain;
            }
            if self.log_on {
                self.log.push(crate::trf!("{name} blesses {tname}: {what}", name, tname, what = out.buff.describe()));
            }
        }
        self.splash_record(id, target, SPLASH_FRIENDLY);
        out
    }

    /// A blessing or curse: added to this turn's modifiers, or with `EternalGift` to the
    /// battle stats (which lasts and stacks). Razdor fixes the original's bug: its EternalGift
    /// Life blessing lowered both defences; here it raises them, as every blessing does. The
    /// change of actions left counts for this turn only; a curse cannot take them below 0.
    fn apply_buff(&mut self, caster: usize, target: usize, b: Buff) {
        let build = self.content.options.build;
        let eternal = build.has_12_features() && self.fighters[caster].has(Bonus::EternalGift);
        // The beta asks the unit's kind instead (beta: 0x47a3c80): a kind with no attack of its
        // own, a mage or a healer, gets none. The hero has no kind there: the older test.
        let t = &self.fighters[target];
        let own = (build.has_beta_features() && !t.is_hero).then(|| self.content.unit(t.unit)).map(|u| (u.attack_blow, u.attack_shot));
        let t = &mut self.fighters[target];
        if eternal {
            // AB, or AS when AB is 0: an AB cursed below 0 still takes it (c29ea3 …).
            let (blow, gains) = own.map_or((t.base[Stat::AttackBlow] != 0, true), |(ab, shot)| (ab > 0, ab > 0 || shot > 0));
            if gains {
                t.base[if blow { Stat::AttackBlow } else { Stat::AttackShot }] += b.attack;
            }
            t.base[Stat::DefenceBlow] += b.defence;
            t.base[Stat::DefenceShot] += b.defence;
            t.base[Stat::Initiative] += b.initiative;
        } else {
            t.mods.attack += b.attack;
            t.mods.defence += b.defence;
            t.mods.initiative += b.initiative;
        }
        t.actions = (t.actions + b.actions).max(0);
        self.refresh(target);
    }

    /// Community `Berserk` on the unit hit: its attack modifier is set anew from its HP lost,
    /// overwriting a blessing's (c25777, c2581b, c258bf).
    fn berserk_target(&mut self, target: usize) {
        let t = &mut self.fighters[target];
        if t.has(Bonus::Berserk) {
            t.mods.attack = berserk(t);
            self.refresh(target);
        }
    }

    /// Community `Stun` (c27e5a, c2899a, c26e1f): every hit takes 30% of the target's current
    /// initiative (its base as of the turn start with the turn-1 Artillery or FirstShot bonus,
    /// not lowered by the earlier Stuns) off its initiative modifier, so each hit takes the
    /// same amount.
    fn stun(&mut self, id: usize, target: usize, hit: StunHit) {
        if let Some(percent) = stun_percent(self.content.options.build, hit).filter(|_| self.fighters[id].has(Bonus::Stun)) {
            let t = &mut self.fighters[target];
            t.mods.initiative -= t.cur_initiative * percent / 100;
            self.refresh(target);
        }
    }

    /// Community `Suicide` after its unit's hostile hit (c2633c, c262a1, c261c1). 1.2: HP 0,
    /// regeneration −99, no manoeuvres and no actions left, off its record's row and column.
    /// It is not removed: it waits in its side's list until a counter blow removes it or the
    /// next turn start's regeneration tick does (the original's), and the hit goes on.
    /// Beta (0x4791dcd): the target's on-kill effects run as at the end of any hit
    /// (0x48a3f0), the unit is removed at once by the game's own removal routine (0x489f50)
    /// and the blow ends there (0x48b5a5) — everything after Suicide in the chain is skipped.
    /// True when the blow ended, so the caller returns at once.
    fn suicide(&mut self, id: usize, target: usize) -> bool {
        // Under the cheat console's `god` the player's unit keeps its life: it does not give it.
        if self.god && self.fighters[id].team == Team::Player {
            return false;
        }
        if !self.fighters[id].has(Bonus::Suicide) {
            return false;
        }
        if self.opt().build.has_beta_features() {
            // The target's on-kill effects first, the attacker still listed, so its
            // DeathCurse or Ghost takes the attacker with it before the attacker gives its life.
            self.kill_check(target, id);
            self.fighters[id].hp = 0;
            if self.log_on {
                self.log.push(crate::trf!("{name} gives its life", name = self.fighters[id].name));
            }
            self.died(id);
            return true;
        }
        let f = &mut self.fighters[id];
        f.hp = 0;
        f.regen = SUICIDE_REGEN;
        f.base[Stat::Manevres] = 0;
        f.actions = 0;
        f.suicided = true;
        if self.log_on {
            self.log.push(crate::trf!("{name} gives its life", name = f.name));
        }
        self.refresh(id);
        false
    }

    /// The Community on-hit block (c291d1, c296bc, c29984), in its order. `d` is the damage
    /// before capping at the HP, or the spell's power. With `d > 1`: PoisonArmorIgnore,
    /// Bleed (after a shot only on a target still alive), ArmorBreaker (each defence keeps
    /// `x − x/4`, rounded up) and KillingStrike. Then FateGift saves a target at 0 HP, before
    /// Neutralize can erase it; Neutralize and NoHeal work on every hit; BloodThrist gives an
    /// action per killing hit.
    fn on_hit(&mut self, id: usize, target: usize, d: i32, shot: bool) {
        let a = self.fighters[id].base.clone();
        let mark = (self.fighters[target].team.index(), self.record_index(target));
        let finish = self.log_on.then(|| crate::trf!("{name} finishes {tname}", name = self.fighters[id].name, tname = self.fighters[target].name));
        let god = self.god;
        let poisonable = self.poisonable(target);
        let immune = self.poison_proof(target);
        let has12 = self.content.options.build.has_12_features();
        let has_beta = self.content.options.build.has_beta_features();
        let t = &mut self.fighters[target];
        if d > 1 {
            // The beta's Immunity blocks this poison too (beta: 0x4790590).
            if a.has(&Bonus::PoisonArmorIgnore) && poisonable && !immune {
                t.regen = t.regen.min(PIERCING_POISON_REGEN);
            }
            if has12 && a.has(&Bonus::Bleed) && (!shot || t.alive()) {
                t.bleed = t.bleed.max(BLEED_PERCENT);
            }
            if a.has(&Bonus::ArmorBreaker) {
                // 25% of each defence goes (c292b7, c297a2, c29a6a); the beta 1.2.1 takes 40%.
                let cut = if has_beta { 40 } else { 25 };
                for st in [Stat::DefenceShot, Stat::DefenceBlow] {
                    t.base[st] -= t.base[st] * cut / 100;
                }
            }
            if a.has(&Bonus::KillingStrike) && t.base.max_hp() * KILLING_STRIKE_PERCENT / 100 >= t.hp && !(god && t.team == Team::Player) {
                if t.alive() {
                    if let Some(msg) = finish {
                        self.log.push(msg);
                    }
                }
                t.hp = 0;
            }
        }
        let t = &mut self.fighters[target];
        if has12 && t.has(Bonus::FateGift) && !t.alive() {
            // Consume this one-use ability, retaining the unit's other abilities.
            t.base.bonuses.retain(|b| *b != Bonus::FateGift);
            t.actions = t.base[Stat::Manevres];
            if has_beta {
                // The beta 1.2.1 (beta: 0xc33749): parts of the unit's own stats, not of the
                // present ones, so neither a curse nor Bastion's doubling changes the gain.
                let own = t.own;
                let part = |x: i32| x.saturating_mul(BETA_FATE_PERCENT) / 100;
                let capped = |now: i32, more: i32| if now >= BETA_FATE_CAP { now } else { (now + more).min(BETA_FATE_CAP) };
                for (st, x) in [
                    (Stat::AttackBlow, own.attack_blow),
                    (Stat::AttackShot, own.attack_shot),
                    (Stat::DefenceBlow, own.defence_blow),
                    (Stat::DefenceShot, own.defence_shot),
                    (Stat::Hits, own.hits),
                ] {
                    t.base[st] = t.base[st].saturating_add(part(x));
                }
                t.power = t.power.saturating_add(part(own.power));
                for st in [Stat::ProtectLife, Stat::ProtectDeath, Stat::ProtectElemental] {
                    t.base[st] = capped(t.base[st], BETA_FATE_PROTECTION);
                }
                t.regen = capped(t.regen, part(own.regen));
            } else {
                for st in [Stat::ProtectLife, Stat::ProtectDeath, Stat::ProtectElemental] {
                    t.base[st] += FATE_PROTECTION;
                }
                t.regen += FATE_REGEN;
                t.base[Stat::Hits] += t.base[Stat::Hits] * FATE_HP_PERCENT / 100;
            }
            t.hp = t.base.max_hp();
            t.mods.initiative += FATE_INITIATIVE;
            if self.log_on {
                self.log.push(crate::trf!("{name} is spared by fate", name = t.name));
            }
        }
        let t = &mut self.fighters[target];
        if a.has(&Bonus::Neutralize) {
            t.base.bonuses.clear();
        }
        if has12 && a.has(&Bonus::NoHeal) {
            t.regen = t.regen.min(0);
            if let Some(m) = self.crippled[mark.0].get_mut(mark.1) {
                *m = true;
            }
        }
        if a.has(&Bonus::BloodThrist) && !self.fighters[target].alive() {
            self.fighters[id].actions += 1;
        }
        self.refresh(target);
    }

    /// The beta 1.2.1's enchant (beta: 0x4790fe6): after a physical hit by a `LifeEnchant`,
    /// `DeathEnchant` or `ElementalEnchant` unit, the curse-like effect on the target: power half
    /// of its base attack, through the target's protection of the enchant's school, onto this
    /// turn's modifiers — never the eternal form.
    fn apply_enchant(&mut self, id: usize, target: usize, shot: bool) {
        if !self.opt().build.has_beta_features() {
            return;
        }
        let school = if self.fighters[id].has(Bonus::LifeEnchant) {
            MagicSchool::Life
        } else if self.fighters[id].has(Bonus::DeathEnchant) {
            MagicSchool::Death
        } else if self.fighters[id].has(Bonus::ElementalEnchant) {
            MagicSchool::Elemental
        } else {
            return;
        };
        let power = self.fighters[id].base[if shot { Stat::AttackShot } else { Stat::AttackBlow }] / 2;
        if power <= 0 {
            return;
        }
        // The exe puts the power and the school into the striker's record, runs the usual
        // hostile spell formula (485b3c: neighbours, Splash, protection) and restores them.
        let f = &mut self.fighters[id];
        let kept = (f.power, f.stats.magic);
        (f.power, f.stats.magic) = (power, Some(school));
        let p = self.hostile_power_of(id, target, self.cast_power(id));
        let f = &mut self.fighters[id];
        (f.power, f.stats.magic) = kept;
        if p <= 0 {
            return;
        }
        let b = enchant_effect(self.opt(), school, p);
        let t = &mut self.fighters[target];
        t.mods.attack += b.attack;
        t.mods.defence += b.defence;
        t.mods.initiative += b.initiative;
        self.refresh(target);
    }

    /// What `i` really loses of `amount`: nothing for the player's units under the cheat
    /// console's `god`.
    fn spare(&self, i: usize, amount: i32) -> i32 {
        if self.god && self.fighters[i].team == Team::Player {
            0
        } else {
            amount
        }
    }

    /// The HP `i` gains from vampirism: `gain` is negative for an item's curse, which takes HP
    /// from the attacker (48b3d4), and that loss goes the way of `spare` under `god`.
    fn vampirism_gain(&self, i: usize, gain: i32) -> i32 {
        if gain < 0 {
            -self.spare(i, -gain)
        } else {
            gain
        }
    }

    /// A hit of `amount` on `aimed` through the damage routine (48a354): the loss is capped at
    /// the HP of the unit that takes it and counts in its side's damage taken. Returns the
    /// capped loss. The beta's `Redirect` sits inside this routine: the damage was worked out
    /// against the aimed unit and every other effect of the hit stays on it, only the HP loss
    /// moves; if the unit that took it dies, the aimed one falls to 0 HP too (beta: 0x47912f5).
    fn wound(&mut self, aimed: usize, amount: i32) -> i32 {
        let i = self.redirected(aimed).unwrap_or(aimed);
        let capped = amount.min(self.fighters[i].hp);
        let amount = self.spare(i, capped);
        let f = &mut self.fighters[i];
        // A Community `LifeDebt` unit sends the hit to the debt instead of the HP (beta:
        // 0x4791461): the owed percent rises with the debt, the regeneration drops by the
        // rise. The damage counters stay as for a normal hit.
        if amount > 0 && self.content.options.build.has_beta_features() && f.has(Bonus::LifeDebt) {
            let max = f.base.max_hp().max(1);
            let before = f.owed;
            f.debt += amount;
            f.owed = ((100 * f.debt as i64 + (max / 2) as i64) / max as i64).min(999) as i32;
            f.regen -= f.owed - before;
        } else {
            f.hp -= amount;
        }
        f.lost += amount;
        self.turn_lost[f.team.index()] += amount as i64;
        if i != aimed && self.fighters[i].hp <= 0 {
            self.fighters[aimed].hp = 0;
        }
        capped
    }

    /// HP `team` lost through the damage routine so far (side +0xC).
    fn side_lost(&self, team: Team) -> i64 {
        self.fighters.iter().filter(|f| f.team == team).map(|f| f.lost as i64).sum()
    }

    /// The kill check at the end of a hit (48a3f0): true if the target is at 0 HP, and then
    /// the on-kill effects and its removal. The killer of a `DeathCurse` unit dies; the killer
    /// of a `Ghost` dies if its Death protection is below 30 × the ghost's actions.
    fn kill_check(&mut self, i: usize, killer: usize) -> bool {
        if self.fighters[i].alive() {
            return false;
        }
        if self.fighters[killer].listed() && self.curse_takes(i, killer) {
            self.curse_kill(killer, i);
        }
        self.died(i);
        true
    }

    /// Whether the death of `dead` takes `killer` with it (48a3f0): a `DeathCurse` unit always,
    /// a `Ghost` when its killer's Death protection is below [`Battle::ghost_curse_threshold`].
    /// The killer must be able to die (`spare`: the player's side in god mode cannot).
    fn curse_takes(&self, dead: usize, killer: usize) -> bool {
        let d = &self.fighters[dead];
        let curse = d.has(Bonus::DeathCurse) || (d.has(Bonus::Ghost) && self.fighters[killer].stats[Stat::ProtectDeath] < self.ghost_curse_threshold(dead));
        curse && self.spare(killer, 1) > 0
    }

    /// The Death protection a `Ghost`'s killer must reach to live (48b71e9): 30 × the ghost's
    /// actions. On beta the ghost type's `GhostLimit` key caps the product when it is above 0.
    pub(crate) fn ghost_curse_threshold(&self, ghost: usize) -> i32 {
        let product = 30 * self.fighters[ghost].base[Stat::Manevres];
        if self.content.options.build.has_beta_features() {
            let limit = self.content.unit(self.fighters[ghost].unit).ghost_limit;
            if limit > 0 {
                return product.min(limit);
            }
        }
        product
    }

    /// The killer of a curse dies first: its remaining HP counts in its side's damage taken, and
    /// its removal comes before the dead unit's.
    fn curse_kill(&mut self, killer: usize, dead: usize) {
        let kf = &mut self.fighters[killer];
        let hp = kf.hp.max(0);
        kf.lost += hp;
        self.turn_lost[kf.team.index()] += hp as i64;
        kf.hp = 0;
        if self.log_on {
            self.log.push(crate::trf!("{name} dies by {caster}'s curse", name = self.fighters[killer].name, caster = self.fighters[dead].name));
        }
        self.died(killer);
    }

    /// The striker `id` is killed by an answer of `answerer` (a counter blow or a preventive
    /// strike; 48b49f, 48b566): it is removed with no on-kill effects, as the original does. Razdor's
    /// experimental «Проклятие смерти при контрударе» (`death_curse_counter`, backlog 1467; not
    /// in the original, which runs no on-kill effects here): when the striker's death is a curse
    /// (`curse_takes`, a `DeathCurse` unit or a `Ghost` under its condition), the answerer dies
    /// too, first, as a normal kill's killer does (48a3f0). True when it did.
    fn answer_kill(&mut self, id: usize, answerer: usize) -> bool {
        let curse = self.content.experimental.death_curse_counter && self.curse_takes(id, answerer);
        if curse {
            self.curse_kill(answerer, id);
        }
        self.died(id);
        curse
    }

    // ------------------------------------------------------------------------------------
    // AI (4864e0; notes in battle.md §4)
    // ------------------------------------------------------------------------------------

    /// "Killable" in the AI's melee and shot scores (486d03, 486feb). With the improved AI,
    /// or for the player's side at the normal level, the actions left can do it:
    /// `HP ≤ actions × dmg`. Otherwise one blow does it: `HP ≤ dmg`. Razdor fixes the
    /// original's bug: there the second test read the HP of the unit with the target's list
    /// index on the actor's *own* side (an empty record, HP 0, past the end of that list).
    fn killable(&self, id: usize, t: usize, dmg: i32) -> bool {
        let f = &self.fighters[id];
        if self.ai_level == 2 || (self.ai_level == 1 && f.team == Team::Player) {
            return self.fighters[t].hp <= f.actions * dmg;
        }
        self.fighters[t].hp <= dmg
    }

    /// The kill tests on old side records so far (side 0 the player's, record, damage,
    /// killable). The original's kill test read past the actor's living units onto a record
    /// a death emptied or one an earlier battle left; Razdor's [`Battle::killable`] reads the
    /// target's own HP, so this stays empty (the off-screen cache still asks for it).
    pub(crate) fn stale_reads(&self) -> Vec<(usize, usize, i32, bool)> {
        self.stale_reads.borrow().clone()
    }

    /// Each side's number of units at the start ([`Battle::set_side_records`]).
    pub(crate) fn start_counts(&self) -> [usize; 2] {
        self.start_count
    }

    /// The side buffers this off-screen battle is played from (0x4a0710: 49855c writes the
    /// units into records 1..n of the static sides, the records beyond keep the HP their
    /// last use left; 48b75c copies both whole): player side first. Call after the sides are
    /// built.
    pub(crate) fn set_side_records(&mut self, records: [[i32; RECORDS]; 2]) {
        self.stale = records;
        for team in [Team::Player, Team::Enemy] {
            self.start_count[team.index()] = self.living_ids(team).len();
        }
    }

    /// The side buffers as this battle leaves them (48bb10 copies its sides out): each side's
    /// living units' HP in record order, 0 in the records its deaths emptied (and all of
    /// them after a surrender), the records beyond as they were.
    pub(crate) fn side_records(&self) -> [[i32; RECORDS]; 2] {
        let mut out = self.stale;
        for team in [Team::Player, Team::Enemy] {
            let k = team.index();
            let live = self.living_ids(team);
            for (r, slot) in out[k].iter_mut().enumerate() {
                if let Some(&i) = live.get(r) {
                    *slot = self.fighters[i].hp.max(0);
                } else if r < self.start_count[k] {
                    *slot = 0;
                }
            }
        }
        out
    }

    /// The best cell by the original's picker (4860cc): rows front to back, columns in the
    /// preferred order, the first strictly higher score wins, and 0 or less never does.
    fn pick<T: Copy>(&self, cands: impl IntoIterator<Item = (Slot, f64, T)>) -> Option<(f64, T)> {
        let order = self.formation.col_order();
        let mut v: Vec<(Slot, f64, T)> = cands.into_iter().collect();
        v.sort_by_key(|(s, _, _)| (s.row, order.iter().position(|&c| c == s.col).unwrap_or(usize::MAX)));
        let mut best: Option<(f64, T)> = None;
        for (_, score, x) in v {
            if score > 0.0 && best.is_none_or(|(b, _)| score > b) {
                best = Some((score, x));
            }
        }
        best
    }

    fn pick_target(&self, cands: impl IntoIterator<Item = (usize, f64)>) -> Option<(f64, usize)> {
        self.pick(cands.into_iter().map(|(t, s)| (self.fighters[t].slot, s, t)))
    }

    /// The target's answer in the AI's melee score: its melee (warrior) or shot (shooter)
    /// damage on the actor, else its power.
    fn return_threat(&self, id: usize, t: usize) -> i32 {
        match self.fighters[t].ai_role {
            AiRole::Warrior => self.physical_damage(t, id, ActionKind::Melee),
            AiRole::Shooter => self.physical_damage(t, id, ActionKind::Shot),
            AiRole::Mage => self.fighters[t].ai_power,
        }
    }

    /// The AI's poison bonus: a vanilla `Poison` attacker (not `PoisonS`) whose hit of more
    /// than 1 would poison a target that is not poisoned yet.
    fn poisons(&self, id: usize, t: usize, dmg: i64) -> bool {
        self.fighters[id].has(Bonus::Poison) && self.fighters[t].regen >= 0 && dmg > 1 && self.poisonable(t)
    }

    /// Poison takes hold on unit `t`. The experimental «Яд не действует на нежить»
    /// (`undead_poison_immune`, the owner's decision, 2026-10-18): none of the poisons takes hold
    /// on an Undead unit, and the AI counts none. Off, the original poisons every target whatever
    /// its nature (vanilla Poison 48b299–48b2bd and 48b398, PoisonS c2639c, PoisonArmorIgnore
    /// c2a27c, CtrPoison c25c43, the mages' poison c259da), so its Undead lose 20% a turn like
    /// the living.
    fn poisonable(&self, t: usize) -> bool {
        !self.content.experimental.undead_poison_immune || self.fighters[t].stats.nature != Nature::Undead
    }

    /// Beta 1.2.1's `Immunity` (beta: 0x4790590): no poison ever takes hold on a unit with it.
    fn poison_proof(&self, i: usize) -> bool {
        self.content.options.build.has_beta_features() && self.fighters[i].has(Bonus::Immunity)
    }

    /// Hits `u` needs to kill the enemy in the front row of `col` (4863e8): a blow if it has
    /// no AttackShot, else a shot, whether it could reach that cell or not;
    /// `⌊HP / dmg⌋ + 1`, one too many when the HP is a multiple of the damage. 0 with nobody
    /// there.
    fn hits_to_kill(&self, u: usize, col: u8) -> i64 {
        let Some(e) = self.at(self.fighters[u].team.other(), Slot::new(Row::Front, col)) else { return 0 };
        let kind = if self.fighters[u].base[Stat::AttackShot] < 1 { ActionKind::Melee } else { ActionKind::Shot };
        let dmg = self.physical_damage(u, e, kind).max(1);
        (self.fighters[e].hp / dmg + 1) as i64
    }

    fn ai_plan(&self) -> Option<Plan> {
        self.plan(false)
    }

    /// The battle AI's plan for the active fighter; with `hero`, the player's units follow
    /// the hero's auto-battle rules ([`Battle::hero_auto_step`]), the enemy the original's.
    fn plan(&self, hero: bool) -> Option<Plan> {
        let id = self.active()?;
        let hero = hero && self.fighters[id].team == Team::Player;
        // Community beta 1.2.1 (0x47a62ef): a marked unit's plan comes from its mark, before
        // the reserve and the ForceRow rules.
        if self.content.options.build.has_beta_features() {
            if let Some(m) = self.mark_of(id) {
                return Some(self.marked_plan(id, m, hero));
            }
        }
        self.plan_today(id, hero)
    }

    /// The plan of a unit without a mark; the Taunt's fallback reads it too, on the same cell
    /// map, which the mark has already changed (0x489d80 builds it before the AI, 0x489d9e).
    fn plan_today(&self, id: usize, hero: bool) -> Option<Plan> {
        let opts = self.all_options(id);
        // A reserve unit goes straight to the moves (4864e0), a Ghost's cast included.
        if self.fighters[id].slot.row == Row::Reserve {
            // The beta's ForceRow 3: it stays there and does nothing while a living unit of its
            // side stands in the front or back row (beta: 0x479193b).
            let team = self.fighters[id].team;
            if self.content.options.build.has_beta_features()
                && self.content.unit(self.fighters[id].unit).force_row == 3
                && (self.row_occupied(team, Row::Front) || self.row_occupied(team, Row::Back))
            {
                return Some(Plan::Pass);
            }
            return Some(self.ai_move(id, &opts));
        }
        // The hero's units hold the line: no stepping back out of the front row.
        if !hero {
            if let Some(plan) = self.ai_retreat(id, &opts) {
                return Some(plan);
            }
        }
        let pick = |kinds: &[ActionKind], score: &dyn Fn(usize, ActionKind) -> i64| {
            self.pick(opts.iter().filter(|o| kinds.contains(&o.1)).map(|&(t, k)| (self.fighters[t].slot, score(t, k) as f64, (t, k))))
        };
        // Melee on the enemy front row (486bb9): `dmg × round((R + 1) × M)`, ×2 for a poison;
        // a kill replaces it with `100 × round((R + 1) × M)`, all in 32 bits. M is the
        // target's Manevres, plus half its actions left when those are negative.
        let melee = |t: usize, k: ActionKind| {
            let dmg = self.physical_damage(id, t, k);
            let tf = &self.fighters[t];
            let manevres = tf.base[Stat::Manevres];
            let m = if manevres == 0 {
                // Community c25b63: 1.5 × K for a target with 0 Manevres, K being four bytes
                // that are mostly the next instruction, so about 1.75e9. Only the low 32 bits
                // of the rounded product are kept and the score wraps (the original's).
                MANEVRES_0_FACTOR
            } else if tf.actions < 0 {
                manevres as f64 + tf.actions as f64 / 2.0
            } else {
                manevres as f64
            };
            let r = experience::round_half_even((self.return_threat(id, t) as f64 + 1.0) * m) as i32;
            let mut s = dmg.wrapping_mul(r);
            if self.poisons(id, t, dmg as i64) {
                s = s.wrapping_mul(2);
            }
            if self.killable(id, t, dmg) {
                s = r.wrapping_mul(100);
            }
            s as i64
        };
        if let Some((_, (t, k))) = pick(&[ActionKind::Melee, ActionKind::LongStrike], &melee) {
            return Some(Plan::Act(t, k));
        }
        // Shots, in integers after the first rounding (486f90).
        let shot = |t: usize, _| {
            let dmg = self.physical_damage(id, t, ActionKind::Shot) as i64;
            let tf = &self.fighters[t];
            let m = tf.base[Stat::Manevres] as f64 + if tf.actions > 0 { (tf.actions as f64).sqrt() } else { 0.0 };
            let mut s = experience::round_half_even((tf.ai_power + 1) as f64 * dmg as f64 * m);
            if self.poisons(id, t, dmg) {
                s *= 2;
            }
            if self.killable(id, t, dmg as i32) {
                s *= 4;
            }
            if tf.slot.row == Row::Back {
                s = match tf.ai_role {
                    AiRole::Warrior => s / 3,
                    AiRole::Shooter => s * 3 / 2,
                    AiRole::Mage => {
                        // Only a back-row mage is halved for a hostile-only direction with the
                        // actor's nature, and again for a single Manevres (487193).
                        let mut v = s * 7 / 4;
                        if tf.stats.magic_direction() == super::content::MagicDirection::ToEnemy && tf.base.nature == self.fighters[id].base.nature {
                            v /= 2;
                        }
                        if tf.base[Stat::Manevres] == 1 {
                            v /= 2;
                        }
                        v
                    }
                };
            }
            s
        };
        if let Some((_, (t, k))) = pick(&[ActionKind::Shot], &shot) {
            return Some(Plan::Act(t, k));
        }
        if let Some(plan) = self.ai_magic(id, &opts) {
            return Some(plan);
        }
        // A hero's caster for its allies with nothing to cast keeps its cell.
        let f = &self.fighters[id];
        if hero && f.stats.is_mage() && f.stats.magic_direction().helps_allies() {
            return Some(self.own_cell_plan(id));
        }
        Some(self.ai_move(id, &opts))
    }

    /// The AI's plan for a marked unit (beta: 0x47a62ef). Amok in the reserve with moves
    /// steps to the first cell (front before back, left to right); otherwise it hits the best
    /// of both sides, the enemy's first on a tie (0x47a6420), passing when it has no target. Control
    /// answers the best of its own side only. Taunt answers the unit that marked it when it is
    /// still a target, else keeps the usual plan when that is a
    /// move or an action on its own side, and passes otherwise.
    fn marked_plan(&self, id: usize, m: Mark, hero: bool) -> Plan {
        let f = &self.fighters[id];
        match m.kind {
            MarkKind::Amok => {
                if let Some(cell) = self.moves(id).into_iter().min_by_key(|s| (s.row.number(), s.col)) {
                    return Plan::Move(cell);
                }
                // One comparison over both sides, the enemy's looked at first (0x47a638f).
                match self.mark_best(id, &[f.team.other(), f.team]) {
                    Some((t, k)) => Plan::Act(t, k),
                    None => Plan::Pass,
                }
            }
            MarkKind::Control => match self.mark_best(id, &[f.team]) {
                Some((t, k)) => Plan::Act(t, k),
                None => Plan::Pass,
            },
            MarkKind::Taunt => {
                // The unit that marked it, when it is still a target (0x47a62ef).
                if let Some((t, k)) = self.all_options(id).into_iter().find(|&(t, _)| t == m.by) {
                    return Plan::Act(t, k);
                }
                // Otherwise the usual plan stays when it moves or acts on its own side.
                match self.plan_today(id, hero) {
                    Some(plan @ Plan::Move(_)) => plan,
                    Some(Plan::Act(t, k)) if self.fighters[t].team == f.team => Plan::Act(t, k),
                    _ => Plan::Pass,
                }
            }
        }
    }

    /// The marked unit's AI's best target on `sides` (beta: 0x47a6420): over the hostile
    /// options whose target stands on one of them, side by side in that order, scanned rows 1-3 then columns left to right,
    /// the lowest (penalty, score) wins and the first wins a tie. The penalty is 0 when the
    /// actor has no AttackShot, else 1 for an own-side target farther than one cell and for
    /// an enemy target that is not both in the front row within one column. The score is the
    /// target's tactical × HP over its max HP, truncated.
    fn mark_best(&self, id: usize, sides: &[Team]) -> Option<(usize, ActionKind)> {
        let f = &self.fighters[id];
        let shooter = f.base[Stat::AttackShot] > 0;
        let mut best_key = None;
        let mut best: Option<(usize, ActionKind)> = None;
        for (t, k) in self.all_options(id) {
            let tf = &self.fighters[t];
            let Some(side) = sides.iter().position(|&s| s == tf.team).filter(|_| k.is_hostile()) else { continue };
            let penalty = if !shooter {
                0
            } else if tf.team == f.team {
                i32::from(self.mark_distance(f.slot, tf.slot) > 1)
            } else {
                let near = tf.slot.row == Row::Front && f.slot.row == Row::Front && f.slot.col.abs_diff(tf.slot.col) <= 1;
                i32::from(!near)
            };
            let max_hp = tf.max_hp();
            let score = if max_hp <= 0 {
                tf.hp as i64
            } else {
                tf.tactical as i64 * tf.hp as i64 / max_hp as i64
            };
            let key = (penalty, score, side, tf.slot.row.number(), tf.slot.col);
            if best_key.is_none_or(|b| key < b) {
                best_key = Some(key);
                best = Some((t, k));
            }
        }
        best
    }

    /// A front-row unit that is not a warrior, with more than one action and an AttackBlow
    /// not above both its power and its AttackShot, steps back behind the healthiest own
    /// front unit, if another own unit stands in front (or it is the side's lone mage).
    ///
    /// With no back-row cell to step to, the original's edge rule (4ed390 on) scores 1 on the
    /// own front cell of the first column when the unit stands in the second and an enemy
    /// stands in the last front column, and on the last column's cell when it stands in the
    /// last but one and an enemy stands in the first; that needs another own front unit.
    /// The cell's own code is then what happens: a step there when it is free and next to
    /// the unit, a heal or blessing on an ally there, else an action spent for nothing.
    fn ai_retreat(&self, id: usize, opts: &[(usize, ActionKind)]) -> Option<Plan> {
        let f = &self.fighters[id];
        let (ab, sh, mp) = (f.base[Stat::AttackBlow], f.base[Stat::AttackShot], f.power);
        if f.slot.row != Row::Front || f.has(Bonus::Ghost) || f.actions <= 1 || f.ai_role == AiRole::Warrior || (ab > mp && ab > sh) {
            return None;
        }
        let others = self.living(f.team).filter(|o| o.slot.row == Row::Front).count() > 1;
        let alone_mage = self.living(f.team).count() == 1 && f.ai_role == AiRole::Mage;
        let moves = self.moves(id);
        let mut cands: Vec<(Slot, f64, Slot)> = Vec::new();
        if others || alone_mage {
            cands.extend(moves.iter().filter(|m| m.row == Row::Back).map(|&m| {
                let front = self.at(f.team, Slot::new(Row::Front, m.col)).filter(|&o| o != id);
                (m, 1000.0 + front.map_or(0, |o| self.fighters[o].hp) as f64, m)
            }));
        }
        let cols = self.formation.cols;
        let enemy_front = |c: u8| self.at(f.team.other(), Slot::new(Row::Front, c)).is_some();
        if others && f.slot.col == 1 && enemy_front(cols - 1) {
            cands.push((Slot::new(Row::Front, 0), 1.0, Slot::new(Row::Front, 0)));
        }
        if others && f.slot.col + 2 == cols && enemy_front(0) {
            cands.push((Slot::new(Row::Front, cols - 1), 1.0, Slot::new(Row::Front, cols - 1)));
        }
        let (_, to) = self.pick(cands)?;
        Some(if moves.contains(&to) {
            Plan::Move(to)
        } else if let Some(&(t, k)) = self.at(f.team, to).and_then(|t| opts.iter().find(|o| o.0 == t)) {
            Plan::Act(t, k)
        } else {
            // A cell with no code: the action is spent and nothing happens, as a pass.
            Plan::Pass
        })
    }

    /// The strike power of `a` on `t` (485b3c for a strike): protection, the nature table
    /// and GodAnger/GodStrike, without Drying.
    fn strike_power(&self, a: usize, t: usize) -> i64 {
        self.strike_damage(a, t, self.hostile_power_of(a, t, self.fighters[a].power)) as i64
    }

    /// Magic by the caster's school (486bb9: Life, 487e99: Elemental, 488928: Death). It only
    /// picks a cell; the cell's own action (heal or bless, curse or strike) is what is cast.
    /// Every school scores the cells of rows 1 and 2.
    fn ai_magic(&self, id: usize, opts: &[(usize, ActionKind)]) -> Option<Plan> {
        let f = &self.fighters[id];
        if !f.stats.is_mage() {
            return None;
        }
        let in_rows = |t: &usize| self.fighters[*t].slot.row.is_active();
        let hostile: Vec<usize> = opts.iter().filter(|o| matches!(o.1, ActionKind::Strike | ActionKind::Curse)).map(|o| o.0).filter(in_rows).collect();
        let friendly: Vec<usize> = opts.iter().filter(|o| matches!(o.1, ActionKind::Heal | ActionKind::Bless)).map(|o| o.0).filter(in_rows).collect();
        let act = |t: usize| {
            let k = opts.iter().find(|o| o.0 == t).map(|o| o.1).expect("an option");
            Plan::Act(t, k)
        };
        let mp = f.power as i64;
        let dir = f.stats.magic_direction();
        let cms = self.opt().curse_main_spell.max(1) as i64;
        let wound = |t: usize| (self.fighters[t].max_hp() - self.fighters[t].hp) as i64;
        let shielded = |t: usize| self.fighters[t].base.has_any(&[Bonus::Unvulnerabe, Bonus::Ghost]);
        match self.school(id)? {
            MagicSchool::Life => {
                let ghostly = hostile.iter().any(|&t| shielded(t));
                let shooters = hostile.iter().any(|&t| self.fighters[t].base[Stat::AttackShot] >= 1);
                if dir.helps_allies() && !ghostly {
                    // The biggest wound, but not one below a quarter of the power, nor an
                    // undead's.
                    let heal = self.pick_target(friendly.iter().map(|&t| {
                        let v = wound(t);
                        (t, if v * 4 < mp || self.fighters[t].stats.nature == Nature::Undead { 0.0 } else { v as f64 })
                    }));
                    if let Some((_, t)) = heal {
                        return Some(act(t));
                    }
                    let bless = self.pick_target(friendly.iter().map(|&t| {
                        let tf = &self.fighters[t];
                        if tf.mods.defence >= 1 || tf.actions <= 0 {
                            return (t, 0.0);
                        }
                        let d = (tf.base[Stat::DefenceBlow] + 20 + tf.base[Stat::DefenceShot]).max(1) as i64;
                        let mut v = tf.ai_power as i64 * 100 * tf.base[Stat::Manevres] as i64 / d;
                        if !shooters {
                            if tf.slot.row == Row::Back {
                                v /= 5;
                            }
                        } else if tf.ai_role == AiRole::Mage {
                            v *= 2;
                        } else if tf.slot.row == Row::Front {
                            v *= 3;
                        }
                        (t, v as f64)
                    }));
                    if let Some((_, t)) = bless {
                        return Some(act(t));
                    }
                }
                if !dir.hits_enemies() {
                    return None;
                }
                let strike = self.pick_target(hostile.iter().map(|&t| (t, self.life_strike_score(id, t) as f64)));
                strike.map(|(_, t)| act(t))
            }
            MagicSchool::Elemental => self.ai_elemental(id, &hostile, &friendly).map(act),
            MagicSchool::Death => {
                if dir.hits_enemies() {
                    // Nearly dead and too weak to strike well: it picks its own cell, a
                    // self-cast if one is offered, else a pass.
                    let best = self.pick_target(hostile.iter().map(|&t| (t, self.strike_power(id, t) as f64)));
                    if let Some((p, _)) = best {
                        let (hp, max) = (f.hp as i64, f.max_hp() as i64);
                        if p as i64 <= mp / cms && hp <= max / 4 && max - mp >= hp {
                            return Some(if friendly.contains(&id) { act(id) } else { Plan::Pass });
                        }
                    }
                    let strike = self.pick_target(hostile.iter().map(|&t| {
                        let tf = &self.fighters[t];
                        let p = self.strike_power(id, t);
                        if p <= 0 {
                            return (t, 0.0);
                        }
                        let n = f.actions as i64;
                        let v = if tf.weakened() { n * p } else { p / cms / 2 + 1 + (n - 1) * p };
                        let kill = if tf.hp as i64 <= v { 20 - 2 * (tf.hp as i64 / p) } else { 0 };
                        let m = tf.base[Stat::Manevres] as i64;
                        // The threat: the target's damage on the caster times its Manevres; with
                        // none, the role's minimum.
                        let threat = |dmg: i64, top: i64, low: i64| {
                            let d = dmg * m;
                            if d > 0 { (top - f.hp as i64 / d).max(low) } else { low }
                        };
                        let th = match tf.ai_role {
                            AiRole::Shooter => threat(self.physical_damage(t, id, ActionKind::Shot) as i64, 16, 3),
                            AiRole::Mage => threat(self.strike_power(t, id), 12, 2),
                            AiRole::Warrior => threat(self.physical_damage(t, id, ActionKind::Melee) as i64, 8, 1),
                        };
                        (t, (tf.ai_power as i64 * ((kill + th) * v)) as f64)
                    }));
                    if let Some((_, t)) = strike {
                        return Some(act(t));
                    }
                }
                if !dir.helps_allies() {
                    return None;
                }
                let heal = self.pick_target(friendly.iter().map(|&t| {
                    let tf = &self.fighters[t];
                    (t, if matches!(tf.stats.nature, Nature::Undead | Nature::Elemental) { wound(t) as f64 } else { 0.0 })
                }));
                if let Some((_, t)) = heal {
                    return Some(act(t));
                }
                let bless = self.pick_target(friendly.iter().map(|&t| {
                    let tf = &self.fighters[t];
                    // A blessed unit is no pick under `bless_once` (the once-a-turn rule, see `option_at`).
                    let ok = (!tf.blessed || !self.content.experimental.bless_once) && tf.actions > 0 && tf.ai_role != AiRole::Mage;
                    (t, if ok { (tf.actions as i64 * tf.ai_power as i64 * tf.hp as i64) as f64 } else { 0.0 })
                }));
                bless.map(|(_, t)| act(t))
            }
        }
    }

    /// A Life mage's score for an enemy cell (4879c0..487c93): the curse or strike value V
    /// times the target's worth, ×3 for a cursed target V can kill, by nature.
    fn life_strike_score(&self, id: usize, t: usize) -> i64 {
        let tf = &self.fighters[t];
        let life = (2 * self.opt().curse_main_spell / 3).max(1) as i64;
        let p = self.strike_power(id, t);
        let (db, ds) = (tf.base[Stat::DefenceBlow] as i64, tf.base[Stat::DefenceShot] as i64);
        let v = if p < 1 {
            0
        } else if !tf.cursed {
            // Razdor fixes the original's bug: its second term compared DefenceShot but added
            // DefenceBlow (4879c0).
            let q = p / life;
            3 * (db.min(q) + ds.min(q)) + 1
        } else {
            self.fighters[id].actions as i64 * p
        };
        let shielded = tf.base.has_any(&[Bonus::Unvulnerabe, Bonus::Ghost]);
        let mut s = if shielded { 3 * tf.ai_power as i64 } else { db + ds + tf.ai_power as i64 * tf.actions as i64 };
        s *= v;
        if tf.hp as i64 <= v && tf.cursed && !tf.base.has_any(&[Bonus::DeathCurse, Bonus::Ghost]) {
            s *= 3;
        }
        match tf.stats.nature {
            Nature::Undead => s,
            Nature::Elemental => s * 2 / 3,
            _ => s / 3,
        }
    }

    /// Elemental magic (487c93, 487e99): per side a main and an alternative value, the cells
    /// scanned row by row and column by column (not in the picker's order), a strictly
    /// higher value winning. Own side: haste (main) or heal (alternative); enemy side: slow
    /// (main) or strike (alternative). The alternative replaces the main when strictly
    /// higher, and the own side wins only when strictly higher than the enemy's.
    fn ai_elemental(&self, id: usize, hostile: &[usize], friendly: &[usize]) -> Option<usize> {
        let f = &self.fighters[id];
        let team = f.team;
        let mp = f.power as i64;
        let tier = actions_for(self.content.options.build, f.power, self.magic_moves_of(id)) as i64;
        let by_cell = |v: &[usize]| {
            let mut v = v.to_vec();
            v.sort_by_key(|&t| (self.fighters[t].slot.row, self.fighters[t].slot.col));
            v
        };
        let all_ghost = self.living(team).all(|u| u.has(Bonus::Ghost));
        let enemies = self.living(team.other()).count() as i64;
        let shields = self.living(team.other()).filter(|e| e.base.has_any(&[Bonus::Unvulnerabe, Bonus::Ghost])).count() as i64;
        // ÷10 for the own side when half the enemies are shielded, unless the target has
        // GodAnger or GodStrike, or it is a Life or Elemental mage while the *caster* can
        // reach enemies (the original reads the caster's direction there).
        let caster_hostile = f.stats.magic_direction().hits_enemies();
        let shield_rule = |t: usize, v: i64| {
            let tf = &self.fighters[t];
            let life_or_elemental = matches!(tf.base.magic, Some(MagicSchool::Life | MagicSchool::Elemental));
            if shields > 0 && enemies / 2 <= shields && !tf.base.has_any(&[Bonus::GodAnger, Bonus::GodStrike]) && (!life_or_elemental || !caster_hostile) {
                v / 10
            } else {
                v
            }
        };
        let (mut main, mut alt) = ([(0i64, None::<usize>); 2], [(0i64, None::<usize>); 2]);
        let better = |slot: &mut (i64, Option<usize>), v: i64, t: usize| {
            if v > slot.0 {
                *slot = (v, Some(t));
            }
        };
        let own = by_cell(friendly);
        let mean = self.mean_initiative[team.other().index()];
        for &t in &own {
            let tf = &self.fighters[t];
            // Haste: not the caster itself, not hasted yet, with an action left (a unit of 0
            // Manevres passes the action test, Community c25da0).
            if t == id || tf.mods.initiative >= 1 || (tf.actions <= 0 && tf.base[Stat::Manevres] != 0) {
                continue;
            }
            let mut v = experience::round_half_even((tier * tf.ai_power as i64 * tf.base[Stat::Initiative] as i64) as f64 / mean);
            if tf.slot.row == Row::Front {
                // Scaled down by the hits it needs to kill the enemies facing it (4863e8).
                let c = tf.slot.col as i32;
                let s: i64 = (c - 1..=c + 1).filter(|&k| (0..self.formation.cols as i32).contains(&k)).map(|k| self.hits_to_kill(t, k as u8)).sum();
                let l = tier + tf.actions as i64;
                if s < l && l != 0 {
                    v = experience::round_half_even(v as f64 * s as f64 / l as f64);
                }
            }
            better(&mut main[0], shield_rule(t, v), t);
        }
        for &t in &own {
            let tf = &self.fighters[t];
            if tf.wounded() {
                let v = (2 * mp / 3).min((tf.max_hp() - tf.hp) as i64);
                better(&mut alt[0], shield_rule(t, v), t);
            }
        }
        for &t in &by_cell(hostile) {
            let tf = &self.fighters[t];
            let s = actions_for(self.content.options.build, self.hostile_power_of(id, t, f.power), self.magic_moves_of(id)) as i64 * tf.ai_power as i64;
            let ten = if all_ghost && tf.cursed { 10 } else { 1 };
            if s < 1 || tf.mods.initiative < 0 || tf.actions < 1 {
                better(&mut alt[1], self.strike_power(id, t) * ten, t);
            } else {
                let slow = tf.actions as i64 * s;
                better(&mut main[1], slow, t);
                if f.actions > 1 {
                    better(&mut alt[1], (slow + self.strike_power(id, t)) * ten, t);
                }
            }
        }
        for side in 0..2 {
            if main[side].0 < alt[side].0 {
                main[side] = alt[side];
            }
        }
        let side = if main[1].0 < main[0].0 { 0 } else { 1 };
        main[side].1.filter(|_| main[side].0 > 0)
    }

    /// The AI's own-cell action: a self-cast when its cell offers one, else a pass.
    fn own_cell_plan(&self, id: usize) -> Plan {
        match self.options(id, id).first() {
            Some(&kind) => Plan::Act(id, kind),
            None => Plan::Pass,
        }
    }

    /// Moves when nothing else scored, and everything a reserve unit does (489549). The AI
    /// never moves into the reserve; with nothing better it takes its own cell.
    fn ai_move(&self, id: usize, opts: &[(usize, ActionKind)]) -> Plan {
        let f = &self.fighters[id];
        let (team, from) = (f.team, f.slot);
        let moves = self.moves(id);
        let enemy_at = |row: Row, c: u8| self.at(team.other(), Slot::new(row, c)).is_some();
        let cols = self.formation.cols;
        let best = match from.row {
            // A pure warrior behind steps forward: `3·|MP| + AS` of the own back-row unit in
            // that column (another column than its own), +2 facing an enemy, +1.
            Row::Back if f.base[Stat::AttackShot] == 0 && f.power == 0 => self.pick(moves.iter().filter(|m| m.row == Row::Front).map(|&m| {
                let behind = self.at(team, Slot::new(Row::Back, m.col)).filter(|_| m.col != from.col);
                let support = behind.map_or(0, |o| 3 * self.fighters[o].power.abs() + self.fighters[o].base[Stat::AttackShot]);
                let facing = if enemy_at(Row::Front, m.col) { 2 } else { 0 };
                (m, (support + facing + 1) as f64, Some(m))
            })),
            // Any other back-row unit looks for a cell code that is never written.
            Row::Back => None,
            // Front row: `2·(4 − |d|)` per enemy front unit at d columns and `4 − |d|` per enemy
            // back unit, negative far away (no floor). Only the cells with a code of their own
            // keep their score: the cells it can step to, its own cell (a pass or a self-cast)
            // and, for a friendly caster, an ally's front cell it could heal or bless, in any
            // column; picking that one casts on the ally (489549 zeroes only the cells of code
            // 0).
            Row::Front => {
                let score = |c: u8| {
                    (0..cols)
                        .map(|e| {
                            let d = c.abs_diff(e) as i32;
                            i32::from(enemy_at(Row::Front, e)) * 2 * (4 - d) + i32::from(enemy_at(Row::Back, e)) * (4 - d)
                        })
                        .sum::<i32>()
                };
                let allies = opts.iter().filter(|o| o.0 != id && matches!(o.1, ActionKind::Heal | ActionKind::Bless) && self.fighters[o.0].slot.row == Row::Front);
                let cells = moves
                    .iter()
                    .filter(|m| m.row == Row::Front)
                    .map(|&m| (m, FrontPick::Move(m)))
                    .chain(std::iter::once((from, FrontPick::Own)))
                    .chain(allies.map(|&(t, k)| (self.fighters[t].slot, FrontPick::Cast(t, k))));
                match self.pick(cells.map(|(s, p)| (s, score(s.col) as f64, p))) {
                    Some((_, FrontPick::Move(m))) => return Plan::Move(m),
                    Some((_, FrontPick::Cast(t, k))) => return Plan::Act(t, k),
                    _ => None,
                }
            }
            Row::Reserve => {
                // A mage tends the most wounded reserve unit it can target.
                if f.ai_role == AiRole::Mage {
                    let tend = opts.iter().filter(|o| matches!(o.1, ActionKind::Heal | ActionKind::Bless) && self.fighters[o.0].slot.row == Row::Reserve);
                    let heal = self.pick(tend.map(|&(t, k)| {
                        let tf = &self.fighters[t];
                        (tf.slot, (tf.max_hp() - tf.hp) as f64, (t, k))
                    }));
                    if let Some((_, (t, k))) = heal {
                        return Plan::Act(t, k);
                    }
                }
                if f.ai_role == AiRole::Warrior {
                    // 2 for the front row, 1 for the back row.
                    self.pick(moves.iter().filter(|m| m.row.is_active()).map(|&m| (m, (3 - m.row.number()) as f64, Some(m))))
                } else {
                    // The nearest back-row cell; with 6 columns the Community starts the scan at
                    // the second column (c26c7e).
                    let skip_first = cols == 6;
                    self.pick(moves.iter().filter(|m| m.row == Row::Back && !(skip_first && m.col == 0)).map(|&m| (m, (3 - m.col.abs_diff(from.col) as i32) as f64, Some(m))))
                }
            }
        };
        match best {
            Some((_, Some(m))) => Plan::Move(m),
            _ => self.own_cell_plan(id),
        }
    }

    /// The action the AI would take with the active fighter, if it attacks or casts.
    pub fn ai_choice(&self) -> Option<(usize, ActionKind)> {
        match self.ai_plan()? {
            Plan::Act(t, k) => Some((t, k)),
            _ => None,
        }
    }

    /// Plays one action of the active fighter automatically.
    pub fn ai_step(&mut self) -> Option<Step> {
        let _eng = crate::rules::recording::hook::engine_scope();
        self.step_by(false)
    }

    fn step_by(&mut self, hero: bool) -> Option<Step> {
        let _eng = crate::rules::recording::hook::engine_scope();
        let plan = self.plan(hero)?;
        self.step_plan(plan)
    }

    /// Carries out `plan` for the active unit; `None` if the rules refuse it.
    fn step_plan(&mut self, plan: Plan) -> Option<Step> {
        let actor = self.active()?;
        match plan {
            Plan::Act(t, kind) => {
                let hit = self.act_with(t, kind).ok()?;
                Some(Step::Act { actor, hit })
            }
            Plan::Move(to) => {
                let from = self.fighters[actor].slot;
                self.move_active(to).ok()?;
                Some(Step::Move { actor, from, to })
            }
            Plan::Pass => {
                self.pass();
                Some(Step::Wait { actor })
            }
        }
    }

    /// Quick battle (a Razdor extra the players asked for, like the auto-combat of other
    /// games): the battle is played out at once with the battle AI on both sides, the
    /// player's units under the same rules as any AI side (the reserve rules, no simulation
    /// shortcuts; see [`Battle::ai_step`]). Only the watching is skipped: the outcome, the
    /// log and the XP shares are those of a battle played step by step. Deploys as the
    /// cards stand when still deploying. Deterministic; stops after [`AUTO_PLAY_STEPS`]
    /// steps at most (the turn limit ends every battle long before). Returns the outcome.
    pub fn auto_play_to_end(&mut self) -> Outcome {
        let _eng = crate::rules::recording::hook::engine_scope();
        self.begin();
        for _ in 0..AUTO_PLAY_STEPS {
            if self.outcome() != Outcome::Ongoing {
                break;
            }
            self.auto_step();
        }
        self.outcome()
    }

    /// One step of the quick battle: the active fighter's action by the battle AI, whatever
    /// its side. A plan that cannot be carried out still ends the unit's turn (a wait). The
    /// watched quick battle plays these one by one on screen, so stopping to watch, or
    /// skipping to the end, ends as [`Battle::auto_play_to_end`] would have.
    pub fn auto_step(&mut self) -> Option<Step> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::AutoStep);
        self.auto_step_by(false)
    }

    fn auto_step_by(&mut self, hero: bool) -> Option<Step> {
        let actor = self.active()?;
        self.step_by(hero).or_else(|| {
            self.skip();
            Some(Step::Wait { actor })
        })
    }

    /// The hero's auto-battle (a Razdor extra the players asked for, main only): as
    /// [`Battle::auto_play_to_end`], but the player's units play by the hero's rules
    /// ([`Battle::hero_auto_step`]).
    pub fn hero_auto_play_to_end(&mut self) -> Outcome {
        // A quick battle of a deployment begins it first, as the screen's first action does: its
        // `Begin` is recorded before the `HeroAutoPlay` act (the record then shows the deployment).
        self.start_play();
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::HeroAutoPlay);
        self.begin();
        for _ in 0..AUTO_PLAY_STEPS {
            if self.outcome() != Outcome::Ongoing {
                break;
            }
            self.hero_auto_step();
        }
        self.outcome()
    }

    /// One step of the hero's auto-battle. The enemy plays by the original's AI; the
    /// player's units by the same AI with two changes, so a formation the player built
    /// stays as it is: a front-row unit never steps back (the original's retreat of
    /// shooters and mages, [`Battle::ai_retreat`]), and a healer or blesser with nothing to
    /// cast keeps its cell instead of moving. Nobody enters the reserve, as before; a unit
    /// in the reserve still comes out.
    pub fn hero_auto_step(&mut self) -> Option<Step> {
        let _rec = crate::rules::recording::actions::battle_scope(|| crate::rules::recording::actions::BattleAct::HeroAutoStep);
        self.auto_step_by(true)
    }

    // ------------------------------------------------------------------------------------
    // After the battle
    // ------------------------------------------------------------------------------------

    /// `team`'s strength now: its living units with their current HP and rows. A side that
    /// surrendered has none left, so its strength is 0 (483ecc tests the flag).
    pub fn strength_now(&self, team: Team) -> i64 {
        let side: Vec<SideUnit> = self.fighters.iter().filter(|f| f.team == team && f.alive()).map(side_unit).collect();
        experience::side_strength(&side)
    }

    /// Each survivor's share of `team`'s XP pool once the battle is over, before any
    /// modifier (experience.md §3): pool = the enemy's starting strength div 20 × the share
    /// of `team`'s starting HP not lost; share = [`experience::share`] by row and activity.
    /// The dead get nothing but count in the divisor. A side that surrendered gets nothing:
    /// the original works out its shares, then takes its units off the field (48bb10).
    pub fn xp_awards(&self, team: Team) -> Vec<XpAward> {
        if self.deploying || self.outcome() == Outcome::Ongoing {
            return Vec::new();
        }
        let own = self.start[team.index()];
        let pool = self.pool(team);
        (0..self.fighters.len())
            .filter(|&i| self.fighters[i].team == team && self.fighters[i].alive())
            .map(|i| {
                let f = &self.fighters[i];
                XpAward { fighter: i, xp: experience::share(pool, own.count, f.slot.row, f.useful, f.taken, f.actions.max(0)) }
            })
            .collect()
    }

    /// `team`'s XP pool (experience.md §3): from the enemy's starting strength, the HP it
    /// lost, the pre-simulation's predicted loss and its largest loss in one turn.
    pub fn pool(&self, team: Team) -> i64 {
        let t = team.index();
        experience::battle_pool(self.start[team.other().index()].strength, self.start[t].hp, self.side_lost(team), self.predicted[t], self.max_turn_lost[t])
    }

    /// The pre-simulation's HP loss of `team` (0 before [`Battle::begin`] or without one).
    pub fn predicted_loss(&self, team: Team) -> i64 {
        self.predicted[team.index()]
    }

    /// What the player's survivors gain: only after a victory, each share ×
    /// `HeroExpirienceModificator` × the difficulty factor × the beaten army's correction,
    /// capped by the Community limit ([`experience::player_gain`]).
    pub fn player_xp(&self) -> Vec<XpAward> {
        if self.outcome() != Outcome::Victory {
            return Vec::new();
        }
        let o = self.opt();
        self.xp_awards(Team::Player)
            .into_iter()
            .map(|a| {
                // The beta's function 31: kind 1 scales the XP inside the float product
                // (0x48b4637), kind 2 caps every unit's XP after it.
                let xp = experience::player_gain_scale(a.xp, o.hero_experience_modificator, o.difficulty_factor, self.xp_correction, self.reward_scale);
                let xp = self.reward_cap.map_or(xp, |cap| xp.min(cap));
                XpAward { xp, ..a }
            })
            .collect()
    }

    /// What an AI side gains in a battle between AI armies: each share ×
    /// `AIExpiriencePercent` / 100, for a side that still has strength at the end.
    pub fn ai_xp(&self, team: Team) -> Vec<XpAward> {
        if self.strength_now(team) <= 0 {
            return Vec::new();
        }
        let pct = self.opt().ai_experience_percent;
        self.xp_awards(team).into_iter().map(|a| XpAward { xp: experience::ai_gain(a.xp, pct), ..a }).collect()
    }

    /// Final state of the player's fighters. The hero cannot die while a unit of his army
    /// survives: he comes back with 1 HP (4906a0). Slots are where they stand at the end:
    /// the army's formation is rebuilt from the battle grid (4988c0, see
    /// `Game::settle_battle` for the units without a cell).
    ///
    /// Razdor's «Юниты не умирают» (`ExperimentalRules::undying_units`): while the army
    /// survives, every dead unit of the player's comes back with 1 HP the same way. Only the
    /// fighters of the battle are counted, so a corpse from an earlier battle stays one; the
    /// battle has no summoned units. An army wiped out (a defeat) keeps the classic result.
    pub fn player_results(&self) -> Vec<FighterResult> {
        let survivors = self.living(Team::Player).next().is_some();
        let undying = survivors && self.content.experimental.undying_units;
        self.fighters
            .iter()
            .filter_map(|f| {
                let squad_index = f.squad_index?;
                let hp = if !f.alive() && survivors && (f.is_hero || undying) { 1 } else { f.hp.max(0) };
                Some(FighterResult { squad_index, hp, slot: f.slot })
            })
            .collect()
    }
}

/// The battle AI's strength and role of a unit (4836cc): the best of AB, AS and MP plus a
/// third of the other two, with the bonus additions; a mage if its MP reaches two thirds of
/// that, else a shooter if its AS does, else a warrior (no attack at all makes a mage).
/// `plain` takes the roles without the bonus adds (the lab's plain-roles side, see
/// [`Battle::use_plain_roles`]); the power keeps its adds either way.
fn ai_power_role(s: &Stats, plain: bool) -> (i32, AiRole) {
    let (ab, sh, mp) = (s[Stat::AttackBlow], s[Stat::AttackShot], s[Stat::MagicPower]);
    let top = ab.max(sh).max(mp);
    let mut power = top + (ab + sh + mp - top) / 3;
    power += [(Bonus::GodAnger, 10), (Bonus::ArmorIgnore, 15), (Bonus::GodStrike, 20), (Bonus::Counterblow, ab), (Bonus::FlankStrike, 10)]
        .iter()
        .filter(|(b, _)| s.has(b))
        .map(|(_, v)| v)
        .sum::<i32>();
    let role = match if plain { experience::role_plain(s) } else { experience::role(s) } {
        Role::Mage => AiRole::Mage,
        Role::Shooter => AiRole::Shooter,
        Role::Melee => AiRole::Warrior,
    };
    (power, role)
}

/// Whether the battle AI takes `s` for a warrior (the plain-free role, as the AI sees it; 4836cc).
pub(crate) fn is_warrior(s: &Stats) -> bool {
    ai_power_role(s, false).1 == AiRole::Warrior
}

/// Community `Berserk` (c256c8): the attack modifier is `((maxHP − HP) × 75 × AB / maxHP) / 100`,
/// two truncating divisions. Razdor fixes the original's bug: the product was 32-bit and
/// wrapped for a Bastion's huge AB; here it is exact.
fn berserk(f: &Fighter) -> i32 {
    let max = f.base.max_hp().max(1) as i64;
    let lost = max - (f.hp as i64).clamp(0, max);
    (lost * BERSERK_PERCENT as i64 * f.base[Stat::AttackBlow] as i64 / max / 100).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

mod clone;
mod max_ai;
pub use max_ai::lab;
pub use max_ai::{MaxBudget, MaxControl, MaxMove, MaxPoll, MaxReport, MaxStakes, MaxTables, MaxThinker, MAX_AI_BUDGET, MAX_QUICK_BUDGET};

#[cfg(test)]
mod tests;
