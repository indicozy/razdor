"""Unit tests for the value net's loader, model, training and measurement (plan M1, B1-B3), on a
tiny synthetic folder made here (no generator, no game files)."""

import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import unittest

import numpy as np
import torch

import data
import dataset
import eval as measure
import test_dataset as fixture
import train
from model import ValueNet

NO_LABEL = fixture.NO_LABEL
WIN = fixture.WIN
COLS = 6
FIELDS = ["listed", "hp", "worth_lg"]
GLOBALS = ["g_round", "g_own_is_player", "r_rule"]
SETS = ["hero vs map armies", "map armies of near strength", "custom battles", "random custom battles", "demo"]


def write_folder(root, n=120, seed=0):
    rng = np.random.default_rng(seed)
    names = list(GLOBALS) + [f"{s}.{r}.c{c}.{f}" for s in ("own", "other") for r in ("front", "back", "reserve")
                             for c in range(COLS) for f in FIELDS]
    feats = np.zeros((n, len(names)), dtype="<i2")
    feats[:, :len(GLOBALS)] = rng.integers(0, 30, size=(n, len(GLOBALS)))
    feats[:, len(GLOBALS):] = rng.integers(0, 200, size=(n, len(names) - len(GLOBALS)))
    feats[:, len(GLOBALS):][:, 0::len(FIELDS)] = rng.integers(0, 2, size=(n, 36))
    win = rng.integers(0, 2, size=n) * 2 - 1
    labels = np.full((n, len(fixture.LABELS)), NO_LABEL, dtype="<i8")
    col = {k: i for i, k in enumerate(fixture.LABELS)}
    labels[:, col["rollout_eval"]] = np.where(rng.random(n) < 0.9, win, -win) * WIN
    labels[:, col["selfplay_eval"]] = win * WIN
    labels[:, col["search_value"]] = np.where(rng.random(n) < 0.8, win, -win) * WIN
    labels[:, col["search_original_value"]] = win * WIN
    labels[:, col["search_depth"]] = 2
    labels[:, col["search_nodes"]] = 600
    labels[:, col["rollout_steps"]] = rng.integers(1, 50, size=n)
    labels[:, col["rollout_own_worth"]] = rng.integers(0, 5000, size=n)
    labels[:, col["rollout_other_worth"]] = rng.integers(0, 5000, size=n)
    labels[:, col["selfplay_own_worth"]] = rng.integers(0, 5000, size=n)
    labels[:, col["selfplay_other_worth"]] = rng.integers(0, 5000, size=n)
    labels[:, col["now_own_worth"]] = rng.integers(1, 5000, size=n)
    labels[:, col["now_other_worth"]] = rng.integers(1, 5000, size=n)
    meta = np.zeros((n, len(fixture.META)), dtype="<i8")
    battle = np.arange(n) // 4
    meta[:, 2] = 0  # install
    meta[:, 3] = battle % 5  # set
    meta[:, 4] = battle  # battle
    meta[:, 12] = (battle % 4 == 3).astype(np.int64)  # split: every fourth battle held out
    meta[:, 13] = NO_LABEL
    half = n // 2
    manifest = {"format": 1, "config": {}, "no_label": int(NO_LABEL), "win": WIN, "records": n,
                "features": len(names), "labels": fixture.LABELS, "meta": fixture.META, "sets": SETS,
                "kinds": ["oo", "mm", "mo", "om"], "meta_file": "meta.i64",
                "schema": {"names": names, "divs": [1] * len(names)},
                "installs": [{"name": "demo", "unit_types": 3, "battles": [0, 0, 0, 0, 5]}],
                "counts": {}, "parts": []}
    for i, (a, b) in enumerate([(0, half), (half, n)]):
        fn, ln = f"part-{i:02}.features.i16", f"part-{i:02}.labels.i64"
        feats[a:b].tofile(os.path.join(root, fn))
        labels[a:b].tofile(os.path.join(root, ln))
        manifest["parts"].append({"features": fn, "labels": ln, "records": b - a})
    meta.tofile(os.path.join(root, "meta.i64"))
    with open(os.path.join(root, "manifest.json"), "w", encoding="utf-8") as f:
        json.dump(manifest, f)


class Layout(unittest.TestCase):
    def test_cells_are_side_major_and_the_globals_are_the_rest(self):
        names = list(GLOBALS) + [f"{s}.{r}.c{c}.{f}" for s in ("own", "other") for r in ("front", "back", "reserve")
                                 for c in range(COLS) for f in FIELDS]
        glob, cell_cols, fields = data.layout(names)
        self.assertEqual(glob, [0, 1, 2])
        self.assertEqual(fields, FIELDS)
        self.assertEqual(cell_cols.shape, (36, 3))
        self.assertEqual(names[cell_cols[0, 0]], "own.front.c0.listed")
        self.assertEqual(names[cell_cols[18, 0]], "other.front.c0.listed")
        self.assertEqual(names[cell_cols[7, 1]], "own.back.c1.hp")

    def test_lg_is_the_log_scale_of_the_rust_function(self):
        np.testing.assert_array_equal(data.lg(np.array([0, 1, 2, 3, 16, 1000])), [0, 0, 16, 24, 64, 159])

    def test_shift_gives_at_most_127(self):
        shifts = data.shifts_for(np.array([[100], [1000], [-1000], [5]]))
        self.assertEqual(shifts.tolist(), [3])
        x = torch.tensor([1000, -1000, 5], dtype=torch.int16)
        y = data.normalize(x, torch.tensor([3, 3, 0]))
        self.assertTrue(torch.all(y.abs() <= 1.0))
        self.assertAlmostEqual(float(y[0]), 125 / 127, places=6)
        self.assertAlmostEqual(float(y[1]), -125 / 127, places=6)


class Model(unittest.TestCase):
    def test_shapes_and_weights(self):
        net = ValueNet(8, 67)
        g = torch.zeros(4, 67)
        u = torch.zeros(4, 36, 131)
        occ = torch.zeros(4, 36, dtype=torch.bool)
        self.assertEqual(tuple(net(g, u, occ).shape), (4, 3))
        self.assertEqual(net.weights(), 134 * 8 + 8 + 67 * 32 + 32 + (16 + 32) * 64 + 64 + 64 * 3 + 3)

    def test_an_unoccupied_cell_changes_nothing(self):
        torch.manual_seed(0)
        net = ValueNet(8, 3, fields=3).eval()
        g = torch.rand(2, 3)
        u = torch.rand(2, 36, 3)
        occ = torch.zeros(2, 36, dtype=torch.bool)
        occ[:, :18] = True  # only the own side is occupied
        base = net(g, u, occ)
        u2 = u.clone()
        u2[:, 18:] = 99.0  # the other side's cells are empty: what they hold must not count
        self.assertTrue(torch.allclose(base, net(g, u2, occ)))
        occ2 = occ.clone()
        occ2[:, 18:] = True
        self.assertFalse(torch.allclose(base, net(g, u, occ2)))


class EndToEnd(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="razdor-value-train-")
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        self.folder = os.path.join(self.root, "data")
        os.makedirs(self.folder)
        write_folder(self.folder)
        self.ckpt = os.path.join(self.root, "ckpt")
        self.logs = os.path.join(self.root, "logs")

    def run_train(self, net, hidden, name):
        argv = ["train.py", "--data", self.folder, "--net", net, "--hidden", str(hidden), "--name", name,
                "--ckpt", self.ckpt, "--logs", self.logs, "--epochs", "2", "--threads", "1", "--batch", "32"]
        old = sys.argv
        sys.argv = argv
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                train.main()
        finally:
            sys.argv = old

    def test_train_writes_a_checkpoint_and_shifts(self):
        self.run_train("S", 8, "S8")
        self.run_train("R", 8, "R8")
        self.assertTrue(os.path.exists(os.path.join(self.ckpt, "S8.pt")))
        ck = torch.load(os.path.join(self.ckpt, "R8.pt"), weights_only=True)
        self.assertEqual(ck["gdim"], len(GLOBALS) + 4)
        with open(os.path.join(self.ckpt, "norm.json"), encoding="utf-8") as f:
            norm = json.load(f)
        self.assertEqual(sorted(norm), ["R8", "S8"])
        self.assertEqual(len(norm["S8"]["shift_G"]), 3)

    def test_measure_writes_the_table_and_the_gate(self):
        self.run_train("S", 8, "S8")
        out = os.path.join(self.root, "m1.md")
        argv = ["eval.py", "--data", self.folder, "--ckpt", self.ckpt, "--names", "S8", "--out", out]
        old = sys.argv
        sys.argv = argv
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                measure.main()
        finally:
            sys.argv = old
        with open(out, encoding="utf-8") as f:
            text = f.read()
        for key in ("## full", "## random", "| rollout |", "| search_value |", "| S8 |", "Calibration S8", "Verdict:"):
            self.assertIn(key, text)

    def test_the_split_one_rows_are_the_only_measured_ones(self):
        ds = dataset.Dataset(self.folder)
        D = data.load(self.folder, rollout_extra=True)
        held = np.flatnonzero((D["split"] == 1) & (D["sp"] != 0))
        self.assertTrue(np.all(ds.rows("heldout")[held]))


if __name__ == "__main__":
    unittest.main()
