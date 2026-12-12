//! The battle decision analysis (`razdor-decisions`, analysis only): for each decision the player
//! made by hand in a battle, what the two battle AIs would have done in the same position, and how
//! each choice plays out. Nothing here changes the game, the AI, the record or the server.
//!
//! The replay is the verifier's ([`super::verify`]): the record is replayed under the contents the
//! verifier tries ([`replay_setups`]: the record's experimental rules, its formation), and the first
//! whose replay ends with the uploaded result is analysed. The battle is rebuilt from its start and
//! each recorded act is applied with [`try_apply_battle`], the enemy's turns between them. Before a
//! hand decision (an attack, a spell, a move, a pass, a click on the own unit) is applied, the
//! position `b` is analysed:
//!
//! - `report = b.max_choice(budget)`: «Максимум»'s choice and the original AI's choice there.
//! - Three positions after one action: P (the player's act), O (the original AI's move) and M
//!   («Максимум»'s move).
//! - `agree_original` / `agree_max`: P's position equals O's / M's position, by the battle's own
//!   search key ([`Battle::max_key`], the rules state without the log).
//! - `score_*`: each of the three positions is played out with the original AI on both sides
//!   (`auto_step` until the battle ends, at most [`MAX_ROLLOUT_STEPS`] steps) and scored by
//!   `max_eval(Team::Player)`: a win or loss, then the worth left of the player's side minus the
//!   foe's. The same judge for all three.
//!
//! Battles have no randomness and the budget has no clock, so the rows are exact and repeat: the
//! same record gives the same rows.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use razdor_wire::frame;
use serde_json::{json, Map, Value};

use crate::rules::battle::{ActionKind, Battle, MaxBudget, Outcome, Team};
use crate::rules::content::Content;
use crate::rules::recording::actions::{try_apply_battle, BattleAct};
use crate::rules::recording::battle_start::BattleStart;
use crate::rules::recording::file::read_cut;
use crate::rules::recording::play::plays_turn;
use crate::rules::recording::stream::{Entry, EngineInput, Input, PlayerAction};
use crate::telemetry::verify::{replay_setups, result_of, Claim, Verdict};

/// The most battle AI steps one enemy run may take (as the verifier's).
const MAX_ENEMY_STEPS: usize = 10_000;
/// The most AI steps one rollout (the battle played out from a position) may take.
const MAX_ROLLOUT_STEPS: usize = 10_000;

/// The decision budget for `nodes` positions: the game's depth, a node limit in place of the clock
/// (deterministic, one thread).
pub fn budget(nodes: u64) -> MaxBudget {
    MaxBudget::fixed(MaxBudget::GAME.max_depth, nodes)
}

/// The rows of one battle as the server returns it (the framed metadata and the record): one row
/// per player decision, in order. `Err` is the reason the battle cannot be analysed (a mod's
/// battle, «Максимум» on the enemy side, a record that does not replay).
pub fn decisions(fetched: &[u8], content: Arc<Content>, budget: MaxBudget) -> Result<Vec<Value>, String> {
    let (meta, record) = frame::decode::<Value>(fetched).map_err(|e| format!("not a battle: {e:?}"))?;
    let claim = Claim::from_meta(&meta)?;
    if claim.game != "dt" || claim.mod_hash.is_some() {
        return Err("a mod's battle: the analysis replays the base game only".into());
    }
    let (header, start, entries) = read_cut(record).map_err(|e| format!("the record does not read: {e}"))?;
    if header.rules != claim.rules {
        return Err("the record's rules are not the metadata's".into());
    }
    if start.max_ai || entries.iter().any(|e| matches!(e.input, Input::Engine(EngineInput::Max { .. }))) {
        return Err("«Максимум» on the enemy side: its recorded moves are not replayed here".into());
    }
    let setups = replay_setups(&header, &start, &entries, &content).map_err(reason)?;
    let context = context_of(&meta);
    for setup in setups {
        let mut row_context = context.clone();
        row_context.insert("formation_cols".into(), json!(setup.formation.cols));
        row_context.insert("experiments_applied".into(), json!(true));
        // The engine is not built to take any record: a panic is a replay that does not count.
        let played = crate::diag::catching(|| catch_unwind(AssertUnwindSafe(|| replay(&start, setup, &entries, budget, &row_context))));
        if let Ok(Ok((rows, battle))) = played {
            if result_of(&battle).is_ok_and(|got| got == claim.outcome) {
                return Ok(rows);
            }
        }
    }
    Err("the replay does not end with the uploaded result".into())
}

/// The reason a battle cannot be analysed, from the verifier's verdict.
fn reason(verdict: Verdict) -> String {
    match verdict {
        Verdict::Ok => "the battle replays".into(),
        Verdict::Suspicious(r) | Verdict::Unverified(r) => r,
    }
}

/// The metadata fields every row of a battle carries.
fn context_of(meta: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("battle".into(), meta.get("id").cloned().unwrap_or(Value::Null));
    for key in ["map", "rules", "winner", "turns"] {
        m.insert(key.into(), meta.get(key).cloned().unwrap_or(Value::Null));
    }
    m.insert("experiments".into(), meta.get("experiments").cloned().unwrap_or_else(|| json!([])));
    m
}

/// The battle rebuilt from its start, as `verify`'s replay, with a row before each hand decision.
/// Returns the rows and the battle as it ends.
fn replay(start: &BattleStart, content: Arc<Content>, entries: &[Entry], budget: MaxBudget, context: &Map<String, Value>) -> Result<(Vec<Value>, Battle), String> {
    let acts: Vec<&BattleAct> = entries
        .iter()
        .filter_map(|e| match &e.input {
            Input::Player(PlayerAction::Battle(a)) => Some(a),
            _ => None,
        })
        .collect();
    let mut b = start.rebuild(content);
    let mut rows = Vec::new();
    let mut decision = 0usize;
    for (i, act) in acts.iter().enumerate() {
        // A battle recorded before the deployment step has no `Begin`: its first action began it.
        let legacy = b.is_deploying() && !matches!(act, BattleAct::Begin | BattleAct::MoveCard { .. } | BattleAct::SitOut { .. });
        if legacy {
            b.begin();
            run_enemy(&mut b, Some(act))?;
        }
        if is_hand_decision(act) && b.active().is_some_and(|id| b.fighters[id].team == Team::Player) {
            rows.push(decision_row(&b, act, i, decision, budget, context)?);
            decision += 1;
        }
        try_apply_battle(&mut b, act).map_err(|e| format!("act {} ({act:?}) is illegal: {e}", i + 1))?;
        run_enemy(&mut b, acts.get(i + 1).copied())?;
    }
    Ok((rows, b))
}

/// The acts a player makes by hand in a fight. Deployment (`Begin`, `MoveCard`, `SitOut`) and the
/// automatic ones (`AutoStep`, `HeroAutoStep`, `HeroAutoPlay`, `MaxPlay`, `ForceEnd`) are not.
fn is_hand_decision(act: &BattleAct) -> bool {
    matches!(act, BattleAct::Act { .. } | BattleAct::ActWith { .. } | BattleAct::MoveActive { .. } | BattleAct::Pass | BattleAct::OwnCell)
}

/// The enemy's turns up to the player's turn or the end. Stops at a turn the next recorded act
/// plays itself (`plays_turn`), as the verifier and the playback do.
fn run_enemy(b: &mut Battle, next: Option<&BattleAct>) -> Result<(), String> {
    let claimed = next.is_some_and(plays_turn);
    for _ in 0..MAX_ENEMY_STEPS {
        if b.outcome() != Outcome::Ongoing {
            return Ok(());
        }
        let Some(id) = b.active() else { return Ok(()) };
        if b.fighters[id].team != Team::Enemy || claimed {
            return Ok(());
        }
        b.ai_step();
    }
    Err("the battle does not end".into())
}

/// The row of one hand decision, from the position `b` before the player's act.
fn decision_row(b: &Battle, act: &BattleAct, act_index: usize, decision: usize, budget: MaxBudget, context: &Map<String, Value>) -> Result<Value, String> {
    let report = b.max_choice(budget).ok_or_else(|| "no unit is to act".to_string())?;
    let id = b.active().ok_or_else(|| "no unit is to act".to_string())?;
    let unit = &b.fighters[id];
    let (class, kind) = act_class(b, act);

    let mut player = b.clone();
    try_apply_battle(&mut player, act).map_err(|e| format!("act {} ({act:?}) is illegal: {e}", act_index + 1))?;
    let mut original = b.clone();
    let _ = original.play_max_move(report.original);
    let mut max = b.clone();
    let _ = max.play_max_move(report.choice);

    let (kp, ko, km) = (player.max_key(Team::Player), original.max_key(Team::Player), max.max_key(Team::Player));
    let (score_player, ended_p) = rollout(player);
    let (score_original, ended_o) = rollout(original);
    let (score_max, ended_m) = rollout(max);

    let mut row = context.clone();
    let fields = [
        ("decision", json!(decision)),
        ("act_index", json!(act_index)),
        ("round", json!(b.round)),
        ("unit", json!(unit.name)),
        ("unit_kind", json!(format!("{:?}", unit.unit))),
        ("slot", json!(format!("{:?}", unit.slot))),
        ("hp", json!(unit.hp)),
        ("player_act", json!(format!("{act:?}"))),
        ("act_kind", json!(class)),
        ("action", json!(kind.map(|k| format!("{k:?}")))),
        ("original_move", json!(format!("{:?}", report.original))),
        ("max_move", json!(format!("{:?}", report.choice))),
        ("agree_original", json!(kp == ko)),
        ("agree_max", json!(kp == km)),
        ("score_player", json!(score_player)),
        ("score_original", json!(score_original)),
        ("score_max", json!(score_max)),
        ("max_value", json!(report.value)),
        ("original_value", json!(report.original_value)),
        ("max_depth", json!(report.depth)),
        ("rollouts_ended", json!(ended_p && ended_o && ended_m)),
    ];
    for (k, v) in fields {
        row.insert(k.into(), v);
    }
    Ok(Value::Object(row))
}

/// The class of a player's act (`attack`, `spell`, `move`, `pass`, `own_cell`) and, for an attack or
/// a spell, the action kind. `Act` plays the target's first option (`Battle::options`).
fn act_class(b: &Battle, act: &BattleAct) -> (&'static str, Option<ActionKind>) {
    fn of_kind(kind: Option<ActionKind>) -> &'static str {
        match kind {
            Some(ActionKind::Curse | ActionKind::Heal | ActionKind::Bless) => "spell",
            Some(_) => "attack",
            None => "other",
        }
    }
    match act {
        BattleAct::Act { target } => {
            let kind = b.active().and_then(|id| b.options(id, *target as usize).first().copied());
            (of_kind(kind), kind)
        }
        BattleAct::ActWith { kind, .. } => {
            let kind = ActionKind::from_code(*kind);
            (of_kind(kind), kind)
        }
        BattleAct::MoveActive { .. } => ("move", None),
        BattleAct::Pass => ("pass", None),
        BattleAct::OwnCell => ("own_cell", None),
        _ => ("other", None),
    }
}

/// The player's side score of a position played out by the original AI on both sides, and whether
/// the battle ended within [`MAX_ROLLOUT_STEPS`].
fn rollout(mut b: Battle) -> (i64, bool) {
    for _ in 0..MAX_ROLLOUT_STEPS {
        if b.outcome() != Outcome::Ongoing || b.auto_step().is_none() {
            break;
        }
    }
    let ended = b.outcome() != Outcome::Ongoing;
    (b.max_eval(Team::Player), ended)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::rules::content::{Content, ExperimentalRules};
    use crate::rules::formation::Formation;
    use crate::rules::game::{Foe, Game};
    use crate::rules::recording::battle_start::tests::{base, biggest, fresh};
    use crate::rules::recording::file::cut_bytes;
    use crate::rules::recording::header::{platform, ReplayHeader, HEADER_FORMAT};
    use crate::rules::recording::snapshot::Settings;
    use crate::rules::recording::stream::{MaxCode, Stamp};
    use razdor_wire::analytics::BattleOutcome;

    /// A small budget: the tests run a few dozen decisions.
    const NODES: u64 = 600;

    fn header() -> ReplayHeader {
        ReplayHeader {
            format: HEADER_FORMAT,
            razdor: "9.9.9".into(),
            rules: 42,
            install: 7,
            map: Some("RK1.DTm".into()),
            map_hash: Some(0xabc),
            platform: platform(),
            settings: Settings { improved_ai: true, max_ai: false, max_guard: false, keep_xp_on_promotion: false, keep_formation: true, allow_unit_benching: false, pursue: true, walk_pace: 1.0 },
            experimental: ExperimentalRules::default(),
            language: "ru".into(),
        }
    }

    /// The battle's start and its acts, the player's first legal target each time (`verify`'s test
    /// helper). Returns the acts and the battle's result.
    fn played(c: &Arc<Content>, dt: &crate::dt::install::DtInstall) -> Option<(BattleStart, Vec<BattleAct>, BattleOutcome)> {
        let (m, s) = biggest(dt);
        for i in 0..s.armies.len().min(8) {
            let mut g0: Game = fresh(c, &m, &s);
            g0.foe = Some(Foe::Army(i));
            let start = g0.battle_start();
            let mut live = g0.start_battle();
            let mut acts = Vec::new();
            if live.is_deploying() {
                live.begin();
                acts.push(BattleAct::Begin);
            }
            for _ in 0..2000 {
                if live.outcome() != Outcome::Ongoing {
                    break;
                }
                let Some(id) = live.active() else { break };
                if live.fighters[id].team == Team::Enemy {
                    live.ai_step();
                    continue;
                }
                let target = (0..live.fighters.len()).find(|&t| live.act(t).is_ok());
                match target {
                    Some(t) => acts.push(BattleAct::Act { target: t as u32 }),
                    None => {
                        live.pass();
                        acts.push(BattleAct::Pass);
                    }
                }
            }
            if live.outcome() != Outcome::Ongoing {
                let result = crate::telemetry::verify::result_of(&live).unwrap();
                return Some((start, acts, result));
            }
        }
        None
    }

    /// The battle as the original AI's own choices, with the same combatant as `played`: each
    /// player decision is the original AI's move as an act (`MaxCode`), a pass where it has none.
    fn played_by_original(c: &Arc<Content>, dt: &crate::dt::install::DtInstall) -> Option<(BattleStart, Vec<BattleAct>, BattleOutcome)> {
        let (m, s) = biggest(dt);
        for i in 0..s.armies.len().min(8) {
            let mut g0: Game = fresh(c, &m, &s);
            g0.foe = Some(Foe::Army(i));
            let start = g0.battle_start();
            let mut live = g0.start_battle();
            let mut acts = Vec::new();
            if live.is_deploying() {
                live.begin();
                acts.push(BattleAct::Begin);
            }
            for _ in 0..2000 {
                if live.outcome() != Outcome::Ongoing {
                    break;
                }
                let Some(id) = live.active() else { break };
                if live.fighters[id].team == Team::Enemy {
                    live.ai_step();
                    continue;
                }
                let report = live.max_choice(budget(NODES)).expect("a unit is to act");
                let act = match report.original.code() {
                    MaxCode::Act { target, kind } => BattleAct::ActWith { target, kind },
                    _ => BattleAct::Pass,
                };
                if try_apply_battle(&mut live, &act).is_err() {
                    try_apply_battle(&mut live, &BattleAct::Pass).expect("a pass is legal");
                    acts.push(BattleAct::Pass);
                } else {
                    acts.push(act);
                }
            }
            if live.outcome() != Outcome::Ongoing {
                let result = crate::telemetry::verify::result_of(&live).unwrap();
                return Some((start, acts, result));
            }
        }
        None
    }

    fn entries(acts: &[BattleAct]) -> Vec<Entry> {
        acts.iter().enumerate().map(|(i, a)| Entry { at: Stamp { stretch: i as u64, ask: 0 }, input: Input::Player(PlayerAction::Battle(a.clone())) }).collect()
    }

    /// The fetched frame of a record of `acts` with `outcome`, as the server sends it.
    fn fetched(start: &BattleStart, acts: &[BattleAct], outcome: BattleOutcome) -> Vec<u8> {
        let record = cut_bytes(&header(), start, &entries(acts)).unwrap();
        let meta = json!({
            "id": "test-battle",
            "game": "dt",
            "mod_hash": null,
            "rules": header().rules,
            "map": "RK1.DTm",
            "experiments": [],
            "winner": outcome.winner,
            "turns": outcome.turns,
            "player_losses": outcome.player_losses,
            "foe_losses": outcome.foe_losses,
        });
        frame::encode(&meta, &record).unwrap()
    }

    #[test]
    fn a_played_battle_gives_one_row_per_hand_decision_and_repeats() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        let (start, acts, result) = played(&c, &dt).expect("a battle of the biggest map ends");
        let bytes = fetched(&start, &acts, result);
        let first = decisions(&bytes, c.clone(), budget(NODES)).expect("the battle analyses");
        let hand = acts.iter().filter(|a| is_hand_decision(a)).count();
        assert!(hand > 0 && first.len() == hand, "{} rows for {hand} hand decisions", first.len());
        assert_eq!(decisions(&bytes, c, budget(NODES)).unwrap(), first, "the rows repeat");
        for (i, row) in first.iter().enumerate() {
            assert_eq!(row["decision"], json!(i));
            assert_eq!(row["battle"], json!("test-battle"));
            assert!(row["score_player"].is_i64() && row["score_max"].is_i64() && row["score_original"].is_i64());
        }
    }

    #[test]
    fn the_original_ais_own_choices_agree_with_the_original() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        let (start, acts, outcome) = played_by_original(&c, &dt).expect("a battle of the biggest map ends");
        let result = {
            let rows = decisions(&fetched(&start, &acts, outcome), c.clone(), budget(NODES));
            assert!(rows.is_ok(), "{rows:?}");
            rows.unwrap()
        };
        assert!(!result.is_empty());
        // Where the original's choice is an attack or a spell, the player's act is that choice: the
        // two positions are the same.
        let of_original: Vec<&Value> = result.iter().filter(|r| r["original_move"].as_str().is_some_and(|m| m.contains("Act("))).collect();
        assert!(!of_original.is_empty(), "the original attacks in this battle");
        for row in of_original {
            assert_eq!(row["agree_original"], json!(true), "{row}");
        }
    }

    /// A battle fought in the vanilla formation, analysed on wide content: the record's formation
    /// is applied (its rows say 4 columns), not the install's.
    #[test]
    fn a_vanilla_record_on_wide_content_gets_its_formation_and_rows() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        let vanilla = Arc::new(c.with_formation(Formation::VANILLA));
        let wide = Arc::new(c.with_formation(Formation::WIDE));
        let (start, acts, result) = played(&vanilla, &dt).expect("a battle of the biggest map ends");
        assert_eq!(start.formation_cols, Some(4), "the vanilla battle records its formation");
        let rows = decisions(&fetched(&start, &acts, result), wide, budget(NODES)).expect("the battle analyses under its formation");
        assert!(!rows.is_empty());
        for row in &rows {
            assert_eq!(row["formation_cols"], json!(4), "{row}");
            assert_eq!(row["experiments_applied"], json!(true), "{row}");
        }
    }

    /// A record whose uploaded result is not the one its replay ends with is not analysed.
    #[test]
    fn a_record_with_a_tampered_result_is_an_error() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        let (start, acts, result) = played(&c, &dt).expect("a battle of the biggest map ends");
        let claimed = BattleOutcome { turns: result.turns + 1, ..result };
        assert_eq!(decisions(&fetched(&start, &acts, claimed), c, budget(NODES)), Err("the replay does not end with the uploaded result".into()));
    }

    #[test]
    fn a_frame_that_is_not_a_battle_is_an_error() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        assert!(decisions(&[1, 0, 0], c, budget(NODES)).is_err());
    }
}
