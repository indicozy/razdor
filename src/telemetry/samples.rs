//! The battle sample dataset (`razdor-battle-samples`): one sample at every position of a battle
//! where a unit is about to act, for the value net's training. The input is a battle as
//! `GET /v1/battles/{id}` returns it (the metadata, then the record, framed), as `telemetry::decisions`
//! reads it. The battle is replayed with the real engine: the player's recorded acts are applied,
//! the enemy's turns are played by the original AI or by the recorded «Максимум» moves. Before each
//! move the position is written down: the features for the side to move, the legal decisions of the
//! unit to act, the label (which legal decision the real move is), and the original AI's choice.
//!
//! A battle whose replay does not end with the uploaded result gives no samples; nothing is changed.
//! The output is three `.npy` arrays, `battles.jsonl` (one row per input battle) and `schema.json`.

use std::collections::HashMap;
use std::io::{self, BufWriter, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;

use razdor_wire::analytics::Side;
use razdor_wire::frame;
use serde_json::{json, Value};

use crate::rules::battle::value::features::{cell_of, features, schema};
use crate::rules::battle::{Battle, MaxMove, Outcome, Team};
use crate::rules::content::Content;
use crate::rules::recording::actions::{try_apply_battle, BattleAct};
use crate::rules::recording::battle_start::BattleStart;
use crate::rules::recording::file::read_cut;
use crate::rules::recording::play::plays_turn;
use crate::rules::recording::stream::{Entry, EngineInput, Input, MaxCode, PlayerAction};
use crate::telemetry::verify::{candidate_setups, result_of, Claim, Verdict};

/// The most legal decisions one sample keeps (the rest are counted as overflow).
pub const LEGAL_CAP: usize = 64;
/// The padding of an unused legal entry (every column).
pub const PAD: u8 = 255;
/// The columns of `meta.npy`.
pub const META_NAMES: [&str; 9] = ["battle_row", "source", "side", "round", "outcome", "n_legal", "label", "step", "orig"];
/// The sample sources: the player's hand acts, the player's automatic acts, the enemy's original AI,
/// the enemy's «Максимум».
pub const SOURCES: [&str; 4] = ["player_hand", "player_auto", "enemy_ai", "enemy_max"];
/// The legal kind code of a move, and of a pass (the act kinds are 0..6).
const KIND_MOVE: u8 = 7;
const KIND_PASS: u8 = 8;

/// One position: the mover's features, its legal decisions, the label and the original AI's choice.
#[derive(Clone, Debug)]
pub struct Sample {
    pub feat: Vec<i16>,
    /// (kind, cell, fighter) per legal decision, at most [`LEGAL_CAP`].
    pub legal: Vec<[u8; 3]>,
    /// The legal entry whose child has the real battle's key after the real move, or -1.
    pub label: i32,
    /// The index of the original AI's choice in the legal list, or -1.
    pub orig: i32,
    pub source: u8,
    /// 0 the player's side, 1 the enemy's.
    pub side: u8,
    pub round: u32,
    /// The decisions the list has, capped at [`LEGAL_CAP`].
    pub n_legal: usize,
    /// The decisions past the cap.
    pub dropped: usize,
    /// The position's ordinal in its battle.
    pub step: u32,
    /// 1 when the mover's side won the battle, 0 otherwise.
    pub outcome: u8,
}

/// A position as it is before its move: the battle is kept to compute the children after it.
struct Open {
    before: Battle,
    feat: Vec<i16>,
    codes: Vec<MaxCode>,
    cells: Vec<[u8; 3]>,
    orig: Option<usize>,
    source: u8,
    side: u8,
    round: u32,
}

/// Opens the position of the active unit `id` before its move.
fn open(b: &Battle, id: usize, source: u8) -> Open {
    let team = b.fighters[id].team;
    let mut feat = vec![0i16; features()];
    let _saturated = b.max_features(team, &mut feat);
    let codes = b.legal_codes(id);
    let cells = encode(b, id, &codes);
    let orig = b.original_code().and_then(|o| codes.iter().position(|c| *c == o));
    Open { before: b.clone(), feat, codes, cells, orig, source, side: u8::from(team != Team::Player), round: b.round }
}

/// Each legal decision as (kind, cell, fighter), the cell relative to the mover (`cell_of`).
pub(crate) fn encode(b: &Battle, id: usize, codes: &[MaxCode]) -> Vec<[u8; 3]> {
    let team = b.fighters[id].team;
    let moves = b.moves(id);
    let mut next_move = 0;
    codes
        .iter()
        .map(|c| match *c {
            MaxCode::Act { target, kind } => {
                let cell = b.fighters.get(target as usize).and_then(|f| cell_of(f.team == team, f.slot)).map_or(PAD, |c| c as u8);
                [kind, cell, u8::try_from(target).unwrap_or(PAD - 1)]
            }
            MaxCode::Move { .. } => {
                let cell = moves.get(next_move).and_then(|s| cell_of(true, *s)).map_or(PAD, |c| c as u8);
                next_move += 1;
                [KIND_MOVE, cell, PAD]
            }
            MaxCode::Pass | MaxCode::Skip => [KIND_PASS, PAD, PAD],
        })
        .collect()
}

impl Open {
    /// Closes the position after its move (`after` is the battle then): the label is the first legal
    /// decision whose child (the battle before, with the decision played) has the real key.
    fn close(self, after: &Battle, step: u32) -> Sample {
        let real = after.max_key(Team::Player);
        let label = self
            .codes
            .iter()
            .take(LEGAL_CAP)
            .position(|c| {
                MaxMove::from_code(*c).is_some_and(|m| {
                    let mut child = self.before.clone();
                    child.play_max_move(m);
                    child.max_key(Team::Player) == real
                })
            })
            .map_or(-1, |i| i as i32);
        let orig = self.orig.filter(|&i| i < LEGAL_CAP).map_or(-1, |i| i as i32);
        let n_legal = self.codes.len().min(LEGAL_CAP);
        let legal = self.cells.into_iter().take(LEGAL_CAP).collect();
        Sample {
            feat: self.feat,
            legal,
            label,
            orig,
            source: self.source,
            side: self.side,
            round: self.round,
            n_legal,
            dropped: self.codes.len() - n_legal,
            step,
            outcome: 0,
        }
    }
}

/// The record's «Максимум» moves on the enemy side, keyed by (battle ordinal, decision).
type MaxMoves = HashMap<(u32, u32), MaxCode>;

/// One replay of a record, collecting its samples.
struct Replay {
    max: MaxMoves,
    max_on: bool,
    samples: Vec<Sample>,
}

impl Replay {
    fn push(&mut self, open: Open, after: &Battle) {
        let step = self.samples.len() as u32;
        self.samples.push(open.close(after, step));
    }

    /// One recorded player act; the position of the active unit before it, when the act moves a unit.
    fn act(&mut self, b: &mut Battle, a: &BattleAct) -> Result<(), String> {
        let source = match a {
            BattleAct::Act { .. } | BattleAct::ActWith { .. } | BattleAct::MoveActive { .. } | BattleAct::Pass | BattleAct::OwnCell => Some(0),
            BattleAct::AutoStep | BattleAct::HeroAutoStep | BattleAct::HeroAutoPlay | BattleAct::MaxPlay => Some(1),
            _ => None,
        };
        let open = match (source, b.active()) {
            // The screen records the computer's turns it plays itself as auto acts: an auto act on an
            // enemy unit is the enemy's original AI (source 2), not the player's auto-battle.
            (Some(1), Some(id)) if b.fighters[id].team == Team::Enemy => Some(open(b, id, 2)),
            (Some(s), Some(id)) => Some(open(b, id, s)),
            _ => None,
        };
        try_apply_battle(b, a)?;
        if let Some(o) = open {
            self.push(o, b);
        }
        Ok(())
    }

    /// The enemy's turns up to the player's turn or the end, as `verify::run_enemy` plays them; each
    /// enemy move is a sample (source 3 for a recorded «Максимум» move, 2 for the original AI).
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
            match self.max.get(&(b.ordinal, b.decisions)).copied() {
                Some(code) => {
                    let m = MaxMove::from_code(code).ok_or("a recorded «Максимум» move this build does not know")?;
                    if !b.max_move_is_legal(m) {
                        return Err("a recorded «Максимум» move is not legal at its moment".into());
                    }
                    b.decisions += 1;
                    let o = open(b, id, 3);
                    b.play_max_move(m);
                    self.push(o, b);
                }
                None if claimed => return Ok(()),
                None if self.max_on => return Err("a «Максимум» turn has no recorded move".into()),
                None => {
                    let o = open(b, id, 2);
                    b.ai_step();
                    self.push(o, b);
                }
            }
        }
        Err("the battle does not end".into())
    }
}

/// The most enemy steps one battle may take (as the verifier's).
const MAX_ENEMY_STEPS: usize = 10_000;

/// The battle rebuilt from its start and replayed with its recorded acts and enemy moves (as
/// `verify::replay`), with the samples of its positions. Returns the final battle and the samples.
fn play(start: &BattleStart, content: Arc<Content>, entries: &[Entry]) -> Result<(Battle, Vec<Sample>), String> {
    let max: MaxMoves = entries
        .iter()
        .filter_map(|e| match &e.input {
            Input::Engine(EngineInput::Max { battle, decision, code }) => Some(((*battle, *decision), *code)),
            _ => None,
        })
        .collect();
    if !start.max_ai && !max.is_empty() {
        return Err("«Максимум» moves recorded in a battle whose start has no «Максимум»".into());
    }
    let acts: Vec<&BattleAct> = entries
        .iter()
        .filter_map(|e| match &e.input {
            Input::Player(PlayerAction::Battle(a)) => Some(a),
            _ => None,
        })
        .collect();
    let mut r = Replay { max, max_on: start.max_ai, samples: Vec::new() };
    let mut b = start.rebuild(content);
    for (i, act) in acts.iter().enumerate() {
        // A battle recorded before the deployment step has no `Begin`: its first action began it.
        let legacy = b.is_deploying() && !matches!(act, BattleAct::Begin | BattleAct::MoveCard { .. } | BattleAct::SitOut { .. });
        if legacy {
            b.begin();
            r.enemy(&mut b, Some(*act))?;
        }
        r.act(&mut b, act).map_err(|e| format!("act {} is illegal: {e}", i + 1))?;
        r.enemy(&mut b, acts.get(i + 1).copied())?;
    }
    Ok((b, r.samples))
}

/// The reason a battle cannot be sampled, from the verifier's verdict.
fn reason(verdict: Verdict) -> String {
    match verdict {
        Verdict::Ok => "the battle replays".into(),
        Verdict::Suspicious(r) | Verdict::Unverified(r) => r,
    }
}

/// The samples of one battle as the server returns it (the framed metadata and the record), each
/// with its battle's outcome for the mover. `Err` is the reason no sample is taken.
pub fn sample_battle(fetched: &[u8], content: Arc<Content>) -> Result<Vec<Sample>, String> {
    let (meta, record) = frame::decode::<Value>(fetched).map_err(|e| format!("not a battle: {e:?}"))?;
    let claim = Claim::from_meta(&meta)?;
    let (header, start, entries) = read_cut(record).map_err(|e| format!("the record does not read: {e}"))?;
    if header.rules != claim.rules {
        return Err("the record's rules are not the metadata's".into());
    }
    let setups = candidate_setups(&header, &start, &content).map_err(reason)?;
    let mut last_error = None;
    for setup in setups {
        // The engine is not built to take any record: a panic is a replay that does not count.
        let played = crate::diag::catching(|| catch_unwind(AssertUnwindSafe(|| play(&start, setup, &entries))));
        match played {
            Ok(Ok((battle, mut samples))) => {
                let Ok(got) = result_of(&battle) else { continue };
                if got != claim.outcome {
                    last_error = Some("the replay does not end with the uploaded result".to_string());
                    continue;
                }
                for s in &mut samples {
                    let mover_won = if s.side == 0 { matches!(got.winner, Side::Player) } else { !matches!(got.winner, Side::Player) };
                    s.outcome = u8::from(mover_won);
                }
                return Ok(samples);
            }
            Ok(Err(e)) => last_error = Some(e),
            Err(_) => last_error = Some("the replay panicked: the record is not one the engine plays".into()),
        }
    }
    Err(last_error.unwrap_or_else(|| "the replay does not end with the uploaded result".into()))
}

/// The columns of the arrays, one row per sample.
#[derive(Default)]
pub struct Dataset {
    pub feat: Vec<i16>,
    pub legal: Vec<u8>,
    pub meta: Vec<i32>,
    pub rows: usize,
}

impl Dataset {
    pub fn push(&mut self, battle_row: usize, s: &Sample) {
        self.feat.extend_from_slice(&s.feat);
        for k in 0..LEGAL_CAP {
            match s.legal.get(k) {
                Some(c) => self.legal.extend_from_slice(c),
                None => self.legal.extend_from_slice(&[PAD; 3]),
            }
        }
        let m = [battle_row as i32, i32::from(s.source), i32::from(s.side), s.round as i32, i32::from(s.outcome), s.n_legal as i32, s.label, s.step as i32, s.orig];
        self.meta.extend_from_slice(&m);
        self.rows += 1;
    }
}

/// One battle's row of `battles.jsonl`, and its samples into the dataset.
#[derive(Default)]
pub struct Run {
    pub data: Dataset,
    pub rows: Vec<Value>,
}

impl Run {
    /// Samples one input file (`file` is its stem) and adds its row. The row index is the battle's
    /// `battle_row` in the arrays.
    pub fn add(&mut self, file: &str, fetched: &[u8], content: Arc<Content>) {
        let battle_row = self.rows.len();
        let result = crate::diag::catching(|| catch_unwind(AssertUnwindSafe(|| sample_battle(fetched, content))));
        let result = match result {
            Ok(r) => r,
            Err(_) => Err("the sampler panicked".to_string()),
        };
        let row = match result {
            Ok(samples) => {
                for s in &samples {
                    self.data.push(battle_row, s);
                }
                json!({"file": file, "status": "ok", "positions": samples.len(), "sources": tally(&samples)})
            }
            Err(reason) => json!({"file": file, "status": reason}),
        };
        self.rows.push(row);
    }
}

/// Per source: positions, label hits, orig hits, and the decisions dropped past the cap.
fn tally(samples: &[Sample]) -> Value {
    let mut out = serde_json::Map::new();
    for (k, name) in SOURCES.iter().enumerate() {
        let of: Vec<&Sample> = samples.iter().filter(|s| usize::from(s.source) == k).collect();
        if of.is_empty() {
            continue;
        }
        out.insert(
            (*name).into(),
            json!({
                "positions": of.len(),
                "label_hit": of.iter().filter(|s| s.label >= 0).count(),
                "orig_hit": of.iter().filter(|s| s.orig >= 0).count(),
                "dropped": of.iter().map(|s| s.dropped).sum::<usize>(),
            }),
        );
    }
    Value::Object(out)
}

/// The header of an `.npy` array (version 1.0), then its bytes (little-endian, C order).
pub fn write_npy<W: Write>(w: &mut W, descr: &str, shape: &[usize], data: &[u8]) -> io::Result<()> {
    let shape_text = match shape {
        [n] => format!("({n},)"),
        _ => format!("({})", shape.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(", ")),
    };
    let mut header = format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': {shape_text}, }}");
    // The magic, the version and the length take 10 bytes; the header ends with a newline and is
    // padded with spaces so the data starts on a 64-byte boundary.
    let pad = (64 - (10 + header.len() + 1) % 64) % 64;
    header.push_str(&" ".repeat(pad));
    header.push('\n');
    w.write_all(b"\x93NUMPY\x01\x00")?;
    w.write_all(&(header.len() as u16).to_le_bytes())?;
    w.write_all(header.as_bytes())?;
    w.write_all(data)
}

/// Writes the shard into `dir`: the arrays, `battles.jsonl` and `schema.json`.
pub fn write_shard(dir: &Path, run: &Run) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let n = run.data.rows;
    let f = features();
    let feat: Vec<u8> = run.data.feat.iter().flat_map(|v| v.to_le_bytes()).collect();
    let legal: Vec<u8> = run.data.legal.clone();
    let meta: Vec<u8> = run.data.meta.iter().flat_map(|v| v.to_le_bytes()).collect();
    write_npy(&mut BufWriter::new(std::fs::File::create(dir.join("feat.npy"))?), "<i2", &[n, f], &feat)?;
    write_npy(&mut BufWriter::new(std::fs::File::create(dir.join("legal.npy"))?), "|u1", &[n, LEGAL_CAP, 3], &legal)?;
    write_npy(&mut BufWriter::new(std::fs::File::create(dir.join("meta.npy"))?), "<i4", &[n, META_NAMES.len()], &meta)?;
    let mut jsonl = BufWriter::new(std::fs::File::create(dir.join("battles.jsonl"))?);
    for row in &run.rows {
        writeln!(jsonl, "{row}")?;
    }
    jsonl.flush()?;
    let names: Vec<&str> = schema().names.iter().map(|s| s.as_str()).collect();
    let schema_json = json!({
        "feat": names,
        "legal_columns": ["kind", "cell", "fighter"],
        "legal_kinds": {"0..6": "act kind (ActionKind code)", "7": "move", "8": "pass"},
        "legal_cap": LEGAL_CAP,
        "legal_pad": PAD,
        "meta_columns": META_NAMES,
        "sources": SOURCES,
    });
    std::fs::write(dir.join("schema.json"), serde_json::to_string_pretty(&schema_json).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::battle::value::features::features as feature_count;
    use crate::rules::content::Content;
    use crate::rules::recording::battle_start::tests::base;
    use crate::telemetry::verify::tests::{entries, fetched_entries, header, played, played_max};

    /// The fetched frame of a battle the test played (its metadata's game is `dt`).
    fn fetched_of(start: &BattleStart, all: &[Entry], outcome: razdor_wire::analytics::BattleOutcome) -> Vec<u8> {
        fetched_entries(&header(), start, all, outcome, "dt", None)
    }

    #[test]
    fn a_recorded_max_move_is_labelled_by_its_own_child() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        let (start, acts, max, result) = played_max(&c, &dt).expect("a «Максимум» battle of the biggest map ends");
        let mut all = entries(&acts);
        all.extend(max);
        let samples = sample_battle(&fetched_of(&start, &all, result), c).expect("the battle is sampled");
        let max_samples: Vec<&Sample> = samples.iter().filter(|s| s.source == 3).collect();
        assert!(!max_samples.is_empty(), "the «Максимум» enemy moves are samples");
        // Each recorded move is the real move, so its own child is the label (a skip has no legal entry).
        assert!(max_samples.iter().filter(|s| s.label >= 0).count() > 0);
    }

    #[test]
    fn a_player_act_is_labelled_and_the_shapes_are_right() {
        let Some(dt) = base() else { return };
        let c = Arc::new(Content::from_dt(&dt));
        let (start, acts, result) = played(&c, &dt, false, crate::rules::content::ExperimentalRules::default()).expect("a battle of the biggest map ends");
        let samples = sample_battle(&fetched_of(&start, &entries(&acts), result), c).expect("the battle is sampled");
        let hand: Vec<&Sample> = samples.iter().filter(|s| s.source == 0).collect();
        assert!(!hand.is_empty(), "the player's acts are samples");
        assert!(hand.iter().all(|s| s.label >= 0), "every hand act is one of its legal decisions");
        for s in &samples {
            assert_eq!(s.feat.len(), feature_count());
            assert!(s.legal.len() <= LEGAL_CAP);
            assert!(s.outcome <= 1);
        }

        let mut data = Dataset::default();
        for s in &samples {
            data.push(0, s);
        }
        assert_eq!(data.rows, samples.len());
        assert_eq!(data.feat.len(), samples.len() * feature_count());
        assert_eq!(data.legal.len(), samples.len() * LEGAL_CAP * 3);
        assert_eq!(data.meta.len(), samples.len() * META_NAMES.len());
    }

    #[test]
    fn npy_headers_are_aligned_and_name_the_shape() {
        let mut out = Vec::new();
        write_npy(&mut out, "<i2", &[2, 5], &[0u8; 20]).unwrap();
        assert_eq!(&out[..6], b"\x93NUMPY");
        let hlen = u16::from_le_bytes([out[8], out[9]]) as usize;
        assert_eq!((10 + hlen) % 64, 0);
        let text = std::str::from_utf8(&out[10..10 + hlen]).unwrap();
        assert!(text.contains("'shape': (2, 5)"), "{text}");
        assert_eq!(out.len(), 10 + hlen + 20);

        let mut one = Vec::new();
        write_npy(&mut one, "|u1", &[3], &[1, 2, 3]).unwrap();
        let hlen = u16::from_le_bytes([one[8], one[9]]) as usize;
        assert!(std::str::from_utf8(&one[10..10 + hlen]).unwrap().contains("'shape': (3,)"));
    }

    #[test]
    fn a_frame_that_is_not_a_battle_gives_no_samples() {
        let c = Arc::new(Content::builtin());
        assert!(sample_battle(b"not a battle", c).is_err());
    }
}
