//! A battle position as the value network's input: a fixed vector of integers
//! ([`features`] of them), the same order for every battle of every install.
//!
//! `[globals | rules | cells]`:
//! - **globals**: the turn, the initiative scan, the buildings, each side's worth and size,
//!   the Community patch's globals, and which side is to move (`own`: the side of the unit
//!   to act; `other`: its enemy). The vector is the same for a position whoever searches it:
//!   a value is always predicted for the side to move.
//! - **rules**: the content's options and the experimental switches the battle rules read.
//!   They differ between installs (the Evolution Mod runs the older Community exe), so a net
//!   trained on several installs can tell them apart.
//! - **cells**: `own` then `other`, each front row, back row, reserve, six columns; every cell
//!   holds the same [`UNIT`] numbers of the unit standing there, all 0 for an empty or a
//!   blocked cell. The numbers are the unit's stats, bonuses and state, never its id: mods and
//!   community maps change the units, and a net that knows the stats knows any unit.
//!
//! Complete: every field [`Battle::max_key`] names is here, except the ones the rules never
//! read once the battle began (the list, with the reasons, is in [`write`]'s comment).
//! Integer arithmetic only: the same position gives the same vector on x86 and on ARM, as
//! the bench and the quick battle promise for the search.
//!
//! A number is stored as `value / div` clamped to i16 (`div` a power of two, 1 for the small
//! ones; [`schema`] gives it per column). The large ones are stored on a log scale, [`lg`], with the
//! suffix `_lg`, so none is clamped. The Python side reads the same schema
//! (`tools/value-net/dataset.py`).

use std::sync::{Arc, OnceLock};

use super::super::WORTH_SCALE;
use crate::dt::data::{Bonus, MagicDirection, MagicSchool, Nature, Stat};
use crate::rules::battle::*;
use crate::rules::experience::Role;

/// The rows of a cell block, in order.
pub(crate) const ROWS: [Row; 3] = [Row::Front, Row::Back, Row::Reserve];
/// Columns of a cell block (the widest formation; narrower ones leave the rest 0).
pub(crate) const COLS: usize = 6;
/// Cell blocks: the side to move's, then its enemy's.
pub(crate) const CELLS: usize = 2 * ROWS.len() * COLS;
/// One block's cells.
const BLOCK: usize = ROWS.len() * COLS;

/// Where the encoder writes: the schema (the names) or the vector (the values). One pass
/// writes either, so the names and the numbers cannot drift apart.
pub(crate) trait Emit {
    /// One number: its name (made only by the schema's pass, so the vector's builds no
    /// string) in the schema; `value / div` clamped to i16 in the vector.
    fn val(&mut self, name: impl FnOnce() -> String, value: i64, div: i32);
}

/// The columns: their names and divisors, in the vector's order.
#[derive(Debug, serde::Serialize)]
pub(crate) struct Schema {
    pub names: Vec<String>,
    /// The stored number is the value divided by this (and clamped to i16).
    pub divs: Vec<i32>,
}

struct Names {
    names: Vec<String>,
    divs: Vec<i32>,
}

impl Emit for Names {
    fn val(&mut self, name: impl FnOnce() -> String, _: i64, div: i32) {
        self.names.push(name());
        self.divs.push(div);
    }
}

struct Values<'a> {
    out: &'a mut [i16],
    at: usize,
    /// Numbers too large for i16 (counted, for the dataset's statistics).
    saturated: u32,
}

impl Emit for Values<'_> {
    fn val(&mut self, _: impl FnOnce() -> String, value: i64, div: i32) {
        let v = value / div as i64;
        self.saturated += u32::from(v < i16::MIN as i64 || v > i16::MAX as i64);
        self.out[self.at] = v.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
        self.at += 1;
    }
}

/// A unit's number: the fighter `f`'s, or 0 with no unit in the cell.
macro_rules! u {
    ($e:expr, $f:expr, $name:expr, $div:expr, $get:expr) => {
        $e.val(|| $name, $f.map_or(0, $get), $div)
    };
}

/// The schema, built once by the encoder from a battle of the built-in demo content (the
/// names do not depend on the battle).
pub(crate) fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let empty = Battle::new(Arc::new(crate::rules::content::Content::builtin()), &[], &[], Team::Player);
        let mut n = Names { names: Vec::with_capacity(5000), divs: Vec::with_capacity(5000) };
        write(&empty, Team::Player, &mut n);
        let Names { names, divs } = n;
        Schema { names, divs }
    })
}

/// The number of columns ([`schema`]'s length).
pub(crate) fn features() -> usize {
    schema().names.len()
}

/// `AttackBlow` → `attack_blow`.
fn snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

impl Battle {
    /// The position as the net's input for `side` (the side to move: the unit to act's),
    /// written into `out` ([`features`] numbers): how many were too large for i16.
    pub(crate) fn max_features(&self, side: Team, out: &mut [i16]) -> u32 {
        assert!(out.len() >= features(), "the feature vector is {} numbers", features());
        let mut v = Values { out, at: 0, saturated: 0 };
        write(self, side, &mut v);
        v.saturated
    }

    /// The position as the net's input, a new vector.
    #[allow(dead_code)] // no caller yet: the sampler writes into its own buffer via max_features
    pub(crate) fn max_feature_vec(&self, side: Team) -> Vec<i16> {
        let mut v = vec![0; features()];
        let _ = self.max_features(side, &mut v);
        v
    }
}

/// Each side's worth ([`Battle::max_worth`]) and the HP and count of its standing units.
struct Sums {
    worth: [i64; 2],
    hp: [i64; 2],
    count: [i64; 2],
}

/// Writes the position of `b` for `side` (the side to move: `own`).
///
/// Left out of [`Battle::max_key`]'s fields, because the rules never read them once the
/// battle began: the content (one per battle: its rules are the `r_` block), the log, the
/// off-screen battles' side records (`stale`, `start_count`: `killable` reads the target's
/// own HP), the pre-simulation's (`predict`, `predicted`), the deployment's (`deployed`,
/// `bench`: `begin`'s start fix), the experience's (`xp_correction`, `surrender_mana`,
/// `turn_lost`, `max_turn_lost`, a fighter's `useful`, `taken`, `lost`, `xp`, `level`), the
/// cards' and the results' (a fighter's `name`, `at_start`, `items`, `spells`, `potion`,
/// `sign_off`, `is_hero`, `squad_index`, `named`; `sitting`), and the search's own switches.
fn write<E: Emit>(b: &Battle, side: Team, e: &mut E) {
    let other = side.other();
    let teams = [side, other];
    let standing = |t: Team| b.fighters.iter().filter(move |f| f.team == t && f.alive() && !f.surrendered);
    let sums = Sums { worth: teams.map(|t| b.max_worth(t)), hp: teams.map(|t| standing(t).map(|f| f.hp as i64).sum()), count: teams.map(|t| standing(t).count() as i64) };
    let total_worth = (sums.worth[0] + sums.worth[1]).max(1);
    let active = b.active();
    let (own, theirs) = ("own", "other");

    // ---- globals ----
    e.val(|| "g_own_is_player".to_owned(), i64::from(side == Team::Player), 1);
    e.val(|| "g_round".to_owned(), b.round as i64, 1);
    e.val(|| "g_turns_left".to_owned(), b.turn_limit() as i64 - b.round as i64, 1);
    e.val(|| "g_attacker_own".to_owned(), i64::from(b.attacker == side), 1);
    for (k, who) in [own, theirs].into_iter().enumerate() {
        e.val(|| format!("g_building_{who}"), b.building_defence[k] as i64, 1);
    }
    for (k, who) in [own, theirs].into_iter().enumerate() {
        e.val(|| format!("g_strength_defence_{who}"), b.strength_defence[k].map_or(-1, |v| v as i64), 1);
    }
    for (k, who) in [own, theirs].into_iter().enumerate() {
        e.val(|| format!("g_bare_strengths_{who}"), i64::from(b.bare_strengths[k]), 1);
        e.val(|| format!("g_knight_{who}"), i64::from(b.knight[k]), 1);
        e.val(|| format!("g_mean_initiative_{who}"), (b.mean_initiative[k] * 16.0) as i64, 1);
    }
    // 0 under way, 1 the turn limit, 2 a side wiped out, 3 own gave up, 4 other gave up.
    let ended = match b.ended {
        None => 0,
        Some(EndReason::TurnLimit) => 1,
        Some(EndReason::Wiped) => 2,
        Some(EndReason::Surrender(t)) => 3 + i64::from(t == other),
    };
    e.val(|| "g_ended".to_owned(), ended, 1);
    e.val(|| "g_threshold".to_owned(), b.threshold as i64, 1);
    e.val(|| "g_first_threshold".to_owned(), b.first_threshold as i64, 1);
    e.val(|| "g_cursor_own".to_owned(), i64::from(b.cursor.0 == side.index()), 1);
    e.val(|| "g_cursor_pos".to_owned(), b.cursor.1 as i64, 1);
    // Each fighter's index in its side's list, in one pass (`Battle::record_index` scans the
    // list again for every cell: quadratic in the fighters).
    let mut records = vec![0usize; b.fighters.len()];
    let mut listed_so_far = [0usize; 2];
    for (i, f) in b.fighters.iter().enumerate() {
        records[i] = listed_so_far[f.team.index()];
        listed_so_far[f.team.index()] += usize::from(f.listed());
    }
    e.val(|| "g_current".to_owned(), active.map_or(-1, |i| records[i] as i64), 1);
    for (k, who) in [own, theirs].into_iter().enumerate() {
        e.val(|| format!("g_start_strength_{who}_lg"), lg(b.start[k].strength), 1);
        e.val(|| format!("g_start_hp_{who}_lg"), lg(b.start[k].hp), 1);
        e.val(|| format!("g_start_count_{who}"), b.start[k].count as i64, 1);
    }
    e.val(|| "g_interactive".to_owned(), i64::from(b.interactive), 1);
    e.val(|| "g_screen_object".to_owned(), i64::from(b.screen_object), 1);
    e.val(|| "g_splash_state".to_owned(), b.splash.state as i64, 1);
    e.val(|| "g_splash_side".to_owned(), b.splash.line.map_or(-1, |(t, _)| i64::from(t == other)), 1);
    e.val(|| "g_splash_row".to_owned(), b.splash.line.map_or(-1, |(_, r)| ROWS.iter().position(|&x| x == r).unwrap_or(0) as i64), 1);
    e.val(|| "g_splash_col".to_owned(), b.splash.col as i64, 1);
    e.val(|| "g_splash_count".to_owned(), b.splash.count as i64, 1);
    e.val(|| "g_splash_left".to_owned(), i64::from(b.splash.left), 1);
    e.val(|| "g_splash_right".to_owned(), i64::from(b.splash.right), 1);
    e.val(|| "g_splash_actor_col".to_owned(), b.splash.actor_col as i64, 1);
    e.val(|| "g_ai_level".to_owned(), b.ai_level as i64, 1);
    e.val(|| "g_god".to_owned(), i64::from(b.god), 1);
    let patch = patch_globals();
    e.val(|| "g_patch_hunger_counter".to_owned(), patch.hunger_counter as i64, 1);
    e.val(|| "g_patch_hunger_seen".to_owned(), patch.hunger_seen as i64, 1);
    e.val(|| "g_patch_screen_living".to_owned(), patch.screen_living as i64, 1);
    e.val(|| "g_patch_side_blocks_own".to_owned(), patch.side_blocks[side.index()] as i64, 1);
    e.val(|| "g_patch_side_blocks_other".to_owned(), patch.side_blocks[other.index()] as i64, 1);
    e.val(|| "g_worth_own_lg".to_owned(), lg(sums.worth[0]), 1);
    e.val(|| "g_worth_other_lg".to_owned(), lg(sums.worth[1]), 1);
    e.val(|| "g_hp_own_lg".to_owned(), lg(sums.hp[0]), 1);
    e.val(|| "g_hp_other_lg".to_owned(), lg(sums.hp[1]), 1);
    e.val(|| "g_count_own".to_owned(), sums.count[0], 1);
    e.val(|| "g_count_other".to_owned(), sums.count[1], 1);

    // ---- rules ----
    let o = &b.content.options;
    e.val(|| "r_build_12".to_owned(), i64::from(o.build.has_12_features()), 1);
    for (name, v) in [
        ("r_bless_main", o.bless_main_spell),
        ("r_bless_next", o.bless_next_spell),
        ("r_wizard_main", o.wizard_main_spell),
        ("r_curse_main", o.curse_main_spell),
        ("r_curse_next", o.curse_next_spell),
        ("r_dec_life", o.dec_spell_life),
        ("r_dec_death", o.dec_spell_death),
        ("r_dec_elemental", o.dec_spell_elemental),
        ("r_min_life", o.min_spell_life),
        ("r_min_death", o.min_spell_death),
        ("r_min_elemental", o.min_spell_elemental),
        ("r_row2_def", o.row2_def),
    ] {
        e.val(|| name.to_owned(), v as i64, 1);
    }
    let x = &b.content.experimental;
    for (name, v) in [
        ("r_bless_once", x.bless_once),
        ("r_undead_poison_immune", x.undead_poison_immune),
        ("r_simultaneous_bonuses", x.simultaneous_bonuses),
        ("r_strict_initiative", x.strict_initiative),
        ("r_death_curse_counter", x.death_curse_counter),
    ] {
        e.val(|| name.to_owned(), i64::from(v), 1);
    }

    // ---- cells ----
    // Who stands where: at most one of a side's listed units per cell.
    let mut at = [None; CELLS];
    for (i, f) in b.fighters.iter().enumerate() {
        if let Some(k) = f.listed().then(|| cell_of(f.team == side, f.slot)).flatten() {
            at[k] = Some(i);
        }
    }
    for (k, &i) in at.iter().enumerate() {
        let (block, r, c) = (k / BLOCK, (k % BLOCK) / COLS, k % COLS);
        let team = teams[block];
        let f = i.map(|i| &b.fighters[i]);
        let name = |what: &str| format!("{}.{row}.c{c}.{what}", if block == 0 { own } else { theirs }, row = format!("{:?}", ROWS[r]).to_lowercase());
        e.val(|| name("exists"), i64::from(b.cells[team.index()][r][c]), 1);
        let share = f.map_or(0, |f| unit_worth(f) * 1000 / total_worth);
        unit(e, b, f, i.map(|i| (i, records[i])), i == active, share, &name);
    }
}

/// A cell's index in the vector's cell part: the side to move's block (`own`) comes first.
pub(crate) fn cell_of(own: bool, s: Slot) -> Option<usize> {
    let r = ROWS.iter().position(|&r| r == s.row)?;
    (usize::from(s.col) < COLS).then_some(usize::from(!own) * BLOCK + r * COLS + usize::from(s.col))
}

/// A log scale in integers, for the numbers that span many orders of magnitude (worths, HP, the
/// tactical value): 16 steps per power of two, so `lg(v)` is `16 * floor(log2 v)` plus the next four
/// bits, monotone, 0 for `v <= 0` (a negative value is not in the scale), at most 1007 for an i64.
pub(crate) fn lg(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let n = 63 - v.leading_zeros() as i64;
    let frac = if n >= 4 { (v >> (n - 4)) & 15 } else { (v << (4 - n)) & 15 };
    n * 16 + frac
}

/// One unit's worth now: its tactical value × [`WORTH_SCALE`] × its share of HP, the term
/// of [`Battle::max_worth`].
fn unit_worth(f: &Fighter) -> i64 {
    f.tactical.max(1) as i64 * WORTH_SCALE * f.hp as i64 / f.max_hp().max(1) as i64
}

/// The numbers of a cell's unit `f` (the fighter `i`), all 0 without one; `name` gives the
/// cell's column names.
fn unit<E: Emit>(e: &mut E, b: &Battle, f: Option<&Fighter>, at: Option<(usize, usize)>, active: bool, share: i64, name: &dyn Fn(&str) -> String) {
    e.val(|| name("listed"), i64::from(f.is_some()), 1);
    e.val(|| name("active"), i64::from(f.is_some() && active), 1);
    u!(e, f, name("hp"), 1, |f: &Fighter| f.hp as i64);
    u!(e, f, name("hp_max"), 1, |f: &Fighter| f.max_hp() as i64);
    u!(e, f, name("hp_base_max"), 1, |f: &Fighter| f.base.max_hp() as i64);
    u!(e, f, name("hp_permille"), 1, |f: &Fighter| f.hp as i64 * 1000 / f.max_hp().max(1) as i64);
    u!(e, f, name("tactical_lg"), 1, |f: &Fighter| lg(f.tactical as i64));
    u!(e, f, name("worth_lg"), 1, |f: &Fighter| lg(unit_worth(f)));
    e.val(|| name("worth_share"), f.map_or(0, |_| share), 1);
    for st in Stat::ALL {
        u!(e, f, name(&format!("stats_{}", snake(&format!("{st:?}")))), 1, |f: &Fighter| f.stats[st] as i64);
    }
    for st in Stat::ALL {
        u!(e, f, name(&format!("base_{}", snake(&format!("{st:?}")))), 1, |f: &Fighter| f.base[st] as i64);
    }
    u!(e, f, name("power"), 1, |f: &Fighter| f.power as i64);
    u!(e, f, name("drain"), 1, |f: &Fighter| f.drain as i64);
    u!(e, f, name("mod_attack"), 1, |f: &Fighter| f.mods.attack as i64);
    u!(e, f, name("mod_defence"), 1, |f: &Fighter| f.mods.defence as i64);
    u!(e, f, name("mod_initiative"), 1, |f: &Fighter| f.mods.initiative as i64);
    u!(e, f, name("mod_actions"), 1, |f: &Fighter| f.mods.actions as i64);
    u!(e, f, name("blessed"), 1, |f: &Fighter| i64::from(f.blessed));
    u!(e, f, name("cursed"), 1, |f: &Fighter| i64::from(f.cursed));
    u!(e, f, name("actions"), 1, |f: &Fighter| f.actions as i64);
    u!(e, f, name("cur_initiative"), 1, |f: &Fighter| f.cur_initiative as i64);
    u!(e, f, name("regen"), 1, |f: &Fighter| f.regen as i64);
    u!(e, f, name("bleed"), 1, |f: &Fighter| f.bleed as i64);
    u!(e, f, name("reserve_move"), 1, |f: &Fighter| i64::from(f.reserve_move));
    u!(e, f, name("suicided"), 1, |f: &Fighter| i64::from(f.suicided));
    u!(e, f, name("surrender"), 1, |f: &Fighter| f.surrender as i64);
    u!(e, f, name("surrendered"), 1, |f: &Fighter| i64::from(f.surrendered));
    for r in [Role::Melee, Role::Shooter, Role::Mage] {
        u!(e, f, name(&format!("role_{r:?}").to_lowercase()), 1, |f: &Fighter| i64::from(f.role == r));
    }
    for (what, r) in [("ai_warrior", AiRole::Warrior), ("ai_shooter", AiRole::Shooter), ("ai_mage", AiRole::Mage)] {
        u!(e, f, name(what), 1, |f: &Fighter| i64::from(f.ai_role == r));
    }
    u!(e, f, name("ai_power_lg"), 1, |f: &Fighter| lg(f.ai_power as i64));
    for n in Nature::ALL {
        u!(e, f, name(&format!("nature_{n:?}").to_lowercase()), 1, |f: &Fighter| i64::from(f.stats.nature == n));
    }
    e.val(|| name("school_none"), f.map_or(0, |f| i64::from(f.stats.magic.is_none())), 1);
    for s in [MagicSchool::Life, MagicSchool::Elemental, MagicSchool::Death] {
        u!(e, f, name(&format!("school_{s:?}").to_lowercase()), 1, |f: &Fighter| i64::from(f.stats.magic == Some(s)));
    }
    for (what, d) in [("dir_all", MagicDirection::ToAll), ("dir_enemy", MagicDirection::ToEnemy), ("dir_ally", MagicDirection::ToAlly)] {
        u!(e, f, name(what), 1, |f: &Fighter| i64::from(f.stats.magic_direction() == d));
    }
    for bonus in Bonus::known() {
        u!(e, f, name(&format!("bonus_{}", bonus.token()).to_lowercase()), 1, |f: &Fighter| i64::from(f.base.bonuses.contains(bonus)));
    }
    u!(e, f, name("evasion"), 1, |f: &Fighter| f.stats.evasion as i64);
    let drain = f.map(|f| b.drain_of(f.unit));
    e.val(|| name("drain_dec"), drain.map_or(0, |d| d.0 as i64), 1);
    e.val(|| name("drain_floor"), drain.map_or(0, |d| d.1 as i64), 1);
    e.val(|| name("type_power"), f.map_or(0, |f| i64::from(b.content.unit(f.unit).stat(Stat::MagicPower) != 0)), 1);
    e.val(|| name("record"), at.map_or(0, |(_, r)| r as i64), 1);
    e.val(|| name("crippled"), at.map_or(0, |(i, _)| i64::from(b.crippled(i))), 1);
}
