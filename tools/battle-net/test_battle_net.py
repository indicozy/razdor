"""Tests for the battle-net scripts on a tiny synthetic samples root (CPU only).

Run from this directory: python -I -m unittest test_battle_net -v
"""

import contextlib
import hashlib
import io
import json
import os
import shutil
import sys
import tempfile
import unittest

os.environ.setdefault("CUDA_VISIBLE_DEVICES", "")
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402

import data  # noqa: E402
import eval as evaluate  # noqa: E402
import gate  # noqa: E402
import train  # noqa: E402
import model  # noqa: E402

GLOBALS = ["g_own_is_player", "g_round", "g_worth_own_lg", "g_worth_other_lg", "r_build_12"]
FIELDS = ["listed", "hp", "strength", "active"]
ROWS = ("front", "back", "reserve")
N_INSTALL_PER_BUCKET = 2
BATTLES_PER_SHARD = 60
ROWS_PER_SHARD = 500
SHARDS = ("shard_a", "shard_b")


def schema_names():
    names = list(GLOBALS)
    for side in ("own", "other"):
        for row in ROWS:
            for c in range(6):
                for f in FIELDS:
                    names.append(f"{side}.{row}.c{c}.{f}")
    return names


def own_active_cols(names):
    """Column index of the `active` field of each own-block cell 0..17."""
    out = []
    for row in ROWS:
        for c in range(6):
            out.append(names.index(f"own.{row}.c{c}.active"))
    return np.array(out)


def make_index(path, rng):
    """Installs with two per bucket 0..9, so every split has installs. Returns the battle
    ids per install (kept only in memory)."""
    installs = []
    seen = set()
    while len(installs) < 10 * N_INSTALL_PER_BUCKET:
        inst = "%032x" % rng.integers(0, 2**63)
        bucket = data.install_bucket(inst)
        if sum(1 for i in installs if data.install_bucket(i) == bucket) < N_INSTALL_PER_BUCKET and inst not in seen:
            installs.append(inst)
            seen.add(inst)
    lines = []
    battles = []
    for k, inst in enumerate(installs):
        for j in range(3):
            bid = hashlib.md5(f"{k}-{j}".encode()).hexdigest()
            battles.append(bid)
            lines.append({"id": bid, "install_id": inst, "game": "dt",
                          "verdict": "win", "tags": [], "winner": int(j % 2)})
    with open(path, "w", encoding="utf-8") as f:
        for r in lines:
            f.write(json.dumps(r) + "\n")
    return battles


def make_samples(root, index_path, rng):
    battles = make_index(index_path, rng)
    names = schema_names()
    with open(os.path.join(root, "schema.json"), "w", encoding="utf-8") as f:
        json.dump({"feat": names}, f)
    n_cols = len(names)
    act_cols = own_active_cols(names)
    for shard in SHARDS:
        d = os.path.join(root, shard)
        os.makedirs(d)
        pick = rng.choice(len(battles), BATTLES_PER_SHARD, replace=False)
        with open(os.path.join(d, "battles.jsonl"), "w", encoding="utf-8") as f:
            for i in pick:
                f.write(json.dumps({"file": battles[i] + ".bin", "status": "ok"}) + "\n")
        n = ROWS_PER_SHARD
        feat = rng.integers(-200, 200, size=(n, n_cols)).astype(np.int16)
        # Occupancy: about half the cells are listed, the rest zero.
        feat[:, len(GLOBALS):] = np.where(rng.random((n, n_cols - len(GLOBALS))) < 0.5,
                                          feat[:, len(GLOBALS):], 0)
        # The active column is 0 everywhere except one own cell per row, the acting unit.
        feat[:, act_cols] = 0
        acting = rng.integers(0, 18, size=n)
        feat[np.arange(n), act_cols[acting]] = 1
        legal = np.full((n, 64, 3), 255, dtype=np.uint8)
        meta = np.zeros((n, 9), dtype=np.int32)
        for r in range(n):
            n_leg = int(rng.integers(1, 12))
            legal[r, :n_leg, 0] = rng.integers(0, 9, size=n_leg)
            cells = rng.integers(0, 36, size=n_leg).astype(np.uint8)
            cells[rng.random(n_leg) < 0.2] = 255
            legal[r, :n_leg, 1] = cells
            legal[r, :n_leg, 2] = 255
            label = int(rng.integers(-1, n_leg))
            meta[r] = [rng.integers(0, len(pick)), rng.integers(0, 4), rng.integers(0, 2),
                       rng.integers(1, 40), rng.integers(0, 2), n_leg, label,
                       rng.integers(0, 50), int(rng.integers(-1, n_leg))]
        np.save(os.path.join(d, "feat.npy"), feat)
        np.save(os.path.join(d, "legal.npy"), legal)
        np.save(os.path.join(d, "meta.npy"), meta)


class BattleNetTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="battle-net-test-")
        cls.root = os.path.join(cls.tmp, "samples")
        os.makedirs(cls.root)
        cls.index = os.path.join(cls.tmp, "index.jsonl")
        make_samples(cls.root, cls.index, np.random.default_rng(7))

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_layout(self):
        lay = data.Layout(schema_names())
        self.assertEqual(lay.gdim, len(GLOBALS))
        self.assertEqual(lay.unit, len(FIELDS))
        self.assertEqual(lay.cells.shape, (36, len(FIELDS)))
        self.assertEqual(FIELDS[lay.active], "active")
        self.assertEqual(FIELDS[lay.occ], "listed")
        # Cell 0 is own/front/c0, cell 18 is other/front/c0, cell 6 is own/back/c0.
        names = schema_names()
        self.assertEqual(names[lay.cells[0, 0]], "own.front.c0.listed")
        self.assertEqual(names[lay.cells[18, 0]], "other.front.c0.listed")
        self.assertEqual(names[lay.cells[6, 0]], "own.back.c0.listed")

    def test_loader_and_split(self):
        corpus = data.Corpus(self.root, self.index, install_cap=0)
        self.assertGreater(corpus.stats["positions"], 0)
        self.assertEqual(corpus.stats["battles_unmatched"], 0)
        total = sum(len(corpus.rows(s)) for s in ("train", "val", "test"))
        self.assertEqual(total, len(corpus.meta))
        for s in ("train", "val", "test"):
            self.assertGreater(len(corpus.rows(s)), 0, s)
        # The split is a function of the install's bucket only.
        raw, legal = corpus.fetch(np.arange(len(corpus.meta)))
        self.assertEqual(raw.shape[0], len(corpus.meta))
        self.assertEqual(legal.shape[1:], (64, 3))
        for s in range(3):
            rows = np.flatnonzero(corpus.split == s)
            buckets = set(np.unique(corpus.install[rows]))
            self.assertTrue(buckets)
        # Random sample of fetch: order kept.
        shuffled = np.array([5, 0, 3], dtype=np.int64)
        f1, _ = corpus.fetch(shuffled)
        f2, _ = corpus.fetch(np.sort(shuffled))
        np.testing.assert_array_equal(f1[0], f2[2])

    def test_install_cap(self):
        corpus = data.Corpus(self.root, self.index, install_cap=10)
        counts = np.bincount(corpus.install)
        for inst in np.unique(corpus.install):
            m = corpus.install == inst
            self.assertAlmostEqual(float(corpus.weight[m].sum()), min(10.0, float(counts[inst])), places=3)
            self.assertLessEqual(float(corpus.weight[m].max()), 1.0)

    def test_batch_shapes_and_ranges(self):
        corpus = data.Corpus(self.root, self.index)
        rows = corpus.rows("train")[:32]
        scale = data.fit_scale(corpus, corpus.rows("train"))
        b = corpus.batch(rows, scale)
        lay = corpus.layout
        self.assertEqual(b["g"].shape, (32, lay.gdim))
        self.assertEqual(b["u"].shape, (32, 36, lay.unit))
        self.assertLessEqual(float(np.abs(b["u"]).max()), 1.0)
        self.assertEqual(b["occ"].dtype, np.bool_)
        self.assertTrue(((b["cell"] >= -1) & (b["cell"] < 36)).all())
        # Synthetic rows always have exactly one active own cell.
        self.assertEqual(b["active"].shape, (32,))
        self.assertTrue(((b["active"] >= 0) & (b["active"] < 18)).all())

    def test_model_forward(self):
        net = model.BattleNet(unit=3, gdim=5)
        self.assertGreater(net.n_params(), 0)
        import torch
        g = torch.zeros(4, 5)
        u = torch.zeros(4, 36, 3)
        occ = torch.zeros(4, 36, dtype=torch.bool)
        cell = torch.full((4, 64), -1, dtype=torch.long)
        kind = torch.zeros(4, 64, dtype=torch.long)
        n_legal = torch.tensor([1, 2, 0, 64])
        active = torch.tensor([0, 5, -1, 17])
        value, logits = net(g, u, occ, cell, kind, n_legal, active)
        self.assertEqual(value.shape, (4,))
        self.assertEqual(logits.shape, (4, 64))
        self.assertLess(float(logits[0, 1].detach()), -1e3)

    def test_train_one_epoch_and_eval(self):
        out = os.path.join(self.tmp, "run")
        with contextlib.redirect_stdout(io.StringIO()):
            train.main(["--samples", self.root, "--index", self.index, "--out", out,
                        "--epochs", "1", "--batch", "128", "--device", "cpu",
                        "--hidden", "16", "--glob-out", "8", "--mix", "16",
                        "--policy-hidden", "16", "--install-cap", "100"])
        self.assertTrue(os.path.isfile(os.path.join(out, "best.pt")))
        with open(os.path.join(out, "log.jsonl"), encoding="utf-8") as f:
            rec = json.loads(f.readline())
        self.assertEqual(rec["epoch"], 1)
        self.assertTrue(np.isfinite(rec["val_loss"]))
        rep_dir = os.path.join(self.tmp, "report")
        with contextlib.redirect_stdout(io.StringIO()):
            evaluate.main(["--samples", self.root, "--index", self.index,
                           "--ckpt", os.path.join(out, "best.pt"), "--split", "test",
                           "--out", rep_dir, "--device", "cpu"])
        with open(os.path.join(rep_dir, "report.json"), encoding="utf-8") as f:
            rep = json.load(f)
        self.assertEqual(rep["split"], "test")
        self.assertGreater(rep["rows"], 0)
        for key in ("all", "mover_player", "mover_enemy", "enemy_won"):
            self.assertIn(key, rep["value"]["model"])
            self.assertIn(key, rep["value"]["baseline_logistic"])
        self.assertIn("ece", rep["value"]["model"]["all"])
        self.assertIn("top1", rep["policy"]["all"])
        self.assertTrue(os.path.isfile(os.path.join(rep_dir, "report.md")))
        with open(os.path.join(rep_dir, "report.md"), encoding="utf-8") as f:
            text = f.read()
        self.assertIn("Value", text)
        # No install ids in the outputs.
        with open(self.index, encoding="utf-8") as f:
            installs = {json.loads(line)["install_id"] for line in f if line.strip()}
        with open(os.path.join(rep_dir, "report.json"), encoding="utf-8") as f:
            blob = f.read() + text
        self.assertFalse(any(i in blob for i in installs))

    def test_game_filter_drops_rows(self):
        # Every second battle of the index is another game: the filter drops exactly those.
        other = os.path.join(self.tmp, "index-games.jsonl")
        with open(self.index, encoding="utf-8") as f, open(other, "w", encoding="utf-8") as g:
            for i, line in enumerate(f):
                r = json.loads(line)
                if i % 2:
                    r["game"] = "evolution-other"
                g.write(json.dumps(r) + "\n")
        every = data.Corpus(self.root, other, games=None)
        kept = data.Corpus(self.root, other, games=("dt",))
        self.assertEqual(every.stats["positions_other_game"], 0)
        self.assertGreater(kept.stats["positions_other_game"], 0)
        self.assertEqual(kept.stats["positions_other_game"] + len(kept.meta),
                         every.stats["positions"] - every.stats["positions_unmatched"])
        self.assertLess(len(kept.meta), len(every.meta))
        self.assertEqual(kept.stats["games"], ["dt"])
        self.assertEqual(set(kept.stats["ok_battles_per_game"]) - {"dt"}, set())

    def test_per_battle_weights_sum_to_one_per_battle(self):
        corpus = data.Corpus(self.root, self.index, install_cap=0, value_per_battle=True)
        # A battle is (shard, battle_row); its positions' weights sum to 1.
        keys = corpus.shard.astype(np.int64) * 10**6 + corpus.meta[:, data.M_ROW].astype(np.int64)
        sums = np.bincount(np.unique(keys, return_inverse=True)[1], weights=corpus.battle_w)
        np.testing.assert_allclose(sums, 1.0, rtol=1e-5)
        # Class weights still give each class half of its side, with the per-battle factor.
        rows = corpus.rows("train")
        cw = data.side_class_weights(corpus, rows)
        w = (corpus.weight[rows] * corpus.battle_w[rows]).astype(np.float64)
        side = corpus.meta[rows, data.M_SIDE]
        out = corpus.meta[rows, data.M_OUTCOME]
        for sd in (0, 1):
            tot = [w[(side == sd) & (out == o)].sum() * cw[sd, o] for o in (0, 1)]
            if sum(w[side == sd]) > 0:
                self.assertAlmostEqual(tot[0], tot[1], places=3)

    def test_train_writes_three_checkpoints(self):
        out = os.path.join(self.tmp, "three-ckpt")
        with contextlib.redirect_stdout(io.StringIO()):
            train.main(["--samples", self.root, "--index", self.index, "--out", out,
                        "--epochs", "2", "--batch", "128", "--device", "cpu",
                        "--hidden", "16", "--glob-out", "8", "--mix", "16",
                        "--policy-hidden", "16", "--games", "dt"])
        for name in ("best.pt", "best_value.pt", "best_policy.pt", "last.pt"):
            self.assertTrue(os.path.isfile(os.path.join(out, name)), name)
        import torch
        sel = {n: torch.load(os.path.join(out, n), map_location="cpu", weights_only=True)["selected"]
               for n in ("best.pt", "best_value.pt", "best_policy.pt")}
        self.assertEqual(sel, {"best.pt": "loss", "best_value.pt": "value",
                               "best_policy.pt": "policy"})

    def test_resident_batch_matches_corpus(self):
        # The resident store on the CPU gives the same tensors as Corpus.batch, for shuffled
        # rows across shards, with a small load chunk so several chunks are used.
        import torch
        corpus = data.Corpus(self.root, self.index, install_cap=10)
        scale = data.fit_scale(corpus, corpus.rows("train"))
        subset = np.union1d(corpus.rows("train")[::2], corpus.rows("val"))
        store = train.ResidentStore(corpus, subset, scale, torch.device("cpu"), chunk=7)
        rows = np.random.default_rng(3).permutation(subset)[:200]
        ref = corpus.batch(rows, scale)
        got = store.batch(rows)
        self.assertEqual(set(ref), set(got))
        for k in ref:
            g = got[k].numpy()
            if ref[k].dtype == np.bool_:
                self.assertEqual(g.dtype, np.bool_, k)
                np.testing.assert_array_equal(g, ref[k], err_msg=k)
            elif ref[k].dtype == np.float32:
                self.assertEqual(g.dtype, np.float32, k)
                self.assertEqual(g.shape, ref[k].shape, k)
                self.assertTrue(np.allclose(g, ref[k], rtol=0, atol=1e-6), k)
            else:
                self.assertEqual(g.dtype, np.int64, k)
                np.testing.assert_array_equal(g, ref[k], err_msg=k)
        # Edge row 0: a kind above KIND_MAX and a cell at or above 36 map to 0 and -1; with no
        # active own cell, active is -1.
        k = int(store.pos[int(rows[0])])
        store.legal[k, 0, 0] = 9
        store.legal[k, 0, 1] = 40
        store.x[k, store.gdim:].view(36, store.unit)[:18, corpus.layout.active] = 0
        out = store.batch(rows[:1])
        self.assertEqual(int(out["kind"][0, 0]), 0)
        self.assertEqual(int(out["cell"][0, 0]), -1)
        self.assertEqual(int(out["active"][0]), -1)

    def test_resident_train_one_epoch_cpu(self):
        out = os.path.join(self.tmp, "resident-run")
        train.main(["--samples", self.root, "--index", self.index, "--out", out, "--epochs", "1",
                    "--batch", "64", "--device", "cpu", "--resident"])
        with open(os.path.join(out, "log.jsonl"), encoding="utf-8") as f:
            rec = json.loads(f.readline())
        self.assertTrue(rec["resident"])
        self.assertTrue(np.isfinite(rec["val_loss"]))
        self.assertTrue(os.path.isfile(os.path.join(out, "last.pt")))

    def test_active_cells(self):
        # Own cells are 0..17; the other side's cells (18..35) are never the acting unit.
        u = np.zeros((4, 36, 4), dtype=np.float32)
        u[0, 5, 3] = 1.0
        u[1, 17, 3] = 1.0
        u[1, 0, 3] = 2.0            # two own cells active: the first one wins
        u[2, 20, 3] = 1.0           # only an other-side cell is active: no acting unit
        got = data.active_cells(u, 3)
        np.testing.assert_array_equal(got, [5, 0, -1, -1])
        self.assertEqual(got.dtype, np.int64)
        np.testing.assert_array_equal(data.active_cells(np.zeros((0, 36, 4)), 3), [])

    def test_parse_max_move(self):
        self.assertEqual(gate.parse_max_move("MaxMove(Some(Act(15, Shot)))"), (2, None, 15))
        self.assertEqual(gate.parse_max_move("MaxMove(Some(Act(3, Melee)))"), (0, None, 3))
        self.assertEqual(gate.parse_max_move("MaxMove(Some(Move(Slot { row: Back, col: 3 })))"),
                         (7, 9, None))
        self.assertEqual(gate.parse_max_move("MaxMove(Some(Move(Slot { row: Reserve, col: 0 })))"),
                         (7, 12, None))
        self.assertEqual(gate.parse_max_move("MaxMove(Some(Pass))"), (8, None, None))
        for bad in ("MaxMove(None)", "MaxMove(Some(Act(1, Bogus)))",
                    "MaxMove(Some(Move(Slot { row: Back, col: 6 })))", "garbage"):
            with self.assertRaises(ValueError, msg=bad):
                gate.parse_max_move(bad)

    def test_match_entry(self):
        legal = np.full((64, 3), 255, dtype=np.uint8)
        legal[0] = [0, 255, 4]      # Melee on fighter 4
        legal[1] = [2, 255, 15]     # Shot on fighter 15
        legal[2] = [7, 9, 255]      # move to cell 9
        legal[3] = [8, 255, 255]    # pass
        legal[4] = [2, 255, 16]     # beyond n_legal below
        self.assertEqual(gate.match_entry(legal, 4, (0, None, 4)), 0)
        self.assertEqual(gate.match_entry(legal, 4, (2, None, 15)), 1)
        self.assertEqual(gate.match_entry(legal, 4, (7, 9, None)), 2)
        self.assertEqual(gate.match_entry(legal, 4, (8, None, None)), 3)
        # Kind and fighter must both match; a different kind on the same fighter misses.
        self.assertEqual(gate.match_entry(legal, 4, (1, None, 15)), -1)
        self.assertEqual(gate.match_entry(legal, 4, (7, 10, None)), -1)
        # Entries past n_legal are not candidates.
        self.assertEqual(gate.match_entry(legal, 4, (2, None, 16)), -1)
        self.assertEqual(gate.match_entry(legal, 3, (8, None, None)), -1)
        self.assertEqual(gate.match_entry(legal, 0, (8, None, None)), -1)

    def test_player_act_key(self):
        self.assertEqual(gate.player_act_key("ActWith { target: 15, kind: 2 }"), ("act", (2, None, 15)))
        self.assertEqual(gate.player_act_key("MoveActive { to: Slot { row: Back, col: 4 } }"),
                         ("move", (7, 10, None)))
        self.assertEqual(gate.player_act_key("Pass"), ("pass", (8, None, None)))
        self.assertIsNone(gate.player_act_key("MoveActive { to: Slot { row: Nope, col: 1 } }"))
        self.assertIsNone(gate.player_act_key(None))
        self.assertIsNone(gate.player_act_key(""))
        entry = np.array([2, 255, 15], dtype=np.uint8)
        self.assertTrue(gate.entry_is(entry, (2, None, 15)))
        self.assertFalse(gate.entry_is(entry, (2, None, 14)))
        self.assertFalse(gate.entry_is(entry, (8, None, None)))

    def test_auc_and_ece_helpers(self):
        p = np.array([0.1, 0.4, 0.35, 0.8])
        y = np.array([0.0, 0.0, 1.0, 1.0])
        self.assertAlmostEqual(evaluate.auc(p, y), 0.75)
        self.assertIsNone(evaluate.auc(p, np.zeros(4)))
        m = evaluate.value_metrics(p, y)
        self.assertAlmostEqual(m["brier"], float(np.mean((p - y) ** 2)))


if __name__ == "__main__":
    unittest.main()
