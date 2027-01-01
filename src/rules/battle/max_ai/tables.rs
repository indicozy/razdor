//! «Максимум»'s memory (Razdor's, the owner's request): a key of everything in a battle that
//! decides how it goes on, the transposition table of searched positions and the cache of
//! rollouts, kept for the whole battle and shared by the threads that search it.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::Mutex;

use super::*;

/// A position's key: a 128-bit hash (two 64-bit multiply-mix streams, `Mix128`) of every field
/// of the battle that its future depends on, the Community patch's globals and the searching
/// side. Any change of one written word changes the key; a collision between two positions
/// could only swap a table's answer, so the streams are built to make it unlikely.
pub type StateKey = u128;

/// A position's key stream: two 64-bit multiply-mix states, fed one 64-bit word at a time as
/// `Hash` writes them (no byte buffer). Each word goes through both states with different
/// constants and rotations, so the two halves are independent; `finish` mixes the count of words.
struct Mix128 {
    a: u64,
    b: u64,
    words: u64,
}

const K1: u64 = 0x9e37_79b9_7f4a_7c15;
const K2: u64 = 0xc2b2_ae3d_27d4_eb4f;

#[inline(always)]
fn mix64(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k
}

impl Mix128 {
    fn new() -> Self {
        Mix128 { a: 0x243f_6a88_85a3_08d3, b: 0x1319_8a2e_0370_7344, words: 0 }
    }

    #[inline(always)]
    fn word(&mut self, v: u64) {
        self.words += 1;
        self.a = (self.a ^ v).wrapping_mul(K1);
        self.a = (self.a ^ (self.a >> 31)).rotate_left(29);
        self.b = (self.b ^ v.rotate_left(32)).wrapping_mul(K2);
        self.b = (self.b ^ (self.b >> 29)).rotate_left(31);
    }

    fn digest(&self) -> u128 {
        let h1 = mix64(self.a ^ self.words.wrapping_mul(K2));
        let h2 = mix64(self.b.wrapping_add(self.words.wrapping_mul(K1)));
        ((h2 as u128) << 64) | h1 as u128
    }
}

impl Hasher for Mix128 {
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.word(u64::from_le_bytes(c.try_into().unwrap_or_default()));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut t = [0u8; 8];
            t[..rest.len()].copy_from_slice(rest);
            self.word(u64::from_le_bytes(t) ^ ((rest.len() as u64) << 56));
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.word(i as u64 | 1 << 60);
    }
    fn write_u16(&mut self, i: u16) {
        self.word(i as u64 | 2 << 60);
    }
    fn write_u32(&mut self, i: u32) {
        self.word(i as u64 | 4 << 60);
    }
    fn write_u64(&mut self, i: u64) {
        self.word(i);
    }
    fn write_u128(&mut self, i: u128) {
        self.word(i as u64);
        self.word((i >> 64) as u64);
    }
    fn write_usize(&mut self, i: usize) {
        self.word(i as u64);
    }
    fn finish(&self) -> u64 {
        self.digest() as u64
    }
}

impl Battle {
    /// The key of the battle as it stands for `side`'s search (with this thread's patch
    /// globals). Every field is named (no `..`), so a field added to `Battle` or `Fighter`
    /// has to be placed here before the code builds; only what never changes how the battle
    /// goes on is left out: the content (one per battle), the log, the AI's record of old
    /// reads (`stale_reads`), the «Максимум» switch, and the fighters' names and what the
    /// cards alone show (the stats at the start, the items, the world spells, the potion
    /// sign), which the rules never read.
    pub(crate) fn max_key(&self, side: Team) -> StateKey {
        let mut m = Mix128::new();
        self.write_key(&mut m, side);
        m.digest()
    }

    fn write_key(&self, h: &mut impl Hasher, side: Team) {
        let Battle {
            content: _,
            formation,
            fighters,
            round,
            log: _,
            log_on: _,
            attacker,
            building_defence,
            strength_defence,
            bare_strengths,
            knight,
            plain_roles,
            cells,
            mean_initiative,
            deploying,
            ended,
            threshold,
            first_threshold,
            cursor,
            current,
            start,
            xp_correction,
            reward_scale,
            reward_cap,
            interactive,
            screen_object,
            splash,
            crippled,
            ai_level,
            surrender_mana,
            stale,
            start_count,
            stale_reads: _,
            predict,
            predicted,
            turn_lost,
            max_turn_lost,
            bench,
            // The deployment's cells: set when the battle begins, so the search (which plans from
            // begun battles) never sees them change.
            deployed: _,
            sitting,
            god,
            max_ai: _,
            // A replay's bookkeeping, not the rules (`rules::recording`).
            ordinal: _,
            decisions: _,
            // The root's move filter only (`Search`'s root, never a table entry).
            max_guard: _,
            // One value for the whole battle, as the battle's tables are; the evaluations
            // that read it (the forced-win search) keep no table entries.
            max_stakes: _,
        } = self;
        side.hash(h);
        patch_globals().hash(h);
        formation.hash(h);
        round.hash(h);
        attacker.hash(h);
        building_defence.hash(h);
        strength_defence.hash(h);
        bare_strengths.hash(h);
        knight.hash(h);
        plain_roles.hash(h);
        cells.hash(h);
        for m in mean_initiative {
            m.to_bits().hash(h);
        }
        deploying.hash(h);
        ended.hash(h);
        threshold.hash(h);
        first_threshold.hash(h);
        cursor.hash(h);
        current.hash(h);
        start.hash(h);
        xp_correction.hash(h);
        reward_scale.hash(h);
        reward_cap.hash(h);
        interactive.hash(h);
        screen_object.hash(h);
        splash.hash(h);
        crippled.hash(h);
        ai_level.hash(h);
        surrender_mana.hash(h);
        stale.hash(h);
        start_count.hash(h);
        predict.hash(h);
        predicted.hash(h);
        turn_lost.hash(h);
        max_turn_lost.hash(h);
        bench.hash(h);
        // The units sitting out (`Battle::sit_out`): by squad index, in squad order.
        sitting.iter().map(|f| f.squad_index).collect::<Vec<_>>().hash(h);
        god.hash(h);
        fighters.len().hash(h);
        for f in fighters {
            let Fighter {
                unit,
                name: _,
                team,
                hp,
                slot,
                is_hero,
                squad_index,
                named,
                level,
                xp,
                sign_off: _,
                base,
                stats,
                at_start: _,
                own: _,
                power,
                mods,
                items: _,
                spells: _,
                drain,
                potion: _,
                blessed,
                cursed,
                actions,
                cur_initiative,
                regen,
                bleed,
                debt,
                owed,
                reserve_move,
                suicided,
                surrender,
                surrendered,
                mark,
                tactical,
                role,
                useful,
                taken,
                lost,
                ai_power,
                ai_role,
            } = f;
            (unit, team, hp, slot, is_hero, squad_index, named, level, xp).hash(h);
            (base, stats, power, mods, drain, blessed, cursed).hash(h);
            (actions, cur_initiative, regen, bleed, debt, owed, reserve_move, suicided, surrender, surrendered, mark).hash(h);
            (tactical, role, useful, taken, lost, ai_power, ai_role).hash(h);
        }
    }
}

/// A `HashMap` hasher for keys that are hashes already: their low 64 bits.
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ b as u64;
        }
    }
    fn write_u128(&mut self, k: u128) {
        self.0 = k as u64;
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type KeyMap<V> = HashMap<StateKey, V, BuildHasherDefault<KeyHasher>>;

/// Two generations: a lookup that finds a key in the old one brings it to the new one; when
/// the new one is full it becomes the old one (the previous old one is dropped). At most
/// twice `cap` entries, the ones used lately kept.
struct Gen<V> {
    new: KeyMap<V>,
    old: KeyMap<V>,
}

impl<V> Default for Gen<V> {
    fn default() -> Self {
        Gen { new: KeyMap::default(), old: KeyMap::default() }
    }
}

impl<V: Copy> Gen<V> {
    fn get(&mut self, k: StateKey, cap: usize) -> Option<V> {
        if let Some(v) = self.new.get(&k) {
            return Some(*v);
        }
        let v = self.old.remove(&k)?;
        self.insert(k, v, cap);
        Some(v)
    }

    fn insert(&mut self, k: StateKey, v: V, cap: usize) {
        if self.new.len() >= cap && !self.new.contains_key(&k) {
            self.old = std::mem::take(&mut self.new);
        }
        self.new.insert(k, v);
    }

    fn len(&self) -> usize {
        self.new.len() + self.old.len()
    }
}

/// What a search proved of a position's score at one depth: `lower ≤ score ≤ upper`
/// (equal when exact), and whether a line was cut by the depth (`cut` false: every line
/// ended in the battle's end, so the bounds hold at any greater depth too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bound {
    pub depth: u8,
    /// The leaves' rollout class (`Search::class`).
    pub class: u8,
    pub cut: bool,
    pub lower: i64,
    pub upper: i64,
}

/// A position in the transposition table: the best move its deepest search found (for the
/// move ordering only) and the bounds of its score at a few depths.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TtEntry {
    pub best: Option<MaxMove>,
    pub best_depth: u8,
    pub bounds: [Option<Bound>; 3],
}

impl TtEntry {
    /// The bounds that hold at `depth` with leaves of `class`: those searched at that
    /// depth, or an uncut search at a smaller one.
    pub fn bound(&self, depth: u8, class: u8) -> Option<Bound> {
        self.bounds.iter().flatten().copied().find(|b| b.class == class && (b.depth == depth || (!b.cut && b.depth <= depth)))
    }

    /// Adds what a search at `b.depth` found (bounds of the same search depth and class
    /// meet); the shallowest record gives way when all three are taken.
    pub fn add(&mut self, b: Bound, best: Option<MaxMove>) {
        if best.is_some() && b.depth >= self.best_depth {
            self.best = best;
            self.best_depth = b.depth;
        }
        if let Some(old) = self.bounds.iter_mut().flatten().find(|o| o.depth == b.depth && o.class == b.class) {
            old.lower = old.lower.max(b.lower);
            old.upper = old.upper.min(b.upper);
            old.cut |= b.cut;
            return;
        }
        let slot = match self.bounds.iter().position(Option::is_none) {
            Some(i) => i,
            None => (0..self.bounds.len()).min_by_key(|&i| self.bounds[i].map_or(0, |o| o.depth)).unwrap_or(0),
        };
        self.bounds[slot] = Some(b);
    }
}

const SHARDS: usize = 16;
/// Entries per generation, all shards together: about 30 MB of positions and 8 MB of
/// rollouts at most.
const TT_CAP: usize = 1 << 17;
const ROLLOUT_CAP: usize = 1 << 17;

#[derive(Default)]
struct Shard {
    tt: Gen<TtEntry>,
    rollouts: Gen<i64>,
}

/// The transposition table and the rollout cache of one battle, safe to share between
/// threads (sharded locks). Whatever is in them only saves work: a search finds the same
/// scores with them or without.
pub struct MaxTables {
    shards: Box<[Mutex<Shard>]>,
}

impl Default for MaxTables {
    fn default() -> Self {
        MaxTables { shards: (0..SHARDS).map(|_| Mutex::new(Shard::default())).collect() }
    }
}

impl MaxTables {
    fn shard(&self, k: StateKey) -> std::sync::MutexGuard<'_, Shard> {
        let i = (k >> 120) as usize % SHARDS;
        self.shards[i].lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn tt_get(&self, k: StateKey) -> Option<TtEntry> {
        self.shard(k).tt.get(k, TT_CAP / SHARDS)
    }

    pub(super) fn tt_add(&self, k: StateKey, b: Bound, best: Option<MaxMove>) {
        let mut s = self.shard(k);
        let mut e = s.tt.get(k, TT_CAP / SHARDS).unwrap_or_default();
        e.add(b, best);
        s.tt.insert(k, e, TT_CAP / SHARDS);
    }

    pub(super) fn rollout_get(&self, k: StateKey) -> Option<i64> {
        self.shard(k).rollouts.get(k, ROLLOUT_CAP / SHARDS)
    }

    pub(super) fn rollout_add(&self, k: StateKey, v: i64) {
        self.shard(k).rollouts.insert(k, v, ROLLOUT_CAP / SHARDS);
    }

    /// Positions and rollouts held.
    pub fn len(&self) -> (usize, usize) {
        self.shards.iter().fold((0, 0), |(a, b), s| {
            let s = s.lock().unwrap_or_else(|e| e.into_inner());
            (a + s.tt.len(), b + s.rollouts.len())
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len() == (0, 0)
    }
}

#[cfg(test)]
mod key_hash_tests {
    use super::*;

    fn digest(words: &[u64]) -> u128 {
        let mut m = Mix128::new();
        for &w in words {
            m.write_u64(w);
        }
        m.digest()
    }

    /// The key depends on every word written, their order and their number.
    #[test]
    fn the_key_follows_every_word_written() {
        let base: Vec<u64> = (0..40u64).map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 7).collect();
        let d = digest(&base);
        assert_eq!(d, digest(&base));
        for i in 0..base.len() {
            let mut w = base.clone();
            w[i] ^= 1 << (i % 64);
            assert_ne!(digest(&w), d, "word {i} changed");
        }
        assert_ne!(digest(&base[..39]), d);
        let mut swapped = base.clone();
        swapped.swap(3, 4);
        assert_ne!(digest(&swapped), d);
    }

    /// Byte writes are absorbed in order, whatever their sizes.
    #[test]
    fn byte_writes_are_absorbed_in_order() {
        let mut a = Mix128::new();
        a.write(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let mut b = Mix128::new();
        b.write(&[1, 2, 3, 4, 5, 6, 7, 8]);
        b.write(&[9]);
        assert_eq!(a.digest(), b.digest());
        let mut c = Mix128::new();
        c.write(&[9, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_ne!(a.digest(), c.digest());
    }
}
