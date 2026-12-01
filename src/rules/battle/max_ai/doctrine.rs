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
    if b.fighters[a].team == b.fighters[t].team {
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
