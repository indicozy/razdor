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


def shifts_for(values):
    """Per column: the smallest s with `99.9th percentile(|x|) >> s` at most CLIP."""
    p = np.percentile(np.abs(values.astype(np.int64)), 99.9, axis=0)
    s = np.zeros(p.shape, dtype=np.int64)
    for k in range(16):
        s += p >= (CLIP + 1) << k
    return s


def _valid(label, ds):
    return label != ds.no_label


def load(folder, rollout_extra=False):
    """Every position of a generated folder as numpy arrays (see the module doc). With
    `rollout_extra`, `G` gets the residual net's four rollout inputs after the 67 globals:
    the rollout's outcome × 127, lg(rollout own worth), lg(rollout other worth), rollout steps."""
    ds = dataset.Dataset(folder)
    glob, cell_cols, fields = layout(ds.names)
    n = ds.records
    x = np.empty((n, len(ds.names)), dtype=np.int16)
    start = 0
    for feats, _ in (ds.part(p) for p in range(len(ds.manifest["parts"]))):
        k = feats.shape[0]
        x[start:start + k] = np.asarray(feats)
        start += k
    g = x[:, glob]
    u = x[:, cell_cols]
    del x
    occ = u[:, :, fields.index("listed")] != 0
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
    if rollout_extra:
        g = np.concatenate([g, rollout_inputs(roll)], axis=1)
    split = ds.meta[:, ds.meta_names.index("split")].astype(np.int8)
    install = np.asarray(ds.meta[:, ds.meta_names.index("install")])
    set_ = np.asarray(ds.meta[:, ds.meta_names.index("set")]).astype(np.int16)
    battle = np.asarray(ds.meta[:, ds.meta_names.index("battle")])
    _, cluster = np.unique(np.stack([install, set_.astype(np.int64), battle], axis=1), axis=0, return_inverse=True)
    train_rows = np.flatnonzero(split == 0)
    if len(train_rows) > SAMPLE:
        train_rows = np.random.default_rng(0).choice(train_rows, SAMPLE, replace=False)
    shift_g = shifts_for(g[train_rows])
    shift_u = shifts_for(u[train_rows].reshape(len(train_rows), -1)).reshape(u.shape[1:])
    return {
        "G": g, "U": u, "occ": occ, "shift_G": shift_g, "shift_U": shift_u,
        "sp": sp, "ro": ro, "se": se,
        "margin": margin.astype(np.float32), "m_ok": m_ok,
        "ro_margin": ro_margin.astype(np.float32), "ro_ok": ro_ok & (ro != 0),
        "split": split, "set": set_, "cluster": cluster.reshape(-1).astype(np.int64),
        "set_names": ds.sets, "records": n, "fields": fields, "roll": roll,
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
