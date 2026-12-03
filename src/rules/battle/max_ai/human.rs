//! The human rollout policy's rules (the lab's `max:<nodes>:human`, [`RolloutPolicy::Human`]).
//! Analysis only: the game never reaches this (`MaxBudget::GAME` keeps the original policy).
//!
//! The rules were derived on half of the recorded installs (`battles-2026-11-30.csv`, the even
//! ones in sorted order) and checked on the other half (`tools/stats/max_human_rules.py`):
//!
//! - heal: where the original AI heals, the human heals the ally with the lowest share of its HP
//!   left (81.7% of the derivation half's heals, 79.7% of the check half's, against the original's
//!   72% and 63%);
//! - curse: where the original AI curses, the human curses the enemy with the most tactical value
//!   per HP left (53.0% of the derivation half's curses, 59.5% of the check half's, against the
//!   original's 49.3% and 52.1%);
//! - pass: no rule held on both halves (the rollout scores of a human pass against the original's
//!   action are mostly equal, and the few differences go both ways), so the pass stays the
//!   original's.
//!
//! Ties go to the lower target index, as the original's order does.

use super::*;

/// The human rule's plan for the active unit, given the original AI's `plan`; `None` keeps it.
pub(super) fn human_rules(b: &Battle, plan: Plan) -> Option<Plan> {
    let Plan::Act(_, kind) = plan else { return None };
    let id = b.active()?;
    let opts = b.all_options(id);
    match kind {
        ActionKind::Heal => heal_target(b, &opts).map(|t| Plan::Act(t, ActionKind::Heal)),
        ActionKind::Curse => curse_target(b, &opts).map(|t| Plan::Act(t, ActionKind::Curse)),
        _ => None,
    }
}

/// The heal target: the ally with the lowest share of its HP left.
pub(super) fn heal_target(b: &Battle, opts: &[(usize, ActionKind)]) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for &(t, k) in opts {
        if !matches!(k, ActionKind::Heal) {
            continue;
        }
        let f = &b.fighters[t];
        let share = f.hp as f64 / f.max_hp().max(1) as f64;
        if best.is_none_or(|(_, s)| share < s) {
            best = Some((t, share));
        }
    }
    best.map(|(t, _)| t)
}

/// The curse target: the enemy with the most tactical value per HP left.
fn curse_target(b: &Battle, opts: &[(usize, ActionKind)]) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for &(t, k) in opts {
        if !matches!(k, ActionKind::Curse) {
            continue;
        }
        let f = &b.fighters[t];
        let per_hp = f.tactical as f64 / f.hp.max(1) as f64;
        if best.is_none_or(|(_, s)| per_hp > s) {
            best = Some((t, per_hp));
        }
    }
    best.map(|(t, _)| t)
}
