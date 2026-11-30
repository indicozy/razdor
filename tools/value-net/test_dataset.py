"""Unit tests for the value net's dataset reader, on a small folder made here (no generator)."""

import io
import json
import os
import shutil
import tempfile
import unittest
from contextlib import redirect_stdout

import numpy as np

import dataset

NO_LABEL = np.iinfo(np.int64).min
WIN = 1 << 40
LABELS = ["rollout_eval", "rollout_own_worth", "rollout_other_worth", "rollout_steps", "selfplay_eval", "selfplay_own_worth", "selfplay_other_worth", "selfplay_steps",
          "search_value", "search_original_value", "search_depth", "search_nodes", "now_own_worth", "now_other_worth"]
META = ["key_lo", "key_hi", "install", "set", "battle", "kinds", "occurrences", "step", "round", "own_is_player", "units_own", "units_other", "split", "mm_eval"]


def labels(rows):
    """Label rows given as `{name: value}` (the others are missing)."""
    out = np.full((len(rows), len(LABELS)), NO_LABEL, dtype="<i8")
    for i, row in enumerate(rows):
        for name, v in row.items():
            out[i, LABELS.index(name)] = v
    return out


def write_folder(root):
    """A dataset of two parts (3 and 2 positions) in the generator's format. The first four
    columns are the ones the tests read; the rest are the columns `stats` reads from the schema."""
    base = ["g_round", "g_own_is_player", "own.front.c0.hp", "other.front.c0.hp"]
    extra = ["g_start_strength_own_lg", "g_start_strength_other_lg"] + [f"{side}.front.c0.{w}" for side in ("own", "other") for w in ("hp_max", "tactical_lg", "worth_lg", "stats_attack_blow", "stats_hits", "stats_magic_power", "stats_initiative", "power", "actions")]
    names = base + extra
    rows = [np.array([[1, 1, 30, 0], [2, 1, 25, 40], [3, 0, 7, 9]], dtype="<i2"), np.array([[4, 0, 0, 60], [5, 1, 1, 2]], dtype="<i2")]
    features = [np.hstack([r, (np.arange(len(r) * len(extra)).reshape(len(r), len(extra)) + 10 * i + 1)]).astype("<i2") for i, r in enumerate(rows)]
    worth = [{"rollout_eval": WIN + 100, "rollout_own_worth": 150, "rollout_other_worth": 50, "rollout_steps": 12, "now_own_worth": 200, "now_other_worth": 100},
             {"rollout_eval": -WIN - 3, "rollout_own_worth": 20, "rollout_other_worth": 23, "rollout_steps": 30, "selfplay_eval": WIN + 5, "selfplay_own_worth": 30, "selfplay_other_worth": 25, "selfplay_steps": 20, "now_own_worth": 40, "now_other_worth": 90},
             {"rollout_eval": 0, "rollout_own_worth": 0, "rollout_other_worth": 0, "rollout_steps": 20000, "now_own_worth": 10, "now_other_worth": 10},
             {"rollout_eval": -WIN - 9, "rollout_own_worth": 0, "rollout_other_worth": 9, "rollout_steps": 8, "now_own_worth": 60, "now_other_worth": 70},
             {"rollout_eval": -WIN + 1, "rollout_own_worth": 0, "rollout_other_worth": 1, "rollout_steps": 4, "now_own_worth": 5, "now_other_worth": 300}]
    meta = np.zeros((5, len(META)), dtype="<i8")
    for i, (key, split, mm) in enumerate([(10, 0, NO_LABEL), (11, 1, WIN + 5), (12, 0, NO_LABEL), (13, 0, -WIN - 2), (14, 1, NO_LABEL)]):
        meta[i] = [key, 0, 0, 4, i, 3 if i < 2 else 1, 1 + (i == 0), i, i + 1, i % 2, 2, 2, split, mm]
    manifest = {
        "format": 1,
        "config": {"threads": 2},
        "no_label": int(NO_LABEL),
        "win": WIN,
        "records": 5,
        "features": len(names),
        "labels": LABELS,
        "meta": META,
        "sets": ["hero", "armies", "custom", "random", "demo"],
        "kinds": ["oo", "mm", "mo", "om"],
        "meta_file": "meta.i64",
        "schema": {"names": names, "divs": [1, 1, 1, 1]},
        "installs": [{"name": "demo", "unit_types": 3, "battles": [0, 0, 0, 0, 5]}],
        "counts": {"starts": 2, "positions": 9, "unique": 5, "saturated": 0, "load_ns": 1, "wall_ns": 10_000_000_000, "rollouts": 5, "rollout_steps": 54, "rollout_ns": 5_000_000, "rollout_unfinished": 1,
                   "selfplay_games": 1, "selfplay_decisions": 4, "selfplay_steps": 20, "selfplay_nodes": 600, "selfplay_ns": 200_000_000, "selfplay_unfinished": 0, "searches": 1,
                   "games": [2, 2, 1, 1], "game_steps": [10, 12, 6, 6], "features_ns": 50_000},
        "parts": [],
    }
    for i, feats in enumerate(features):
        name_f, name_l = f"part-{i:02}.features.i16", f"part-{i:02}.labels.i64"
        feats.tofile(os.path.join(root, name_f))
        labels(worth[3 * i: 3 * i + len(feats)]).tofile(os.path.join(root, name_l))
        manifest["parts"].append({"features": name_f, "labels": name_l, "records": len(feats)})
    meta.tofile(os.path.join(root, "meta.i64"))
    with open(os.path.join(root, "manifest.json"), "w", encoding="utf-8") as f:
        json.dump(manifest, f)


class Reader(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.mkdtemp(prefix="razdor-value-test-")
        write_folder(self.folder)
        self.addCleanup(shutil.rmtree, self.folder, ignore_errors=True)
        self.ds = dataset.Dataset(self.folder)

    def test_the_columns_follow_the_parts_in_order(self):
        np.testing.assert_array_equal(self.ds.label("rollout_eval"), [WIN + 100, -WIN - 3, 0, -WIN - 9, -WIN + 1])
        np.testing.assert_array_equal(self.ds.label("selfplay_eval"), [NO_LABEL, WIN + 5, NO_LABEL, NO_LABEL, NO_LABEL])
        np.testing.assert_array_equal(self.ds.label("mm_eval"), [NO_LABEL, WIN + 5, NO_LABEL, -WIN - 2, NO_LABEL])
        np.testing.assert_array_equal(self.ds.feature("own.front.c0.hp"), [30, 25, 7, 0, 1])
        self.assertEqual(self.ds.matrix().shape, (5, len(self.ds.names)))
        np.testing.assert_array_equal(self.ds.matrix(["other.front.c0.hp"]), [[0], [40], [9], [60], [2]])
        np.testing.assert_array_equal(self.ds.rows("heldout"), [False, True, False, False, True])
        self.assertEqual(int(self.ds.rows("train").sum()), 3)

    def test_the_outcome_of_a_score(self):
        # A win or loss is ±2^40 whatever worth is added; a cut game has neither.
        np.testing.assert_array_equal(self.ds.outcome("rollout_eval"), [1, -1, 0, -1, -1])
        np.testing.assert_array_equal(self.ds.outcome("mm_eval"), [0, 1, 0, -1, 0])
        self.assertEqual((self.ds.col("g_round"), self.ds.names[3]), (0, "other.front.c0.hp"))

    def test_stats_prints_the_counts(self):
        out = io.StringIO()
        with redirect_stdout(out):
            dataset.stats(self.folder, "all")
        text = out.getvalue()
        self.assertIn(f"5 positions, {len(self.ds.names)} features, 14 labels", text)
        self.assertIn("split all: 5 positions (2 held out)", text)
        self.assertIn("rollout_eval: 5 positions (100.0% of the split); the side to move wins 20.0%, loses 60.0%, no end 20.0%", text)
        self.assertIn("selfplay_eval: 1 positions (20.0% of the split)", text)
        self.assertIn("by set: demo 5", text)
        # The one position with both labels: the rollout loses (-WIN-3), the self-play wins (WIN+5).
        self.assertIn("rollout against self-play, 1 positions: the outcome agrees in 0.0%", text)


if __name__ == "__main__":
    unittest.main()
