#!/usr/bin/env python3
"""Derive and check the human rollout rules of «Максимум» (`max:<nodes>:human`).

Inputs (private data, never committed):
- the `razdor-maxlab choices` rows (one per player heal, curse or pass decision; `human_plan` is
  the Rust human policy's plan for the same position);
- `telemetry::decisions` rows (`decisions-v2.jsonl`: the rollout scores, joined on battle and
  `act_index`);
- the battle list (`battles-2026-11-30.csv`: battle id to install).

Installs are split in two halves: sorted install ids, the even ones derive, the odd ones check.
The heal and curse rules are the best single feature on the derivation half; the check reports how
often the original AI's plan and the Rust policy's plan equal the human's, on the check half.

usage: max_human_rules.py <choices.jsonl> <decisions-v2.jsonl> <battles.csv>
"""

import csv
import json
import re
import sys
from collections import Counter

# (name, key): the target with the smallest key is picked; ties go to the lower target index.
FEATURES = {
    "min_hp_share": lambda o: o["hp"] / max(o["max_hp"], 1),
    "max_missing": lambda o: -(o["max_hp"] - o["hp"]),
    "min_hp": lambda o: o["hp"],
    "max_tactical": lambda o: -o["tactical"],
    "max_tactical_per_hp": lambda o: -(o["tactical"] / max(o["hp"], 1)),
    "max_tactical_missing": lambda o: -(o["tactical"] * (1 - o["hp"] / max(o["max_hp"], 1))),
}


def plan_of(text):
    """(target, kind) of an `Act`, `"Pass"` for a pass, `None` for a move or no plan."""
    m = re.search(r"Act\((\d+), (\w+)\)", text or "")
    if m:
        return int(m.group(1)), m.group(2)
    return ("Pass", None) if "Pass" in (text or "") else None


def human_of(row):
    return ("Pass", None) if row["player"] == "Pass" else (row["player_target"], row["player"])


def load(choices_path, decisions_path, csv_path):
    install_of = {}
    with open(csv_path, encoding="utf-8") as f:
        for r in csv.DictReader(f):
            install_of[r["id"]] = r["install_id"]
    decisions = {}
    with open(decisions_path, encoding="utf-8") as f:
        for line in f:
            r = json.loads(line)
            decisions[(r["battle"], r["act_index"])] = r
    rows = []
    with open(choices_path, encoding="utf-8") as f:
        for line in f:
            c = json.loads(line)
            d = decisions.get((c.get("battle"), c.get("act_index")))
            if d is None:
                continue  # an error row, or a decision the decisions tool did not replay
            c["install"] = install_of.get(c["battle"], "?")
            c["score_player"] = d["score_player"]
            c["score_original"] = d["score_original"]
            rows.append(c)
    installs = sorted({r["install"] for r in rows if r["install"] != "?"})
    half = {ins: ("derive" if i % 2 == 0 else "check") for i, ins in enumerate(installs)}
    for r in rows:
        r["half"] = half.get(r["install"], "?")
    return rows


def best_feature(rows, kind):
    """The feature that picks the human's target most often among the rows of `kind`."""
    scores = {}
    for name, key in FEATURES.items():
        ok = tot = 0
        for r in rows:
            if r["player"] != kind or not r["options"]:
                continue
            tot += 1
            best = min(r["options"], key=lambda o: (key(o), o["target"]))
            ok += best["target"] == r["player_target"]
        scores[name] = (ok, tot)
    return max(scores, key=lambda n: scores[n][0] / max(scores[n][1], 1)), scores


def rule_plan(row, feature, kind):
    if not row["options"] or row["player"] == "Pass":
        return None
    key = FEATURES[feature]
    return (min(row["options"], key=lambda o: (key(o), o["target"]))["target"], kind)


def matches(plan, human):
    if plan is None or human is None:
        return False
    if human[0] == "Pass":
        return plan[0] == "Pass"
    return plan[0] == human[0] and plan[1] == human[1]


def main(argv):
    if len(argv) != 4:
        print(__doc__)
        return 2
    rows = load(*argv[1:])
    print(f"joined decisions: {len(rows)}, installs: {len({r['install'] for r in rows})}")
    derive = [r for r in rows if r["half"] == "derive"]
    check = [r for r in rows if r["half"] == "check"]
    print(f"derive half: {len(derive)} decisions; check half: {len(check)} decisions")
    rules = {}
    for kind in ("Heal", "Curse"):
        feature, scores = best_feature(derive, kind)
        rules[kind] = feature
        print(f"\n{kind}, derivation half (correct / decisions):")
        for name, (ok, tot) in scores.items():
            print(f"  {name:22s} {ok:5d} / {tot:5d} = {ok / max(tot, 1):.3f}")
        print(f"  chosen: {feature}")
    print("\nCheck half: the human's heal, curse and pass decisions, match rates")
    for label, sel in (
        ("all decisions", check),
        ("the original's plan differs", [r for r in check if plan_of(r["original_plan"]) != human_of(r)]),
        ("differs, human's rollout better", [r for r in check if plan_of(r["original_plan"]) != human_of(r) and r["score_player"] > r["score_original"]]),
    ):
        print(f"  {label}:")
        for kind in ("Heal", "Curse", "Pass"):
            part = [r for r in sel if r["player"] == kind]
            if not part:
                continue
            orig = sum(matches(plan_of(r["original_plan"]), human_of(r)) for r in part)
            rust = sum(matches(plan_of(r["human_plan"]), human_of(r)) for r in part)
            line = f"    {kind:6s} n={len(part):5d}  original {orig / len(part):.3f}  rust policy {rust / len(part):.3f}"
            if kind in rules:
                line += f"  derived rule ({rules[kind]}) {sum(matches(rule_plan(r, rules[kind], kind), human_of(r)) for r in part) / len(part):.3f}"
            print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
