//! «Максимум»'s mop-up heal: once the battle is won and one enemy unit is left, Max's fighters
//! pass instead of finishing it, while the healer heals the wounded; then it finishes.
//!
//! Razdor's own rule (the owner's request, 2026-12-03, backlog 1716), not the original's and
//! not from the original's addresses. It applies only when every condition holds: the
//! campaign stakes (a quick fight keeps its quick finish), exactly one standing enemy unit
//! with no heal, that unit cannot kill any of ours this round and each of its hits is below
//! the heal our healer gives, and a standing healer can heal a wounded ally. For the player's
//! side the rule has no round limit: the owner's decision (2026-12-04), "no cap; if the game
//! lasts longer than 25 rounds they will still win". For the enemy's side it keeps three rounds
//! before the turn limit: reaching the limit alive is the player's win (battle.md §5), so an
//! enemy that holds into the limit would turn its own win into a loss.

use super::*;

#[cfg(test)]
use crate::local;

#[cfg(test)]
local! {
    /// Tests only: the rule switched off, for the comparison with the rule on.
    pub(super) static MOPUP_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The mop-up decision of the active unit `id` of `side`, or `None` when the rule does not
/// apply (the search then decides as usual).
pub(super) fn mopup_plan(b: &Battle, side: Team) -> Option<MaxMove> {
    #[cfg(test)]
    if MOPUP_OFF.with(|o| o.get()) {
        return None;
    }
    if b.max_stakes() != MaxStakes::Campaign {
        return None;
    }
    let id = b.active()?;
    if b.fighters[id].team != side {
        return None;
    }
    // The enemy's side only: at the turn limit the player wins (battle.md §5), so an enemy
    // that holds into the limit would lose a battle it could win.
    if side == Team::Enemy && b.turn_limit() < b.round + 3 {
        return None;
    }
    let standing = |team: Team| -> Vec<usize> { b.living_ids(team).into_iter().filter(|&i| b.fighters[i].alive()).collect() };
    let foes = standing(side.other());
    let [foe] = foes[..] else { return None };
    let ours = standing(side);

    // The last enemy: no heal, and each of its hits is below our best heal and cannot kill.
    let foe_opts = b.all_options(foe);
    if foe_opts.iter().any(|&(_, k)| matches!(k, ActionKind::Heal)) {
        return None;
    }
    let wounded = |t: usize| b.fighters[t].hp < b.fighters[t].max_hp();
    let mut heal = None::<i32>;
    for &h in &ours {
        for (t, k) in b.all_options(h) {
            match (k, wounded(t), b.preview(h, t, k)) {
                // A heal that restores nothing does not count: a spent healer must not hold the battle.
                (ActionKind::Heal, true, Preview::Heal(x)) if x > 0 => heal = Some(heal.map_or(x, |best| best.max(x))),
                _ => {}
            }
        }
    }
    let heal = heal?;
    for &(t, k) in &foe_opts {
        if let Preview::Damage(d) = b.preview(foe, t, k) {
            if d >= heal || d >= b.fighters[t].hp {
                return None;
            }
        }
    }

    // The active unit: a healer heals the ally with the lowest share of its HP left; any
    // other unit passes.
    let heals: Vec<(usize, ActionKind)> = b.all_options(id).into_iter().filter(|&(t, k)| matches!(k, ActionKind::Heal) && wounded(t)).collect();
    match human::heal_target(b, &heals) {
        Some(t) => Some(MaxMove(Some(Plan::Act(t, ActionKind::Heal)))),
        None => Some(MaxMove(Some(Plan::Pass))),
    }
}
