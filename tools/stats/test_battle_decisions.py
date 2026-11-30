"""Unit tests for the battle decisions script's summary (no server, no binary, no install)."""

import unittest

import battle_decisions as bd


def row(**fields):
    base = {
        "battle": "b1", "decision": 0, "act_index": 1, "round": 2, "unit": "Pikeman", "player_act": "Act { target: 3 }",
        "act_kind": "attack", "experiments": [], "original_move": "MaxMove(Some(Act(3, Melee)))",
        "max_move": "MaxMove(Some(Act(4, Melee)))", "agree_original": True, "agree_max": False,
        "score_player": 10, "score_original": 10, "score_max": 4,
    }
    base.update(fields)
    return base


class Summary(unittest.TestCase):
    def test_agreement_and_disagreement_are_counted(self):
        agree = row()
        disagree = row(battle="b2", decision=1, act_kind="spell", experiments=["fast_ai"], agree_original=False,
                       score_player=12, score_original=8, score_max=9)
        text = bd.summarize([agree, disagree], [], fetched=3)
        # One of two decisions agrees with the original AI, neither agrees with Max.
        self.assertIn("equals the original AI's move: **50.0%**", text)
        self.assertIn("equals «Максимум»'s move: **0.0%**", text)
        self.assertIn("| battles fetched | 3 |", text)
        self.assertIn("| analysed (replayed) | 3 |", text)
        self.assertIn("| spell | 1 | 0.0% | 0.0% |", text)

    def test_disagreements_compare_the_rollouts(self):
        disagree = row(battle="b2", agree_original=False, score_player=12, score_original=8, score_max=9)
        stats = bd.group([disagree, row(score_player=5, score_original=6, agree_original=False)])
        self.assertEqual(stats["vs_original"]["n"], 2)
        self.assertEqual(stats["vs_original"]["better"], 0.5)
        self.assertEqual(stats["vs_original"]["worse"], 0.5)
        self.assertEqual(stats["vs_original"]["mean_diff"], 1.5)

    def test_failures_are_listed_and_not_analysed(self):
        failures = [{"battle": "b9", "error": "act 4 (Pass) is illegal: refused: NotYourTurn"},
                    {"battle": "b8", "error": "act 2 (Pass) is illegal: refused: NotYourTurn"}]
        text = bd.summarize([row()], failures, fetched=4)
        self.assertIn("| analysed (replayed) | 2 |", text)
        self.assertIn("| failed | 2 |", text)
        # Two failures with the same reason once the numbers are normalised.
        self.assertIn("| 2 | act N (Pass) is illegal: refused: NotYourTurn |", text)

    def test_the_report_holds_no_install_ids(self):
        text = bd.summarize([row()], [], fetched=1)
        self.assertNotIn("install_id", text)


if __name__ == "__main__":
    unittest.main()
