//! The lab's pipeline (M0 of `docs/flows/value-net.md`): positions with their labels, from
//! the installs' battles, for the net's training. Run by the ignored test
//! `generate_the_value_dataset` (`tests.rs`), configured by `RAZDOR_VALUE_*`.
//!
//! A **start** is a battle as a game would begin it: the bench's sets of each install
//! (`real_sets_in`: each map's first armies against the hero, map armies of near strength
//! against each other, custom battles of the install's units), the hero's other two classes
//! against the same armies, and random custom battles of each install's units with worn
//! items, sizes and levels spread wide.
//!
//! Every start is played four ways from its beginning: the original's AI on both sides (`oo`,
//! what a rollout plays), «Максимум» on both sides (`mm`, the self-play), and «Максимум» on
//! one side against the original's AI (`mo`, `om`: what Max meets in the game). Every
//! position before an action of every game is kept once, by [`Battle::max_key`], and gets
//! three labels, all for the side to move (the unit to act):
//!
//! - **rollout**: the rest of the battle by the original's AI on both sides, scored as the
//!   search's leaves are ([`Battle::max_eval`]): today's judge, a win or loss (±2⁴⁰) plus
//!   the worth left of each side. A function of the position.
//! - **selfplay**: the rest by «Максимум» against «Максимум» from that very position, fresh
//!   tables for each side, a node budget (the same on any machine), scored the same way:
//!   stronger play than the rollout, the label to go beyond today's judge by. Also a
//!   function of the position. Every position whose key is a multiple of
//!   [`Config::selfplay_mod`] gets one (all of them at 1).
//! - **search**: the root of that self-play game's first search (the side to move's own):
//!   its minimax value at the depth completed, the original's pick's score, the depth and
//!   the positions spent. A deeper look than one rollout, cheaper than the game.
//!
//! And one more, free: **mm**, the outcome of the `mm` game that passed through the position
//! (none for a position no `mm` game reached).
//!
//! The bench's own battles (the demo's 24 and every second of the install's) are marked as
//! held out (`meta.split` = 1): a net trained on the rest is measured on positions it never
//! saw, on the battles M2's benchmark plays.
//!
//! The files (`manifest.json` lists them, with the schema, the labels' names and the
//! counters): `part-NN.features.i16` and `part-NN.labels.i64` (the positions each thread
//! labelled, in the order it labelled them), `meta.i64` (every position's, by part and index; it
//! holds `mm_eval` too, which only the games' ends give). The set of positions and every
//! number in it are the same in any run with the same config; only their order in the files
//! depends on the threads' timing.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::features;
use super::super::tests::{custom_battles, real_sets_in};
use super::super::*;
use crate::dt::install::DtInstall;
use crate::rules::content::{HeroClass, UnitId};
use crate::rules::custom::{self, Pick};
use crate::rules::game::{Foe, Game};

/// A label a position does not have.
pub(crate) const NO_LABEL: i64 = i64::MIN;

/// The label columns (`manifest.labels`, in order).
pub(crate) const LABELS: [&str; 18] = [
    "rollout_eval",
    "rollout_own_worth",
    "rollout_other_worth",
    "rollout_steps",
    "selfplay_eval",
    "selfplay_own_worth",
    "selfplay_other_worth",
    "selfplay_steps",
    "search_value",
    "search_original_value",
    "search_depth",
    "search_nodes",
    "now_own_worth",
    "now_other_worth",
    "mmpath_eval",
    "mmpath_own_worth",
    "mmpath_other_worth",
    "mmpath_steps",
];
const L_ROLLOUT_EVAL: usize = 0;
const L_ROLLOUT_OWN: usize = 1;
const L_ROLLOUT_OTHER: usize = 2;
const L_ROLLOUT_STEPS: usize = 3;
const L_SELFPLAY_EVAL: usize = 4;
const L_SELFPLAY_OWN: usize = 5;
const L_SELFPLAY_OTHER: usize = 6;
const L_SELFPLAY_STEPS: usize = 7;
const L_SEARCH_VALUE: usize = 8;
const L_SEARCH_ORIGINAL: usize = 9;
const L_SEARCH_DEPTH: usize = 10;
const L_SEARCH_NODES: usize = 11;
const L_NOW_OWN: usize = 12;
const L_NOW_OTHER: usize = 13;
const L_MMPATH_EVAL: usize = 14;
const L_MMPATH_OWN: usize = 15;
const L_MMPATH_OTHER: usize = 16;
const L_MMPATH_STEPS: usize = 17;

/// The meta columns (`manifest.meta`, in order). `mm_eval` is the `mm` game's score for the
/// side to move, a label that only the game's end gives, so it sits with the meta.
pub(crate) const META: [&str; 14] = ["key_lo", "key_hi", "install", "set", "battle", "kinds", "occurrences", "step", "round", "own_is_player", "units_own", "units_other", "split", "mm_eval"];
const M_KEY_LO: usize = 0;
const M_KEY_HI: usize = 1;
const M_INSTALL: usize = 2;
const M_SET: usize = 3;
const M_BATTLE: usize = 4;
const M_KINDS: usize = 5;
const M_OCC: usize = 6;
const M_STEP: usize = 7;
const M_ROUND: usize = 8;
const M_OWN_PLAYER: usize = 9;
const M_UNITS_OWN: usize = 10;
const M_UNITS_OTHER: usize = 11;
const M_SPLIT: usize = 12;
const M_MM_EVAL: usize = 13;

/// The sets (`meta.set`); the demo's battles are the last.
pub(crate) const SETS: [&str; 5] = ["hero vs map armies", "map armies of near strength", "custom battles", "random custom battles", "demo"];
const SET_HERO: usize = 0;
const SET_RANDOM: usize = 3;
const SET_DEMO: usize = 4;

/// The game kinds, as bits of `meta.kinds`: the original's AI on both sides, «Максимум» on
/// both, «Максимум» on the player's side, on the enemy's.
pub(crate) const KINDS: [&str; 4] = ["oo", "mm", "mo", "om"];
const OO: u8 = 1;
const MM: u8 = 2;
const MO: u8 = 4;
const OM: u8 = 8;
/// A position a self-play game passed (not its start): kept by the trajectory harvest. The
/// kind list in the manifest has it as its fifth name (`traj`).
const TRAJ: u8 = 16;

/// Records a thread keeps in memory before writing them.
const FLUSH_AT: usize = 256;
/// The file format's number.
const FORMAT: u32 = 1;

/// The run's parameters (`RAZDOR_VALUE_*`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Config {
    /// The folder to write to; it must hold no dataset (`RAZDOR_VALUE_OUT`).
    pub out: PathBuf,
    pub seed: u64,
    /// Battles of the built-in demo content: the bench's 24, then random ones
    /// (`RAZDOR_VALUE_DEMO`).
    pub demo_battles: usize,
    /// Random custom battles per install, on top of the bench's (`RAZDOR_VALUE_RANDOM`).
    pub random_per_install: usize,
    /// The hero's Archmage and Ranger against the map armies too, not the Knight alone
    /// (`RAZDOR_VALUE_KNIGHT_ONLY` unsets it).
    pub all_hero_classes: bool,
    /// The installs too (`RAZDOR_DT_DIR` and `RAZDOR_COMMUNITY_DIR`), not the demo's content
    /// alone (`RAZDOR_VALUE_NO_INSTALLS` unsets it): the tests' small runs go without.
    pub installs: bool,
    /// The budget of every «Максимум» decision, the self-play's and the games':
    /// actions ahead and positions (`RAZDOR_VALUE_DEPTH`, `RAZDOR_VALUE_NODES`).
    pub depth: u32,
    pub nodes: u64,
    /// One position in this many gets a self-play label (`RAZDOR_VALUE_SELFPLAY_MOD`): those
    /// whose key is a multiple of it, the same ones in every run.
    pub selfplay_mod: u64,
    /// Skip the self-play game of a position that has an `mmpath` label, and take its
    /// `selfplay_*` from that label (`RAZDOR_VALUE_SELFPLAY_FROM_PATH=1`; off by default).
    pub selfplay_from_path: bool,
    /// Starts per chunk (`RAZDOR_VALUE_CHUNK`, 1000): each chunk is played, labelled and harvested
    /// before the next, so the pending positions (a battle each) fit in memory. Chunks change the
    /// mm and trajectory ranks only for positions shared across chunks.
    pub chunk: usize,
    /// Worker threads (`RAZDOR_VALUE_THREADS`); each writes its own part.
    pub threads: usize,
    /// No new start is taken once this many positions are kept (`RAZDOR_VALUE_MAX`).
    pub max_positions: usize,
}

impl Config {
    /// From the environment; `None` without `RAZDOR_VALUE_OUT` (nothing is generated).
    pub(crate) fn from_env() -> Option<Config> {
        let out = PathBuf::from(std::env::var_os("RAZDOR_VALUE_OUT")?);
        let n = |name: &str, default: usize| std::env::var(name).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(default);
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).saturating_sub(2).max(1);
        Some(Config {
            out,
            seed: n("RAZDOR_VALUE_SEED", 2026_1201) as u64,
            demo_battles: n("RAZDOR_VALUE_DEMO", 48).max(24),
            random_per_install: n("RAZDOR_VALUE_RANDOM", 2000),
            all_hero_classes: std::env::var_os("RAZDOR_VALUE_KNIGHT_ONLY").is_none(),
            installs: std::env::var_os("RAZDOR_VALUE_NO_INSTALLS").is_none(),
            depth: n("RAZDOR_VALUE_DEPTH", 4) as u32,
            nodes: n("RAZDOR_VALUE_NODES", 600) as u64,
            selfplay_mod: n("RAZDOR_VALUE_SELFPLAY_MOD", 1).max(1) as u64,
            selfplay_from_path: std::env::var("RAZDOR_VALUE_SELFPLAY_FROM_PATH").is_ok_and(|v| v == "1"),
            chunk: n("RAZDOR_VALUE_CHUNK", 1000).max(1),
            threads: n("RAZDOR_VALUE_THREADS", threads).max(1),
            max_positions: n("RAZDOR_VALUE_MAX", usize::MAX),
        })
    }

    fn budget(&self) -> MaxBudget {
        MaxBudget::fixed(self.depth, self.nodes)
    }
}

/// A battle as a game would begin it.
pub(super) struct Start {
    pub(super) install: usize,
    pub(super) set: usize,
    /// Its place among the install's battles of its set (`meta.battle`).
    pub(super) index: usize,
    /// Held out (1): the bench plays this battle, or it is one of the random battles kept
    /// out of the training.
    pub(super) split: u8,
    pub(super) name: String,
    pub(super) battle: Battle,
}

/// An install, for the manifest (`meta.install` is its place: the demo's is 0).
#[derive(Serialize)]
pub(super) struct InstallInfo {
    name: String,
    unit_types: usize,
    /// Battles per set, in [`SETS`]'s order.
    pub(super) battles: Vec<usize>,
}

/// What was counted, for the manifest.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Counts {
    pub starts: u64,
    /// Every position before an action of every game, duplicates included.
    pub positions: u64,
    pub unique: u64,
    /// Numbers too large for i16.
    pub saturated: u64,
    pub rollouts: u64,
    pub rollout_steps: u64,
    pub rollout_ns: u64,
    /// Rollouts that reached the step cap with the battle under way.
    pub rollout_unfinished: u64,
    pub selfplay_games: u64,
    pub selfplay_decisions: u64,
    pub selfplay_steps: u64,
    pub selfplay_nodes: u64,
    pub selfplay_ns: u64,
    pub selfplay_unfinished: u64,
    /// Self-play games whose first decision was searched (more than one move).
    pub searches: u64,
    /// Max decisions inside `mm` games.
    pub mm_decisions: u64,
    /// Starts dropped because an earlier start has the same key (`dedupe_starts`).
    pub duplicate_starts: u64,
    /// Positions the trajectories of the self-play games added (kind `traj`).
    pub harvested: u64,
    /// Self-play games not played, as their position had an `mmpath` label (the flag).
    pub path_skips: u64,
    pub games: [u64; 4],
    pub game_steps: [u64; 4],
    pub features_ns: u64,
    pub load_ns: u64,
    pub wall_ns: u64,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        macro_rules! sum {
            ($($f:ident),* $(,)?) => { $(self.$f = self.$f.saturating_add(o.$f);)* };
        }
        sum!(starts, positions, unique, saturated, rollouts, rollout_steps, rollout_ns, rollout_unfinished, selfplay_games, selfplay_decisions, selfplay_steps, selfplay_nodes, selfplay_ns, selfplay_unfinished, searches, mm_decisions, duplicate_starts, features_ns, harvested, path_skips);
        for k in 0..4 {
            (self.games[k], self.game_steps[k]) = (self.games[k] + o.games[k], self.game_steps[k] + o.game_steps[k]);
        }
    }
}

/// A kept position's features and labels.
struct Record {
    features: Vec<i16>,
    labels: [i64; LABELS.len()],
}

/// A thread's output files and buffers.
struct Part {
    index: usize,
    features: BufWriter<File>,
    labels: BufWriter<File>,
    pending: Vec<Record>,
    /// Records written so far (a pending record's index is `written` + its place).
    written: usize,
    /// The buffer the rollouts and the self-play games are played in.
    roll: Option<Battle>,
}

impl Part {
    fn new(dir: &Path, index: usize) -> std::io::Result<Part> {
        let file = |what: &str| -> std::io::Result<BufWriter<File>> {
            Ok(BufWriter::with_capacity(1 << 20, File::create(dir.join(format!("part-{index:02}.{what}")))?))
        };
        Ok(Part { index, features: file("features.i16")?, labels: file("labels.i64")?, pending: Vec::new(), written: 0, roll: None })
    }

    fn push(&mut self, r: Record) -> std::io::Result<usize> {
        let idx = self.written + self.pending.len();
        self.pending.push(r);
        if self.pending.len() >= FLUSH_AT {
            self.flush()?;
        }
        Ok(idx)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut bytes = Vec::with_capacity(self.pending.len() * features::features() * 2 + 16);
        for r in &self.pending {
            for v in &r.features {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        self.features.write_all(&bytes)?;
        bytes.clear();
        for r in &self.pending {
            for v in r.labels {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        self.labels.write_all(&bytes)?;
        self.written += self.pending.len();
        self.pending.clear();
        Ok(())
    }
}

/// A kept position: where its record is, how often it was met, in which games, its meta and
/// its `mm` label.
struct Entry {
    part: usize,
    idx: usize,
    occ: u64,
    kinds: u8,
    meta: [i64; META.len()],
    /// The `mm` game that passed it with the lowest rank.
    path: Option<PathEnd>,
}

/// Every kept position, by key, in shards the threads share.
struct Store {
    shards: Vec<Mutex<HashMap<u128, Entry>>>,
}

/// What [`Store::claim`] found.
enum Claim {
    /// The caller keeps it: it makes the record and calls [`Store::fill`].
    New,
    /// Kept already (by this thread or another): counted only.
    Seen,
}

impl Store {
    fn new() -> Store {
        Store { shards: (0..64).map(|_| Mutex::new(HashMap::new())).collect() }
    }

    fn shard(&self, key: u128) -> std::sync::MutexGuard<'_, HashMap<u128, Entry>> {
        self.shards[(key >> 122) as usize].lock().unwrap_or_else(|e| e.into_inner())
    }

    fn claim(&self, key: u128, kind: u8) -> Claim {
        let mut s = self.shard(key);
        match s.get_mut(&key) {
            Some(e) => {
                e.occ += 1;
                e.kinds |= kind;
                Claim::Seen
            }
            None => {
                let mut meta = [0; META.len()];
                meta[M_MM_EVAL] = NO_LABEL;
                s.insert(key, Entry { part: usize::MAX, idx: 0, occ: 1, kinds: kind, meta, path: None });
                Claim::New
            }
        }
    }

    fn fill(&self, key: u128, part: usize, idx: usize, mut meta: [i64; META.len()]) {
        meta[M_KEY_LO] = key as u64 as i64;
        meta[M_KEY_HI] = (key >> 64) as u64 as i64;
        let mut s = self.shard(key);
        if let Some(e) = s.get_mut(&key) {
            // The games of phase 1 gave the mm label already.
            meta[M_MM_EVAL] = e.meta[M_MM_EVAL];
            (e.part, e.idx, e.meta) = (part, idx, meta);
        }
    }

    /// The `mm` game that passed `key` ended as `end` (for the position's side to move). Of
    /// several games, the one with the lowest rank is kept, so the label does not depend on the threads.
    fn path_end(&self, key: u128, end: PathEnd) {
        if let Some(e) = self.shard(key).get_mut(&key) {
            if e.path.is_none_or(|p| end.rank < p.rank) {
                e.meta[M_MM_EVAL] = end.eval;
                e.path = Some(end);
            }
        }
    }

    /// Counts `n` more visits of a kept position (the trajectory's).
    fn add_occ(&self, key: u128, n: u64) {
        if let Some(e) = self.shard(key).get_mut(&key) {
            e.occ += n;
        }
    }

    fn path(&self, key: u128) -> Option<PathEnd> {
        self.shard(key).get(&key).and_then(|e| e.path)
    }

    fn contains(&self, key: u128) -> bool {
        self.shard(key).contains_key(&key)
    }

    fn len(&self) -> usize {
        self.shards.iter().map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).len()).sum()
    }

    /// Every kept position's meta, by part and index, and the parts' record counts.
    fn table(&self, parts: usize) -> (Vec<i64>, Vec<usize>) {
        let mut rows: Vec<Vec<Option<[i64; META.len()]>>> = (0..parts).map(|_| Vec::new()).collect();
        for s in &self.shards {
            for e in s.lock().unwrap_or_else(|e| e.into_inner()).values() {
                assert!(e.part < parts, "a claimed position was never filled");
                let v = &mut rows[e.part];
                if v.len() <= e.idx {
                    v.resize(e.idx + 1, None);
                }
                let mut meta = e.meta;
                (meta[M_KINDS], meta[M_OCC]) = (e.kinds as i64, e.occ as i64);
                v[e.idx] = Some(meta);
            }
        }
        let mut flat = Vec::with_capacity(self.len() * META.len());
        let counts = rows.iter().map(|v| v.len()).collect();
        for v in rows {
            flat.extend(v.into_iter().flatten().flatten());
        }
        (flat, counts)
    }
}

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Units a side of a random battle fields.
const SIZES: [usize; 21] = [1, 2, 3, 3, 4, 4, 5, 5, 5, 6, 6, 6, 7, 7, 7, 8, 8, 9, 10, 11, 12];
/// The level of a unit of a random battle.
const LEVELS: [i32; 18] = [1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 8, 9, 10];

/// A random custom battle of the install's units (`choices`: its unit types with hit
/// points): both armies 1 to 12 units, most 3 to 8, at levels 1 to 10, most 1 to 6, each
/// unit wearing up to two items it may wear, either formation. As the setup screen builds
/// it, the AI at the improved level.
fn random_battle(c: &Content, choices: &[UnitId], rng: &mut Rng) -> Battle {
    let army = |rng: &mut Rng| -> Vec<Pick> {
        (0..SIZES[rng.below(SIZES.len())])
            .map(|_| {
                let mut pick = Pick { unit: choices[rng.below(choices.len())], level: LEVELS[rng.below(LEVELS.len())], items: Vec::new() };
                for _ in 0..rng.below(3) {
                    let wearable = custom::wearable(c, &pick);
                    if wearable.is_empty() {
                        break;
                    }
                    pick.items.push(wearable[rng.below(wearable.len())]);
                }
                pick
            })
            .collect()
    };
    let setup = custom::Setup { armies: [army(rng), army(rng)], control: [custom::Control::Ai; 2], wide: rng.below(2) == 0 };
    setup.battle(c, true).expect("a battle of two armies")
}

/// Adds a start of the demo (install 0) or of the install being loaded; `counts` numbers the
/// battles of each (install, set).
fn push(out: &mut Vec<Start>, counts: &mut [usize], install: usize, set: usize, split: u8, name: String, battle: Battle) {
    let index = counts[install * SETS.len() + set];
    counts[install * SETS.len() + set] += 1;
    out.push(Start { install, set, index, split, name, battle });
}

/// The starts: the demo's, then each install's (`RAZDOR_DT_DIR` first, then every mod's
/// install under `RAZDOR_COMMUNITY_DIR`, a folder that is an earlier one's skipped).
pub(super) fn starts(cfg: &Config) -> (Vec<Start>, Vec<InstallInfo>) {
    let mut rng = Rng(cfg.seed);
    let mut out: Vec<Start> = Vec::new();
    let mut info: Vec<InstallInfo> = Vec::new();
    // The battles so far of each (install, set), for `meta.battle`.
    let mut counted = vec![0; SETS.len()];

    // The demo: the bench's 24 battles (held out), then random ones of its units.
    let demo = Arc::new(crate::rules::content::Content::builtin());
    let choices = custom::choices(&demo);
    let mut bench = custom_battles(&demo, "demo", 24, 6, 7);
    bench.reverse();
    let demo_battles = cfg.demo_battles.max(24);
    for i in 0..demo_battles {
        let b = if i < 24 { bench.pop().expect("the bench's 24 demo battles").1 } else { random_battle(&demo, &choices, &mut rng) };
        push(&mut out, &mut counted, 0, SET_DEMO, u8::from(i < 24 || i % 10 == 0), format!("demo #{i}"), b);
    }
    info.push(InstallInfo { name: "demo".into(), unit_types: choices.len(), battles: counted[..SETS.len()].to_vec() });

    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    if !cfg.installs {
        return (out, info);
    }
    if let Some(dir) = std::env::var_os(crate::dt::install::ENV_VAR) {
        let dir = PathBuf::from(dir);
        dirs.push((dir.file_name().map_or("install".into(), |n| n.to_string_lossy().into_owned()), dir));
    }
    if let Some(dir) = std::env::var_os("RAZDOR_COMMUNITY_DIR") {
        for name in ["evolution", "community-update"] {
            let d = PathBuf::from(&dir).join(name).join("install");
            if d.is_dir() {
                dirs.push((name.into(), d));
            }
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for (name, dir) in dirs {
        let canonical = std::fs::canonicalize(&dir).ok();
        if canonical.as_ref().is_some_and(|c| seen.contains(c)) {
            continue;
        }
        seen.extend(canonical);
        let dt = DtInstall::load(&dir).unwrap_or_else(|e| panic!("{}: {e:?}", dir.display()));
        let c = Arc::new(crate::rules::content::Content::from_dt(&dt));
        let install = info.len();
        let choices = custom::choices(&c);
        counted.resize((install + 1) * SETS.len(), 0);
        let base = install * SETS.len();

        // The bench's sets, the same battles under the same names as `max_bench`. It plays
        // every second of them (counted across the sets), so those are held out.
        let mut k = 0;
        for (title, battles) in real_sets_in(&dir).expect("an install's sets") {
            let set = SETS[..3].iter().position(|s| title.ends_with(s)).expect("a set of the bench");
            for (battle_name, b) in battles {
                push(&mut out, &mut counted, install, set, u8::from(k % 2 == 0), battle_name, b);
                k += 1;
            }
        }

        // The hero's other classes against the same armies; every fourth held out.
        if cfg.all_hero_classes {
            for m in &dt.maps {
                let s = m.load().unwrap_or_else(|e| panic!("{}: {e:?}", m.name));
                for class in HeroClass::ALL.into_iter().skip(1) {
                    let g0 = Game::from_scenario(c.clone(), &s, class);
                    for i in 0..g0.world.armies.len().min(2) {
                        if crate::rules::ai::army_units(&c, &g0.world.armies[i]).is_empty() {
                            continue;
                        }
                        let mut g = Game::from_scenario(c.clone(), &s, class);
                        g.drain_events();
                        g.improved_ai = true;
                        g.foe = Some(Foe::Army(i));
                        let held_out = counted[base + SET_HERO].is_multiple_of(4);
                        push(&mut out, &mut counted, install, SET_HERO, u8::from(held_out), format!("{} hero {class:?} vs army {i}", m.name), g.start_battle());
                    }
                }
            }
        }

        // Random custom battles; every tenth held out.
        for i in 0..cfg.random_per_install {
            push(&mut out, &mut counted, install, SET_RANDOM, u8::from(i % 10 == 0), format!("{name} random #{i}"), random_battle(&c, &choices, &mut rng));
        }
        let own = &counted[base..];
        println!("{name}: {} unit types, {} starts ({})", choices.len(), own.iter().sum::<usize>(), own.iter().enumerate().map(|(s, n)| format!("{} {n}", SETS[s])).collect::<Vec<_>>().join(", "));
        info.push(InstallInfo { name, unit_types: choices.len(), battles: own.to_vec() });
    }
    (out, info)
}

/// A label of a position from the end of a game of «Максимум» on both sides that passed it (the
/// `mmpath_*` columns; the same numbers as `selfplay_*`, from that game instead of a fresh one).
/// `rank` picks one game when several passed it: the lowest wins, whatever the threads did.
#[derive(Clone, Copy)]
struct PathEnd {
    eval: i64,
    own: i64,
    other: i64,
    steps: i64,
    rank: (u128, u64),
}

/// The position before an action of a self-play game.
struct Snap {
    battle: Battle,
    globals: PatchGlobals,
    team: Team,
    step: u64,
}

/// One self-play game from a position.
struct Selfplay {
    eval: i64,
    own: i64,
    other: i64,
    steps: u64,
    /// Each side's score and worth at the end, by [`Team::index`].
    end_eval: [i64; 2],
    end_worth: [i64; 2],
    /// The first decision's search: its value, the original's pick's, the depth, the positions.
    search: Option<(i64, i64, i64, i64)>,
    decisions: u64,
    nodes: u64,
    /// The positions before each action (the first is the start itself).
    trail: Vec<Snap>,
}

/// The rest of the battle by the original's AI on both sides from `b`, as the search's
/// leaves play it ([`rollout`] without a cache or a clock): its score for `side`, each
/// side's worth at the end and the actions it took. The patch's globals are put back.
fn rollout_from(b: &Battle, side: Team, roll: &mut Option<Battle>) -> (i64, i64, i64, u64) {
    let globals = patch_globals();
    let mut r = copy_into(roll.take(), b);
    let mut steps = 0;
    for _ in 0..AUTO_PLAY_STEPS {
        if r.outcome() != Outcome::Ongoing {
            break;
        }
        r.rollout_step(side, false, false);
        steps += 1;
    }
    let out = (r.max_eval(side), r.max_worth(side), r.max_worth(side.other()), steps);
    *roll = Some(r);
    set_patch_globals(globals);
    out
}

/// The rest of the battle by «Максимум» on both sides from `b` at `budget`, each side with
/// fresh tables of its own (as the quick battle plays), from the side to move's decision:
/// its score for that side, each side's worth at the end, the actions and decisions it took,
/// and its first decision's search. Every position before an action goes into `trail`. The
/// patch's globals are put back.
fn selfplay_from(b: &Battle, budget: MaxBudget, roll: &mut Option<Battle>) -> Option<Selfplay> {
    let side = b.active().map(|i| b.fighters[i].team)?;
    let globals = patch_globals();
    let mut r = copy_into(roll.take(), b);
    let tables = [MaxTables::default(), MaxTables::default()];
    let mut search = None;
    let mut trail = Vec::new();
    let (mut steps, mut decisions, mut nodes) = (0, 0, 0);
    for _ in 0..AUTO_PLAY_STEPS {
        let Some(id) = r.active() else { break };
        let team = r.fighters[id].team;
        let before = Snap { battle: r.clone(), globals: patch_globals(), team, step: steps };
        let Some(res) = r.max_choice_with(budget, Some(&tables[team.index()]), None) else { break };
        trail.push(before);
        // A single move (a pass) is not searched.
        if decisions == 0 && res.depth > 0 {
            search = Some((res.value, res.original_value, res.depth as i64, res.nodes as i64));
        }
        decisions += 1;
        nodes += res.nodes;
        r.play_max_move(res.choice);
        steps += 1;
    }
    let (mut end_eval, mut end_worth) = ([0; 2], [0; 2]);
    for t in [Team::Player, Team::Enemy] {
        end_eval[t.index()] = r.max_eval(t);
        end_worth[t.index()] = r.max_worth(t);
    }
    let out = Selfplay { eval: r.max_eval(side), own: r.max_worth(side), other: r.max_worth(side.other()), steps, end_eval, end_worth, search, decisions, nodes, trail };
    *roll = Some(r);
    set_patch_globals(globals);
    Some(out)
}

/// A kept position, waiting for its labels (phase 2): its battle as its game left it, the
/// patch's globals then, the side to move, and the meta it has already.
struct Pending {
    key: u128,
    side: Team,
    battle: Battle,
    globals: PatchGlobals,
    meta: [i64; META.len()],
    /// The end of a game that passed it (`mmpath`), if one did.
    path: Option<PathEnd>,
    /// Found in a self-play game's trajectory: it plays no game of its own.
    harvested: bool,
}

/// A harvested position: its key's rank, its visits in the trails, and the position.
type TrajMap = HashMap<u128, ((u128, u64), u64, Pending)>;

/// The run's shared state.
struct Run<'a> {
    cfg: &'a Config,
    store: Store,
    /// The starts not taken yet (phase 1).
    queue: Mutex<Vec<Start>>,
    /// The kept positions not labelled yet (phase 2): every thread takes the next one.
    pending: Mutex<Vec<Pending>>,
    /// The trajectory positions the self-play games passed, by key: the lowest rank wins.
    traj: Mutex<TrajMap>,
    /// For the progress lines.
    met: AtomicU64,
    taken: AtomicU64,
    labelled: AtomicU64,
}

impl Run<'_> {
    /// Phase 1: the position before the action of `b`'s active unit. Kept once (its key is
    /// claimed by the first copy); a new one is queued in `out` with its meta. Its key.
    fn keep(&self, b: &Battle, kind: u8, start: &Start, step: u64, out: &mut Vec<Pending>, c: &mut Counts) -> u128 {
        let id = b.active().expect("a position has a unit to act");
        let side = b.fighters[id].team;
        let key = b.max_key(side);
        self.met.fetch_add(1, Ordering::Relaxed);
        c.positions += 1;
        if let Claim::Seen = self.store.claim(key, kind) {
            return key;
        }
        c.unique += 1;
        let mut meta = [0; META.len()];
        meta[M_INSTALL] = start.install as i64;
        meta[M_SET] = start.set as i64;
        meta[M_BATTLE] = start.index as i64;
        meta[M_STEP] = step as i64;
        meta[M_ROUND] = b.round as i64;
        meta[M_OWN_PLAYER] = i64::from(side == Team::Player);
        (meta[M_UNITS_OWN], meta[M_UNITS_OTHER]) = listed_units(b, side);
        meta[M_SPLIT] = i64::from(start.split == 1);
        meta[M_MM_EVAL] = NO_LABEL;
        out.push(Pending { key, side, battle: b.clone(), globals: patch_globals(), meta, path: None, harvested: false });
        key
    }

    /// Phase 2 (and 3, for the harvested positions): the features and the labels of a kept
    /// position, into the thread's part, and its meta with the record's place. The patch's
    /// globals are the position's own. A harvested position plays no game of its own: its
    /// labels come from the game that passed it.
    fn label(&self, p: Pending, part: &mut Part, c: &mut Counts) {
        let Pending { key, side, battle: b, globals, meta, path, harvested } = p;
        let path = path.or_else(|| self.store.path(key));
        let saved = patch_globals();
        set_patch_globals(globals);
        let mut labels = [NO_LABEL; LABELS.len()];
        let mut features = vec![0i16; features::features()];
        let t = Instant::now();
        c.saturated += b.max_features(side, &mut features) as u64;
        c.features_ns += t.elapsed().as_nanos() as u64;

        let t = Instant::now();
        let (eval, own, other, steps) = rollout_from(&b, side, &mut part.roll);
        c.rollout_ns += t.elapsed().as_nanos() as u64;
        c.rollouts += 1;
        c.rollout_steps += steps;
        c.rollout_unfinished += u64::from(eval.abs() <= WIN / 2);
        [labels[L_ROLLOUT_EVAL], labels[L_ROLLOUT_OWN], labels[L_ROLLOUT_OTHER], labels[L_ROLLOUT_STEPS]] = [eval, own, other, steps as i64];

        if let Some(pe) = path {
            [labels[L_MMPATH_EVAL], labels[L_MMPATH_OWN], labels[L_MMPATH_OTHER], labels[L_MMPATH_STEPS]] = [pe.eval, pe.own, pe.other, pe.steps];
        }
        if let (true, Some(pe)) = (self.cfg.selfplay_from_path, path) {
            [labels[L_SELFPLAY_EVAL], labels[L_SELFPLAY_OWN], labels[L_SELFPLAY_OTHER], labels[L_SELFPLAY_STEPS]] = [pe.eval, pe.own, pe.other, pe.steps];
            c.path_skips += 1;
        } else if !harvested && key.is_multiple_of(self.cfg.selfplay_mod as u128) {
            let t = Instant::now();
            if let Some(mut sp) = selfplay_from(&b, self.cfg.budget(), &mut part.roll) {
                c.selfplay_ns += t.elapsed().as_nanos() as u64;
                c.selfplay_games += 1;
                c.selfplay_decisions += sp.decisions;
                c.selfplay_steps += sp.steps;
                c.selfplay_nodes += sp.nodes;
                c.selfplay_unfinished += u64::from(sp.eval.abs() <= WIN / 2);
                [labels[L_SELFPLAY_EVAL], labels[L_SELFPLAY_OWN], labels[L_SELFPLAY_OTHER], labels[L_SELFPLAY_STEPS]] = [sp.eval, sp.own, sp.other, sp.steps as i64];
                if let Some((v, o, d, n)) = sp.search {
                    c.searches += 1;
                    [labels[L_SEARCH_VALUE], labels[L_SEARCH_ORIGINAL], labels[L_SEARCH_DEPTH], labels[L_SEARCH_NODES]] = [v, o, d, n];
                }
                let trail = std::mem::take(&mut sp.trail);
                self.harvest(key, &meta, &sp, trail);
            }
        }
        [labels[L_NOW_OWN], labels[L_NOW_OTHER]] = [b.max_worth(side), b.max_worth(side.other())];
        set_patch_globals(saved);

        let idx = part.push(Record { features, labels }).expect("the dataset's files");
        self.store.fill(key, part.index, idx, meta);
        self.labelled.fetch_add(1, Ordering::Relaxed);
    }

    /// The trajectory of a self-play game from the position `key`: each later position it passed
    /// that no kept position has is a candidate, labelled from the game's end for its own side
    /// (its `mmpath`). A candidate's rank is (the position it came from, its step): the lowest
    /// rank wins, so the set and its labels do not depend on the threads.
    fn harvest(&self, key: u128, meta: &[i64; META.len()], sp: &Selfplay, trail: Vec<Snap>) {
        let mut cands = Vec::new();
        for snap in trail.into_iter().skip(1) {
            let ckey = snap.battle.max_key(snap.team);
            if self.store.contains(ckey) {
                continue;
            }
            let (t, k) = (snap.team, snap.step);
            let mut m = *meta;
            m[M_STEP] = meta[M_STEP] + k as i64;
            m[M_ROUND] = snap.battle.round as i64;
            m[M_OWN_PLAYER] = i64::from(t == Team::Player);
            (m[M_UNITS_OWN], m[M_UNITS_OTHER]) = listed_units(&snap.battle, t);
            m[M_MM_EVAL] = NO_LABEL;
            let path = PathEnd {
                eval: sp.end_eval[t.index()],
                own: sp.end_worth[t.index()],
                other: sp.end_worth[t.other().index()],
                steps: (sp.steps - k) as i64,
                rank: (key, k),
            };
            let rank = (key, k);
            cands.push((ckey, rank, Pending { key: ckey, side: t, battle: snap.battle, globals: snap.globals, meta: m, path: Some(path), harvested: true }));
        }
        let mut traj = self.traj.lock().unwrap_or_else(|e| e.into_inner());
        for (ckey, rank, p) in cands {
            match traj.get_mut(&ckey) {
                Some((r, occ, q)) => {
                    *occ += 1;
                    if rank < *r {
                        (*r, *q) = (rank, p);
                    }
                }
                None => {
                    traj.insert(ckey, (rank, 1, p));
                }
            }
        }
    }

    /// Labels the queued positions with the threads, each thread writing its own part.
    fn label_queue(&self, parts: &[Mutex<Part>], name: &str, queued: usize) -> Vec<Counts> {
        let base = self.labelled.load(Ordering::Relaxed);
        phase_threads(
            self.cfg.threads,
            |secs| {
                let done = self.labelled.load(Ordering::Relaxed) - base;
                format!("  {secs:6.0} s: {name}: {done} of {queued} positions labelled ({:.1}%)", 100.0 * done as f64 / queued.max(1) as f64)
            },
            |index| {
                let mut part = parts[index].lock().unwrap_or_else(|e| e.into_inner());
                let mut c = Counts::default();
                loop {
                    let next = self.pending.lock().unwrap_or_else(|e| e.into_inner()).pop();
                    let Some(p) = next else { break };
                    self.label(p, &mut part, &mut c);
                }
                c
            },
        )
    }

}

/// One game from a begun battle `b`: `kind` says who plays («Максимум» at the run's budget
/// on the sides of its bits `mo`/`om`, on both for `mm`), every position before an action is
/// kept, and an `mm` game's end is the `mm` label of each position it passed through.
fn play(run: &Run, b: &mut Battle, kind: u8, start: &Start, out: &mut Vec<Pending>, c: &mut Counts) {
    let budget = run.cfg.budget();
    let max_plays = |team: Team| match kind {
        MM => true,
        MO => team == Team::Player,
        OM => team == Team::Enemy,
        _ => false,
    };
    let tables = [MaxTables::default(), MaxTables::default()];
    let mut path: Vec<(u128, Team, u64)> = Vec::new();
    let mut steps = 0u64;
    for _ in 0..AUTO_PLAY_STEPS {
        let Some(id) = b.active() else { break };
        let team = b.fighters[id].team;
        let key = run.keep(b, kind, start, steps, out, c);
        if kind == MM {
            path.push((key, team, steps));
        }
        if max_plays(team) {
            match b.max_choice_with(budget, Some(&tables[team.index()]), None) {
                Some(r) => {
                    if kind == MM {
                        c.mm_decisions += 1;
                    }
                    b.play_max_move(r.choice);
                }
                None => {
                    b.auto_step();
                }
            }
        } else {
            b.auto_step();
        }
        steps += 1;
    }
    let k = kind.trailing_zeros() as usize;
    c.games[k] += 1;
    c.game_steps[k] += steps;
    if kind == MM {
        // The game's end for each position's side to move (`max_eval` is the other side's negated).
        let rank = (start_rank(start), 0);
        for (key, team, at) in path {
            let end = PathEnd { eval: b.max_eval(team), own: b.max_worth(team), other: b.max_worth(team.other()), steps: (steps - at) as i64, rank };
            run.store.path_end(key, end);
        }
    }
}

/// A worker: takes starts until none are left (or the cap is reached), each from the
/// thread's own patch globals, its kept positions into `out`.
/// A start's rank among the starts (the lowest one's `mm` game is the label of a shared position).
fn start_rank(start: &Start) -> u128 {
    ((start.install as u128) << 80) | ((start.set as u128) << 64) | start.index as u128
}

/// The listed units of `side` and of its enemy, as the meta counts them.
fn listed_units(b: &Battle, side: Team) -> (i64, i64) {
    let listed = |t: Team| b.fighters.iter().filter(|f| f.team == t && f.listed()).count() as i64;
    (listed(side), listed(side.other()))
}

/// The key of a start: its first position's [`Battle::max_key`], begun as the worker begins it
/// (the patch's START globals, no log). `None`: no unit to act, so it is no start at all.
fn start_key(start: &Start) -> Option<u128> {
    let saved = patch_globals();
    set_patch_globals(PatchGlobals::START);
    let mut b = start.battle.clone();
    b.log_on = false;
    b.begin();
    let key = b.active().map(|id| b.max_key(b.fighters[id].team));
    set_patch_globals(saved);
    key
}

/// Keeps each start once, by [`start_key`], in the order given (nothing is sorted). A start whose
/// key was seen is dropped, and the kept one is held out (split 1) if either copy was. Returns the
/// kept starts with their keys, and how many were dropped (`Counts::duplicate_starts`).
pub(super) fn dedupe_starts(starts: Vec<Start>) -> (Vec<(u128, Start)>, u64) {
    let mut seen: HashMap<u128, usize> = HashMap::new();
    let mut kept: Vec<(u128, Start)> = Vec::new();
    let mut dropped = 0;
    for start in starts {
        let Some(key) = start_key(&start) else { continue };
        match seen.get(&key) {
            Some(&j) => {
                dropped += 1;
                if start.split == 1 {
                    kept[j].1.split = 1;
                }
            }
            None => {
                seen.insert(key, kept.len());
                kept.push((key, start));
            }
        }
    }
    (kept, dropped)
}

/// `starts.tsv`: one line per kept start, `key_hex \t install \t set \t index \t split \t name`.
fn write_starts(dir: &Path, starts: &[(u128, Start)]) -> std::io::Result<()> {
    let mut w = BufWriter::new(File::create(dir.join("starts.tsv"))?);
    for (key, s) in starts {
        writeln!(w, "{key:032x}\t{}\t{}\t{}\t{}\t{}", s.install, s.set, s.index, s.split, s.name.replace(['\t', '\n'], " "))?;
    }
    w.flush()
}

fn worker(run: &Run, out: &mut Vec<Pending>, c: &mut Counts) {
    loop {
        let start = {
            let mut q = run.queue.lock().unwrap_or_else(|e| e.into_inner());
            if run.store.len() >= run.cfg.max_positions {
                break;
            }
            q.pop()
        };
        let Some(start) = start else { break };
        run.taken.fetch_add(1, Ordering::Relaxed);
        c.starts += 1;
        let saved = patch_globals();
        // A game begins a battle with the patch's globals as the file has them.
        set_patch_globals(PatchGlobals::START);
        let mut b = start.battle.clone();
        b.log_on = false;
        b.begin();
        let begun = patch_globals();
        for kind in [OO, MM, MO, OM] {
            set_patch_globals(begun);
            let mut g = b.clone();
            play(run, &mut g, kind, &start, out, c);
        }
        set_patch_globals(saved);
    }
}

/// Runs `work` (given its thread's index) on `threads` threads, and waits for all of them;
/// their results in index order. `progress` is printed every 15 s while they run.
fn phase_threads<T: Send>(threads: usize, progress: impl Fn(f64) -> String + Sync, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let t = Instant::now();
    let active = &AtomicU64::new(threads as u64);
    let work = &work;
    let progress = &progress;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|index| {
                scope.spawn(move || {
                    crate::i18n::set_silent(true);
                    let r = work(index);
                    active.fetch_sub(1, Ordering::Relaxed);
                    r
                })
            })
            .collect();
        // Polled every 200 ms, so the phase ends promptly; a line every 15 s.
        scope.spawn(move || {
            let mut ticks = 0u32;
            while active.load(Ordering::Relaxed) > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                ticks += 1;
                if ticks.is_multiple_of(75) {
                    println!("{}", progress(t.elapsed().as_secs_f64()));
                }
            }
        });
        handles.into_iter().map(|h| h.join().expect("a worker panicked")).collect()
    })
}

/// Prints what a run did, in one line.
pub(crate) fn report(c: &Counts) {
    let ms = |ns: u64, n: u64| ns as f64 / 1e6 / n.max(1) as f64;
    let per_s = |n: u64, ns: u64| n as f64 / (ns as f64 / 1e9).max(1e-9);
    let wall = c.wall_ns as f64 / 1e9;
    println!(
        "{} starts, {} games ({}); {} positions met, {} kept ({} kept per start); load {:.1} s, all {:.1} s on the threads' clock",
        c.starts,
        c.games.iter().sum::<u64>(),
        KINDS.iter().enumerate().map(|(k, n)| format!("{n} {}", c.games[k])).collect::<Vec<_>>().join(", "),
        c.positions,
        c.unique,
        c.unique as f64 / c.starts.max(1) as f64,
        c.load_ns as f64 / 1e9,
        wall
    );
    println!(
        "  rollouts: {} ({:.1} ms each, {:.1} actions each; {:.0} unfinished); {:.0} per thread-second; features {:.1} µs each, {} saturated",
        c.rollouts,
        ms(c.rollout_ns, c.rollouts),
        c.rollout_steps as f64 / c.rollouts.max(1) as f64,
        c.rollout_unfinished,
        per_s(c.rollouts, c.rollout_ns),
        c.features_ns as f64 / 1e3 / c.unique.max(1) as f64,
        c.saturated
    );
    println!(
        "  self-play games: {} ({:.1} ms each, {:.1} decisions and {:.0} positions spent each, {:.0} unfinished); {:.1} decisions per thread-second",
        c.selfplay_games,
        ms(c.selfplay_ns, c.selfplay_games),
        c.selfplay_decisions as f64 / c.selfplay_games.max(1) as f64,
        c.selfplay_nodes as f64 / c.selfplay_games.max(1) as f64,
        c.selfplay_unfinished,
        per_s(c.selfplay_decisions, c.selfplay_ns)
    );
    let games: Vec<String> = KINDS.iter().enumerate().map(|(k, n)| format!("{n}: {} games, {:.1} actions each", c.game_steps[k] as f64 / c.games[k].max(1) as f64, c.games[k])).collect();
    println!("  trajectory: {} positions added from the self-play games; {} self-play games skipped (RAZDOR_VALUE_SELFPLAY_FROM_PATH)", c.harvested, c.path_skips);
    println!("  games by kind ({}): {}; Max decisions in mm games: {}", KINDS.join(", "), games.join("; "), c.mm_decisions);
}

/// The run: writes the dataset into `cfg.out`; its counts.
pub(crate) fn run(cfg: &Config) -> Counts {
    let t0 = Instant::now();
    let manifest_path = cfg.out.join("manifest.json");
    assert!(!manifest_path.exists(), "{} holds a dataset already: remove it or choose another folder", manifest_path.display());
    std::fs::create_dir_all(&cfg.out).expect("the dataset's folder");
    let (starts, installs) = starts(cfg);
    let (kept, dropped) = dedupe_starts(starts);
    write_starts(&cfg.out, &kept).expect("the starts' file");
    let mut total = Counts { load_ns: t0.elapsed().as_nanos() as u64, duplicate_starts: dropped, ..Default::default() };
    let starts: Vec<Start> = kept.into_iter().map(|(_, s)| s).collect();
    let run = &Run { cfg, store: Store::new(), queue: Mutex::new(Vec::new()), pending: Mutex::new(Vec::new()), traj: Mutex::new(HashMap::new()), met: AtomicU64::new(0), taken: AtomicU64::new(0), labelled: AtomicU64::new(0) };
    let n = starts.len();
    println!("{} installs, {n} starts, {} threads; «Максимум» at {} actions and {} positions; one position in {} gets a self-play label; {} starts a chunk", installs.len(), cfg.threads, cfg.depth, cfg.nodes, cfg.selfplay_mod, cfg.chunk);
    println!("  {dropped} duplicate starts dropped (each kept once, held out if any copy was)");
    // The parts: each thread writes its own, in every chunk's phases.
    let parts: Vec<Mutex<Part>> = (0..cfg.threads).map(|i| Mutex::new(Part::new(&cfg.out, i).expect("a part's files"))).collect();
    let mut rest = starts;
    rest.reverse();
    let mut chunk_no = 0;
    while !rest.is_empty() {
        chunk_no += 1;
        let chunk: Vec<Start> = (0..cfg.chunk).map_while(|_| rest.pop()).collect();
        let size = chunk.len();
        *run.queue.lock().unwrap_or_else(|e| e.into_inner()) = chunk;
        println!("chunk {chunk_no}: {size} starts ({} of {n} taken so far)", run.taken.load(Ordering::Relaxed));
        // Phase 1: the start games. Every kept position is queued with its meta, not yet labelled.
        let t1 = Instant::now();
        let found = phase_threads(
            cfg.threads,
            |secs| {
                format!(
                    "  {secs:6.0} s: phase 1: {} of {n} starts taken, {} positions met, {} kept ({:.0} kept per wall-second)",
                    run.taken.load(Ordering::Relaxed),
                    run.met.load(Ordering::Relaxed),
                    run.store.len(),
                    run.store.len() as f64 / secs.max(1.0)
                )
            },
            |_| {
                let mut out = Vec::new();
                let mut c = Counts::default();
                worker(run, &mut out, &mut c);
                (out, c)
            },
        );
        for (out, c) in found {
            total.add(&c);
            run.pending.lock().unwrap_or_else(|e| e.into_inner()).extend(out);
        }
        let queued = run.pending.lock().unwrap_or_else(|e| e.into_inner()).len();
        println!("phase 1 done in {:.1} s: {queued} positions kept, all queued for their labels", t1.elapsed().as_secs_f64());
        // Phase 2: the labels. Every thread takes the next queued position when it is free, so
        // none waits while another still labels a long one.
        let t2 = Instant::now();
        for c in run.label_queue(&parts, "phase 2", queued) {
            total.add(&c);
        }
        println!("phase 2 done in {:.1} s", t2.elapsed().as_secs_f64());
        // Phase 3: the trajectory positions (found by the self-play games, none kept before), labelled
        // from their games' ends and their rollouts; they play no game.
        let t3 = Instant::now();
        let mut harvest: Vec<(u64, Pending)> = run.traj.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, (_, occ, p))| (occ, p)).collect();
        harvest.sort_by_key(|(_, p)| p.key);
        let mut hits = 0;
        for (occ, p) in &harvest {
            assert!(matches!(run.store.claim(p.key, TRAJ), Claim::New), "a harvested position is new");
            run.store.add_occ(p.key, occ - 1);
            hits += occ;
        }
        let n3 = harvest.len();
        total.harvested += n3 as u64;
        total.unique += n3 as u64;
        total.positions += hits;
        run.pending.lock().unwrap_or_else(|e| e.into_inner()).extend(harvest.into_iter().map(|(_, p)| p));
        for c in run.label_queue(&parts, "phase 3", n3) {
            total.add(&c);
        }
        println!("phase 3 done in {:.1} s: {n3} trajectory positions", t3.elapsed().as_secs_f64());
    }
    for p in &parts {
        p.lock().unwrap_or_else(|e| e.into_inner()).flush().expect("a part's files");
    }
    let (meta, per_part) = run.store.table(cfg.threads);
    assert_eq!(meta.len() / META.len(), total.unique as usize, "every kept position has its meta");
    assert_eq!(per_part.iter().sum::<usize>(), total.unique as usize, "every kept position is in a part");
    write_i64(&mut BufWriter::new(File::create(cfg.out.join("meta.i64")).expect("meta.i64")), &meta).expect("meta.i64");
    total.wall_ns = t0.elapsed().as_nanos() as u64;
    let manifest = Manifest {
        format: FORMAT,
        created: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        config: cfg.clone(),
        features: features::features(),
        labels: LABELS.to_vec(),
        meta: META.to_vec(),
        sets: SETS.to_vec(),
        kinds: KINDS.iter().copied().chain(["traj"]).collect(),
        no_label: NO_LABEL,
        win: WIN,
        schema: features::schema(),
        installs,
        parts: (0..cfg.threads).map(|i| PartInfo { features: format!("part-{i:02}.features.i16"), labels: format!("part-{i:02}.labels.i64"), records: per_part[i] }).collect(),
        meta_file: "meta.i64".into(),
        records: total.unique as usize,
        counts: total.clone(),
    };
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest).expect("the manifest")).expect("the manifest");
    total
}

fn write_i64(w: &mut impl Write, v: &[i64]) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(1 << 16);
    for x in v.chunks(4096) {
        bytes.clear();
        for v in x {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        w.write_all(&bytes)?;
    }
    w.flush()
}

#[derive(Serialize)]
struct PartInfo {
    features: String,
    labels: String,
    records: usize,
}

#[derive(Serialize)]
struct Manifest {
    format: u32,
    created: u64,
    config: Config,
    features: usize,
    labels: Vec<&'static str>,
    meta: Vec<&'static str>,
    sets: Vec<&'static str>,
    kinds: Vec<&'static str>,
    no_label: i64,
    /// `max_eval`'s win or loss term.
    win: i64,
    schema: &'static features::Schema,
    installs: Vec<InstallInfo>,
    parts: Vec<PartInfo>,
    meta_file: String,
    records: usize,
    counts: Counts,
}
