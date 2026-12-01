//! The value net's input and the lab's pipeline, checked on the demo's units (the pipeline's
//! small runs write into a temporary folder).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::features;
use super::gen::{self, Config, LABELS, META, NO_LABEL, SETS};
use super::super::tests::{custom_battles, real_sets_in};
use super::super::*;

/// A folder that goes away with its guard.
struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Temp {
        let path = std::env::temp_dir().join(format!("razdor-value-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Temp(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn demo_content() -> Arc<crate::rules::content::Content> {
    Arc::new(crate::rules::content::Content::builtin())
}

/// The bench's first demo battle, begun as the pipeline begins one (the patch's globals as
/// the file has them, no log): the side to move, its key.
fn begun(tag: &str) -> (Battle, Team, u128) {
    let saved = patch_globals();
    set_patch_globals(PatchGlobals::START);
    let (_, mut b) = custom_battles(&demo_content(), tag, 1, 6, 7).remove(0);
    b.log_on = false;
    b.begin();
    let side = b.fighters[b.active().unwrap()].team;
    let key = b.max_key(side);
    set_patch_globals(saved);
    (b, side, key)
}

/// Positions along battles of the demo's units played by the original's AI.
fn positions() -> Vec<Battle> {
    let saved = patch_globals();
    set_patch_globals(PatchGlobals::START);
    let mut out = Vec::new();
    for (_, mut b) in custom_battles(&demo_content(), "demo", 3, 6, 7) {
        b.begin();
        for i in 0..40 {
            if b.active().is_none() {
                break;
            }
            if i % 3 == 0 {
                out.push(b.clone());
            }
            b.auto_step();
        }
    }
    set_patch_globals(saved);
    out
}

fn col(name: &str) -> usize {
    features::schema().names.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} is a column"))
}

#[test]
fn the_feature_vector_is_its_schema() {
    let schema = features::schema();
    assert_eq!((schema.names.len(), schema.divs.len()), (features::features(), features::features()));
    let unique: std::collections::HashSet<&String> = schema.names.iter().collect();
    assert_eq!(unique.len(), schema.names.len(), "every column has a name of its own");
    for name in [
        "g_own_is_player",
        "g_round",
        "g_worth_own_lg",
        "r_build_12",
        "r_row2_def",
        "own.front.c0.exists",
        "own.front.c0.hp",
        "other.back.c4.bonus_poison",
        "other.reserve.c3.record",
        "own.front.c0.stats_attack_blow",
        "own.front.c0.base_hits",
        "own.front.c0.drain_floor",
    ] {
        assert!(schema.names.iter().any(|n| n == name), "{name} is a column");
    }
    let head = schema.names.iter().filter(|n| n.starts_with("g_") || n.starts_with("r_")).count();
    let block = (features::features() - head) / features::CELLS;
    assert_eq!(features::features(), head + features::CELLS * block, "every cell block is as wide as the first");
    for k in 0..features::CELLS {
        let at = head + k * block;
        assert_eq!(schema.names[at], format!("{}.{row}.c{}.exists", if k < features::CELLS / 2 { "own" } else { "other" }, k % features::COLS, row = format!("{:?}", features::ROWS[(k % (features::CELLS / 2)) / features::COLS]).to_lowercase()));
    }
    assert!(schema.divs.iter().all(|d| *d > 0 && d.count_ones() == 1), "the divisors are powers of two");
}

#[test]
fn the_features_see_the_battle_and_the_patch_globals() {
    for b in positions() {
        let Some(id) = b.active() else { continue };
        let side = b.fighters[id].team;
        let v = b.max_feature_vec(side);
        assert_eq!(v.len(), features::features());
        let mut out = vec![0; features::features()];
        assert_eq!(b.max_features(side, &mut out), 0, "the demo's numbers fit i16");
        assert_eq!(out, v);
        let mut c = b.clone();
        assert_eq!(c.max_feature_vec(side), v, "a clone is the same position");
        c.fighters[id].hp -= 1;
        assert_ne!(c.max_feature_vec(side), v, "a point of HP counts");
        let g = patch_globals();
        set_patch_globals(PatchGlobals { hunger_seen: g.hunger_seen + 1, ..g });
        assert_ne!(b.max_feature_vec(side), v, "the patch's globals count");
        set_patch_globals(g);
        c.auto_step();
        assert_ne!(c.max_feature_vec(side), v, "an action changes the position");
        assert_ne!(b.max_feature_vec(side.other()), v, "the other side to move is another position");
    }
}

/// The log scale is integer, monotone and bounded: 16 steps per power of two.
#[test]
fn the_log_scale_is_integer_monotone_and_bounded() {
    use features::lg;
    assert_eq!((lg(0), lg(-5), lg(1), lg(2), lg(3), lg(16), lg(17)), (0, 0, 0, 16, 24, 64, 65));
    assert_eq!(lg(i64::MAX), 1007);
    let mut last = lg(1);
    for v in 2..100_000 {
        let x = lg(v);
        assert!(x >= last && x <= 1023, "lg({v}) = {x} after {last}");
        last = x;
    }
}

/// A unit's numbers are in its cell: the HP, the worth and the actions of every listed unit
/// are where its side, row and column put them, and the unit to act is marked once.
#[test]
fn a_units_numbers_are_in_its_cell() {
    for b in positions() {
        let Some(active) = b.active() else { continue };
        let side = b.fighters[active].team;
        let v = b.max_feature_vec(side);
        let mut standing = 0;
        for (i, f) in b.fighters.iter().enumerate() {
            if !f.listed() {
                continue;
            }
            standing += 1;
            let who = if f.team == side { "own" } else { "other" };
            let cell = |what: &str| col(&format!("{who}.{row}.c{}.{what}", f.slot.col, row = format!("{:?}", f.slot.row).to_lowercase()));
            assert_eq!(v[cell("hp")] as i64, f.hp as i64, "{who} {:?}", f.slot);
            let worth = f.tactical.max(1) as i64 * WORTH_SCALE * f.hp as i64 / f.max_hp().max(1) as i64;
            assert_eq!(v[cell("worth_lg")] as i64, features::lg(worth));
            assert_eq!(v[cell("actions")] as i64, f.actions as i64);
            assert_eq!(v[cell("listed")], 1);
            assert_eq!(v[cell("active")], i16::from(i == active));
            assert_eq!(v[cell("exists")], 1, "a unit stands in an existing cell");
        }
        assert_eq!(features::schema().names.iter().zip(&v).filter(|(n, x)| n.ends_with(".active") && **x == 1).count(), 1, "one unit to act");
        assert_eq!(features::schema().names.iter().zip(&v).filter(|(n, x)| n.ends_with(".listed") && **x == 1).count(), standing);
        assert!(v[col("g_count_own")] + v[col("g_count_other")] > 0);
    }
}

/// One position of a dataset read back: its features, labels and meta.
type Row = (Vec<i16>, Vec<i64>, Vec<i64>);

/// A dataset read back from its files: by key, its features, labels and meta.
struct Dataset {
    records: usize,
    features: usize,
    rows: BTreeMap<u128, Row>,
}

fn read(dir: &Path) -> Dataset {
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
    let (f, l, m) = (manifest["features"].as_u64().unwrap() as usize, manifest["labels"].as_array().unwrap().len(), manifest["meta"].as_array().unwrap().len());
    assert_eq!((l, m), (LABELS.len(), META.len()));
    let mut flat: Vec<(Vec<i16>, Vec<i64>)> = Vec::new();
    for part in manifest["parts"].as_array().unwrap() {
        let n = part["records"].as_u64().unwrap() as usize;
        let features = std::fs::read(dir.join(part["features"].as_str().unwrap())).unwrap();
        let labels = std::fs::read(dir.join(part["labels"].as_str().unwrap())).unwrap();
        assert_eq!(features.len(), n * f * 2, "{}: {n} records of {f} numbers", part["features"]);
        assert_eq!(labels.len(), n * l * 8, "{}", part["labels"]);
        for i in 0..n {
            let feats = (0..f).map(|k| i16::from_le_bytes([features[(i * f + k) * 2], features[(i * f + k) * 2 + 1]])).collect();
            let labs = (0..l).map(|k| i64::from_le_bytes(labels[(i * l + k) * 8..(i * l + k) * 8 + 8].try_into().unwrap())).collect();
            flat.push((feats, labs));
        }
    }
    let meta = std::fs::read(dir.join(manifest["meta_file"].as_str().unwrap())).unwrap();
    let n = manifest["records"].as_u64().unwrap() as usize;
    assert_eq!((meta.len(), flat.len()), (n * m * 8, n), "a meta row and a record per position");
    let mut rows = BTreeMap::new();
    for (row, (feats, labs)) in meta.chunks_exact(m * 8).zip(flat) {
        let row: Vec<i64> = row.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap())).collect();
        let key = (row[1] as u64 as u128) << 64 | row[0] as u64 as u128;
        assert!(rows.insert(key, (feats, labs, row)).is_none(), "a position is kept once");
    }
    let counts: gen::Counts = serde_json::from_value(manifest["counts"].clone()).unwrap();
    assert_eq!(counts.unique as usize, n);
    let _ = counts.unique;
    Dataset { records: n, features: f, rows }
}

/// A small run's config: the demo's 26 battles, a small budget, `threads` threads.
fn small(out: &Path, threads: usize) -> Config {
    Config { out: out.to_owned(), seed: 7, demo_battles: 26, random_per_install: 0, all_hero_classes: false, installs: false, depth: 2, nodes: 120, selfplay_mod: 1, selfplay_from_path: false, chunk: 1000, threads, max_positions: usize::MAX }
}

/// `eval` as [`Battle::max_eval`] makes it for a side whose worth left is `own` against
/// `other`: a win or loss, plus the difference.
fn consistent(eval: i64, own: i64, other: i64) -> bool {
    let won = if eval >= WIN / 2 { WIN } else if eval <= -WIN / 2 { -WIN } else { 0 };
    eval == won + own - other
}

/// The pipeline keeps each position once, and its labels are what the search's own
/// evaluation gives: the rollout is the `oo` game's end, the self-play and the search are
/// functions of the position, and two runs make the same dataset whatever the threads' order.
#[test]
fn the_pipeline_keeps_each_position_once_and_labels_it_as_the_search_does() {
    let (a, b) = (Temp::new("a"), Temp::new("b"));
    let ca = gen::run(&small(&a.0, 2));
    let cb = gen::run(&small(&b.0, 3));
    let (x, y) = (read(&a.0), &read(&b.0));
    assert_eq!(x.rows, y.rows, "the same positions, features, labels and meta in any run");
    assert_eq!((ca.unique as usize, cb.unique as usize), (x.records, y.records));
    assert!(x.records > 200, "{} positions kept of 26 starts", x.records);
    assert!(ca.mm_decisions > 0 && cb.mm_decisions > 0, "the `mm` games are played by Max on both sides");
    assert_eq!(x.features, features::features());
    assert_eq!(ca.positions, x.rows.values().map(|r| r.2[6]).sum::<i64>() as u64, "a position met again is counted, not kept twice");
    assert!(x.rows.values().any(|r| r.2[6] > 1), "some positions are met more than once");
    assert!(x.rows.values().map(|r| r.2[12]).sum::<i64>() >= 25, "the bench's 24 demo battles and the 25th are held out");

    for (feats, labs, meta) in x.rows.values() {
        assert_eq!(feats.len(), x.features);
        let (rollout, own, other, steps) = (labs[0], labs[1], labs[2], labs[3]);
        assert_ne!(rollout, NO_LABEL, "every position has a rollout");
        assert!(consistent(rollout, own, other), "{rollout} {own} {other}");
        assert!(steps > 0);
        // A position a game met has its self-play game (one in one); a harvested one (kind `traj`,
        // bit 16) plays none and has only its game's end, the `mmpath` label.
        let harvested = meta[5] & 16 != 0;
        let sp = labs[4];
        if harvested {
            assert_eq!((sp, labs[5], labs[7]), (NO_LABEL, NO_LABEL, NO_LABEL), "a harvested position has no self-play game");
        } else {
            assert_ne!(sp, NO_LABEL, "every position has a self-play game (one in one)");
            assert!(consistent(sp, labs[5], labs[6]), "{sp} {} {}", labs[5], labs[6]);
            assert!(labs[7] > 0);
        }
        // The `mmpath` label: the end of the `mm` game (or of the self-play game that harvested it).
        assert_eq!(labs[14] != NO_LABEL, harvested || meta[5] & 2 != 0, "an mmpath label for each position on an `mm` path or harvested");
        if labs[14] != NO_LABEL {
            assert!(consistent(labs[14], labs[15], labs[16]), "{} {} {}", labs[14], labs[15], labs[16]);
            assert!(labs[17] > 0);
        }
        if labs[8] != NO_LABEL {
            assert!(labs[10] >= 1 && labs[11] > 0, "a searched first decision has a depth and positions");
            assert_ne!(labs[9], NO_LABEL);
        } else {
            assert_eq!((labs[9], labs[10], labs[11]), (NO_LABEL, NO_LABEL, NO_LABEL), "a single move is not searched");
        }
        // The worth now is the encoder's, on the log scale.
        assert_eq!((feats[col("g_worth_own_lg")] as i64, feats[col("g_worth_other_lg")] as i64), (features::lg(labs[12]), features::lg(labs[13])));
        assert_eq!(meta[9], i64::from(feats[col("g_own_is_player")] == 1));
        let met_mm = meta[5] & 2 != 0;
        assert_eq!(meta[13] != NO_LABEL, met_mm, "an `mm` game's end is the label of the positions it passed");
        if met_mm {
            assert!(meta[13].abs() >= WIN / 2, "the demo's games end");
        }
    }

    // The start of the bench's first demo battle: its rollout label is the end of the `oo`
    // game played here, for the side to move there.
    let (mut b, side, key) = begun("demo");
    let saved = patch_globals();
    set_patch_globals(PatchGlobals::START);
    while b.active().is_some() {
        b.auto_step();
    }
    set_patch_globals(saved);
    let (_, labs, meta) = &x.rows[&key];
    assert_eq!(meta[5] & 1, 1, "the start was met in the `oo` game");
    assert_eq!(meta[7], 0, "at its first action");
    assert_eq!(labs[0], b.max_eval(side), "the rollout from a position of the `oo` game is that game's end");
    assert_eq!((labs[1], labs[2]), (b.max_worth(side), b.max_worth(side.other())));
}

/// `RAZDOR_VALUE_SELFPLAY_FROM_PATH`: a position with an `mmpath` label gets its `selfplay_*` from it
/// and plays no game of its own; the others are labelled as before.
#[test]
fn the_path_flag_takes_the_mmpath_label_for_the_self_play_one() {
    let a = Temp::new("path");
    let c = gen::run(&Config { selfplay_from_path: true, ..small(&a.0, 2) });
    let x = read(&a.0);
    assert!(c.path_skips > 0, "some self-play games were skipped");
    let mut skipped = 0;
    for (_, labs, _) in x.rows.values() {
        if labs[14] != NO_LABEL {
            assert_eq!(labs[4..8], labs[14..18], "the self-play label is the path's when the flag is on");
            skipped += 1;
        }
    }
    assert_eq!(skipped as u64, c.path_skips, "each skipped game is a position with an mmpath label");
}

/// Chunks change which labels a position shared by two chunks gets, not which positions are kept.
#[test]
fn the_chunks_keep_the_same_positions() {
    let (a, b) = (Temp::new("chunk-a"), Temp::new("chunk-b"));
    let ca = gen::run(&small(&a.0, 2));
    let cb = gen::run(&Config { chunk: 7, ..small(&b.0, 2) });
    let (x, y) = (read(&a.0), read(&b.0));
    assert_eq!(x.rows.keys().collect::<Vec<_>>(), y.rows.keys().collect::<Vec<_>>(), "the same keys");
    assert_eq!(ca.unique, cb.unique);
}

/// The held-out marks: the bench's demo battles (the first 24) and every tenth random one;
/// the demo is the first install.
#[test]
fn the_bench_battles_are_held_out() {
    let (starts, info) = gen::starts(&small(Path::new("."), 1));
    assert_eq!((starts.len(), info.len()), (26, 1));
    assert_eq!(info[0].battles.len(), SETS.len());
    for s in &starts {
        assert_eq!(s.set, 4, "{}", s.name);
        assert_eq!(s.split, u8::from(s.index < 24 || s.index % 10 == 0), "{}", s.name);
    }
}

/// A start met again is dropped, and the one kept is held out if either copy was.
#[test]
fn a_start_met_twice_is_kept_once_and_held_out_if_either_copy_is() {
    let (mut starts, _) = gen::starts(&small(Path::new("."), 1));
    let at = starts.iter().position(|s| s.split == 0).expect("a train battle");
    let first = starts.remove(at);
    let twin = gen::Start {
        install: first.install,
        set: first.set,
        index: first.index,
        split: 1,
        name: format!("{} again", first.name),
        battle: first.battle.clone(),
    };
    let (kept, dropped) = gen::dedupe_starts(vec![first, twin]);
    assert_eq!(dropped, 1);
    assert_eq!(kept.len(), 1, "one start for the two copies");
    assert_eq!(kept[0].1.split, 1, "held out: the copy that is dropped was");
    let (kept, dropped) = gen::dedupe_starts(kept.into_iter().map(|(_, s)| s).chain(starts.drain(..1)).collect());
    assert_eq!((kept.len(), dropped), (2, 0), "a different battle is kept");
}

/// The lab's run by hand (`--ignored --nocapture`): `RAZDOR_VALUE_OUT` names the folder.
#[test]
#[ignore]
fn generate_the_value_dataset() {
    let Some(cfg) = Config::from_env() else {
        println!("RAZDOR_VALUE_OUT is not set: nothing is generated");
        return;
    };
    let c = gen::run(&cfg);
    gen::report(&c);
}

/// The fingerprint of the old encoder on the reference positions (see [`print_the_reference_fingerprint`]).
const REFERENCE_FINGERPRINT: u64 = 0x961a_840a_669e_e959;

/// FNV-1a over the vector's bytes (little-endian): a fingerprint of the encoder's output.
fn fingerprint(v: &[i16]) -> u64 {
    v.iter().flat_map(|x| x.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325, |h, byte| (h ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// The first battle of the install in `RAZDOR_DT_DIR` (a real start), else the demo's first
/// one, begun.
fn speed_battle() -> Battle {
    if let Some(dir) = std::env::var_os("RAZDOR_DT_DIR") {
        if let Some(sets) = real_sets_in(Path::new(&dir)) {
            if let Some((_, battles)) = sets.into_iter().next() {
                if let Some((_, mut b)) = battles.into_iter().next() {
                    b.log_on = false;
                    b.begin();
                    return b;
                }
            }
        }
    }
    begun("speed").0
}

/// The encoder's speed: µs per [`Battle::max_features`] call on one thread, on the first real
/// battle (2,000 calls) and on up to 200 real starts (20 calls each, the mean and the worst);
/// ignored, it prints.
#[test]
#[ignore]
fn features_speed() {
    let time = |b: &Battle, calls: u32| {
        let side = b.fighters[b.active().expect("a unit to act")].team;
        let mut out = vec![0; features::features()];
        let start = std::time::Instant::now();
        for _ in 0..calls {
            std::hint::black_box(std::hint::black_box(b).max_features(side, &mut out));
        }
        start.elapsed().as_secs_f64() * 1e6 / f64::from(calls)
    };
    let b = speed_battle();
    println!("features: {:.2} us per call on the first battle ({} numbers)", time(&b, 2000), features::features());
    let mut starts = Vec::new();
    if let Some(dir) = std::env::var_os("RAZDOR_DT_DIR") {
        for (_, battles) in real_sets_in(Path::new(&dir)).unwrap_or_default() {
            for (_, mut b) in battles {
                if b.active().is_none() {
                    b.log_on = false;
                    b.begin();
                }
                if b.active().is_some() {
                    starts.push(b);
                }
            }
        }
    }
    starts.truncate(200);
    if !starts.is_empty() {
        let us: Vec<f64> = starts.iter().map(|b| time(b, 20)).collect();
        let mean = us.iter().sum::<f64>() / us.len() as f64;
        let worst = us.iter().cloned().fold(0.0, f64::max);
        println!("features: {mean:.2} us mean, {worst:.2} us worst over {} real starts", us.len());
    }
}

/// Prints the fingerprint of the reference positions (used to set [`the_encoder_keeps_its_output`]).
#[test]
#[ignore]
fn print_the_reference_fingerprint() {
    let mut all = Vec::new();
    for b in positions().iter().take(20) {
        for side in [Team::Player, Team::Enemy] {
            all.extend(b.max_feature_vec(side));
        }
    }
    println!("reference fingerprint: {:#018x} over {} numbers", fingerprint(&all), all.len());
}

/// The encoder's output on the reference positions is fixed: the fast encoder must give the
/// same numbers as the old one did (the fingerprint of 20 demo positions, both sides to move).
#[test]
fn the_encoder_keeps_its_output() {
    let mut all = Vec::new();
    for b in positions().iter().take(20) {
        for side in [Team::Player, Team::Enemy] {
            all.extend(b.max_feature_vec(side));
        }
    }
    assert_eq!(fingerprint(&all), REFERENCE_FINGERPRINT, "the encoder's numbers changed");
}

/// The net's leaf score: a verdict only when the win logit is past the confidence line, the
/// margin (clipped to ±1) as worth between them.
#[test]
fn the_net_score_is_a_verdict_only_when_sure_and_worth_otherwise() {
    use crate::rules::battle::max_ai::{net_score, NET_CONFIDENT, NET_ONE, WIN};
    assert_eq!(net_score(NET_CONFIDENT, 0, 1000), WIN);
    assert_eq!(net_score(NET_CONFIDENT - 1, 0, 1000), 0);
    assert_eq!(net_score(-NET_CONFIDENT, 0, 1000), -WIN);
    assert_eq!(net_score(0, NET_ONE / 2, 1000), 500);
    assert_eq!(net_score(0, 2 * NET_ONE, 1000), 1000, "the margin is clipped to ±1");
    assert_eq!(net_score(NET_CONFIDENT, -NET_ONE, 1000), WIN - 1000);
}

/// A budget with a net is salted apart from every other budget and from another net's file;
/// without one the salt is the original's (0). Needs `RAZDOR_VALUE_NET` (a `.vnet` file).
#[test]
#[ignore = "needs RAZDOR_VALUE_NET (a .vnet file)"]
fn a_net_budget_has_its_own_key_salt() {
    use crate::rules::battle::max_ai::MaxBudget;
    let path = std::env::var("RAZDOR_VALUE_NET").expect("RAZDOR_VALUE_NET");
    let net: &'static super::net::Net = Box::leak(Box::new(super::net::Net::load(std::path::Path::new(&path)).expect("a net")));
    let plain = MaxBudget::fixed(4, 600);
    assert_eq!(plain.value_net, None);
    let s = MaxBudget { value_net: Some(net), ..plain };
    let r = MaxBudget { value_correct: true, ..s };
    assert_ne!(s.key_salt(), plain.key_salt());
    assert_ne!(r.key_salt(), s.key_salt());
}

/// The leaf's mover is the side to move (the active unit's team), and the searching side only
/// when no unit is to act: the net is asked from the side it was trained on.
#[test]
fn the_leaf_is_read_from_the_side_to_move() {
    use crate::rules::battle::max_ai::leaf_mover;
    let mut other_to_move = 0;
    for b in positions() {
        let Some(i) = b.active() else { continue };
        let mover = b.fighters[i].team;
        assert_eq!(leaf_mover(&b, mover), mover);
        assert_eq!(leaf_mover(&b, mover.other()), mover, "the other side searching still reads the mover");
        other_to_move += 1;
    }
    assert!(other_to_move > 0, "the demo positions have a unit to act");
}

/// On a position where the searching side's opponent is to move, the net's leaf value is the
/// negated score of the net read from the mover's features (and rollout numbers, when given).
/// Needs `RAZDOR_VALUE_NET` (a `.vnet` file), as the other net tests do.
#[test]
#[ignore = "needs RAZDOR_VALUE_NET (a .vnet file)"]
fn the_net_leaf_is_the_negated_score_from_the_movers_view() {
    use crate::rules::battle::max_ai::{net_leaf_value, net_score};
    let path = std::env::var("RAZDOR_VALUE_NET").expect("RAZDOR_VALUE_NET");
    let net: &'static super::net::Net = Box::leak(Box::new(super::net::Net::load(std::path::Path::new(&path)).expect("a net")));
    let rolled = Some([120, 3000, 2500, 7]);
    let mut checked = 0;
    for b in positions() {
        let Some(i) = b.active() else { continue };
        let mover = b.fighters[i].team;
        let searching = mover.other();
        for roll in [None, rolled] {
            let (z, m) = net.eval(&b.max_feature_vec(mover), roll);
            let total = b.max_worth(searching) + b.max_worth(mover);
            let expected = -net_score(z, m, total);
            assert_eq!(net_leaf_value(net, &b, searching, roll), expected);
        }
        let (z, m) = net.eval(&b.max_feature_vec(mover), None);
        let total = b.max_worth(mover) + b.max_worth(searching);
        assert_eq!(net_leaf_value(net, &b, mover, None), net_score(z, m, total), "the mover's own view is not negated");
        checked += 1;
    }
    assert!(checked > 0);
}
