"""Memory-mapped loader for the battle-net samples (see README.md for the layout).

A samples root holds one directory per shard, each with feat.npy (int16 [N, F]), legal.npy
(uint8 [N, 64, 3]), meta.npy (int32 [N, 9]) and battles.jsonl (one row per battle; meta's
battle_row is that row's line number). schema.json names the F columns (in the root or in a
shard). Battles join to the install index by the file stem, which is the battle id. Positions
split by install: sha1(install_id) mod 10 gives 0-7 train, 8 val, 9 test.

Model input: the globals (every name starting g_ or r_) and 36 cells of UNIT fields. Cell
index = side * 18 + row * 6 + col (own first, then other; rows front, back, reserve). Each
column is divided by its train scale and clipped to [-1, 1]. UNIT and the global count come from
schema.json (the real one is {"feat": [names]}; 36 * UNIT + gdim must equal F).
"""

import hashlib
import json
import os
import re

import numpy as np

# The columns of meta.npy, as src/telemetry/samples.rs writes them.
META_NAMES = ("battle_row", "source", "side", "round", "outcome", "n_legal", "label", "step",
              "orig")
M_ROW, M_SOURCE, M_SIDE, M_ROUND, M_OUTCOME, M_NLEG, M_LABEL, M_STEP, M_ORIG = range(9)
LEGAL_MAX = 64
KIND_MAX = 8  # kinds 0..8 (0..6 actions, 7 move, 8 pass)
CELLS = 36
SIDE_CELLS = 18
ROWS = ("front", "back", "reserve")
CELL_RE = re.compile(r"^(own|other)\.(front|back|reserve)\.c(\d+)\.(.+)$")
OCC_FIELD = "listed"
ACTIVE_FIELD = "active"
SPLITS = {"train": 0, "val": 1, "test": 2}
SCALE_SAMPLE = 10000
SCALE_BLOCK = 512
# The games kept by default (the index's `game` field); --games overrides it.
DEFAULT_GAMES = "dt,evolution,christmas-2026"


def parse_games(text):
    """A comma list of game names as a tuple; blanks are dropped."""
    return tuple(g.strip() for g in text.split(",") if g.strip())


def install_bucket(install_id):
    """0..9 from sha1(install_id); the same install always lands in the same bucket."""
    return int(hashlib.sha1(install_id.encode("utf-8")).hexdigest(), 16) % 10


def split_of_bucket(bucket):
    """0 train (buckets 0-7), 1 val (8), 2 test (9)."""
    return 0 if bucket < 8 else (1 if bucket == 8 else 2)


def load_names(root, shards):
    """The feature names from schema.json (root first, then the first shard that has one)."""
    paths = [os.path.join(root, "schema.json")] + [os.path.join(root, s, "schema.json") for s in shards]
    for path in paths:
        if os.path.isfile(path):
            with open(path, encoding="utf-8") as f:
                spec = json.load(f)
            break
    else:
        raise FileNotFoundError("no schema.json under " + root)
    if isinstance(spec, dict):
        spec = spec.get("feat", spec.get("names", spec.get("features")))
    if not isinstance(spec, list):
        raise ValueError("schema.json has no list of names")
    return [s["name"] if isinstance(s, dict) else s for s in spec]


class Layout:
    """Column indices of the globals and of the 36 cells, from the schema's names. Raises if the
    names are not a full 2 × 3 × cols grid of cells plus globals."""

    def __init__(self, names):
        glob, cells = [], {}
        for i, n in enumerate(names):
            if n.startswith(("g_", "r_")):
                glob.append(i)
                continue
            m = CELL_RE.match(n)
            if not m:
                raise ValueError(f"column {i} is neither a global nor a cell field")
            key = (0 if m.group(1) == "own" else 1, ROWS.index(m.group(2)), int(m.group(3)))
            cells.setdefault(key, {})[m.group(4)] = i
        cols = max(k[2] for k in cells) + 1
        order = [(s, r, c) for s in (0, 1) for r in range(3) for c in range(cols)]
        if len(order) != CELLS or sorted(cells) != sorted(order):
            raise ValueError("the schema's cells are not a full 2 x 3 x cols grid of 36 cells")
        self.fields = list(cells[order[0]])
        for k in order:
            if list(cells[k]) != self.fields:
                raise ValueError(f"cell {k} has other fields")
        if OCC_FIELD not in self.fields:
            raise ValueError("the cell fields have no " + OCC_FIELD)
        self.glob = np.array(glob, dtype=np.int64)
        self.glob_names = [names[i] for i in glob]
        self.cells = np.array([[cells[k][f] for f in self.fields] for k in order], dtype=np.int64)
        self.occ = self.fields.index(OCC_FIELD)
        if ACTIVE_FIELD not in self.fields:
            raise ValueError("the cell fields have no " + ACTIVE_FIELD)
        self.active = self.fields.index(ACTIVE_FIELD)
        self.unit = len(self.fields)
        self.gdim = len(glob)
        self.model_cols = np.concatenate([self.glob, self.cells.reshape(-1)])
        if len(self.model_cols) != len(names):
            raise ValueError("a column is neither a global nor a cell field")


def active_cells(u_raw, active_col):
    """The acting unit's cell per row: the own-block cell (0..17) whose `active` column is
    nonzero, the first one if several, or -1 when none. u_raw is the raw cell block
    [n, 36, unit]; active_col is Layout.active."""
    mask = u_raw[:, :SIDE_CELLS, active_col] != 0
    first = np.argmax(mask, axis=1).astype(np.int64)
    return np.where(mask.any(axis=1), first, -1)


def load_index(path):
    """battle id -> (install number, bucket, game, verdict). Install ids never leave this
    function."""
    installs, out = {}, {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            if not line.strip():
                continue
            r = json.loads(line)
            inst = r.get("install_id")
            if not inst:
                continue
            num = installs.setdefault(inst, len(installs))
            out[r["id"]] = (num, install_bucket(inst), r.get("game"), r.get("verdict"))
    return out


class Corpus:
    """All kept positions of all shards, in shard order. Positions whose battle is not in the
    index, or whose index `game` is not in `games` (None keeps every game), are dropped.
    `weight` is the per-install cap: min(1, cap / positions of the install); cap 0 means no cap.
    `battle_w` is 1 / (kept positions of the battle) when value_per_battle, else 1; it weights
    the value samples only, so each battle counts the same in the value loss."""

    def __init__(self, root, index_path, install_cap=0, games=None, value_per_battle=True):
        shards = sorted(d for d in os.listdir(root) if os.path.isfile(os.path.join(root, d, "feat.npy")))
        if not shards:
            raise FileNotFoundError("no shard directories under " + root)
        self.layout = Layout(load_names(root, shards))
        index = load_index(index_path)
        self.feat, self.legal = [], []
        metas, shard_ids, locals_, installs, buckets, battle_n = [], [], [], [], [], []
        self.games = None if games is None else tuple(games)
        self.stats = {"shards": len(shards), "positions": 0, "positions_unmatched": 0,
                      "positions_other_game": 0, "battles": 0, "battles_unmatched": 0,
                      "battles_other_game": 0, "games": None if games is None else list(games),
                      "ok_battles_per_game": {}}
        ok_per_game = {}
        for sid, shard in enumerate(shards):
            d = os.path.join(root, shard)
            meta = np.load(os.path.join(d, "meta.npy"))
            feat = np.load(os.path.join(d, "feat.npy"), mmap_mode="r")
            legal = np.load(os.path.join(d, "legal.npy"), mmap_mode="r")
            if feat.shape[1] != len(self.layout.model_cols):
                raise ValueError(shard + ": feat.npy width differs from the schema")
            if meta.shape[1] != len(META_NAMES) or legal.shape[1:] != (LEGAL_MAX, 3):
                raise ValueError(shard + ": meta or legal has the wrong shape")
            stems = []
            with open(os.path.join(d, "battles.jsonl"), encoding="utf-8") as f:
                for line in f:
                    if line.strip():
                        stems.append(os.path.splitext(os.path.basename(json.loads(line)["file"]))[0])
            b_inst = np.full(len(stems), -1, dtype=np.int64)
            b_bucket = np.full(len(stems), -1, dtype=np.int64)
            b_index_miss = np.zeros(len(stems), dtype=bool)
            b_other = np.zeros(len(stems), dtype=bool)
            for i, stem in enumerate(stems):
                hit = index.get(stem)
                if hit is None:
                    self.stats["battles_unmatched"] += 1
                    b_index_miss[i] = True
                elif self.games is not None and hit[2] not in self.games:
                    self.stats["battles_other_game"] += 1
                    b_other[i] = True
                else:
                    b_inst[i], b_bucket[i] = hit[0], hit[1]
                    if hit[3] == "ok":
                        ok_per_game[hit[2]] = ok_per_game.get(hit[2], 0) + 1
            self.stats["battles"] += len(stems)
            row_b = meta[:, M_ROW].astype(np.int64)
            if len(row_b) and (row_b.min() < 0 or row_b.max() >= len(stems)):
                raise ValueError(shard + ": battle_row outside battles.jsonl")
            keep = np.flatnonzero(b_inst[row_b] >= 0)
            dropped = len(meta) - len(keep)
            self.stats["positions"] += len(meta)
            self.stats["positions_unmatched"] += int(b_index_miss[row_b].sum())
            self.stats["positions_other_game"] += int(b_other[row_b].sum())
            if int(b_index_miss[row_b].sum()) + int(b_other[row_b].sum()) != dropped:
                raise ValueError(shard + ": positions dropped without a reason")
            # Kept positions per battle of this shard, for the per-battle value weight.
            per_battle = np.bincount(row_b[keep], minlength=len(stems))
            battle_n.append(per_battle[row_b[keep]])
            metas.append(meta[keep])
            locals_.append(keep)
            shard_ids.append(np.full(len(keep), sid, dtype=np.int64))
            installs.append(b_inst[row_b[keep]])
            buckets.append(b_bucket[row_b[keep]])
            self.feat.append(feat)
            self.legal.append(legal)
        self.meta = np.concatenate(metas).astype(np.int32)
        self.shard = np.concatenate(shard_ids)
        self.local = np.concatenate(locals_)
        self.install = np.concatenate(installs)
        bucket = np.concatenate(buckets)
        self.split = np.where(bucket < 8, 0, np.where(bucket == 8, 1, 2)).astype(np.int8)
        counts = np.bincount(self.install) if len(self.install) else np.zeros(0, dtype=np.int64)
        per = counts[self.install].astype(np.float64)
        self.weight = np.minimum(1.0, cap_ratio(install_cap, per)).astype(np.float32)
        n_battle = np.concatenate(battle_n).astype(np.float64) if battle_n else np.zeros(0)
        self.value_per_battle = bool(value_per_battle)
        if self.value_per_battle:
            self.battle_w = (1.0 / np.maximum(n_battle, 1.0)).astype(np.float32)
        else:
            self.battle_w = np.ones(len(n_battle), dtype=np.float32)
        self.stats["ok_battles_per_game"] = dict(sorted(ok_per_game.items()))

    def rows(self, split):
        """Sorted global row indices of one split ('train', 'val' or 'test')."""
        return np.flatnonzero(self.split == SPLITS[split]).astype(np.int64)

    def fetch(self, rows):
        """(feat int16 [n, F], legal uint8 [n, 64, 3]) of the global rows, in the order given."""
        rows = np.asarray(rows, dtype=np.int64)
        n = len(rows)
        order = np.argsort(rows, kind="stable")
        srt = rows[order]
        width = self.feat[0].shape[1]
        feat = np.empty((n, width), dtype=np.int16)
        legal = np.empty((n, LEGAL_MAX, 3), dtype=np.uint8)
        sh = self.shard[srt]
        for s in np.unique(sh):
            lo, hi = np.searchsorted(sh, [s, s + 1])
            loc = self.local[srt[lo:hi]]
            feat[lo:hi] = self.feat[s][loc]
            legal[lo:hi] = self.legal[s][loc]
        inv = np.empty_like(order)
        inv[order] = np.arange(n)
        return feat[inv], legal[inv]

    def batch(self, rows, scale):
        """The numpy tensors of the given global rows (order kept). `scale` is fit_scale's."""
        rows = np.asarray(rows, dtype=np.int64)
        raw, legal = self.fetch(rows)
        lay = self.layout
        g_scale = scale[:lay.gdim]
        u_scale = scale[lay.gdim:].reshape(CELLS, lay.unit)
        g = np.clip(raw[:, lay.glob].astype(np.float32) / g_scale, -1.0, 1.0)
        u_raw = raw[:, lay.cells]
        u = np.clip(u_raw.astype(np.float32) / u_scale, -1.0, 1.0)
        occ = u_raw[:, :, lay.occ] != 0
        cell = legal[:, :, 1].astype(np.int64)
        cell = np.where(cell < CELLS, cell, -1)
        kind = legal[:, :, 0].astype(np.int64)
        kind = np.where(kind <= KIND_MAX, kind, 0)
        active = active_cells(u_raw, lay.active)
        m = self.meta[rows]
        return {
            "g": g, "u": u, "occ": occ, "cell": cell, "kind": kind, "active": active,
            "n_legal": m[:, M_NLEG].astype(np.int64), "label": m[:, M_LABEL].astype(np.int64),
            "source": m[:, M_SOURCE].astype(np.int64), "side": m[:, M_SIDE].astype(np.int64),
            "outcome": m[:, M_OUTCOME].astype(np.float32), "orig": m[:, M_ORIG].astype(np.int64),
            "weight": self.weight[rows], "bw": self.battle_w[rows],
        }


def cap_ratio(cap, per_install):
    """cap / positions of the install; an infinite ratio when there is no cap."""
    if cap <= 0:
        return np.full(per_install.shape, np.inf)
    return cap / np.maximum(per_install, 1.0)


def fit_scale(corpus, rows, sample=SCALE_SAMPLE, seed=0):
    """Per-column scale of the model's columns (globals, then cells): the train split's 99.9th
    percentile of |x| on a sample, at least 1."""
    rng = np.random.default_rng(seed)
    pick = np.sort(rng.choice(rows, min(sample, len(rows)), replace=False))
    raw, _ = corpus.fetch(pick)
    x = raw[:, corpus.layout.model_cols]
    p = np.concatenate([
        np.percentile(np.abs(x[:, a:a + SCALE_BLOCK].astype(np.float32)), 99.9, axis=0)
        for a in range(0, x.shape[1], SCALE_BLOCK)
    ])
    return np.maximum(p, 1.0).astype(np.float32)


def side_class_weights(corpus, rows):
    """[2, 2] array indexed [side, outcome]: install-weighted totals of each class, so that
    within each mover side wins and losses weigh the same (each class totals half the side)."""
    side = corpus.meta[rows, M_SIDE].astype(np.int64)
    out = corpus.meta[rows, M_OUTCOME].astype(np.int64)
    w = (corpus.weight[rows] * corpus.battle_w[rows]).astype(np.float64)
    tot = np.zeros((2, 2))
    np.add.at(tot, (side, out), w)
    side_tot = tot.sum(axis=1, keepdims=True)
    return np.where(tot > 0, side_tot / (2.0 * np.maximum(tot, 1e-12)), 0.0).astype(np.float32)


def iterate(rows, batch, rng=None):
    """Yields sorted index chunks of `rows` (shuffled first when rng is given)."""
    order = rng.permutation(rows) if rng is not None else rows
    for i in range(0, len(order), batch):
        yield np.sort(order[i:i + batch])
