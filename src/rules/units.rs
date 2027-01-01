//! Units: effective stats and persistent unit instances (level, XP, HP, items).
//!
//! A unit's role follows from its stats, as in the original (mechanics.md 1.2): melee
//! attack > 0 makes a warrior, ranged attack > 0 a shooter, magic power > 0 with a school a
//! mage. A unit can be several at once.

use std::ops::{Index, IndexMut};

use crate::i18n::tr;
use super::content::{Bonus, Content, ItemId, MagicDirection, MagicSchool, Nature, SpellDef, Stat, StatMods, UnitId, WageKind};
use super::experience;
use super::formation::{Row, Slot};
use super::items::{self, MAX_SLOTS};

/// Effective stats of a unit: numbers by [`Stat`] plus magic, nature and bonuses.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Stats {
    values: [i32; Stat::ALL.len()],
    pub magic: Option<MagicSchool>,
    pub direction: Option<MagicDirection>,
    pub nature: Nature,
    /// The unit's own bonus plus those granted by worn items.
    pub bonuses: Vec<Bonus>,
    /// Community: percent of physical damage ignored.
    pub evasion: i32,
    /// Community per-unit overrides of the magic power floor and drain.
    pub min_magic_power: Option<i32>,
    pub mana_drain: Option<i32>,
}

/// By hand for `clone_from`, which keeps the bonus list's buffer (Razdor's battle search
/// copies positions so).
impl Clone for Stats {
    fn clone(&self) -> Self {
        let Stats { values, magic, direction, nature, ref bonuses, evasion, min_magic_power, mana_drain } = *self;
        Stats { values, magic, direction, nature, bonuses: bonuses.clone(), evasion, min_magic_power, mana_drain }
    }

    fn clone_from(&mut self, src: &Self) {
        let Stats { values, magic, direction, nature, bonuses, evasion, min_magic_power, mana_drain } = src;
        self.values = *values;
        self.magic = *magic;
        self.direction = *direction;
        self.nature = *nature;
        self.bonuses.clone_from(bonuses);
        self.evasion = *evasion;
        self.min_magic_power = *min_magic_power;
        self.mana_drain = *mana_drain;
    }
}

fn stat_index(s: Stat) -> usize {
    Stat::ALL.iter().position(|x| *x == s).expect("in ALL")
}

impl Index<Stat> for Stats {
    type Output = i32;
    fn index(&self, s: Stat) -> &i32 {
        &self.values[stat_index(s)]
    }
}

impl IndexMut<Stat> for Stats {
    fn index_mut(&mut self, s: Stat) -> &mut i32 {
        &mut self.values[stat_index(s)]
    }
}

impl Stats {
    /// Base stats of a type at `level` (1 = as hired): the definition plus `d-*` for each
    /// level above the first. Magic power needs a school (without one it is 0); protections,
    /// regeneration and vampirism grow by [`experience::percent_stat`] (experience.md §2).
    pub fn of_level(content: &Content, id: UnitId, level: i32) -> Stats {
        let def = content.unit(id);
        let mut s = Stats {
            values: Stat::ALL.map(|st| def.stat(st)),
            magic: def.magic,
            direction: def.magic_direction,
            nature: def.nature,
            bonuses: def.bonus.iter().cloned().collect(),
            evasion: def.evasion.unwrap_or(0),
            min_magic_power: def.min_magic_power,
            mana_drain: def.mana_drain,
        };
        let levels = (level - 1).max(0);
        if def.magic.is_none() {
            // Without a school a unit has no magic power at all.
            s[Stat::MagicPower] = 0;
        }
        for (&st, &d) in &def.level_up {
            if st == Stat::MagicPower && def.magic.is_none() {
                continue;
            }
            if experience::is_percent_stat(st) {
                s[st] = experience::percent_stat(s[st], d, levels);
            } else {
                s[st] += d * levels;
            }
        }
        for st in Stat::ALL.into_iter().filter(|&st| experience::is_percent_stat(st) && !def.level_up.contains_key(&st)) {
            s[st] = experience::percent_stat(s[st], 0, 0);
        }
        s
    }

    /// Adds `times` × each modifier.
    pub fn add(&mut self, mods: &StatMods, times: i32) {
        for (&st, &v) in mods {
            self[st] += v * times;
        }
    }

    pub fn has(&self, b: &Bonus) -> bool {
        self.bonuses.contains(b)
    }

    pub fn has_any(&self, bs: &[Bonus]) -> bool {
        bs.iter().any(|b| self.has(b))
    }

    pub fn is_warrior(&self) -> bool {
        self[Stat::AttackBlow] > 0
    }

    pub fn is_shooter(&self) -> bool {
        self[Stat::AttackShot] > 0
    }

    pub fn is_mage(&self) -> bool {
        self[Stat::MagicPower] > 0 && self.magic.is_some()
    }

    /// Whom the mage's magic reaches; a school without a direction counts as `ToAll` (guess).
    pub fn magic_direction(&self) -> MagicDirection {
        self.direction.unwrap_or(MagicDirection::ToAll)
    }

    /// Percent protection against hostile magic of `school`.
    pub fn protection(&self, school: MagicSchool) -> i32 {
        self[match school {
            MagicSchool::Life => Stat::ProtectLife,
            MagicSchool::Death => Stat::ProtectDeath,
            MagicSchool::Elemental => Stat::ProtectElemental,
        }]
    }

    pub fn max_hp(&self) -> i32 {
        self[Stat::Hits]
    }

    /// Stats never go negative; a unit keeps at least 1 HP maximum.
    pub fn clamp(&mut self) {
        for v in &mut self.values {
            *v = (*v).max(0);
        }
        self[Stat::Hits] = self[Stat::Hits].max(1);
    }

    /// Row a newly hired unit of this kind goes to: warriors in front, the rest behind.
    pub fn preferred_row(&self) -> Row {
        if self.is_warrior() {
            Row::Front
        } else {
            Row::Back
        }
    }

    /// "warrior", "shooter", "mage" or a combination such as "warrior, mage".
    pub fn role(&self) -> String {
        let mut r = Vec::new();
        if self.is_warrior() {
            r.push(tr("warrior"));
        }
        if self.is_shooter() {
            r.push(tr("shooter"));
        }
        if self.is_mage() {
            r.push(tr("mage"));
        }
        if r.is_empty() {
            r.push(tr("civilian"));
        }
        r.join(", ")
    }
}

/// Lasting world spells a unit holds at once (unit +0x24, magic-items.md §4.1).
pub const SPELL_SLOTS: usize = 4;

/// One of a unit's spell slots: the spell (1-based id) and the game minute it ends. A slot
/// whose end is not after now is empty at the next rebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct SpellSlot {
    pub spell: u32,
    pub until: u64,
}

/// The fraction of a hit point a wounded unit carries from one rebuild to the next (unit
/// +0x1b3): its HP follows its maximum in single-precision floating point.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct HpCarry(pub f32);

impl PartialEq for HpCarry {
    fn eq(&self, other: &HpCarry) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for HpCarry {}

/// HP after the maximum went from `old_max` to `new_max` (the rebuild's step 14, 0x4908a8):
/// dead stays dead, unhurt (at or above the old maximum) stays unhurt; a wounded unit gets
/// `new_max × (hp + carry) / old_max` as a single float, its whole part as HP (at least 1)
/// and the fraction carried; above the new maximum it is unhurt.
pub fn follow_max(hp: i32, carry: &mut HpCarry, old_max: i32, new_max: i32) -> i32 {
    if hp <= 0 || hp >= old_max || old_max <= 0 {
        carry.0 = 0.0;
        return if hp <= 0 { hp } else { new_max };
    }
    let v = ((hp as f64 + carry.0 as f64) * new_max as f64 / old_max as f64) as f32;
    let whole = v.trunc();
    carry.0 = v - whole;
    let mut hp = whole as i32;
    if hp == 0 {
        hp = 1;
        carry.0 = 0.0;
    }
    if hp > new_max {
        carry.0 = 0.0;
        hp = new_max;
    }
    hp
}

#[derive(Debug, PartialEq, Eq)]
pub enum PromoteError {
    /// Not in this unit's upgrade tree, or its level is too low.
    NotAvailable,
}

/// A persistent army member.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Unit {
    /// Still an ordinary army member; excluded only from the player's battles when enabled.
    #[serde(default)]
    pub battle_disabled: bool,
    /// Successful drinks since the army's last battle, including instant healing.
    #[serde(default)]
    pub potions_drunk: u8,
    pub def: UnitId,
    /// 1 as hired.
    pub level: i32,
    /// Progress towards the next level.
    pub xp: i32,
    pub hp: i32,
    /// Cell in the battle formation.
    pub slot: Slot,
    /// Missed the last payday: refuses to fight until paid.
    pub unpaid: bool,
    /// Game minute of the last payday it was paid (or it joined). A unit whose last pay is
    /// more than `MaxTimeNotUpkeep` ago leaves at a noon when money is short.
    #[serde(default)]
    pub last_paid: u64,
    /// Hiring kind for the wage formula (the hero is [`WageKind::Leader`]).
    pub wage_kind: WageKind,
    /// Game minute of death; a corpse (HP 0) stays in the army until it is resurrected or
    /// buried (mechanics.md 2.5).
    pub died_at: Option<u64>,
    /// Worn items: [`MAX_SLOTS`] cells, of which the rules use [`items::slot_count`]. Older
    /// saves hold four.
    #[serde(deserialize_with = "items::deserialize_cells")]
    pub items: [Option<ItemId>; MAX_SLOTS],
    /// Drunk potions whose effect lasts until the end of the next battle.
    pub potions: Vec<ItemId>,
    /// A named character of the scenario (1-based); 0 for an ordinary unit.
    pub named: u16,
    /// Joined through a scenario event (events can take such units away again).
    pub from_event: bool,
    /// Its first `personal` worn slots hold its own items: while it lives they cannot be
    /// taken off (unit +0x18; 0x4c24f4 refuses a worn slot below it, 0x4c280c shows
    /// `[Army] ItemI`). A map army's first unit gets the count of the items it wears at load.
    #[serde(default)]
    pub personal: u8,
    /// Item cells the beta's opcode 6 locked (beta fix97: 0x48b5570): bit k set, cell k
    /// refuses take-off and swap. 0: none, as an older save.
    #[serde(default)]
    pub locked: u8,
    /// The last time the garrison tab opened while it was in the hero's army (unit+0x1bb):
    /// a garrison unit counts as paid a day after it (economy.md §2). 0: never, as a hire.
    #[serde(default)]
    pub seen: u64,
    /// Lasting world spells on it (`rules::magic`).
    #[serde(default)]
    pub spells: [Option<SpellSlot>; SPELL_SLOTS],
    /// Percent of its maximum HP lost to `p-LifeLose` curses (unit +0x1bf): permanent until
    /// a positive `p-LifeLose` lowers it.
    #[serde(default)]
    pub drain: i32,
    /// See [`HpCarry`].
    #[serde(default)]
    pub carry: HpCarry,
    /// The player switched this unit's promotion sign off («Не напоминать» in the army
    /// window's tree). It hides the green «+» until the player switches it on again: nothing
    /// clears it by itself, neither a level gained nor a promotion ([`Unit::promote`]).
    /// Razdor's own setting, not in the original.
    /// Older saves hold the level it was switched off at (under the key `sign_off_level`, 0:
    /// none): any non-zero value reads as off ([`sign_off_from_save`]).
    #[serde(default, alias = "sign_off_level", deserialize_with = "sign_off_from_save")]
    pub sign_off: bool,
}

/// Reads the switch from a save: a flag, or the level number of the older saves (0: on).
fn sign_off_from_save<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Flag(bool),
        Level(i64),
    }
    Ok(match <Saved as serde::Deserialize>::deserialize(d)? {
        Saved::Flag(on) => on,
        Saved::Level(level) => level != 0,
    })
}

impl Unit {
    pub fn new(content: &Content, def: UnitId, slot: Slot) -> Unit {
        let hp = content.unit(def).hits.max(1);
        let wage_kind = WageKind::of(content.unit(def));
        Unit {
            battle_disabled: false,
            potions_drunk: 0,
            def,
            level: 1,
            xp: 0,
            hp,
            slot,
            unpaid: false,
            last_paid: 0,
            wage_kind,
            died_at: None,
            items: [None; MAX_SLOTS],
            potions: Vec::new(),
            named: 0,
            from_event: false,
            personal: 0,
            locked: 0,
            seen: 0,
            spells: [None; SPELL_SLOTS],
            drain: 0,
            carry: HpCarry::default(),
            sign_off: false,
        }
    }

    pub fn name<'a>(&self, content: &'a Content) -> &'a str {
        &content.unit(self.def).name
    }

    /// Stats without items or potions.
    pub fn base_stats(&self, content: &Content) -> Stats {
        Stats::of_level(content, self.def, self.level)
    }

    /// Its current stats: the original's rebuild of level stats, worn items, potions, the
    /// spells in its slots and its drain ([`items::rebuild_stats`]).
    pub fn stats(&self, content: &Content) -> Stats {
        items::rebuild_stats(content, self, &self.spell_defs(content))
    }

    /// The spells in its slots, in slot order.
    pub fn spell_defs<'a>(&self, content: &'a Content) -> Vec<&'a SpellDef> {
        self.spells.iter().flatten().filter_map(|s| content.spell(s.spell)).collect()
    }

    /// Empties the spell slots whose end is not after `now`; true if one was.
    pub fn expire_spells(&mut self, now: u64) -> bool {
        let mut any = false;
        for slot in &mut self.spells {
            if slot.is_some_and(|s| s.until <= now) {
                *slot = None;
                any = true;
            }
        }
        any
    }

    /// The rebuild after a change of its maximum from `old_max`: its HP follows
    /// ([`follow_max`]).
    pub fn follow_max(&mut self, content: &Content, old_max: i32) {
        let new_max = self.max_hp(content);
        self.hp = follow_max(self.hp, &mut self.carry, old_max, new_max);
    }

    pub fn max_hp(&self, content: &Content) -> i32 {
        self.stats(content).max_hp()
    }

    pub fn heal_full(&mut self, content: &Content) {
        self.hp = self.max_hp(content);
    }

    pub fn alive(&self) -> bool {
        self.hp > 0
    }

    pub fn xp_to_next(&self, content: &Content) -> i32 {
        content.xp_to_next(self.def, self.level)
    }

    /// Tactical cost with worn items, standing in a building of `building_defence`.
    pub fn tactical(&self, content: &Content, building_defence: i32) -> i32 {
        experience::tactical(content, self.def, &self.stats(content), building_defence)
    }

    /// Adds XP by the original's gain rule ([`experience::add_xp`]): a gain below 1 adds
    /// nothing; levels follow while enough is banked, the rest is kept. The gain itself
    /// changes no HP; the stat rebuild after it (for the player's army right after the
    /// battle screen, 0x497240) finds the old maximum and rescales a wounded unit's HP to the
    /// new one ([`follow_max`], experience.md §2). Returns levels gained. The per-battle
    /// Community cap is applied by the caller.
    pub fn gain_xp(&mut self, content: &Content, amount: i32) -> i32 {
        let before = self.max_hp(content);
        let (level, xp, gained) = experience::add_xp(self.level, self.xp, amount, |l| content.xp_to_next(self.def, l));
        self.level = level;
        self.xp = xp;
        if gained > 0 {
            self.follow_max(content, before);
        }
        gained
    }

    /// The upgrade tree: every `NextUnitN` option of this class, with its required level
    /// and whether it can be taken now. `hero` says whether this is the player's first unit
    /// (the caller knows its squad index; see [`Unit::can_promote`]).
    pub fn upgrade_tree(&self, content: &Content, hero: bool) -> Vec<(UnitId, i32, bool)> {
        let ready = self.can_promote(hero);
        content
            .unit(self.def)
            .upgrades
            .iter()
            .filter_map(|u| u.target.map(|t| (UnitId(t), u.level.max(1) + 1)))
            .filter(|(id, _)| content.try_unit(*id).is_some())
            .map(|(id, level)| (id, level, ready))
            .collect()
    }

    /// The original lets the player promote any unit that has gained a level (level 2 here,
    /// its level 1), whatever `NextUnitNLevel` says; the hero never: experience.md §4, «The
    /// player» («any unit except the hero (the first unit)»; the army screen's 4c3d38 → 4b1a04).
    /// The hero is the player's first unit, so the caller says it (`hero`): not the wage kind.
    /// A unit that joined from an AI army keeps that army's leader kind ([`WageKind::Leader`],
    /// as the original's record does), and it is an ordinary unit (the player's report 1631:
    /// a named unit that joined from an army was taken for the hero and could never be promoted).
    fn can_promote(&self, hero: bool) -> bool {
        self.level >= 2 && !hero
    }

    /// Classes this unit may be promoted to now (`hero`: see [`Unit::upgrade_tree`]).
    pub fn promotions(&self, content: &Content, hero: bool) -> Vec<UnitId> {
        self.upgrade_tree(content, hero).into_iter().filter(|&(_, _, ok)| ok).map(|(id, _, _)| id).collect()
    }

    /// Whether an option of its upgrade tree is open now (`hero`: see [`Unit::upgrade_tree`]).
    pub fn promotion_ready(&self, content: &Content, hero: bool) -> bool {
        self.upgrade_tree(content, hero).iter().any(|&(_, _, ok)| ok)
    }

    /// The green «+» on its card: it can be promoted now, and the player has not switched
    /// the sign off ([`Unit::set_sign_off`]). The promotion itself is not affected: the tree
    /// still offers it. The hero has no «+» and no «Не напоминать» switch.
    pub fn promotion_sign(&self, content: &Content, hero: bool) -> bool {
        self.promotion_ready(content, hero) && !self.sign_off()
    }

    /// The «+» is switched off for this unit (until the player switches it on again).
    pub fn sign_off(&self) -> bool {
        self.sign_off
    }

    /// Switches the «+» off for this unit, or on again.
    pub fn set_sign_off(&mut self, off: bool) {
        self.sign_off = off;
    }

    /// Switch to class `to` from the upgrade tree, free of charge. The unit starts the new
    /// class at level 1 (experience.md §4, 0x4b1df0), with its XP dropped as the original drops
    /// it. `keep_xp` (Razdor's «Опыт при повышении сохраняется», `ExperimentalRules::keep_xp`) keeps the XP,
    /// banked into the new class by the gain rule, as the hero keeps what is left over a level.
    /// Its worn items stay worn, whether the new class could put them on or not (the original
    /// never checks), and the stat rebuild after it rescales a wounded unit's HP to the new maximum.
    pub fn promote(&mut self, content: &Content, to: UnitId, keep_xp: bool, hero: bool) -> Result<(), PromoteError> {
        if !self.promotions(content, hero).contains(&to) {
            return Err(PromoteError::NotAvailable);
        }
        let before = self.max_hp(content);
        let banked = if keep_xp { self.xp } else { 0 };
        self.def = to;
        (self.level, self.xp, _) = experience::add_xp(1, 0, banked, |l| content.xp_to_next(to, l));
        // The switch is the player's, not the class's: a promotion keeps it, as a level gain does.
        self.follow_max(content, before);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::content::testkit::*;
    use crate::rules::content::{UnitDef, Upgrade};

    fn militia() -> UnitDef {
        let mut u = warrior(1, 20, 5);
        u.level_up = StatMods::from([(Stat::Hits, 5), (Stat::AttackBlow, 2), (Stat::Initiative, 1)]);
        u.upgrades = vec![Upgrade { target_name: "guard".into(), target: Some(2), level: 2, slot: 2 }];
        u
    }

    fn slot() -> Slot {
        Slot::new(Row::Front, 0)
    }

    #[test]
    fn roles_follow_the_stats() {
        let c = content(vec![warrior(1, 10, 0), shooter(2, 10), mage(3, 10, MagicSchool::Life, MagicDirection::ToAlly)], vec![]);
        let s = |id| Stats::of_level(&c, UnitId(id), 1);
        assert!(s(1).is_warrior() && !s(1).is_shooter() && !s(1).is_mage());
        assert!(s(2).is_shooter() && s(2).preferred_row() == Row::Back);
        assert!(s(3).is_mage() && s(3).role() == "mage");
    }

    #[test]
    fn level_ups_apply_d_deltas() {
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.hp = 30;
        assert_eq!(u.gain_xp(&c, 59), 0);
        assert_eq!(u.gain_xp(&c, 1 + 84 + 10), 2, "60 then 84");
        assert_eq!((u.level, u.xp), (3, 10));
        let s = u.stats(&c);
        assert_eq!((s.max_hp(), s[Stat::AttackBlow], s[Stat::Initiative]), (60, 24, 12));
        assert_eq!(u.hp, 36, "a wounded unit's HP follows its maximum: 60 × 30 / 50");
        let mut fresh = Unit::new(&c, UnitId(1), slot());
        fresh.gain_xp(&c, 60);
        assert_eq!(fresh.hp, 55, "an unhurt one is at the new maximum");
    }

    #[test]
    fn percent_stats_grow_towards_100_and_magic_needs_a_school() {
        let mut u = militia();
        u.protect_life = 20;
        u.magic_power = 5;
        u.level_up = StatMods::from([(Stat::ProtectLife, 5), (Stat::MagicPower, 3), (Stat::Regen, 10)]);
        let c = content(vec![u], vec![]);
        let s = Stats::of_level(&c, UnitId(1), 3);
        assert_eq!((s[Stat::ProtectLife], s[Stat::Regen], s[Stat::MagicPower]), (28, 19, 0), "no school, no magic");
    }

    #[test]
    fn xp_overflow_is_kept_and_negative_xp_ignored() {
        let c = content(vec![militia()], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        assert_eq!(u.gain_xp(&c, -50), 0);
        assert_eq!(u.xp, 0);
        // 60 + 84 + 118 = 262; 300 leaves 38 towards level 4.
        assert_eq!(u.gain_xp(&c, 300), 3);
        assert_eq!((u.level, u.xp), (4, 38));
        // No cap outside battles.
        let mut big = Unit::new(&c, UnitId(1), slot());
        big.gain_xp(&c, 100_000);
        assert!(big.level > 10);
    }

    #[test]
    fn promotion_through_the_upgrade_tree() {
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        assert_eq!(u.upgrade_tree(&c, false), vec![(UnitId(2), 3, false)]);
        assert!(u.promotions(&c, false).is_empty(), "needs a level");
        assert_eq!(u.promote(&c, UnitId(2), false, false), Err(PromoteError::NotAvailable));
        u.gain_xp(&c, 60);
        assert_eq!(u.level, 2);
        assert_eq!(u.promotions(&c, false), vec![UnitId(2)], "NextUnitNLevel is not checked for the player");
        u.gain_xp(&c, 20);
        u.hp = 30; // of 55
        assert_eq!(u.promote(&c, UnitId(2), false, false), Ok(()));
        // The guard's maximum is 50 against the militia's 55: 50 × 30 / 55 = 27.27.
        assert_eq!((u.def, u.level, u.xp, u.hp), (UnitId(2), 1, 0, 27), "level 1, XP dropped as the original does, HP rescaled");
        assert!((u.carry.0 - 0.272_727).abs() < 1e-4, "{}", u.carry.0);
    }

    #[test]
    fn promotion_resets_xp_by_default_and_keeps_it_with_the_option() {
        // 0x4b1df0: the promotion starts at level 1 with no XP. Razdor's option keeps the XP.
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut reset = Unit::new(&c, UnitId(1), slot());
        reset.gain_xp(&c, 60);
        reset.gain_xp(&c, 20);
        assert_eq!((reset.level, reset.xp), (2, 20));
        let mut kept = reset.clone();
        assert_eq!(reset.promote(&c, UnitId(2), false, false), Ok(()));
        assert_eq!((reset.def, reset.level, reset.xp), (UnitId(2), 1, 0), "the default drops the XP");
        assert_eq!(kept.promote(&c, UnitId(2), true, false), Ok(()));
        assert_eq!((kept.def, kept.level, kept.xp), (UnitId(2), 1, 20), "the option keeps it");
    }

    #[test]
    fn the_hero_is_never_promoted_and_has_no_sign() {
        // experience.md §4, «The player»: any unit except the hero. The hero has a tree and a
        // level 3, yet no option, no «+» and no way to switch the «+» off; an ordinary unit at
        // level 2 keeps its sign.
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut hero = Unit::new(&c, UnitId(1), slot());
        hero.wage_kind = WageKind::Leader;
        hero.gain_xp(&c, 1_000);
        assert!(hero.level >= 3);
        assert!(!hero.promotion_sign(&c, true), "the hero shows no «+»");
        assert!(!hero.promotion_ready(&c, true), "the hero has no open option");
        assert!(hero.promotions(&c, true).is_empty());
        assert!(hero.upgrade_tree(&c, true).iter().all(|&(_, _, ok)| !ok), "the tree is shown locked");
        assert_eq!(hero.clone().promote(&c, UnitId(2), false, true), Err(PromoteError::NotAvailable));

        let mut ordinary = Unit::new(&c, UnitId(1), slot());
        ordinary.gain_xp(&c, 60);
        assert!(ordinary.promotion_sign(&c, false), "an ordinary unit at level 2 shows the sign");
        assert_eq!(ordinary.promotions(&c, false), vec![UnitId(2)]);

        // Report 1631: a named unit that joined from an AI army keeps that army's leader kind (0),
        // yet is not the hero: the first unit is. Its promotion is offered like any unit's.
        let mut joined = Unit::new(&c, UnitId(1), slot());
        joined.wage_kind = WageKind::Leader;
        joined.gain_xp(&c, 60);
        assert!(joined.promotion_sign(&c, false), "a leader-kind unit that is not the first unit shows the sign");
        assert_eq!(joined.promotions(&c, false), vec![UnitId(2)]);
    }

    #[test]
    fn the_promotion_sign_can_be_switched_off() {
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.gain_xp(&c, 60);
        assert!(u.promotion_sign(&c, false), "a level 2 unit with an open option shows the sign");
        u.set_sign_off(true);
        assert!(!u.promotion_sign(&c, false), "switched off: no sign");
        assert!(u.promotion_ready(&c, false) && u.sign_off(), "the tree still offers the promotion");
        assert_eq!(u.promotions(&c, false), vec![UnitId(2)], "promotion stays possible while hidden");
        u.gain_xp(&c, 0);
        assert!(!u.promotion_sign(&c, false), "a gain of nothing keeps it off");
        u.set_sign_off(false);
        assert!(u.promotion_sign(&c, false), "switched back on");
    }

    #[test]
    fn level_up_keeps_the_sign_switched_off() {
        // A player's report: the switch came back at every new level of the same unit.
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.gain_xp(&c, 60);
        u.set_sign_off(true);
        u.gain_xp(&c, 1_000);
        assert!(u.level > 2, "the unit gains a level");
        assert!(u.sign_off(), "the switch survives the level-up");
        assert!(!u.promotion_sign(&c, false), "no sign at the new level either");
        assert!(u.promotion_ready(&c, false), "the promotion is still offered");
        u.gain_xp(&c, 1_000);
        assert!(!u.promotion_sign(&c, false), "and at the level after");
    }

    #[test]
    fn promotion_keeps_the_sign_switched_off() {
        // The switch belongs to the player, not to the class: a promotion keeps it.
        let c = content(vec![militia(), warrior(2, 30, 8)], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.gain_xp(&c, 60);
        u.set_sign_off(true);
        assert_eq!(u.promote(&c, UnitId(2), false, false), Ok(()));
        assert_eq!(u.def, UnitId(2));
        assert!(u.sign_off(), "the promoted unit keeps the switch");
        assert!(!u.promotion_sign(&c, false), "and its «+» stays hidden");
        u.set_sign_off(false);
        assert!(!u.sign_off());
    }

    #[test]
    fn the_switch_is_saved_and_an_older_save_loads_it_off() {
        let c = content(vec![militia()], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.gain_xp(&c, 60);
        u.set_sign_off(true);
        let text = serde_json::to_string(&u).unwrap();
        let back: Unit = serde_json::from_str(&text).unwrap();
        assert_eq!(back, u);
        assert!(back.sign_off());
        // A save from before the switch has no such field: the sign is on.
        let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
        old.as_object_mut().unwrap().remove("sign_off");
        let old: Unit = serde_json::from_value(old).unwrap();
        assert!(!old.sign_off());
        // An older save keeps the level the switch was made at under `sign_off_level`: a
        // non-zero level reads as off, 0 as on.
        let mut legacy: serde_json::Value = serde_json::from_str(&text).unwrap();
        let obj = legacy.as_object_mut().unwrap();
        obj.remove("sign_off");
        obj.insert("sign_off_level".into(), 2.into());
        let legacy: Unit = serde_json::from_value(legacy).unwrap();
        assert!(legacy.sign_off(), "a level number from an older save reads as switched off");
        let mut none = serde_json::from_str::<serde_json::Value>(&text).unwrap();
        let obj = none.as_object_mut().unwrap();
        obj.remove("sign_off");
        obj.insert("sign_off_level".into(), 0.into());
        assert!(!serde_json::from_value::<Unit>(none).unwrap().sign_off());
    }

    #[test]
    fn level_up_rescales_a_wounded_unit_as_the_spec_example() {
        // 30 of 50 HP, the level brings 55: 55 × 30 / 50 = 33.
        let mut u = warrior(1, 20, 5);
        u.level_up = StatMods::from([(Stat::Hits, 5)]);
        let c = content(vec![u], vec![]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.hp = 30;
        assert_eq!(u.gain_xp(&c, 60), 1);
        assert_eq!(u.hp, 33);
        let mut dead = Unit::new(&c, UnitId(1), slot());
        dead.hp = 0;
        dead.gain_xp(&c, 60);
        assert_eq!((dead.level, dead.hp), (2, 0), "a corpse banks XP and stays dead");
    }

    #[test]
    fn promotion_keeps_worn_items() {
        // A shield on a militiaman promoted to a shooter, who could not put one on.
        let c = content(vec![militia(), shooter(2, 10)], vec![item(1, crate::rules::content::ArtefactType::Shield)]);
        let mut u = Unit::new(&c, UnitId(1), slot());
        u.items[0] = Some(ItemId(1));
        u.level = 2;
        u.promote(&c, UnitId(2), false, false).unwrap();
        assert!(items::slot_for(&c, &u, ItemId(1)).is_err());
        assert_eq!(u.items[0], Some(ItemId(1)), "the original never takes an item off");
    }
}
