"""The value net's tensors (plan M1, step B1): the dataset's columns in the net's layout, the
integer input transform, and the targets.

Layout: the schema's globals and rules (every name starting `g_` or `r_`, 67 in pilot2) form
`G`; the 36 unit cells (own/other × front/back/reserve × c0..c5, 131 fields each) form `U`
with cell index `side * 18 + row * 6 + col`. `occ` is the cell's `listed` field.

Input transform (what the integer inference will do): a column `x` with shift `s` becomes
`clamp(x >> s, -127, 127)`; the training code divides by 127 to get floats in [-1, 1]. The
shift `s` is the smallest with the train split's 99.9th percentile of `|x|` at most 127.

Targets: `win` = the self-play outcome of the side to move (1 win, 0 loss; rows without a
self-play end are masked out), `margin` = `(selfplay_own − selfplay_other) / (now_own +
now_other)` clipped to [−1, 1], `rwin` = the rollout's outcome (same mask rule). `lg` is the
dataset's log scale (`features::lg` in Rust), computed here for the residual net's rollout inputs.
"""

import os
import re
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import dataset  # noqa: E402

CLIP = 127
ROWS = ("front", "back", "reserve")
CELL_RE = re.compile(r"^(own|other)\.(front|back|reserve)\.c(\d+)\.(.+)$")
SAMPLE = 200_000  # rows used for the shifts' percentile
CHUNK = 32768  # rows per read block in `_gather`


def layout(names):
    """(global column indices, cell column matrix [36, fields], field names). Cell order is
    side-major, then row, then column. Raises if the names are not the generator's layout."""
    glob = [i for i, n in enumerate(names) if n.startswith(("g_", "r_"))]
    cells = {}
    for i, n in enumerate(names):
        m = CELL_RE.match(n)
        if m:
            key = (0 if m.group(1) == "own" else 1, ROWS.index(m.group(2)), int(m.group(3)))
            cells.setdefault(key, {})[m.group(4)] = i
    cols = max(k[2] for k in cells) + 1
    order = [(s, r, c) for s in (0, 1) for r in range(3) for c in range(cols)]
    if sorted(cells) != sorted(order):
        raise ValueError("the schema's cells are not a full 2 x 3 x columns grid")
    fields = list(cells[order[0]])
    for k in order:
        if list(cells[k]) != fields:
            raise ValueError(f"cell {k} has other fields")
    cell_cols = np.array([[cells[k][f] for f in fields] for k in order], dtype=np.int64)
    if len(glob) + cell_cols.size != len(names):
        raise ValueError("a column is neither a global nor a cell field")
    return glob, cell_cols, fields


def lg(v):
    """The log scale of `features::lg`: 16 × floor(log2 v) + the next four bits; 0 for v ≤ 0."""
    v = np.maximum(np.asarray(v, dtype=np.int64), 0)
    n = np.zeros(v.shape, dtype=np.int64)
    for k in range(1, 63):
        n += v >= (1 << k)
    frac = np.where(n >= 4, (v >> np.maximum(n - 4, 0)) & 15, (v << np.maximum(4 - n, 0)) & 15)
    return np.where(v > 0, n * 16 + frac, 0)


def shifts_for(values, block=256):
    """Per column: the smallest s with `99.9th percentile(|x|) >> s` at most CLIP. Columns go in
    blocks of `block`, so the int64 copy stays small (a 200k × 4716 sample would be 7.5 GB)."""
    values = np.asarray(values)
    p = np.concatenate([
        np.percentile(np.abs(values[:, a:a + block].astype(np.int64)), 99.9, axis=0)
        for a in range(0, values.shape[1], block)
    ])
    s = np.zeros(p.shape, dtype=np.int64)
    for k in range(16):
        s += p >= (CLIP + 1) << k
    return s


def _valid(label, ds):
    return label != ds.no_label


def select_rows(folder, split, max_rows=None, seed=0):
    """The global row indices (sorted int64) of one split (0 train, 1 heldout), at most
    `max_rows` of them, drawn at random with `seed`. Reads the meta only."""
    ds = dataset.Dataset(folder)
    idx = np.flatnonzero(np.asarray(ds.meta[:, ds.meta_names.index("split")]) == split)
    if max_rows is not None and len(idx) > max_rows:
        idx = np.sort(np.random.default_rng(seed).choice(idx, max_rows, replace=False))
    return idx.astype(np.int64)


def _rows(rows, total):
    """`rows` as sorted int64 global indices (None: every row); raises unless they are unique,
    increasing and inside 0..total-1."""
    if rows is None:
        return np.arange(total, dtype=np.int64)
    rows = np.asarray(rows, dtype=np.int64)
    if rows.ndim != 1 or (rows.size and (rows[0] < 0 or rows[-1] >= total or np.any(np.diff(rows) <= 0))):
        raise ValueError("rows must be a 1-D, strictly increasing list of indices inside the dataset")
    return rows


def _gather(ds, rows, glob, cell_cols):
    """The global columns `g` [n, len(glob)] and the cell columns `u` [n, 36, fields] of the
    given rows (sorted global indices), int16. Each selected row is read on its own with
    `pread`: memory-mapped pages would count toward the process's RSS."""
    g = np.empty((len(rows), len(glob)), dtype=np.int16)
    u = np.empty((len(rows), *cell_cols.shape), dtype=np.int16)
    row_bytes = ds.width * 2
    start = 0
    for part in ds.manifest["parts"]:
        k = part["records"]
        lo, hi = np.searchsorted(rows, [start, start + k])
        if hi > lo:
            fd = os.open(os.path.join(ds.folder, part["features"]), os.O_RDONLY)
            try:
                buf = np.empty((min(CHUNK, hi - lo), ds.width), dtype="<i2")
                for a in range(lo, hi, CHUNK):
                    b = min(a + CHUNK, hi)
                    for j, r in enumerate(rows[a:b] - start):
                        if os.preadv(fd, [buf[j]], int(r) * row_bytes) != row_bytes:
                            raise OSError(f"short read in {part['features']}")
                    sub = buf[:b - a]
                    g[a:b] = sub[:, glob]
                    u[a:b] = sub[:, cell_cols]
            finally:
                os.close(fd)
        start += k
    return g, u


def load(folder, rollout_extra=False, rows=None):
    """Every position of a generated folder as numpy arrays (see the module doc), or only the
    positions in `rows` (sorted global indices, see `select_rows`; None: all). Per-row arrays
    follow `rows`; `records` is their count and `records_total` the folder's. The shifts are
    always the population's: the percentile over a 200k sample of all split-0 positions, so they
    match a full load and the checkpoints. With `rollout_extra`, `G` gets the residual net's four
    rollout inputs after the 67 globals: the rollout's outcome × 127, lg(rollout own worth),
    lg(rollout other worth), rollout steps."""
    ds = dataset.Dataset(folder)
    glob, cell_cols, fields = layout(ds.names)
    total = ds.records
    rows = _rows(rows, total)
    g, u = _gather(ds, rows, glob, cell_cols)
    occ = u[:, :, fields.index("listed")] != 0
    # Labels and meta are small (a few tens of MB): whole columns, then the selected rows.
    sp = ds.outcome("selfplay_eval").astype(np.int8)
    ro = ds.outcome("rollout_eval").astype(np.int8)
    se = ds.outcome("search_value").astype(np.int8)
    now_own, now_other = ds.label("now_own_worth"), ds.label("now_other_worth")
    sp_own, sp_other = ds.label("selfplay_own_worth"), ds.label("selfplay_other_worth")
    ro_own, ro_other = ds.label("rollout_own_worth"), ds.label("rollout_other_worth")
    margin, m_ok = _margin(sp_own, sp_other, now_own, now_other, ds)
    ro_margin, ro_ok = _margin(ro_own, ro_other, now_own, now_other, ds)
    m_ok &= sp != 0
    # The rollout's four numbers as the search has them (outcome, own worth, other worth,
    # steps); the residual net's extra inputs are made from them by `rollout_inputs`.
    roll = np.stack([
        ro.astype(np.int64),
        np.where(_valid(ro_own, ds), ro_own, 0),
        np.where(_valid(ro_other, ds), ro_other, 0),
        np.clip(np.where(_valid(ds.label("rollout_steps"), ds), ds.label("rollout_steps"), 0), 0, 32767),
    ], axis=1).astype(np.int64)
    split = ds.meta[:, ds.meta_names.index("split")].astype(np.int8)
    install = np.asarray(ds.meta[:, ds.meta_names.index("install")])
    set_ = np.asarray(ds.meta[:, ds.meta_names.index("set")]).astype(np.int16)
    battle = np.asarray(ds.meta[:, ds.meta_names.index("battle")])
    _, cluster = np.unique(
        np.stack([install[rows], set_[rows].astype(np.int64), battle[rows]], axis=1), axis=0, return_inverse=True)
    if rollout_extra:
        g = np.concatenate([g, rollout_inputs(roll[rows])], axis=1)
    # The shifts: the population's 200k sample of split 0 (the same draw whatever `rows` is).
    train_rows = np.flatnonzero(split == 0)
    if len(train_rows) > SAMPLE:
        train_rows = np.random.default_rng(0).choice(train_rows, SAMPLE, replace=False)
    train_rows = np.sort(train_rows)
    sample_g, sample_u = _gather(ds, train_rows, glob, cell_cols)
    if rollout_extra:
        sample_g = np.concatenate([sample_g, rollout_inputs(roll[train_rows])], axis=1)
    shift_g = shifts_for(sample_g)
    shift_u = shifts_for(sample_u.reshape(len(train_rows), -1)).reshape(u.shape[1:])
    del sample_g, sample_u
    return {
        "G": g, "U": u, "occ": occ, "shift_G": shift_g, "shift_U": shift_u,
        "sp": sp[rows], "ro": ro[rows], "se": se[rows],
        "margin": margin[rows].astype(np.float32), "m_ok": m_ok[rows],
        "ro_margin": ro_margin[rows].astype(np.float32), "ro_ok": (ro_ok & (ro != 0))[rows],
        "split": split[rows], "set": set_[rows], "cluster": cluster.reshape(-1).astype(np.int64),
        "set_names": ds.sets, "records": len(rows), "records_total": total,
        "fields": fields, "roll": roll[rows],
    }


def _margin(own, other, now_own, now_other, ds):
    """(own − other) / (now_own + now_other) clipped to [−1, 1]; 0 and not ok without the labels."""
    ok = _valid(own, ds) & _valid(other, ds) & _valid(now_own, ds) & _valid(now_other, ds)
    den = (now_own + now_other).astype(np.float64)
    ok &= den > 0
    val = np.where(ok, (own - other).astype(np.float64) / np.where(den > 0, den, 1.0), 0.0)
    return np.clip(val, -1.0, 1.0), ok


def rollout_inputs(roll):
    """The residual net's four extra globals from the rollout numbers `[outcome, own, other,
    steps]` (int64 rows): outcome × 127, lg(own), lg(other), steps clipped to 0..32767. The
    integer inference (`export.py`, `net.rs`) makes the same four numbers."""
    roll = np.asarray(roll, dtype=np.int64)
    return np.stack([
        roll[:, 0] * CLIP, lg(roll[:, 1]), lg(roll[:, 2]), np.clip(roll[:, 3], 0, 32767),
    ], axis=1).astype(np.int16)


def normalize(x, shift):
    """The integer input transform in torch: `clamp(floor(x / 2^s), ±127) / 127`, exact for int16."""
    import torch

    scale = torch.pow(2.0, -shift.to(torch.float32))
    return torch.floor(x.to(torch.float32) * scale).clamp(-CLIP, CLIP) / CLIP
