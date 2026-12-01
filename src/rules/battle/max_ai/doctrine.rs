//! The lab's doctrine for «Максимум» (`MaxBudget::doctrine`, the lab spec flag `doc`): a threat
//! map, and target rules that pick between moves the search scores as tied (the root's
//! tie-break) or, on a lost position, as the best rollout. Lab only: the game's choices do not
//! use it.
//!
//! The threat map is built from the rules' own reach: `option_at` for every cell a unit can
//! stand on next turn (its cell and `moves`), so it sees the enemy's archers, mages and the
//! long strike as the battle would. `moves` lists the cells of any unit, not only the active
//! one's, so the map needs no active unit (checked by the `threat_map_*` test).

use super::*;

/// Per fighter index: what it takes next turn and what it can deal.
pub(super) struct Doctrine {
    /// The damage the fighter's enemies can deal it next turn, summed over them (a heal or
    /// a bless on it is worth more where this reaches its HP).
    pub(super) threat: Vec<i64>,
    /// The most damage the fighter can deal next turn to any standing opponent.
    pub(super) output: Vec<i64>,
}

impl Doctrine {
    /// The threat map of `b`, from one pass over every pair of fighters.
    pub(super) fn new(b: &Battle) -> Doctrine {
        let n = b.fighters.len();
        let dmg: Vec<Vec<i64>> = (0..n).map(|a| (0..n).map(|t| best_damage(b, a, t)).collect()).collect();
        let threat = (0..n).map(|t| (0..n).filter(|&e| b.fighters[e].team != b.fighters[t].team).map(|e| dmg[e][t]).sum()).collect();
        let output = (0..n).map(|a| dmg[a].iter().copied().max().unwrap_or(0)).collect();
        Doctrine { threat, output }
    }
}

/// The most damage fighter `a` can deal `t` next turn from its cell or any cell it can move to
/// (0 for an ally, or when either is not standing).
fn best_damage(b: &Battle, a: usize, t: usize) -> i64 {
    let standing = |f: usize| b.fighters[f].alive() && !b.fighters[f].surrendered;
    if b.fighters[a].team == b.fighters[t].team || !standing(a) || !standing(t) {
        return 0;
    }
    let mut cells = b.moves(a);
    cells.push(b.fighters[a].slot);
    cells
        .into_iter()
        .filter_map(|s| b.option_at(a, s, t))
        .filter(|k| matches!(k, ActionKind::Melee | ActionKind::LongStrike | ActionKind::Shot | ActionKind::Strike))
        .filter_map(|k| match b.preview(a, t, k) {
            Preview::Damage(d) => Some(d.max(0) as i64),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// The doctrine's score of `m`, an action of the active unit `actor` (higher is better):
/// a heal or bless on an ally that the threat reaches to its HP is first (more threat, more
/// score), a curse on an enemy next, a damaging blow by the share of the target's output it
/// takes, and a kill of a target with output first of all. A step or a pass scores 0.
pub(super) fn score(b: &Battle, actor: usize, m: MaxMove, doc: &Doctrine) -> i64 {
    let Some(Plan::Act(t, kind)) = m.0 else { return 0 };
    let hp = b.fighters[t].hp.max(1) as i64;
    let (threat, output) = (doc.threat[t], doc.output[t]);
    match kind {
        ActionKind::Heal | ActionKind::Bless => {
            if threat >= hp {
                3_000_000 + threat
            } else {
                1_000_000 + 1000 * threat / hp
            }
        }
        ActionKind::Curse => 1_000_000 + output,
        ActionKind::Melee | ActionKind::LongStrike | ActionKind::Shot | ActionKind::Strike => match b.preview(actor, t, kind) {
            Preview::Damage(d) if d as i64 >= hp => 2_000_000 + output,
            Preview::Damage(d) => output * d.max(0) as i64 / hp,
            _ => 0,
        },
    }
}

/// The lost-position pick under `LostPlay::BestRollout` with the doctrine: among the depth-1
/// moves whose exact score is within the tie slack of the best, the one with the highest
/// doctrine score; the earliest on a tie. `None` without moves.
pub(super) fn lost_pick(b: &Battle, actor: usize, moves: &[MaxMove], values: &[i64]) -> Option<(MaxMove, i64)> {
    let floor = values.iter().copied().max()? - b.tie_epsilon();
    let doc = Doctrine::new(b);
    let mut pick: Option<(usize, i64)> = None;
    for (i, (&m, &v)) in moves.iter().zip(values).enumerate() {
        if v < floor {
            continue;
        }
        let s = score(b, actor, m, &doc);
        if pick.is_none_or(|(_, ps)| s > ps) {
            pick = Some((i, s));
        }
    }
    pick.map(|(i, _)| (moves[i], values[i]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::content::Content;

    /// A battle of the demo's units: the player's `ours` then the enemy's `theirs`, each as
    /// (unit id, slot), begun.
    fn battle(ours: &[(u32, Slot)], theirs: &[(u32, Slot)]) -> Battle {
        let c = Arc::new(Content::builtin());
        let squad: Vec<Unit> = ours.iter().map(|&(id, s)| Unit::new(&c, UnitId(id), s)).collect();
        let p: Vec<_> = squad.iter().enumerate().collect();
        let e: Vec<Unit> = theirs.iter().map(|&(id, s)| Unit::new(&c, UnitId(id), s)).collect();
        let mut b = Battle::new(c.clone(), &p, &e, Team::Player);
        b.begin();
        b
    }

    const FRONT2: Slot = Slot::new(Row::Front, 2);
    const BACK2: Slot = Slot::new(Row::Back, 2);

    #[test]
    fn a_shooter_threatens_a_back_row_ally_and_nobody_reaches_a_healer_only_side() {
        // Player: a healer in front, a knight in the back row. Enemy: an archer (a shooter).
        let b = battle(&[(7, FRONT2), (1, BACK2)], &[(5, FRONT2)]);
        let doc = Doctrine::new(&b);
        let knight = 1;
        assert!(doc.threat[knight] > 0, "an enemy archer must threaten the back-row knight");
        // Enemy side with only a healer (no damage at all): nothing threatens the knight.
        let calm = battle(&[(7, FRONT2), (1, BACK2)], &[(7, FRONT2)]);
        let doc = Doctrine::new(&calm);
        assert_eq!(doc.threat[knight], 0, "a healer deals no damage, so no threat");
        assert_eq!(doc.output[knight], 0);
    }

    #[test]
    fn a_dead_enemy_contributes_no_threat() {
        let mut b = battle(&[(7, FRONT2), (1, BACK2)], &[(5, FRONT2)]);
        let archer = b.fighters.iter().position(|f| f.team != Team::Player).unwrap();
        b.fighters[archer].hp = 0;
        let doc = Doctrine::new(&b);
        assert_eq!(doc.threat[1], 0, "a dead archer must not threaten");
        assert_eq!(doc.output[archer], 0, "a dead archer has no output");
    }

    #[test]
    fn a_heal_on_the_ally_that_would_die_beats_a_heal_on_a_safe_one() {
        // Player: a healer (fighter 0) and two knights (1 and 2); the enemy's archer threatens
        // fighter 1 with twice its HP and nothing reaches fighter 2.
        let b = battle(&[(7, FRONT2), (1, BACK2), (1, Slot::new(Row::Back, 3))], &[(5, FRONT2)]);
        let (dying, safe) = (1, 2);
        let mut threat = vec![0; b.fighters.len()];
        threat[dying] = 2 * b.fighters[dying].hp.max(1) as i64;
        let doc = Doctrine { threat, output: vec![0; b.fighters.len()] };
        let heal = |t: usize| MaxMove(Some(Plan::Act(t, ActionKind::Heal)));
        assert!(score(&b, 0, heal(dying), &doc) > score(&b, 0, heal(safe), &doc));
    }
}
