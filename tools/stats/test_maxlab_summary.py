"""Tests of maxlab_summary.py: McNemar's exact test, the pairing of games, the starts, the groups."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import maxlab_summary as ms  # noqa: E402


def game(battle, side, won, kept=500, taken=500, config="max:600"):
    return {"battle": battle, "side": side, "config": config, "won": won, "kept": kept, "taken": taken}


class McNemarTest(unittest.TestCase):
    def test_no_discordant_pairs_is_p_one(self):
        self.assertEqual(ms.mcnemar_exact(0, 0), 1.0)

    def test_five_against_none(self):
        # P(X <= 0 of 5 fair) = 1/32, two-sided 2/32.
        self.assertAlmostEqual(ms.mcnemar_exact(5, 0), 0.0625)
        self.assertAlmostEqual(ms.mcnemar_exact(0, 5), 0.0625)

    def test_three_against_one(self):
        # P(X <= 1 of 4 fair) = 5/16, two-sided 10/16.
        self.assertAlmostEqual(ms.mcnemar_exact(3, 1), 0.625)

    def test_even_split_is_capped_at_one(self):
        self.assertEqual(ms.mcnemar_exact(2, 2), 1.0)


class ComparePairsTest(unittest.TestCase):
    def setUp(self):
        # Four games (battles A and B, both sides). X wins A-enemy and B-player only.
        # Y wins A-enemy, A-player and B-enemy: Y gains on A-player and B-enemy, loses B-player.
        self.x = {
            ("A", "enemy"): game("A", "enemy", True, kept=600, taken=400),
            ("A", "player"): game("A", "player", False, kept=300, taken=700),
            ("B", "enemy"): game("B", "enemy", False, kept=200, taken=800),
            ("B", "player"): game("B", "player", True, kept=900, taken=100),
        }
        self.y = {
            ("A", "enemy"): game("A", "enemy", True, kept=700, taken=300, config="max:1200"),
            ("A", "player"): game("A", "player", True, kept=400, taken=600, config="max:1200"),
            ("B", "enemy"): game("B", "enemy", True, kept=250, taken=750, config="max:1200"),
            ("B", "player"): game("B", "player", False, kept=800, taken=200, config="max:1200"),
        }

    def test_discordant_games_and_mcnemar(self):
        c = ms.compare(self.x, self.y)
        self.assertEqual((c["both"], c["neither"]), (1, 0))
        self.assertEqual((c["only_x"], c["only_y"]), (1, 2))
        self.assertEqual((c["x_wins"], c["y_wins"]), (2, 3))
        # 1 X-only, 2 Y-only: P(X <= 1 of 3 fair) = 4/8, two-sided 1.0.
        self.assertAlmostEqual(c["mcnemar_p"], 1.0)

    def test_worth_deltas_are_y_minus_x(self):
        c = ms.compare(self.x, self.y)
        # Kept deltas per game: A-enemy +100, A-player +100, B-enemy +50, B-player -100 → mean 37.5.
        self.assertAlmostEqual(c["kept_delta"], 37.5)
        # Taken deltas: A-enemy -100, A-player -100, B-enemy -50, B-player +100 → mean -37.5.
        self.assertAlmostEqual(c["taken_delta"], -37.5)

    def test_starts_score_both_sides_of_a_battle(self):
        c = ms.compare(self.x, self.y)
        # Scores (X, Y): A (1, 2) → Y better; B (1, 1) → a tie, not counted by the sign test.
        self.assertEqual(c["starts"], 2)
        self.assertEqual((c["starts_y_better"], c["starts_x_better"]), (1, 0))
        self.assertAlmostEqual(c["sign_p"], 1.0)

    def test_only_games_both_played_are_paired(self):
        y = dict(self.y)
        del y[("B", "player")]
        c = ms.compare(self.x, y)
        self.assertEqual(c["games"], 3)

    def test_wins_by_group_counts_each_config(self):
        games = {"orig": {("A", "enemy"): game("A", "enemy", False, config="orig")}, "max:600": {("A", "enemy"): game("A", "enemy", True)}}
        got = ms.wins_by_group(games, {"A": "Map1"})
        self.assertEqual(got, {"Map1": {"orig": (0, 1), "max:600": (1, 1)}})

    def test_config_order_puts_orig_first_then_budgets_by_size(self):
        labels = ["max:4800", "orig", "max:600", "max:1200"]
        self.assertEqual(sorted(labels, key=ms.config_order), ["orig", "max:600", "max:1200", "max:4800"])


if __name__ == "__main__":
    unittest.main()
