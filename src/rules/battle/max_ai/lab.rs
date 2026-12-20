//! The «Максимум» lab (`razdor-maxlab`, `docs/flows/battle-ai.md` §8): two diagnostics on the
//! recorded battle starts. Analysis only: nothing here changes the game, the AI, a record or a
//! setting.
//!
//! - `fallback` ([`fallback`]): a battle with «Максимум» on the enemy side is replayed with its
//!   recorded «Максимум» moves, as the playback plays them (`play.rs`, `recorded_max_move`); the
//!   rest of the battle is the verifier's replay. At each recorded decision the search runs at a
//!   node budget, and the row says what the search chose, what the original AI chose, whether the
//!   search sees a loss (value at most −2³⁹) and so whether the Campaign fallback to the original
//!   applies (`MaxStakes::Campaign`, the game's). The search runs twice: once as the game plays it
//!   (Campaign, the reported choice), once with `MaxStakes::Quick`, whose value is the search's own
//!   before the fallback (the two differ only on a lost position or a proven win).
//! - `h2h` ([`head_to_head`]): each start is played to its end from the start, configuration `a`
//!   on one side and `b` on the other, one game per orientation. `orig` is the original AI's
//!   `auto_step`; `max:N` is «Максимум» at a node budget of N.
//!
//! Budgets are node limits at the game's depth ([`budget`]), no clock and one thread, so the rows
//! repeat exactly on every machine.

use std::collections::HashMap;
use std::sync::Arc;

use razdor_wire::frame;
use serde_json::{json, Map, Value};

use super::*;
use crate::rules::battle::AUTO_PLAY_STEPS;
use crate::rules::content::Content;
use crate::rules::recording::actions::{try_apply_battle, BattleAct};
use crate::rules::recording::battle_start::BattleStart;
use crate::rules::recording::file::read_cut;
use crate::rules::recording::play::plays_turn;
use crate::rules::recording::stream::{Entry, EngineInput, Input, MaxCode, PlayerAction};
use crate::telemetry::verify::{candidate_setups, result_of, Claim, Verdict};

/// The most battle AI steps one enemy run may take (as the verifier's).
const MAX_ENEMY_STEPS: usize = 10_000;

/// The node budget a lab run uses when none is given: the bench's 600 positions.
pub const DEFAULT_NODES: u64 = 600;

/// The decision budget for `nodes` positions: the game's depth (`MaxBudget::GAME`), a node limit in
/// place of the clock, one thread (as `telemetry::decisions::budget`).
pub fn budget(nodes: u64) -> MaxBudget {
    MaxBudget::fixed(MaxBudget::GAME.max_depth, nodes)
}

/// A line of the head-to-head: the original AI, or «Максимум» at a node budget, with the lab's
/// candidate switches: `lost` plays the best depth-1 rollout on a lost position
/// ([`LostPlay::BestRollout`]), `human` plays the human rollout policy ([`RolloutPolicy::Human`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Config {
    Original,
    /// `net` scores the leaves (`MaxBudget::net_leaf`), `order` sorts the moves (`MaxBudget::net_order`);
    /// each is the file's path and its net. Razdor lab code: both are off in the game.
    Max { nodes: u64, lost: bool, human: bool, net: Option<LabNet>, order: Option<LabNet> },
    /// Razdor lab code: the side plays the net's top policy move each turn (the original AI's
    /// move where that one is not legal).
    Policy(LabNet),
    /// The original AI with the plain roles (`experience::role_plain`, no bonus adds) on both
    /// sides' battle roles, for the sides it plays (`play_game`).
    OrigPlain,
}

/// Razdor lab code: a battle net file's path and its net (loaded once per path, see [`load_net`]).
pub type LabNet = (&'static str, &'static value::bnet::BattleNet);

/// Razdor lab code: the net of `path`, read and checked on first use (its bytes are leaked: a
/// lab run holds a few files at most). Errors name the file, never its contents.
fn load_net(path: &str) -> Result<LabNet, String> {
    static NETS: std::sync::Mutex<Vec<LabNet>> = std::sync::Mutex::new(Vec::new());
    let mut nets = NETS.lock().map_err(|_| "the net cache is poisoned".to_owned())?;
    if let Some(&hit) = nets.iter().find(|(p, _)| *p == path) {
        return Ok(hit);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("the net file `{path}`: {e}"))?;
    let net = value::bnet::BattleNet::load(&bytes).map_err(|e| format!("the net file `{path}`: {e}"))?;
    let entry: LabNet = (Box::leak(path.to_owned().into_boxed_str()), Box::leak(Box::new(net)));
    nets.push(entry);
    Ok(entry)
}

impl Config {
    /// `orig`, `origplain`, `policy=<file>`, or `max:<nodes>` (nodes above zero) with any of `:lost`,
    /// `:human`, `:net=<file>`, `:order=<file>` after it, each once. Both nets, if given, are one file.
    /// A path cannot hold a `:`.
    pub fn parse(s: &str) -> Result<Config, String> {
        let bad = || format!("a configuration is `orig`, `origplain`, `policy=<file>` or `max:<nodes>[:lost][:human][:net=<file>][:order=<file>]`, not `{s}`");
        if s == "orig" {
            return Ok(Config::Original);
        }
        if s == "origplain" {
            return Ok(Config::OrigPlain);
        }
        if let Some(path) = s.strip_prefix("policy=") {
            return Ok(Config::Policy(load_net(path)?));
        }
        let mut parts = s.strip_prefix("max:").ok_or_else(bad)?.split(':');
        let nodes = parts.next().and_then(|n| n.parse::<u64>().ok()).filter(|&n| n > 0).ok_or_else(bad)?;
        let (mut lost, mut human) = (false, false);
        let (mut net, mut order) = (None, None);
        for flag in parts {
            let seen = match flag {
                "lost" => std::mem::replace(&mut lost, true),
                "human" => std::mem::replace(&mut human, true),
                _ => match flag.split_once('=') {
                    Some(("net", path)) if !path.is_empty() => {
                        let seen = net.is_some();
                        net = Some(load_net(path)?);
                        seen
                    }
                    Some(("order", path)) if !path.is_empty() => {
                        let seen = order.is_some();
                        order = Some(load_net(path)?);
                        seen
                    }
                    _ => return Err(bad()),
                },
            };
            if seen {
                return Err(bad());
            }
        }
        if let (Some(a), Some(b)) = (net, order) {
            if a.1 != b.1 {
                return Err(format!("`net=` and `order=` are one file, not `{}` and `{}`", a.0, b.0));
            }
        }
        Ok(Config::Max { nodes, lost, human, net, order })
    }

    pub fn label(self) -> String {
        match self {
            Config::Original => "orig".into(),
            Config::OrigPlain => "origplain".into(),
            Config::Policy((path, _)) => format!("policy={path}"),
            Config::Max { nodes, lost, human, net, order } => {
                let mut label = format!("max:{nodes}");
                if lost {
                    label.push_str(":lost");
                }
                if human {
                    label.push_str(":human");
                }
                if let Some((path, _)) = net {
                    label.push_str(&format!(":net={path}"));
                }
                if let Some((path, _)) = order {
                    label.push_str(&format!(":order={path}"));
                }
                label
            }
        }
    }

    /// The search's budget for this configuration (`Original` has none).
    fn budget(self) -> Option<MaxBudget> {
        match self {
            Config::Original | Config::OrigPlain | Config::Policy(_) => None,
            Config::Max { nodes, lost, human, net, order } => Some(MaxBudget {
                lost_play: if lost { LostPlay::BestRollout } else { LostPlay::Original },
                rollout: if human { RolloutPolicy::Human } else { RolloutPolicy::Original },
                // Razdor lab code: one net serves both switches (`parse` checks it).
                bnet: net.or(order).map(|(_, n)| n),
                net_leaf: net.is_some(),
                net_order: order.is_some(),
                ..budget(nodes)
            }),
        }
    }
}

/// A battle file opened for the lab: its metadata, its claim, the start, the record's entries, and
/// the first content the verifier would try (`candidate_setups`: the record's experiments and
/// formation).
struct Opened {
    meta: Value,
    claim: Claim,
    start: BattleStart,
    entries: Vec<Entry>,
    content: Arc<Content>,
}

fn open(fetched: &[u8], content: &Arc<Content>) -> Result<Opened, String> {
    let (meta, record) = frame::decode::<Value>(fetched).map_err(|e| format!("not a battle: {e:?}"))?;
    let claim = Claim::from_meta(&meta)?;
    if claim.game != "dt" || claim.mod_hash.is_some() {
        return Err("a mod's battle: the lab replays the base game only".into());
    }
    let (header, start, entries) = read_cut(record).map_err(|e| format!("the record does not read: {e}"))?;
    if header.rules != claim.rules {
        return Err("the record's rules are not the metadata's".into());
    }
    let setups = candidate_setups(&header, &start, content).map_err(reason)?;
    let content = setups.into_iter().next().ok_or("no formation to try")?;
    Ok(Opened { meta, claim, start, entries, content })
}

/// The reason a battle cannot be replayed, from the verifier's verdict.
fn reason(verdict: Verdict) -> String {
    match verdict {
        Verdict::Ok => "the battle replays".into(),
        Verdict::Suspicious(r) | Verdict::Unverified(r) => r,
    }
}

/// Whether the record has «Максимум» on the enemy side (its start, or a recorded move).
pub fn has_max(start: &BattleStart, entries: &[Entry]) -> bool {
    start.max_ai || entries.iter().any(|e| matches!(e.input, Input::Engine(EngineInput::Max { .. })))
}

/// The record's player acts (`Battle`), in order.
fn battle_acts(entries: &[Entry]) -> Vec<&BattleAct> {
    entries
        .iter()
        .filter_map(|e| match &e.input {
            Input::Player(PlayerAction::Battle(a)) => Some(a),
            _ => None,
        })
        .collect()
}

/// The `fallback` diagnostic for one battle file. `Ok(None)` when the record has no «Максимум» on
/// the enemy side (no rows); otherwise one row per recorded «Максимум» decision, in order.
pub fn fallback(fetched: &[u8], content: &Arc<Content>, nodes: u64) -> Result<Option<Vec<Value>>, String> {
    let o = open(fetched, content)?;
    if !has_max(&o.start, &o.entries) {
        return Ok(None);
    }
    let codes: HashMap<(u32, u32), MaxCode> = o
        .entries
        .iter()
        .filter_map(|e| match &e.input {
            Input::Engine(EngineInput::Max { battle, decision, code }) => Some(((*battle, *decision), *code)),
            _ => None,
        })
        .collect();
    let mut context = Map::new();
    context.insert("battle".into(), o.meta.get("id").cloned().unwrap_or(Value::Null));
    for key in ["map", "rules", "winner", "turns"] {
        context.insert(key.into(), o.meta.get(key).cloned().unwrap_or(Value::Null));
    }
    context.insert("formation_cols".into(), json!(o.content.formation.cols));
    let mut run = Fallback { codes, budget: budget(nodes), context, rows: Vec::new(), unrecorded: 0 };
    let acts = battle_acts(&o.entries);
    let mut b = o.start.rebuild(o.content.clone());
    for (i, act) in acts.iter().enumerate() {
        // A battle recorded before the deployment step has no `Begin`: its first action began it.
        let legacy = b.is_deploying() && !matches!(act, BattleAct::Begin | BattleAct::MoveCard { .. } | BattleAct::SitOut { .. });
        if legacy {
            b.begin();
            run.enemy(&mut b, Some(act))?;
        }
        try_apply_battle(&mut b, act).map_err(|e| format!("act {} ({act:?}) is illegal: {e}", i + 1))?;
        run.enemy(&mut b, acts.get(i + 1).copied())?;
    }
    let replays = result_of(&b).is_ok_and(|got| got == o.claim.outcome);
    for row in run.rows.iter_mut() {
        row["replays_to_result"] = json!(replays);
        row["unrecorded_turns"] = json!(run.unrecorded);
    }
    Ok(Some(run.rows))
}

/// The state of one `fallback` replay.
struct Fallback {
    codes: HashMap<(u32, u32), MaxCode>,
    budget: MaxBudget,
    context: Map<String, Value>,
    rows: Vec<Value>,
    /// Enemy turns with no recorded move, played by the original AI (the verifier's way).
    unrecorded: u32,
}

impl Fallback {
    /// The enemy's turns up to the player's turn or the end, as the verifier's `run_enemy`, except
    /// that a «Максимум» turn with a recorded move is that move (its row is taken before it).
    fn enemy(&mut self, b: &mut Battle, next: Option<&BattleAct>) -> Result<(), String> {
        let claimed = next.is_some_and(plays_turn);
        for _ in 0..MAX_ENEMY_STEPS {
            if b.outcome() != Outcome::Ongoing {
                return Ok(());
            }
            let Some(id) = b.active() else { return Ok(()) };
            if b.fighters[id].team != Team::Enemy {
                return Ok(());
            }
            let key = (b.ordinal, b.decisions);
            match self.codes.get(&key).copied() {
                Some(code) => self.recorded(b, key.1, code)?,
                None if claimed => return Ok(()),
                None => {
                    self.unrecorded += 1;
                    b.ai_step();
                }
            }
        }
        Err("the battle does not end".into())
    }

    /// One recorded «Максимум» decision: the search's row, then the recorded move is played.
    fn recorded(&mut self, b: &mut Battle, decision: u32, code: MaxCode) -> Result<(), String> {
        let campaign = b.max_choice(self.budget).ok_or("no unit is to act")?;
        let mut quick = b.clone();
        quick.set_max_stakes(MaxStakes::Quick);
        let pre = quick.max_choice(self.budget).ok_or("no unit is to act")?;
        let recorded = MaxMove::from_code(code).ok_or("a recorded move this build does not know")?;
        let sees_loss = pre.value <= -(WIN / 2);
        let mut row = self.context.clone();
        let fields = [
            ("decision", json!(decision)),
            ("round", json!(b.round)),
            ("recorded", json!(format!("{:?}", recorded.code()))),
            ("choice", json!(format!("{:?}", campaign.choice.code()))),
            ("original", json!(format!("{:?}", campaign.original.code()))),
            ("value", json!(campaign.value)),
            ("original_value", json!(campaign.original_value)),
            ("pre_value", json!(pre.value)),
            ("sees_loss", json!(sees_loss)),
            ("fallback_applied", json!(sees_loss)),
            ("choice_is_original", json!(campaign.choice == campaign.original)),
            ("recorded_eq_choice", json!(recorded == campaign.choice)),
            ("recorded_eq_original", json!(recorded == campaign.original)),
            ("depth", json!(campaign.depth)),
            ("settled", json!(campaign.settled)),
            ("nodes", json!(campaign.nodes)),
        ];
        for (k, v) in fields {
            row.insert(k.into(), v);
        }
        self.rows.push(Value::Object(row));
        b.decisions += 1;
        b.play_max_move(recorded);
        Ok(())
    }
}

/// The `h2h` games of one battle file: two games, one per orientation (`a` on the enemy's side and
/// `other` on the player's, then the reverse). Each row is one game, from the side `a` plays.
pub fn head_to_head(fetched: &[u8], content: &Arc<Content>, a: Config, other: Config) -> Result<Vec<Value>, String> {
    let o = open(fetched, content)?;
    let battle_id = o.meta.get("id").cloned().unwrap_or(Value::Null);
    let mut rows = Vec::with_capacity(2);
    for side in [Team::Enemy, Team::Player] {
        let g = play_game(&o, side, a, other);
        let side_name = if side == Team::Player { "player" } else { "enemy" };
        rows.push(json!({
            "battle": battle_id,
            "config": a.label(),
            "opponent": other.label(),
            "side": side_name,
            "winner": g.winner,
            "won": g.winner == side_name,
            "turns": g.turns,
            "turn_limit": g.turn_limit,
            "kept": g.kept,
            "taken": g.taken,
            "nodes": g.nodes,
        }));
    }
    Ok(rows)
}

/// The plain-roles diagnostic for one battle file: per team (player, enemy), how many fighters
/// change role under `experience::role_plain` (melee to shooter, melee to mage, shooter to mage).
/// Plain roles only lower a score, so no other change can happen; any other one panics.
fn role_flips(o: &Opened) -> [(u32, u32, u32); 2] {
    let mut b = o.start.rebuild(o.content.clone());
    if b.is_deploying() {
        b.begin();
    }
    let mut out = [(0u32, 0u32, 0u32); 2];
    for team in Team::BOTH {
        let counts = &mut out[team.index()];
        for f in b.fighters.iter().filter(|f| f.team == team) {
            match (experience::role(&f.base), experience::role_plain(&f.base)) {
                (x, y) if x == y => {}
                (experience::Role::Melee, experience::Role::Shooter) => counts.0 += 1,
                (experience::Role::Melee, experience::Role::Mage) => counts.1 += 1,
                (experience::Role::Shooter, experience::Role::Mage) => counts.2 += 1,
                (x, y) => panic!("a role change {x:?} to {y:?} cannot happen with plain roles"),
            }
        }
    }
    out
}

/// The `roles` diagnostic for one battle file: one row, `role_flips` per team.
pub fn roles(fetched: &[u8], content: &Arc<Content>) -> Result<Vec<Value>, String> {
    let o = open(fetched, content)?;
    let battle_id = o.meta.get("id").cloned().unwrap_or(Value::Null);
    let [player, enemy] = role_flips(&o);
    let row = |(a, b, c): (u32, u32, u32)| json!([a, b, c]);
    Ok(vec![json!({"battle": battle_id, "player": row(player), "enemy": row(enemy)})])
}

/// The `choices` diagnostic for one battle file, the data of the human rollout rules
/// (`max_ai/human.rs`): every hand decision of a player's unit that is a heal, a curse or a pass,
/// with the unit, the player's act, the original AI's plan, the human rule's plan, and every
/// option of the unit that heals or curses (its target's state). Rows are keyed by `act_index`
/// (the same index as `telemetry::decisions`), so they join its rows. Plays no search.
pub fn choices(fetched: &[u8], content: &Arc<Content>) -> Result<Vec<Value>, String> {
    let o = open(fetched, content)?;
    let battle_id = o.meta.get("id").cloned().unwrap_or(Value::Null);
    let acts = battle_acts(&o.entries);
    let mut rows = Vec::new();
    let mut b = o.start.rebuild(o.content.clone());
    for (i, act) in acts.iter().enumerate() {
        // A battle recorded before the deployment step has no `Begin`: its first action began it.
        let legacy = b.is_deploying() && !matches!(act, BattleAct::Begin | BattleAct::MoveCard { .. } | BattleAct::SitOut { .. });
        if legacy {
            b.begin();
            choices_enemy(&mut b, Some(act))?;
        }
        if let Some(row) = choice_row(&b, act, i, &battle_id) {
            rows.push(row);
        }
        try_apply_battle(&mut b, act).map_err(|e| format!("act {} ({act:?}) is illegal: {e}", i + 1))?;
        choices_enemy(&mut b, acts.get(i + 1).copied())?;
    }
    Ok(rows)
}

/// The enemy's turns up to the player's turn or the end (the verifier's, `telemetry::decisions`).
fn choices_enemy(b: &mut Battle, next: Option<&BattleAct>) -> Result<(), String> {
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

/// The `choices` row of one hand decision, if it is a player's heal, curse or pass.
fn choice_row(b: &Battle, act: &BattleAct, act_index: usize, battle_id: &Value) -> Option<Value> {
    let is_hand = matches!(act, BattleAct::Act { .. } | BattleAct::ActWith { .. } | BattleAct::Pass);
    let id = b.active()?;
    let unit = &b.fighters[id];
    if !is_hand || unit.team != Team::Player {
        return None;
    }
    let (kind, target) = match act {
        BattleAct::ActWith { target, kind } => (ActionKind::from_code(*kind), Some(*target as usize)),
        BattleAct::Act { target } => (b.options(id, *target as usize).first().copied(), Some(*target as usize)),
        _ => (None, None),
    };
    let what = match (act, kind) {
        (BattleAct::Pass, _) => "Pass",
        (_, Some(ActionKind::Heal)) => "Heal",
        (_, Some(ActionKind::Curse)) => "Curse",
        _ => return None,
    };
    let state = |t: usize, k: ActionKind| {
        let f = &b.fighters[t];
        json!({
            "target": t,
            "kind": format!("{k:?}"),
            "name": f.name,
            "team": format!("{:?}", f.team),
            "hp": f.hp,
            "max_hp": f.max_hp(),
            "tactical": f.tactical,
            "role": format!("{:?}", f.role),
            "ai_role": format!("{:?}", f.ai_role),
            "row": format!("{:?}", f.slot.row),
            "col": f.slot.col,
            "alive": f.alive(),
        })
    };
    let options: Vec<Value> = b.all_options(id).into_iter().filter(|(_, k)| matches!(k, ActionKind::Heal | ActionKind::Curse)).map(|(t, k)| state(t, k)).collect();
    let fields = [
        ("battle", battle_id.clone()),
        ("act_index", json!(act_index)),
        ("round", json!(b.round)),
        ("unit", json!(unit.name)),
        ("unit_slot", json!(format!("{:?}", unit.slot))),
        ("unit_role", json!(format!("{:?}", unit.ai_role))),
        ("player", json!(what)),
        ("player_target", json!(target)),
        ("original_plan", json!(format!("{:?}", b.plan(false)))),
        ("human_plan", json!(format!("{:?}", b.human_plan()))),
        ("options", json!(options)),
    ];
    Some(Value::Object(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
}

/// One finished game.
struct Game {
    winner: &'static str,
    turns: u32,
    turn_limit: bool,
    /// The worth `side` keeps and the worth it takes, in permille (as the bench counts them).
    kept: i64,
    taken: i64,
    nodes: u64,
}

/// One game from the start: `a` plays `side`, `other` the opposite side.
fn play_game(o: &Opened, side: Team, a: Config, other: Config) -> Game {
    let mut b = o.start.rebuild(o.content.clone());
    let other_side = if side == Team::Player { Team::Enemy } else { Team::Player };
    for (team, config) in [(side, a), (other_side, other)] {
        if config == Config::OrigPlain {
            b.use_plain_roles(team);
        }
    }
    if b.is_deploying() {
        b.begin();
    }
    let tables = MaxTables::default();
    let mut nodes = 0u64;
    for _ in 0..AUTO_PLAY_STEPS {
        if b.outcome() != Outcome::Ongoing {
            break;
        }
        let Some(id) = b.active() else { break };
        let config = if b.fighters[id].team == side { a } else { other };
        // Razdor lab code: the policy's top legal move, else the original AI's.
        if let Config::Policy((_, net)) = config {
            let team = b.fighters[id].team;
            let legal = b.legal_codes(id);
            let top = net.eval(&b, team).1.into_iter().filter(|(c, _)| legal.contains(c)).fold(None, |best: Option<(MaxCode, f32)>, (c, l)| match best {
                Some((_, bl)) if bl >= l => best,
                _ => Some((c, l)),
            });
            match top.and_then(|(c, _)| MaxMove::from_code(c)) {
                Some(m) => {
                    b.play_max_move(m);
                }
                None => {
                    b.auto_step();
                }
            }
            continue;
        }
        match config.budget() {
            Some(budget) => {
                let Some(r) = b.max_choice_with(budget, Some(&tables), None) else { break };
                nodes += r.nodes;
                b.play_max_move(r.choice);
            }
            None => {
                b.auto_step();
            }
        }
    }
    let winner = match b.outcome() {
        Outcome::Victory => "player",
        Outcome::Defeat => "enemy",
        Outcome::Ongoing => "none",
    };
    Game {
        winner,
        turns: b.round,
        turn_limit: b.end_reason() == Some(EndReason::TurnLimit),
        kept: (worth_left(&b, side) * 1000.0).round() as i64,
        taken: 1000 - (worth_left(&b, other_side) * 1000.0).round() as i64,
        nodes,
    }
}

/// The share (0..1) of `team`'s worth left at the end of its worth at the start, as the bench
/// counts it (`max_ai/tests.rs`'s `worth_left`).
fn worth_left(b: &Battle, team: Team) -> f64 {
    let worth = |alive: bool| -> f64 {
        b.fighters
            .iter()
            .filter(|f| f.team == team && (!alive || (f.alive() && !f.surrendered)))
            .map(|f| f.tactical.max(1) as f64 * if alive { f.hp as f64 / f.max_hp().max(1) as f64 } else { 1.0 })
            .sum()
    };
    worth(true) / worth(false).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_position_plays_the_first_best_rollout() {
        let (a, b, c) = (MaxMove(None), MaxMove(Some(Plan::Pass)), MaxMove(Some(Plan::Act(0, ActionKind::Shot))));
        assert_eq!(best_rollout(&[a, b, c], &[-5, 7, 7]), Some((b, 7)));
        assert_eq!(best_rollout(&[a, b, c], &[-5, -7, -6]), Some((a, -5)));
        assert_eq!(best_rollout(&[], &[]), None);
    }

    #[test]
    fn configurations_parse_and_name_themselves() {
        assert_eq!(Config::parse("orig"), Ok(Config::Original));
        assert_eq!(Config::parse("max:600"), Ok(Config::Max { nodes: 600, lost: false, human: false, net: None, order: None }));
        assert_eq!(Config::parse("origplain"), Ok(Config::OrigPlain));
        assert_eq!(Config::OrigPlain.label(), "origplain");
        assert_eq!(Config::OrigPlain.budget(), None);
        assert_eq!(Config::parse("max:600:human:lost").map(Config::label), Ok("max:600:lost:human".into()));
        assert_eq!(Config::Max { nodes: 4800, lost: false, human: false, net: None, order: None }.label(), "max:4800");
        assert!(Config::parse("max:0").is_err());
        assert!(Config::parse("max:").is_err());
        assert!(Config::parse("max:600:lost:lost").is_err());
        assert!(Config::parse("max:600:greedy").is_err());
        assert!(Config::parse("greedy").is_err());
    }

    #[test]
    fn net_configurations_need_a_readable_file() {
        assert!(Config::parse("max:600:net=/nonexistent/razdor-lab-no-such.bnet").is_err());
        assert!(Config::parse("policy=/nonexistent/razdor-lab-no-such.bnet").is_err());
        assert!(Config::parse("max:600:net=").is_err());
        assert!(Config::parse("max:600:greedy=x").is_err());
    }

    /// With `RAZDOR_BNET_REF` (the prefix of a .bnet file, as the bnet tests read it) the net
    /// flags round-trip and switch the search on.
    #[test]
    fn net_configurations_round_trip() {
        let Ok(prefix) = std::env::var("RAZDOR_BNET_REF") else { return };
        let path = format!("{prefix}.bnet");
        let s = format!("max:600:lost:net={path}:order={path}");
        let c = Config::parse(&s).expect("a net configuration");
        assert_eq!(c.label(), s);
        assert_eq!(c.budget().map(|b| (b.net_leaf, b.net_order, b.bnet.is_some())), Some((true, true, true)));
        assert!(Config::parse(&format!("max:600:net={path}:net={path}")).is_err());
        assert_eq!(Config::parse(&format!("policy={path}")).map(Config::label), Ok(format!("policy={path}")));
    }
}
