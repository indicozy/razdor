//! Battle rules on synthetic content, one test (at least) per row of the "Razdor now →
//! original" table in original-mechanics/battle.md.
use super::*;
use crate::rules::content::testkit::*;
use crate::rules::content::{ArtefactType, ItemId, MagicDirection, UnitDef};
use Row::*;

pub(super) const fn f(col: u8) -> Slot {
    Slot::new(Front, col)
}
pub(super) const fn b(col: u8) -> Slot {
    Slot::new(Back, col)
}
const fn r(col: u8) -> Slot {
    Slot::new(Reserve, col)
}

/// Test units: 10 warrior 30/5, 11 shooter 20, 12 Elemental enemy mage 40, 13 Life healer 20,
/// 14 Death mage 30, 15 Life strike mage 30, 16 undead warrior, 17 elemental warrior,
/// 18 weak warrior 10/0 with 200 HP (a punching bag), 1 = Knight hero class. All have 50 HP
/// (unless said), initiative 10 (the player's +1 makes 11) and one action.
fn units() -> Vec<UnitDef> {
    use MagicDirection::*;
    let bag = UnitDef { hits: 200, ..warrior(18, 10, 0) };
    vec![
        warrior(10, 30, 5),
        shooter(11, 20),
        mage(12, 40, MagicSchool::Elemental, ToEnemy),
        mage(13, 20, MagicSchool::Life, ToAlly),
        mage(14, 30, MagicSchool::Death, ToEnemy),
        mage(15, 30, MagicSchool::Life, ToEnemy),
        UnitDef { nature: Nature::Undead, ..warrior(16, 20, 0) },
        UnitDef { nature: Nature::Elemental, ..warrior(17, 20, 0) },
        bag,
        warrior(1, 30, 5),
    ]
}

fn content_with(extra: Vec<UnitDef>, formation: Formation) -> Arc<Content> {
    let mut us = units();
    for u in extra {
        us.retain(|x| x.id != u.id);
        us.push(u);
    }
    let mut c = content(us, vec![]);
    c.formation = formation;
    Arc::new(c)
}

/// A battle before `begin`, with `setup` applied.
fn prepared(c: &Arc<Content>, player: &[(u32, Slot)], enemies: &[(u32, Slot)], attacker: Team) -> Battle {
    let squad: Vec<Unit> = player.iter().map(|&(id, s)| Unit::new(c, UnitId(id), s)).collect();
    let p: Vec<_> = squad.iter().enumerate().collect();
    let e: Vec<Unit> = enemies.iter().map(|&(id, s)| Unit::new(c, UnitId(id), s)).collect();
    Battle::new(c.clone(), &p, &e, attacker)
}

fn battle_in(c: &Arc<Content>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    let mut bt = prepared(c, player, enemies, Team::Player);
    bt.begin();
    bt
}

fn battle(player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    battle_in(&content_with(vec![], Formation::WIDE), player, enemies)
}

pub(super) fn with(extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    battle_in(&content_with(extra, Formation::WIDE), player, enemies)
}

/// Today's Razdor rules on the parity switches `bless_once` and `undead_poison_immune` (both off
/// by default: the original's). The tests of Razdor's deviations build their battles with them.
fn razdor(c: Arc<Content>) -> Arc<Content> {
    Arc::new(c.with_experimental(crate::rules::content::ExperimentalRules { bless_once: true, undead_poison_immune: true, ..Default::default() }))
}

/// [`with`] under [`razdor`]'s rules.
fn with_razdor(extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    battle_in(&razdor(content_with(extra, Formation::WIDE)), player, enemies)
}

/// A battle where the enemy fights in a building of `defence`.
fn in_building(extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)], defence: i32) -> Battle {
    let c = content_with(extra, Formation::WIDE);
    let mut bt = prepared(&c, player, enemies, Team::Player);
    bt.set_building_defence(Team::Enemy, defence);
    bt.begin();
    bt
}

/// Makes `id` the active fighter by skipping others (fails after a while).
pub(super) fn turn_of(bt: &mut Battle, id: usize) {
    for _ in 0..200 {
        if bt.active() == Some(id) {
            return;
        }
        bt.skip();
    }
    panic!("fighter {id} never gets a turn");
}

fn to_round(bt: &mut Battle, round: u32) {
    while bt.round < round {
        bt.skip();
    }
}

fn bonus(id: u32, b: Bonus, base: UnitDef) -> UnitDef {
    UnitDef { id, bonus: Some(b), ..base }
}

fn acts(id: u32, n: i32, base: UnitDef) -> UnitDef {
    UnitDef { id, manevres: n, ..base }
}

/// Marks fighter `i`'s record with NoHeal's cripple mark.
fn cripple(bt: &mut Battle, i: usize) {
    let (t, k) = (bt.fighters[i].team.index(), bt.record_index(i));
    bt.crippled[t][k] = true;
}

/// 69: a heavy hitter, attack 100.
pub(super) fn hammer() -> UnitDef {
    warrior(69, 100, 0)
}

/// 84: armour 20, 300 HP.
fn armour() -> UnitDef {
    UnitDef { hits: 300, ..warrior(84, 1, 20) }
}

// --- reach (484c4c) ----------------------------------------------------------------------

#[test]
fn warrior_hits_front_cells_c_minus_1_to_c_plus_1() {
    let bt = battle(&[(10, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3)), (18, f(4)), (18, b(2))]);
    assert_eq!(bt.targets(0), vec![1, 2, 3]);
    assert!(bt.targets(0).iter().all(|&t| bt.options(0, t) == vec![ActionKind::Melee]));
}

#[test]
fn warrior_in_the_back_row_cannot_attack() {
    let bt = battle(&[(10, f(2)), (10, b(2))], &[(18, f(2))]);
    assert!(bt.targets(1).is_empty());
    assert!(bt.helpless(1) && !bt.helpless(0));
}

#[test]
fn long_strike_reaches_the_nearest_on_each_side_through_three_empty_cells() {
    let bt = battle(&[(10, f(2))], &[(18, f(0)), (18, f(5)), (18, f(4)), (18, b(2))]);
    assert_eq!(bt.targets(0), vec![1, 3]);
    assert_eq!(bt.options(0, 3), vec![ActionKind::LongStrike]);
    let bt = battle(&[(10, f(2))], &[(18, f(0)), (18, f(3))]);
    assert_eq!(bt.targets(0), vec![2]);
}

#[test]
fn shooter_reach_from_back_and_front_rows() {
    let bt = battle(&[(11, b(1)), (10, f(3))], &[(18, f(3)), (18, b(4))]);
    assert_eq!(bt.targets(0), vec![2, 3]);
    let bt = battle(&[(11, f(3))], &[(18, f(4)), (18, f(0)), (18, b(3))]);
    assert_eq!(bt.targets(0), vec![1]);
    let bt = battle(&[(11, f(3))], &[(18, f(0)), (18, b(3))]);
    assert_eq!(bt.targets(0), vec![1, 2]);
}

#[test]
fn hostile_mage_reach() {
    let bt = battle(&[(12, b(1)), (10, f(0))], &[(18, f(3)), (18, b(4))]);
    assert_eq!(bt.targets(0), vec![2, 3]);
    let bt = battle(&[(12, f(3))], &[(18, f(3)), (18, b(1))]);
    assert!(bt.targets(0).is_empty(), "front row, enemy opposite: cannot cast");
    let bt = battle(&[(12, f(3))], &[(18, f(0)), (18, b(3))]);
    assert_eq!(bt.targets(0), vec![1, 2]);
}

#[test]
fn a_multi_role_unit_gets_one_action_per_cell_magic_over_shot_over_melee() {
    let all = UnitDef { attack_blow: 30, attack_shot: 20, ..mage(40, 30, MagicSchool::Death, MagicDirection::ToEnemy) };
    // In the front row with an enemy opposite: the mage cannot cast, the shot beats melee.
    let bt = with(vec![all.clone()], &[(40, f(2))], &[(18, f(2))]);
    assert_eq!(bt.options(0, 1), vec![ActionKind::Shot]);
    // Nothing opposite: magic wins.
    let bt = with(vec![all.clone()], &[(40, f(1))], &[(18, f(4))]);
    assert_eq!(bt.options(0, 1), vec![ActionKind::Curse]);
    // In the first column the front is never clear: no spell, no shot, a long strike.
    let bt = with(vec![all], &[(40, f(0))], &[(18, f(4))]);
    assert_eq!(bt.options(0, 1), vec![ActionKind::LongStrike]);
}

// --- rows 6, 7: mage actions are automatic ---------------------------------------------------

#[test]
fn row6_hostile_mage_curses_a_fresh_target_then_strikes_it() {
    let caster = acts(41, 2, mage(41, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let mut bt = with(vec![caster], &[(41, b(2)), (10, f(0))], &[(18, f(2))]);
    assert_eq!(bt.options(0, 2), vec![ActionKind::Curse], "even a Life caster curses first");
    assert_eq!(bt.act_with(2, ActionKind::Strike), Err(ActionError::InvalidTarget), "no choice");
    assert_eq!(bt.act(2).unwrap().kind, ActionKind::Curse);
    assert!(bt.fighters[2].weakened());
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.kind, hit.amount), (ActionKind::Strike, 30));
    to_round(&mut bt, 2);
    assert_eq!(bt.options(0, 2), vec![ActionKind::Curse], "modifiers gone: curse again");
}

#[test]
fn row7_friendly_mage_heals_the_wounded_else_blesses_once_a_turn() {
    let healer = acts(42, 2, mage(42, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let mut bt = with_razdor(vec![healer], &[(42, b(2)), (10, f(2)), (10, f(3))], &[(18, f(2))]);
    assert_eq!(bt.options(0, 2), vec![ActionKind::Bless]);
    assert_eq!(bt.options(0, 0), vec![ActionKind::Bless], "itself too");
    bt.fighters[1].hp = 20;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Heal]);
    assert!(bt.options(0, 3).is_empty(), "ToAlly never targets enemies");
    assert_eq!(bt.active(), Some(0));
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.kind, hit.amount, bt.fighters[1].hp), (ActionKind::Heal, 20, 40));
    let hit = bt.act(2).unwrap();
    // Life 20: defence +(3·20/12 + 1) = 6, attack +3·20/24 = 2.
    assert_eq!(hit.buff, Buff { attack: 2, defence: 6, ..Buff::default() });
    assert!(bt.options(0, 2).is_empty(), "blessed this turn and unhurt");
    bt.fighters[2].hp = 30;
    assert_eq!(bt.options(0, 2), vec![ActionKind::Heal], "a blessed unit can still be healed");
    bt.fighters[2].hp = 50;
    to_round(&mut bt, 2);
    assert_eq!(bt.options(0, 2), vec![ActionKind::Bless], "the next turn it can be blessed again");
}

#[test]
fn row7_a_caster_in_the_reserve_tends_only_the_reserve() {
    let c = content_with(vec![], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(13, r(0)), (10, f(1)), (10, r(1))], &[(18, f(1))]);
    bt.fighters[1].hp = 10;
    assert!(bt.options(0, 1).is_empty(), "the front row is out of its reach");
    assert_eq!(bt.options(0, 2), vec![ActionKind::Bless]);
    bt.fighters[2].hp = 10;
    assert_eq!(bt.options(0, 2), vec![ActionKind::Heal]);
}

#[test]
fn elemental_caster_skips_unhurt_elemental_school_allies() {
    let haste = mage(43, 40, MagicSchool::Elemental, MagicDirection::ToAlly);
    let mut bt = with(vec![haste], &[(43, b(2)), (12, b(3))], &[(18, f(2))]);
    assert!(bt.options(0, 1).is_empty());
    bt.fighters[1].hp = 10;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Heal]);
}

// --- rows 1, 2, 3: modifiers last until the next turn; EternalGift --------------------------

#[test]
fn row1_curse_lasts_until_the_next_turn_starts() {
    let pair = acts(98, 2, warrior(98, 30, 5));
    let mut bt = with(vec![pair], &[(18, f(5)), (12, b(1))], &[(98, f(0))]);
    turn_of(&mut bt, 1);
    let hit = bt.act(2).unwrap();
    assert_eq!(hit.kind, ActionKind::Curse);
    // P 40: actions −1, initiative −(1 + 40/7): it acts at threshold 4 with one action.
    assert_eq!((bt.fighters[2].actions, bt.fighters[2].stats[Stat::Initiative]), (1, 4));
    assert_eq!(bt.active(), Some(2));
    to_round(&mut bt, 2);
    assert!(bt.fighters[2].mods.is_empty() && !bt.fighters[2].cursed);
    assert_eq!((bt.fighters[2].actions, bt.fighters[2].stats[Stat::Initiative]), (2, 10));
}

#[test]
fn row2_modifiers_add_up() {
    // A curse (defence −11, attack −3) and a Stun hit (initiative) in one turn add up.
    let mace = bonus(44, Bonus::Stun, warrior(44, 30, 0));
    let mut bt = with(vec![mace], &[(15, b(2)), (44, f(2))], &[(18, f(2))]);
    bt.act(2).unwrap();
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[2].mods, Buff { attack: -3, defence: -11, initiative: -3, actions: 0 });
}

#[test]
fn row3_eternal_gift_changes_battle_stats_stacks_and_its_life_blessing_raises_defence() {
    let saint = bonus(45, Bonus::EternalGift, acts(45, 2, mage(45, 36, MagicSchool::Life, MagicDirection::ToAll)));
    let mut bt = with(vec![saint], &[(45, b(2)), (10, f(0))], &[(18, f(5))]);
    let hit = bt.act_with(1, ActionKind::Bless).unwrap();
    assert_eq!(hit.buff, Buff { attack: 4, defence: 10, ..Buff::default() });
    let s = &bt.fighters[1].base;
    // The original's bug lowered both defences (to −5); Razdor fixes it.
    assert_eq!((s[Stat::AttackBlow], s[Stat::DefenceBlow], s[Stat::DefenceShot]), (34, 15, 15));
    assert!(bt.fighters[1].mods.is_empty());
    // Its curses stack: the target never looks weakened, so it is cursed again.
    let hit = bt.act(2).unwrap();
    assert_eq!(hit.kind, ActionKind::Curse);
    to_round(&mut bt, 3);
    turn_of(&mut bt, 0);
    assert_eq!(bt.act(2).unwrap().kind, ActionKind::Curse);
    // Life curses of P 36 and (drained, turn 3) 32: defence −13 − 11, attack −3 − 3.
    let s = &bt.fighters[2].base;
    assert_eq!((s[Stat::AttackBlow], s[Stat::DefenceBlow]), (4, -24));
    assert_eq!(bt.fighters[1].base[Stat::AttackBlow], 34, "still there turns later");
}

#[test]
fn row3_eternal_elemental_blessing_raises_base_initiative() {
    let wind = bonus(46, Bonus::EternalGift, mage(46, 40, MagicSchool::Elemental, MagicDirection::ToAlly));
    let mut bt = with(vec![wind], &[(10, f(0)), (46, b(2))], &[(18, f(5))]);
    bt.skip();
    let hit = bt.act(0).unwrap();
    assert_eq!(hit.buff, Buff { actions: 1, initiative: 6, ..Buff::default() });
    assert_eq!(bt.fighters[0].base[Stat::Initiative], 17);
    assert_eq!(bt.fighters[0].actions, 1, "the extra action is for this turn");
    to_round(&mut bt, 2);
    assert_eq!((bt.fighters[0].stats[Stat::Initiative], bt.fighters[0].actions), (17, 1));
}

// --- rows 4, 5: magic drain -------------------------------------------------------------

#[test]
fn row4_magic_drain_floors_raise_weak_casters_and_undead_death_gets_25() {
    let low = mage(47, 10, MagicSchool::Life, MagicDirection::ToAlly);
    let own = UnitDef { min_magic_power: Some(30), mana_drain: Some(1), ..mage(48, 32, MagicSchool::Elemental, MagicDirection::ToEnemy) };
    let lich = UnitDef { nature: Nature::Undead, ..mage(49, 30, MagicSchool::Death, MagicDirection::ToEnemy) };
    let zero = UnitDef { min_magic_power: Some(0), mana_drain: Some(0), ..mage(50, 20, MagicSchool::Life, MagicDirection::ToAlly) };
    let mut bt = with(
        vec![low, own, lich, zero],
        &[(12, b(1)), (13, b(2)), (14, b(3)), (47, b(4)), (48, r(2)), (49, r(3)), (50, f(0))],
        &[(18, f(5))],
    );
    let powers = |bt: &Battle| (0..7).map(|i| bt.fighters[i].stats[Stat::MagicPower]).collect::<Vec<_>>();
    assert_eq!(powers(&bt), vec![40, 20, 30, 10, 32, 30, 20]);
    let mut seen = vec![];
    for turn in 2..=6 {
        to_round(&mut bt, turn);
        seen.push(powers(&bt));
    }
    assert_eq!(seen[0], vec![35, 18, 28, 15, 31, 28, 18], "the weak Life caster rises to 15");
    assert_eq!(seen[1], vec![30, 16, 26, 15, 30, 26, 16]);
    assert_eq!(seen[4], vec![15, 15, 20, 15, 30, 25, 15], "an ini 0 falls back to the default");
}

#[test]
fn row5_concentration_adds_the_drain_without_a_cap() {
    let focus = bonus(51, Bonus::Concentration, mage(51, 30, MagicSchool::Elemental, MagicDirection::ToEnemy));
    let mut bt = with(vec![focus], &[(51, b(1)), (12, b(2))], &[(18, f(0))]);
    to_round(&mut bt, 2);
    assert_eq!((bt.fighters[0].stats[Stat::MagicPower], bt.fighters[1].stats[Stat::MagicPower]), (35, 35));
    to_round(&mut bt, 15);
    assert_eq!(bt.fighters[0].stats[Stat::MagicPower], 100);
}

// --- rows 8, 9, 10: undead casters, vampirism, the Life curse ---------------------------------

#[test]
fn row8_undead_elemental_and_death_curses_drain_life() {
    let lich = UnitDef { nature: Nature::Undead, ..mage(52, 30, MagicSchool::Death, MagicDirection::ToEnemy) };
    let wraith = UnitDef { nature: Nature::Undead, ..mage(53, 30, MagicSchool::Life, MagicDirection::ToEnemy) };
    let mut bt = with(vec![lich, wraith], &[(52, b(2)), (53, b(3)), (10, f(0))], &[(18, f(2)), (18, f(3))]);
    bt.fighters[0].hp = 10;
    // (30 / CurseMainSpell) / 2 + 1 = 4.
    let hit = bt.act(3).unwrap();
    assert_eq!((hit.kind, hit.amount, bt.fighters[3].hp, bt.fighters[0].hp), (ActionKind::Curse, 4, 196, 14));
    let hit = bt.act(4).unwrap();
    assert_eq!((hit.kind, hit.amount), (ActionKind::Curse, 0), "a Life curse does not drain");
}

#[test]
fn row9_vampirism_on_physical_hits_and_death_strikes_only() {
    let bat = UnitDef { vampirism: 50, ..warrior(54, 30, 0) };
    let ghoul = UnitDef { vampirism: 50, ..acts(55, 2, mage(55, 30, MagicSchool::Death, MagicDirection::ToEnemy)) };
    let saint = UnitDef { vampirism: 50, ..acts(56, 2, mage(56, 30, MagicSchool::Life, MagicDirection::ToEnemy)) };
    let mut bt = with(vec![bat, ghoul, saint], &[(54, f(2)), (55, b(2)), (56, b(3))], &[(18, f(2)), (16, f(3)), (18, f(4))]);
    for i in 0..3 {
        bt.fighters[i].hp = 10;
    }
    cripple(&mut bt, 0);
    // Overkill counts: 30 on a 5-HP unit still heals 15. NoHeal does not stop it.
    bt.fighters[3].hp = 5;
    bt.act(3).unwrap();
    assert_eq!(bt.fighters[0].hp, 25);
    bt.act(4).unwrap(); // curse the undead
    bt.act(4).unwrap(); // strike it: no drain from the undead
    assert_eq!(bt.fighters[1].hp, 10);
    bt.act(5).unwrap(); // Life: curse, then strike
    bt.act(5).unwrap();
    assert_eq!(bt.fighters[2].hp, 10, "Life strikes never drain");
    to_round(&mut bt, 2);
    turn_of(&mut bt, 1);
    bt.act(5).unwrap();
    bt.act(5).unwrap(); // a Death strike on a normal unit, power 28 on turn 2: +14
    assert_eq!(bt.fighters[1].hp, 24);
}

/// 48b3d4–48b42a: vampirism is signed. A negative value takes HP from the melee attacker, with
/// no sign test; only the max caps the result (48b460), and an attacker at 0 or less is not
/// removed by its own strike unless a Counterblow answer does it (48b566), since 48b580 tests
/// only the target.
#[test]
fn negative_vampirism_takes_hp_from_the_attacker() {
    let drinker = |id: u32| UnitDef { vampirism: -10, hits: 50, ..warrior(id, 50, 0) };
    // (a) −10% of a 50-damage blow is −5: the attacker loses 5 HP.
    let mut bt = with(vec![drinker(60)], &[(60, f(2))], &[(18, f(2))]);
    bt.fighters[0].hp = 30;
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.amount, bt.fighters[0].hp), (50, 25));
    // (b) An Undead target: nothing, the attacker keeps its HP.
    let undead = UnitDef { nature: Nature::Undead, hits: 200, ..warrior(61, 10, 0) };
    let mut bt = with(vec![drinker(60), undead], &[(60, f(2))], &[(61, f(2))]);
    bt.fighters[0].hp = 30;
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[0].hp, 30, "no drain from undead");
    // (c) Drained to −2 with no counter blow: its HP is kept at −2 and this strike does not
    // remove it (not listed any more, but the record stays at its value).
    let mut bt = with(vec![drinker(60)], &[(60, f(2))], &[(18, f(2))]);
    bt.fighters[0].hp = 3;
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.amount, hit.killed, bt.fighters[0].hp), (50, false, -2));
    assert!(!bt.fighters[0].alive(), "at 0 or less it cannot act or be hit");
    assert_eq!(bt.fighters[1].hp, 150, "the target lost the blow");
    // (d) The same drain, but the target strikes back: the counter finds the attacker at 0 or
    // less and removes it (48b566), with no damage left to take.
    let answer = bonus(62, Bonus::Counterblow, UnitDef { hits: 200, ..warrior(62, 10, 0) });
    let mut bt = with(vec![drinker(60), answer], &[(60, f(2))], &[(62, f(2))]);
    bt.fighters[0].hp = 3;
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.counter, bt.fighters[0].hp, bt.fighters[0].alive()), (Some(0), -2, false));
    // (e) The battle's fighter keeps the negative value; the panel shows it as it is.
    let bt = with(vec![drinker(60)], &[(60, f(2))], &[(18, f(2))]);
    assert_eq!(bt.fighters[0].stats[Stat::Vampirizm], -10);
    assert_eq!(bt.shown_stats(0)[Stat::Vampirizm], -10);
}

#[test]
fn row10_life_curse_uses_the_integer_two_thirds_divisor() {
    let life = mage(57, 36, MagicSchool::Life, MagicDirection::ToAll);
    let bt = with(vec![life], &[(57, b(1))], &[(10, f(0))]);
    // defence −(36 / floor(2·5/3) + 1) = −13, attack −36/10 = −3.
    assert_eq!(bt.curse_buff(0, 1), Buff { attack: -3, defence: -13, ..Buff::default() });
}

#[test]
fn blessings_and_curses_by_school() {
    let life_all = mage(40, 36, MagicSchool::Life, MagicDirection::ToAll);
    let death_all = mage(41, 36, MagicSchool::Death, MagicDirection::ToAll);
    let elem_all = mage(42, 36, MagicSchool::Elemental, MagicDirection::ToAll);
    let bt = with(vec![life_all, death_all, elem_all], &[(40, b(1)), (41, b(2)), (42, b(3)), (10, f(0))], &[(10, f(0)), (16, f(1))]);
    let (ally, foe, undead) = (3, 4, 5);
    assert_eq!(bt.bless_buff(0, ally), Buff { attack: 4, defence: 10, ..Buff::default() });
    assert!(bt.bless_buff(0, undead).is_empty(), "Life does not bless the undead");
    assert_eq!(bt.bless_buff(1, ally), Buff { attack: 7, defence: 3, ..Buff::default() });
    assert_eq!(bt.curse_buff(1, foe), Buff { attack: -8, defence: -3, ..Buff::default() });
    assert_eq!(bt.bless_buff(2, ally), Buff { actions: 1, initiative: 6, ..Buff::default() });
    assert_eq!(bt.curse_buff(2, foe), Buff { actions: -1, initiative: -6, ..Buff::default() });
    assert_eq!([actions_of_power(19), actions_of_power(20), actions_of_power(45), actions_of_power(100)], [0, 1, 2, 3]);
}

#[test]
fn magic_strike_by_school_and_nature() {
    let bt = battle(&[(15, b(1)), (14, b(2)), (12, b(3))], &[(18, f(0)), (16, f(1)), (17, f(2))]);
    let (life, death, elem) = (0, 1, 2);
    let (normal, undead, elemental) = (3, 4, 5);
    assert_eq!([bt.magic_strike(life, normal), bt.magic_strike(life, undead), bt.magic_strike(life, elemental)], [30, 60, 22]);
    assert_eq!([bt.magic_strike(death, normal), bt.magic_strike(death, undead), bt.magic_strike(death, elemental)], [30, 15, 22]);
    assert_eq!([bt.magic_strike(elem, normal), bt.magic_strike(elem, undead)], [30, 30]);
}

#[test]
fn protection_reduces_hostile_magic() {
    let warded = UnitDef { protect_life: 50, protect_elemental: 100, hits: 100, ..warrior(39, 20, 0) };
    let bt = with(vec![warded], &[(15, b(1)), (12, b(2))], &[(39, f(0))]);
    assert_eq!(bt.magic_strike(0, 2), 15);
    assert_eq!(bt.magic_strike(1, 2), 0);
    assert_eq!(bt.options(1, 2), vec![ActionKind::Curse], "the cell is offered whatever the power");
}

#[test]
fn heal_by_school_and_nature() {
    let death_healer = mage(43, 20, MagicSchool::Death, MagicDirection::ToAlly);
    let mut bt = with(vec![death_healer], &[(13, b(1)), (43, b(2)), (10, f(0)), (16, f(1))], &[(18, f(0))]);
    bt.fighters[2].hp = 10;
    bt.fighters[3].hp = 10;
    assert_eq!(bt.preview(0, 2, ActionKind::Heal), Preview::Heal(20));
    assert_eq!(bt.options(0, 3), vec![ActionKind::Bless], "Life cannot heal the undead: it blesses");
    assert_eq!(bt.options(1, 3), vec![ActionKind::Heal], "Death heals the undead");
    assert_eq!(bt.options(1, 2), vec![ActionKind::Bless], "…and only them");
}

// --- rows 11, 12, 13: reserve and collapse ---------------------------------------------------

#[test]
fn row11_front_or_back_row_units_may_enter_the_reserve_once_a_turn() {
    let runner = acts(58, 3, shooter(58, 20));
    let mut bt = with(vec![runner], &[(10, f(2)), (58, b(2)), (10, f(3))], &[(18, f(2))]);
    assert!(bt.moves(0).contains(&r(2)) && bt.moves(0).contains(&r(3)), "from the front row too");
    bt.skip();
    assert_eq!(bt.active(), Some(1));
    bt.move_active(r(2)).unwrap();
    assert!(bt.moves(1).is_empty(), "in the reserve it cannot leave again this turn");
    assert_eq!(bt.move_active(b(2)), Err(ActionError::InvalidTarget));
    to_round(&mut bt, 2);
    turn_of(&mut bt, 1);
    assert!(bt.moves(1).contains(&f(0)) && bt.moves(1).contains(&b(4)), "any cell of rows 1–2");
    bt.move_active(b(4)).unwrap();
    assert!(!bt.moves(1).iter().any(|s| s.row == Reserve), "and not back in the same turn");
}

#[test]
fn reserve_cannot_be_targeted_or_attack() {
    let c = content_with(vec![], Formation::VANILLA);
    let bt = battle_in(&c, &[(11, b(1)), (11, r(1)), (10, f(1))], &[(18, f(1)), (11, r(2))]);
    assert_eq!(bt.targets(0), vec![3], "enemy reserve archer is out of reach");
    assert!(bt.targets(1).is_empty(), "reserve shooter cannot shoot");
    assert!(bt.targets(4).is_empty());
    assert!(bt.moves(1).contains(&f(3)) && bt.moves(1).contains(&b(0)) && !bt.moves(1).contains(&r(0)));
}

#[test]
fn wide_player_side_steps_only_to_the_cells_the_screen_shows() {
    // Razdor's fix (a player's report, the AI playing the player's side): the player's grid
    // opens the wide row's blocked cells (0x4d2233), but the screen shows 12 places, so a
    // unit stepped into a hidden cell drawn over another card. The witch in front column 1 has
    // the hidden back cell 0 next to her; no move or AI step may take her there.
    let mut bt = battle(&[(10, f(1)), (10, f(2)), (10, f(3))], &[(18, f(2))]);
    assert!(bt.is_open(Team::Player, b(0)) && bt.is_open(Team::Player, r(0)), "the hidden cells are open");
    turn_of(&mut bt, 0);
    assert!(bt.moves(0).contains(&b(1)), "a shown cell next to her is a move");
    assert!(bt.moves(0).iter().all(|&s| bt.formation.contains(s)), "moves {:?}", bt.moves(0));
    assert_eq!(bt.move_active(b(0)), Err(ActionError::InvalidTarget));
    if let Some(Step::Move { to, .. }) = bt.hero_auto_step() {
        assert!(bt.formation.contains(to), "the AI's step went to {to:?}");
    }
}

#[test]
fn row12_a_voluntary_move_collapses_only_after_the_movers_last_action() {
    let walker = acts(59, 2, warrior(59, 30, 5));
    let mut bt = with(vec![walker], &[(59, f(2)), (11, b(2))], &[(18, f(5))]);
    bt.move_active(b(1)).unwrap();
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (b(1), b(2)), "front empty, no collapse yet");
    bt.pass();
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (f(1), f(2)));
}

#[test]
fn row18_the_players_back_row_fills_an_empty_front_when_the_battle_starts() {
    // The battle window's fix of the player's formation (4d2141): the back row moves up at
    // once, and stays there after the battle.
    let mut bt = battle(&[(11, b(2)), (11, b(3))], &[(18, f(2))]);
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (f(2), f(3)), "the back row steps forward at once");
    win(&mut bt);
    assert_eq!(bt.player_results().iter().map(|r| r.slot).collect::<Vec<_>>(), vec![f(2), f(3)]);
    // The reserve does not move, nor does the enemy: there is no collapse at the start.
    let c = content_with(vec![acts(132, 2, shooter(132, 20))], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(132, r(1))], &[(18, f(1)), (11, r(2))]);
    assert_eq!((bt.fighters[0].slot, bt.fighters[2].slot), (r(1), r(2)));
    // The lone reserve unit steps up only once it has used its last action (48b5ac).
    turn_of(&mut bt, 0);
    bt.pass();
    assert_eq!(bt.fighters[0].slot, r(1));
    bt.pass();
    assert_eq!(bt.fighters[0].slot, f(1));
}

#[test]
fn row13_back_row_steps_up_with_its_actions_the_reserve_without() {
    let archer = acts(60, 2, shooter(60, 20));
    let mut bt = with(vec![archer.clone()], &[(10, f(2))], &[(18, f(2)), (60, b(4))]);
    bt.fighters[1].hp = 1;
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[2].slot, f(4));
    assert_eq!((bt.active(), bt.actions_left()), (Some(2), 2), "it keeps its actions");
    let c = content_with(vec![archer], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(10, f(1))], &[(18, f(1)), (60, r(2))]);
    bt.fighters[1].hp = 1;
    bt.act(1).unwrap();
    // It never acts this turn: the next actor is the player's, in turn 2.
    assert_eq!((bt.fighters[2].slot, bt.fighters[2].taken), (f(2), 0), "the reserve steps up and loses its actions");
    assert_eq!((bt.round, bt.active()), (2, Some(0)));
}

// --- row 14: the wide row ------------------------------------------------------------------

#[test]
fn row14_wide_row_blocks_the_back_row_ends_and_moves_units_off_them() {
    let bt = battle(&[(11, b(0)), (11, b(5)), (10, f(2))], &[(18, f(2))]);
    assert!(bt.fighters.iter().all(|f| bt.formation.contains(f.slot)));
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (b(3), b(2)));
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2)), (11, b(2))], &[(18, f(2))], Team::Player);
    assert_eq!(bt.move_card(b(2), b(0)), Err(ActionError::InvalidTarget), "blocked cell");
    assert_eq!(bt.move_card(b(2), r(4)), Err(ActionError::InvalidTarget));
    bt.move_card(b(2), r(3)).unwrap();
    bt.begin();
    assert!(bt.targets(1).is_empty());
}

// --- rows 15, 16, 17: turn order -----------------------------------------------------------

#[test]
fn row15_16_threshold_scan_ties_to_the_player_who_always_gets_plus_one() {
    let fast = UnitDef { initiative: 12, ..warrior(21, 10, 0) };
    let same = UnitDef { initiative: 12, ..warrior(22, 10, 0) };
    let slow = UnitDef { initiative: 11, ..warrior(23, 10, 0) };
    let c = content_with(vec![fast, same, slow], Formation::WIDE);
    // The enemy attacks; the player's units still get +1: 12 and 13 against 12.
    let mut bt = prepared(&c, &[(23, f(0)), (21, f(1))], &[(22, f(1))], Team::Enemy);
    bt.begin();
    assert_eq!(bt.queue().collect::<Vec<_>>(), vec![1, 0, 2]);
    let mut seen = vec![];
    for _ in 0..3 {
        seen.push(bt.active().unwrap());
        bt.skip();
    }
    assert_eq!(seen, vec![1, 0, 2], "the tie at 12 goes to the player");
}

#[test]
fn row15_turns_start_where_the_first_unit_acted_and_changes_apply_at_once() {
    let quick = UnitDef { initiative: 40, ..warrior(24, 10, 0) };
    let mut bt = with(vec![quick], &[(10, f(0))], &[(24, f(5))]);
    assert_eq!((bt.threshold, bt.active()), (40, Some(1)), "turn 1 starts at 75: the first actor at 40");
    bt.skip();
    bt.skip();
    assert_eq!((bt.round, bt.threshold), (2, 40));
    // An initiative ≤ 0 never acts.
    let frozen = UnitDef { initiative: 0, ..warrior(25, 10, 0) };
    let mut bt = with(vec![frozen], &[(10, f(0))], &[(25, f(5))]);
    for _ in 0..5 {
        assert_eq!(bt.active(), Some(0));
        bt.skip();
    }
}

#[test]
fn row15_a_slowed_unit_acts_later_in_the_same_turn() {
    // Elemental curse −6 initiative: the 10-initiative enemy with two actions now acts at 4,
    // after the other enemy at 8.
    let pair = acts(26, 2, warrior(26, 10, 0));
    let late = UnitDef { initiative: 8, ..warrior(27, 10, 0) };
    let elem = UnitDef { magic_power: 25, ..mage(28, 25, MagicSchool::Elemental, MagicDirection::ToEnemy) };
    let mut bt = with(vec![pair, late, elem], &[(28, b(2))], &[(26, f(0)), (27, f(5))]);
    // P 25: actions −1, initiative −(1 + 25/7) = −4.
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 6);
    assert_eq!(bt.queue().collect::<Vec<_>>(), vec![2, 1]);
}

/// `with` under Razdor's strict initiative order (`strict_initiative`, off by default).
fn with_strict(extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    let c = content_with(extra, Formation::WIDE);
    battle_in(&Arc::new(c.with_experimental(crate::rules::content::ExperimentalRules { strict_initiative: true, ..Default::default() })), player, enemies)
}

/// The reported case (a Bless raises an initiative after the scan has passed its place): A (43)
/// stands in front of the blesser B (45); the enemy C (45) is behind them. B acts at 45 and blesses
/// A to 49 (the Elemental blessing's +6).
fn blessed_past_its_place(strict: bool) -> Battle {
    let a = UnitDef { initiative: 43, ..warrior(60, 10, 0) };
    let blesser = UnitDef { initiative: 45, ..mage(61, 40, MagicSchool::Elemental, MagicDirection::ToAlly) };
    // The player's side gets +1 on turn 1 (see row15_16), so the blesser and the enemy both act at 46.
    let enemy = UnitDef { initiative: 46, ..warrior(62, 10, 0) };
    let extra = vec![a, blesser, enemy];
    let player = [(60, f(0)), (61, b(2))];
    let enemies = [(62, f(5))];
    if strict { with_strict(extra, &player, &enemies) } else { with(extra, &player, &enemies) }
}

#[test]
fn strict_initiative_off_keeps_the_scan_a_blessed_unit_waits_for_its_place() {
    let mut bt = blessed_past_its_place(false);
    assert_eq!(bt.active(), Some(1), "the blesser acts at threshold 46; A is passed");
    let hit = bt.act(0).unwrap();
    assert!(hit.buff.initiative > 0);
    assert!(bt.fighters[0].stats[Stat::Initiative] > bt.fighters[2].stats[Stat::Initiative], "A is blessed above the enemy");
    assert_eq!(bt.active(), Some(2), "the original: the enemy at 46 acts before A, which passed its list place");
}

#[test]
fn strict_initiative_on_the_blessed_unit_acts_next() {
    let mut bt = blessed_past_its_place(true);
    assert_eq!(bt.active(), Some(1), "the highest initiative first: the blesser (46) ties the enemy and is in the player's list");
    bt.act(0).unwrap();
    assert!(bt.fighters[0].stats[Stat::Initiative] > bt.fighters[2].stats[Stat::Initiative]);
    assert_eq!(bt.active(), Some(0), "A now has the highest initiative and acts next");
    assert_eq!(bt.queue().next(), Some(0));
}

#[test]
fn strict_initiative_on_turn_start_goes_by_initiative_not_list_order() {
    // Both above the 75 threshold: the scan would take the list's first (80); the strict order
    // takes 90, then 80, then the enemy's 10.
    let slow = UnitDef { initiative: 80, ..warrior(63, 10, 0) };
    let fast = UnitDef { initiative: 90, ..warrior(64, 10, 0) };
    let weak = UnitDef { initiative: 10, ..warrior(65, 10, 0) };
    let mut bt = with_strict(vec![slow, fast, weak], &[(63, f(0)), (64, f(1))], &[(65, f(5))]);
    let mut seen = vec![];
    for _ in 0..3 {
        seen.push(bt.active().unwrap());
        bt.skip();
    }
    assert_eq!(seen, vec![1, 0, 2]);
    assert_eq!((bt.round, bt.active()), (2, Some(1)), "the turn ends after the three; turn 2 starts with the highest again");
}

#[test]
fn strict_initiative_queue_matches_the_pick_order() {
    let slow = UnitDef { initiative: 80, ..warrior(63, 10, 0) };
    let fast = UnitDef { initiative: 90, ..warrior(64, 10, 0) };
    let weak = UnitDef { initiative: 10, ..warrior(65, 10, 0) };
    let mut bt = with_strict(vec![slow, fast, weak], &[(63, f(0)), (64, f(1))], &[(65, f(5))]);
    let queue = bt.queue().collect::<Vec<_>>();
    assert_eq!(queue, vec![1, 0, 2]);
    let mut seen = vec![];
    for _ in 0..queue.len() {
        seen.push(bt.active().unwrap());
        bt.skip();
    }
    assert_eq!(seen, queue, "the queue predicts the strict order");
    // Off, the same battle keeps the scan: the list's first unit at 80 acts first.
    let slow = UnitDef { initiative: 80, ..warrior(63, 10, 0) };
    let fast = UnitDef { initiative: 90, ..warrior(64, 10, 0) };
    let weak = UnitDef { initiative: 10, ..warrior(65, 10, 0) };
    let bt = with(vec![slow, fast, weak], &[(63, f(0)), (64, f(1))], &[(65, f(5))]);
    assert_eq!(bt.active(), Some(0), "the original's scan takes the list order above the threshold");
}

/// A mid-turn raise to 58 on the Puskar (list place 1, initiative 13) once the scan is at the
/// enemy's Arbalesters (15) on turn 2: returns the fighters that act for the rest of turn 2.
fn puskar_raised_past_its_place(strict: bool) -> Vec<usize> {
    let princess = UnitDef { initiative: 43, ..warrior(30, 10, 0) };
    let puskar = UnitDef { initiative: 13, ..warrior(31, 10, 0) };
    let arbalester = bonus(32, Bonus::Artillery, UnitDef { initiative: 15, ..shooter(32, 10) });
    let extra = vec![princess, puskar, arbalester];
    let player = [(30, f(0)), (31, b(2))];
    let enemies = [(32, f(3)), (32, f(4)), (32, f(5))];
    let mut bt = if strict { with_strict(extra, &player, &enemies) } else { with(extra, &player, &enemies) };
    to_round(&mut bt, 2);
    turn_of(&mut bt, 2);
    assert_eq!(bt.round, 2, "the first Arbalester acts at 15 on turn 2");
    let cur = bt.fighters[1].stats[Stat::Initiative];
    bt.fighters[1].mods.initiative += 58 - cur;
    bt.refresh(1);
    let mut order = vec![];
    while bt.round == 2 {
        let Some(a) = bt.active() else { break };
        order.push(a);
        bt.skip();
    }
    order
}

#[test]
fn turn_order_a_mid_turn_raise_past_the_place_waits_for_the_next_threshold_as_original() {
    // 0x489ca0 (battle.md §8): the Puskar passed at threshold 15 waits for threshold 14, so the
    // three Arbalesters at 15 act first, then the Puskar at 58.
    assert_eq!(puskar_raised_past_its_place(false), vec![2, 3, 4, 1]);
    // Razdor's strict_initiative: the highest current initiative next, so the Puskar follows the
    // Arbalester already acting.
    assert_eq!(puskar_raised_past_its_place(true), vec![2, 1, 3, 4]);
}

#[test]
fn turn_order_a_pre_battle_initiative_of_58_acts_first_under_both_orders() {
    let princess = UnitDef { initiative: 58, ..warrior(30, 10, 0) };
    let puskar = UnitDef { initiative: 13, ..warrior(31, 10, 0) };
    let arbalester = bonus(32, Bonus::Artillery, UnitDef { initiative: 15, ..shooter(32, 10) });
    let player = [(30, f(0)), (31, b(2))];
    let enemies = [(32, f(3)), (32, f(4)), (32, f(5))];
    let bt = with(vec![princess.clone(), puskar.clone(), arbalester.clone()], &player, &enemies);
    assert_eq!(bt.active(), Some(0), "the Princess at 58 is above the Arbalesters' 45 on turn 1");
    let bt = with_strict(vec![princess, puskar, arbalester], &player, &enemies);
    assert_eq!(bt.active(), Some(0));
}

#[test]
fn row17_artillery_gets_30_initiative_on_turn_1_only() {
    let gun = bonus(24, Bonus::Artillery, UnitDef { initiative: 1, ..shooter(24, 10) });
    let mut bt = with(vec![gun.clone()], &[(10, f(0))], &[(24, b(2))]);
    assert_eq!((bt.active(), bt.fighters[1].stats[Stat::Initiative]), (Some(1), 31));
    to_round(&mut bt, 2);
    assert_eq!((bt.active(), bt.fighters[1].stats[Stat::Initiative]), (Some(0), 1), "not always first");
    let bt = in_building(vec![gun], &[(10, f(0))], &[(24, b(2))], 10);
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 61, "+60 with building defence ≥ 10");
}

#[test]
fn manevres_and_fast_start() {
    let two = UnitDef { manevres: 2, ..shooter(25, 10) };
    let horse = bonus(26, Bonus::HorseAtack, UnitDef { initiative: 30, ..warrior(26, 10, 0) });
    let mut bt = with(vec![two, horse], &[(26, f(0)), (25, b(1))], &[(18, f(0))]);
    assert_eq!((bt.active(), bt.actions_left()), (Some(0), 2), "HorseAtack: +1 on turn 1");
    bt.skip();
    assert_eq!((bt.active(), bt.actions_left()), (Some(1), 2));
    bt.move_active(b(2)).unwrap();
    assert_eq!((bt.active(), bt.actions_left()), (Some(1), 1), "a step costs one action");
    bt.pass();
    assert_ne!(bt.active(), Some(1), "so does a pass");
    to_round(&mut bt, 2);
    assert_eq!((bt.active(), bt.actions_left()), (Some(0), 1), "no bonus on turn 2");
}

#[test]
fn faster_attack_gives_an_extra_action_on_the_first_two_turns() {
    let fast = bonus(86, Bonus::FasterAttack, UnitDef { initiative: 30, ..warrior(86, 10, 0) });
    let mut bt = with(vec![fast], &[(86, f(0))], &[(18, f(5))]);
    let mut seen = Vec::new();
    for round in 1..=3 {
        to_round(&mut bt, round);
        turn_of(&mut bt, 0);
        seen.push(bt.actions_left());
        bt.skip();
    }
    assert_eq!(seen, vec![2, 2, 1]);
}

// --- rows 18–21: the damage formula ---------------------------------------------------------

#[test]
fn damage_is_attack_minus_defence_at_least_one() {
    let bt = battle(&[(10, f(2)), (18, f(3))], &[(10, f(2))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 25);
    assert_eq!(bt.physical_damage(1, 2, ActionKind::Melee), 5);
    let armour = UnitDef { hits: 100, ..warrior(27, 1, 50) };
    let bt = with(vec![armour], &[(10, f(2))], &[(27, f(2))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 1);
}

#[test]
fn back_row_gets_row2_def_against_shots_only() {
    let mixed = UnitDef { hits: 100, ..warrior(28, 10, 4) };
    let bt = with(vec![mixed], &[(11, b(1)), (10, f(1))], &[(28, f(1)), (28, b(3))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Shot), 16);
    assert_eq!(bt.physical_damage(0, 3, ActionKind::Shot), 11, "+5 in the back row");
    assert_eq!(bt.physical_damage(1, 3, ActionKind::Melee), 26, "melee unaffected");
}

/// 30 melee and 30 ranged attack with bonus `b`.
fn both(id: u32, b: Option<Bonus>) -> UnitDef {
    UnitDef { attack_shot: 30, bonus: b, ..warrior(id, 30, 0) }
}

#[test]
fn row17_18_19_piercing_differs_between_melee_and_shots() {
    let set = [
        (Bonus::ArmorIgnore, true, true),
        (Bonus::PoisonArmorIgnore, true, true),
        (Bonus::VampirsGist, true, false),
        (Bonus::OldVampirsGist, true, false),
        (Bonus::Artillery, false, true),
    ];
    for (k, (bn, melee, shot)) in set.into_iter().enumerate() {
        let id = 100 + k as u32;
        let mut bt = with(vec![both(id, Some(bn.clone())), armour()], &[(id, f(2))], &[(84, f(2)), (84, b(2))]);
        bt.set_building_defence(Team::Enemy, 3);
        let (m, s, back) = (bt.physical_damage(0, 1, ActionKind::Melee), bt.physical_damage(0, 1, ActionKind::Shot), bt.physical_damage(0, 2, ActionKind::Shot));
        assert_eq!(m, if melee { 27 } else { 7 }, "{bn:?} melee");
        assert_eq!(s, if shot { 27 } else { 7 }, "{bn:?} shot");
        // A piercing shot still faces Row2Def and the building.
        assert_eq!(back, if shot { 22 } else { 2 }, "{bn:?} shot at the back row");
    }
}

#[test]
fn row20_spear_defense_and_long_strike_apply_before_the_building() {
    let spear = bonus(29, Bonus::SpearDefense, UnitDef { hits: 300, initiative: 1, ..warrior(29, 5, 8) });
    let mut bt = in_building(vec![spear], &[(10, f(2)), (11, b(2))], &[(29, f(2))], 2);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 4, "30 − (8·3 + 2)");
    assert_eq!(bt.physical_damage(1, 2, ActionKind::Shot), 10, "shots: 20 − (8 + 2)");
    to_round(&mut bt, 2);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 20);
    let tough = UnitDef { hits: 500, ..warrior(19, 1, 20) };
    let bt = in_building(vec![tough], &[(10, f(0))], &[(19, f(4))], 10);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::LongStrike), 10, "30 − (20/2 + 10)");
}

#[test]
fn long_strike_halves_defence_and_flank_strike_doubles_attack() {
    let tough = UnitDef { hits: 500, ..warrior(19, 1, 20) };
    let flanker = bonus(20, Bonus::FlankStrike, warrior(20, 30, 5));
    let bt = with(vec![tough.clone(), flanker.clone()], &[(10, f(2))], &[(19, f(2))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 10);
    let bt = with(vec![tough.clone(), flanker.clone()], &[(10, f(0))], &[(19, f(4))]);
    assert_eq!(bt.options(0, 1), vec![ActionKind::LongStrike]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::LongStrike), 20);
    let bt = with(vec![tough, flanker], &[(20, f(0))], &[(19, f(4))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::LongStrike), 50);
}

#[test]
fn row21_knight_army_takes_80_percent_physical_damage_even_with_the_hero_down() {
    let mut bt = battle(&[(1, f(0)), (18, f(2))], &[(10, f(2)), (15, b(2))]);
    assert_eq!(bt.physical_damage(2, 1, ActionKind::Melee), 24);
    assert_eq!(bt.magic_strike(3, 1), 30, "magic is not reduced");
    bt.fighters[0].hp = 0;
    assert_eq!(bt.physical_damage(2, 1, ActionKind::Melee), 24);
    let bt = battle(&[(10, f(0)), (18, f(2))], &[(10, f(2))]);
    assert_eq!(bt.physical_damage(2, 1, ActionKind::Melee), 30);
}

#[test]
fn armor_ignore_skips_defence_but_not_the_building() {
    let pierce = bonus(30, Bonus::ArmorIgnore, warrior(30, 30, 0));
    let armour = UnitDef { hits: 100, ..warrior(27, 1, 20) };
    let mut bt = with(vec![pierce, armour], &[(30, f(2))], &[(27, f(2))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 30);
    bt.set_building_defence(Team::Enemy, 6);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 24);
}

#[test]
fn evasive_dead_vs_shots_god_anger_and_evasion() {
    let evasive = bonus(33, Bonus::Evasive, UnitDef { hits: 100, ..warrior(33, 1, 0) });
    let corpse = bonus(34, Bonus::Dead, UnitDef { hits: 100, ..warrior(34, 1, 0) });
    let angry = bonus(35, Bonus::GodAnger, shooter(35, 20));
    let dodger = UnitDef { evasion: Some(50), hits: 100, ..warrior(36, 1, 0) };
    let bt = with(vec![evasive, corpse, angry, dodger], &[(11, b(1)), (35, b(2))], &[(33, f(0)), (34, f(1)), (36, f(2))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Shot), 13, "20 × 2/3");
    assert_eq!(bt.physical_damage(0, 3, ActionKind::Shot), 6, "20 × 3/10");
    assert_eq!(bt.physical_damage(1, 3, ActionKind::Shot), 16, "6 + 10 GodAnger");
    assert_eq!(bt.physical_damage(0, 4, ActionKind::Shot), 10, "Evasion 50%");
}

// --- rows 22, 23, 24 ----------------------------------------------------------------------------

#[test]
fn row22_any_counterblow_unit_answers_melee_even_without_attack() {
    let chief = bonus(37, Bonus::Counterblow, UnitDef { hits: 100, ..warrior(37, 25, 0) });
    let archer = bonus(38, Bonus::Counterblow, UnitDef { hits: 300, ..shooter(38, 20) });
    let mut bt = with(vec![chief, archer], &[(10, f(2)), (10, f(4)), (11, b(3))], &[(37, f(2)), (38, f(4))]);
    let hit = bt.act(3).unwrap();
    assert_eq!((hit.amount, hit.counter), (30, Some(20)), "25 − 5 back");
    let hit = bt.act(4).unwrap();
    assert_eq!(hit.counter, Some(1), "a unit without melee attack answers for 1");
    let hit = bt.act(4).unwrap();
    assert_eq!(hit.counter, None, "not after a shot");
}

#[test]
fn row23_a_ghosts_killer_dies_only_below_30_death_protection_per_ghost_action() {
    let ghost = bonus(32, Bonus::Ghost, UnitDef { hits: 1, initiative: 1, ..warrior(32, 1, 0) });
    let blessed = UnitDef { protect_death: 30, ..warrior(31, 30, 5) };
    let mut bt = with(vec![ghost.clone(), blessed.clone()], &[(10, f(2)), (31, f(3))], &[(32, f(2)), (32, f(3))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 1, "a ghost takes 1");
    let hit = bt.act(2).unwrap();
    assert!(hit.killed && hit.actor_died);
    let hit = bt.act(3).unwrap();
    assert!(hit.killed && !hit.actor_died, "Death protection 30 ≥ 30 × 1");
    let old = bonus(33, Bonus::Ghost, UnitDef { hits: 1, manevres: 2, initiative: 1, ..warrior(33, 1, 0) });
    let mut bt = with(vec![old, blessed], &[(31, f(3))], &[(33, f(3))]);
    assert!(bt.act(1).unwrap().actor_died, "30 < 60");
}

#[test]
fn unvulnerable_and_death_curse() {
    let stone = bonus(31, Bonus::Unvulnerabe, UnitDef { hits: 3, ..warrior(31, 1, 0) });
    let cursed = bonus(38, Bonus::DeathCurse, UnitDef { hits: 1, ..warrior(38, 1, 0) });
    let mut bt = with(vec![stone, cursed], &[(10, f(2)), (15, b(2))], &[(31, f(2)), (38, f(3))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 1);
    let hit = bt.act(3).unwrap();
    assert!(hit.killed && hit.actor_died);
}

#[test]
fn row24_garrison_doubles_ab_db_ds_and_the_community_fix_adds_as_at_exactly_10() {
    let keep = bonus(90, Bonus::Garrison, UnitDef { attack_shot: 10, hits: 300, ..warrior(90, 20, 5) });
    let bt = in_building(vec![keep.clone(), hammer()], &[(69, f(2))], &[(90, f(2))], 10);
    let s = &bt.fighters[1].base;
    assert_eq!((s[Stat::AttackBlow], s[Stat::AttackShot], s[Stat::DefenceBlow], s[Stat::DefenceShot]), (40, 10, 10, 10));
    assert_eq!((bt.fighters[1].stats[Stat::AttackBlow], bt.fighters[1].stats[Stat::AttackShot]), (50, 20), "+AS each turn");
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 53, "(100 − 20) × 2/3");
    let bt = in_building(vec![keep.clone(), hammer()], &[(69, f(2))], &[(90, f(2))], 12);
    assert_eq!(bt.fighters[1].stats[Stat::AttackBlow], 40, "only at exactly 10");
    let bt = in_building(vec![keep, hammer()], &[(69, f(2))], &[(90, f(2))], 6);
    assert_eq!((bt.fighters[1].stats[Stat::AttackBlow], bt.physical_damage(0, 1, ActionKind::Melee)), (20, 89));
}

// --- rows 25, 26: regeneration and poison -------------------------------------------------------

#[test]
fn row25_regeneration_rounds_half_even_with_no_minimum() {
    let slow = UnitDef { regen: 1, ..warrior(61, 1, 0) };
    let mid = UnitDef { regen: 5, ..warrior(62, 1, 0) };
    let mut bt = with(vec![slow, mid], &[(61, f(0)), (62, f(1))], &[(18, f(5))]);
    bt.fighters[0].hp = 40;
    bt.fighters[1].hp = 40;
    to_round(&mut bt, 2);
    assert_eq!((bt.fighters[0].hp, bt.fighters[1].hp), (40, 42), "0.5 → 0, 2.5 → 2");
}

#[test]
fn row26_poisons_set_regeneration_and_replace_the_units_own() {
    let viper = bonus(71, Bonus::Poison, warrior(71, 30, 0));
    let cobra = bonus(72, Bonus::PoisonS, warrior(72, 30, 0));
    let witch = bonus(73, Bonus::Poison, mage(73, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let weak = bonus(74, Bonus::Poison, mage(74, 15, MagicSchool::Life, MagicDirection::ToEnemy));
    let troll = UnitDef { regen: 10, hits: 200, ..warrior(88, 1, 0) };
    let mut bt = with(
        vec![viper, cobra, witch, weak, troll],
        &[(71, f(1)), (72, f(2)), (73, b(1)), (74, b(2))],
        &[(88, f(1)), (18, f(2)), (18, f(3)), (18, f(4))],
    );
    bt.act(4).unwrap();
    bt.act(5).unwrap();
    bt.act(6).unwrap(); // a curse of power 30 > 15 poisons
    bt.act(7).unwrap(); // power 15 does not
    assert_eq!([4, 5, 6, 7].map(|i| bt.fighters[i].regen), [-20, -25, -20, 0]);
    to_round(&mut bt, 2);
    assert_eq!([4, 5, 6].map(|i| bt.fighters[i].hp), [200 - 30 - 40, 200 - 30 - 50, 200 - 40], "20% and 25% a turn");
}

#[test]
fn deviation_poison_does_not_take_hold_on_the_undead() {
    // The owner's decision (2026-10-18): the original poisons the Undead too (48b299–48b2bd).
    let viper = bonus(71, Bonus::Poison, warrior(71, 30, 0));
    let cobra = bonus(72, Bonus::PoisonS, warrior(72, 30, 0));
    let witch = bonus(73, Bonus::Poison, mage(73, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let sting = bonus(85, Bonus::PoisonArmorIgnore, warrior(85, 30, 0));
    let ghoul = UnitDef { nature: Nature::Undead, hits: 200, ..warrior(191, 1, 0) };
    let mut bt = with_razdor(
        vec![viper, cobra, witch, sting, ghoul],
        &[(71, f(1)), (72, f(2)), (73, b(1)), (85, f(3))],
        &[(191, f(1)), (191, f(2)), (191, f(3))],
    );
    for (actor, target) in [(0, 4), (1, 5), (2, 6), (3, 6)] {
        turn_of(&mut bt, actor);
        bt.act(target).unwrap();
    }
    assert!([4, 5, 6].iter().all(|&i| bt.fighters[i].hp < 200), "all were hit");
    assert_eq!([4, 5, 6].map(|i| bt.fighters[i].regen), [0, 0, 0], "no poison on the Undead");
    let hp = [4, 5, 6].map(|i| bt.fighters[i].hp);
    let next = bt.round + 1;
    to_round(&mut bt, next);
    assert_eq!([4, 5, 6].map(|i| bt.fighters[i].hp), hp, "and no loss at the turn start");
    // CtrPoison spares an Undead striker too.
    let toad = bonus(65, Bonus::CtrPoison, UnitDef { hits: 300, ..warrior(65, 1, 0) });
    let wight = UnitDef { nature: Nature::Undead, ..warrior(192, 30, 0) };
    let mut bt = with_razdor(vec![toad, wight], &[(192, f(2))], &[(65, f(2))]);
    turn_of(&mut bt, 0);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[0].regen, 0);
}

#[test]
fn row26_poison_armor_ignore_pierces_and_keeps_the_worst_poison() {
    let sting = bonus(85, Bonus::PoisonArmorIgnore, warrior(85, 30, 0));
    let viper = bonus(71, Bonus::Poison, warrior(71, 30, 0));
    let mut bt = in_building(vec![sting, viper, armour()], &[(85, f(2)), (71, f(3))], &[(84, f(2)), (84, f(3))], 6);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 24, "the building still counts");
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[2].regen, -10);
    bt.act(3).unwrap();
    to_round(&mut bt, 2);
    bt.act(3).unwrap();
    assert_eq!(bt.fighters[3].regen, -20, "min(−20, −10)");
}

#[test]
fn row34_ctr_poison_lowers_the_melee_strikers_regeneration_by_20_a_hit() {
    let toad = bonus(65, Bonus::CtrPoison, UnitDef { hits: 300, ..warrior(65, 1, 0) });
    let brute = acts(66, 2, warrior(66, 30, 0));
    let mut bt = with(vec![toad, brute], &[(66, f(2)), (11, b(2))], &[(65, f(2))]);
    bt.act(2).unwrap();
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[0].regen, -40, "stacks");
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[1].regen, 0, "a shot does not touch it");
}

// --- rows 27, 28: the end ----------------------------------------------------------------------

#[test]
fn row27_the_first_action_of_turn_25_ends_it_as_a_victory() {
    let mut bt = battle(&[(10, f(0))], &[(18, f(5))]);
    to_round(&mut bt, 25);
    assert_eq!(bt.outcome(), Outcome::Ongoing);
    bt.pass();
    assert_eq!((bt.outcome(), bt.round, bt.end_reason()), (Outcome::Victory, 25, Some(EndReason::TurnLimit)));
    assert!(!bt.player_xp().is_empty(), "a victory pays XP");
}

#[test]
fn row28_a_side_of_only_surrendering_units_gives_up_and_only_they_pray() {
    let priest = UnitDef { surrender: 20, ..unit(91, "priest") };
    let nun = UnitDef { surrender: 15, ..unit(92, "nun") };
    let mut bt = with(vec![priest, nun], &[(10, f(2))], &[(18, f(2)), (91, f(3)), (92, b(2))]);
    bt.fighters[2].hp = 1;
    assert!(bt.act(2).unwrap().killed);
    assert_eq!(bt.outcome(), Outcome::Ongoing, "the bag still fights");
    turn_of(&mut bt, 0);
    bt.fighters[1].hp = 1;
    bt.act(1).unwrap();
    assert_eq!((bt.outcome(), bt.end_reason()), (Outcome::Victory, Some(EndReason::Surrender(Team::Enemy))));
    assert_eq!(bt.surrender_mana(Team::Player), 15, "the priest killed before gives nothing");
    assert!(bt.fighters[3].surrendered && !bt.fighters[3].alive());
    // The surrendered side has no strength and gets no XP (48bb10 takes its units off).
    assert_eq!(bt.strength_now(Team::Enemy), 0);
    assert!(bt.xp_awards(Team::Enemy).is_empty() && bt.ai_xp(Team::Enemy).is_empty());
    assert!(!bt.xp_awards(Team::Player).is_empty());
}

#[test]
fn row28_a_lone_surrendering_garrison_gives_up_after_the_first_action() {
    let priest = UnitDef { surrender: 20, ..unit(91, "priest") };
    let mut bt = with(vec![priest.clone()], &[(10, f(2))], &[(91, f(2))]);
    assert_eq!(bt.outcome(), Outcome::Ongoing);
    bt.pass();
    assert_eq!((bt.outcome(), bt.surrender_mana(Team::Player)), (Outcome::Victory, 20));
    // The player's side surrenders too.
    let mut bt = with(vec![priest], &[(91, b(2))], &[(18, f(2))]);
    bt.pass();
    assert_eq!((bt.outcome(), bt.end_reason()), (Outcome::Defeat, Some(EndReason::Surrender(Team::Player))));
}

// --- row 29: one bonus per unit --------------------------------------------------------------

#[test]
fn row29_an_items_bonus_overwrites_the_units() {
    let chief = bonus(37, Bonus::Counterblow, warrior(37, 25, 0));
    let ring = crate::rules::content::ArtefactDef { bonus: Some(Bonus::ArmorIgnore), ..item(900, ArtefactType::Ring) };
    let mut c = content(vec![chief, armour()], vec![ring]);
    c.formation = Formation::WIDE;
    let c = Arc::new(c);
    let mut u = Unit::new(&c, UnitId(37), f(2));
    u.items[0] = Some(ItemId(900));
    let squad = [u];
    let p: Vec<_> = squad.iter().enumerate().collect();
    let mut bt = Battle::new(c.clone(), &p, &[Unit::new(&c, UnitId(84), f(2))], Team::Player);
    bt.begin();
    assert_eq!(bt.fighters[0].base.bonuses, vec![Bonus::ArmorIgnore]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 25);
}

// --- rows 31–50: Community bonuses ------------------------------------------------------------

#[test]
fn experimental_combined_bonuses_apply_to_both_sides_and_fate_consumes_only_itself() {
    let native=bonus(37,Bonus::Counterblow,warrior(37,25,0));
    let enemy=bonus(95,Bonus::FateGift,warrior(95,10,0));
    let ring=crate::rules::content::ArtefactDef { bonus:Some(Bonus::ArmorIgnore), ..item(900,ArtefactType::Ring) };
    let c=Arc::new(content(vec![native,enemy],vec![ring]).with_experimental(crate::rules::content::ExperimentalRules {
        simultaneous_bonuses:true, ..Default::default()
    }));
    let mut attacker=Unit::new(&c,UnitId(37),f(2));
    attacker.items[0]=Some(ItemId(900));
    let mut enemy=Unit::new(&c,UnitId(95),f(2));
    enemy.items[0]=Some(ItemId(900));
    let mut bt=Battle::new(c,&[(0,&attacker)],&[enemy],Team::Player);
    assert!(bt.fighters[0].base.has(&Bonus::Counterblow));
    assert!(bt.fighters[0].base.has(&Bonus::ArmorIgnore));
    assert!(bt.fighters[1].base.has(&Bonus::FateGift));
    assert!(bt.fighters[1].base.has(&Bonus::ArmorIgnore));
    bt.fighters[1].hp=0;
    bt.on_hit(0,1,100,false);
    assert!(bt.fighters[1].alive());
    assert!(!bt.fighters[1].base.has(&Bonus::FateGift));
    assert!(bt.fighters[1].base.has(&Bonus::ArmorIgnore));
    bt.fighters[0].base.bonuses.push(Bonus::Neutralize);
    bt.on_hit(0,1,10,false);
    assert!(bt.fighters[1].base.bonuses.is_empty());
}

#[test]
fn experimental_one_hit_applies_piercing_stun_and_bleeding_together() {
    let attacker=bonus(37,Bonus::ArmorIgnore,warrior(37,25,0));
    let defender=UnitDef { hits:300, defence_blow:100, ..warrior(95,10,0) };
    let stun=crate::rules::content::ArtefactDef { bonus:Some(Bonus::Stun), ..item(900,ArtefactType::Ring) };
    let bleed=crate::rules::content::ArtefactDef { bonus:Some(Bonus::Bleed), ..item(901,ArtefactType::Amulet) };
    let c=Arc::new(content(vec![attacker,defender],vec![stun,bleed]).with_experimental(crate::rules::content::ExperimentalRules {
        simultaneous_bonuses:true, ..Default::default()
    }));
    let mut u=Unit::new(&c,UnitId(37),f(2));
    u.items[0]=Some(ItemId(900));
    u.items[1]=Some(ItemId(901));
    let enemy=Unit::new(&c,UnitId(95),f(2));
    let mut bt=Battle::new(c,&[(0,&u)],&[enemy],Team::Player);
    bt.begin();
    let initiative=bt.initiative(1);
    let hit=bt.act(1).unwrap();
    assert_eq!(hit.amount,25,"the attack pierces the target's 100 defence");
    assert!(bt.initiative(1)<initiative,"stun also applies");
    assert!(bt.fighters[1].bleed>0,"bleeding also applies");
}

#[test]
fn row31_hunger_heals_on_a_melee_kill_and_at_turn_start_after_a_death() {
    let hungry = bonus(60, Bonus::Hunger, warrior(60, 30, 0));
    let mut bt = with(vec![hungry.clone()], &[(60, f(2))], &[(10, f(2)), (10, f(3))]);
    bt.fighters[0].hp = 10;
    bt.fighters[1].hp = 1;
    assert!(bt.act(1).unwrap().killed);
    assert_eq!(bt.fighters[0].hp, 50);
    let gunner = bonus(63, Bonus::Hunger, shooter(63, 30));
    let mut bt = with(vec![gunner], &[(63, b(2)), (10, f(0))], &[(10, f(2)), (10, f(3))]);
    bt.fighters[0].hp = 10;
    bt.fighters[2].hp = 1;
    assert!(bt.act(2).unwrap().killed);
    assert_eq!(bt.fighters[0].hp, 10, "no heal for a shot kill");
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[0].hp, 50, "the unit count changed: healed at the turn start");
    bt.fighters[0].hp = 10;
    to_round(&mut bt, 3);
    assert_eq!(bt.fighters[0].hp, 10, "nothing changed since");
}

#[test]
fn row32_berserk_sets_an_attack_modifier_from_the_hp_lost() {
    let berserk = bonus(61, Bonus::Berserk, warrior(61, 30, 0));
    let mut bt = with(vec![berserk], &[(10, f(2))], &[(61, f(2))]);
    assert_eq!(bt.fighters[1].stats[Stat::AttackBlow], 30);
    bt.fighters[1].mods.attack = 7; // as if blessed
    bt.act(1).unwrap(); // 30 → 20 HP left
    assert_eq!(bt.fighters[1].mods.attack, 13, "30·75·30/50/100, overwriting the blessing");
    bt.fighters[1].hp = 25;
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[1].stats[Stat::AttackBlow], 30 + 11, "recomputed at the turn start");
}

#[test]
fn row33_exhaustion_takes_10_points_of_every_protection_per_spell() {
    let tired = bonus(62, Bonus::Exhaustion, mage(62, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let warded = UnitDef { protect_life: 50, protect_death: 5, hits: 300, ..warrior(39, 1, 0) };
    let mut bt = with(vec![tired, warded], &[(62, b(1)), (10, f(5))], &[(39, f(0))]);
    assert_eq!(bt.magic_strike(0, 2), 15);
    bt.act(2).unwrap();
    let s = &bt.fighters[2].stats;
    assert_eq!((s[Stat::ProtectLife], s[Stat::ProtectDeath], s[Stat::ProtectElemental]), (40, 0, 0));
    assert_eq!(bt.magic_strike(0, 2), 18, "30 × 60%");
}

#[test]
fn drying_takes_eight_percent_of_max_hp_through_any_protection() {
    let dry = bonus(63, Bonus::Drying, mage(63, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let warded = UnitDef { protect_life: 100, hits: 300, ..warrior(39, 1, 0) };
    let mut bt = with(vec![dry, warded], &[(63, b(1)), (10, f(5))], &[(39, f(0))]);
    assert_eq!(bt.magic_strike(0, 2), 24, "0 + 8% of 300");
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.kind, hit.amount, bt.fighters[2].hp), (ActionKind::Curse, 24, 276), "a curse dries too");
}

#[test]
fn suicide_unit_dies_after_its_attack() {
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 30, 0));
    let mut bt = with(vec![bomber], &[(66, f(2)), (10, f(3))], &[(18, f(2))]);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, hit.actor_died, bt.fighters[0].hp), (30, true, 0));
}

#[test]
fn row35_splash_80_40_on_melee_shots_and_heals_in_battles_on_screen_only() {
    // 50 × 40% is 19: the patch's constant loses 1 on a multiple of 5.
    let sweep = bonus(67, Bonus::Splash, warrior(67, 50, 0));
    let mut bt = with(vec![sweep.clone()], &[(67, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3)), (18, f(5)), (18, b(2))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 40);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, hit.splash.clone()), (40, vec![(1, 19), (3, 19)]));
    assert_eq!([bt.fighters[4].hp, bt.fighters[5].hp], [200, 200]);
    // A melee neighbour must be within one column of the attacker too.
    let mut bt = with(vec![sweep.clone()], &[(67, f(1))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
    assert_eq!(bt.act(2).unwrap().splash, vec![(1, 19)]);
    // Shots: both neighbours.
    let gun = bonus(68, Bonus::Splash, shooter(68, 50));
    let mut bt = with(vec![gun], &[(68, b(2)), (10, f(0))], &[(18, f(3)), (18, f(4)), (18, f(5))]);
    assert_eq!(bt.act(3).unwrap().splash, vec![(2, 19), (4, 19)]);
    // Heals: 80% and 40% (20 × 40% is 7).
    let medic = bonus(64, Bonus::Splash, mage(64, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let mut bt = with(vec![medic], &[(64, b(2)), (10, f(1)), (10, f(2)), (10, f(3))], &[(18, f(5))]);
    for i in 1..4 {
        bt.fighters[i].hp = 10;
    }
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.kind, hit.amount, hit.splash), (ActionKind::Heal, 16, vec![(1, 7), (3, 7)]));
    // Off screen (AI against AI): the 80% malus but no follow-ups.
    let mut bt = with(vec![sweep], &[(67, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
    bt.set_simulation();
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, hit.splash), (40, vec![]));
}

#[test]
fn row36_fortify_adds_a_quarter_of_defence_per_turn_after_the_first() {
    let wall = bonus(68, Bonus::Fortify, UnitDef { hits: 3000, ..warrior(68, 1, 20) });
    let mut bt = with(vec![wall, hammer()], &[(69, f(2)), (11, b(2))], &[(68, f(2))]);
    let mut seen = Vec::new();
    for round in 1..=7 {
        to_round(&mut bt, round);
        seen.push(bt.physical_damage(0, 2, ActionKind::Melee));
    }
    assert_eq!(seen, vec![80, 75, 70, 65, 60, 55, 55]);
    assert_eq!(bt.physical_damage(1, 2, ActionKind::Shot), 1, "both defences: 20 − 45");
}

#[test]
fn row37_dominate_does_nothing() {
    let lord = bonus(70, Bonus::Dominate, UnitDef { hits: 100, ..warrior(70, 30, 0) });
    let bt = with(vec![lord], &[(70, f(2))], &[(18, f(2)), (10, f(3))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 30);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 25);
}

#[test]
fn row38_potent_skips_protection_and_the_nature_multipliers() {
    let potent = bonus(74, Bonus::Potent, mage(74, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let warded = UnitDef { protect_life: 100, hits: 300, ..warrior(39, 1, 0) };
    let bt = with(vec![potent, warded], &[(74, b(1)), (15, b(2))], &[(39, f(0)), (16, f(1)), (17, f(2))]);
    assert_eq!((bt.magic_strike(0, 2), bt.magic_strike(1, 2)), (30, 0));
    assert_eq!((bt.magic_strike(0, 3), bt.magic_strike(0, 4)), (30, 30), "no ×2 on undead, no ¾ on elementals");
}

#[test]
fn row39_stun_cuts_30_percent_of_current_initiative_per_hit_this_turn() {
    let mace = bonus(75, Bonus::Stun, acts(75, 2, warrior(75, 30, 0)));
    let mut bt = with(vec![mace], &[(75, f(2))], &[(18, f(2))]);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 7);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 4, "the same 3 again: 30% of the current initiative, 10");
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 10);
}

#[test]
fn row40_first_shot_gets_30_initiative_on_turn_1() {
    let quick = bonus(76, Bonus::FirstShot, UnitDef { initiative: 1, ..warrior(76, 10, 0) });
    let gun = bonus(24, Bonus::Artillery, UnitDef { initiative: 1, ..shooter(24, 10) });
    let mut bt = with(vec![quick.clone(), gun], &[(10, f(0))], &[(76, f(0)), (24, b(2))]);
    assert_eq!(bt.queue().collect::<Vec<_>>(), vec![1, 2, 0]);
    to_round(&mut bt, 2);
    assert_eq!(bt.queue().collect::<Vec<_>>(), vec![0, 1, 2]);
    let bt = in_building(vec![quick], &[(10, f(0))], &[(76, f(0))], 10);
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 61);
}

#[test]
fn row41_bastion_doubles_its_attacks_and_defences_every_turn_anywhere() {
    let tower = bonus(77, Bonus::Bastion, UnitDef { hits: 3000, attack_shot: 3, ..warrior(77, 10, 5) });
    let mut bt = with(vec![tower], &[(10, f(0))], &[(77, f(5))]);
    let stats = |bt: &Battle| {
        let s = &bt.fighters[1].stats;
        [s[Stat::AttackBlow], s[Stat::AttackShot], s[Stat::DefenceBlow], s[Stat::DefenceShot]]
    };
    assert_eq!(stats(&bt), [20, 6, 10, 10]);
    to_round(&mut bt, 3);
    assert_eq!(stats(&bt), [80, 24, 40, 40]);
    // It stops at the largest value: the original's bug wrapped it negative by turn 25.
    bt.fighters[1].base[Stat::AttackBlow] = i32::MAX / 2 + 1;
    to_round(&mut bt, 4);
    assert_eq!(stats(&bt)[0], i32::MAX);
}

#[test]
fn row42_flying_melees_the_three_front_cells_from_either_row() {
    let bird = bonus(79, Bonus::Flying, warrior(79, 30, 0));
    let bt = with(vec![bird.clone()], &[(79, b(2)), (10, f(0))], &[(18, f(1)), (18, f(2)), (18, f(3)), (18, f(5)), (18, b(2))]);
    assert_eq!(bt.targets(0), vec![2, 3, 4]);
    assert_eq!(bt.options(0, 3), vec![ActionKind::Melee]);
    let c = content_with(vec![bird], Formation::VANILLA);
    let bt = battle_in(&c, &[(79, r(0)), (10, f(0))], &[(18, f(0))]);
    assert!(bt.targets(0).is_empty(), "not from the reserve");
    // Flying writes its melee after the shots, so a flying shooter strikes the three front
    // cells opposite (for 1, it has no AttackBlow) and shoots only beyond them (c29150).
    let hawk = bonus(80, Bonus::Flying, shooter(80, 20));
    let bt = with(vec![hawk], &[(80, b(2)), (10, f(0))], &[(18, f(2)), (18, b(3))]);
    assert_eq!((bt.options(0, 2), bt.options(0, 3)), (vec![ActionKind::Melee], vec![ActionKind::Shot]));
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 1);
}

#[test]
fn row43_bleeding_costs_75_percent_of_attack_and_power_at_each_action_start() {
    let knife = bonus(81, Bonus::Bleed, warrior(81, 30, 0));
    let mut bt = with(vec![knife], &[(81, f(2))], &[(18, f(2)), (18, f(3))]);
    bt.act(1).unwrap();
    assert_eq!((bt.fighters[1].bleed, bt.fighters[1].hp), (75, 170));
    assert_eq!(bt.active(), Some(1));
    bt.pass();
    assert_eq!(bt.fighters[1].hp, 163, "(10 + 0 + 0) × 75%");
    to_round(&mut bt, 2);
    turn_of(&mut bt, 1);
    bt.fighters[1].hp = 5;
    let before = bt.fighters[0].hp;
    let hit = bt.act(0).unwrap();
    assert!(hit.actor_died && !bt.fighters[1].alive(), "bled to death before striking");
    assert_eq!((hit.amount, bt.fighters[0].hp), (0, before));
}

#[test]
fn row44_preventive_strike_answers_first() {
    let guard = bonus(89, Bonus::PreventiveStrike, UnitDef { hits: 100, ..warrior(89, 60, 0) });
    let archer = bonus(47, Bonus::PreventiveStrike, UnitDef { hits: 100, ..shooter(47, 20) });
    let mut bt = with(vec![guard, archer], &[(10, f(2)), (10, f(3)), (11, b(2)), (15, b(3))], &[(89, f(2)), (47, f(3))]);
    let hit = bt.act(4).unwrap();
    assert_eq!((hit.counter, hit.actor_died, hit.amount, bt.fighters[4].hp), (Some(50), true, 0, 100), "55 kills the striker first");
    let hit = bt.act(5).unwrap();
    assert_eq!((hit.counter, hit.amount), (Some(15), 30), "no melee attack: it shoots first");
    let hit = bt.act(4).unwrap();
    assert_eq!(hit.counter, None, "a shot on the guard: it has no shot to answer with");
    let hit = bt.act(5).unwrap();
    assert_eq!((hit.kind, hit.counter), (ActionKind::Curse, None), "never before a spell (c28c00 has no caller)");
}

#[test]
fn row45_flock_moves_the_attack_by_a_quarter_by_the_side_blocks() {
    let wolf = bonus(80, Bonus::Flock, warrior(80, 40, 0));
    let mut bt = with(vec![wolf.clone()], &[(80, f(2)), (18, f(3))], &[(18, f(2))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 50, "2 against 1: +10");
    bt.fighters[1].hp = 0;
    to_round(&mut bt, 2);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 40, "the counts after the last action: 1 against 1");
    let bt = with(vec![wolf.clone()], &[(80, f(2))], &[(18, f(2)), (18, f(3))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 30);
    let bt = with(vec![wolf.clone()], &[(80, f(2))], &[(18, f(2))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 40);
}

#[test]
fn row46_armor_breaker_cuts_defence_by_a_quarter_per_hit() {
    let breaker = bonus(83, Bonus::ArmorBreaker, warrior(83, 30, 0));
    let mut bt = with(vec![breaker, armour()], &[(83, f(2))], &[(84, f(2))]);
    assert_eq!(bt.act(1).unwrap().amount, 10);
    assert_eq!((bt.fighters[1].stats[Stat::DefenceBlow], bt.fighters[1].stats[Stat::DefenceShot]), (15, 15));
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 15);
}

#[test]
fn row47_no_heal_blocks_heals_blessings_and_regeneration() {
    let cripple = bonus(87, Bonus::NoHeal, warrior(87, 30, 0));
    let troll = UnitDef { regen: 10, hits: 200, ..warrior(88, 1, 0) };
    let mut bt = with(vec![cripple, troll], &[(87, f(2))], &[(88, f(2)), (13, b(1))]);
    bt.act(1).unwrap();
    assert!(bt.crippled(1));
    assert!(bt.options(2, 1).is_empty(), "neither heal nor bless");
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[1].hp, 170, "no regeneration");
}

#[test]
fn row48_killing_strike_at_a_quarter_and_fate_gift_can_still_save() {
    let axe = bonus(92, Bonus::KillingStrike, warrior(92, 30, 0));
    let lucky = bonus(95, Bonus::FateGift, UnitDef { hits: 40, ..warrior(95, 20, 4) });
    let mut bt = with(vec![axe, lucky], &[(92, f(2))], &[(18, f(2)), (18, f(3)), (95, f(1))]);
    bt.fighters[1].hp = 80;
    bt.fighters[2].hp = 100;
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.killed, hit.amount), (true, 30), "50 left of 200 is 25%");
    turn_of(&mut bt, 0);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.killed, bt.fighters[2].hp), (false, 70));
    turn_of(&mut bt, 0);
    bt.fighters[3].hp = 36;
    let hit = bt.act(3).unwrap();
    assert!(!hit.killed, "36 − 26 = 10 ≤ 25%: finished, but fate saves it");
    assert_eq!(bt.fighters[3].hp, 48);
}

#[test]
fn row49_assault_doubles_on_turn_1_against_a_strong_building_and_takes_two_thirds() {
    let sapper = bonus(78, Bonus::Assault, UnitDef { hits: 300, ..warrior(78, 20, 5) });
    let bt = in_building(vec![sapper.clone(), hammer()], &[(78, f(2))], &[(69, f(2))], 10);
    let s = &bt.fighters[0].stats;
    assert_eq!((s[Stat::AttackBlow], s[Stat::DefenceBlow]), (40, 10));
    assert_eq!(bt.physical_damage(1, 0, ActionKind::Melee), 60, "(100 − 10) × 2/3");
    let bt = in_building(vec![sapper.clone(), hammer()], &[(78, f(2))], &[(69, f(2))], 5);
    assert_eq!(bt.fighters[0].stats[Stat::AttackBlow], 20, "a weak building: no doubling");
    let bt = with(vec![sapper, hammer()], &[(78, f(2))], &[(69, f(2))]);
    assert_eq!(bt.physical_damage(1, 0, ActionKind::Melee), 95);
}

#[test]
fn row50_fate_gift_refills_and_strengthens_once() {
    let lucky = bonus(95, Bonus::FateGift, UnitDef { hits: 40, ..warrior(95, 20, 4) });
    let mut bt = with(vec![lucky.clone(), hammer()], &[(69, f(2))], &[(95, f(2))]);
    let hit = bt.act(1).unwrap();
    assert!(!hit.killed);
    let t = &bt.fighters[1];
    assert_eq!((t.hp, t.max_hp(), t.actions, t.regen), (48, 48, 1, 20));
    assert_eq!((t.stats[Stat::ProtectLife], t.stats[Stat::ProtectDeath], t.stats[Stat::Initiative]), (20, 20, 15));
    assert!(t.base.bonuses.is_empty(), "used up");
    turn_of(&mut bt, 0);
    assert!(bt.act(1).unwrap().killed, "only once");
    // Poison deaths are not saved.
    let viper = bonus(71, Bonus::Poison, warrior(71, 10, 0));
    let mut bt = with(vec![lucky, viper], &[(71, f(2))], &[(95, f(2))]);
    bt.fighters[1].hp = 10;
    bt.act(1).unwrap();
    to_round(&mut bt, 2);
    assert!(!bt.fighters[1].alive());
}

#[test]
fn hold_line_does_nothing() {
    let line = bonus(82, Bonus::HoldLine, warrior(82, 30, 5));
    let bt = with(vec![line], &[(82, f(2)), (82, f(3))], &[(10, f(2))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 25);
    assert_eq!(bt.physical_damage(2, 0, ActionKind::Melee), 25);
}

#[test]
fn neutralize_strips_the_targets_bonus() {
    let null = bonus(90, Bonus::Neutralize, UnitDef { hits: 300, ..warrior(90, 30, 0) });
    let chief = bonus(91, Bonus::Counterblow, UnitDef { hits: 300, ..warrior(91, 25, 0) });
    let mut bt = with(vec![null, chief], &[(10, f(3)), (90, f(2))], &[(91, f(2))]);
    assert_eq!(bt.act(2).unwrap().counter, Some(20), "a plain strike is answered: 25 − 5");
    assert_eq!(bt.act(2).unwrap().counter, None, "stripped before it can answer");
    assert!(bt.fighters[2].base.bonuses.is_empty());
}

#[test]
fn blood_thirst_gets_an_action_for_a_kill() {
    let fang = bonus(93, Bonus::BloodThrist, warrior(93, 30, 0));
    let mut bt = with(vec![fang], &[(93, f(2))], &[(10, f(2)), (10, f(3))]);
    bt.fighters[1].hp = 1;
    assert!(bt.act(1).unwrap().killed);
    assert_eq!((bt.active(), bt.actions_left()), (Some(0), 1));
    assert!(!bt.act(2).unwrap().killed);
    assert_ne!(bt.active(), Some(0));
}

// --- outcome, hero, XP -------------------------------------------------------------------------

#[test]
fn hero_survives_while_his_army_lives() {
    let mut bt = battle(&[(10, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.fighters[0].hp = 0;
    assert_eq!(bt.outcome(), Outcome::Ongoing, "hero down, army fights on");
    bt.fighters[2].hp = 0;
    assert_eq!(bt.outcome(), Outcome::Victory);
    let res = bt.player_results();
    assert_eq!((res[0].hp, res[1].hp), (1, 50), "hero comes back badly wounded");
    let mut bt = battle(&[(10, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.fighters[0].hp = 0;
    bt.fighters[1].hp = 0;
    assert_eq!(bt.outcome(), Outcome::Defeat, "defeat only when the whole army is dead");
    assert_eq!(bt.player_results()[0].hp, 0);
}

/// «Юниты не умирают» (`undying_units`): a dead unit of the player's comes back with 1 HP while
/// its army survives, the hero's rule for the others; a wiped army keeps the classic result, and
/// off the rule changes nothing.
#[test]
fn undying_units_come_back_with_one_hp_while_the_army_survives() {
    let rules = crate::rules::content::ExperimentalRules { undying_units: true, ..Default::default() };
    let mut bt = battle(&[(10, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.content = std::sync::Arc::new(bt.content.with_experimental(rules));
    bt.fighters[1].hp = 0;
    assert_eq!(bt.outcome(), Outcome::Ongoing, "the hero and the enemy live");
    let res = bt.player_results();
    assert_eq!((res[0].hp, res[1].hp), (bt.fighters[0].hp, 1), "the dead unit comes back with 1 HP");
    let mut classic = battle(&[(10, f(2)), (10, f(3))], &[(18, f(2))]);
    classic.fighters[1].hp = 0;
    assert_eq!(classic.player_results()[1].hp, 0, "the classic rule: the dead stay dead");
    // The whole army dead: a defeat, nobody comes back.
    bt.fighters[0].hp = 0;
    assert_eq!(bt.outcome(), Outcome::Defeat);
    assert_eq!(bt.player_results().iter().map(|r| r.hp).collect::<Vec<_>>(), vec![0, 0], "the wiped army keeps today's result");
}

#[test]
fn the_battle_grid_is_kept_after_the_battle() {
    let c = content_with(vec![], Formation::WIDE);
    let squad = [Unit::new(&c, UnitId(10), f(2)), Unit::new(&c, UnitId(11), b(2))];
    let p: Vec<_> = squad.iter().enumerate().collect();
    let mut bt = Battle::new(c.clone(), &p, &[Unit::new(&c, UnitId(18), f(2))], Team::Player);
    assert_eq!(bt.active(), None);
    bt.move_card(f(2), b(2)).unwrap();
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (b(2), f(2)));
    bt.move_card(f(2), f(5)).unwrap();
    assert_eq!(bt.move_card(f(0), f(1)), Err(ActionError::InvalidTarget));
    bt.begin();
    assert_eq!(bt.move_card(f(5), f(4)), Err(ActionError::NotDeploying));
    bt.fighters[0].slot = f(0); // moved during the fight
    // The formation after the battle is the battle grid as it ended (4988c0).
    let res = bt.player_results();
    assert_eq!((res[0].slot, res[1].slot), (f(0), f(5)));
}

/// The player: warrior 10 in front, shooter 11 behind; the enemy: four punching bags in
/// front. A bag: D = round((e⁰/1.17 + e⁰/1.07)·200) = 358, H = 558, A = 11,
/// T = round(3.2·558·12/200) = 107; the enemy side 428.
/// Without the pre-simulation, so the pool has no predicted loss.
fn xp_battle() -> Battle {
    unpredicted(&[(10, f(2)), (11, b(2))], &[(18, f(1)), (18, f(2)), (18, f(3)), (18, f(4))])
}

fn unpredicted(player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    let mut bt = prepared(&content_with(vec![], Formation::WIDE), player, enemies, Team::Player);
    bt.skip_prediction();
    bt.begin();
    bt
}

fn win(bt: &mut Battle) {
    for i in 2..bt.fighters.len() {
        bt.fighters[i].hp = 0;
    }
}

#[test]
fn xp_pool_and_shares_follow_the_original() {
    let mut bt = xp_battle();
    assert!(bt.xp_awards(Team::Player).is_empty(), "not over yet");
    assert_eq!(bt.start_of(Team::Enemy).strength, 428);
    assert_eq!(bt.start_of(Team::Player).count, 2);
    win(&mut bt);
    let xp = bt.xp_awards(Team::Player);
    assert_eq!(xp.iter().map(|a| (a.fighter, a.xp)).collect::<Vec<_>>(), vec![(0, 8), (1, 5)]);
    assert_eq!(bt.player_xp().iter().map(|a| a.xp).collect::<Vec<_>>(), vec![5, 3]);
    bt.set_xp_correction(250);
    assert_eq!(bt.player_xp().iter().map(|a| a.xp).collect::<Vec<_>>(), vec![12, 8]);
}

#[test]
fn xp_counts_activity_and_hit_points_lost() {
    let mut bt = xp_battle();
    turn_of(&mut bt, 0);
    let hp = bt.fighters[3].hp;
    bt.act(3).unwrap();
    let (a, t) = (&bt.fighters[0], &bt.fighters[3]);
    assert_eq!((a.useful, a.taken, a.actions), (1, 1, 0));
    assert_eq!(t.lost, hp - t.hp, "the target's loss is counted");
    turn_of(&mut bt, 1);
    bt.skip();
    assert_eq!((bt.fighters[1].useful, bt.fighters[1].taken, bt.fighters[1].actions), (0, 1, 0), "a wait spends the actions");
    win(&mut bt);
    assert_eq!(bt.xp_awards(Team::Player).iter().map(|a| a.xp).collect::<Vec<_>>(), vec![10, 5]);
    bt.fighters[0].lost = (bt.start_of(Team::Player).hp / 2) as i32;
    assert_eq!(bt.xp_awards(Team::Player).iter().map(|a| a.xp).collect::<Vec<_>>(), vec![5, 2]);
}

#[test]
fn the_dead_get_nothing_but_count_and_only_victory_pays_the_player() {
    let mut bt = unpredicted(&[(10, f(2)), (11, b(2)), (11, b(3))], &[(18, f(1)), (18, f(2)), (18, f(3)), (18, f(4))]);
    bt.fighters[2].hp = 0;
    win(&mut bt);
    let xp = bt.xp_awards(Team::Player);
    assert_eq!(xp.iter().map(|a| (a.fighter, a.xp)).collect::<Vec<_>>(), vec![(0, 5), (1, 4)]);
    let mut lost = xp_battle();
    lost.fighters[0].hp = 0;
    lost.fighters[1].hp = 0;
    assert_eq!(lost.outcome(), Outcome::Defeat);
    assert!(lost.player_xp().is_empty(), "no XP without a victory");
    assert!(lost.ai_xp(Team::Player).is_empty(), "a wiped-out side has no strength left");
    assert_eq!(lost.ai_xp(Team::Enemy).len(), 4, "the AI survivors gain");
}

// --- row 30: the AI ---------------------------------------------------------------------------

#[test]
fn row30_ai_melee_scores_damage_by_the_answer_and_prefers_kills() {
    // The improved AI judges a kill by the target's own HP (the normal one's slip: row 41).
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(18, f(1)), (18, f(2)), (18, f(3))], &[(10, f(2))], Team::Player);
    bt.set_improved_ai(true);
    bt.begin();
    turn_of(&mut bt, 3);
    // All score 30 × (5 + 1) × 1: the tie goes to column 4, 3, 5 … (1-based) in that order.
    assert_eq!(bt.ai_choice(), Some((2, ActionKind::Melee)));
    bt.fighters[1].hp = 30;
    assert_eq!(bt.ai_choice(), Some((1, ActionKind::Melee)), "a kill");
}

#[test]
fn row30_the_kill_test_depends_on_the_ai_level() {
    let brute = acts(94, 2, warrior(94, 30, 5));
    let c = content_with(vec![brute], Formation::WIDE);
    for (improved, pick) in [(false, 2), (true, 0)] {
        let mut bt = prepared(&c, &[(18, f(1)), (18, f(2)), (18, f(3))], &[(94, f(2))], Team::Player);
        bt.set_improved_ai(improved);
        bt.begin();
        bt.fighters[0].hp = 60;
        turn_of(&mut bt, 3);
        assert_eq!(bt.ai_choice(), Some((pick, ActionKind::Melee)), "improved: {improved}");
    }
}

#[test]
fn row30_ai_mage_curses_first_then_strikes() {
    let lich = acts(96, 2, mage(96, 30, MagicSchool::Death, MagicDirection::ToEnemy));
    let mut bt = with(vec![lich], &[(10, f(2))], &[(96, b(2)), (18, f(2))]);
    turn_of(&mut bt, 1);
    let Some(Step::Act { hit, .. }) = bt.ai_step() else { panic!() };
    assert_eq!((hit.target, hit.kind), (0, ActionKind::Curse));
    let Some(Step::Act { hit, .. }) = bt.ai_step() else { panic!() };
    assert_eq!((hit.target, hit.kind), (0, ActionKind::Strike), "already cursed: strike");
}

#[test]
fn row30_ai_front_row_non_warrior_retreats_behind_the_healthiest() {
    let archer = acts(97, 2, shooter(97, 20));
    let mut bt = with(vec![archer], &[(10, f(0))], &[(97, f(2)), (10, f(3)), (18, f(1))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 1, from: f(2), to: b(1) }), "behind the bag, 200 HP");
}

#[test]
fn row30_ai_warrior_uses_the_long_strike_or_steps_forward() {
    let mut bt = battle(&[(18, f(1))], &[(10, f(4))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_choice(), Some((0, ActionKind::LongStrike)));
    let mut bt = battle(&[(18, f(2))], &[(18, f(2)), (10, b(3))]);
    turn_of(&mut bt, 2);
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 2, from: b(3), to: f(3) }));
}

#[test]
fn row30_ai_leaves_the_reserve_and_never_enters_it() {
    let c = content_with(vec![], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(10, f(1))], &[(18, f(1)), (11, r(1)), (10, r(3))]);
    turn_of(&mut bt, 2);
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 2, from: r(1), to: b(1) }), "a shooter to the nearest back cell");
    turn_of(&mut bt, 3);
    let Some(Step::Move { to, .. }) = bt.ai_step() else { panic!() };
    assert_eq!(to.row, Front, "a warrior to the front row");
}

#[test]
fn auto_battles_terminate_deterministically_and_never_use_the_reserve() {
    let army = [(10, f(1)), (10, f(2)), (11, b(1)), (12, b(2)), (13, b(3)), (14, b(4)), (11, r(2)), (10, r(3))];
    for formation in [Formation::WIDE, Formation::VANILLA] {
        let c = content_with(vec![], formation);
        let mut logs = Vec::new();
        for _ in 0..2 {
            let mut bt = battle_in(&c, &army, &army);
            let mut steps = 0;
            while bt.outcome() == Outcome::Ongoing {
                let step = bt.ai_step().expect("an active fighter");
                if let Step::Move { from, to, .. } = step {
                    assert!(to.row != Reserve || from.row == Reserve, "into the reserve");
                }
                steps += 1;
                assert!(steps < 5000);
            }
            logs.push(bt.log.clone());
        }
        assert_eq!(logs[0], logs[1]);
    }
}

/// The hero's auto-battle (a Razdor extra): a blesser the player put in the front row's
/// corner stays there and keeps blessing the warriors, where the original's AI steps it
/// back; the enemy plays by the original's AI.
#[test]
fn hero_auto_battle_keeps_a_front_row_blesser_in_its_cell() {
    let princess = acts(42, 2, mage(42, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let army = [(42, f(0)), (10, f(1)), (10, f(2)), (10, f(3))];
    let foes = [(18, f(1)), (18, f(2)), (11, b(2))];
    let c = content_with(vec![princess], Formation::WIDE);

    let mut bt = battle_in(&c, &army, &foes);
    turn_of(&mut bt, 0);
    assert!(matches!(bt.ai_step(), Some(Step::Move { actor: 0, to, .. }) if to.row == Back), "the original's AI steps her back");

    let mut bt = battle_in(&c, &army, &foes);
    let mut blessed = 0;
    let mut steps = 0;
    while bt.outcome() == Outcome::Ongoing {
        let actor = bt.active().unwrap();
        let step = bt.hero_auto_step().unwrap();
        if actor == 0 {
            assert!(!matches!(step, Step::Move { .. }), "she keeps her cell: {step:?}");
            if let Step::Act { hit, .. } = step {
                blessed += i32::from(hit.kind == ActionKind::Bless);
            }
        }
        steps += 1;
        assert!(steps < 5000);
    }
    assert_eq!(bt.fighters[0].slot, f(0));
    assert!(blessed > 0, "she blessed the warriors");
}

#[test]
fn hero_auto_battle_leaves_the_enemy_to_the_original_s_ai() {
    let army = [(10, f(1)), (10, f(2)), (11, b(1)), (12, b(2)), (13, b(3)), (14, b(4)), (11, r(2)), (10, r(3))];
    for formation in [Formation::WIDE, Formation::VANILLA] {
        let c = content_with(vec![], formation);
        let mut bt = battle_in(&c, &army, &army);
        let (mut steps, mut enemy) = (0, 0);
        while bt.outcome() == Outcome::Ongoing {
            if bt.fighters[bt.active().unwrap()].team == Team::Enemy {
                assert_eq!(bt.plan(true), bt.plan(false), "the enemy's plan is the original's");
                enemy += 1;
            }
            if let Some(Step::Move { from, to, .. }) = bt.hero_auto_step() {
                assert!(to.row != Reserve || from.row == Reserve, "into the reserve");
            }
            steps += 1;
            assert!(steps < 5000);
        }
        assert!(enemy > 0);
    }
}

#[test]
fn real_armies_auto_battle_terminates() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
    for formation in [Formation::WIDE, Formation::VANILLA] {
        let mut c = Content::from_dt(&dt);
        c.formation = formation;
        let c = Arc::new(c);
        let ids: Vec<UnitId> = c.unit_ids().collect();
        let mut outcomes = [0; 3];
        for (n, chunk) in ids.chunks(8).enumerate() {
            let army = |offset: usize| -> Vec<Unit> {
                let mut taken = Vec::new();
                (0..10)
                    .map(|i| {
                        let id = chunk[(i + offset) % chunk.len()];
                        let s = Stats::of_level(&c, id, 1);
                        let slot = c.formation.free_slot(&taken, s.preferred_row()).unwrap();
                        taken.push(slot);
                        Unit::new(&c, id, slot)
                    })
                    .collect()
            };
            let (p, e) = (army(0), army(n % 3 + 1));
            let squad: Vec<_> = p.iter().enumerate().collect();
            let mut bt = Battle::new(c.clone(), &squad, &e, Team::Enemy);
            if n % 2 == 1 {
                bt.set_simulation();
            }
            bt.begin();
            let mut steps = 0;
            while bt.outcome() == Outcome::Ongoing {
                if let Some(Step::Move { from, to, .. }) = bt.ai_step() {
                    assert!(to.row != Reserve || from.row == Reserve, "battle {n}: the AI never enters the reserve");
                }
                steps += 1;
                assert!(steps < 20_000, "battle {n} never ends");
            }
            outcomes[bt.outcome() as usize] += 1;
            assert!(bt.round <= 25);
            let pool = bt.pool(Team::Player).max(1);
            // A share below 0.5 becomes 1, but one of exactly 0.5 rounds (half to even) to 0.
            for a in bt.xp_awards(Team::Player) {
                assert!(a.xp >= 0 && a.xp as i64 <= pool, "battle {n}: share {} of pool {pool}", a.xp);
            }
            let gains = bt.player_xp();
            assert_eq!(gains.is_empty(), bt.outcome() != Outcome::Victory);
            assert!(gains.iter().all(|a| (0..=experience::MAX_BATTLE_XP).contains(&a.xp)));
        }
        assert_eq!(outcomes[0], 0);
        assert!(outcomes.iter().sum::<i32>() >= 12);
    }

}

/// Quick battle: a whole battle at once, the AI on both sides.
mod quick_battle {
    use super::*;

    /// Unit ids and cells of one side.
    type Side = Vec<(u32, Slot)>;

    fn armies() -> (Side, Side) {
        (vec![(1, f(1)), (10, f(2)), (11, b(1)), (13, b(2)), (10, r(0))], vec![(10, f(1)), (10, f(3)), (12, b(1)), (14, b(2)), (18, f(2))])
    }

    #[test]
    fn it_reaches_an_outcome_from_the_deploy_screen() {
        let c = content_with(vec![], Formation::WIDE);
        let (p, e) = armies();
        let mut bt = prepared(&c, &p, &e, Team::Enemy);
        assert!(bt.is_deploying());
        let outcome = bt.auto_play_to_end();
        assert!(!bt.is_deploying());
        assert_ne!(outcome, Outcome::Ongoing);
        assert_eq!(outcome, bt.outcome());
        assert!(bt.end_reason().is_some());
        assert!(bt.round <= c.options.battle_end_turn as u32);
        assert!(bt.auto_play_to_end() == outcome, "a finished battle stays as it is");
    }

    #[test]
    fn it_ends_exactly_as_the_same_battle_played_step_by_step() {
        let c = content_with(vec![], Formation::WIDE);
        let (p, e) = armies();
        let mut quick = prepared(&c, &p, &e, Team::Player);
        quick.auto_play_to_end();
        let mut played = prepared(&c, &p, &e, Team::Player);
        played.begin();
        while played.outcome() == Outcome::Ongoing {
            played.ai_step();
        }
        assert_eq!(quick.outcome(), played.outcome());
        assert_eq!(quick.end_reason(), played.end_reason());
        assert_eq!(quick.round, played.round);
        assert_eq!(quick.log, played.log);
        let hp = |b: &Battle| b.fighters.iter().map(|f| f.hp).collect::<Vec<_>>();
        assert_eq!(hp(&quick), hp(&played));
        assert_eq!(quick.player_xp(), played.player_xp());
        assert_eq!(quick.player_results(), played.player_results());
        assert_eq!(quick.surrender_mana(Team::Player), played.surrender_mana(Team::Player));
    }

    #[test]
    fn the_players_units_follow_the_same_rules() {
        let c = content_with(vec![], Formation::WIDE);
        let (p, e) = armies();
        let mut bt = prepared(&c, &p, &e, Team::Player);
        bt.set_improved_ai(false);
        bt.auto_play_to_end();
        assert!(bt.interactive && bt.ai_level == 1, "never the off-screen simulation's shortcuts");
        // Step by step: no unit of either side steps into the reserve, and a unit leaves
        // it at most once a turn.
        let mut bt = prepared(&c, &p, &e, Team::Player);
        bt.begin();
        let mut left_reserve: Vec<(u32, usize)> = Vec::new();
        while bt.outcome() == Outcome::Ongoing {
            let round = bt.round;
            if let Some(Step::Move { actor, from, to }) = bt.ai_step() {
                assert!(to.row != Reserve || from.row == Reserve, "nobody enters the reserve");
                if from.row == Reserve && to.row != Reserve {
                    assert!(!left_reserve.contains(&(round, actor)), "one reserve move a turn");
                    left_reserve.push((round, actor));
                }
            }
        }
    }

    #[test]
    fn a_lone_hero_against_a_strong_army_loses_and_gains_nothing() {
        let c = content_with(vec![], Formation::WIDE);
        let mut bt = prepared(&c, &[(18, f(1))], &[(10, f(1)), (10, f(2)), (11, b(1)), (12, b(2))], Team::Enemy);
        assert_eq!(bt.auto_play_to_end(), Outcome::Defeat);
        assert!(bt.player_xp().is_empty(), "no experience without a victory");
    }

    /// Everything a finished battle hands on: the result, the log, the units.
    type Ending = (Outcome, Option<EndReason>, u32, Vec<String>, Vec<(i32, Slot)>, Vec<XpAward>, Vec<FighterResult>);

    fn result(b: &Battle) -> Ending {
        (b.outcome(), b.end_reason(), b.round, b.log.clone(), b.fighters.iter().map(|f| (f.hp, f.slot)).collect(), b.player_xp(), b.player_results())
    }

    #[test]
    fn the_watched_quick_battle_ends_as_the_instant_one() {
        let c = content_with(vec![], Formation::WIDE);
        let (p, e) = armies();
        for improved in [false, true] {
            let mut instant = prepared(&c, &p, &e, Team::Player);
            instant.set_improved_ai(improved);
            instant.begin();
            let mut watched = instant.clone();
            let mut skipped = instant.clone();
            instant.auto_play_to_end();
            // Watched to the end, step by step as the screen plays them.
            let mut steps = 0;
            while watched.outcome() == Outcome::Ongoing {
                assert!(watched.auto_step().is_some(), "a step while the battle goes on");
                steps += 1;
            }
            assert!(steps > 3, "a battle of several steps");
            assert_eq!(result(&watched), result(&instant), "improved {improved}");
            assert!(watched.auto_step().is_none(), "nothing after the end");
            // Watched for a while, then skipped to the end.
            for _ in 0..steps / 2 {
                skipped.auto_step();
            }
            skipped.auto_play_to_end();
            assert_eq!(result(&skipped), result(&instant), "improved {improved}, skipped halfway");
        }
    }
}

/// The gameplay video's fort battle ("Форт в Трясине", РК3, 09:49): the garrison's starting
/// strength gives a pool of 75, a share of 25 for a unit that attacked all battle, and the
/// cuirassier, the sorceress and the hero gained "+25", "+24" and "+26" (a rate of 100).
/// Razdor pays shares at the install's `HeroExpirienceModificator`, as the original does: the
/// Community Update's 50 halves the video's share.
#[test]
fn real_fort_battle_pays_the_installs_xp_rate() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
    let c = Arc::new(Content::from_dt(&dt));
    assert_eq!(c.options.hero_experience_modificator, dt.options.hero_experience_modificator);
    let map = dt.maps.iter().find(|m| m.name.starts_with("РК3")).expect("РК3").load().expect("loads");
    let mut g = crate::rules::game::Game::from_scenario(c.clone(), &map, crate::rules::content::HeroClass::Archmage);
    let l = g.world.locations.iter().position(|l| l.name == "Форт в Трясине").expect("the fort");
    g.foe = Some(crate::rules::game::Foe::Garrison(l));
    let mut b = g.start_battle();
    b.begin();
    let e0 = b.strength_now(Team::Enemy);
    let pool = crate::rules::experience::battle_pool(e0, 1, 0, 0, 0);
    assert_eq!((e0, pool), (1516, 75));
    // Three units in the video's army; one that attacked with every action.
    let share = crate::rules::experience::share(pool, 3, Front, 1, 1, 0);
    assert_eq!(share, 25);
    // With a garrison's correction of 100 and "impossible difficulty" (F 100): the video's +25
    // at a rate of 100, and the share at the install's rate otherwise.
    assert_eq!(crate::rules::experience::player_gain(share, 100, 100, 100), 25);
    let at_install = crate::rules::experience::player_gain(share, c.options.hero_experience_modificator, 100, 100);
    if c.options.hero_experience_modificator == 50 {
        assert_eq!(at_install, 12, "25 × 0.5 rounds half to even");
    }
}

#[test]
fn an_enemys_worn_items_are_known_to_the_battle() {
    let mut c = content(units(), vec![item(113, ArtefactType::Amulet)]);
    c.formation = Formation::WIDE;
    let c = Arc::new(c);
    let hero = Unit::new(&c, UnitId(10), f(2));
    let mut shade = Unit::new(&c, UnitId(18), f(2));
    shade.items[0] = Some(ItemId(113));
    let bt = Battle::new(c.clone(), &[(0, &hero)], &[shade], Team::Player);
    assert_eq!(bt.fighters[1].items[0], Some(ItemId(113)), "the panel shows what the enemy wears");
}

#[test]
fn the_cards_show_the_actions_left_this_turn() {
    let quick = UnitDef { manevres: 2, ..warrior(10, 30, 5) };
    let c = content_with(vec![quick], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(0))], &[(18, f(0))], Team::Player);
    assert_eq!(bt.shown_stats(0)[Stat::Manevres], 2, "deploying: the plain stat");
    bt.begin();
    turn_of(&mut bt, 0);
    assert_eq!(bt.shown_stats(0)[Stat::Manevres], 2);
    bt.pass();
    assert_eq!(bt.shown_stats(0)[Stat::Manevres], 1, "one action spent");
    bt.fighters[0].actions += 2;
    assert_eq!(bt.shown_stats(0)[Stat::Manevres], 3, "a haste shows as more");
}

/// In battle the card's values are clamped at 0 (0x4986e4, which `Battle::refresh` does);
/// out of battle they are not (0x4908a8), and the card then shows a negative defence.
#[test]
fn the_cards_show_no_negative_defence_attack_or_initiative() {
    // A curse that takes melee defence below 0 shows 0, the ranged defence keeps its value.
    let archer = UnitDef { defence_shot: 5, ..shooter(30, 20) };
    let swordsman = UnitDef { attack_shot: 0, ..warrior(31, 30, 0) };
    let c = content_with(vec![archer, swordsman], Formation::WIDE);
    let mut bt = prepared(&c, &[(30, b(0)), (31, f(0))], &[(18, f(0))], Team::Player);
    bt.begin();
    assert_eq!(bt.shown_stats(0)[Stat::DefenceBlow], 0);
    bt.fighters[0].mods = Buff { defence: -3, ..Buff::default() };
    bt.refresh(0);
    let s = bt.shown_stats(0);
    assert_eq!((s[Stat::DefenceBlow], s[Stat::DefenceShot]), (0, 2), "melee clamped, ranged 5 - 3");
    bt.fighters[1].mods = Buff { attack: -40, ..Buff::default() };
    bt.refresh(1);
    let s = bt.shown_stats(1);
    assert_eq!((s[Stat::AttackBlow], s[Stat::AttackShot]), (0, 0), "a negative attack is 0; base ranged 0 stays 0");
    bt.fighters[1].mods = Buff { initiative: -100, ..Buff::default() };
    bt.refresh(1);
    assert_eq!(bt.shown_stats(1)[Stat::Initiative], 0, "initiative below 0 shows 0");
}

#[test]
fn a_piercing_blow_on_the_invulnerable_is_one_hit() {
    let piercer = bonus(40, Bonus::ArmorIgnore, UnitDef { initiative: 30, ..warrior(40, 60, 0) });
    let stone = bonus(31, Bonus::Unvulnerabe, UnitDef { hits: 50, ..warrior(31, 1, 30) });
    let ghost = bonus(33, Bonus::Ghost, UnitDef { hits: 50, ..warrior(33, 1, 30) });
    for target in [31, 33] {
        let mut bt = with(vec![piercer.clone(), stone.clone(), ghost.clone()], &[(40, f(2))], &[(target, f(2))]);
        assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 1, "{target}");
        turn_of(&mut bt, 0);
        let hit = bt.act(1).unwrap();
        assert_eq!((hit.amount, bt.fighters[1].hp), (1, 49), "{target}: {hit:?}");
    }
    // The Wrath and Anger of God add their 10 or 20 on top of that 1 (485a8e).
    for (god, dmg) in [(Bonus::GodAnger, 11), (Bonus::GodStrike, 21)] {
        let smiter = bonus(40, god.clone(), UnitDef { initiative: 30, ..warrior(40, 60, 0) });
        let bt = with(vec![smiter, stone.clone(), ghost.clone()], &[(40, f(2))], &[(31, f(2)), (33, f(3))]);
        assert_eq!((bt.physical_damage(0, 1, ActionKind::Melee), bt.physical_damage(0, 2, ActionKind::Melee)), (dmg, dmg), "{god:?}");
    }
}

// --- the original's rules and slips, row by row of the spec's table ---------------------------

#[test]
fn row6_hostile_power_rounds_half_to_even() {
    let warded = UnitDef { protect_life: 50, hits: 100, ..warrior(120, 20, 0) };
    let bt = with(vec![warded], &[(15, b(1))], &[(120, f(0))]);
    // 5 × 0.5 = 2.5 → 2 and 15 × 0.5 = 7.5 → 8: Delphi's Round, not half up.
    assert_eq!([bt.hostile_power_of(0, 1, 5), bt.hostile_power_of(0, 1, 7), bt.hostile_power_of(0, 1, 15)], [2, 4, 8]);
}

#[test]
fn row7_a_strike_of_power_0_still_gets_god_anger_and_god_strike() {
    let warded = UnitDef { protect_life: 100, hits: 100, ..warrior(121, 20, 0) };
    let angry = bonus(122, Bonus::GodAnger, mage(122, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let struck = bonus(123, Bonus::GodStrike, mage(123, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let bt = with(vec![warded, angry, struck], &[(122, b(1)), (123, b(2)), (15, b(3))], &[(121, f(0))]);
    assert_eq!([bt.magic_strike(0, 3), bt.magic_strike(1, 3), bt.magic_strike(2, 3)], [10, 20, 0]);
}

#[test]
fn row14_an_undead_caster_gains_the_whole_drain() {
    let lich = UnitDef { nature: Nature::Undead, ..mage(124, 30, MagicSchool::Death, MagicDirection::ToEnemy) };
    let mut bt = with(vec![lich], &[(124, b(2)), (10, f(0))], &[(18, f(2)), (18, f(3))]);
    bt.fighters[0].hp = 10;
    bt.fighters[2].hp = 2;
    // The drain is (30 / 5) / 2 + 1 = 4: the target has only 2 to lose, the caster gains 4.
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, bt.fighters[2].hp, bt.fighters[0].hp), (2, 0, 14));
}

#[test]
fn row15_shots_never_heal_by_vampirism() {
    let leech = UnitDef { vampirism: 50, ..shooter(125, 20) };
    let mut bt = with(vec![leech], &[(125, b(2))], &[(18, f(2))]);
    bt.fighters[0].hp = 10;
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[0].hp, 10);
}

#[test]
fn row29_any_army_led_by_a_knight_type_unit_takes_80_percent() {
    // The enemy's first unit is of the Knight type (an AI lord): its army is protected too.
    let bt = battle(&[(10, f(2))], &[(1, f(2)), (18, f(3))]);
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 24);
    // A Knight-type unit further down the list does not count.
    let bt = battle(&[(10, f(2))], &[(18, f(3)), (1, f(2))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 30);
}

#[test]
fn row34_counter_blows_and_poison_are_not_damage_taken() {
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 100, ..warrior(126, 25, 0) });
    let mut bt = with(vec![chief], &[(10, f(2))], &[(126, f(2))]);
    let hit = bt.act(1).unwrap();
    assert_eq!(hit.counter, Some(20));
    assert_eq!((bt.fighters[0].lost, bt.fighters[1].lost), (0, 30), "the counter blow is not counted");
    let viper = bonus(127, Bonus::Poison, warrior(127, 30, 0));
    let mut bt = with(vec![viper], &[(127, f(2))], &[(18, f(2)), (18, f(3))]);
    bt.act(1).unwrap();
    let lost = bt.fighters[1].lost;
    to_round(&mut bt, 2);
    assert!(bt.fighters[1].hp < 200 - lost, "poisoned");
    assert_eq!(bt.fighters[1].lost, lost, "the poison's loss is not counted");
}

#[test]
fn row10_the_space_key_is_the_own_cell_one_action() {
    let healer = acts(128, 2, mage(128, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let mut bt = with_razdor(vec![healer], &[(128, b(2)), (10, f(2))], &[(18, f(2))]);
    turn_of(&mut bt, 0);
    bt.fighters[0].hp = 20;
    // A wounded friendly caster heals itself, one action.
    let hit = bt.own_cell().expect("a self-cast");
    assert_eq!((hit.target, hit.kind, bt.fighters[0].hp, bt.active(), bt.actions_left()), (0, ActionKind::Heal, 40, Some(0), 1));
    // Full and unhurt: it blesses itself; then blessed and full, the space only passes.
    bt.fighters[0].hp = 50;
    assert_eq!(bt.own_cell().map(|h| h.kind), Some(ActionKind::Bless));
    turn_of(&mut bt, 0);
    bt.fighters[0].blessed = true;
    assert_eq!(bt.own_cell(), None);
    assert_eq!((bt.active(), bt.actions_left()), (Some(0), 1), "one action passed, not the turn");
}

#[test]
fn row10_a_blessed_reserve_caster_passes_on_its_own_cell() {
    let c = razdor(content_with(vec![], Formation::VANILLA));
    let mut bt = battle_in(&c, &[(10, f(1)), (13, r(1)), (10, r(2))], &[(18, f(1))]);
    turn_of(&mut bt, 1);
    bt.fighters[1].blessed = true;
    bt.fighters[2].blessed = true;
    assert!(bt.options(1, 1).is_empty(), "its own cell is a pass");
    // Razdor fixes the original's bug (main only): the original blesses the other reserve
    // units again (4857fb has no test), here they are not targets until they are wounded.
    assert!(bt.options(1, 2).is_empty(), "no second blessing from the reserve");
    bt.fighters[2].hp = 30;
    assert_eq!(bt.options(1, 2), vec![ActionKind::Heal], "a wounded one is still healed");
}

#[test]
fn row2_a_death_mage_blesses_a_wounded_living_ally_once_a_turn() {
    // Razdor fixes the original's bug (the owner's decision, main only): the original offers a
    // wounded blessed ally (48555b) and, the Death heal being 0 on the living (485b3c), blesses
    // it again on every action (48a93c), the blessings adding up.
    let death = acts(44, 3, mage(44, 30, MagicSchool::Death, MagicDirection::ToAlly));
    let mut bt = with_razdor(vec![death], &[(44, b(2)), (10, f(2)), (16, f(3))], &[(18, f(2))]);
    turn_of(&mut bt, 0);
    bt.fighters[1].hp = 20;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Bless], "the first blessing of the turn");
    let hit = bt.act(1).unwrap();
    assert_eq!(hit.kind, ActionKind::Bless);
    let once = bt.fighters[1].mods;
    assert!(bt.options(0, 1).is_empty(), "blessed and nothing to heal: no action on it");
    assert!(!bt.targets(0).contains(&1));
    assert_eq!(bt.act(1).map(|h| h.kind), Err(ActionError::InvalidTarget));
    assert_eq!(bt.fighters[1].mods, once, "the blessing does not stack");
    // An Undead ally is healed by Death magic, so a blessed wounded one is still a target.
    bt.fighters[2].blessed = true;
    bt.fighters[2].hp = 20;
    assert_eq!(bt.options(0, 2), vec![ActionKind::Heal]);
    to_round(&mut bt, 2);
    assert_eq!(bt.options(0, 1), vec![ActionKind::Bless], "the next turn it can be blessed again");
}

#[test]
fn row2_the_battle_ais_never_bless_a_unit_twice_a_turn() {
    // A Death mage with actions to spare next to a wounded living ally, under each battle AI.
    let death = acts(44, 3, mage(44, 30, MagicSchool::Death, MagicDirection::ToAlly));
    // 0 the original's AI between AI armies, 1 normal, 2 improved; 3 the hero's auto-battle;
    // 4 «Максимум».
    for who in 0..5u8 {
        let mut bt = with_razdor(vec![death.clone()], &[(44, b(2)), (10, f(2))], &[(18, f(2))]);
        bt.ai_level = who.min(2);
        turn_of(&mut bt, 0);
        bt.fighters[1].hp = 20;
        assert!(bt.options(0, 1) == vec![ActionKind::Bless]);
        let mut blessings = 0;
        for _ in 0..3 {
            if bt.active() != Some(0) {
                break;
            }
            let step = match who {
                3 => bt.hero_auto_step(),
                4 => bt.max_step(MaxBudget::fixed(3, 300)),
                _ => bt.ai_step().or_else(|| {
                    bt.skip();
                    None
                }),
            };
            if let Some(Step::Act { hit, .. }) = step {
                blessings += i32::from(hit.kind == ActionKind::Bless && hit.target == 1);
            }
        }
        assert!(blessings <= 1, "player {who}: blessed {blessings} times");
    }
}

/// The original's rule with `bless_once` off (battle.md row 2; 48555b, 4857fb → 484b64, 48a93c): a
/// Death mage blesses a wounded living ally again (its heal is 0 there) and the blessings add up, and
/// a reserve caster tends a blessed reserve unit. The switch on (Razdor's) refuses both.
#[test]
fn bless_once_off_blesses_again_and_the_reserve_caster_tends_every_reserve_unit() {
    let death = acts(44, 3, mage(44, 30, MagicSchool::Death, MagicDirection::ToAlly));
    let mut bt = with(vec![death.clone()], &[(44, b(2)), (10, f(2)), (16, f(3))], &[(18, f(2))]);
    turn_of(&mut bt, 0);
    bt.fighters[1].hp = 20;
    assert_eq!(bt.act(1).map(|h| h.kind), Ok(ActionKind::Bless));
    let once = bt.fighters[1].mods;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Bless], "the original blesses the wounded ally again");
    assert_eq!(bt.act(1).map(|h| h.kind), Ok(ActionKind::Bless));
    assert_ne!(bt.fighters[1].mods, once, "the blessings add up");
    let mut bt = with_razdor(vec![death], &[(44, b(2)), (10, f(2)), (16, f(3))], &[(18, f(2))]);
    turn_of(&mut bt, 0);
    bt.fighters[1].hp = 20;
    assert_eq!(bt.act(1).map(|h| h.kind), Ok(ActionKind::Bless));
    assert!(bt.options(0, 1).is_empty(), "Razdor's rule: blessed and nothing to heal");

    let c = content_with(vec![], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(10, f(1)), (13, r(1)), (10, r(2))], &[(18, f(1))]);
    turn_of(&mut bt, 1);
    bt.fighters[1].blessed = true;
    bt.fighters[2].blessed = true;
    assert_eq!(bt.options(1, 2), vec![ActionKind::Bless], "the original tends every reserve unit, blessed or not");
    let c = razdor(content_with(vec![], Formation::VANILLA));
    let mut bt = battle_in(&c, &[(10, f(1)), (13, r(1)), (10, r(2))], &[(18, f(1))]);
    turn_of(&mut bt, 1);
    bt.fighters[1].blessed = true;
    bt.fighters[2].blessed = true;
    assert!(bt.options(1, 2).is_empty(), "Razdor's rule: no second blessing from the reserve");
}

/// Razdor's softlock guard (not the original; see `friendly_case`): with `bless_once` off, a wounded
/// reserve Elemental caster may keep casting on its own cell (0x485670), and an Elemental blessing
/// adds an action each time. Re-blessing an already blessed unit must not add one again, so the
/// caster's turn ends.
#[test]
fn a_wounded_reserve_elemental_caster_ends_its_turn_with_bless_once_off() {
    let caster = mage(60, 30, MagicSchool::Elemental, MagicDirection::ToAlly);
    let c = content_with(vec![caster], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(60, r(0))], &[(18, f(1))]);
    turn_of(&mut bt, 0);
    bt.fighters[0].hp = 10;
    let mut casts = 0;
    while bt.active() == Some(0) && casts < 60 {
        if bt.own_cell().is_none() {
            break;
        }
        casts += 1;
    }
    assert!(bt.active() != Some(0), "the caster's turn ended after {casts} casts");
    assert!(casts < 60, "the caster kept its actions");
}

/// The original's poison (battle.md row 50; 48b299–48b2bd): a poison takes hold on an Undead unit
/// with `undead_poison_immune` off, the default. The switch on spares the Undead.
#[test]
fn poison_takes_hold_on_the_undead_unless_the_switch_spares_them() {
    let viper = bonus(71, Bonus::Poison, warrior(71, 30, 0));
    let ghoul = UnitDef { nature: Nature::Undead, hits: 200, ..warrior(191, 1, 0) };
    let mut bt = with(vec![viper.clone(), ghoul.clone()], &[(71, f(1))], &[(191, f(1))]);
    turn_of(&mut bt, 0);
    bt.act(1).unwrap();
    assert!(bt.fighters[1].regen < 0, "the original poisons the Undead: {}", bt.fighters[1].regen);
    let mut bt = with_razdor(vec![viper, ghoul], &[(71, f(1))], &[(191, f(1))]);
    turn_of(&mut bt, 0);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].regen, 0, "Razdor's rule: no poison on the Undead");
}

#[test]
fn row2_a_life_caster_still_heals_a_wounded_blessed_unit() {
    let healer = acts(42, 3, mage(42, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let mut bt = with(vec![healer], &[(42, b(2)), (10, f(2))], &[(18, f(2))]);
    turn_of(&mut bt, 0);
    assert_eq!(bt.act(1).unwrap().kind, ActionKind::Bless);
    bt.fighters[1].hp = 20;
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.kind, hit.amount, bt.fighters[1].hp), (ActionKind::Heal, 20, 40));
    assert!(bt.fighters[1].blessed);
}

#[test]
fn row11_edge_columns_never_have_a_clear_front() {
    // A front-row shooter in the first column with nothing opposite still hits only c−1..c+1.
    let bt = battle(&[(11, f(0))], &[(18, f(3)), (18, b(2))]);
    assert!(bt.targets(0).is_empty());
    let bt = battle(&[(11, f(0))], &[(18, f(1)), (18, b(2))]);
    assert_eq!(bt.targets(0), vec![1]);
    // A front-row mage in the last column can never cast, even with the front opposite empty.
    let bt = battle(&[(12, f(5))], &[(18, f(1)), (18, b(2))]);
    assert!(bt.targets(0).is_empty());
    // One column in, the same front is clear.
    let bt = battle(&[(12, f(4)), (11, f(1))], &[(18, f(1)), (18, b(2))]);
    assert_eq!(bt.targets(0), vec![2, 3]);
    assert_eq!(bt.targets(1), vec![2], "the shooter in column 2 faces the enemy");
}

#[test]
fn row13_a_ghost_casts_with_any_power_whatever_its_direction() {
    let ghost = |id: u32, power: i32| bonus(id, Bonus::Ghost, mage(id, power, MagicSchool::Death, MagicDirection::ToAlly));
    let bt = with(vec![ghost(129, 30), ghost(130, 200), ghost(131, 300)], &[(129, r(2)), (130, f(3)), (131, b(3)), (10, f(0))], &[(18, f(2)), (18, b(2))]);
    assert_eq!(bt.options(0, 4), vec![ActionKind::Curse], "a ToAlly ghost casts from the reserve");
    assert!(bt.options(0, 5).is_empty(), "only the three front cells opposite");
    // The original's bug read the power's low byte as signed (200 failed); Razdor fixes it.
    assert_eq!(bt.options(1, 4), vec![ActionKind::Curse], "200");
    assert_eq!(bt.options(2, 4), vec![ActionKind::Curse], "300");
}

#[test]
fn row17_no_collapse_at_a_turn_start() {
    // A reserve unit that never acts (initiative 0) is never moved up: the collapse runs
    // after a death or the side's actor's last action, not when turns start.
    let c = content_with(vec![], Formation::VANILLA);
    let mut bt = prepared(&c, &[(11, r(1))], &[(18, f(1))], Team::Player);
    bt.fighters[0].base[Stat::Initiative] = -1; // 0 with the player's +1
    bt.begin();
    to_round(&mut bt, 3);
    assert_eq!(bt.fighters[0].slot, r(1));
}

#[test]
fn row20_a_collapse_carries_the_wide_rows_blocks_forward() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = battle_in(&c, &[(10, f(3)), (12, f(1))], &[(18, f(3)), (18, b(3)), (18, b(4))]);
    assert!(bt.is_open(Team::Player, b(0)) && bt.is_open(Team::Player, r(0)), "the player's grid has no blocks");
    assert!(!bt.is_open(Team::Enemy, b(0)) && !bt.is_open(Team::Enemy, r(4)));
    assert_eq!(bt.targets(1), vec![2, 3, 4], "the mage in column 2 sees a clear front");
    bt.fighters[2].hp = 30;
    turn_of(&mut bt, 0);
    assert!(bt.act(2).unwrap().killed);
    assert_eq!((bt.fighters[3].slot, bt.fighters[4].slot), (f(3), f(4)));
    // The back row's blocks are now the front row's, and the back row is all open.
    assert!(!bt.is_open(Team::Enemy, f(0)) && !bt.is_open(Team::Enemy, f(5)));
    assert!(bt.is_open(Team::Enemy, b(0)) && bt.is_open(Team::Enemy, b(5)));
    // A blocked cell is not empty: the front opposite column 2 is no longer clear.
    assert!(bt.targets(1).is_empty());
}

#[test]
fn row46_berserk_at_a_turn_start_reads_the_hp_before_the_poison() {
    let berserk = bonus(134, Bonus::Berserk, warrior(134, 30, 0));
    let mut bt = with(vec![berserk], &[(10, f(2))], &[(134, f(2))]);
    bt.fighters[1].hp = 25;
    bt.fighters[1].regen = -20;
    to_round(&mut bt, 2);
    // 30·75·25/50/100 = 11 from the 25 HP it had, then the poison takes 10.
    assert_eq!((bt.fighters[1].hp, bt.fighters[1].stats[Stat::AttackBlow]), (15, 41));
}

#[test]
fn row41_the_normal_ai_tests_the_kill_on_the_target_s_own_hp() {
    // The enemy (side 2) at the normal level tests HP ≤ dmg on the target itself. The
    // original's bug read its *own* unit with the target's list index (an empty record past
    // its list, so the 3rd bag looked killable whatever its HP); Razdor fixes it.
    let mut bt = battle(&[(18, f(1)), (18, f(2)), (18, f(3))], &[(10, f(2)), (18, b(2))]);
    turn_of(&mut bt, 3);
    let none = bt.ai_choice();
    assert_eq!(none, Some((2, ActionKind::Melee)), "no bag killable: the picker's column order");
    // A bag down to the blow's damage is killable, whatever the attacker's own HP.
    let dmg = bt.physical_damage(3, 0, ActionKind::Melee);
    bt.fighters[0].hp = dmg;
    assert_eq!(bt.ai_choice(), Some((0, ActionKind::Melee)), "the 1st bag is killable");
    bt.fighters[0].hp = dmg + 1;
    bt.fighters[3].hp = 30;
    assert_eq!(bt.ai_choice(), none, "its own HP no longer matter");
}

/// FINDINGS §27: in the original, past its own list the wrong-side read lands on the side's
/// buffer, so an off-screen battle's old records decided the kill test. Razdor fixes the
/// original's bug: the test reads the target's own HP, so the old records change nothing.
#[test]
fn row41_old_side_records_do_not_change_the_kill_test() {
    let killable = |old_hp: i32| {
        let mut bt = prepared(&content_with(vec![], Formation::WIDE), &[(18, f(1)), (18, f(2)), (18, f(3))], &[(10, f(2)), (18, b(2))], Team::Player);
        let mut old = [[0; RECORDS]; 2];
        old[1][2] = old_hp;
        bt.set_side_records(old);
        bt.begin();
        turn_of(&mut bt, 3);
        let hp = bt.fighters[2].hp;
        (bt.killable(3, 2, hp - 1), bt.killable(3, 2, hp), bt.stale_reads())
    };
    assert_eq!(killable(0), (false, true, vec![]), "the 3rd bag's own HP");
    assert_eq!(killable(500), (false, true, vec![]), "an old record of 500 HP alike");
}

#[test]
fn row39_the_shot_scores_halve_for_one_manevres_only_on_back_row_mages() {
    // A Manevres-1 bag (power 10: 11 × 20 × 1 = 220) against a Manevres-2 warrior of power 4
    // (5 × 20 × 2 = 200): the bag is no longer halved, so it is the better target.
    let pair = acts(139, 2, warrior(139, 4, 0));
    let c = content_with(vec![pair], Formation::WIDE);
    let mut bt = prepared(&c, &[(18, f(1)), (139, f(4))], &[(11, b(2)), (10, f(0))], Team::Player);
    bt.set_improved_ai(true);
    bt.begin();
    turn_of(&mut bt, 2);
    assert_eq!((bt.fighters[0].actions, bt.fighters[1].actions), (0, 0));
    assert_eq!(bt.ai_choice(), Some((0, ActionKind::Shot)));
}

#[test]
fn row40_a_warrior_by_role_never_retreats() {
    // AttackBlow 10 is not above AttackShot 10, but Counterblow makes it a warrior.
    let guard = bonus(135, Bonus::Counterblow, UnitDef { attack_shot: 10, ..acts(135, 2, warrior(135, 10, 0)) });
    let archer = acts(97, 2, shooter(97, 20));
    let mut bt = with(vec![guard, archer], &[(10, f(0))], &[(135, f(2)), (10, f(3)), (97, f(4))]);
    turn_of(&mut bt, 1);
    assert!(!matches!(bt.ai_step(), Some(Step::Move { .. })), "the guard stays");
    turn_of(&mut bt, 3);
    assert!(matches!(bt.ai_step(), Some(Step::Move { to, .. }) if to.row == Back), "the archer steps back");
}

#[test]
fn row42_life_scores_the_curse_on_both_defences() {
    let target = UnitDef { defence_blow: 10, defence_shot: 0, ..warrior(138, 30, 0) };
    let mut bt = with(vec![target], &[(15, b(1)), (10, f(0))], &[(138, f(2))]);
    bt.fighters[0].actions = 1;
    bt.fighters[2].actions = 1;
    // q = 30 / 3 = 10: min(DB 10, 10) + min(DS 0, 10): 3 × 10 + 1 = 31 (the original's bug
    // added DB again for the second term: 61); (DB + DS + power × actions) × 31 / 3.
    assert_eq!(bt.life_strike_score(0, 2), 40 * 31 / 3);
    // A cursed target V can kill: V = actions × P = 30, ×3.
    bt.fighters[2].cursed = true;
    bt.fighters[2].hp = 20;
    assert_eq!(bt.life_strike_score(0, 2), 40 * 30 * 3 / 3);
}

#[test]
fn row42_life_blesses_by_the_originals_rows() {
    // With enemy shooters a front-row ally is ×3 and a mage ×2.
    let support = mage(140, 20, MagicSchool::Death, MagicDirection::ToEnemy);
    let blocker = UnitDef { defence_blow: 5, defence_shot: 5, ..warrior(141, 30, 5) };
    let priest = mage(143, 20, MagicSchool::Life, MagicDirection::ToAll);
    let mut bt = with(vec![support, blocker, priest], &[(11, b(2)), (10, f(0))], &[(143, b(2)), (141, f(1)), (140, b(3))]);
    turn_of(&mut bt, 2);
    // The shooter is one of its hostile cells. Front warrior 30·100/30 = 100 → 300; back
    // mage 20·100/20 = 100 → 200.
    assert_eq!(bt.ai_choice(), Some((3, ActionKind::Bless)));
}

#[test]
fn row42a_hits_to_kill_is_one_too_many_on_an_exact_multiple() {
    let mut bt = battle(&[(11, b(2)), (10, f(1))], &[(18, f(1)), (10, f(2))]);
    assert_eq!(bt.hits_to_kill(1, 1), 200 / 30 + 1, "blows of 30 on the bag");
    assert_eq!(bt.hits_to_kill(0, 2), 50 / 15 + 1, "a shooter counts shots");
    assert_eq!(bt.hits_to_kill(1, 0), 0, "nobody there");
    bt.fighters[2].hp = 40;
    assert_eq!(bt.hits_to_kill(0, 1), 3, "40 / 20 + 1: one too many");
}

#[test]
fn row42a_elemental_strikes_when_a_slow_is_impossible() {
    // One action, the only target has already acted: no slow, but the strike still counts.
    let mut bt = battle(&[(10, f(2))], &[(12, b(2)), (18, f(0))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.fighters[0].actions, 0);
    assert_eq!(bt.ai_choice(), Some((0, ActionKind::Curse)));
}

#[test]
fn row42a_elemental_haste_is_worth_nothing_facing_no_enemy() {
    let sage = mage(136, 40, MagicSchool::Elemental, MagicDirection::ToAll);
    let fast = UnitDef { initiative: 20, ..warrior(137, 30, 0) };
    let mut bt = with(vec![sage, fast], &[(10, f(4))], &[(136, b(2)), (137, f(0)), (10, b(3))]);
    turn_of(&mut bt, 1);
    bt.fighters[2].actions = 1;
    // The fast front unit has nobody in front of it (S = 0): its haste is 0. The back-row
    // warrior's is round(1 × 30 × 10 / 11) = 27, below the strike's 30 on the player.
    assert_eq!(bt.ai_choice(), Some((0, ActionKind::Curse)));
    // Facing an enemy at c±1 it would need 2 hits (S = 2 ≥ L = 2): the full round(600 / 11).
    bt.fighters[0].slot = f(1);
    assert_eq!(bt.ai_choice(), Some((2, ActionKind::Bless)));
}

#[test]
fn row42b_a_nearly_dead_death_mage_passes_without_a_self_cast() {
    let warded = UnitDef { protect_death: 80, ..warrior(142, 30, 0) };
    let mut bt = with(vec![warded], &[(142, f(2))], &[(14, b(2)), (10, f(1))]);
    turn_of(&mut bt, 1);
    // Its best strike is 30 × 20% = 6 ≤ 30 / 5, with 10 HP of 50: its own cell, a pass.
    bt.fighters[1].hp = 10;
    assert_eq!(bt.ai_step(), Some(Step::Wait { actor: 1 }));
}

#[test]
fn row21_the_enemy_is_auto_arranged() {
    let c = content_with(vec![], Formation::WIDE);
    // Stored cells are ignored. Front values: the warrior HP 50 × (30 + 5 + 5) + 1 = 2001 ties
    // the bag's 200 × 10 + 1 and wins by list order; the shooter and the mage (non-warriors)
    // go to the back row, the bag (a warrior) to the front.
    let mut bt = prepared(&c, &[(10, f(2))], &[(11, r(2)), (10, r(3)), (12, b(1)), (18, b(4))], Team::Player);
    bt.auto_arrange(Team::Enemy);
    assert_eq!((bt.fighters[2].slot, bt.fighters[4].slot), (f(3), f(2)));
    let mut back = vec![bt.fighters[1].slot, bt.fighters[3].slot];
    back.sort_by_key(|s| s.col);
    assert_eq!(back, vec![b(2), b(3)]);
    assert_eq!(bt.fighters[0].slot, f(2), "the player keeps his formation");
}

#[test]
fn row21_a_full_back_row_sends_non_warriors_to_the_reserve_then_the_front() {
    let c = content_with(vec![], Formation::WIDE);
    let mut enemies = vec![(10, f(0))];
    enemies.extend((0..7).map(|k| (11, f(k % 6))));
    let mut bt = prepared(&c, &[(10, f(2))], &enemies, Team::Player);
    bt.auto_arrange(Team::Enemy);
    let slots: Vec<Slot> = bt.fighters[1..].iter().map(|f| f.slot).collect();
    // Four shooters fill the back row (the fifth try finds it full), then two take the
    // reserve and the last one the front.
    assert_eq!(slots, vec![f(3), b(3), b(2), b(4), b(1), r(3), r(2), f(2)]);
}

#[test]
fn row44_off_screen_both_sides_are_auto_arranged_with_the_wide_blocks() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(11, f(0)), (10, b(1))], &[(10, f(2))], Team::Player);
    bt.set_simulation();
    bt.auto_arrange(Team::Player);
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (b(3), f(3)));
    assert!(!bt.is_open(Team::Player, b(0)), "side 1 gets the blocks of an auto-arranged grid");
}

#[test]
fn row43_the_pre_simulation_predicts_each_sides_loss_for_the_pool() {
    let army = (vec![(10, f(2)), (11, b(2))], vec![(18, f(1)), (18, f(2)), (18, f(3)), (18, f(4))]);
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &army.0, &army.1, Team::Player);
    bt.begin();
    // The prediction is the loss of the same battle played out by the AI on both sides.
    let mut alone = prepared(&c, &army.0, &army.1, Team::Player);
    alone.skip_prediction();
    alone.auto_play_to_end();
    let lost = |b: &Battle, t: Team| b.fighters.iter().filter(|f| f.team == t).map(|f| f.lost as i64).sum::<i64>();
    let pred = bt.predicted_loss(Team::Player);
    assert!(pred > 0);
    assert_eq!((pred, bt.predicted_loss(Team::Enemy)), (lost(&alone, Team::Player), lost(&alone, Team::Enemy)));
    assert_eq!((bt.round, bt.active()), (1, Some(0)), "the battle itself has not started moving");
    // Nothing lost in the real battle: 3 × pred + E₀ div 20.
    win(&mut bt);
    assert_eq!(bt.pool(Team::Player), 3 * pred + 428 / 20);
}

#[test]
fn row43_the_largest_loss_in_one_turn_counts_in_the_pool() {
    let c = content_with(vec![], Formation::WIDE);
    let battle = || {
        let mut bt = prepared(&c, &[(10, f(2)), (11, b(2))], &[(18, f(1)), (18, f(2)), (18, f(3)), (18, f(4))], Team::Player);
        bt.begin();
        turn_of(&mut bt, 2);
        assert_eq!(bt.act(0).unwrap().amount, 5, "a bag hits the warrior: 10 − 5");
        bt
    };
    // pred·q + E₀ div 20 + the largest loss of a finished turn, with q = pred/lost at most 3.
    let mut bt = battle();
    let pred = bt.predicted_loss(Team::Player) as f64;
    to_round(&mut bt, 2);
    win(&mut bt);
    let q = (pred / 5.0).clamp(0.8, 3.0);
    assert_eq!(bt.pool(Team::Player), crate::rules::experience::round_half_even(pred * q + 21.0 + 5.0));
    // The turn in progress at the end is never folded in.
    let mut bt = battle();
    win(&mut bt);
    assert_eq!(bt.pool(Team::Player), crate::rules::experience::round_half_even(pred * q + 21.0));
}

#[test]
fn row38_ai_moves_follow_the_original() {
    // A front-row unit with nothing to do keeps its cell when it scores best: 2·4 for the
    // enemy opposite, against 2·3 one column off. It passes.
    let idle = acts(144, 1, warrior(144, 0, 0));
    let mut bt = with(vec![idle], &[(10, f(2))], &[(144, f(2)), (18, f(5))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_step(), Some(Step::Wait { actor: 1 }));
    // A pure warrior behind steps forward to the column with the most support: 3·|MP| + AS
    // of the own back-row unit there (3·30 beats 50).
    let gunner = UnitDef { attack_shot: 50, ..shooter(145, 50) };
    let mut bt = with(vec![gunner], &[(10, f(5))], &[(10, b(2)), (14, b(1)), (145, b(3)), (18, f(4))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 1, from: b(2), to: f(1) }));
}

#[test]
fn row38_a_reserve_unit_only_moves_even_a_ghost_that_could_cast() {
    let ghost = bonus(146, Bonus::Ghost, mage(146, 30, MagicSchool::Death, MagicDirection::ToEnemy));
    let mut bt = with(vec![ghost], &[(10, f(2))], &[(146, r(2)), (18, f(4))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.options(1, 0), vec![ActionKind::Curse], "it could cast from there");
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 1, from: r(2), to: b(2) }), "the nearest back-row cell");
}

#[test]
fn row9_a_reserve_caster_still_tends_a_noheal_marked_unit() {
    let c = content_with(vec![], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(10, f(1)), (13, r(1)), (10, r(2))], &[(18, f(1))]);
    cripple(&mut bt, 2);
    bt.fighters[2].hp = 20;
    assert_eq!(bt.options(1, 2), vec![ActionKind::Heal], "the mark is read only for rows 1 and 2");
    cripple(&mut bt, 0);
    bt.fighters[0].hp = 20;
    assert!(bt.options(1, 0).is_empty(), "the caster in the reserve tends only the reserve");
}

#[test]
fn row30_a_counter_blow_kill_has_no_on_kill_effects() {
    // The attacker carries DeathCurse: killed by a counter blow, it does not curse the
    // counter-striker (no 48a3f0 for it).
    let doomed = bonus(147, Bonus::DeathCurse, warrior(147, 30, 0));
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 100, ..warrior(126, 25, 0) });
    let mut bt = with(vec![doomed, chief], &[(147, f(2))], &[(126, f(2))]);
    bt.fighters[0].hp = 10;
    let hit = bt.act(1).unwrap();
    assert!(hit.actor_died);
    assert!(bt.fighters[1].alive(), "no curse from a counter blow kill");
}

/// `bt` with Razdor's experimental «Проклятие смерти при контрударе» on (backlog 1467).
fn with_counter_curse(mut bt: Battle) -> Battle {
    bt.content = Arc::new(bt.content.with_experimental(crate::rules::content::ExperimentalRules { death_curse_counter: true, ..Default::default() }));
    bt
}

#[test]
fn counter_curse_switch_on_takes_the_counterattacker_off_only_with_the_switch() {
    // The DeathCurse attacker (10 HP) is killed by the chief's counter blow. Off: the original,
    // the chief survives (row30). On: the chief dies too, its remaining HP counted in the
    // enemy side's damage taken (its blow's damage and the rest make its whole HP).
    let doomed = bonus(147, Bonus::DeathCurse, warrior(147, 30, 0));
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 100, ..warrior(126, 25, 0) });
    let setup = || {
        let mut bt = with(vec![doomed.clone(), chief.clone()], &[(147, f(2))], &[(126, f(2))]);
        bt.fighters[0].hp = 10;
        bt
    };
    let mut off = setup();
    let hit = off.act(1).unwrap();
    assert!(hit.actor_died && off.fighters[1].alive(), "the original: no curse on the counter");
    let mut on = with_counter_curse(setup());
    let chief_hp = on.fighters[1].hp;
    let hit = on.act(1).unwrap();
    assert!(hit.actor_died && !on.fighters[1].alive(), "the counter-striker dies by the curse");
    assert_eq!(on.fighters[1].lost, chief_hp, "its remaining HP is counted as lost");
    assert_eq!(on.turn_lost[Team::Enemy.index()], chief_hp as i64, "in its side's damage taken");
}

#[test]
fn counter_curse_switch_on_a_preventive_strike_takes_the_attacker_too() {
    // The preventive strike kills the DeathCurse attacker first (the same no-on-kill rule).
    let doomed = bonus(147, Bonus::DeathCurse, warrior(147, 30, 0));
    let guard = bonus(89, Bonus::PreventiveStrike, UnitDef { hits: 100, ..warrior(89, 25, 0) });
    let setup = || {
        let mut bt = with(vec![doomed.clone(), guard.clone()], &[(147, f(2))], &[(89, f(2))]);
        bt.fighters[0].hp = 10;
        bt
    };
    let mut off = setup();
    off.act(1).unwrap();
    assert!(!off.fighters[0].alive() && off.fighters[1].alive(), "off: the original");
    let mut on = with_counter_curse(setup());
    on.act(1).unwrap();
    assert!(!on.fighters[0].alive() && !on.fighters[1].alive(), "on: the guard dies too");
}

#[test]
fn counter_curse_switch_on_a_ghost_follows_its_conditional_curse() {
    // A Ghost (1 action) killed by a counter blow: its killer dies only below 30 Death protection,
    // as on a normal kill (row23).
    let ghost = bonus(147, Bonus::Ghost, warrior(147, 30, 0));
    for (protect, dies) in [(0, true), (30, false)] {
        let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 100, protect_death: protect, ..warrior(126, 25, 0) });
        let mut bt = with_counter_curse(with(vec![ghost.clone(), chief], &[(147, f(2))], &[(126, f(2))]));
        // A ghost takes 1 from a blow (row 28): at 1 HP the counter kills it.
        bt.fighters[0].hp = 1;
        let hit = bt.act(1).unwrap();
        assert!(hit.actor_died, "the ghost dies to the counter ({protect})");
        assert_eq!(!bt.fighters[1].alive(), dies, "Death protection {protect} against 30 × 1");
    }
}

#[test]
fn row30_the_attack_modifier_counts_on_an_attack_of_0() {
    // A Counterblow unit without AttackBlow answers with its attack modifier: 0 + 20 − 5.
    let archer = bonus(38, Bonus::Counterblow, UnitDef { hits: 300, ..shooter(38, 20) });
    let mut bt = with(vec![archer], &[(10, f(2))], &[(38, f(2))]);
    bt.fighters[1].mods.attack = 20;
    bt.refresh(1);
    assert_eq!(bt.physical_damage(1, 0, ActionKind::Melee), 15);
    // A blessing gives it the attack modifier too, though the hover shows none.
    let mut bt = with(vec![warrior(152, 0, 0)], &[(13, b(2)), (152, f(1))], &[(18, f(2))]);
    turn_of(&mut bt, 0);
    assert_eq!(bt.bless_buff(0, 1).attack, 0, "the hover hides it");
    let hit = bt.act(1).unwrap();
    assert_eq!(hit.kind, ActionKind::Bless);
    assert_eq!(bt.fighters[1].mods.attack, 3 * 20 / 24, "Life: +3P/(2·BlessNextSpell)");
}

#[test]
fn row36_surrender_is_a_byte() {
    // 256 is 0 in its byte: no surrender; −1 is 255: it surrenders and prays 255 mana.
    let monk = UnitDef { surrender: 256, ..warrior(148, 1, 0) };
    let nun = UnitDef { surrender: -1, ..warrior(149, 1, 0) };
    let mut bt = with(vec![monk, nun], &[(10, f(2))], &[(148, f(2)), (149, f(3))]);
    bt.act(1).unwrap();
    assert!(bt.end_reason().is_none(), "the 256 does not give up");
    let nun = UnitDef { surrender: -1, ..warrior(149, 1, 0) };
    let mut bt = with(vec![nun], &[(10, f(2))], &[(149, f(3))]);
    bt.pass();
    assert_eq!((bt.end_reason(), bt.surrender_mana(Team::Player)), (Some(EndReason::Surrender(Team::Enemy)), 255));
}

#[test]
fn a_caster_without_a_school_is_not_reduced_and_curses_for_nothing() {
    // No shipped unit is one; a Ghost with power and its school taken away here.
    let ghost = bonus(150, Bonus::Ghost, mage(150, 30, MagicSchool::Death, MagicDirection::ToEnemy));
    let warded = UnitDef { protect_life: 100, protect_death: 100, protect_elemental: 100, hits: 100, ..warrior(151, 20, 0) };
    let mut bt = with(vec![ghost, warded], &[(150, b(2)), (10, f(0))], &[(151, f(2))]);
    bt.fighters[0].base.magic = None;
    bt.refresh(0);
    assert_eq!(bt.magic_strike(0, 2), 30, "no protection, no nature table");
    turn_of(&mut bt, 0);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.kind, hit.buff), (ActionKind::Curse, Buff::default()));
    assert!(bt.fighters[2].cursed, "only the flag");
}

#[test]
fn row38_a_front_row_caster_with_nothing_to_do_tends_the_best_placed_ally() {
    // 489549 zeroes only the front cells of code 0: an ally's cell a friendly caster could
    // tend keeps its score, in any column. The Death mage scores no heal (a living ally) and
    // no blessing (a mage), so the moves decide: the ally facing the enemy (2·4) beats the
    // step to column 3 (2·3) and its own cell (2·2), and it is blessed.
    let priest = mage(150, 30, MagicSchool::Death, MagicDirection::ToAlly);
    let mut bt = with(vec![priest], &[(18, f(4))], &[(150, f(2)), (13, f(4))]);
    turn_of(&mut bt, 1);
    match bt.ai_step() {
        Some(Step::Act { actor: 1, hit }) => assert_eq!((hit.target, hit.kind), (2, ActionKind::Bless)),
        other => panic!("expected a blessing on the ally, got {other:?}"),
    }
}

#[test]
fn row40_with_no_cell_behind_the_retreat_takes_the_edge_rule() {
    // A shooter in the second column, another own unit in front, the enemy in the last front
    // column and the back row full: the retreat scores 1 on the first column's front cell
    // (4ed390 on), and as it is free and next to the unit, the unit steps there instead of
    // shooting.
    let archer = acts(151, 2, shooter(151, 20));
    let c = content_with(vec![archer], Formation::VANILLA);
    let mut bt = battle_in(&c, &[(18, f(3))], &[(151, f(1)), (18, f(2)), (18, b(0)), (18, b(1)), (18, b(2))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 1, from: f(1), to: f(0) }));
    // A free cell behind still wins (1000 against 1).
    let mut bt = battle_in(&c, &[(18, f(3))], &[(151, f(1)), (18, f(2)), (18, b(0)), (18, b(2))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_step(), Some(Step::Move { actor: 1, from: f(1), to: b(1) }));
    // With the edge cell taken by an ally it cannot tend, the action is spent for nothing.
    let mut bt = battle_in(&c, &[(18, f(3))], &[(151, f(1)), (18, f(2)), (18, f(0)), (18, b(0)), (18, b(1)), (18, b(2))]);
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_step(), Some(Step::Wait { actor: 1 }));
}

#[test]
fn row18_a_corpse_in_the_front_row_stops_the_start_fix() {
    // The fix reads the army's formation (4d2141), where the dead and the units sitting out
    // keep their cells: with one of them in front, the back row stays where it is.
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(11, b(2)), (11, b(3))], &[(18, f(2))], Team::Player);
    bt.set_bench(vec![f(2)]);
    bt.begin();
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (b(2), b(3)));
    // One behind does not count.
    let mut bt = prepared(&c, &[(11, b(2)), (11, b(3))], &[(18, f(2))], Team::Player);
    bt.set_bench(vec![r(2)]);
    bt.begin();
    assert_eq!((bt.fighters[0].slot, bt.fighters[1].slot), (f(2), f(3)));
}

#[test]
fn row26_the_turn_one_artillery_bonus_is_not_an_initiative_modifier() {
    // 484365 adds the +30 to the current initiative, not to the modifier: on turn 1 an
    // Artillery ally still passes the Elemental AI's haste test (modifier below 1).
    let gun = bonus(152, Bonus::Artillery, shooter(152, 20));
    let wind = UnitDef { initiative: 50, ..mage(153, 40, MagicSchool::Elemental, MagicDirection::ToAlly) };
    let mut bt = with(vec![gun, wind], &[(18, f(2))], &[(153, b(2)), (152, b(3))]);
    assert_eq!((bt.fighters[2].mods.initiative, bt.initiative(2)), (0, 40));
    turn_of(&mut bt, 1);
    assert_eq!(bt.ai_choice(), Some((2, ActionKind::Bless)), "the haste goes to the gun");
}

#[test]
fn row36_winning_with_only_surrendering_units_left_is_a_victory() {
    // The original's bug (48b6ba) tested every side that had units, whether the other was
    // gone or not, so a priest that killed the last enemy surrendered all the same: a
    // defeat. Razdor fixes it: with the other side gone nobody gives up.
    let priest = UnitDef { surrender: 20, ..warrior(154, 30, 0) };
    let mut bt = with(vec![priest], &[(154, f(2))], &[(18, f(2))]);
    bt.fighters[1].hp = 1;
    assert!(bt.act(1).unwrap().killed);
    assert_eq!((bt.outcome(), bt.end_reason()), (Outcome::Victory, Some(EndReason::Wiped)));
    assert_eq!(bt.surrender_mana(Team::Player), 0);
    // With the hero (Surrender 0) still standing it is a victory.
    let mut bt = with(vec![UnitDef { surrender: 20, ..warrior(154, 30, 0) }], &[(154, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.fighters[2].hp = 1;
    assert!(bt.act(2).unwrap().killed);
    assert_eq!((bt.outcome(), bt.end_reason()), (Outcome::Victory, Some(EndReason::Wiped)));
}

// --- community-patches.md, "Razdor now → original" ------------------------------------------

/// Starts this thread's patch globals afresh, as the exe file holds them.
fn fresh_globals() {
    patch_update(|g| *g = PatchGlobals::START);
}

#[test]
fn community_row1_2_the_splash_constants_and_the_malus_everywhere() {
    assert_eq!([5, 10, 25, 100, 7, 50].map(|x| splash_scale(x, SPLASH_SIDE)), [1, 3, 9, 39, 2, 19]);
    assert_eq!([5, 10, 7, 100].map(|x| splash_scale(x, SPLASH_MAIN)), [4, 8, 5, 80]);
    // The original's bug wrapped a negative attack (−1 × 40% ≈ +1.7e9); Razdor fixes it.
    assert_eq!([-1, -10, -100].map(|x| splash_scale(x, SPLASH_SIDE)), [0, -3, -39]);
    assert_eq!([-5, -100].map(|x| splash_scale(x, SPLASH_MAIN)), [-4, -80]);
    // Off screen, the malus counts in the AI's estimates as in the hits, but only heals and
    // blessings get follow-ups (their recording has no gate).
    let sweep = bonus(67, Bonus::Splash, warrior(67, 50, 0));
    let mut bt = with(vec![sweep.clone()], &[(67, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
    bt.set_simulation();
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 40);
    let medic = bonus(64, Bonus::Splash, mage(64, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let mut bt = with(vec![medic], &[(64, b(2)), (10, f(1)), (10, f(2)), (10, f(3))], &[(18, f(5))]);
    bt.set_simulation();
    for i in 1..4 {
        bt.fighters[i].hp = 10;
    }
    assert_eq!(bt.act(2).unwrap().splash, vec![(1, 7), (3, 7)]);
    // A Splash unit cursed below 0 attack strikes for 1, its follow-ups too (the original's
    // bug wrapped them to a killing blow).
    let mut bt = with(vec![sweep], &[(67, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
    bt.fighters[0].mods.attack = -60;
    bt.refresh(0);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, hit.splash), (1, vec![(1, 1), (3, 1)]));
}

#[test]
fn community_row3_each_follow_up_runs_the_whole_case_in_record_order() {
    let sweep = bonus(67, Bonus::Splash, UnitDef { hits: 300, ..warrior(67, 50, 0) });
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 300, ..warrior(126, 25, 0) });
    // Records: the primary at 2, its right neighbour, then its left one.
    let mut bt = with(vec![sweep.clone(), chief], &[(67, f(2))], &[(126, f(2)), (126, f(3)), (126, f(1))]);
    let hit = bt.act(1).unwrap();
    assert_eq!((hit.amount, hit.splash), (40, vec![(2, 19), (3, 19)]), "the lower record first");
    // The primary's and the first neighbour's counter blows are at 40% (25 → 9); the second
    // follow-up ends the splash before its counter, which is at full strength.
    assert_eq!(hit.counter, Some(9 + 9 + 25));
    assert_eq!(bt.fighters[0].hp, 300 - 43);
    // Preventive strikes: the primary's at full strength, both neighbours' at 40%.
    let guard = bonus(89, Bonus::PreventiveStrike, UnitDef { hits: 300, ..warrior(89, 25, 0) });
    let mut bt = with(vec![sweep.clone(), guard], &[(67, f(2))], &[(89, f(1)), (89, f(2)), (89, f(3))]);
    assert_eq!(bt.act(2).unwrap().counter, Some(25 + 9 + 9));
    // Vampirism on every follow-up.
    let leech = UnitDef { vampirism: 50, ..sweep };
    let mut bt = with(vec![leech], &[(67, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
    bt.fighters[0].hp = 10;
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[0].hp, 10 + 20 + 9 + 9);
}

#[test]
fn community_row4_a_splash_heal_reaches_a_crippled_neighbour() {
    let medic = bonus(64, Bonus::Splash, mage(64, 20, MagicSchool::Life, MagicDirection::ToAlly));
    let mut bt = with(vec![medic], &[(64, b(2)), (10, f(1)), (10, f(2)), (10, f(3))], &[(18, f(5))]);
    for i in 1..4 {
        bt.fighters[i].hp = 10;
    }
    cripple(&mut bt, 1);
    assert!(bt.options(0, 1).is_empty(), "no heal by a click");
    assert_eq!(bt.act(2).unwrap().splash, vec![(1, 7), (3, 7)]);
}

#[test]
fn community_row7_stun_takes_30_percent_of_the_current_initiative_with_the_turn_1_bonus() {
    let mace = bonus(75, Bonus::Stun, acts(75, 2, warrior(75, 30, 0)));
    let gun = bonus(24, Bonus::Artillery, UnitDef { hits: 300, ..shooter(24, 10) });
    let slow = UnitDef { initiative: 1, ..warrior(99, 1, 0) };
    let mut bt = with(vec![mace, gun, slow], &[(75, f(2)), (99, f(4))], &[(24, f(2))]);
    turn_of(&mut bt, 0);
    assert_eq!(bt.fighters[2].stats[Stat::Initiative], 40);
    bt.act(2).unwrap();
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[2].stats[Stat::Initiative], 40 - 12 - 12);
}

#[test]
fn community_row8_armor_breaker_keeps_x_minus_a_quarter_rounded_down() {
    let breaker = bonus(83, Bonus::ArmorBreaker, acts(83, 2, warrior(83, 30, 0)));
    let plate = UnitDef { hits: 300, defence_shot: 1, ..warrior(84, 1, 5) };
    let mut bt = with(vec![breaker, plate], &[(83, f(2))], &[(84, f(2))]);
    bt.act(1).unwrap();
    let s = |bt: &Battle| (bt.fighters[1].base[Stat::DefenceBlow], bt.fighters[1].base[Stat::DefenceShot]);
    assert_eq!(s(&bt), (4, 1), "5 → 4, 1 → 1");
    bt.act(1).unwrap();
    assert_eq!(s(&bt), (3, 1));
}

#[test]
fn community_row9_fate_gift_saves_from_a_neutralizing_blow() {
    let null = bonus(90, Bonus::Neutralize, warrior(90, 100, 0));
    let lucky = bonus(95, Bonus::FateGift, UnitDef { hits: 40, ..warrior(95, 20, 4) });
    let mut bt = with(vec![null, lucky], &[(90, f(2))], &[(95, f(2))]);
    let hit = bt.act(1).unwrap();
    assert!(!hit.killed);
    assert_eq!((bt.fighters[1].hp, bt.fighters[1].base.bonuses.len()), (48, 0));
}

#[test]
fn community_row10_the_mage_poison_tests_its_own_power_after_protection() {
    let warded = |id: u32, life: i32, death: i32| UnitDef { protect_life: life, protect_death: death, hits: 300, ..warrior(id, 1, 0) };
    let poison = |id: u32, p: i32, school: MagicSchool| bonus(id, Bonus::Poison, mage(id, p, school, MagicDirection::ToEnemy));
    let cases = [
        (poison(100, 16, MagicSchool::Life), warded(110, 0, 0), false), // 16 × 99 / 100 = 15
        (poison(101, 17, MagicSchool::Life), warded(111, 0, 0), true),
        (poison(102, 18, MagicSchool::Elemental), warded(112, 0, 0), false), // 18 × 99 / 114 = 15
        (poison(103, 19, MagicSchool::Elemental), warded(113, 0, 0), true),
        // Signed for every school: the original's bug divided Life and Elemental unsigned
        // (−30 came out huge and poisoned).
        (poison(104, 30, MagicSchool::Life), warded(114, 100, 0), false),
        (poison(105, 30, MagicSchool::Death), warded(115, 0, 100), false),
    ];
    for (caster, target, poisoned) in cases {
        let (c, t) = (caster.id, target.id);
        let mut bt = with(vec![caster, target.clone()], &[(c, b(2)), (10, f(5))], &[(t, f(2))]);
        // Above the cap on a unit's percent stats, as items or FateGift can make it.
        bt.fighters[2].base[Stat::ProtectLife] = target.protect_life;
        bt.fighters[2].base[Stat::ProtectDeath] = target.protect_death;
        bt.refresh(2);
        bt.act(2).unwrap();
        assert_eq!(bt.fighters[2].regen < 0, poisoned, "caster {c}");
    }
}

#[test]
fn community_row11_assault_reads_the_attackers_building_byte_and_initiative() {
    let sapper = bonus(78, Bonus::Assault, UnitDef { hits: 300, ..warrior(78, 20, 5) });
    let mut bt = with(vec![sapper, hammer()], &[(69, f(2))], &[(78, f(2))]);
    let mut seen = vec![];
    for (building, initiative) in [(0, 0), (0, -1), (0, 4095), (0, 4096), (5, 0), (128, 0)] {
        bt.set_building_defence(Team::Player, building);
        bt.fighters[0].mods.initiative = initiative;
        seen.push(bt.physical_damage(0, 1, ActionKind::Melee));
    }
    assert_eq!(seen, vec![95, 63, 95, 63, 63, 95]);
}

#[test]
fn community_row13_berserk_reads_the_hp_before_drying() {
    let dry = bonus(63, Bonus::Drying, mage(63, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let rage = bonus(61, Bonus::Berserk, UnitDef { hits: 100, ..warrior(61, 40, 0) });
    let mut bt = with(vec![dry, rage], &[(63, b(2)), (10, f(5))], &[(61, f(2))]);
    bt.act(2).unwrap();
    assert_eq!((bt.fighters[2].hp, bt.fighters[2].mods.attack), (92, 0), "no HP lost yet when Berserk is recomputed");
}

#[test]
fn community_row15_blood_thirst_counts_shot_and_spell_kills_but_not_a_saved_target() {
    let hunter = bonus(93, Bonus::BloodThrist, shooter(93, 30));
    let witch = bonus(94, Bonus::BloodThrist, mage(94, 30, MagicSchool::Death, MagicDirection::ToEnemy));
    let lucky = bonus(95, Bonus::FateGift, UnitDef { hits: 40, ..warrior(95, 20, 4) });
    let mut bt = with(vec![hunter, witch, lucky], &[(93, b(2)), (94, b(3)), (10, f(0))], &[(10, f(2)), (10, f(3)), (95, f(4))]);
    bt.fighters[3].hp = 1;
    assert!(bt.act(3).unwrap().killed);
    assert_eq!((bt.active(), bt.actions_left()), (Some(0), 1));
    bt.fighters[5].hp = 1;
    assert!(!bt.act(5).unwrap().killed, "fate saves it");
    assert_ne!(bt.active(), Some(0), "no action for a saved target");
    turn_of(&mut bt, 1);
    bt.fighters[4].hp = 1;
    bt.fighters[4].mods.defence = -1;
    bt.refresh(4);
    assert!(bt.act(4).unwrap().killed);
    assert_eq!((bt.active(), bt.actions_left()), (Some(1), 1), "a magic strike kill");
}

#[test]
fn community_row16_a_suicide_unit_waits_for_its_removal() {
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 30, 0));
    let mut bt = with(vec![bomber.clone()], &[(66, f(2)), (10, f(3))], &[(18, f(2)), (18, f(3))]);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, hit.actor_died), (30, true));
    let f0 = &bt.fighters[0];
    assert!(f0.suicided && f0.listed() && !f0.alive());
    assert_eq!((f0.regen, f0.base[Stat::Manevres], f0.actions), (-99, 0, 0));
    assert_eq!(bt.living(Team::Player).count(), 2, "still in its side's list");
    assert!(!bt.targets(2).contains(&0), "but no target");
    to_round(&mut bt, 2);
    assert!(!bt.fighters[0].listed(), "the regeneration tick removes it");
    // Alone, it keeps its side in the battle until then.
    let mut bt = with(vec![bomber.clone()], &[(66, f(2))], &[(18, f(2)), (18, f(3))]);
    bt.act(1).unwrap();
    assert_eq!(bt.outcome(), Outcome::Ongoing);
    to_round(&mut bt, 2);
    assert_eq!(bt.outcome(), Outcome::Defeat);
    // A counter blow removes it at once.
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 300, ..warrior(126, 25, 0) });
    let mut bt = with(vec![bomber.clone(), chief], &[(66, f(2)), (10, f(3))], &[(126, f(2))]);
    let hit = bt.act(2).unwrap();
    assert_eq!(hit.counter, Some(0));
    assert!(!bt.fighters[0].listed());
    // Its own vampirism gives it HP back, but it still waits off the field.
    let leech = UnitDef { vampirism: 50, ..bomber };
    let mut bt = with(vec![leech], &[(66, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.act(2).unwrap();
    assert_eq!((bt.fighters[0].hp, bt.fighters[0].suicided), (15, true));
    assert_eq!(bt.active(), Some(1));
    to_round(&mut bt, 2);
    assert!(!bt.fighters[0].listed(), "15 − 50");
}

#[test]
fn community_row17_18_the_drain_tables_are_per_type() {
    // An explicit floor gets no +25; a type without power of its own neither drains nor
    // floors, even with power from elsewhere.
    let lich = UnitDef { nature: Nature::Undead, min_magic_power: Some(5), ..mage(49, 30, MagicSchool::Death, MagicDirection::ToEnemy) };
    let squire = mage(57, 0, MagicSchool::Death, MagicDirection::ToEnemy);
    let mut bt = with(vec![lich, squire], &[(49, b(1)), (57, b(2))], &[(18, f(5))]);
    bt.fighters[1].power = 30;
    for turn in 2..=15 {
        to_round(&mut bt, turn);
    }
    assert_eq!((bt.fighters[0].power, bt.fighters[1].power), (5, 30));
}

// --- the original's drain block (0x484466–0x484683), for an exe without the Community patch --

/// A battle on the original's drain rule: the content's options set to `Old`.
fn old_rule(extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    let mut c = match Arc::try_unwrap(content_with(extra, Formation::WIDE)) {
        Ok(c) => c,
        Err(_) => unreachable!("freshly made"),
    };
    c.options.drain_rule = DrainRule::Old;
    battle_in(&Arc::new(c), player, enemies)
}

/// The power of a lone unit on turn 2, after its first drain.
fn old_power_on_turn_2(unit: UnitDef) -> i32 {
    let id = unit.id;
    let mut bt = old_rule(vec![unit], &[(id, b(1))], &[(18, f(5))]);
    to_round(&mut bt, 2);
    bt.fighters[0].power
}

#[test]
fn old_rule_drains_by_school_and_floors_by_nature() {
    use Nature::{Normal, Rogue, Undead};
    let life = |id, p| mage(id, p, MagicSchool::Life, MagicDirection::ToAlly);
    let elem = |id, p, n| UnitDef { nature: n, ..mage(id, p, MagicSchool::Elemental, MagicDirection::ToEnemy) };
    let death = |id, p, n| UnitDef { nature: n, ..mage(id, p, MagicSchool::Death, MagicDirection::ToEnemy) };
    let cases = [
        (life(70, 10), 15, "Life 10 − 2 is raised to the Life floor of 15"),
        (life(71, 30), 28, "Life above the floor drains by DecSpellLife"),
        (bonus(72, Bonus::Concentration, life(72, 20)), 22, "Concentration adds the drain"),
        (elem(73, 3, Undead), 0, "Elemental Undead below 0 goes to 0"),
        (elem(74, 3, Rogue), 0, "Elemental Rogue below 0 goes to 0"),
        (elem(75, 3, Normal), 15, "Elemental Normal below 0 goes to the floor of 15"),
        (elem(76, 0, Normal), 0, "no power, no drain and no floor"),
        (elem(77, 30, Normal), 25, "Elemental above the floor drains by DecSpellelemental"),
        (death(78, 20, Undead), 25, "Death Undead is raised to 25"),
        (death(79, 40, Undead), 38, "Death Undead above 25 drains"),
        (death(80, 1, Normal), 0, "Death Normal below 0 goes to 0"),
        (death(81, 30, Normal), 28, "Death Normal has no floor"),
    ];
    for (unit, want, what) in cases {
        assert_eq!(old_power_on_turn_2(unit), want, "{what}");
    }
    // A type with no school has its power set to 0 at load (units.rs), so the power is set
    // here: with no school the drain does nothing, not even the floors.
    let schoolless = UnitDef { magic: None, ..mage(82, 0, MagicSchool::Life, MagicDirection::ToAlly) };
    let mut bt = old_rule(vec![schoolless], &[(82, b(1))], &[(18, f(5))]);
    bt.fighters[0].power = 30;
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[0].power, 30, "no school: no change");
}

#[test]
fn old_rule_the_drain_starts_on_turn_2() {
    let unit = mage(83, 3, MagicSchool::Elemental, MagicDirection::ToEnemy);
    let mut bt = old_rule(vec![unit], &[(83, b(1))], &[(18, f(5))]);
    assert_eq!(bt.fighters[0].power, 3, "turn 1: no drain");
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[0].power, 15, "turn 2: 3 − 5 is raised to 15");
}

#[test]
fn community_row20_cripple_marks_stay_on_the_record_index() {
    let cripple = bonus(87, Bonus::NoHeal, acts(87, 2, warrior(87, 30, 0)));
    let mut bt = with(vec![cripple], &[(87, f(2))], &[(10, f(1)), (10, f(2)), (10, f(3))]);
    bt.act(2).unwrap();
    assert!(bt.crippled(2) && !bt.crippled(3));
    bt.fighters[1].hp = 0;
    bt.died(1);
    assert!(!bt.crippled(2), "it moved to the first record");
    assert!(bt.crippled(3), "the mark passed to the unit now in the second");
}

#[test]
fn community_row22_flock_sees_deaths_only_after_an_action_of_the_battle_on_screen() {
    // The player's poisoned unit dies at the turn-2 start, before the enemy wolf is
    // processed: the side blocks still say 2 against 2.
    let wolf = bonus(80, Bonus::Flock, warrior(80, 40, 0));
    let mut bt = with(vec![wolf.clone()], &[(18, f(0)), (18, f(1))], &[(80, f(0)), (18, f(1))]);
    bt.fighters[0].hp = 1;
    bt.fighters[0].regen = -20;
    to_round(&mut bt, 2);
    assert!(!bt.fighters[0].alive());
    assert_eq!(bt.fighters[2].mods.attack, 0);
    to_round(&mut bt, 3);
    assert_eq!(bt.fighters[2].mods.attack, 10);
    // An off-screen battle reads the blocks of the battle on screen.
    patch_update(|g| g.side_blocks = [5, 1]);
    let c = content_with(vec![wolf], Formation::WIDE);
    let mut bt = prepared(&c, &[(80, f(0))], &[(18, f(0)), (18, f(1))], Team::Player);
    bt.set_simulation();
    bt.begin();
    assert_eq!(bt.fighters[0].mods.attack, 10, "5 against 1 there, though it is 1 against 2 here");
    // A negative attack gives a negative quarter (the original's bug divided unsigned:
    // 42 949 671).
    let mut bt = prepared(&c, &[(80, f(0))], &[(18, f(0))], Team::Player);
    bt.set_simulation();
    bt.fighters[0].base[Stat::AttackBlow] = -4;
    bt.begin();
    assert_eq!(bt.fighters[0].mods.attack, -1);
}

#[test]
fn community_row23_hungers_counter_is_global_and_turn_1_only_looks() {
    fresh_globals();
    let hungry = bonus(60, Bonus::Hunger, warrior(60, 30, 0));
    let c = content_with(vec![hungry], Formation::WIDE);
    let mut bt = prepared(&c, &[(60, f(2))], &[(18, f(2)), (18, f(3))], Team::Player);
    bt.skip_prediction();
    bt.begin();
    assert_eq!(patch_globals().screen_living, 3);
    // An off-screen battle's removal stores the living count of the battle on screen.
    let mut sim = prepared(&c, &[(10, f(2))], &[(10, f(2))], Team::Player);
    sim.set_simulation();
    sim.begin();
    sim.fighters[1].hp = 1;
    sim.act(1).unwrap();
    assert_eq!(patch_globals().hunger_counter, 3, "not the simulation's own 1");
    bt.fighters[0].hp = 10;
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[0].hp, 10, "the counter equals the value seen: 3 = 3");
    patch_update(|g| g.hunger_counter = 7);
    to_round(&mut bt, 3);
    assert_eq!(bt.fighters[0].hp, 50, "any change, from any battle, heals");
    // On turn 1 it only looks.
    patch_update(|g| g.hunger_counter = 9);
    let mut bt = prepared(&c, &[(60, f(2))], &[(18, f(2))], Team::Player);
    bt.skip_prediction();
    bt.fighters[0].hp = 10;
    bt.begin();
    assert_eq!((bt.fighters[0].hp, patch_globals().hunger_seen), (10, 9));
}

#[test]
fn community_bleeding_with_a_negative_sum_bleeds_nothing_and_stays_with_its_unit() {
    // The original's bugs, fixed: a negative sum divided unsigned (42 949 672: a kill), and
    // the 12th player record's removal cleared the enemy's first bleeding.
    let knife = bonus(81, Bonus::Bleed, warrior(81, 30, 0));
    let mut bt = with(vec![knife.clone()], &[(81, f(2))], &[(18, f(2))]);
    bt.act(1).unwrap();
    bt.fighters[1].base[Stat::AttackBlow] = -1;
    let hp = bt.fighters[1].hp;
    bt.pass();
    assert_eq!(bt.fighters[1].hp, hp, "(−1) × 75 / 100 bleeds nothing");
    // Twelve player records; the 12th one's removal leaves the enemy's bleeding alone.
    let mut player = vec![(81, f(2))];
    player.extend((0..11).map(|k| (10, if k < 5 { b(k) } else { r(k - 5) })));
    let c = content_with(vec![knife], Formation::WIDE);
    let mut bt = battle_in(&c, &player, &[(18, f(2)), (18, f(3))]);
    bt.act(12).unwrap();
    assert_eq!(bt.fighters[12].bleed, 75);
    bt.fighters[11].hp = 0;
    bt.died(11);
    assert_eq!(bt.fighters[12].bleed, 75);
}

#[test]
fn community_evasion_is_a_byte_and_floors_at_1() {
    let slippery = |id: u32, e: i32| UnitDef { evasion: Some(e), hits: 300, ..warrior(id, 1, 0) };
    let bt = with(vec![slippery(96, 266), slippery(97, 150)], &[(10, f(2))], &[(96, f(2)), (97, f(3))]);
    assert_eq!(bt.physical_damage(0, 1, ActionKind::Melee), 27, "266 is 10: 30 × 90%");
    // Above 100 the original's bug divided unsigned (garbage); Razdor floors it at 1.
    assert_eq!(bt.physical_damage(0, 2, ActionKind::Melee), 1);
}

#[test]
fn community_a_strike_tests_its_damage_in_the_on_hit_block() {
    // Power 1 is no "> 1", but a Life strike doubles on the undead: 2 is. (Bleed shows it:
    // on main poison no longer takes hold on the Undead, the owner's decision.)
    let needle = bonus(98, Bonus::Bleed, mage(98, 1, MagicSchool::Life, MagicDirection::ToEnemy));
    let mut bt = with(vec![needle], &[(98, b(2)), (10, f(5))], &[(16, f(2))]);
    bt.fighters[2].mods.defence = -1;
    bt.refresh(2);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.kind, bt.fighters[2].bleed), (ActionKind::Strike, BLEED_PERCENT));
}

#[test]
fn community_eternal_gift_moves_the_turn_order_and_the_stun_only_from_the_next_turn() {
    // The turn order and Stun read the current initiative, set from the base at the turn
    // start: the blessing's +6 base initiative shows only on turn 2.
    let wind = bonus(46, Bonus::EternalGift, mage(46, 40, MagicSchool::Elemental, MagicDirection::ToAlly));
    let mut bt = with(vec![wind], &[(10, f(0)), (46, b(2))], &[(18, f(5))]);
    bt.skip();
    bt.act(0).unwrap();
    assert_eq!((bt.fighters[0].base[Stat::Initiative], bt.fighters[0].stats[Stat::Initiative]), (17, 11));
    let mace = bonus(75, Bonus::Stun, acts(75, 2, warrior(75, 30, 0)));
    let mut bt = with(vec![mace], &[(75, f(2))], &[(18, f(2))]);
    bt.fighters[1].base[Stat::Initiative] = 40;
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].mods.initiative, -3, "30% of 10, the turn start's value");
}

#[test]
fn community_eternal_gift_takes_a_negative_ab_and_not_the_as() {
    let saint = bonus(55, Bonus::EternalGift, mage(55, 40, MagicSchool::Death, MagicDirection::ToAlly));
    let mut bt = with(vec![saint], &[(10, f(0)), (55, b(2))], &[(18, f(5))]);
    bt.fighters[0].base[Stat::AttackBlow] = -5;
    bt.fighters[0].base[Stat::AttackShot] = 10;
    bt.refresh(0);
    bt.skip();
    let hit = bt.act_with(0, ActionKind::Bless).unwrap();
    assert!(hit.buff.attack > 0);
    let s = &bt.fighters[0].base;
    assert_eq!((s[Stat::AttackBlow], s[Stat::AttackShot]), (-5 + hit.buff.attack, 10), "AB ≠ 0, so AB");
}

#[test]
fn community_row21_the_ai_scores_a_manevres_0_target_with_the_wrapping_constant() {
    // Bags answer with 1 (def 100): (1 + 1) × 1.5 × 1 164 546 049 rounds to 3 493 638 147,
    // which is −801 329 149 in 32 bits. Damage 2 makes it more negative (never picked);
    // damage 3 wraps it to +1 890 979 849, above any normal score.
    for (atk, pick) in [(2, 2), (3, 0)] {
        let brute = warrior(97, atk, 100);
        let c = content_with(vec![brute], Formation::WIDE);
        let mut bt = prepared(&c, &[(18, f(1)), (18, f(2)), (18, f(3))], &[(97, f(2))], Team::Player);
        bt.begin();
        bt.fighters[0].base[Stat::Manevres] = 0;
        turn_of(&mut bt, 3);
        assert_eq!(bt.ai_choice(), Some((pick, ActionKind::Melee)), "attack {atk}");
    }
    assert_eq!(experience::round_half_even(2.0 * MANEVRES_0_FACTOR) as i32, -801_329_149);
    assert_eq!(experience::round_half_even(MANEVRES_0_FACTOR), 1_746_819_074, "r = 0: .5 to even");
}

/// The 2026-10-18 report: «Отряд нежити», a Heresiarch and a Necrolyte (Death casters, their
/// power drained to the Undead floor of 25) behind a Death Knight with DeathCurse; the
/// player's lone hero hit the knight once a turn so as not to kill it, and the Heresiarch
/// healed it back. On turn 24 of 25 the Heresiarch blessed instead, the knight stayed at
/// 69/105, and the hero's next blow killed it and the hero with it.
///
/// The original's AI heals here on every turn: its Death branch scores the code-9 cells of
/// undead and elemental allies by their wound (0x4891ee–0x489345) before it looks at
/// blessings (0x489345–0x48951b), and the AI (4864e0 on) never reads the turn counter.
/// The blessing was Razdor's «максимум» (a deviation, main only): on turn 24 its search
/// reaches the turn limit, where a hero who stops hitting wins, so every move loses against
/// the best reply and it kept the line with the most worth left: a healed knight would be
/// hit back to 24 HP for free, an unhealed one cannot be hit without the hero dying. Since
/// the owner's decision of 2026-10-19 (Razdor's rule, `MaxStakes`), a battle on the map
/// that is lost whatever Max does keeps the original's choice, so Max heals too; only a
/// quick fight («Свой бой») still weighs the lost lines by the worth left.
#[test]
fn report_death_casters_heal_the_knight_to_the_last_turn_and_max_too_on_the_map() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
    let mut c = Content::from_dt(&dt);
    c.formation = Formation::WIDE;
    let c = Arc::new(c);
    let names = ["Рыцарь", "Ересиарх", "Некролит", "Рыцарь смерти"];
    let Some(id) = names.iter().map(|n| c.unit_ids().find(|&u| c.unit(u).name == *n)).collect::<Option<Vec<_>>>() else {
        return;
    };
    let at_turn = |round: u32| {
        let hero = Unit::new(&c, id[0], f(3));
        let e: Vec<Unit> = [(1, b(3), 4), (2, b(2), 2), (3, f(3), 1)]
            .iter()
            .map(|&(k, slot, level)| {
                let mut u = Unit::new(&c, id[k], slot);
                u.level = level;
                u.hp = u.max_hp(&c);
                u
            })
            .collect();
        let squad = vec![(0usize, &hero)];
        let mut bt = Battle::new(c.clone(), &squad, &e, Team::Player);
        bt.begin();
        // The screenshot's hero and knight.
        let h = &mut bt.fighters[0].base;
        (h[Stat::Hits], h[Stat::AttackBlow], h[Stat::DefenceBlow], h[Stat::DefenceShot]) = (158, 96, 34, 29);
        (h[Stat::ProtectDeath], h[Stat::Initiative], h[Stat::Manevres]) = (37, 15, 2);
        h.bonuses.push(Bonus::DeathCurse);
        let k = &mut bt.fighters[3].base;
        (k[Stat::Hits], k[Stat::Initiative]) = (105, 13);
        k.bonuses.push(Bonus::DeathCurse);
        to_round(&mut bt, round);
        (bt.fighters[0].hp, bt.fighters[3].hp) = (140, 69);
        for i in 0..4 {
            bt.refresh(i);
        }
        turn_of(&mut bt, 1);
        assert_eq!(bt.fighters[1].power, 25, "the Undead Death floor");
        bt
    };
    for round in [20, 23, 24] {
        let bt = at_turn(round);
        assert_eq!(bt.plan(false), Some(Plan::Act(3, ActionKind::Heal)), "turn {round}: the original's AI heals");
    }
    // Max keeps the original's heal while the end is out of sight; on turn 24 it sees every
    // line lose to a hero who stops hitting, and on the map keeps the original's heal.
    let max = |round, stakes| {
        let mut bt = at_turn(round);
        assert_eq!(bt.max_stakes(), MaxStakes::Campaign, "a battle is the map's unless the custom battle says so");
        bt.set_max_stakes(stakes);
        bt.max_choice(MaxBudget::fixed(30, 200_000)).unwrap()
    };
    for stakes in [MaxStakes::Campaign, MaxStakes::Quick] {
        let r = max(23, stakes);
        assert_eq!(r.choice, r.original, "{stakes:?}: {r:?}");
    }
    let r = max(24, MaxStakes::Campaign);
    assert!(r.value < 0 && r.original_value < 0, "every move loses at the turn limit: {r:?}");
    assert_eq!(r.choice, r.original, "the map's battle keeps the heal: {r:?}");
    // A quick fight has no proven win here (the hero may just wait), so Max plays by its
    // normal score, as before the rule: the lost lines by the worth left, no heal.
    let r = max(24, MaxStakes::Quick);
    assert_ne!(r.choice, r.original, "{r:?}");
}

/// Max's choice in `bt` with `stakes`, and the battle after it.
fn max_with_stakes(bt: &Battle, stakes: MaxStakes) -> (MaxReport, Battle) {
    let mut b = bt.clone();
    b.set_max_stakes(stakes);
    let r = b.max_choice(MaxBudget::fixed(6, 20_000)).unwrap();
    b.play_max_move(r.choice);
    (r, b)
}

/// Razdor's rule for «Максимум» (the owner's decision, 2026-10-19; `MaxStakes`): a lone
/// DeathCurse warrior at 5 HP against Max's hammer (attack 100) and a plain warrior. Killing
/// it ends the battle and takes the killer with it. In a quick fight the hammer's blow now is
/// a win proven against every reply, the fastest one, so Max strikes and loses the hammer;
/// on the map it keeps the hammer (steps aside) and leaves the kill for later.
#[test]
fn max_sacrifices_a_unit_for_a_proven_win_only_in_a_quick_fight() {
    let curse = UnitDef { hits: 5, ..bonus(70, Bonus::DeathCurse, warrior(70, 1, 0)) };
    let mut bt = with(vec![curse, hammer()], &[(70, f(3))], &[(69, f(3)), (10, f(2))]);
    turn_of(&mut bt, 1);
    let (r, after) = max_with_stakes(&bt, MaxStakes::Quick);
    assert_eq!(r.choice.plan(), Some(Plan::Act(0, ActionKind::Melee)), "{r:?}");
    assert!(r.settled && r.depth == 1, "a win proven one action ahead: {r:?}");
    assert_eq!(after.outcome(), Outcome::Defeat, "the enemy (Max) wins at once");
    assert!(!after.fighters[1].alive(), "and the hammer dies by the curse");
    let (r, after) = max_with_stakes(&bt, MaxStakes::Campaign);
    assert_ne!(r.choice.plan(), Some(Plan::Act(0, ActionKind::Melee)), "{r:?}");
    assert!(after.fighters[1].alive() && after.outcome() == Outcome::Ongoing);
}

/// The same rule with no proven win: a second player unit (armour 20, 900 HP) keeps the
/// battle going past the forced-win search's reach, so the quick fight's Max plays as on the
/// map, and neither throws the hammer away on the cursed warrior (the original's AI would).
/// The HP is high enough because the player's steps into the hidden cells are gone (row 20),
/// which leaves the search a smaller tree and so a longer reach; at 300 HP it found the win.
#[test]
fn max_sacrifices_nothing_in_a_quick_fight_without_a_proven_win() {
    let curse = UnitDef { hits: 5, ..bonus(70, Bonus::DeathCurse, warrior(70, 1, 0)) };
    let tank = UnitDef { hits: 900, ..armour() };
    let mut bt = with(vec![curse, hammer(), tank], &[(70, f(3)), (84, f(4))], &[(69, f(3)), (10, f(2))]);
    turn_of(&mut bt, 2);
    let sacrifice = Some(Plan::Act(0, ActionKind::Melee));
    let (quick, qa) = max_with_stakes(&bt, MaxStakes::Quick);
    let (map, _) = max_with_stakes(&bt, MaxStakes::Campaign);
    assert_eq!(quick.original.plan(), sacrifice, "the original's AI kills the cursed warrior");
    assert!(!quick.settled, "no forced win found: {quick:?}");
    assert_eq!((quick.choice, quick.value), (map.choice, map.value), "{quick:?} {map:?}");
    assert_ne!(quick.choice.plan(), sacrifice, "{quick:?}");
    assert!(qa.fighters[2].alive() && qa.outcome() == Outcome::Ongoing);
}

// --- the older Community build (the Evolution Mod's exe, evolution-mod.md §1) -----------------

/// A battle on `build`'s rules: the content's options set to it.
fn on_build(build: Build, extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    let mut c = match Arc::try_unwrap(content_with(extra, Formation::WIDE)) {
        Ok(c) => c,
        Err(_) => unreachable!("freshly made"),
    };
    c.options.build = build;
    c.options.drain_rule = build.drain_rule();
    battle_in(&Arc::new(c), player, enemies)
}

/// [`on_build`] with the three beta mark-round options set to `rounds` (Amok, Taunt, Control).
fn on_build_rounds(build: Build, rounds: (i32, i32, i32), extra: Vec<UnitDef>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
    let mut c = match Arc::try_unwrap(content_with(extra, Formation::WIDE)) {
        Ok(c) => c,
        Err(_) => unreachable!("freshly made"),
    };
    c.options.build = build;
    c.options.drain_rule = build.drain_rule();
    (c.options.amok_rounds, c.options.taunt_rounds, c.options.control_rounds) = rounds;
    battle_in(&Arc::new(c), player, enemies)
}

const OLDER: Build = Build::OlderCommunity;
const TWELVE: Build = Build::Community12;
const BETA: Build = Build::CommunityBeta121;

#[test]
fn older_first_shot_is_a_flat_60_on_turn_1_with_or_without_building_defence() {
    // c26e95 (the turn-1 test and the 0x24 bonus byte), the 0x3c add; no building-defence term.
    // 1.2 gives 30, and 60 with building defence ≥ 10 (row40).
    let quick = || bonus(76, Bonus::FirstShot, UnitDef { initiative: 1, ..warrior(76, 10, 0) });
    // The enemy fights in a building of `defence` (set before the battle begins, as in_building).
    let start = |build: Build, defence: i32| {
        let mut c = match Arc::try_unwrap(content_with(vec![quick()], Formation::WIDE)) {
            Ok(c) => c,
            Err(_) => unreachable!("freshly made"),
        };
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        let c = Arc::new(c);
        let mut bt = prepared(&c, &[(10, f(0))], &[(76, f(0))], Team::Player);
        bt.set_building_defence(Team::Enemy, defence);
        bt.begin();
        bt.fighters[1].stats[Stat::Initiative]
    };
    assert_eq!(start(OLDER, 0), 61);
    assert_eq!(start(OLDER, 10), 61, "no building term on the older exe");
    assert_eq!(start(TWELVE, 0), 31, "1.2: +30 without building defence");
    assert_eq!(start(TWELVE, 10), 61, "1.2: +30 more with building defence ≥ 10");
}

#[test]
fn older_fortify_is_20_percent_of_defence_per_turn() {
    // c25a51: max(1, DB × 20 / 100) × min(turn − 1, 5); 1.2 has 25 (row36).
    let wall = bonus(68, Bonus::Fortify, UnitDef { hits: 3000, ..warrior(68, 1, 20) });
    let mut bt = on_build(OLDER, vec![wall, hammer()], &[(69, f(2)), (11, b(2))], &[(68, f(2))]);
    let mut seen = Vec::new();
    for round in 1..=7 {
        to_round(&mut bt, round);
        seen.push(bt.physical_damage(0, 2, ActionKind::Melee));
    }
    assert_eq!(seen, vec![80, 76, 72, 68, 64, 60, 60]);
}

#[test]
fn older_stun_takes_25_percent_on_a_blow_and_21_on_a_spell_and_nothing_on_a_shot() {
    // c27e93 (blow), c26e44 (magic); the shot path returns at 0x48b2cf. 1.2: 30% each.
    let hit = |build: Build, how: StunHit| {
        let stunner = bonus(75, Bonus::Stun, acts(75, 2, warrior(75, 30, 0)));
        let mut bt = on_build(build, vec![stunner], &[(75, f(0))], &[(18, f(0))]);
        bt.fighters[1].cur_initiative = 100;
        bt.stun(0, 1, how);
        bt.fighters[1].mods.initiative
    };
    assert_eq!([hit(OLDER, StunHit::Blow), hit(OLDER, StunHit::Magic), hit(OLDER, StunHit::Shot)], [-25, -21, 0]);
    assert_eq!([hit(TWELVE, StunHit::Blow), hit(TWELVE, StunHit::Magic), hit(TWELVE, StunHit::Shot)], [-30, -30, -30]);
}

#[test]
fn older_stun_blow_takes_25_percent_of_the_current_initiative_each_hit() {
    let mace = bonus(75, Bonus::Stun, acts(75, 2, warrior(75, 30, 0)));
    let mut bt = on_build(OLDER, vec![mace], &[(75, f(2))], &[(18, f(2))]);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 8, "10 − 25% of 10");
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 6, "the same 2 again");
    to_round(&mut bt, 2);
    assert_eq!(bt.fighters[1].stats[Stat::Initiative], 10);
}

#[test]
fn older_splash_takes_70_and_30_percent_with_the_multiply_high_constants() {
    // c270c6, c27320 …: 0xb3333333 and 0x4ccccccd, the same ⌊x·C / 2³²⌋ as 1.2's (§6).
    let splashy = bonus(86, Bonus::Splash, UnitDef { hits: 3000, ..warrior(86, 100, 0) });
    let target = UnitDef { hits: 3000, ..warrior(68, 1, 0) };
    let attacker = |build: Build| {
        let bt = on_build(build, vec![splashy.clone(), target.clone(), hammer()], &[(86, f(0))], &[(68, f(0))]);
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    assert_eq!(attacker(OLDER), 69, "100 × 0.7, one less than the exact 70");
    assert_eq!(attacker(TWELVE), 80, "100 × 0.8 (1.2)");
    let side = splash_factors(OLDER).1;
    assert_eq!([5, 10, 25, 100, 7, 50].map(|x| splash_scale(x, side)), [1, 3, 7, 30, 2, 15]);
    assert_eq!(splash_factors(OLDER), (0xB333_3333, 0x4CCC_CCCD));
}

#[test]
fn older_elemental_speed_steps_are_1_for_20_to_44_2_for_45_to_99_3_for_100_to_255() {
    // 483680. Everything else is 0, unlike 1.2 where 256 and up is 3.
    let steps = |b| [-5, 0, 19, 20, 44, 45, 99, 100, 255, 256].map(|p| actions_for(b, p, 0));
    assert_eq!(steps(OLDER), [0, 0, 0, 1, 1, 2, 2, 3, 3, 0]);
    assert_eq!(steps(TWELVE), [0, 0, 0, 1, 1, 2, 2, 3, 3, 3]);
}

#[test]
fn older_evasion_is_not_read_for_the_type() {
    // 0x485b26; the loader does not read Evasion (0x48f5ce).
    let dodger = UnitDef { evasion: Some(50), hits: 300, ..warrior(92, 1, 0) };
    let hit = |build: Build| {
        let bt = on_build(build, vec![dodger.clone(), hammer()], &[(69, f(0))], &[(92, f(0))]);
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    assert_eq!(hit(OLDER), 100);
    assert_eq!(hit(TWELVE), 50, "1.2: 100 × (100 − 50) / 100");
}

#[test]
fn older_piercing_ignores_poison_armor_ignore() {
    // 0x485992, 0x4859f4: PoisonArmorIgnore pierces in 1.2 only.
    let piercer = bonus(90, Bonus::PoisonArmorIgnore, warrior(90, 90, 0));
    let hit = |build: Build| {
        let bt = on_build(build, vec![piercer.clone(), armour()], &[(90, f(0))], &[(84, f(0))]);
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    assert_eq!(hit(OLDER), 70, "armour 20 stands");
    assert_eq!(hit(TWELVE), 90, "1.2: the defence counts 0");
}

#[test]
fn older_assault_takes_no_two_thirds() {
    // 0x485a78: the Assault test is 1.2's; the older exe has no hook there.
    let beast = bonus(91, Bonus::Assault, warrior(91, 1, 0));
    let hit = |build: Build| {
        let c = match Arc::try_unwrap(content_with(vec![beast.clone(), hammer()], Formation::WIDE)) {
            Ok(mut c) => {
                c.options.build = build;
                c.options.drain_rule = build.drain_rule();
                Arc::new(c)
            }
            Err(_) => unreachable!("freshly made"),
        };
        let mut bt = prepared(&c, &[(69, f(0))], &[(91, f(0))], Team::Player);
        bt.set_building_defence(Team::Player, 10);
        bt.begin();
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    assert_eq!(hit(OLDER), 100);
    assert_eq!(hit(TWELVE), 66, "1.2: 100 × 2 / 3");
}

#[test]
fn older_flying_is_not_in_the_build() {
    // 0x485554: a row-2 Flying warrior strikes the three front cells in 1.2 only.
    let bird = bonus(79, Bonus::Flying, warrior(79, 30, 0));
    let enemies = [(18, f(1)), (18, f(2)), (18, f(3)), (18, f(5)), (18, b(2))];
    let older = on_build(OLDER, vec![bird.clone()], &[(79, b(2)), (10, f(0))], &enemies);
    assert!(older.targets(0).is_empty());
    let twelve = on_build(TWELVE, vec![bird], &[(79, b(2)), (10, f(0))], &enemies);
    assert_eq!(twelve.targets(0), vec![2, 3, 4]);
}

#[test]
fn older_noheal_does_not_stop_a_heal_on_a_crippled_unit() {
    // 0x485669: the NoHeal target filter is 1.2's.
    let healer = |build: Build| {
        let mut bt = on_build(build, vec![], &[(13, b(2)), (10, f(0))], &[(18, f(0))]);
        bt.fighters[1].hp -= 5;
        cripple(&mut bt, 1);
        bt.options(0, 1)
    };
    assert!(healer(OLDER).contains(&ActionKind::Heal));
    assert!(!healer(TWELVE).contains(&ActionKind::Heal));
}

#[test]
fn older_bleed_and_noheal_marks_are_not_set_by_a_hit() {
    // The on-hit block (c291d1, c296bc, c29984): Bleed (0x489f62), NoHeal's marks.
    let hit = |build: Build, token: Bonus| {
        let mut bt = on_build(build, vec![bonus_of(93, token)], &[(93, f(0))], &[(18, f(0))]);
        bt.on_hit(0, 1, 10, false);
        (bt.fighters[1].bleed, bt.crippled(1))
    };
    assert_eq!(hit(OLDER, Bonus::Bleed), (0, false));
    assert_eq!(hit(TWELVE, Bonus::Bleed), (BLEED_PERCENT, false));
    assert_eq!(hit(OLDER, Bonus::NoHeal), (0, false));
    assert_eq!(hit(TWELVE, Bonus::NoHeal), (0, true));
}

#[test]
fn beta_bleed_takes_66_percent_of_the_largest_attack_not_the_sum() {
    // beta fix97: 0x4792048. max(AB, AS, MP) × 66% rounded, not the 1.2 sum × 75%.
    let knife = bonus(81, Bonus::Bleed, warrior(81, 30, 0));
    let bleed = |build: Build| {
        let mut bt = on_build(build, vec![knife.clone()], &[(81, f(2))], &[(18, f(2)), (18, f(3))]);
        bt.act(1).unwrap();
        let hp = bt.fighters[1].hp;
        bt.pass();
        hp - bt.fighters[1].hp
    };
    assert_eq!(bleed(TWELVE), 7, "1.2: (10 + 0 + 0) × 75 / 100");
    assert_eq!(bleed(BETA), 7, "beta: max(10, 0, 0) × 66 / 100 = 6.6 → 7");
    // The largest of the three, and rounding: 25 → 16.5 counts 17.
    let trio = |ab: i32, as_: i32, mp: i32| {
        let mut bt = on_build(BETA, vec![knife.clone()], &[(81, f(2))], &[(18, f(2)), (18, f(3))]);
        bt.act(1).unwrap();
        bt.fighters[1].base[Stat::AttackBlow] = ab;
        bt.fighters[1].base[Stat::AttackShot] = as_;
        bt.fighters[1].power = mp;
        bt.refresh(1);
        let hp = bt.fighters[1].hp;
        bt.pass();
        hp - bt.fighters[1].hp
    };
    assert_eq!(trio(10, 30, 5), 20, "the shot attack 30, not the sum 45");
    assert_eq!(trio(10, 5, 30), 20, "the magic power 30");
    assert_eq!(trio(25, 0, 0), 17, "25 × 66 / 100 = 16.5 → 17");
    // `bleed` is only a "bleeds" mark now: the number no longer drives the loss.
    let marked = |bleed: i32| {
        let mut bt = on_build(BETA, vec![knife.clone()], &[(81, f(2))], &[(18, f(2)), (18, f(3))]);
        bt.act(1).unwrap();
        bt.fighters[1].bleed = bleed;
        let hp = bt.fighters[1].hp;
        bt.pass();
        hp - bt.fighters[1].hp
    };
    assert_eq!(marked(75), 7, "the 1.2 75 does not cost more on the beta");
    // Never below 0: the three all negative.
    let mut bt = on_build(BETA, vec![knife], &[(81, f(2))], &[(18, f(2)), (18, f(3))]);
    bt.act(1).unwrap();
    bt.fighters[1].base[Stat::AttackBlow] = -30;
    bt.fighters[1].power = -40;
    bt.refresh(1);
    let hp = bt.fighters[1].hp;
    bt.pass();
    assert_eq!(bt.fighters[1].hp, hp, "a negative largest attack bleeds nothing");
}

#[test]
fn beta_armor_breaker_leaves_60_percent_of_each_defence() {
    // c292b7, c297a2, c29a6a: 1.2 takes a quarter, the beta 40%.
    let breaker = bonus(83, Bonus::ArmorBreaker, acts(83, 2, warrior(83, 30, 0)));
    let plate = UnitDef { hits: 300, defence_shot: 1, ..warrior(84, 1, 5) };
    let cut = |build: Build| {
        let mut bt = on_build(build, vec![breaker.clone(), plate.clone()], &[(83, f(2))], &[(84, f(2))]);
        bt.act(1).unwrap();
        let s = |bt: &Battle| (bt.fighters[1].base[Stat::DefenceBlow], bt.fighters[1].base[Stat::DefenceShot]);
        let after = s(&bt);
        bt.act(1).unwrap();
        (after, s(&bt))
    };
    assert_eq!(cut(TWELVE), ((4, 1), (3, 1)), "1.2: 5 → 4 → 3, 1 stays");
    assert_eq!(cut(BETA), ((3, 1), (2, 1)), "beta: 5 → 3 → 2, 1 stays");
    // Each defence d keeps d − d × 40 / 100, rounded down.
    let left = |d: i32| {
        let mut bt = on_build(BETA, vec![breaker.clone(), UnitDef { hits: 300, defence_shot: d, ..warrior(84, 1, d) }], &[(83, f(2))], &[(84, f(2))]);
        bt.on_hit(0, 1, 10, false);
        let f = &bt.fighters[1];
        (f.base[Stat::DefenceBlow], f.base[Stat::DefenceShot])
    };
    assert_eq!(left(20), (12, 12), "20 → 12");
    assert_eq!(left(7), (5, 5), "7 → 5");
    assert_eq!(left(1), (1, 1), "1 → 1");
}

// --- the Community Update beta 1.2.1's battle bonuses (part 1) ---------------------------------

#[test]
fn beta_vanguard_and_hold_line_raise_the_attack_and_the_defence() {
    // beta: 0x47901f0 (the neighbours), 0x47902a6 (the HoldLine row), 0x47901cc (the raise).
    let hold = bonus(20, Bonus::HoldLine, warrior(20, 10, 0));
    let vanguard = bonus(21, Bonus::Vanguard, warrior(21, 10, 0));
    let bastion = bonus(22, Bonus::Bastion, warrior(22, 10, 0));
    let plain = warrior(23, 10, 0);
    let back_hold = bonus(24, Bonus::HoldLine, warrior(24, 10, 0));
    let hit = |build: Build| {
        let bt = on_build(
            build,
            vec![hold.clone(), vanguard.clone(), hammer(), bastion.clone(), plain.clone(), back_hold.clone()],
            &[(20, f(0)), (21, f(1)), (69, f(2)), (22, f(3)), (23, f(4)), (24, b(1))],
            &[(18, f(5))],
        );
        // The hammer at column 2: the Vanguard beside it (+25), the Bastion beside it (+33)
        // and the HoldLine of its own front row (+25; the back row's gives nothing). The
        // warrior at column 4: the Bastion beside it (+33) and the front row's HoldLine (+25).
        (bt.physical_damage(2, 6, ActionKind::Melee), bt.physical_damage(4, 6, ActionKind::Melee))
    };
    assert_eq!(hit(BETA), (183, 15), "100 + 83% and 10 + 58%");
    assert_eq!(hit(TWELVE), (100, 10), "the raise is the beta's");
    // The defence rises the same way: the Vanguard beside the target (+25 on its 20).
    let guard = |build: Build| {
        let plate = warrior(77, 0, 20);
        let vanguard = bonus(78, Bonus::Vanguard, warrior(78, 10, 0));
        let bt = on_build(build, vec![plate, vanguard, hammer()], &[(69, f(2))], &[(77, f(1)), (78, f(2))]);
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    assert_eq!(guard(BETA), 75, "100 − (20 + 25%)");
    assert_eq!(guard(TWELVE), 80);
}

#[test]
fn beta_armor_breaker_takes_40_percent_of_the_raised_defence_per_blow() {
    // beta: 0x479009f, on the raised base, every blow the same (1.2's per-hit cut of the
    // base is 0xc292b7, the test above).
    let breaker = bonus(87, Bonus::ArmorBreaker, warrior(87, 135, 0));
    let plate = UnitDef { hits: 300, ..warrior(88, 1, 50) };
    let cut = |build: Build| {
        let bt = on_build(build, vec![breaker.clone(), plate.clone()], &[(87, f(2))], &[(88, f(2))]);
        (bt.physical_damage(0, 1, ActionKind::Melee), bt.physical_damage(0, 1, ActionKind::Melee))
    };
    assert_eq!(cut(BETA), (105, 105), "135 − 50 × 60%, every blow");
    assert_eq!(cut(TWELVE), (85, 85), "135 − 50");
}

#[test]
fn beta_armor_breaker_takes_its_40_percent_before_this_turns_defence_modifier() {
    // beta: 0x479009f on the raised base; the turn's modifier goes back on after (0x47901cc).
    let hit = |build: Build| {
        let breaker = bonus(87, Bonus::ArmorBreaker, warrior(87, 110, 0));
        let plate = warrior(88, 1, 20);
        let mut bt = on_build(build, vec![breaker, plate], &[(87, f(2))], &[(88, f(2))]);
        bt.fighters[1].mods.defence += 10;
        bt.refresh(1);
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    assert_eq!(hit(BETA), 88, "110 − (20 − 40% + 10)");
    assert_eq!(hit(TWELVE), 80, "110 − (20 + 10)");
}

#[test]
fn beta_blades_add_a_share_of_the_attack_past_the_protection() {
    // beta: 0x4790e64, after the whole calculation; HolyBlades takes 66 from an Undead
    // target (the nature byte == 1 test, 0x47a3f90).
    let hit = |build: Build, blade: Bonus, target: &UnitDef| {
        let blades = bonus(69, blade, hammer());
        let bt = on_build(build, vec![blades, target.clone()], &[(69, f(2))], &[(target.id, f(3))]);
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    let life = UnitDef { hits: 300, protect_life: 50, ..warrior(88, 1, 0) };
    let death = UnitDef { hits: 300, protect_death: 50, ..warrior(88, 1, 0) };
    let elemental = UnitDef { hits: 300, protect_elemental: 50, ..warrior(88, 1, 0) };
    let undead = UnitDef { nature: Nature::Undead, hits: 300, protect_life: 50, ..warrior(89, 1, 0) };
    assert_eq!(hit(BETA, Bonus::HolyBlades, &life), 116, "100 + 100 × 50 × 33 / 10000");
    assert_eq!(hit(BETA, Bonus::HolyBlades, &undead), 133, "100 + 100 × 50 × 66 / 10000");
    assert_eq!(hit(BETA, Bonus::DarkBlades, &death), 116);
    assert_eq!(hit(BETA, Bonus::ElementalBlades, &elemental), 116);
    assert_eq!(hit(TWELVE, Bonus::HolyBlades, &life), 100, "the blades are the beta's");
}

#[test]
fn beta_bastion_takes_two_thirds_in_a_building_of_ten() {
    // beta: 0x4790367, the Garrison's test and place; the doubling moved to the start
    // (0x479038a, the test below).
    let hit = |build: Build, unit: UnitDef, defence: i32| {
        let c = match Arc::try_unwrap(content_with(vec![unit.clone(), hammer()], Formation::WIDE)) {
            Ok(mut c) => {
                c.options.build = build;
                c.options.drain_rule = build.drain_rule();
                Arc::new(c)
            }
            Err(_) => unreachable!("freshly made"),
        };
        let mut bt = prepared(&c, &[(69, f(0))], &[(unit.id, f(0))], Team::Player);
        bt.set_building_defence(Team::Enemy, defence);
        bt.begin();
        bt.physical_damage(0, 1, ActionKind::Melee)
    };
    let bastion = || bonus(88, Bonus::Bastion, warrior(88, 1, 0));
    let plain = warrior(88, 1, 0);
    assert_eq!(hit(BETA, bastion(), 10), 60, "(100 − 10) × 2 / 3");
    assert_eq!(hit(BETA, bastion(), 9), 91, "below 10: no two thirds");
    assert_eq!(hit(BETA, plain, 10), 90, "no Bastion: no two thirds");
    assert_eq!(hit(TWELVE, bastion(), 10), 90, "the two thirds are the beta's");
}

#[test]
fn beta_vanguard_raises_the_cast_power_too() {
    // beta: 0x479010e, the neighbour part of the raise only, before the splash.
    let vanguard = bonus(97, Bonus::Vanguard, warrior(97, 10, 0));
    // The heal: the Life caster at column 1 with the Vanguard beside it (+25 on its 20).
    let heal = |build: Build| {
        let mut bt = on_build(build, vec![vanguard.clone()], &[(13, f(1)), (97, f(2)), (18, f(0))], &[(18, f(5))]);
        bt.fighters[2].hp -= 100;
        turn_of(&mut bt, 0);
        bt.act(2).unwrap();
        bt.fighters[2].hp
    };
    assert_eq!(heal(BETA), 125, "20 + 25% healed");
    assert_eq!(heal(TWELVE), 120);
    // The strike: the Death caster's power 30 raised by the Vanguard beside it (+25).
    let strike = |build: Build| {
        let bt = on_build(build, vec![vanguard.clone()], &[(14, f(1)), (97, f(2))], &[(18, f(5))]);
        bt.magic_strike(0, 2)
    };
    assert_eq!(strike(BETA), 37);
    assert_eq!(strike(TWELVE), 30);
}

#[test]
fn beta_bastion_doubles_once_at_the_start_not_every_turn() {
    // beta: 0x479038a (the start block of begin), 0xc26ed6 (no per-turn doubling).
    let wall = || UnitDef {
        bonus: Some(Bonus::Bastion),
        magic_power: 6,
        magic: Some(MagicSchool::Life),
        magic_direction: Some(MagicDirection::ToAlly),
        attack_blow: 10,
        attack_shot: 5,
        defence_blow: 4,
        defence_shot: 3,
        ..unit(30, "wall")
    };
    let stats = |build: Build, defence: i32| {
        let c = match Arc::try_unwrap(content_with(vec![wall()], Formation::WIDE)) {
            Ok(mut c) => {
                c.options.build = build;
                c.options.drain_rule = build.drain_rule();
                Arc::new(c)
            }
            Err(_) => unreachable!("freshly made"),
        };
        let mut bt = prepared(&c, &[(30, f(0))], &[(18, f(0))], Team::Player);
        bt.set_building_defence(Team::Player, defence);
        bt.begin();
        let f = &bt.fighters[0];
        let start = (
            f.base[Stat::AttackBlow],
            f.base[Stat::AttackShot],
            f.base[Stat::DefenceBlow],
            f.base[Stat::DefenceShot],
            f.power,
        );
        to_round(&mut bt, 2);
        (start, bt.fighters[0].base[Stat::AttackBlow])
    };
    // The start doubles AB, DB, DS and the power, not AS; the second round keeps it. (The
    // Life drain touches the power from round 2, so only the attack is read there.)
    assert_eq!(stats(BETA, 10), ((20, 5, 8, 6, 12), 20));
    assert_eq!(stats(TWELVE, 10), ((20, 10, 8, 6, 6), 40), "1.2 doubles every turn, the power not");
    assert_eq!(stats(BETA, 9), ((10, 5, 4, 3, 6), 10), "below 10: nothing doubles");
}

#[test]
fn beta_immunity_blocks_every_poison_and_ctr_poison_stops_at_minus_fifteen() {
    // beta: 0x4790590 (Immunity), 0x47905e1 (the CtrPoison stop at −15).
    let viper = bonus(71, Bonus::Poison, warrior(71, 30, 0));
    let cobra = bonus(72, Bonus::PoisonS, warrior(72, 30, 0));
    let witch = bonus(73, Bonus::Poison, mage(73, 30, MagicSchool::Life, MagicDirection::ToEnemy));
    let sting = bonus(85, Bonus::PoisonArmorIgnore, warrior(85, 30, 0));
    // The four poisons of the row-26 test, each landing on one Immunity target (98).
    let immune = bonus(98, Bonus::Immunity, UnitDef { hits: 300, ..warrior(98, 1, 0) });
    let poison = |build: Build| {
        let mut bt = on_build(
            build,
            vec![viper.clone(), cobra.clone(), witch.clone(), sting.clone(), immune.clone()],
            &[(71, f(1)), (72, f(2)), (73, b(1)), (85, f(3))],
            &[(98, f(1)), (98, f(2)), (98, f(3)), (98, f(4))],
        );
        for i in 4..8 {
            bt.act(i).unwrap();
        }
        [4, 5, 6, 7].map(|i| bt.fighters[i].regen)
    };
    assert_eq!(poison(BETA), [0, 0, 0, 0], "no poison takes hold on the Immunity");
    assert_eq!(poison(TWELVE), [-20, -25, -20, -10]);
    // CtrPoison: the beta's stops at −15 instead of stacking −20; the striker's own
    // Immunity blocks it on the beta only.
    let ctr = |build: Build, immune_striker: bool| {
        let toad = bonus(65, Bonus::CtrPoison, UnitDef { hits: 300, ..warrior(65, 1, 0) });
        let plain = acts(66, 2, warrior(66, 30, 0));
        let striker = if immune_striker { UnitDef { bonus: Some(Bonus::Immunity), ..plain } } else { plain };
        let mut bt = on_build(build, vec![toad, striker], &[(66, f(2)), (11, b(2))], &[(65, f(2))]);
        bt.act(2).unwrap();
        bt.act(2).unwrap();
        bt.fighters[0].regen
    };
    assert_eq!(ctr(TWELVE, false), -40, "stacks as before");
    assert_eq!(ctr(BETA, false), -15, "the beta's stop");
    assert_eq!(ctr(BETA, true), 0, "the striker's Immunity blocks it");
    assert_eq!(ctr(TWELVE, true), -40, "the Immunity is the beta's");
}

#[test]
fn beta_always_first_units_act_before_the_rest() {
    // beta: 0x47a4348, before the threshold scan; the key is the beta's own (the loader
    // test reads it).
    let fast = || UnitDef { always_first: true, ..warrior(70, 10, 0) };
    let fast2 = || UnitDef { always_first: true, ..warrior(71, 10, 0) };
    let order = |build: Build| {
        let high = UnitDef { initiative: 30, ..warrior(72, 10, 0) };
        let slow = UnitDef { initiative: 5, ..warrior(73, 10, 0) };
        let weak = UnitDef { initiative: 1, ..warrior(74, 10, 0) };
        let mut bt = on_build(
            build,
            vec![fast(), fast2(), high, slow, weak],
            &[(70, f(0)), (72, f(1)), (71, f(2)), (73, f(3))],
            &[(74, f(5))],
        );
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(bt.active().expect("someone acts"));
            bt.skip();
        }
        seen
    };
    // The two AlwaysFirst act first (the tie to the list order), then the initiative scan.
    assert_eq!(order(BETA), vec![0, 2, 1, 3, 4]);
    // TWELVE reads no AlwaysFirst: the highest initiative acts first.
    let high = UnitDef { initiative: 30, ..warrior(72, 10, 0) };
    let slow = UnitDef { initiative: 5, ..warrior(73, 10, 0) };
    let weak = UnitDef { initiative: 1, ..warrior(74, 10, 0) };
    let bt = on_build(
        TWELVE,
        vec![fast(), fast2(), high, slow, weak],
        &[(70, f(0)), (72, f(1)), (71, f(2)), (73, f(3))],
        &[(74, f(5))],
    );
    assert_eq!(bt.active(), Some(1));
}

// --- the Community Update beta 1.2.1's battle rules (part 2) -----------------------------------

#[test]
fn beta_eternal_gift_floors_a_cursed_base_attack_defence_and_initiative_at_zero() {
    // beta: 0x4791e9b. A Death curse of power 30: attack −(1 + 30/5) = −7 on the AB 5, defence
    // −30/10 = −3 on the DB and DS 2. An Elemental curse of power 30: initiative −(1 + 30/7)
    // = −5 on the 3. The EternalGift caster floors the five base values at 0; 1.2 lets them go.
    let gift = |id: u32, school: MagicSchool| bonus(id, Bonus::EternalGift, mage(id, 30, school, MagicDirection::ToEnemy));
    let cursed = |build: Build, school: MagicSchool, initiative: i32| {
        let target = UnitDef { initiative, attack_shot: 1, ..warrior(88, 5, 2) };
        let mut bt = on_build(build, vec![gift(87, school), target], &[(87, f(0))], &[(88, f(2))]);
        bt.magic_case(0, 1);
        let t = &bt.fighters[1].base;
        (t[Stat::AttackBlow], t[Stat::AttackShot], t[Stat::DefenceBlow], t[Stat::DefenceShot], t[Stat::Initiative])
    };
    assert_eq!(cursed(BETA, MagicSchool::Death, 10), (0, 1, 0, 0, 10), "−7 on 5 and −3 on 2 floor at 0");
    assert_eq!(cursed(TWELVE, MagicSchool::Death, 10), (-2, 1, -1, -1, 10));
    assert_eq!(cursed(BETA, MagicSchool::Elemental, 3), (5, 1, 2, 2, 0), "−5 on the initiative 3 floors");
    assert_eq!(cursed(TWELVE, MagicSchool::Elemental, 3), (5, 1, 2, 2, -2));
}

#[test]
fn beta_eternal_maneuvers_moves_the_base_manevres_for_good() {
    // beta: 0x4791826 (the bless adds), 0x4791845 (the curse takes, never below 1), on the
    // EternalGift + EternalManeuvers Elemental caster only. Its power 250 is 4 actions, capped
    // by MagicMoves (the key 0 counts 3): 4 with the key 5, 3 with the key 0.
    let caster = |mm: i32| {
        bonus(87, Bonus::EternalGift, UnitDef { eternal_maneuvers: true, magic_moves: mm, ..mage(87, 250, MagicSchool::Elemental, MagicDirection::ToAll) })
    };
    let moved = |build: Build, mm: i32, mane: i32, bless: bool| {
        let target = UnitDef { manevres: mane, ..warrior(88, 10, 0) };
        let mut bt = on_build(build, vec![caster(mm), target], &[(87, f(0))], &[(88, f(2))]);
        if bless {
            bt.friendly_case(0, 1);
        } else {
            bt.magic_case(0, 1);
        }
        bt.fighters[1].base[Stat::Manevres]
    };
    assert_eq!(moved(BETA, 5, 6, true), 10, "6 + 4");
    assert_eq!(moved(BETA, 5, 6, false), 2, "6 − 4");
    assert_eq!(moved(BETA, 0, 6, true), 9, "6 + 3, the key 0 counts 3");
    assert_eq!(moved(BETA, 0, 6, false), 3, "6 − 3");
    assert_eq!(moved(BETA, 5, 2, false), 1, "2 − 4 never below 1");
    assert_eq!(moved(TWELVE, 5, 6, true), 6, "1.2: the base stays");
    assert_eq!(moved(TWELVE, 5, 6, false), 6);
}

#[test]
fn beta_magic_moves_caps_the_elemental_actions() {
    // beta: 0x48b716b. The steps carry 1.2's 3 on to 4 (225–499), 5 (500–999) and 6 (1000+),
    // never above the caster type's MagicMoves; the key 0 counts 3. 1.2 stops at 3.
    let steps = |mm: i32| [-5, 19, 20, 44, 45, 99, 100, 224, 225, 499, 500, 999, 1000, 5000].map(|p| actions_for(BETA, p, mm));
    assert_eq!(steps(0), [0, 0, 1, 1, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3], "the key 0 caps at 3");
    assert_eq!(steps(6), [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6], "the whole ladder at no cap");
    assert_eq!(steps(5), [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 5, 5], "1000 is 6, capped to 5");
    assert_eq!(steps(2), [0, 0, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2], "100 is 3, capped to 2");
    // The battle reads the cap the same way: the power 250 caster with the key 2 gives 2
    // actions where 1.2 gives 3.
    let buff = |build: Build, mm: i32, bless: bool| {
        let caster = UnitDef { magic_moves: mm, ..mage(87, 250, MagicSchool::Elemental, MagicDirection::ToAll) };
        let bt = on_build(build, vec![caster, warrior(88, 10, 0)], &[(87, f(0))], &[(88, f(2))]);
        if bless {
            bt.bless_of(0, 1, 250).actions
        } else {
            bt.curse_of(0, 250).actions
        }
    };
    assert_eq!(buff(BETA, 2, true), 2);
    assert_eq!(buff(TWELVE, 2, true), 3, "1.2: 250 is 3, no cap");
    assert_eq!(buff(BETA, 2, false), -2);
    assert_eq!(buff(TWELVE, 2, false), -3);
    assert_eq!(buff(BETA, 0, true), 3, "the key 0 counts 3");
    assert_eq!(buff(BETA, 9, true), 4, "above 4 changes nothing at 250");
}

#[test]
fn beta_ghost_limit_caps_the_killing_curse() {
    // beta: 0x48b71e9. The ghost of 2 actions: 30 × 2 = 60, capped by GhostLimit 30 while the
    // key is above 0. The killer dies below the threshold; 1.2 and the beta's own 0 key read
    // the full 60. (The protections clamp at 99, so the tests stay below it.)
    let ghost = |limit: i32| bonus(32, Bonus::Ghost, UnitDef { hits: 1, manevres: 2, ghost_limit: limit, initiative: 1, ..warrior(32, 1, 0) });
    let threshold = |build: Build, limit: i32| {
        let bt = on_build(build, vec![ghost(limit)], &[(10, f(0))], &[(32, f(2))]);
        bt.ghost_curse_threshold(1)
    };
    assert_eq!(threshold(BETA, 30), 30, "min(30 × 2, 30)");
    assert_eq!(threshold(BETA, 0), 60, "the beta's own 0 key is no cap");
    assert_eq!(threshold(TWELVE, 30), 60, "1.2 reads no GhostLimit");
    let takes = |build: Build, limit: i32, prot: i32| {
        let killer = UnitDef { protect_death: prot, ..warrior(31, 30, 5) };
        let bt = on_build(build, vec![ghost(limit), killer], &[(31, f(3))], &[(32, f(2))]);
        bt.curse_takes(1, 0)
    };
    assert!(takes(BETA, 30, 29), "29 < 30");
    assert!(!takes(BETA, 30, 30), "30 reaches the cap");
    assert!(!takes(BETA, 30, 40), "40 is above the cap");
    assert!(takes(BETA, 0, 50), "50 < 60");
    assert!(!takes(BETA, 0, 60), "60 reaches 30 × 2");
    assert!(takes(TWELVE, 30, 40), "1.2: 40 < 60, the key is no cap");
}

/// A warrior of id `id` with bonus `b` (the battle tests' helper, by value).
fn bonus_of(id: u32, b: Bonus) -> UnitDef {
    bonus(id, b, warrior(id, 10, 0))
}

#[test]
fn older_fate_gift_does_not_save_on_a_hit() {
    // The on-hit FateGift (0x48a9f1…): 1.2 only.
    let hit = |build: Build| {
        let mut bt = on_build(build, vec![bonus_of(94, Bonus::FateGift)], &[(10, f(0))], &[(94, f(0))]);
        bt.fighters[1].hp = 0;
        bt.on_hit(0, 1, 10, false);
        bt.fighters[1].hp > 0
    };
    assert!(!hit(OLDER));
    assert!(hit(TWELVE));
}

#[test]
fn older_eternal_gift_changes_the_turn_modifiers_not_the_base() {
    // The EternalGift blessing and curse (c2a019…): 1.2 only.
    let caster = bonus_of(95, Bonus::EternalGift);
    let change = |build: Build| {
        let mut bt = on_build(build, vec![caster.clone()], &[(95, f(0))], &[(18, f(0))]);
        let base = bt.fighters[1].base[Stat::AttackBlow];
        bt.apply_buff(0, 1, Buff { attack: 5, ..Buff::default() });
        (bt.fighters[1].base[Stat::AttackBlow] - base, bt.fighters[1].mods.attack)
    };
    assert_eq!(change(OLDER), (0, 5));
    assert_eq!(change(TWELVE), (5, 0));
}

#[test]
fn older_preventive_strike_does_not_answer() {
    // 0x48b214, 0x48b2f6: 1.2 only.
    let guard = bonus(96, Bonus::PreventiveStrike, warrior(96, 50, 0));
    let hurt = |build: Build| {
        let mut bt = on_build(build, vec![guard.clone()], &[(10, f(0))], &[(96, f(0))]);
        let before = bt.fighters[0].hp;
        let mut counter = None;
        bt.preventive_strike(0, 1, ActionKind::Melee, &mut counter);
        before - bt.fighters[0].hp
    };
    assert_eq!(hurt(OLDER), 0);
    assert!(hurt(TWELVE) > 0);
}

#[test]
fn older_tokens_it_lacks_are_no_bonus_and_the_rest_stay() {
    // The older token table stops before these (c27df8): the feature tests above hold
    // whatever the data says.
    for b in [Bonus::Assault, Bonus::EternalGift, Bonus::FateGift, Bonus::Flying, Bonus::NoHeal, Bonus::PreventiveStrike] {
        assert!(!OLDER.has_bonus(&b), "{b:?}");
        assert!(TWELVE.has_bonus(&b), "{b:?}");
    }
    for b in [Bonus::Bleed, Bonus::Splash, Bonus::Fortify, Bonus::Stun, Bonus::PoisonArmorIgnore, Bonus::Caster] {
        assert!(OLDER.has_bonus(&b), "{b:?}");
    }
}

// ------------------------------------------------------------------------------------------
// `god` (the cheat console): the player's fighters take no damage from anything and never die
// from the enemy or from an effect. A player's report showed units losing HP with it on.
// ------------------------------------------------------------------------------------------

/// A player's fighter that lost HP or died under `god`, with the step that did it.
struct GodLeak {
    /// Groups the same leak: the actor's unit, bonuses and the first new log line (digits out).
    key: String,
    text: String,
}

/// Plays `bt` (built, not begun) to its end with the AI on both sides and `god` on. Returns the
/// first step at which a player's fighter lost HP or died. A surrender sets its side's units
/// down as the rules end the battle by it (not damage, like a wipe-out), so those are skipped.
fn god_leak(mut bt: Battle) -> Option<GodLeak> {
    bt.god = true;
    bt.begin();
    for _ in 0..20_000 {
        if bt.outcome() != Outcome::Ongoing {
            return None;
        }
        let before: Vec<(usize, i32, bool)> = (0..bt.fighters.len())
            .filter(|&i| bt.fighters[i].team == Team::Player)
            .map(|i| (i, bt.fighters[i].hp, bt.fighters[i].alive()))
            .collect();
        let (log_from, actor) = (bt.log.len(), bt.active());
        if bt.ai_step().is_none() {
            bt.skip();
        }
        for &(i, hp, alive) in &before {
            let f = &bt.fighters[i];
            if !f.surrendered && (f.hp < hp || (alive && !f.alive())) {
                let new: Vec<String> = bt.log[log_from..].to_vec();
                let head: String = new.first().map(|l| l.chars().filter(|c| !c.is_ascii_digit()).collect()).unwrap_or_default();
                let who = actor.map_or_else(
                    || "nobody (a pass)".to_string(),
                    |a| {
                        let g = &bt.fighters[a];
                        format!("{} (unit {:?}, {:?}, bonuses {:?})", g.name, g.unit, g.team, g.base.bonuses)
                    },
                );
                let key = format!("{who} | {head}");
                let text = format!("{} went from {hp} to {} HP, by {who}; log: {}", f.name, f.hp, new.join(" / "));
                return Some(GodLeak { key, text });
            }
        }
    }
    Some(GodLeak { key: "never ends".into(), text: "the battle never ends".into() })
}

fn record_god_leak(leaks: &mut std::collections::BTreeMap<String, String>, leak: Option<GodLeak>) {
    if let Some(l) = leak {
        leaks.entry(l.key).or_insert(l.text);
    }
}

/// Asserts that no battle leaked, listing one example per distinct leak.
fn assert_no_god_leaks(leaks: &std::collections::BTreeMap<String, String>, battles: usize) {
    let all: Vec<&str> = leaks.values().map(String::as_str).collect();
    assert!(leaks.is_empty(), "{} distinct leak(s) in {battles} battles with god on:\n{}", leaks.len(), all.join("\n"));
}

/// The synthetic player army: a −10% vampirism (an item's, 48b3d4) on one unit and a Suicide
/// unit, so the rules that take HP from a player's own fighter are run too.
fn god_player_army(extra: &mut Vec<UnitDef>) -> Vec<(u32, Slot)> {
    extra.push(UnitDef { vampirism: -10, ..warrior(19, 30, 5) });
    extra.push(bonus(20, Bonus::Suicide, warrior(20, 30, 5)));
    vec![(10, f(0)), (11, b(0)), (13, f(1)), (14, b(1)), (16, f(2)), (19, f(3)), (20, f(4)), (1, b(3))]
}

/// Every battle bonus on the enemy's side against the god army: the bonus's own unit (warrior,
/// shooter, Death or Life mage) with two more enemies, both attackers, in a garrison or not.
#[test]
fn god_takes_no_damage_from_anything_on_synthetic_content() {
    let mut leaks = std::collections::BTreeMap::new();
    let mut battles = 0;
    let bases = [
        warrior(0, 60, 0),
        shooter(0, 40),
        mage(0, 40, MagicSchool::Death, MagicDirection::ToEnemy),
        mage(0, 40, MagicSchool::Life, MagicDirection::ToAlly),
    ];
    for (k, bonus_kind) in Bonus::known().enumerate() {
        for (j, base) in bases.iter().enumerate() {
            for attacker in Team::BOTH {
                for defence in [0, 10] {
                    let id = 100 + (k * 4 + j) as u32;
                    let mut extra = vec![bonus(id, bonus_kind.clone(), base.clone()), warrior(30, 30, 5), mage(33, 30, MagicSchool::Elemental, MagicDirection::ToEnemy)];
                    let player = god_player_army(&mut extra);
                    let c = content_with(extra, Formation::WIDE);
                    let enemies = [(id, f(0)), (30, f(1)), (33, b(0))];
                    let mut bt = prepared(&c, &player, &enemies, attacker);
                    bt.set_building_defence(Team::Enemy, defence);
                    battles += 1;
                    record_god_leak(&mut leaks, god_leak(bt));
                }
            }
        }
    }
    assert!(battles > 400, "the synthetic sweep ran {battles} battles");
    assert_no_god_leaks(&leaks, battles);
}

/// Every unit of the real install as an enemy (groups of six, both formations, three seeds),
/// against a mixed player army of ten, with an item's vampirism and a Suicide unit in it.
#[test]
fn god_takes_no_damage_from_anything() {
    let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) else { return };
    let dt = crate::dt::install::DtInstall::load(std::path::Path::new(&dir)).expect("install loads");
    let mut leaks = std::collections::BTreeMap::new();
    let mut battles = 0;
    for formation in [Formation::WIDE, Formation::VANILLA] {
        let mut c = Content::from_dt(&dt);
        c.formation = formation;
        let c = Arc::new(c);
        let all: Vec<UnitId> = c.unit_ids().collect();
        let n = all.len();
        for seed in 0..3 {
            let rot = seed * 7 % n;
            let ids: Vec<UnitId> = all[rot..].iter().chain(all[..rot].iter()).copied().collect();
            for (group, chunk) in ids.chunks(6).enumerate() {
                let picks: Vec<UnitId> = (0..10).map(|i| all[(seed * 11 + i * 13 + group * 5) % n]).collect();
                let army = |picks: &[UnitId]| -> Vec<Unit> {
                    let mut taken = Vec::new();
                    picks
                        .iter()
                        .map(|&id| {
                            let s = Stats::of_level(&c, id, 1);
                            let slot = c.formation.free_slot(&taken, s.preferred_row()).unwrap();
                            taken.push(slot);
                            Unit::new(&c, id, slot)
                        })
                        .collect()
                };
                let (p, e) = (army(&picks), army(chunk));
                let squad: Vec<_> = p.iter().enumerate().collect();
                let attacker = if group % 2 == 1 { Team::Enemy } else { Team::Player };
                let mut bt = Battle::new(c.clone(), &squad, &e, attacker);
                // An item's −10% vampirism on the first player unit, a Suicide bonus on the third.
                bt.fighters[0].base[Stat::Vampirizm] = -10;
                bt.refresh(0);
                bt.fighters[2].base.bonuses.push(Bonus::Suicide);
                bt.refresh(2);
                if group % 3 == 2 {
                    bt.set_building_defence(Team::Enemy, 10);
                }
                battles += 1;
                record_god_leak(&mut leaks, god_leak(bt));
            }
        }
    }
    assert!(battles > 100, "the install sweep ran {battles} battles");
    assert_no_god_leaks(&leaks, battles);
}

/// `god`: an item's negative vampirism takes no HP from a player's striker (the loss of the
/// drain goes the way of every loss under the cheat); the enemy is hit all the same.
#[test]
fn god_keeps_a_players_hp_under_negative_vampirism() {
    let drinker = UnitDef { vampirism: -10, hits: 50, ..warrior(60, 50, 0) };
    for (god, hp) in [(false, 25), (true, 30)] {
        let mut bt = with(vec![drinker.clone()], &[(60, f(2))], &[(18, f(2))]);
        bt.god = god;
        bt.fighters[0].hp = 30;
        let hit = bt.act(1).unwrap();
        assert_eq!(hit.amount, 50, "god {god}");
        assert_eq!(bt.fighters[0].hp, hp, "god {god}");
    }
}

/// `god`: a player's Suicide unit keeps its life when it strikes (it gives no life and is not
/// set down); without the cheat it does give it (c2633c).
#[test]
fn god_keeps_a_players_suicide_unit_alive() {
    let kamikaze = bonus(62, Bonus::Suicide, warrior(62, 50, 0));
    for god in [false, true] {
        let mut bt = with(vec![kamikaze.clone()], &[(62, f(2))], &[(18, f(2))]);
        bt.god = god;
        let hit = bt.act(1).unwrap();
        assert_eq!(hit.amount, 50, "god {god}");
        let f0 = &bt.fighters[0];
        assert_eq!((f0.alive(), f0.suicided), (god, !god), "god {god}");
    }
}

/// A language changed while a battle is on the screen: its fighters take the new names, and its
/// content (the rules' copy, formation and all) keeps everything else.
#[test]
fn a_battle_on_screen_takes_a_language_change_in_its_names() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = battle_in(&c, &[(10, f(0))], &[(11, b(0))]);
    let formation = bt.content().formation;
    let mut renamed = bt.content().clone();
    for u in &mut renamed.units {
        u.name = format!("{} (ru)", u.name);
    }
    bt.retitle(Arc::new(renamed));
    assert!(bt.fighters.iter().all(|f| f.name.ends_with(" (ru)")), "the fighters' names follow");
    assert!(bt.content().units.iter().all(|u| u.name.ends_with(" (ru)")));
    assert_eq!(bt.content().formation, formation);
    assert!(bt.fighters.iter().all(|f| f.alive()), "the fight itself is untouched");
}

// --- Razdor's deployment («Рестарт», backlog 1607) ---------------------------------

#[test]
fn a_deployment_records_the_cells_the_army_was_moved_to_before_the_first_action() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2)), (11, b(2))], &[(18, f(2))], Team::Player);
    assert!(bt.deployed().is_empty(), "nothing recorded before the battle begins");
    bt.move_card(b(2), f(2)).unwrap();
    bt.begin();
    assert_eq!(bt.deployed(), &[(0, b(2)), (1, f(2))], "the cells the cards were moved to");
}

#[test]
fn a_deployment_refuses_a_cell_held_by_a_unit_that_sits_out() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2)), (11, b(2)), (11, b(3))], &[(18, f(2))], Team::Player);
    bt.set_bench(vec![b(3)]);
    assert_eq!(bt.move_card(f(2), b(3)), Err(ActionError::InvalidTarget), "the bench does not move");
    assert_eq!(bt.fighters[0].slot, f(2), "the card did not move");
    bt.move_card(f(2), f(3)).unwrap();
    assert_eq!(bt.fighters[0].slot, f(3), "a free cell is fine");
}

#[test]
fn the_first_action_begins_a_deployed_battle_once() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2))], &[(18, f(2))], Team::Player);
    bt.start_play();
    assert!(!bt.is_deploying());
    bt.start_play();
    assert!(!bt.is_deploying(), "a second action changes nothing");
    assert_eq!(bt.move_card(f(2), f(3)), Err(ActionError::NotDeploying));
}

// --- «Не участвует в этом бою» (the owner's decision of 2026-11-15) ----------------

#[test]
fn a_unit_sitting_out_the_deployment_is_no_fighter_and_its_cell_is_bench() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2)), (11, b(2)), (11, f(3))], &[(18, f(2))], Team::Player);
    assert!(!bt.sit_out(0, true), "the hero never sits out");
    assert!(bt.sit_out(1, true));
    assert!(!bt.sit_out(1, true), "a unit already out is refused");
    assert_eq!(bt.sitting().iter().map(|x| x.squad_index).collect::<Vec<_>>(), vec![Some(1)]);
    assert!(!bt.fighters.iter().any(|x| x.squad_index == Some(1)), "not in the fight");
    assert_eq!(bt.move_card(f(3), b(2)), Err(ActionError::InvalidTarget), "its cell holds nobody");
    assert_eq!(bt.move_card(f(3), f(1)), Ok(()), "the others move as before");
}

#[test]
fn sitting_out_and_fighting_again_leaves_the_battle_as_it_was() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2)), (11, b(2)), (11, f(3))], &[(18, f(2))], Team::Player);
    let cells = |bt: &Battle| bt.fighters.iter().map(|x| (x.squad_index, x.slot, x.team == Team::Player)).collect::<Vec<_>>();
    let before = cells(&bt);
    let bench = bt.bench.clone();
    assert!(bt.sit_out(1, true));
    assert!(bt.sit_out(1, false), "it fights again");
    assert_eq!(cells(&bt), before, "the same records in the same order");
    assert_eq!(bt.bench, bench, "its cell is free again");
    assert!(bt.sitting().is_empty());
    assert!(!bt.sit_out(1, false), "it is not out");
}

#[test]
fn a_unit_sitting_out_keeps_its_shown_cell_and_earns_no_xp() {
    let c = content_with(vec![], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(2)), (11, b(2)), (11, b(3))], &[(18, f(2))], Team::Player);
    assert!(bt.sit_out(2, true));
    bt.begin();
    assert!(bt.deployed().contains(&(2, b(3))), "the cell it was shown in: {:?}", bt.deployed());
    assert!(bt.player_xp().iter().all(|a| bt.fighters[a.fighter].squad_index != Some(2)), "no XP for a unit out");
}

#[test]
fn a_unit_sitting_out_counts_as_somebody_in_the_front_row_fix() {
    let c = content_with(vec![], Formation::WIDE);
    // The hero stands in the back row; the only front unit sits out.
    let mut out = prepared(&c, &[(10, b(1)), (11, f(2))], &[(18, f(2))], Team::Player);
    assert!(out.sit_out(1, true));
    out.begin();
    assert_eq!(out.fighters[0].slot, b(1), "its cell is bench: the back row does not come forward");
    // Control: with nobody in the front row at all (no unit there, not even a bench cell), the back row comes forward.
    let mut none = prepared(&c, &[(10, b(1))], &[(18, f(2))], Team::Player);
    none.begin();
    assert_eq!(none.fighters[0].slot, f(1), "the start fix moves the back row forward");
}

// --- plain roles (lab only, `Config::OrigPlain`) -------------------------------------------

/// The enemy's battle AI role after `begin`, with the plain roles on `plain` or not at all.
fn enemy_ai_role(plain: Option<Team>) -> AiRole {
    let c = content_with(vec![bonus(90, Bonus::GodStrike, shooter(90, 20))], Formation::WIDE);
    let mut bt = prepared(&c, &[(10, f(1))], &[(90, f(1))], Team::Player);
    if let Some(team) = plain {
        bt.use_plain_roles(team);
    }
    bt.begin();
    bt.fighters.iter().find(|f| f.team == Team::Enemy).expect("an enemy").ai_role
}

#[test]
fn plain_roles_flip_a_god_strike_shooter_after_begin() {
    // With its GodStrike add the shooter is a warrior to the battle AI; without the add it
    // shoots, so the plain side's roles differ after `begin`.
    assert_eq!(enemy_ai_role(None), AiRole::Warrior);
    assert_eq!(enemy_ai_role(Some(Team::Enemy)), AiRole::Shooter);
}

#[test]
fn plain_roles_on_the_other_side_leave_the_roles_alone() {
    assert_eq!(enemy_ai_role(Some(Team::Player)), AiRole::Warrior);
}

// --- the Community Update beta 1.2.1's battle rules (part 3) -----------------------------------

#[test]
fn beta_enchants_curse_the_target_after_a_physical_hit() {
    // beta: 0x4790fe6. The power is half of the attacker's base attack, through the target's
    // protection of the enchant's school, then the curse's numbers (5, 10, 7): a blow 30 gives
    // 15 — Life defence −(15/3 + 1) = −6 and attack −15/10 = −1, Death attack −(1 + 15/5) = −4
    // and defence −15/10 = −1, Elemental initiative −(1 + 15/7) = −3. Life protection 50 takes
    // 15 to 8: defence −(8/3 + 1) = −3, attack −8/10 = 0. A shot 20 gives 10: defence −4,
    // attack −1. An attack 1 gives the power 0, nothing. 1.2 reads no enchant.
    let struck = |build: Build, attacker: UnitDef, target: UnitDef, kind: ActionKind| {
        let mut bt = on_build(build, vec![attacker, target], &[(87, f(0))], &[(88, f(2))]);
        if kind == ActionKind::Shot {
            bt.shot_case(0, 1, &mut None);
        } else {
            bt.melee_case(0, 1, kind, &mut None);
        }
        let m = &bt.fighters[1].mods;
        (m.attack, m.defence, m.initiative)
    };
    let life = || bonus(87, Bonus::LifeEnchant, warrior(87, 30, 0));
    let bag = || UnitDef { hits: 300, ..warrior(88, 1, 20) };
    assert_eq!(struck(BETA, life(), bag(), ActionKind::Melee), (-1, -6, 0), "the Life enchant");
    assert_eq!(struck(BETA, life(), bag(), ActionKind::LongStrike), (-1, -6, 0), "the long strike is a blow");
    assert_eq!(struck(BETA, bonus(87, Bonus::DeathEnchant, warrior(87, 30, 0)), bag(), ActionKind::Melee), (-4, -1, 0), "the Death enchant");
    assert_eq!(struck(BETA, bonus(87, Bonus::ElementalEnchant, warrior(87, 30, 0)), bag(), ActionKind::Melee), (0, 0, -3), "the Elemental enchant");
    assert_eq!(struck(BETA, life(), UnitDef { hits: 300, protect_life: 50, ..warrior(88, 1, 20) }, ActionKind::Melee), (0, -3, 0), "the protection takes 15 to 8");
    assert_eq!(struck(BETA, bonus(87, Bonus::LifeEnchant, shooter(87, 20)), bag(), ActionKind::Shot), (-1, -4, 0), "the shot's power is half of the AS");
    assert_eq!(struck(BETA, bonus(87, Bonus::LifeEnchant, warrior(87, 1, 0)), bag(), ActionKind::Melee), (0, 0, 0), "the power 0 is nothing");
    assert_eq!(struck(TWELVE, life(), bag(), ActionKind::Melee), (0, 0, 0), "1.2: no enchant");
    assert_eq!(struck(TWELVE, bonus(87, Bonus::LifeEnchant, shooter(87, 20)), bag(), ActionKind::Shot), (0, 0, 0));
}

#[test]
fn beta_life_debt_sends_a_hit_to_the_debt_settled_at_the_units_regeneration() {
    // beta: 0x4791461, 0x4791504. A hit on a `LifeDebt` unit goes to the debt instead of the
    // HP: the owed percent is min(999, (100 × debt + max/2) / max), integer, and the
    // regeneration drops by the rise; the damage counters stay as for a normal hit. At the
    // unit's own regeneration the owed percent returns to the regeneration, the debt comes due
    // — round(maxHP × regen / 100) rounded half away from zero, minus the debt — and clears;
    // a unit at 0 or less dies as by poison. 1.2 reads no LifeDebt.
    let fight = |build: Build, attacker: UnitDef, target: UnitDef| {
        let mut bt = on_build(build, vec![attacker, target], &[(87, f(0))], &[(88, f(2))]);
        bt.melee_case(0, 1, ActionKind::Melee, &mut None);
        let f = &bt.fighters[1];
        let hit = (f.hp, f.debt, f.owed, f.regen, f.lost);
        to_round(&mut bt, 2);
        let f = &bt.fighters[1];
        (hit, (f.hp, f.debt, f.owed, f.regen), f.alive())
    };
    // A 100 blow on a 300 HP unit of regen 10: the debt 100 owes (10000 + 150) / 300 = 33,
    // the HP stays, the regen drops to −23, the counters take the 100. At the regeneration
    // the 33 returns, the debt's 30 comes due: 300 × 10 / 100 = 30 − 100 = −70, the HP 230.
    let big = || bonus(88, Bonus::LifeDebt, UnitDef { hits: 300, regen: 10, ..warrior(88, 1, 0) });
    assert_eq!(
        fight(BETA, warrior(87, 100, 0), big()),
        ((300, 100, 33, -23, 100), (230, 0, 0, 10), true),
        "the debt settles at the regeneration"
    );
    assert_eq!(
        fight(TWELVE, warrior(87, 100, 0), big()),
        ((200, 0, 0, 10, 100), (230, 0, 0, 10), true),
        "1.2: the hit takes the HP"
    );
    // Rounding away from zero: a 30 blow on a 50 HP unit of regen 25 owes (3000 + 25) / 50 = 60,
    // the regen −35; the settlement 50 × 25 / 100 = 12.5 rounds to 13, not 12: 13 − 60 = −17,
    // the HP 33. 1.2: the HP 20, the settlement 12 (half to even), the HP 32.
    let small = || bonus(88, Bonus::LifeDebt, UnitDef { hits: 50, regen: 25, ..warrior(88, 1, 0) });
    assert_eq!(
        fight(BETA, warrior(87, 30, 0), small()),
        ((50, 30, 60, -35, 30), (33, 0, 0, 25), true),
    );
    assert_eq!(
        fight(TWELVE, warrior(87, 30, 0), small()),
        ((20, 0, 0, 25, 30), (32, 0, 0, 25), true),
    );
    // Death: a 60 blow capped at the 50 HP owes (5000 + 25) / 50 = 100, the regen −100; the
    // settlement 0 − 50 = −50 takes the HP to 0 and the unit dies as by poison.
    assert_eq!(
        fight(BETA, warrior(87, 60, 0), bonus(88, Bonus::LifeDebt, UnitDef { hits: 50, ..warrior(88, 1, 0) })),
        ((50, 50, 100, -100, 50), (0, 0, 0, 0), false),
        "the debt kills as by poison"
    );
}

#[test]
fn beta_redirect_sends_a_damage_hit_to_the_first_redirect_unit_of_the_row() {
    // beta: 0x479124e, 0x47912f5 (inside the damage routine 48a354), 0x4791392 (the stat
    // rebuild). A `Redirect` unit has 70% of its max HP: 50 becomes 35. A damage hit aimed at a
    // unit without the key in the front or back row goes to the first living unit with it in
    // that row, the lowest column, instead: the 30 blow aimed at the warrior 89 of 50 HP goes
    // to the Redirect unit 88 of 35 HP at the front 0, leaving it at 5 and 89 whole; the shot
    // and the strike of the weakened 89 go the same way. The lowest of two Redirect units
    // takes it; the aimed unit with the key keeps its hit; an aim in the reserve or in a row
    // with no Redirect keeps its hit; when the unit that took the hit dies of it, the aimed
    // one dies too. 1.2 reads no Redirect: the hit takes the aim and 88 starts whole at 50.
    let redir = |id: u32| bonus(id, Bonus::Redirect, UnitDef { hits: 50, ..warrior(id, 1, 0) });
    // The battle: the attacker 87 at the player front 0 and the enemies at their slots; every
    // enemy but 89 is the Redirect unit of 50 HP, 89 the warrior of 1/0. Runs `act` on it
    // and returns the enemies' HP in their order.
    let fight = |build: Build, attacker: UnitDef, enemies: Vec<(u32, Slot)>, act: fn(&mut Battle)| -> Vec<i32> {
        let mut us = vec![attacker];
        for &(id, _) in &enemies {
            us.push(if id == 89 { warrior(id, 1, 0) } else { redir(id) });
        }
        let mut bt = on_build(build, us, &[(87, f(0))], &enemies);
        act(&mut bt);
        (1..bt.fighters.len()).map(|i| bt.fighters[i].hp).collect()
    };
    let melee = |bt: &mut Battle| { bt.melee_case(0, 2, ActionKind::Melee, &mut None); };
    let shot = |bt: &mut Battle| { bt.shot_case(0, 2, &mut None); };
    let row = vec![(88, f(0)), (89, f(2))];
    assert_eq!(fight(BETA, warrior(87, 30, 0), row.clone(), melee), vec![5, 50], "the 70% cap and the blow on the Redirect unit");
    assert_eq!(fight(TWELVE, warrior(87, 30, 0), row.clone(), melee), vec![50, 20], "1.2: the blow takes the aim");
    assert_eq!(fight(BETA, shooter(87, 30), row.clone(), shot), vec![5, 50], "the shot goes the same way");
    // The aimed unit with the key keeps its hit: the blow aimed at 88 stays on it.
    let on_key = |bt: &mut Battle| { bt.melee_case(0, 1, ActionKind::Melee, &mut None); };
    assert_eq!(fight(BETA, warrior(87, 30, 0), row.clone(), on_key), vec![5, 50], "the aimed unit has the key");
    // The lowest of two Redirect units takes it: 90 at the front 4 stays whole.
    let two = vec![(88, f(0)), (89, f(2)), (90, f(4))];
    assert_eq!(fight(BETA, warrior(87, 30, 0), two.clone(), melee), vec![5, 50, 35], "the lowest column takes it");
    // When the unit that took the hit dies of it, the aimed one dies too: the 40 blow takes
    // the 35 HP of 88 and 89 with it.
    assert_eq!(fight(BETA, warrior(87, 40, 0), row.clone(), melee), vec![0, 0], "the aimed unit dies too");
    // The spell: the weakened 89 turns it into a strike, and the strike goes to 88; 1.2 takes
    // the aim.
    let spell = |bt: &mut Battle| { bt.fighters[2].mods.attack = -5; bt.magic_case(0, 2); };
    let caster = || mage(87, 30, MagicSchool::Death, MagicDirection::ToEnemy);
    assert_eq!(fight(BETA, caster(), row.clone(), spell), vec![5, 50], "the strike goes to the Redirect unit");
    assert_eq!(fight(TWELVE, caster(), row.clone(), spell), vec![50, 20], "1.2: the strike takes the aim");
    // An aim in the reserve, and an aim in a row with no Redirect, keep their hit.
    assert_eq!(fight(BETA, warrior(87, 30, 0), vec![(88, f(0)), (89, r(2))], melee), vec![35, 20], "the reserve aim keeps its hit");
    assert_eq!(fight(BETA, warrior(87, 30, 0), vec![(88, f(0)), (89, b(2))], melee), vec![35, 20], "no Redirect in the back row");
}

#[test]
fn beta_redirect_moves_only_the_hp_loss() {
    // beta: 0x479124e sits inside the damage routine 48a354: the damage is worked out against
    // the aimed unit and the other effects of the hit stay on it. The same blow on the same
    // aimed unit, with and without a much tougher Redirect unit beside it, costs the same HP;
    // the poison takes hold of the aimed unit. The 70% is of the maximum: no heal passes it.
    let redir = || bonus(88, Bonus::Redirect, UnitDef { hits: 100, ..warrior(88, 1, 200) });
    let aimed = || UnitDef { hits: 300, ..warrior(89, 1, 10) };
    let striker = || bonus(87, Bonus::Poison, warrior(87, 40, 0));
    let mut alone = on_build(BETA, vec![striker(), aimed()], &[(87, f(0))], &[(89, f(2))]);
    alone.melee_case(0, 1, ActionKind::Melee, &mut None);
    let loss = 300 - alone.fighters[1].hp;
    assert!(loss > 1);
    let mut bt = on_build(BETA, vec![striker(), redir(), aimed()], &[(87, f(0))], &[(88, f(0)), (89, f(2))]);
    assert_eq!((bt.fighters[1].hp, bt.fighters[1].max_hp()), (70, 70), "70% of the maximum");
    bt.melee_case(0, 2, ActionKind::Melee, &mut None);
    assert_eq!((bt.fighters[1].hp, bt.fighters[2].hp), (70 - loss, 300), "the aimed unit's defence counts");
    assert_eq!((bt.fighters[1].regen, bt.fighters[2].regen), (0, POISON_REGEN), "the poison stays on the aim");
}

#[test]
fn beta_enchant_power_goes_through_the_splash_scale() {
    // beta: 0x4790fe6 calls the usual spell formula (485b3c) with the striker's record, so a
    // blow made while a splash is under way scales the enchant's power as it does a spell's.
    let mut bt = on_build(BETA, vec![bonus(87, Bonus::LifeEnchant, warrior(87, 60, 0)), UnitDef { hits: 300, ..warrior(88, 1, 0) }], &[(87, f(0))], &[(88, f(2))]);
    bt.splash.state = SPLASH_MELEE;
    let p = splash_scale(30, splash_factors(BETA).1);
    bt.apply_enchant(0, 1, false);
    assert_eq!(bt.fighters[1].mods.defence, enchant_effect(bt.opt(), MagicSchool::Life, p).defence);
    assert!(p < 30);
    assert_eq!((bt.fighters[0].power, bt.fighters[0].stats.magic), (0, None), "the striker's own magic is restored");
}

#[test]
fn beta_life_debt_without_a_debt_regenerates_as_any_unit() {
    // beta: 0x4791504 finds no record of a debt and leaves the usual routine to run: 50 × 25 /
    // 100 = 12.5 rounds half to even, 12.
    let unit = bonus(88, Bonus::LifeDebt, UnitDef { hits: 50, regen: 25, ..warrior(88, 1, 0) });
    let mut bt = on_build(BETA, vec![warrior(87, 1, 0), unit], &[(87, f(0))], &[(88, f(2))]);
    bt.fighters[1].hp = 10;
    bt.regenerate(1);
    assert_eq!(bt.fighters[1].hp, 22);
}

#[test]
fn beta_force_row_3_keeps_the_ai_in_the_reserve() {
    // beta: 0x479193b, at the head of the AI's choice (4864e0): the unit stays in its reserve
    // cell while a living unit of its side stands in the front or back row.
    let plan = |build: Build, key: i32| {
        let mut bt = on_build(build, vec![UnitDef { force_row: key, ..warrior(95, 10, 0) }, warrior(10, 30, 5)], &[(95, r(2)), (10, f(3))], &[(18, f(5))]);
        bt.current = Some(0);
        bt.fighters[0].actions = 1;
        matches!(bt.plan(false), Some(Plan::Move(_)))
    };
    assert!(plan(BETA, 0), "a warrior in the reserve steps up");
    assert!(plan(TWELVE, 3), "1.2 reads no ForceRow");
    assert!(!plan(BETA, 3), "the key holds it");
}

#[test]
fn beta_force_row_places_its_unit_by_the_key_and_holds_the_reserve_in_the_battle() {
    // beta: 0x479188a, 0x479189b, 0x47918b3, 0x479193b. ForceRow 1 makes the placement role a
    // Warrior, 2 turns a Warrior role into a Shooter, 3 moves the unit after everything is
    // placed to the first free cell of the reserve row, left to right (no free cell: it stays).
    // In battle the collapse moves the reserve only once the front and back rows are both
    // empty, so a unit with 3 in the reserve is not moved up while a living unit of its side
    // stands in either of them, and steps up when both empty. 1.2 reads no ForceRow.
    // The player side's slots after auto_arrange, in list order (the units start anywhere;
    // the arrange moves them all).
    let arrange = |build: Build, us: Vec<UnitDef>| {
        let side: Vec<(u32, Slot)> = us.iter().enumerate().map(|(k, u)| (u.id, f(k as u8))).collect();
        let mut c = match Arc::try_unwrap(content_with(us, Formation::WIDE)) {
            Ok(c) => c,
            Err(_) => unreachable!("freshly made"),
        };
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        let mut bt = prepared(&Arc::new(c), &side, &[], Team::Player);
        bt.auto_arrange(Team::Player);
        bt.fighters.iter().map(|f| f.slot).collect::<Vec<_>>()
    };
    // Value 3: the warrior 10 (front value 50 × 40 + 1 = 2001) takes the front 3, the shooter
    // 11 the back 3; the two ForceRow 3 units 95 and 96 (front value 50 × 10 + 1 = 501 each)
    // are placed at the front 2 and 4 by step 3, then moved left to right to the reserve's
    // first free cells r(2) and r(3); 1.2 leaves them at the front.
    let three = |id: u32| UnitDef { force_row: 3, ..warrior(id, 10, 0) };
    let us = || vec![warrior(10, 30, 5), three(95), three(96), shooter(11, 20)];
    assert_eq!(arrange(BETA, us()), vec![f(3), r(2), r(3), b(3)], "the reserve move, left to right");
    assert_eq!(arrange(TWELVE, us()), vec![f(3), f(2), f(4), b(3)], "1.2: no move");
    // Value 1: the mage 98 is a Mage by its stats (MP 40); the key makes its role a Warrior,
    // so step 3 places it at the front 2 (the shooter 11 keeps the front 3: both front values
    // are 1, the tie to list order); 1.2's mage goes to the back row in step 2.
    let one = || vec![shooter(11, 20), UnitDef { force_row: 1, ..mage(98, 40, MagicSchool::Elemental, MagicDirection::ToEnemy) }];
    assert_eq!(arrange(BETA, one()), vec![f(3), f(2)], "the forced warrior");
    assert_eq!(arrange(TWELVE, one()), vec![f(3), b(3)], "1.2: the mage to the back");
    // Value 2: the warrior 99 (front value 1001) loses its Warrior role to the key and becomes
    // a Shooter, so step 2 places it at the back 3; 1.2's warrior takes the front 2 in step 3.
    let two = || vec![warrior(10, 30, 5), UnitDef { force_row: 2, ..warrior(99, 20, 0) }];
    assert_eq!(arrange(BETA, two()), vec![f(3), b(3)], "the forced shooter");
    assert_eq!(arrange(TWELVE, two()), vec![f(3), f(2)], "1.2: the warrior to the front");
    // In battle: 95 with the key stands in the reserve r(2), the warrior 10 in the front f(2),
    // the shooter 11 in the back b(2). When 10 dies the back row steps up and 95 stays (a
    // living unit of its side stands in the back row); when 11 dies too the reserve steps up
    // and 95 moves to the front. 1.2 collapses the same: the key only holds the AI's own move.
    let stand = |build: Build| {
        let mut bt = on_build(build, vec![three(95), warrior(10, 30, 5), shooter(11, 20)], &[(95, r(2)), (10, f(2)), (11, b(2))], &[(18, f(5))]);
        bt.fighters[1].hp = 0;
        bt.died(1);
        let held = (bt.fighters[0].slot, bt.fighters[2].slot.row);
        bt.fighters[2].hp = 0;
        bt.died(2);
        (held, bt.fighters[0].slot)
    };
    assert_eq!(stand(BETA), ((r(2), Front), f(2)), "held while the back row lives, up when both empty");
    assert_eq!(stand(TWELVE), ((r(2), Front), f(2)), "1.2: the same collapse");
}

#[test]
fn beta_tent_no_buff_leaves_a_reserve_caster_the_heal_and_takes_the_blessing() {
    // beta: 0x48b720e. A unit in the reserve row whose type has the key can choose only its own
    // cell, moving, and a heal of a wounded living unit of its side — no blessing, no curse, no
    // other spell from there. The caster 90 is a Life healer of power 20 in the reserve r(2),
    // the ally 91 the warrior in the reserve r(3) (the wide row's cells are out of a reserve
    // caster's reach anyway). 1.2 reads no TentNoBuff and tends the reserve as before.
    let caster = || UnitDef { tent_no_buff: true, ..mage(90, 20, MagicSchool::Life, MagicDirection::ToAlly) };
    let build = |build: Build| on_build(build, vec![caster(), warrior(91, 1, 0)], &[(90, r(2)), (91, r(3))], &[(18, f(5))]);
    // The wounded ally (30 of 50): the heal on both builds.
    let mut bt = build(BETA);
    bt.fighters[1].hp = 30;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Heal], "the heal of a wounded ally");
    let mut bt = build(TWELVE);
    bt.fighters[1].hp = 30;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Heal], "1.2: the heal too");
    // The whole ally: beta offers nothing where 1.2 offers the blessing.
    let bt = build(BETA);
    assert!(bt.options(0, 1).is_empty(), "no blessing from the reserve");
    let bt = build(TWELVE);
    assert_eq!(bt.options(0, 1), vec![ActionKind::Bless], "1.2: the blessing is offered");
    // Its own cell as today: the wounded caster heals itself, the blessed one passes.
    let mut bt = build(BETA);
    bt.fighters[0].hp = 30;
    assert_eq!(bt.options(0, 0), vec![ActionKind::Heal], "its own wound heals");
    let mut bt = build(BETA);
    bt.fighters[0].blessed = true;
    assert!(bt.options(0, 0).is_empty(), "the blessed caster's own cell is a pass");
    // The heal itself runs: the power 20 on the 30-of-50 ally heals 20, to 50, and blesses nothing.
    let mut bt = build(BETA);
    bt.fighters[1].hp = 30;
    bt.friendly_case(0, 1);
    assert_eq!(bt.fighters[1].hp, 50, "the heal of 20");
    assert!(!bt.fighters[1].blessed, "the ally is not blessed");
}

// --- the Community Update beta 1.2.1's marks: Amok, Taunt, Control (part 4) -------------------

#[test]
fn beta_a_blow_a_shot_and_a_spell_each_set_the_mark() {
    // beta 0x47a6531, 0x47a65e6: a hostile hit of an Amok, Taunt or Control unit on the other
    // side can mark its target: the blow and the shot when they lower the HP, a Strike or
    // Curse of any bonus but Taunt. The rounds of the kind set the length: set in round 1
    // with 2 rounds, the mark lasts until round 2 (0 = the end of the battle).
    let mut bt = on_build_rounds(BETA, (2, 2, 2), vec![bonus(10, Bonus::Amok, warrior(10, 30, 5))], &[(10, f(2))], &[(18, f(1))]);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].mark, Some(Mark { kind: MarkKind::Amok, until: 2, by: 0 }), "the blow");
    let mut bt = on_build_rounds(BETA, (2, 2, 2), vec![warrior(10, 30, 5), bonus(11, Bonus::Taunt, shooter(11, 20))], &[(10, f(2)), (11, b(2))], &[(18, f(3))]);
    bt.current = Some(1);
    bt.fighters[1].actions = 1;
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[2].mark, Some(Mark { kind: MarkKind::Taunt, until: 2, by: 1 }), "the shot");
    let mut bt = on_build_rounds(BETA, (2, 2, 2), vec![warrior(10, 30, 5), bonus(14, Bonus::Control, mage(14, 30, MagicSchool::Death, MagicDirection::ToEnemy))], &[(10, f(2)), (14, b(2))], &[(18, f(3))]);
    bt.current = Some(1);
    bt.fighters[1].actions = 1;
    let hp = bt.fighters[2].hp;
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[2].hp, hp, "a curse of a normal caster takes no HP");
    assert_eq!(bt.fighters[2].mark, Some(Mark { kind: MarkKind::Control, until: 2, by: 1 }), "the spell");
}

#[test]
fn beta_taunt_is_not_set_by_a_curse_that_takes_no_hp() {
    // beta 0x47a65e6: the mark goes on while both units live, when the hit lowered the
    // target's HP or the kind is a Strike or Curse of any bonus but Taunt. A Taunt unit's
    // curse that takes no HP marks nothing; an Amok one does (a Curse marks for any bonus
    // but Taunt); a weakened target turns the curse into a strike that lowers the HP.
    let curse_on = |kind: Bonus| {
        let caster = bonus(14, kind, mage(14, 30, MagicSchool::Death, MagicDirection::ToEnemy));
        let mut bt = on_build_rounds(BETA, (0, 0, 0), vec![warrior(10, 30, 5), caster], &[(10, f(2)), (14, b(2))], &[(18, f(3))]);
        bt.current = Some(1);
        bt.fighters[1].actions = 1;
        bt.act(2).unwrap();
        bt.fighters[2].mark
    };
    assert_eq!(curse_on(Bonus::Taunt), None, "a curse that takes no HP");
    assert_eq!(curse_on(Bonus::Amok), Some(Mark { kind: MarkKind::Amok, until: 0, by: 1 }), "a Curse marks for any bonus but Taunt");
    let mut bt = on_build_rounds(BETA, (0, 0, 0), vec![warrior(10, 30, 5), bonus(14, Bonus::Taunt, mage(14, 30, MagicSchool::Death, MagicDirection::ToEnemy))], &[(10, f(2)), (14, b(2))], &[(18, f(3))]);
    bt.current = Some(1);
    bt.fighters[1].actions = 1;
    bt.fighters[2].mods.attack = -5;
    assert_eq!(bt.options(1, 2), vec![ActionKind::Strike], "a weakened target is struck");
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[2].mark, Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 }), "the strike lowered the HP");
}

#[test]
fn beta_a_splash_follow_up_sets_no_mark() {
    // beta 0x47a65e6: the mark is set on the main target's run and before the Splash
    // follow-ups; the follow-ups themselves mark nothing.
    let mut bt = on_build(BETA, vec![bonus(90, Bonus::Amok, warrior(90, 50, 0))], &[(90, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
    bt.fighters[0].base.bonuses.push(Bonus::Splash);
    bt.refresh(0);
    let hit = bt.act(2).unwrap();
    assert_eq!(hit.splash.len(), 2, "the two neighbours");
    assert_eq!(bt.fighters[2].mark, Some(Mark { kind: MarkKind::Amok, until: 0, by: 0 }), "the main target");
    assert_eq!(bt.fighters[1].mark, None, "the left follow-up");
    assert_eq!(bt.fighters[3].mark, None, "the right follow-up");
}

#[test]
fn beta_mark_length_and_the_author_s_death() {
    // beta 0x47a65e6: the mark lasts the rounds of its kind past the current one, `until` 0
    // for the end of the battle, a sum above 255 rounds it to 0. The mark is over when the
    // round passes `until` or the unit that put it dies (0x47a6083).
    let until = |rounds: (i32, i32, i32)| {
        let mut bt = on_build_rounds(BETA, rounds, vec![bonus(10, Bonus::Amok, warrior(10, 30, 5)), warrior(99, 1, 0)], &[(10, f(2)), (99, f(3))], &[(18, f(1))]);
        bt.act(2).unwrap();
        bt.fighters[2].mark.map(|m| m.until)
    };
    assert_eq!(until((0, 0, 0)), Some(0), "no rounds: the end of the battle");
    assert_eq!(until((1, 0, 0)), Some(1), "one round: round 1");
    assert_eq!(until((2, 0, 0)), Some(2), "two rounds: round 2");
    assert_eq!(until((255, 0, 0)), Some(255), "the last round still fits a byte (0x47a66af)");
    assert_eq!(until((256, 0, 0)), Some(0), "above 255: the end of the battle");
    // The round passing `until` ends it.
    let mut bt = on_build_rounds(BETA, (1, 0, 0), vec![bonus(10, Bonus::Amok, warrior(10, 30, 5)), warrior(99, 1, 0)], &[(10, f(2)), (99, f(3))], &[(18, f(1))]);
    bt.act(2).unwrap();
    assert!(bt.mark_of(2).is_some(), "round 1: the mark lasts");
    to_round(&mut bt, 2);
    assert!(bt.mark_of(2).is_none(), "round 2: it is over");
    // The author's death ends it.
    let mut bt = on_build_rounds(BETA, (0, 0, 0), vec![bonus(10, Bonus::Amok, warrior(10, 30, 5)), warrior(99, 1, 0)], &[(10, f(2)), (99, f(3))], &[(18, f(1))]);
    bt.act(2).unwrap();
    bt.fighters[0].hp = 0;
    bt.died(0);
    assert!(bt.mark_of(2).is_none(), "the author is down");
}

#[test]
fn beta_a_second_control_frees_the_first() {
    // beta 0x47a665e: a second Control of the same fighter frees the first one's mark.
    let caster = acts(10, 2, bonus(10, Bonus::Control, warrior(10, 30, 5)));
    let mut bt = on_build(BETA, vec![caster], &[(10, f(2))], &[(18, f(1)), (18, f(3))]);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].mark, Some(Mark { kind: MarkKind::Control, until: 0, by: 0 }), "the first");
    assert_eq!(bt.active(), Some(0), "the turn keeps the unit");
    bt.act(2).unwrap();
    assert_eq!(bt.fighters[1].mark, None, "the first is freed");
    assert_eq!(bt.fighters[2].mark, Some(Mark { kind: MarkKind::Control, until: 0, by: 0 }), "the second");
}

#[test]
fn beta_amok_on_the_field_reaches_its_own_side_only_within_its_attack() {
    // beta 0x47a618e: an Amok unit off the reserve keeps the enemies as today, gets its own
    // side's units only within the reach of its own-side attack (0x47a610c), nothing on
    // itself, and makes no moves at all.
    let setup = |build: Build| {
        let mut bt = on_build(build, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0), warrior(93, 1, 0), warrior(96, 1, 0)], &[(90, f(2)), (91, f(3)), (92, b(2)), (96, f(5))], &[(93, f(1))]);
        bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 4 });
        bt
    };
    let bt = setup(BETA);
    assert_eq!(bt.options(0, 1), vec![ActionKind::Melee], "the ally within one cell");
    assert_eq!(bt.options(0, 2), vec![ActionKind::Melee], "the back-row ally within one cell");
    assert!(bt.options(0, 3).is_empty(), "the ally three cells away");
    assert!(bt.options(0, 0).is_empty(), "not on itself");
    assert_eq!(bt.options(0, 4), vec![ActionKind::Melee], "the enemy as today");
    assert!(bt.moves(0).is_empty(), "no moves off the reserve");
    // 1.2 reads no mark: the moves and the friendly map stay as today.
    let bt = setup(TWELVE);
    let moves = bt.moves(0);
    assert!(moves.contains(&f(1)) && moves.contains(&b(3)) && moves.contains(&r(2)), "{moves:?}");
    assert!(bt.options(0, 1).is_empty() && bt.options(0, 2).is_empty() && bt.options(0, 3).is_empty(), "a warrior has no friendly action");
}

#[test]
fn beta_amok_in_the_reserve_hits_only_reserve_allies_once_it_cannot_move() {
    // beta 0x47a618e: an Amok unit in the reserve keeps its front and back row moves; while
    // it has moves it has no targets, and once it cannot move, every other living unit of
    // its side in the reserve in another column is a target of its own-side attack.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0), warrior(93, 1, 0)], &[(90, r(2)), (91, r(3)), (92, f(0))], &[(93, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 3 });
    let moves = bt.moves(0);
    assert!(moves.contains(&f(1)) && moves.contains(&b(4)), "{moves:?}");
    assert!(moves.iter().all(|s| s.row.is_active()), "only the front and back rows");
    assert!(bt.targets(0).is_empty(), "moves first, targets once they are gone");
    bt.fighters[0].reserve_move = false;
    assert!(bt.moves(0).is_empty(), "it cannot step up either");
    assert_eq!(bt.options(0, 1), vec![ActionKind::Melee], "the reserve ally in another column");
    assert!(bt.options(0, 2).is_empty(), "the front-row ally is out of the reserve rule");
    assert!(bt.options(0, 3).is_empty(), "the enemy stays out");
    assert!(bt.options(0, 0).is_empty(), "not on itself");
}

#[test]
fn beta_taunt_limits_the_marked_unit_to_its_marker_and_itself() {
    // beta 0x47a618e: of the enemies only the unit that marked it, and only when it was a
    // target anyway; friendly actions only on itself. Its moves stay as today.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0), warrior(93, 1, 0)], &[(90, f(2))], &[(91, f(1)), (92, f(3)), (93, b(2))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 });
    assert_eq!(bt.options(0, 1), vec![ActionKind::Melee], "the marker, a target anyway");
    assert!(bt.options(0, 2).is_empty(), "another enemy is out of the taunt");
    assert!(bt.options(0, 3).is_empty(), "the back-row enemy too");
    let moves = bt.moves(0);
    assert!(moves.contains(&f(1)) && moves.contains(&b(3)) && moves.contains(&r(2)), "{moves:?}");
    // The marker in the back row, never a target for a warrior: no enemy option at all.
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 3 });
    assert!(bt.options(0, 1).is_empty() && bt.options(0, 2).is_empty() && bt.options(0, 3).is_empty());
    // A healer's taunt: no friendly action but on itself.
    let mut bt = on_build(BETA, vec![bonus(13, Bonus::Taunt, mage(13, 20, MagicSchool::Life, MagicDirection::ToAlly)), warrior(91, 1, 0)], &[(13, b(2)), (91, f(2))], &[(18, f(1))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 2 });
    bt.fighters[0].hp = 30;
    bt.fighters[1].hp = 30;
    assert!(bt.options(0, 1).is_empty(), "the wounded ally is out of reach");
    assert!(bt.options(0, 2).is_empty(), "a ToAlly mage cannot cast at the enemy marker");
    assert_eq!(bt.options(0, 0), vec![ActionKind::Heal], "itself only");
}

#[test]
fn beta_control_turns_the_marked_unit_against_its_own_side() {
    // beta 0x47a618e, 0x47a610c: a Control unit off the reserve gives the units of its own
    // side within the reach of its own-side attack that attack instead of a friendly action;
    // the reserve and everything else stay as today.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0), warrior(93, 1, 0)], &[(90, f(2)), (91, f(1)), (92, f(4))], &[(93, f(3))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 3 });
    assert_eq!(bt.options(0, 1), vec![ActionKind::Melee], "the ally within one cell");
    assert!(bt.options(0, 2).is_empty(), "the ally out of the melee's reach");
    assert_eq!(bt.options(0, 3), vec![ActionKind::Melee], "the enemy as today");
    assert!(bt.options(0, 0).is_empty(), "not on itself");
    // A shooter reaches its own side at any distance.
    let mut bt = on_build(BETA, vec![bonus(90, Bonus::Control, shooter(90, 20)), warrior(91, 1, 0), warrior(92, 1, 0), warrior(93, 1, 0)], &[(90, f(2)), (91, f(0)), (92, b(3))], &[(93, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 3 });
    assert_eq!(bt.options(0, 1), vec![ActionKind::Shot], "two cells away");
    assert_eq!(bt.options(0, 2), vec![ActionKind::Shot], "the back row too");
    assert_eq!(bt.options(0, 3), vec![ActionKind::Shot], "the enemy past a clear front");
    // In the reserve the mark does nothing: a reserve healer still tends the reserve.
    let mut bt = on_build(BETA, vec![bonus(13, Bonus::Control, mage(13, 20, MagicSchool::Life, MagicDirection::ToAlly)), warrior(91, 1, 0)], &[(13, r(2)), (91, r(3))], &[(18, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 2 });
    bt.fighters[1].hp = 30;
    assert_eq!(bt.options(0, 1), vec![ActionKind::Heal], "the reserve is as today");
}

#[test]
fn beta_a_marked_mage_reaches_its_own_side_from_two_cells() {
    // beta 0x47a610c: magic reaches its own side from two cells, not one (0x47a60b9), and a
    // weakened ally turns the curse into a strike.
    let mut bt = on_build(BETA, vec![bonus(14, Bonus::Control, mage(14, 30, MagicSchool::Death, MagicDirection::ToEnemy)), warrior(91, 1, 0), warrior(92, 1, 0), warrior(93, 1, 0)], &[(14, f(2)), (91, f(1)), (92, f(4)), (93, b(4))], &[(18, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 4 });
    assert!(bt.options(0, 1).is_empty(), "one cell is too close for magic");
    assert_eq!(bt.options(0, 2), vec![ActionKind::Curse], "two cells in the front row");
    assert_eq!(bt.options(0, 3), vec![ActionKind::Curse], "the back row counts its cells too");
    assert_eq!(bt.options(0, 4), vec![ActionKind::Curse], "the enemy past a clear front");
    bt.fighters[2].mods.attack = -5;
    assert_eq!(bt.options(0, 2), vec![ActionKind::Strike], "a weakened ally is struck");
}

#[test]
fn beta_ai_amok_steps_or_hits_the_best() {
    // beta 0x47a62ef, 0x47a6420: an Amok unit in the reserve with moves steps to the first
    // cell (front before back, left to right); otherwise it hits the best of the enemy side,
    // then of its own — the lowest (penalty, score) over rows 1-3 and columns left to right —
    // and passes when it has no target.
    // The reserve steps to the first cell.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0)], &[(90, r(2))], &[(91, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 1 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert_eq!(bt.plan(false), Some(Plan::Move(f(0))));
    // On the field: the lowest (penalty, score) wins — the wounded one — the tie to the lower
    // column, and nothing to do. The score is tactical × HP over the max HP (0x47a6420); the
    // bag (18) has 200 max HP, the hurt one keeps 100.
    let field = |enemies: &[(u32, Slot)], hurt: bool| {
        let mut bt = on_build(BETA, vec![warrior(90, 30, 5)], &[(90, f(2))], enemies);
        if hurt {
            bt.fighters[1].hp = 100;
        }
        bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 1 });
        bt.current = Some(0);
        bt.fighters[0].actions = 1;
        bt.plan(false)
    };
    assert_eq!(field(&[(18, f(1)), (18, f(3))], true), Some(Plan::Act(1, ActionKind::Melee)), "the lowest score: the wounded one");
    assert_eq!(field(&[(18, f(3)), (18, f(1))], false), Some(Plan::Act(2, ActionKind::Melee)), "the tie: the lower column");
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0)], &[(90, f(2)), (91, b(4))], &[(92, r(2))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 2 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert_eq!(bt.plan(false), Some(Plan::Pass), "the ally out of the melee's reach, the enemy in the reserve");
}

#[test]
fn beta_ai_amok_compares_both_sides_at_once() {
    // beta 0x47a638f, 0x47a6420: one comparison over the two sides, the enemy's looked at first.
    let plan = |def: UnitDef, ally: (Slot, i32), enemy: (Slot, i32)| {
        let mut bt = on_build(BETA, vec![def, UnitDef { hits: 200, ..warrior(91, 1, 0) }], &[(90, f(2)), (91, ally.0)], &[(91, enemy.0)]);
        for (i, hp) in [(1, ally.1), (2, enemy.1)] {
            bt.fighters[i].hp = hp;
            bt.fighters[i].tactical = 100;
        }
        bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 2 });
        bt.current = Some(0);
        bt.fighters[0].actions = 1;
        match bt.plan(false) {
            Some(Plan::Act(t, _)) => t,
            p => panic!("{p:?}"),
        }
    };
    let blow = || warrior(90, 30, 5);
    assert_eq!(plan(blow(), (f(3), 100), (f(1), 200)), 1, "the weaker ally before the enemy");
    assert_eq!(plan(blow(), (f(3), 200), (f(1), 100)), 2, "the weaker enemy");
    assert_eq!(plan(blow(), (f(3), 200), (f(1), 200)), 2, "a tie: the enemy");
    // A shooter: the penalty is for a target farther than one cell, before the score.
    let shot = || UnitDef { attack_shot: 10, ..warrior(90, 30, 5) };
    assert_eq!(plan(shot(), (f(3), 200), (f(5), 100)), 1, "the ally next door before the far enemy");
    assert_eq!(plan(shot(), (f(5), 100), (f(2), 200)), 2, "the enemy next door before the far ally");
}

#[test]
fn beta_ai_control_answers_its_own_side_only() {
    // beta 0x47a62ef: a Control unit answers the best of its own side only, the enemy next
    // door included; with nothing of its own to answer, it passes.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 30, 5), warrior(92, 1, 0)], &[(90, f(2)), (91, f(3))], &[(92, f(1))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 2 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert_eq!(bt.plan(false), Some(Plan::Act(1, ActionKind::Melee)), "the ally within one cell, not the enemy");
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0)], &[(90, f(2))], &[(91, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 1 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert_eq!(bt.plan(false), Some(Plan::Pass), "nothing of its own side to answer");
}

#[test]
fn beta_ai_taunt_answers_its_marker_or_keeps_today() {
    // beta 0x47a62ef: a Taunt unit answers the unit that marked it when it is still a
    // target; else it keeps today's plan when that is a move or an action on its own side,
    // and passes otherwise. Its marker dead, the mark is over (0x47a6083) and today's plan
    // runs as usual.
    // The marker is a target: it is answered.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0)], &[(90, f(2))], &[(91, f(1)), (92, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert_eq!(bt.plan(false), Some(Plan::Act(1, ActionKind::Melee)), "the marker at f(1)");
    // The marker out of a warrior's reach and a move available: today's plan stays.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0)], &[(90, f(2))], &[(91, b(4))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert!(matches!(bt.plan(false), Some(Plan::Move(_))), "today's move stays");
    // The marker out of reach and another enemy next door: the cell map holds only the marker
    // (built before the AI, 0x489d80), so the usual plan never sees that enemy and moves.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0)], &[(90, f(2))], &[(91, b(4)), (92, f(3))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert!(matches!(bt.plan(false), Some(Plan::Move(_))), "the other enemy is no target, it moves: {:?}", bt.plan(false));
    // The marker dead: the mark is over and today's plan runs.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0), warrior(92, 1, 0)], &[(90, f(2))], &[(91, f(1)), (92, f(3))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 });
    bt.fighters[1].hp = 0;
    bt.died(1);
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    assert_eq!(bt.plan(false), Some(Plan::Act(2, ActionKind::Melee)), "the other enemy is hit as today");
}

#[test]
fn beta_max_plays_a_marked_amok_or_control_unit_its_mark_plan() {
    // beta 0x47a62ef: «Максимум» plays an Amok or Control unit's mark plan instead of the
    // search. Control: the marked warrior answers its own side, where 1.2's search kills the
    // enemy. Amok in the reserve: the mark plan steps to the first cell.
    let control = |build: Build| {
        let mut bt = on_build(build, vec![bonus(10, Bonus::Control, warrior(10, 30, 5)), UnitDef { hits: 200, ..warrior(18, 10, 0) }, UnitDef { hits: 5, ..warrior(85, 1, 0) }], &[(10, f(2)), (18, f(1))], &[(85, f(3))]);
        bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 2 });
        bt.current = Some(0);
        bt.fighters[0].actions = 1;
        bt
    };
    let beta = control(BETA);
    let rep = beta.max_choice(MaxBudget::fixed(6, 20_000)).unwrap();
    assert_eq!(rep.choice.plan(), Some(Plan::Act(1, ActionKind::Melee)), "the ally within one cell, not the enemy");
    assert!(rep.settled, "{rep:?}");
    // 1.2 reads no mark: the search kills the enemy.
    let twelve = control(TWELVE);
    let rep = twelve.max_choice(MaxBudget::fixed(6, 20_000)).unwrap();
    assert_eq!(rep.choice.plan(), Some(Plan::Act(2, ActionKind::Melee)), "the search kills");
    // Amok in the reserve: the mark plan itself.
    let mut bt = on_build(BETA, vec![warrior(90, 30, 5), warrior(91, 1, 0)], &[(90, r(2))], &[(91, f(5))]);
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 1 });
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    let rep = bt.max_choice(MaxBudget::fixed(6, 20_000)).unwrap();
    assert_eq!(rep.choice.plan(), Some(Plan::Move(f(0))), "the first cell");
    assert_eq!(rep.choice.plan(), bt.plan(false), "the mark plan itself");
}

#[test]
fn beta_commander_follows_the_mark() {
    // beta 0x47a6813: the side whose AI plays a unit — an Amok unit has none (the AI plays it
    // for itself), a Control unit follows the side of the unit that marked it, the rest their
    // own; a mark over (its author dead) leaves the unit to its own side.
    let mut bt = on_build(BETA, vec![warrior(10, 30, 5)], &[(10, f(2))], &[(18, f(1)), (18, f(3))]);
    assert_eq!(bt.commander(0), Some(Team::Player), "unmarked: its own side");
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 1 });
    assert_eq!(bt.commander(0), None, "Amok: no commander");
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 1 });
    assert_eq!(bt.commander(0), Some(Team::Enemy), "Control: the marker's side");
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Taunt, until: 0, by: 1 });
    assert_eq!(bt.commander(0), Some(Team::Player), "Taunt: its own side");
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 1 });
    bt.fighters[1].hp = 0;
    bt.died(1);
    assert_eq!(bt.commander(0), Some(Team::Player), "the marker dead: the mark is over");
}

#[test]
fn beta_whole_battles_of_marked_units_end() {
    // The whole battle of Amok, Taunt and Control units with the AI on both sides: every one
    // of the 50 setups ends, by arms or at the turn limit, inside the limit. The battle is
    // deterministic (no RNG), so the seeds pick the setups, not chances: the rounds of the
    // three marks, who attacks first and which of the six units stands where rotate.
    for seed in 0..50u32 {
        let rounds = ((seed % 4) as i32, ((seed + 1) % 3) as i32, ((seed + 2) % 5) as i32);
        let attacker = if seed % 2 == 0 { Team::Player } else { Team::Enemy };
        let rot = (seed % 6) as usize;
        // The roster: 90 Amok, 91 Taunt, 92 Control warriors 30/5, 93 plain warrior 30/5,
        // 94 the 200 HP bag, 95 the Life healer; the rotation moves each unit's seat.
        let roster: Vec<UnitDef> = (0..6)
            .map(|i| {
                let id = 90 + i as u32;
                match i {
                    0 => bonus(id, Bonus::Amok, warrior(id, 30, 5)),
                    1 => bonus(id, Bonus::Taunt, warrior(id, 30, 5)),
                    2 => bonus(id, Bonus::Control, warrior(id, 30, 5)),
                    3 => warrior(id, 30, 5),
                    4 => UnitDef { hits: 200, ..warrior(id, 10, 0) },
                    _ => mage(id, 20, MagicSchool::Life, MagicDirection::ToAlly),
                }
            })
            .collect();
        let mut c = match Arc::try_unwrap(content_with(roster, Formation::WIDE)) {
            Ok(c) => c,
            Err(_) => unreachable!("freshly made"),
        };
        c.options.build = BETA;
        c.options.drain_rule = BETA.drain_rule();
        (c.options.amok_rounds, c.options.taunt_rounds, c.options.control_rounds) = rounds;
        let c = Arc::new(c);
        let seat = |k: usize| 90 + ((rot + k) % 6) as u32;
        let player = [(seat(0), f(2)), (seat(1), f(3)), (seat(2), b(2))];
        let enemies = [(seat(3), f(1)), (seat(4), f(2)), (seat(5), b(2))];
        let mut bt = prepared(&c, &player, &enemies, attacker);
        let outcome = bt.auto_play_to_end();
        assert_ne!(outcome, Outcome::Ongoing, "seed {seed}: the battle ends");
        assert!(bt.round <= c.options.battle_end_turn as u32, "seed {seed}: round {}", bt.round);
    }
}

#[test]
fn beta_a_recorded_act_is_the_players_for_the_unit_his_mark_gives_him() {
    // beta 0x47a6813: a controlled enemy acts by the player's recorded acts; his own unit under
    // Amok does not, and the computer's move for it is a legal one.
    use crate::rules::recording::actions::{try_apply_battle, BattleAct};
    let mut bt = on_build(BETA, vec![warrior(10, 30, 5)], &[(10, f(2))], &[(18, f(1)), (18, f(3))]);
    bt.current = Some(1);
    bt.fighters[1].actions = 1;
    assert!(try_apply_battle(&mut bt.clone(), &BattleAct::Pass).is_err(), "the enemy's own turn");
    bt.fighters[1].mark = Some(Mark { kind: MarkKind::Control, until: 0, by: 0 });
    assert_eq!(try_apply_battle(&mut bt.clone(), &BattleAct::Pass), Ok(()), "controlled by the player");
    let report = bt.max_choice(MaxBudget::fixed(6, 20_000)).unwrap();
    assert!(bt.max_move_is_legal(report.choice), "the mark's plan is a legal move");
    bt.current = Some(0);
    bt.fighters[0].actions = 1;
    bt.fighters[0].mark = Some(Mark { kind: MarkKind::Amok, until: 0, by: 1 });
    assert!(try_apply_battle(&mut bt.clone(), &BattleAct::Pass).is_err(), "an Amok unit is nobody's");
    let report = bt.max_choice(MaxBudget::fixed(6, 20_000)).unwrap();
    assert!(bt.max_move_is_legal(report.choice), "the mark's plan is a legal move");
}

// --- the Community Update beta 1.2.1's Suicide: the blow ends at the site (part 5) -------------

#[test]
fn beta_suicide_removes_its_unit_at_once_in_melee_shot_and_magic() {
    // Beta (0x4791dcd): after its hostile hit the Suicide unit is removed at once by the
    // game's own removal routine (0x489f50) — off its side's list, off its cell, the living
    // count down, `suicided` never set — where 1.2 lets it wait in the list until a counter
    // blow or the next turn's tick removes it (community_row16_a). The blow's own damage and
    // the target's state stay as they are.
    // Melee: the hit lands, the attacker is gone, the battle goes on with the other unit.
    let mut bt = on_build(BETA, vec![bonus(66, Bonus::Suicide, warrior(66, 30, 0))], &[(66, f(2)), (10, f(3))], &[(18, f(2)), (18, f(3))]);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.amount, hit.killed, hit.actor_died, hit.counter), (30, false, true, None));
    let f0 = &bt.fighters[0];
    assert_eq!((f0.alive(), f0.listed(), f0.suicided, f0.hp), (false, false, false, 0));
    assert_eq!(bt.at(Team::Player, f(2)), None, "the cell is free");
    assert_eq!(bt.living(Team::Player).count(), 1, "the side's list lost it");
    assert_eq!(bt.active(), Some(1), "the turn goes on");
    assert!(bt.log.iter().any(|l| l.contains("gives its life")), "the log line stays");
    // Shot: the same from the back row. The front-row ally keeps it there: the battle-window
    // fix of 4d2141 moves a lone back row into the front.
    let mut bt = on_build(BETA, vec![bonus(67, Bonus::Suicide, shooter(67, 30)), warrior(10, 30, 5)], &[(67, b(2)), (10, f(0))], &[(18, f(2))]);
    let hit = bt.act(2).unwrap();
    assert!(hit.amount > 0 && hit.actor_died && !hit.killed);
    let f0 = &bt.fighters[0];
    assert_eq!((f0.alive(), f0.listed(), f0.suicided), (false, false, false));
    assert_eq!(bt.at(Team::Player, b(2)), None, "the cell is free");
    // Magic: a curse of a Suicide Death mage removes the mage too (the site is after Drying
    // and the mage's poison, before everything that follows). The ally keeps the mage in the
    // back row, from where a mage reaches every enemy.
    let mut bt = on_build(BETA, vec![bonus(68, Bonus::Suicide, mage(68, 30, MagicSchool::Death, MagicDirection::ToEnemy)), warrior(10, 30, 5)], &[(68, b(2)), (10, f(0))], &[(18, f(3))]);
    let hit = bt.act(2).unwrap();
    assert_eq!((hit.kind, hit.actor_died), (ActionKind::Curse, true));
    let f0 = &bt.fighters[0];
    assert_eq!((f0.alive(), f0.listed(), f0.suicided), (false, false, false));
    assert_eq!(bt.outcome(), Outcome::Ongoing, "the enemy stands");
}

#[test]
fn beta_suicide_attacker_takes_no_counter_blow() {
    // Beta (0x48b5a5): the blow ends at the Suicide site, before the target's counter blow —
    // the removed attacker is not hit back, and the counterblower's blow never lands. 1.2:
    // the waiting unit takes the counter blow, and the counter blow removes it (row16).
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 30, 0));
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 300, ..warrior(126, 25, 0) });
    let mut bt = on_build(BETA, vec![bomber.clone(), chief.clone()], &[(66, f(2)), (10, f(3))], &[(126, f(2))]);
    let hit = bt.act(2).unwrap();
    assert_eq!(hit.counter, None, "no counter blow");
    assert!(!bt.log.iter().any(|l| l.contains("hits back")), "no counter blow in the log");
    assert!(!bt.fighters[0].listed(), "the attacker is gone");
    assert_eq!(bt.fighters[2].hp, 270, "the counterblower took only the blow");
    // 1.2: the waiting unit is hit back for 0 and removed by the counter blow.
    let mut bt = on_build(TWELVE, vec![bomber, chief], &[(66, f(2)), (10, f(3))], &[(126, f(2))]);
    let hit = bt.act(2).unwrap();
    assert_eq!(hit.counter, Some(0));
    assert!(!bt.fighters[0].listed());
}

#[test]
fn beta_suicide_attacker_keeps_no_vampirism_heal() {
    // Beta (0x48b5a5): the blow ends at the Suicide site, before the attacker's vampirism
    // (the melee chain's step 11): the removed attacker takes no HP back. 1.2: its vampirism
    // gives it HP while it waits (row16). The magic strike's vampirism is an exception: it
    // runs before the chain, inside the spell's own application, and stays.
    let leech = || UnitDef { vampirism: 50, ..bonus(66, Bonus::Suicide, warrior(66, 30, 0)) };
    let mut bt = on_build(BETA, vec![leech()], &[(66, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.act(2).unwrap();
    let f0 = &bt.fighters[0];
    assert_eq!((f0.hp, f0.alive(), f0.listed()), (0, false, false), "no heal: gone at 0 HP");
    // 1.2: the 50% vampirism on the 30 blow gives the waiting unit 15 HP back.
    let mut bt = on_build(TWELVE, vec![leech()], &[(66, f(2)), (10, f(3))], &[(18, f(2))]);
    bt.act(2).unwrap();
    assert_eq!((bt.fighters[0].hp, bt.fighters[0].suicided), (15, true));
    // The magic strike: the spell's own vampirism (the Death school's strike heals the caster)
    // runs before the chain, inside the spell's application, in both builds — but the Suicide
    // site zeroes the HP after it, so the heal leaves no trace in the end; the builds differ in
    // what stays of the mage. The ally keeps the mage in the back row; the weakened enemy
    // turns the spell into a strike.
    let leecher = UnitDef { vampirism: 50, ..bonus(68, Bonus::Suicide, mage(68, 30, MagicSchool::Death, MagicDirection::ToEnemy)) };
    let mut bt = on_build(BETA, vec![leecher.clone(), warrior(10, 30, 5)], &[(68, b(2)), (10, f(0))], &[(18, f(3))]);
    bt.fighters[2].mods.attack = -5;
    let hit = bt.act(2).unwrap();
    let f0 = &bt.fighters[0];
    assert_eq!(hit.kind, ActionKind::Strike, "the weakened target is struck");
    assert_eq!((f0.hp, f0.listed(), f0.suicided), (0, false, false), "the site takes it at 0 HP");
    assert!(bt.fighters[2].hp < 200, "the strike landed");
    // 1.2: the blow goes on; the mage waits off the field, the heal covered by the zero.
    let mut bt = on_build(TWELVE, vec![leecher, warrior(10, 30, 5)], &[(68, b(2)), (10, f(0))], &[(18, f(3))]);
    bt.fighters[2].mods.attack = -5;
    bt.act(2).unwrap();
    let f0 = &bt.fighters[0];
    assert_eq!((f0.hp, f0.suicided, f0.regen), (0, true, -99), "the blow went on: it waits");
}

#[test]
fn beta_suicide_blow_kills_a_fate_gift_target_for_good() {
    // Beta (0x48b5a5): the on-hit block never runs for the Suicide blow, so FateGift does not
    // save the target at 0 HP: it dies for good, the hit counts as a kill, and the FateGift
    // itself is never consumed. 1.2: the save spares it at the +20% max HP (0x48a9f1).
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 60, 0));
    let lucky = bonus(94, Bonus::FateGift, UnitDef { hits: 40, ..warrior(94, 20, 4) });
    let mut bt = on_build(BETA, vec![bomber.clone(), lucky.clone()], &[(66, f(2))], &[(94, f(3))]);
    let hit = bt.act(1).unwrap();
    assert!(hit.killed && hit.actor_died, "the kill counts, the attacker is gone");
    let t = &bt.fighters[1];
    assert!(!t.alive() && !t.listed(), "the target dies for good");
    assert!(t.base.bonuses.contains(&Bonus::FateGift), "the save never ran: it is not consumed");
    // 1.2: the blow kills, FateGift saves it at 40 + 20% and consumes itself.
    let mut bt = on_build(TWELVE, vec![bomber, lucky], &[(66, f(2))], &[(94, f(3))]);
    let hit = bt.act(1).unwrap();
    assert!(!hit.killed && hit.actor_died);
    let t = &bt.fighters[1];
    assert!(t.alive() && t.hp == 48, "spared by fate");
    assert!(!t.base.bonuses.contains(&Bonus::FateGift), "the save is consumed");
}

#[test]
fn beta_suicide_blow_leaves_no_stun_and_no_neutralize_on_the_target() {
    // Beta (0x48b5a5): the blow ends at the Suicide site, before Stun and the on-hit block:
    // the surviving target takes no initiative loss and keeps its bonuses. 1.2: the waiting
    // attacker still Stuns (−30% of the initiative) and Neutralizes (the bonuses go).
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 30, 0));
    let lucky = bonus(88, Bonus::FateGift, UnitDef { hits: 300, ..warrior(88, 1, 20) });
    let struck = |build: Build| {
        let mut bt = on_build(build, vec![bomber.clone(), lucky.clone()], &[(66, f(2))], &[(88, f(2))]);
        bt.fighters[0].base.bonuses.push(Bonus::Stun);
        bt.fighters[0].base.bonuses.push(Bonus::Neutralize);
        let hit = bt.act(1).unwrap();
        (hit.killed, bt.fighters[1].mods.initiative, bt.fighters[1].base.bonuses.contains(&Bonus::FateGift))
    };
    assert_eq!(struck(BETA), (false, 0, true), "no Stun, no Neutralize");
    assert_eq!(struck(TWELVE), (false, -3, false), "1.2: the waiting blow still lands them");
}

#[test]
fn beta_suicide_of_a_last_unit_ends_the_battle() {
    // Beta (0x489f50, 0x48b67b): the side whose last unit gives its life is gone at once and
    // the end check ends the battle there — no waiting turn for a removed unit. 1.2: the
    // waiting unit keeps its side in the battle until the next turn's tick (row16).
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 30, 0));
    let mut bt = on_build(BETA, vec![bomber.clone()], &[(66, f(2))], &[(18, f(2)), (18, f(3))]);
    bt.act(1).unwrap();
    assert_eq!((bt.outcome(), bt.end_reason(), bt.active()), (Outcome::Defeat, Some(EndReason::Wiped), None), "the side is gone");
    // 1.2: the waiting unit holds its side in the battle.
    let mut bt = on_build(TWELVE, vec![bomber], &[(66, f(2))], &[(18, f(2)), (18, f(3))]);
    bt.act(1).unwrap();
    assert_eq!(bt.outcome(), Outcome::Ongoing);
    // Both sides' last units: the blow kills the enemy's last one and the attacker gives its
    // life — both sides are gone; the battle ends as a defeat (a beaten player stays beaten).
    let killer = bonus(66, Bonus::Suicide, warrior(66, 60, 0));
    let mut bt = on_build(BETA, vec![killer], &[(66, f(2))], &[(10, f(2))]);
    let hit = bt.act(1).unwrap();
    assert!(hit.killed && hit.actor_died, "the kill counts, the attacker is gone");
    assert_eq!((bt.living(Team::Player).count(), bt.living(Team::Enemy).count()), (0, 0));
    assert_eq!((bt.outcome(), bt.end_reason()), (Outcome::Defeat, Some(EndReason::Wiped)));
}

#[test]
fn beta_suicide_splash_hits_no_neighbour() {
    // Beta (0x48b5a5): the blow ends at the Suicide site, before the Splash recording: the
    // neighbours take nothing and no Splash follow-up runs. 1.2: the waiting attacker still
    // splashes its neighbours (row35).
    let bomber = bonus(66, Bonus::Suicide, warrior(66, 50, 0));
    let fight = |build: Build| {
        let mut bt = on_build(build, vec![bomber.clone()], &[(66, f(2))], &[(18, f(1)), (18, f(2)), (18, f(3))]);
        bt.fighters[0].base.bonuses.push(Bonus::Splash);
        let hit = bt.act(2).unwrap();
        (hit.amount, hit.splash.clone(), [bt.fighters[1].hp, bt.fighters[3].hp], bt.fighters[0].listed())
    };
    let (amount, splash, neighbours, listed) = fight(BETA);
    assert!(amount > 0 && splash.is_empty(), "the blow lands, the splash never records");
    assert_eq!(neighbours, [200, 200], "the neighbours take nothing");
    assert!(!listed, "the attacker is gone");
    let (amount, splash, neighbours, _) = fight(TWELVE);
    assert_eq!(amount, 40, "1.2: the same blow");
    assert_eq!(splash, vec![(1, 19), (3, 19)], "the neighbours are hit");
    assert_eq!(neighbours, [181, 181]);
}

#[test]
fn beta_suicide_leaves_no_stale_mark_or_record_behind() {
    // Beta (0x48b5a5, 0x47a65e6): the removed attacker leaves nothing behind. No Amok mark
    // goes on its target (the mark block checks the actor is alive); the target's Redirect
    // and LifeDebt keep working around the gone attacker; its cell and its side's list hold
    // no index to it any more.
    // The mark: an Amok Suicide warrior's blow marks nothing — its author is down at once.
    let mut bt = on_build_rounds(BETA, (0, 0, 0), vec![bonus(90, Bonus::Amok, warrior(90, 50, 0))], &[(90, f(2))], &[(18, f(1))]);
    bt.fighters[0].base.bonuses.push(Bonus::Suicide);
    bt.act(1).unwrap();
    assert_eq!(bt.fighters[1].mark, None, "the author is down: no mark");
    assert!(!bt.fighters[0].listed());
    // The Redirect: the blow goes to the Redirect unit as usual, the attacker is gone.
    let redir = bonus(88, Bonus::Redirect, UnitDef { hits: 50, ..warrior(88, 1, 0) });
    let mut bt = on_build(BETA, vec![bonus(87, Bonus::Suicide, warrior(87, 30, 0)), redir, warrior(89, 1, 0)], &[(87, f(0))], &[(88, f(0)), (89, f(2))]);
    bt.melee_case(0, 2, ActionKind::Melee, &mut None);
    assert_eq!((bt.fighters[1].hp, bt.fighters[2].hp), (5, 50), "the Redirect unit took the blow");
    assert!(!bt.fighters[0].listed(), "the attacker is gone");
    // The LifeDebt: the target's debt settles at its regeneration as usual, around the gone
    // attacker.
    let big = bonus(88, Bonus::LifeDebt, UnitDef { hits: 300, regen: 10, ..warrior(88, 1, 0) });
    let mut bt = on_build(BETA, vec![bonus(87, Bonus::Suicide, warrior(87, 100, 0)), big], &[(87, f(0))], &[(88, f(2))]);
    bt.melee_case(0, 1, ActionKind::Melee, &mut None);
    let f = &bt.fighters[1];
    assert_eq!((f.hp, f.debt, f.owed, f.regen), (300, 100, 33, -23), "the debt settles as any hit's");
    assert!(!bt.fighters[0].listed());
    bt.regenerate(1);
    let f = &bt.fighters[1];
    assert_eq!((f.hp, f.debt, f.owed, f.regen), (230, 0, 0, 10), "the settlement runs");
}

#[test]
fn beta_whole_battles_of_suicide_units_end() {
    // The whole battle of Suicide units with the AI on both sides: every setup ends, by arms
    // or at the turn limit. A removed attacker is off the AI's search and the cell map at
    // once, so the battle never stalls on it. The battle is deterministic (no RNG), so the
    // seeds pick the setups, not chances: who attacks first and which of the six units
    // stands where rotate.
    for seed in 0..12u32 {
        let attacker = if seed % 2 == 0 { Team::Player } else { Team::Enemy };
        let rot = (seed % 6) as usize;
        // The roster: 90, 91 Suicide warriors and shooters 30, 92 plain warrior 30/5, 93 the
        // 200 HP bag, 94 the Life healer, 95 the Suicide Death mage; the rotation moves the
        // seats.
        let roster: Vec<UnitDef> = (0..6)
            .map(|i| {
                let id = 90 + i as u32;
                match i {
                    0 => bonus(id, Bonus::Suicide, warrior(id, 30, 5)),
                    1 => bonus(id, Bonus::Suicide, shooter(id, 30)),
                    2 => warrior(id, 30, 5),
                    3 => UnitDef { hits: 200, ..warrior(id, 10, 0) },
                    4 => mage(id, 20, MagicSchool::Life, MagicDirection::ToAlly),
                    _ => bonus(id, Bonus::Suicide, mage(id, 30, MagicSchool::Death, MagicDirection::ToEnemy)),
                }
            })
            .collect();
        let mut c = match Arc::try_unwrap(content_with(roster, Formation::WIDE)) {
            Ok(c) => c,
            Err(_) => unreachable!("freshly made"),
        };
        c.options.build = BETA;
        c.options.drain_rule = BETA.drain_rule();
        let c = Arc::new(c);
        let seat = |k: usize| 90 + ((rot + k) % 6) as u32;
        let player = [(seat(0), f(2)), (seat(1), f(3)), (seat(2), b(2))];
        let enemies = [(seat(3), f(1)), (seat(4), f(2)), (seat(5), b(2))];
        let mut bt = prepared(&c, &player, &enemies, attacker);
        let outcome = bt.auto_play_to_end();
        assert_ne!(outcome, Outcome::Ongoing, "seed {seed}: the battle ends");
        assert!(bt.round <= c.options.battle_end_turn as u32, "seed {seed}: round {}", bt.round);
    }
}

#[test]
fn beta_god_keeps_a_players_suicide_unit_alive() {
    // The `god` exception stays on beta: the player's Suicide unit gives no life and the blow
    // goes on past the site (0x4791dcd) — the counter blow and all. The cheat guards the
    // player's side only: an enemy's Suicide unit is removed even under it.
    let kamikaze = bonus(62, Bonus::Suicide, warrior(62, 50, 0));
    let chief = bonus(126, Bonus::Counterblow, UnitDef { hits: 300, ..warrior(126, 25, 0) });
    let mut bt = on_build(BETA, vec![kamikaze, chief], &[(62, f(2)), (10, f(3))], &[(126, f(2))]);
    bt.god = true;
    let hit = bt.act(2).unwrap();
    let f0 = &bt.fighters[0];
    assert_eq!((f0.hp, f0.alive(), f0.suicided, f0.listed()), (50, true, false, true), "the unit keeps its life");
    assert_eq!(hit.counter, Some(0), "the chain went on: the counter blow landed, for 0 under god");
    assert_eq!(bt.outcome(), Outcome::Ongoing, "the battle goes on");
    // The enemy's Suicide attacker gives its life even under `god`.
    let mut bt = on_build(BETA, vec![bonus(62, Bonus::Suicide, warrior(62, 50, 0))], &[(10, f(3))], &[(62, f(2))]);
    bt.god = true;
    bt.current = Some(1);
    bt.fighters[1].actions = 1;
    bt.act(0).unwrap();
    assert!(!bt.fighters[1].listed(), "the enemy's Suicide unit is removed");
    assert_eq!(bt.outcome(), Outcome::Victory, "its side is gone");
}

/// The beta's FateGift (beta: 0xc33749): 25% of what the unit began with on attacks, defences,
/// magic power, max HP and regeneration, +25 on the protections up to 99; 1.2 keeps its own.
#[test]
fn beta_fate_gift_gives_a_quarter_of_the_units_own_stats() {
    let lucky = || bonus(95, Bonus::FateGift, UnitDef { hits: 40, attack_shot: 30, defence_shot: 9, regen: 10, ..warrior(95, 20, 8) });
    let fight = |build: Build| on_build(build, vec![lucky(), hammer()], &[(69, f(2))], &[(95, f(2))]);
    let stats = |bt: &Battle| {
        let t = &bt.fighters[1];
        let b = &t.base;
        (b[Stat::AttackBlow], b[Stat::AttackShot], b[Stat::DefenceBlow], b[Stat::DefenceShot], t.max_hp(), t.regen)
    };
    let mut bt = fight(BETA);
    assert!(!bt.act(1).unwrap().killed);
    assert_eq!(stats(&bt), (25, 37, 10, 11, 50, 12), "20, 30, 8, 9, 40, 10 and a quarter of each");
    let t = &bt.fighters[1];
    assert_eq!((t.hp, t.actions, t.mods.initiative, t.stats[Stat::ProtectLife]), (50, 1, 5, 25));
    turn_of(&mut bt, 0);
    assert!(bt.act(1).unwrap().killed, "only once");
    let mut bt = fight(TWELVE);
    assert!(!bt.act(1).unwrap().killed);
    assert_eq!(stats(&bt), (20, 30, 8, 9, 48, 30), "1.2: max HP +20%, regeneration +20");
    // The quarter is of the unit's own stats, whatever the battle made of them since; it is the
    // same after a shot and after a spell, and a magic power grows too.
    for shot in [false, true] {
        let mut bt = fight(BETA);
        let t = &mut bt.fighters[1];
        (t.base[Stat::AttackBlow], t.base[Stat::DefenceBlow], t.power) = (4, -6, 7);
        (t.own.power, t.own.regen, t.hp) = (-10, -7, 0);
        bt.on_hit(0, 1, 1, shot);
        let t = &bt.fighters[1];
        assert_eq!((t.base[Stat::AttackBlow], t.base[Stat::DefenceBlow], t.power, t.regen), (9, -4, 5, 9), "toward zero below 0 too");
    }
}

#[test]
fn beta_fate_gift_caps_the_protections_and_the_regeneration_at_99() {
    let lucky = bonus(95, Bonus::FateGift, UnitDef { regen: 40, ..warrior(95, 20, 8) });
    for (now, then, regen, regen_then) in [(70, 95, 85, 95), (80, 99, 95, 99), (99, 99, 99, 99), (120, 120, 130, 130)] {
        let mut bt = on_build(BETA, vec![lucky.clone()], &[(10, f(2))], &[(95, f(2))]);
        let t = &mut bt.fighters[1];
        (t.base[Stat::ProtectDeath], t.regen, t.hp) = (now, regen, 0);
        bt.on_hit(0, 1, 1, false);
        let t = &bt.fighters[1];
        assert_eq!((t.base[Stat::ProtectDeath], t.regen), (then, regen_then), "from {now} and {regen}");
    }
}

/// The quarter is taken before the beta's Bastion doubling in a strong building (0x479038a).
#[test]
fn beta_fate_gift_takes_its_quarter_before_the_bastions_doubling() {
    let tower = bonus(95, Bonus::Bastion, warrior(95, 20, 8));
    let mut c = Arc::try_unwrap(content_with(vec![tower], Formation::WIDE)).unwrap_or_else(|_| unreachable!("freshly made"));
    c.options.build = BETA;
    let mut bt = prepared(&Arc::new(c), &[(10, f(2))], &[(95, f(2))], Team::Player);
    bt.set_building_defence(Team::Enemy, 10);
    bt.begin();
    let t = &mut bt.fighters[1];
    assert_eq!((t.base[Stat::AttackBlow], t.own.attack_blow), (40, 20), "doubled, the memory is not");
    t.base.bonuses = vec![Bonus::FateGift];
    t.hp = 0;
    bt.on_hit(0, 1, 1, false);
    assert_eq!(bt.fighters[1].base[Stat::AttackBlow], 45);
}

#[test]
fn beta_bastion_gets_the_garrison_shot_fix_at_defence_ten() {
    // beta: 0x4790e01, the test of 0xc2651a widened to Bastion: each turn start at a building
    // defence of exactly 10 the attack modifier gains the AS.
    let wall = || UnitDef { bonus: Some(Bonus::Bastion), attack_shot: 7, ..warrior(30, 10, 4) };
    let modifier = |build: Build, defence: i32| {
        let mut c = Arc::try_unwrap(content_with(vec![wall()], Formation::WIDE)).expect("freshly made");
        c.options.build = build;
        c.options.drain_rule = build.drain_rule();
        let mut bt = prepared(&Arc::new(c), &[(30, f(0))], &[(18, f(0))], Team::Player);
        bt.set_building_defence(Team::Player, defence);
        bt.begin();
        bt.fighters[0].mods.attack
    };
    assert_eq!((modifier(BETA, 10), modifier(BETA, 11), modifier(BETA, 9)), (7, 0, 0));
    assert_eq!(modifier(TWELVE, 10), 0, "1.2: Garrison only");
}

#[test]
fn beta_eternal_gift_gives_no_attack_to_a_kind_without_one() {
    // beta: 0x47a3c80: the kind's own AB, else its AS, else nothing.
    let saint = || bonus(55, Bonus::EternalGift, mage(55, 40, MagicSchool::Death, MagicDirection::ToAlly));
    let gained = |build: Build, blow: i32, shot: i32| {
        let target = UnitDef { attack_shot: shot, ..warrior(88, blow, 2) };
        let mut bt = on_build(build, vec![saint(), target], &[(55, b(2)), (88, f(0))], &[(18, f(5))]);
        bt.apply_buff(0, 1, Buff { attack: 9, ..Default::default() });
        let s = &bt.fighters[1].base;
        (s[Stat::AttackBlow] - blow, s[Stat::AttackShot] - shot)
    };
    for build in [BETA, TWELVE] {
        assert_eq!(gained(build, 5, 3), (9, 0));
        assert_eq!(gained(build, 0, 3), (0, 9));
    }
    assert_eq!(gained(BETA, 0, 0), (0, 0));
    assert_eq!(gained(TWELVE, 0, 0), (0, 9));
}
